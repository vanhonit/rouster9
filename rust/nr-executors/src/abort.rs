//! `AbortController` / `AbortSignal` as `base.js` uses them: `connectCtrl.abort(reason)`,
//! `AbortSignal.any([signal, connectCtrl.signal])`, `signal.aborted`, `signal.reason` and the
//! identity test `mergedSignal.reason === connectCtrl.signal.reason` (the same reason OBJECT, so
//! each abort carries the id of the controller that made it).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::error::ExecError;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct SignalInner {
    id: u64,
    aborted: AtomicBool,
    reason: Mutex<Option<(u64, ExecError)>>,
    notify: Notify,
    observers: Mutex<Vec<std::sync::Weak<SignalInner>>>,
    linked_sources: Mutex<Vec<Arc<SignalInner>>>,
}

/// A signal that is aborted once, with a reason.
#[derive(Clone)]
pub struct AbortSignal {
    inner: Arc<SignalInner>,
}

impl AbortSignal {
    fn new() -> Self {
        Self {
            inner: Arc::new(SignalInner {
                id: NEXT_ID.fetch_add(1, Ordering::SeqCst),
                aborted: AtomicBool::new(false),
                reason: Mutex::new(None),
                notify: Notify::new(),
                observers: Mutex::new(Vec::new()),
                linked_sources: Mutex::new(Vec::new()),
            }),
        }
    }

    pub fn aborted(&self) -> bool {
        self.inner.aborted.load(Ordering::SeqCst)
    }

    /// `signal.reason`: `undefined` (None) while the signal is pending.
    pub fn reason(&self) -> Option<ExecError> {
        self.reason_with_origin().map(|(_, reason)| reason)
    }

    /// The reason and the id of the controller whose abort fired it (JS identity of the reason).
    pub fn reason_with_origin(&self) -> Option<(u64, ExecError)> {
        self.inner
            .reason
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Resolves once the signal is aborted (at once when it already is). Register the waiter
    /// before observing `aborted`: `Notify::notify_waiters()` does not retain a permit, so the
    /// old check-then-wait sequence could lose an abort between those two operations.
    pub async fn wait_aborted(&self) {
        let notified = self.inner.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.aborted() {
            return;
        }
        notified.await;
    }

    /// The id of this signal's controller: the identity behind `mergedSignal.reason ===
    /// connectCtrl.signal.reason`.
    pub fn id(&self) -> u64 {
        self.inner.id
    }

    fn abort(&self, reason: ExecError) {
        let origin = self.inner.id;
        {
            let mut slot = self
                .inner
                .reason
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if slot.is_some() {
                return;
            }
            *slot = Some((origin, reason.clone()));
        }
        self.inner.aborted.store(true, Ordering::SeqCst);
        self.inner.notify.notify_waiters();
        self.notify_observers(origin, reason);
    }

    /// `AbortSignal.any([a, b])`: aborted when either source is, with that source's reason and
    /// origin. Sources retain weak links to the merged signal, so abort propagation is synchronous
    /// and does not leave one waiting task per source alive.
    pub fn any(sources: &[AbortSignal]) -> AbortSignal {
        let merged = AbortSignal::new();
        let merged_inner = Arc::downgrade(&merged.inner);
        for source in sources {
            merged
                .inner
                .linked_sources
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .push(source.inner.clone());
            if let Some((origin, reason)) = source.add_observer(merged_inner.clone()) {
                merged.abort_from(origin, reason);
                break;
            }
        }
        merged
    }

    fn add_observer(&self, observer: std::sync::Weak<SignalInner>) -> Option<(u64, ExecError)> {
        let mut observers = self
            .inner
            .observers
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let reason = self
            .inner
            .reason
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(value) = reason.clone() {
            return Some(value);
        }
        observers.push(observer);
        None
    }

    #[cfg(test)]
    fn observer_count(&self) -> usize {
        self.inner
            .observers
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .len()
    }

    fn notify_observers(&self, origin: u64, reason: ExecError) {
        let sources = self
            .inner
            .linked_sources
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .drain(..)
            .collect::<Vec<_>>();
        for source in sources {
            source
                .observers
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .retain(|observer| {
                    observer
                        .upgrade()
                        .is_some_and(|observer| !Arc::ptr_eq(&observer, &self.inner))
                });
        }
        let observers = self
            .inner
            .observers
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .drain(..)
            .filter_map(|observer| observer.upgrade())
            .collect::<Vec<_>>();
        for observer in observers {
            AbortSignal { inner: observer }.abort_from(origin, reason.clone());
        }
    }

    fn abort_from(&self, origin: u64, reason: ExecError) {
        {
            let mut slot = self
                .inner
                .reason
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if slot.is_some() {
                return;
            }
            *slot = Some((origin, reason.clone()));
        }
        self.inner.aborted.store(true, Ordering::SeqCst);
        self.inner.notify.notify_waiters();
        self.notify_observers(origin, reason);
    }
}

/// `new AbortController()`.
#[derive(Clone)]
pub struct AbortController {
    signal: AbortSignal,
}

impl Default for AbortController {
    fn default() -> Self {
        Self::new()
    }
}

impl AbortController {
    pub fn new() -> Self {
        Self {
            signal: AbortSignal::new(),
        }
    }

