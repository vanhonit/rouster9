//! The impure seams of `base.js` and `default.js`, injected (ADR-042): the clock (`Date.now()`),
//! the debug log (`dbg`), the request logger (`log?.debug?.(...)`), `randomUUID()`,
//! `isClaudeTlsReady()`, and the two timer shapes of the source: `setTimeout` / `clearTimeout` on
//! a handle (the connect timer) and `await new Promise(resolve => setTimeout(resolve, ms))` (the
//! retry wait). The harness probe records each; production reads the real clock, prints through
//! the debug log of the shared crate and sleeps on tokio time.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};

/// A callback the timer runs when it fires (`connectCtrl.abort(...)`).
pub type OnFire = Box<dyn FnOnce() + Send + 'static>;

pub trait Hooks: Send {
    /// `Date.now()`: milliseconds since the epoch, as JS prints them (an integer).
    fn now_ms(&mut self) -> f64;

    /// `dbg(tag, msg)` of `utils/debugLog.js` (dev mode: the message is already formatted).
    fn dbg(&mut self, tag: &str, msg: &str);

    /// `log?.debug?.(tag, msg)`, `log?.info?.(...)`, `log?.warn?.(...)`, `log?.error?.(...)`.
    fn log(&mut self, level: &str, tag: &str, msg: &str);

    /// `randomUUID()` of `node:crypto`.
    fn random_uuid(&mut self) -> String;

    /// `isClaudeTlsReady()` of `services/claudeTlsClient.js` (ADR-009's feature).
    fn tls_ready(&mut self) -> bool;

    /// `setTimeout(onFire, ms)`: returns the handle `clearTimeout` takes.
    fn set_timer(&mut self, ms: f64, on_fire: OnFire) -> u64;

    /// `clearTimeout(handle)`: no-op when the timer already fired.
    fn clear_timer(&mut self, handle: u64);

    /// `await new Promise(resolve => setTimeout(resolve, ms))`.
    fn sleep(&mut self, ms: f64) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// Node's `setTimeout` delay rule: a number below 1, above 2^31 - 1, NaN or not a number at all
/// becomes 1 ms; a fraction is truncated.
pub fn node_timeout_ms(delay: f64) -> u64 {
    if delay.is_nan() || delay < 1.0 || delay > 2_147_483_647.0 {
        return 1;
    }
    delay.trunc() as u64
}

/// mulberry32, the generator of `rust-anything`'s clock pin and of `nr-xlate-shared`'s `rng.rs`,
/// seeded per run: the harness seeds the ORIGINAL's `Math.random` the same way, and
/// `randomUUID()` draws its 16 bytes from it exactly as `rust/testkit/crypto-random-shim.mjs`
/// does (`Math.floor(Math.random() * 256)`, version and variant bits set, lowercase hex).
#[derive(Clone)]
pub struct Rng {
    state: u32,
}

impl Rng {
    pub fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    /// The next 32 bits, as the pin's generator computes them.
    pub fn next_u32(&mut self) -> u32 {
        self.state = self.state.wrapping_add(0x6D2B_79F5);
        let mut t = (self.state ^ (self.state >> 15)).wrapping_mul(self.state | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        t ^ (t >> 14)
    }

    /// `Math.random()`: a float in `[0, 1)`.
    pub fn random(&mut self) -> f64 {
        f64::from(self.next_u32()) / 4_294_967_296.0
    }

    /// `randomUUID()` of the crypto shim: 16 bytes `floor(random * 256)`.
    pub fn uuid_v4(&mut self) -> String {
        let mut bytes = [0u8; 16];
        for byte in &mut bytes {
            *byte = (self.random() * 256.0).floor() as u8;
        }
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        )
    }
}

static NEXT_TIMER_ID: AtomicU64 = AtomicU64::new(1);

/// A fresh timer handle id for implementations of `Hooks::set_timer` (1, 2, 3, ... as the Node
/// harness numbers its fake timers).
pub fn next_timer_id() -> u64 {
    NEXT_TIMER_ID.fetch_add(1, Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_timeout_rule() {
        assert_eq!(node_timeout_ms(0.0), 1);
        assert_eq!(node_timeout_ms(-5.0), 1);
        assert_eq!(node_timeout_ms(f64::NAN), 1);
        assert_eq!(node_timeout_ms(1_500.7), 1_500);
        assert_eq!(node_timeout_ms(2_147_483_647.0), 2_147_483_647);
        assert_eq!(node_timeout_ms(2_147_483_648.0), 1);
    }

    #[test]
    fn the_uuid_follows_the_crypto_shim() {
        // The check value of rust/testkit/crypto-random-shim.mjs under the recorder's pin: seed 1.
        let mut rng = Rng::new(1);
        assert_eq!(rng.uuid_v4(), "a00087fb-f747-4cb8-adfe-747d23673f27");
    }

    #[test]
    fn mulberry32_first_draws() {
        let mut rng = Rng::new(20261214);
        let first = rng.random();
        assert!((0.0..1.0).contains(&first));
        let mut again = Rng::new(20261214);
        assert_eq!(again.random(), first);
    }
}
