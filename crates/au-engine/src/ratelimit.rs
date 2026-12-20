//! Schreibratenbegrenzung über eine Hierarchie von Token-Buckets.
//!
//! Jede Ebene (global → Eingangsordner → Archiv) besitzt einen eigenen
//! [`TokenBucket`]. Ein Job hält einen [`RateLimiter`] mit den Buckets seiner
//! Ebenen und ruft vor jedem Schreibvorgang [`RateLimiter::acquire`] auf. Die
//! Bytes werden in **allen** Buckets gebucht; gewartet wird so lange, wie der
//! langsamste Bucket verlangt. Damit gilt das globale Limit für die Summe
//! aller Jobs, das Ordner-Limit für alle Jobs eines Ordners und das
//! Archiv-Limit für einen einzelnen Job.
//!
//! Buckets arbeiten mit „Schulden“: Eine Buchung größer als der Vorrat ist
//! erlaubt, der Vorrat wird negativ, und die Wartezeit ergibt sich aus der
//! Schuld geteilt durch die Rate. So funktionieren auch Blöcke, die größer
//! als der Burst sind. Raten lassen sich zur Laufzeit ändern
//! ([`TokenBucket::set_rate`]); `None` bzw. `0` bedeutet unbegrenzt.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Längste einzelne Schlafphase in [`RateLimiter::acquire`]; danach werden
/// Abbruch und Ratenänderungen erneut geprüft.
const MAX_SLEEP_SLICE: Duration = Duration::from_millis(100);

/// Anteil einer Sekunde, der als Burst angespart werden darf.
const BURST_SECONDS: f64 = 0.25;
/// Mindest-Burst in Bytes.
const MIN_BURST: f64 = 64.0 * 1024.0;

#[derive(Debug)]
struct BucketState {
    rate: Option<u64>,
    tokens: f64,
    last: Instant,
}

impl BucketState {
    fn burst(rate: u64) -> f64 {
        (rate as f64 * BURST_SECONDS).max(MIN_BURST)
    }

    fn refill(&mut self, now: Instant) {
        if let Some(rate) = self.rate {
            let dt = now.saturating_duration_since(self.last).as_secs_f64();
            self.tokens = (self.tokens + dt * rate as f64).min(Self::burst(rate));
        }
        self.last = self.last.max(now);
    }
}

/// Ein Token-Bucket (Bytes pro Sekunde), threadsicher.
#[derive(Debug)]
pub struct TokenBucket {
    state: Mutex<BucketState>,
}

fn normalize(rate: Option<u64>) -> Option<u64> {
    rate.filter(|&r| r > 0)
}

impl TokenBucket {
    /// Neuer Bucket; `None`/`Some(0)` = unbegrenzt. Startet mit leerem
    /// Vorrat, damit auch kurze Messungen die Rate einhalten.
    pub fn new(rate: Option<u64>) -> Self {
        Self {
            state: Mutex::new(BucketState {
                rate: normalize(rate),
                tokens: 0.0,
                last: Instant::now(),
            }),
        }
    }

    /// Neuer Bucket hinter einem `Arc`.
    pub fn shared(rate: Option<u64>) -> Arc<Self> {
        Arc::new(Self::new(rate))
    }

    fn lock(&self) -> MutexGuard<'_, BucketState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Aktuelle Rate (`None` = unbegrenzt).
    pub fn rate(&self) -> Option<u64> {
        self.lock().rate
    }

    /// Ändert die Rate. Eine bestehende Schuld bleibt erhalten, wird aber
    /// beim Wechsel auf „unbegrenzt“ erlassen.
    pub fn set_rate(&self, rate: Option<u64>) {
        let mut s = self.lock();
        let now = Instant::now();
        s.refill(now);
        s.rate = normalize(rate);
        match s.rate {
            None => s.tokens = 0.0,
            Some(r) => s.tokens = s.tokens.min(BucketState::burst(r)),
        }
    }

    /// Bucht `n` Bytes zum Zeitpunkt `now` und liefert die Wartezeit, bis
    /// die Buchung durch die Rate gedeckt ist.
    pub fn reserve_at(&self, n: u64, now: Instant) -> Duration {
        let mut s = self.lock();
        let Some(rate) = s.rate else {
            return Duration::ZERO;
        };
        s.refill(now);
        s.tokens -= n as f64;
        if s.tokens >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-s.tokens / rate as f64)
        }
    }

    /// Wie [`TokenBucket::reserve_at`] mit „jetzt“.
    pub fn reserve(&self, n: u64) -> Duration {
        self.reserve_at(n, Instant::now())
    }

    /// Wartezeit bis zur Deckung der aktuellen Schuld (ohne neue Buchung).
    fn pending_at(&self, now: Instant) -> Duration {
        let mut s = self.lock();
        let Some(rate) = s.rate else {
            return Duration::ZERO;
        };
        s.refill(now);
        if s.tokens >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-s.tokens / rate as f64)
        }
    }
}

/// Kette von Buckets (z. B. global → Ordner → Archiv) für einen Job.
#[derive(Debug, Clone, Default)]
pub struct RateLimiter {
    buckets: Vec<Arc<TokenBucket>>,
}

impl RateLimiter {
    /// Begrenzer über die angegebenen Buckets.
    pub fn new(buckets: Vec<Arc<TokenBucket>>) -> Self {
        Self { buckets }
    }

    /// Unbegrenzt.
    pub fn unlimited() -> Self {
        Self::default()
    }

