//! Speed of running transfers, measured from the progress the daemon reports.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// Speed is the average over this long, so the text stays calm.
const WINDOW: Duration = Duration::from_secs(4);
/// Before this, a speed would be a guess.
const WARM_UP: Duration = Duration::from_millis(900);
/// How often the shown number may change.
const HOLD: Duration = Duration::from_millis(900);

#[derive(Default)]
pub struct Rates(HashMap<String, Track>);

#[derive(Default)]
struct Track {
    points: VecDeque<(Instant, u64)>,
    shown: Option<(Instant, u64)>,
}

impl Rates {
    /// Notes the progress of all running transfers; the others are forgotten.
    pub fn observe<'a>(&mut self, running: impl Iterator<Item = (&'a str, u64)>, now: Instant) {
        let mut old = std::mem::take(&mut self.0);
        for (id, done) in running {
            let mut track = old.remove(id).unwrap_or_default();
            track.add(done, now);
            self.0.insert(id.to_owned(), track);
        }
    }

    /// Bytes per second. `None` while it is unknown or nothing moves.
    pub fn per_second(&self, id: &str) -> Option<u64> {
        self.0.get(id)?.shown.map(|(_, rate)| rate).filter(|rate| *rate > 0)
    }
}

impl Track {
    fn add(&mut self, done: u64, now: Instant) {
        if self.points.back().is_some_and(|(_, last)| done < *last) {
            *self = Self::default(); // started again from the beginning
        }
        self.points.push_back((now, done));
        // Keep one point older than the window, so a slow transfer still has a start to measure from.
        while self.points.get(1).is_some_and(|(at, _)| now.duration_since(*at) >= WINDOW) {
            self.points.pop_front();
        }
        let Some((start, before)) = self.points.front().copied() else { return };
        let span = now.duration_since(start);
        let holding = self.shown.is_some_and(|(at, rate)| rate > 0 && now.duration_since(at) < HOLD);
        if span < WARM_UP || holding {
            return;
        }
        let rate = u128::from(done - before) * 1000 / span.as_millis().max(1);
        self.shown = Some((now, u64::try_from(rate).unwrap_or(u64::MAX)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(rates: &mut Rates, start: Instant, ms: u64, done: u64) {
        rates.observe([("a", done)].into_iter(), start + Duration::from_millis(ms));
    }

    #[test]
    fn steady_speed() {
        let (mut rates, start) = (Rates::default(), Instant::now());
        feed(&mut rates, start, 0, 0);
        feed(&mut rates, start, 500, 5_000);
        assert_eq!(rates.per_second("a"), None);
        for step in 2..40 {
            feed(&mut rates, start, step * 500, step * 5_000);
        }
        assert_eq!(rates.per_second("a"), Some(10_000));
    }

    #[test]
    fn a_stall_ends_the_speed_and_a_restart_measures_again() {
        let (mut rates, start) = (Rates::default(), Instant::now());
        for step in 0..=4 {
            feed(&mut rates, start, step * 1000, step * 1_000);
        }
        assert!(rates.per_second("a").is_some());
        for step in 5..=10 {
            feed(&mut rates, start, step * 1000, 4_000);
        }
        assert_eq!(rates.per_second("a"), None);
        feed(&mut rates, start, 11_000, 0);
        assert_eq!(rates.per_second("a"), None);
    }

    #[test]
    fn finished_transfers_are_forgotten() {
        let (mut rates, start) = (Rates::default(), Instant::now());
        feed(&mut rates, start, 0, 0);
        rates.observe(std::iter::empty(), start);
        assert!(rates.0.is_empty());
    }
}