    pub fn signal(&self) -> AbortSignal {
        self.signal.clone()
    }

    /// The id of this controller's signal.
    pub fn id(&self) -> u64 {
        self.signal.id()
    }

    /// `controller.abort(reason)`: the second call does nothing.
    pub fn abort(&self, reason: ExecError) {
        self.signal.abort(reason);
    }

    /// `controller.abort()` without a reason: a DOMException `AbortError`, as the platform makes it.
    pub fn abort_default(&self) {
        self.signal
            .abort(ExecError::abort("This operation was aborted"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn abort_before_wait_returns_immediately() {
        let controller = AbortController::new();
        let signal = controller.signal();
        controller.abort(ExecError::error("already aborted"));
        signal.wait_aborted().await;
        assert_eq!(signal.reason(), Some(ExecError::error("already aborted")));
    }

    #[tokio::test]
    async fn abort_racing_wait_registration_is_not_lost() {
        let controller = AbortController::new();
        let signal = controller.signal();
        let waiter = {
            let signal = signal.clone();
            tokio::spawn(async move { signal.wait_aborted().await })
        };
        controller.abort(ExecError::error("racing abort"));
        waiter.await.unwrap();
        assert!(signal.aborted());
    }

    #[tokio::test]
    async fn abort_sets_the_reason_once_and_notifies_waiters() {
        let controller = AbortController::new();
        let signal = controller.signal();
        assert!(!signal.aborted());
        assert_eq!(signal.reason(), None);
        let waiter = {
            let signal = signal.clone();
            tokio::spawn(async move { signal.wait_aborted().await })
        };
        tokio::task::yield_now().await;
        controller.abort(ExecError::error("first"));
        controller.abort(ExecError::error("second"));
        waiter.await.unwrap();
        assert_eq!(signal.reason(), Some(ExecError::error("first")));
    }

    #[tokio::test]
    async fn any_takes_the_first_reason_and_its_origin() {
        let a = AbortController::new();
        let b = AbortController::new();
        let merged = AbortSignal::any(&[a.signal(), b.signal()]);
        b.abort(ExecError::error("from b"));
        merged.wait_aborted().await;
        let (origin, reason) = merged.reason_with_origin().unwrap();
        assert_eq!(reason, ExecError::error("from b"));
        assert_eq!(
            Some(origin),
            b.signal().reason_with_origin().map(|(id, _)| id)
        );
        assert_ne!(
            Some(origin),
            a.signal().reason_with_origin().map(|(id, _)| id)
        );
    }

    #[tokio::test]
    async fn any_cleans_up_all_observers_after_one_source_aborts() {
        let a = AbortController::new();
        let b = AbortController::new();
        let merged = AbortSignal::any(&[a.signal(), b.signal()]);
        assert_eq!(a.signal().observer_count(), 1);
        assert_eq!(b.signal().observer_count(), 1);
        a.abort(ExecError::error("from a"));
        merged.wait_aborted().await;
        assert_eq!(a.signal().observer_count(), 0);
        assert_eq!(b.signal().observer_count(), 0);
        assert_eq!(merged.reason(), Some(ExecError::error("from a")));
    }
}
