//! The deterministic runtime of the probe: what the ported code needs from the event loop.
//!
//! Timers, process hooks, `process.exit`, microtasks (the continuation an `async` function of
//! the original queues at an `await`) and `Math.random()`, all driven by the fake clock. The
//! rules are the contract's (rust/testkit/a3-scenarios/50-runtime.mjs, R1-R5).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::clock::Clock;

/// Timers of the application's event loop.
pub trait TimerDriver: Send + Sync {
    /// Run `callback` once after `delay_ms` milliseconds (0: as soon as possible).
    fn schedule(&self, delay_ms: i64, callback: Box<dyn FnOnce() + Send + 'static>) -> u64;
    /// A cancelled callback never runs; an unknown id does nothing.
    fn cancel(&self, id: u64);
}

/// Dependencies supplied by the production application runtime.
pub struct Production {
    /// The application's real event-loop timer implementation.
    pub timers: Arc<dyn TimerDriver>,
    /// What `process.exit(code)` does, normally `std::process::exit`.
    pub exit: Arc<dyn Fn(i32) + Send + Sync>,
    /// `Math.random()`: normally [`os_math_random`]; the harness injects the probe's sequence,
    /// so the same contracts run in production mode.
    pub random: Arc<dyn Fn() -> f64 + Send + Sync>,
}

static PRODUCTION: OnceLock<Mutex<Option<Production>>> = OnceLock::new();

fn production() -> &'static Mutex<Option<Production>> {
    PRODUCTION.get_or_init(|| Mutex::new(None))
}

/// Install production dependencies once, before the first repository call.
///
/// Returns the supplied value unchanged when production mode is already installed.
pub fn install_production(value: Production) -> Result<(), Production> {
    let mut installed = production()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if installed.is_some() {
        Err(value)
    } else {
        *installed = Some(value);
        Ok(())
    }
}

#[cfg(test)]
pub fn uninstall_production() {
    *production()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

pub(crate) fn production_installed_for_driver() -> bool {
    production_timers().is_some()
}

/// The production timer driver, cloned out under the lock: no foreign code runs while the lock
/// is held, because a driver may re-enter `set_timeout` on the same thread.
fn production_timers() -> Option<Arc<dyn TimerDriver>> {
    production()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .map(|p| Arc::clone(&p.timers))
}

type Callback = Box<dyn FnOnce() + Send + 'static>;
type Handler = Arc<dyn Fn() + Send + Sync + 'static>;
type Microtask = Box<dyn FnOnce() + Send + 'static>;

struct Timer {
    due: i64,
    order: u64,
    callback: Callback,
}
struct Hook {
    id: u64,
    once: bool,
    handler: Handler,
}
struct State {
    next_id: u64,
    timers: HashMap<u64, Timer>,
    hooks: HashMap<String, Vec<Hook>>,
    microtasks: Vec<Microtask>,
    random: u64,
    exit_code: Option<i32>,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(State {
            next_id: 1,
            timers: HashMap::new(),
            hooks: HashMap::new(),
            microtasks: Vec::new(),
            random: 0,
            exit_code: None,
        })
    })
}

fn lock() -> std::sync::MutexGuard<'static, State> {
    state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `setTimeout(fn, delay)`: `delay_ms` is already `ToInt32(delay)`; a negative one is 0. Returns
/// the timer id (0 once the process has exited).
pub fn set_timeout<C: Clock + ?Sized>(
    clock: &Arc<C>,
    delay_ms: i64,
    cb: impl FnOnce() + Send + 'static,
) -> u64 {
    let timers = production_timers();
    if let Some(timers) = timers {
        if exited() {
            return 0;
        }
        return timers.schedule(
            delay_ms.max(0),
            Box::new(move || {
                cb();
                run_microtasks();
            }),
        );
    }
    let mut s = lock();
    if s.exit_code.is_some() {
        return 0;
    }
    let id = s.next_id;
    s.next_id += 1;
    s.timers.insert(
        id,
        Timer {
            due: clock.raw_now() + delay_ms.max(0),
            order: id,
            callback: Box::new(cb),
        },
    );
    id
}

/// `clearTimeout(handle)`: an unknown or missing id does nothing.
pub fn clear_timeout(id: Option<u64>) {
    if let Some(id) = id {
        let timers = production_timers();
        if let Some(timers) = timers {
            timers.cancel(id);
        } else {
            lock().timers.remove(&id);
        }
    }
}

