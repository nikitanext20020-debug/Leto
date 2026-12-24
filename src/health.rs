//! A single slow packet isn't a reason to interrupt the user's connection.
use std::time::{Duration, Instant};
#[derive(Default)]
pub struct Health {
    baseline: Option<u32>,
    bad: u8,
    good: u8,
    silent: u8,
    last_search: Option<Instant>,
    pub last_ms: Option<u32>,
    pub last_at: Option<Instant>,
    pub offer: Option<(usize, u32)>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Stable,
    Recheck,
    Search,
    Degraded,
}
impl Health {
    pub fn reset(&mut self) {
        *self = Self::default()
    }
    pub fn record(&mut self, ms: Option<u32>, now: Instant) -> Action {
        self.last_ms = ms;
        self.last_at = Some(now);
        self.silent = if ms.is_none() {
            self.silent.saturating_add(1)
        } else {
            0
        };
        let reference = self.baseline.unwrap_or(500);
        let slow = ms.is_none_or(|t| {
            t >= 1200 || (t > reference.saturating_mul(2) && t > reference.saturating_add(180))
        });
        if !slow {
            self.baseline = ms.map(|m| self.baseline.map_or(m, |v| (v * 7 + m) / 8));
            self.bad = 0;
            self.good = self.good.saturating_add(1);
            self.offer = None;
            return Action::Stable;
        }
        self.good = 0;
        self.bad = self.bad.saturating_add(1);
        if self.bad == 1 || self.silent == 1 {
            return Action::Recheck;
        }
        let pause = if self.silent > 0 { 180 } else { 600 };
        if self.silent == 2
            || self
                .last_search
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(pause))
        {
            self.last_search = Some(now);
            self.offer = None;
            Action::Search
        } else {
            Action::Degraded
        }
    }
    /// A steady connection is checked half as often, but never less than
    /// every five minutes unless the user asked for a longer interval.
    pub fn interval(&self, chosen: u32) -> u32 {
        if self.good < 3 {
            chosen
        } else {
            (chosen * 2).min(chosen.max(300))
        }
    }
    pub fn suggest(&mut self, choices: &[(usize, u32)]) -> bool {
        self.offer = choices
            .iter()
            .copied()
            .filter(|&(_, ms)| {
                self.last_ms
                    .is_none_or(|old| ms + 100 < old && ms * 4 <= old * 3)
            })
            .min_by_key(|&(_, ms)| ms);
        self.offer.is_some()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn avoids_flapping_and_throttles() {
        let mut h = Health::default();
        let t = Instant::now();
        assert_eq!(h.record(Some(120), t), Action::Stable);
        assert_eq!(h.record(Some(690), t), Action::Recheck);
        assert_eq!(h.record(Some(125), t), Action::Stable);
        assert_eq!(h.record(None, t), Action::Recheck);
        assert_eq!(h.record(Some(620), t), Action::Search);
        assert!(!h.suggest(&[(1, 510)]));
        assert!(h.suggest(&[(1, 400), (2, 195), (3, 350)]));
        assert_eq!(h.offer, Some((2, 195)));
        assert_eq!(h.record(None, t), Action::Recheck);
        assert_eq!(h.record(Some(620), t), Action::Degraded);
        assert_eq!(h.record(Some(126), t), Action::Stable);
        assert_eq!(h.offer, None);
        assert_eq!(h.record(None, t), Action::Recheck);
        assert_eq!(h.record(None, t + Duration::from_secs(601)), Action::Search);
    }
    #[test]
    fn silence_is_searched_at_once_and_repeated_slowly() {
        let mut h = Health::default();
        let t = Instant::now();
        assert_eq!(h.record(Some(1500), t), Action::Recheck);
        assert_eq!(h.record(Some(1500), t), Action::Search);
        assert_eq!(h.record(None, t), Action::Recheck);
        assert_eq!(h.record(None, t), Action::Search);
        assert_eq!(h.record(None, t), Action::Degraded);
        assert_eq!(h.record(None, t + Duration::from_secs(180)), Action::Search);
    }
    #[test]
    fn steady_connection_is_checked_less() {
        let mut h = Health::default();
        let t = Instant::now();
        for _ in 0..2 {
            h.record(Some(100), t);
        }
        assert_eq!(h.interval(90), 90);
        h.record(Some(100), t);
        assert_eq!(h.interval(90), 180);
        assert_eq!(h.interval(200), 300);
        assert_eq!(h.interval(1800), 1800);
        h.record(None, t);
        assert_eq!(h.interval(90), 90);
    }
}
