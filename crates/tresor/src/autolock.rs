//! Inaktivitätssperre: merkt sich die letzte Aktivität und meldet, wann
//! gesperrt werden muss.

use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const DEFAULT_MINUTES: u32 = 15;
pub const MIN_MINUTES: u32 = 1;
pub const MAX_MINUTES: u32 = 24 * 60;

pub fn valid_minutes(m: u32) -> bool {
    (MIN_MINUTES..=MAX_MINUTES).contains(&m)
}

struct Inner {
    last_activity: Instant,
    timeout: Duration,
}

pub struct AutoLock {
    inner: Mutex<Inner>,
}

impl AutoLock {
    pub fn new(minutes: u32, now: Instant) -> Self {
        let minutes = if valid_minutes(minutes) {
            minutes
        } else {
            DEFAULT_MINUTES
        };
        AutoLock {
            inner: Mutex::new(Inner {
                last_activity: now,
                timeout: Duration::from_secs(u64::from(minutes) * 60),
            }),
        }
    }

    /// Nutzeraktivität melden.
    pub fn touch(&self, now: Instant) {
        let mut i = self.lock();
        if now > i.last_activity {
            i.last_activity = now;
        }
    }

    /// Neue Sperrzeit setzen. Ungültige Werte werden ignoriert (→ `false`).
    pub fn set_minutes(&self, minutes: u32) -> bool {
        if !valid_minutes(minutes) {
            return false;
        }
        self.lock().timeout = Duration::from_secs(u64::from(minutes) * 60);
        true
    }

    pub fn minutes(&self) -> u32 {
        (self.lock().timeout.as_secs() / 60) as u32
    }

    /// Ist seit der letzten Aktivität die Sperrzeit abgelaufen?
    pub fn expired(&self, now: Instant) -> bool {
        let i = self.lock();
        now.saturating_duration_since(i.last_activity) >= i.timeout
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_15_minutes() {
        let a = AutoLock::new(DEFAULT_MINUTES, Instant::now());
        assert_eq!(a.minutes(), 15);
    }

    #[test]
    fn expires_after_timeout_and_touch_resets() {
        let t0 = Instant::now();
        let a = AutoLock::new(15, t0);
        assert!(!a.expired(t0 + Duration::from_secs(14 * 60 + 59)));
        assert!(a.expired(t0 + Duration::from_secs(15 * 60)));
        a.touch(t0 + Duration::from_secs(10 * 60));
        assert!(!a.expired(t0 + Duration::from_secs(15 * 60)));
        assert!(a.expired(t0 + Duration::from_secs(25 * 60)));
    }

    #[test]
    fn rejects_invalid_minutes() {
        let a = AutoLock::new(0, Instant::now());
        assert_eq!(a.minutes(), DEFAULT_MINUTES);
        assert!(!a.set_minutes(0));
        assert!(!a.set_minutes(MAX_MINUTES + 1));
        assert!(a.set_minutes(5));
        assert_eq!(a.minutes(), 5);
    }
}