/// `advance(ms)`: fires the timers that fall due, in order of (due time, scheduling); the clock
/// is put on a timer's due time before its callback, and on the target at the end. The
/// microtasks a callback queues run before the next timer, as the event loop does.
pub fn advance<C: Clock + ?Sized>(clock: &Arc<C>, ms: i64) {
    let target = clock.raw_now() + ms;
    loop {
        let next = {
            let mut s = lock();
            let id = s
                .timers
                .iter()
                .filter(|(_, t)| t.due <= target)
                .min_by_key(|(_, t)| (t.due, t.order))
                .map(|(id, _)| *id);
            id.and_then(|id| s.timers.remove(&id))
        };
        let Some(timer) = next else { break };
        clock.set_now(clock.raw_now().max(timer.due));
        (timer.callback)();
        run_microtasks();
        if exited() {
            return;
        }
    }
    clock.set_now(clock.raw_now().max(target));
}

/// `process.on(event, handler)`: returns the handler's id, for `process.off`.
pub fn process_on(event: &str, handler: impl Fn() + Send + Sync + 'static) -> u64 {
    add_hook(event, false, handler)
}

/// `process.once(event, handler)`: removed before it runs.
pub fn process_once(event: &str, handler: impl Fn() + Send + Sync + 'static) -> u64 {
    add_hook(event, true, handler)
}

fn add_hook(event: &str, once: bool, handler: impl Fn() + Send + Sync + 'static) -> u64 {
    let mut s = lock();
    s.next_id += 1;
    let id = s.next_id;
    s.hooks.entry(event.to_string()).or_default().push(Hook {
        id,
        once,
        handler: Arc::new(handler),
    });
    id
}

/// `process.off(event, handler)` by the id `process_on` returned.
pub fn process_off(event: &str, id: u64) {
    if let Some(list) = lock().hooks.get_mut(event) {
        list.retain(|hook| hook.id != id);
    }
}

/// Removes every handler of an event (the probe's `hookOff`).
pub fn remove_all_listeners(event: &str) {
    lock().hooks.remove(event);
}

/// Runs the handlers of `event` in registration order, each to completion, like `process.emit`
/// over a copy of the listener list: one added meanwhile does not run, a `once` handler is
/// removed before it runs, and a `process.exit` inside a handler stops the rest.
pub fn emit_process(event: &str) {
    if exited() {
        return;
    }
    run_hooks(event);
}

fn run_hooks(event: &str) {
    let snapshot: Vec<(u64, bool, Handler)> = {
        let s = lock();
        s.hooks
            .get(event)
            .map(|list| {
                list.iter()
                    .map(|h| (h.id, h.once, Arc::clone(&h.handler)))
                    .collect()
            })
            .unwrap_or_default()
    };
    for (id, once, handler) in snapshot {
        if once && let Some(list) = lock().hooks.get_mut(event) {
            list.retain(|hook| hook.id != id);
        }
        handler();
        if exited() {
            return;
        }
    }
}

/// `process.exit(code)`: the remaining handlers of the event being emitted do not run, the
/// `exit` handlers run (synchronously: what they start and do not finish is not finished), then
/// the process is dead: no timer, microtask or hook runs after it.
pub fn process_exit(code: i32) {
    {
        let mut s = lock();
        if s.exit_code.is_some() {
            return;
        }
        s.exit_code = Some(code);
        s.microtasks.clear();
        s.timers.clear();
    }
    run_hooks("exit");
    let exit = production()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .map(|p| Arc::clone(&p.exit));
    if let Some(exit) = exit {
        exit(code);
    }
}

pub fn exited() -> bool {
    lock().exit_code.is_some()
}

pub fn exit_code() -> Option<i32> {
    lock().exit_code
}

/// Queues the continuation of an `async` function at one of its `await`s.
pub fn queue_microtask(task: impl FnOnce() + Send + 'static) {
    let mut s = lock();
    if s.exit_code.is_none() {
        s.microtasks.push(Box::new(task));
    }
}

/// Runs the queued microtasks, first in first out, including the ones they queue.
pub fn run_microtasks() {
    loop {
        let next = {
            let mut s = lock();
            if s.exit_code.is_some() {
                s.microtasks.clear();
                return;
            }
            if s.microtasks.is_empty() {
                return;
            }
            s.microtasks.remove(0)
        };
        next();
    }
}

/// Drain queued microtasks. In production this is also called by timer callbacks and `Driver::call`.
pub fn drain_microtasks() {
    run_microtasks();
}

