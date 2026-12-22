use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

pub struct RateLimiter {
    max_attempts: u32,
    window: Duration,
    attempts: Mutex<HashMap<IpAddr, Window>>,
}

struct Window {
    started_at: Instant,
    attempts: u32,
}

impl RateLimiter {
    #[must_use]
    pub fn new(max_attempts: u32, window: Duration) -> Self {
        Self {
            max_attempts,
            window,
            attempts: Mutex::default(),
        }
    }

    pub fn try_acquire(&self, address: IpAddr) -> bool {
        self.try_acquire_at(address, Instant::now())
    }

    fn try_acquire_at(&self, address: IpAddr, now: Instant) -> bool {
        let mut windows = self.attempts.lock().unwrap_or_else(PoisonError::into_inner);
        windows.retain(|_, window| now.duration_since(window.started_at) < self.window);
        let window = windows.entry(address).or_insert(Window {
            started_at: now,
            attempts: 0,
        });
        window.attempts = window.attempts.saturating_add(1);
        window.attempts <= self.max_attempts
    }
}

#[cfg(test)]
mod tests {
    use super::RateLimiter;
    use std::{
        net::{IpAddr, Ipv4Addr},
        time::{Duration, Instant},
    };

    #[test]
    fn blocks_after_the_limit_and_recovers_after_the_window() {
        let limiter = RateLimiter::new(2, Duration::from_secs(60));
        let address = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let other = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));
        let start = Instant::now();
        assert!(limiter.try_acquire_at(address, start));
        assert!(limiter.try_acquire_at(address, start));
        assert!(!limiter.try_acquire_at(address, start));
        assert!(limiter.try_acquire_at(other, start));
        assert!(limiter.try_acquire_at(address, start + Duration::from_secs(61)));
    }
}
