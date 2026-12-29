//! Límite de intentos fallidos por clave (por ejemplo, el usuario que intenta entrar).
//!
//! Tras `max_failures` fallas dentro de `window`, la clave queda bloqueada durante `lockout`.
//! Un acceso exitoso borra su historial. Vive en memoria del proceso: con más de una réplica
//! cada una lleva su propia cuenta (ver `informes/final.md`, Fase 5).

use std::collections::HashMap;
use std::time::{Duration, Instant};

struct Record {
    failures: u32,
    window_start: Instant,
    locked_until: Option<Instant>,
}

pub(crate) struct AttemptLimiter {
    max_failures: u32,
    window: Duration,
    lockout: Duration,
    records: HashMap<String, Record>,
}

impl AttemptLimiter {
    pub(crate) fn new(max_failures: u32, window: Duration, lockout: Duration) -> Self {
        Self {
            max_failures,
            window,
            lockout,
            records: HashMap::new(),
        }
    }

    /// `Ok` si la clave puede intentar. `Err` con el tiempo que falta para desbloquearla.
    pub(crate) fn check(&self, key: &str, now: Instant) -> Result<(), Duration> {
        match self.records.get(key).and_then(|record| record.locked_until) {
            Some(until) if until > now => Err(until - now),
            _ => Ok(()),
        }
    }

    pub(crate) fn record_failure(&mut self, key: &str, now: Instant) {
        self.forget_expired(now);
        let window = self.window;
        let record = self.records.entry(key.to_string()).or_insert(Record {
            failures: 0,
            window_start: now,
            locked_until: None,
        });
        if now.duration_since(record.window_start) > window {
            record.failures = 0;
            record.window_start = now;
        }
        record.failures += 1;
        if record.failures >= self.max_failures {
            record.locked_until = Some(now + self.lockout);
            record.failures = 0;
            record.window_start = now;
        }
    }

    pub(crate) fn record_success(&mut self, key: &str) {
        self.records.remove(key);
    }

    /// Quita las claves cuyo bloqueo ya venció o cuya ventana de fallas ya no cuenta, así la
    /// memoria no crece con cada usuario que alguna vez se equivocó.
    fn forget_expired(&mut self, now: Instant) {
        let window = self.window;
        self.records.retain(|_, record| match record.locked_until {
            Some(until) => until > now,
            None => now.duration_since(record.window_start) <= window,
        });
    }

    #[cfg(test)]
    fn tracked_keys(&self) -> usize {
        self.records.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    fn limiter() -> AttemptLimiter {
        AttemptLimiter::new(3, 15 * MINUTE, 10 * MINUTE)
    }

    #[test]
    fn locks_after_max_failures_and_reports_remaining_time() {
        let mut limiter = limiter();
        let start = Instant::now();
        limiter.record_failure("ana", start);
        limiter.record_failure("ana", start);
        assert!(limiter.check("ana", start).is_ok());

        limiter.record_failure("ana", start);
        let remaining = limiter.check("ana", start + MINUTE).unwrap_err();
        assert_eq!(remaining, 9 * MINUTE);
    }

    #[test]
    fn lock_expires_after_lockout() {
        let mut limiter = limiter();
        let start = Instant::now();
        for _ in 0..3 {
            limiter.record_failure("ana", start);
        }
        assert!(limiter.check("ana", start + 9 * MINUTE).is_err());
        assert!(limiter.check("ana", start + 10 * MINUTE).is_ok());
    }

    #[test]
    fn failures_outside_the_window_do_not_add_up() {
        let mut limiter = limiter();
        let start = Instant::now();
        limiter.record_failure("ana", start);
        limiter.record_failure("ana", start);
        let later = start + 16 * MINUTE;
        limiter.record_failure("ana", later);
        assert!(limiter.check("ana", later).is_ok());
    }

    #[test]
    fn success_clears_the_history() {
        let mut limiter = limiter();
        let now = Instant::now();
        limiter.record_failure("ana", now);
        limiter.record_failure("ana", now);
        limiter.record_success("ana");
        limiter.record_failure("ana", now);
        assert!(limiter.check("ana", now).is_ok());
    }

    #[test]
    fn keys_are_independent() {
        let mut limiter = limiter();
        let now = Instant::now();
        for _ in 0..3 {
            limiter.record_failure("ana", now);
        }
        assert!(limiter.check("ana", now).is_err());
        assert!(limiter.check("juan", now).is_ok());
    }

    #[test]
    fn stale_keys_are_forgotten() {
        let mut limiter = limiter();
        let start = Instant::now();
        limiter.record_failure("ana", start);
        limiter.record_failure("juan", start);
        assert_eq!(limiter.tracked_keys(), 2);

        limiter.record_failure("luis", start + 20 * MINUTE);
        assert_eq!(limiter.tracked_keys(), 1);
    }
}