/// `Math.random()`: the installed production source (normally OS-random 53-bit values); the
/// deterministic probe sequence when nothing is installed.
pub fn math_random() -> f64 {
    let value = match production_random() {
        Some(random) => random(),
        None => {
            let mut s = lock();
            s.random = s.random % 35 + 1;
            s.random as f64 / 36.0
        }
    };
    if debug_on() {
        eprintln!("A3_RAND {value} 0: {}", debug_site());
    }
    value
}

/// `Math.random()` from the operating system: a uniformly random 53-bit fraction in `[0, 1)`.
pub fn os_math_random() -> f64 {
    let mut bytes = [0u8; 8];
    let _ = getrandom::fill(&mut bytes);
    let bits = u64::from_le_bytes(bytes) >> 11;
    bits as f64 / 9_007_199_254_740_992.0
}

fn production_random() -> Option<Arc<dyn Fn() -> f64 + Send + Sync>> {
    production()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .map(|p| Arc::clone(&p.random))
}

fn debug_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("A3_DEBUG_CLOCK")
            .map(|v| v == "1")
            .unwrap_or(false)
    })
}

/// The first `nr_db::` frame of the caller's stack, for the `A3_RAND` debug line.
fn debug_site() -> String {
    std::backtrace::Backtrace::force_capture()
        .to_string()
        .lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let digits = line.find(|c: char| !c.is_ascii_digit())?;
            let rest = line[digits..].strip_prefix(": ")?;
            let name = rest.split(' ').next()?;
            (name.starts_with("nr_db::") && !name.contains("runtime::")).then_some(name)
        })
        .next()
        .map(|name| match name.rsplit_once("::h") {
            // The compiler's hash suffix (`::h0f1e2d3c4b5a6978`) is not part of the name.
            Some((head, tail))
                if tail.len() == 16 && tail.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                head.to_string()
            }
            _ => name.to_string(),
        })
        .unwrap_or_else(|| "?".to_string())
}

