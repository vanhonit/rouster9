//! Time, as the ported code reads it. The original calls `Date.now()` and `new Date()`; the
//! app uses [`SystemClock`], the test harness a deterministic clock so both sides of a
//! comparison see the same instants.

/// A clock. `date_now` is `Date.now()`, `new_date` is `new Date()` (the instant it holds).
pub trait Clock: Send + Sync {
    fn date_now(&self) -> i64;
    /// The instant without a tick (the deterministic runtime positions the clock with it).
    fn raw_now(&self) -> i64 {
        self.date_now()
    }
    /// Moves the clock (only the deterministic clock can).
    fn set_now(&self, _value: i64) {}
    fn new_date(&self) -> i64 {
        self.date_now()
    }
}

pub struct FakeClock {
    now: std::sync::atomic::AtomicI64,
    tick: i64,
}

impl FakeClock {
    pub fn new(start: i64, tick: i64) -> Self {
        Self {
            now: std::sync::atomic::AtomicI64::new(start),
            tick,
        }
    }
    pub fn raw(&self) -> i64 {
        self.now.load(std::sync::atomic::Ordering::SeqCst)
    }
    pub fn set_raw(&self, value: i64) {
        self.now.store(value, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn date_now(&self) -> i64 {
        let value = self
            .now
            .fetch_add(self.tick, std::sync::atomic::Ordering::SeqCst)
            + self.tick;
        debug_tick(value);
        value
    }
    fn raw_now(&self) -> i64 {
        self.raw()
    }
    fn set_now(&self, value: i64) {
        self.set_raw(value);
    }
}

/// `A3_DEBUG_CLOCK=1`: one `A3_TICK <ms> <n>: <function>` line per read on stderr, as the Node
/// probe prints them, so `a3-debug-clock.mjs` can line the reads of both sides up by call site.
fn debug_tick(value: i64) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| {
        std::env::var("A3_DEBUG_CLOCK")
            .map(|v| v == "1")
            .unwrap_or(false)
    }) {
        return;
    }
    let site = std::backtrace::Backtrace::force_capture()
        .to_string()
        .lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let digits = line.find(|c: char| !c.is_ascii_digit())?;
            let rest = line[digits..].strip_prefix(": ")?;
            let name = rest.split(' ').next()?;
            (name.starts_with("nr_db::") && !name.contains("clock::")).then_some(name)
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
        .unwrap_or_else(|| "?".to_string());
    eprintln!("A3_TICK {value} 0: {site}");
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn date_now(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }
}

/// `new Date(x).toISOString()`; `None` for an invalid date, where the original throws.
pub fn iso_of_instant(ms: i64) -> String {
    crate::js::iso_string(ms)
}