    /// Ist mindestens ein Bucket begrenzt?
    pub fn is_limited(&self) -> bool {
        self.buckets.iter().any(|b| b.rate().is_some())
    }

    /// Bucht `n` Bytes in allen Buckets und wartet, bis die Rate es erlaubt.
    /// Geschlafen wird in kurzen Scheiben; liefert `abort()` zwischendurch
    /// `true`, kehrt die Funktion sofort zurück (Ergebnis `false`).
    pub fn acquire(&self, n: u64, abort: &dyn Fn() -> bool) -> bool {
        if self.buckets.is_empty() {
            return true;
        }
        let now = Instant::now();
        let mut wait = Duration::ZERO;
        for b in &self.buckets {
            wait = wait.max(b.reserve_at(n, now));
        }
        while !wait.is_zero() {
            if abort() {
                return false;
            }
            std::thread::sleep(wait.min(MAX_SLEEP_SLICE));
            // Neu berechnen: Raten können sich geändert haben.
            let now = Instant::now();
            wait = self
                .buckets
                .iter()
                .map(|b| b.pending_at(now))
                .max()
                .unwrap_or_default();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(d: Duration) -> u128 {
        d.as_millis()
    }

    #[test]
    fn unlimited_never_waits() {
        let b = TokenBucket::new(None);
        assert_eq!(b.reserve(u64::MAX / 2), Duration::ZERO);
        let b = TokenBucket::new(Some(0));
        assert_eq!(b.rate(), None);
        assert_eq!(b.reserve(1 << 40), Duration::ZERO);
    }

    #[test]
    fn debt_gives_wait_time_deterministic() {
        let b = TokenBucket::new(Some(1000));
        let t0 = b.lock().last;
        // leerer Vorrat: 500 Bytes ⇒ 0,5 s
        assert_eq!(ms(b.reserve_at(500, t0)), 500);
        // weitere 500 Bytes sofort ⇒ Schuld 1000 ⇒ 1 s
        assert_eq!(ms(b.reserve_at(500, t0)), 1000);
        // 1 s später ist die Schuld getilgt
        assert_eq!(b.reserve_at(0, t0 + Duration::from_secs(1)), Duration::ZERO);
        // Burst ist gedeckelt (max(rate*0,25, 64 KiB) = 64 KiB)
        let later = t0 + Duration::from_secs(1000);
        assert_eq!(b.reserve_at(65_536, later), Duration::ZERO);
        assert_eq!(ms(b.reserve_at(1000, later)), 1000);
    }

    #[test]
    fn set_rate_changes_and_forgives_debt_when_unlimited() {
        let b = TokenBucket::new(Some(100));
        let t0 = b.lock().last;
        assert!(b.reserve_at(10_000, t0) > Duration::from_secs(50));
        b.set_rate(None);
        assert_eq!(b.reserve(10_000), Duration::ZERO);
        b.set_rate(Some(1_000_000));
        assert_eq!(b.rate(), Some(1_000_000));
    }

    #[test]
    fn limiter_hierarchy_uses_slowest_bucket() {
        let global = TokenBucket::shared(Some(1_000));
        let dir = TokenBucket::shared(Some(1_000_000));
        let arch = TokenBucket::shared(None);
        let now = Instant::now();
        let waits: Vec<_> = [&global, &dir, &arch]
            .iter()
            .map(|b| b.reserve_at(2_000, now))
            .collect();
        assert!(waits[0] >= Duration::from_millis(1900));
        assert!(waits[1] < Duration::from_millis(10));
        assert_eq!(waits[2], Duration::ZERO);
        let l = RateLimiter::new(vec![global, dir, arch]);
        assert!(l.is_limited());
        assert!(!RateLimiter::unlimited().is_limited());
    }

    #[test]
    fn acquire_throttles_measurably() {
        // 8 MiB/s, 4 MiB in 64-KiB-Blöcken ⇒ ≈ 0,5 s.
        let l = RateLimiter::new(vec![TokenBucket::shared(Some(8 << 20))]);
        let start = Instant::now();
        for _ in 0..64 {
            assert!(l.acquire(64 * 1024, &|| false));
        }
        let el = start.elapsed();
        assert!(el >= Duration::from_millis(400), "{el:?}");
        assert!(el < Duration::from_secs(3), "{el:?}");
    }

    #[test]
    fn shared_global_bucket_limits_sum_of_jobs() {
        let global = TokenBucket::shared(Some(4 << 20));
        let start = Instant::now();
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let l = RateLimiter::new(vec![global.clone(), TokenBucket::shared(None)]);
                std::thread::spawn(move || {
                    for _ in 0..16 {
                        l.acquire(64 * 1024, &|| false);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        // 2 MiB gesamt bei 4 MiB/s ⇒ ≈ 0,5 s
        let el = start.elapsed();
        assert!(el >= Duration::from_millis(400), "{el:?}");
    }

    #[test]
    fn acquire_aborts_quickly() {
        let l = RateLimiter::new(vec![TokenBucket::shared(Some(1))]);
        let start = Instant::now();
        assert!(!l.acquire(1_000_000, &|| true));
        assert!(start.elapsed() < Duration::from_millis(200));
    }

    #[test]
    fn rate_change_during_wait_takes_effect() {
        let b = TokenBucket::shared(Some(10));
        let l = RateLimiter::new(vec![b.clone()]);
        let b2 = b.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            b2.set_rate(None);
        });
        let start = Instant::now();
        assert!(l.acquire(1_000_000, &|| false)); // wären 100 000 s
        assert!(start.elapsed() < Duration::from_secs(2));
        t.join().unwrap();
    }
}