/// Back to a fresh process (tests).
pub fn reset() {
    *lock() = State {
        next_id: 1,
        timers: HashMap::new(),
        hooks: HashMap::new(),
        microtasks: Vec::new(),
        random: 0,
        exit_code: None,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::FakeClock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The state is process-wide: the tests take turns.
    fn take_turn() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let guard = LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reset();
        guard
    }

    #[test]
    fn timers_fire_by_due_time_then_scheduling_order_and_set_the_clock() {
        let _turn = take_turn();
        let clock = Arc::new(FakeClock::new(1_000, 1));
        let log = Arc::new(Mutex::new(Vec::new()));
        let logged = |text: &'static str, clock: &Arc<FakeClock>, log: &Arc<Mutex<Vec<String>>>| {
            let clock = clock.clone();
            let log = log.clone();
            move || {
                let tick = clock.date_now();
                log.lock().unwrap().push(format!("{text}@{tick}"));
            }
        };
        set_timeout(&clock, 100, logged("late", &clock, &log));
        set_timeout(&clock, 50, logged("first", &clock, &log));
        set_timeout(&clock, 50, logged("second", &clock, &log));
        advance(&clock, 10);
        assert!(log.lock().unwrap().is_empty(), "nothing is due at +10");
        advance(&clock, 90);
        // At its due time the clock is put on `due`, and the first read inside ticks once.
        assert_eq!(
            *log.lock().unwrap(),
            vec!["first@1051", "second@1052", "late@1101"]
        );
        assert_eq!(
            clock.raw(),
            1_101,
            "a read inside the last callback moved the clock on"
        );
    }

    #[test]
    fn a_timer_scheduled_by_a_callback_joins_the_round_and_clear_removes_one() {
        let _turn = take_turn();
        let clock = Arc::new(FakeClock::new(1_000, 1));
        let hits = Arc::new(AtomicUsize::new(0));
        let inner_clock = clock.clone();
        let inner_hits = hits.clone();
        set_timeout(&clock, 10, move || {
            inner_hits.fetch_add(1, Ordering::SeqCst);
            let hits = inner_hits.clone();
            let clock = inner_clock.clone();
            set_timeout(&inner_clock, 5, move || {
                hits.fetch_add(10, Ordering::SeqCst);
                assert_eq!(
                    clock.raw(),
                    1_015,
                    "the clock is on the due time of the timer"
                );
            });
        });
        let cleared_hits = Arc::clone(&hits);
        let cleared = set_timeout(&clock, 1, move || {
            cleared_hits.fetch_add(100, Ordering::SeqCst);
        });
        clear_timeout(Some(cleared));
        clear_timeout(None);
        clear_timeout(Some(9_999));
        advance(&clock, 20);
        assert_eq!(hits.load(Ordering::SeqCst), 11);
    }

    #[test]
    fn hooks_run_in_order_over_a_snapshot_and_may_register_or_schedule() {
        let _turn = take_turn();
        let clock = Arc::new(FakeClock::new(1_000, 1));
        let order = Arc::new(Mutex::new(Vec::new()));
        let logged = |text: &'static str| {
            let order = order.clone();
            move || order.lock().unwrap().push(text)
        };
        process_on("exit", logged("one"));
        process_on("exit", {
            let order = order.clone();
            let clock = clock.clone();
            move || {
                // A real handler flushes state: it takes the locks this loop no longer holds.
                clear_timeout(None);
                let inner = order.clone();
                process_on("exit", move || inner.lock().unwrap().push("late"));
                let timer_order = Arc::clone(&order);
                set_timeout(&clock, 0, move || {
                    timer_order.lock().unwrap().push("timer");
                });
            }
        });
        process_on("exit", logged("three"));
        process_on("SIGUSR2", logged("sig"));
        emit_process("exit");
        assert_eq!(*order.lock().unwrap(), vec!["one", "three"]);
        advance(&clock, 0);
        remove_all_listeners("SIGUSR2");
        emit_process("SIGUSR2");
        assert_eq!(*order.lock().unwrap(), vec!["one", "three", "timer"]);
    }

    /// `order.push(text)` as a `'static` closure.
    fn push(
        order: &Arc<Mutex<Vec<&'static str>>>,
        text: &'static str,
    ) -> impl Fn() + Send + Sync + 'static {
        let order = Arc::clone(order);
        move || order.lock().unwrap().push(text)
    }

    #[test]
    fn process_exit_stops_the_handlers_runs_exit_and_kills_pending_work() {
        let _turn = take_turn();
        let clock = Arc::new(FakeClock::new(1_000, 1));
        let order = Arc::new(Mutex::new(Vec::new()));
        process_on("SIGINT", {
            let order = Arc::clone(&order);
            move || {
                order.lock().unwrap().push("sig-start");
                queue_microtask(push(&order, "continuation"));
                let _ = process_once("beforeExit", push(&order, "never"));
            }
        });
        let adapter_handler = process_once("SIGINT", {
            let order = Arc::clone(&order);
            move || {
                order.lock().unwrap().push("adapter: closes and exits");
                process_exit(0);
            }
        });
        process_on("SIGINT", push(&order, "after-the-exit: never"));
        process_on("exit", push(&order, "exit-handler"));
        set_timeout(&clock, 10, push(&order, "timer: never"));
        emit_process("SIGINT");
        assert_eq!(adapter_handler, 3, "process_on returns the handler's id");
        assert_eq!(
            *order.lock().unwrap(),
            vec!["sig-start", "adapter: closes and exits", "exit-handler"]
        );
        run_microtasks();
        advance(&clock, 100);
        assert!(exited());
        assert_eq!(exit_code(), Some(0));
        assert_eq!(
            set_timeout(&clock, 1, || {}),
            0,
            "nothing is scheduled any more"
        );
        assert_eq!(
            *order.lock().unwrap(),
            vec!["sig-start", "adapter: closes and exits", "exit-handler"]
        );
    }

    #[test]
    fn microtasks_run_first_in_first_out_including_queued_ones() {
        let _turn = take_turn();
        let order = Arc::new(Mutex::new(Vec::new()));
        queue_microtask({
            let order = Arc::clone(&order);
            move || {
                order.lock().unwrap().push("one");
                queue_microtask(push(&order, "one-b"));
            }
        });
        queue_microtask(push(&order, "two"));
        assert!(
            order.lock().unwrap().is_empty(),
            "nothing runs before the drain"
        );
        run_microtasks();
        assert_eq!(*order.lock().unwrap(), vec!["one", "two", "one-b"]);
    }

    #[test]
    fn math_random_walks_through_the_thirty_fifths() {
        let _turn = take_turn();
        assert_eq!(math_random(), 1.0 / 36.0);
        assert_eq!(math_random(), 2.0 / 36.0);
        for _ in 0..33 {
            math_random();
        }
        assert_eq!(
            math_random(),
            1.0 / 36.0,
            "the sequence restarts after 35/36"
        );
    }

    struct FakeTimers {
        next: AtomicUsize,
        callbacks: Mutex<Vec<(i64, Option<Callback>)>>,
    }

    impl FakeTimers {
        fn new() -> Self {
            Self {
                next: AtomicUsize::new(1),
                callbacks: Mutex::new(Vec::new()),
            }
        }

        fn fire(&self, id: u64) {
            let callback = self
                .callbacks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get_mut(id as usize - 1)
                .and_then(|entry| entry.1.take());
            if let Some(callback) = callback {
                callback();
            }
        }
    }

    impl TimerDriver for FakeTimers {
        fn schedule(&self, delay_ms: i64, callback: Callback) -> u64 {
            let id = self.next.fetch_add(1, Ordering::SeqCst) as u64;
            let mut callbacks = self.callbacks.lock().unwrap_or_else(|p| p.into_inner());
            callbacks.push((delay_ms, Some(callback)));
            id
        }

        fn cancel(&self, id: u64) {
            if let Some((_, callback)) = self
                .callbacks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get_mut(id as usize - 1)
            {
                *callback = None;
            }
        }
    }

    struct ProductionGuard;

    impl Drop for ProductionGuard {
        fn drop(&mut self) {
            uninstall_production();
            reset();
        }
    }

    #[test]
    fn production_runtime_uses_injected_timers_exit_random_and_hooks() {
        let _turn = take_turn();
        let timers = Arc::new(FakeTimers::new());
        let exits = Arc::new(Mutex::new(Vec::new()));
        assert!(
            install_production(Production {
                timers: timers.clone(),
                exit: {
                    let exits = exits.clone();
                    Arc::new(move |code| exits.lock().unwrap_or_else(|p| p.into_inner()).push(code))
                },
                random: Arc::new(os_math_random),
            })
            .is_ok(),
            "production mode installs once"
        );
        let _guard = ProductionGuard;

        let hits = Arc::new(AtomicUsize::new(0));
        let queued = hits.clone();
        let id = set_timeout(&Arc::new(FakeClock::new(0, 0)), -4, move || {
            queued.fetch_add(1, Ordering::SeqCst);
            queue_microtask({
                let hits = queued.clone();
                move || {
                    hits.fetch_add(10, Ordering::SeqCst);
                }
            });
        });
        assert_eq!(id, 1);
        assert_eq!(
            timers.callbacks.lock().unwrap_or_else(|p| p.into_inner())[0].0,
            0
        );
        let cancelled = set_timeout(&Arc::new(FakeClock::new(0, 0)), 5, || {});
        clear_timeout(Some(cancelled));
        timers.fire(cancelled);
        timers.fire(id);
        assert_eq!(hits.load(Ordering::SeqCst), 11);

        let first = math_random();
        let second = math_random();
        assert!((0.0..1.0).contains(&first));
        assert!((0.0..1.0).contains(&second));
        assert_ne!(first, second);

        let once_hits = hits.clone();
        process_once("SIGTERM", move || {
            once_hits.fetch_add(100, Ordering::SeqCst);
        });
        emit_process("SIGTERM");
        emit_process("SIGTERM");
        assert_eq!(hits.load(Ordering::SeqCst), 111);

        process_exit(23);
        assert_eq!(exit_code(), Some(23));
        assert_eq!(*exits.lock().unwrap_or_else(|p| p.into_inner()), vec![23]);
        assert_eq!(set_timeout(&Arc::new(FakeClock::new(0, 0)), 1, || {}), 0);
    }

    #[test]
    fn production_random_is_the_injected_source() {
        let _turn = take_turn();
        let draws = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&draws);
        assert!(
            install_production(Production {
                timers: Arc::new(FakeTimers::new()),
                exit: Arc::new(|_| {}),
                random: Arc::new(move || {
                    let n = counter.fetch_add(1, Ordering::SeqCst);
                    (n % 35 + 1) as f64 / 36.0
                }),
            })
            .is_ok()
        );
        let _guard = ProductionGuard;
        assert_eq!(math_random(), 1.0 / 36.0);
        assert_eq!(math_random(), 2.0 / 36.0);
        assert!(
            install_production(Production {
                timers: Arc::new(FakeTimers::new()),
                exit: Arc::new(|_| {}),
                random: Arc::new(|| 0.5),
            })
            .is_err(),
            "a second install is refused"
        );
        assert_eq!(
            math_random(),
            3.0 / 36.0,
            "the first source stays installed"
        );
        assert_eq!(draws.load(Ordering::SeqCst), 3);
    }
}
