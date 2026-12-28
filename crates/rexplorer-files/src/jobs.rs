//! Operations under way, and the card that shows each of them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rexplorer_core::progress::Progress;
use rexplorer_ui::Spring;

/// A short operation ends before its card would show.
const PATIENCE: Duration = Duration::from_millis(250);
/// A card that showed stays long enough to be read.
const READABLE: Duration = Duration::from_millis(450);

pub struct Job {
    pub id: u64,
    pub label: &'static str,
    pub progress: Arc<Progress>,
    /// Presence of the card, from 0 to 1.
    pub shown: Spring,
    /// Filled part of the bar, that follows the real progress smoothly.
    pub bar: Spring,
    started: Instant,
    appeared: Option<Instant>,
    finished: bool,
}

/// Every operation under way, oldest first.
#[derive(Default)]
pub struct Jobs {
    list: Vec<Job>,
    next_id: u64,
}

impl Jobs {
    /// Adds an operation. An `important` one shows its card at once.
    pub fn add(&mut self, label: &'static str, important: bool) -> (u64, Arc<Progress>) {
        self.next_id += 1;
        let progress = Arc::new(Progress::default());
        let mut job = Job {
            id: self.next_id,
            label,
            progress: Arc::clone(&progress),
            shown: Spring::smooth(0.0),
            bar: Spring::new(0.0, 420.0, 40.0),
            started: Instant::now(),
            appeared: None,
            finished: false,
        };
        if important {
            job.appear(job.started);
        }
        self.list.push(job);
        (self.next_id, progress)
    }

    pub fn finish(&mut self, id: u64) {
        if let Some(job) = self.list.iter_mut().find(|job| job.id == id) {
            job.finished = true;
        }
    }

    pub fn cancel(&self, id: u64) {
        if let Some(job) = self.list.iter().find(|job| job.id == id) {
            job.progress.cancel();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Those with a card on screen.
    pub fn shown(&self) -> impl Iterator<Item = &Job> {
        self.list.iter().filter(|job| job.shown.value > 0.01)
    }

    pub fn tick(&mut self, now: Instant) {
        self.list.retain_mut(|job| job.tick(now));
    }
}

impl Job {
    fn appear(&mut self, now: Instant) {
        self.appeared = Some(now);
        self.shown.set_target(1.0);
    }

    /// Whether the job still has something to show.
    fn tick(&mut self, now: Instant) -> bool {
        if self.finished {
            let Some(appeared) = self.appeared else {
                return false;
            };
            if !self.progress.is_cancelled() {
                self.bar.set_target(1.0);
            }
            let is_full = self.bar.value > 0.985 || self.progress.is_cancelled();
            if is_full && now.saturating_duration_since(appeared) >= READABLE {
                self.shown.set_target(0.0);
            }
        } else {
            if self.appeared.is_none() && now.saturating_duration_since(self.started) >= PATIENCE {
                self.appear(now);
            }
            if let Some(fraction) = self.progress.fraction() {
                // Windows sometimes finds more work on the way: the bar never goes back.
                self.bar.set_target(fraction.max(self.bar.target));
            }
        }
        self.shown.tick(now);
        self.bar.tick(now);
        self.shown.target > 0.0 || !self.finished || self.shown.is_animating()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lets `seconds` pass, sixty frames each.
    fn wait(jobs: &mut Jobs, now: &mut Instant, seconds: f32) {
        let end = *now + Duration::from_secs_f32(seconds);
        while *now < end {
            *now += Duration::from_millis(16);
            jobs.tick(*now);
        }
    }

    #[test]
    fn short_operations_show_nothing() {
        let mut jobs = Jobs::default();
        let mut now = Instant::now();
        let (id, _) = jobs.add("Copy", false);
        wait(&mut jobs, &mut now, 0.1);
        assert_eq!(jobs.shown().count(), 0);
        jobs.finish(id);
        wait(&mut jobs, &mut now, 0.05);
        assert!(jobs.is_empty());
    }

    #[test]
    fn long_operations_fill_a_bar_then_leave() {
        let mut jobs = Jobs::default();
        let mut now = Instant::now();
        let (id, progress) = jobs.add("Copy", false);
        progress.set(1, 2);
        wait(&mut jobs, &mut now, 2.0);
        let bar = jobs.shown().next().map(|job| job.bar.value);
        assert!(bar.is_some_and(|value| (0.45..0.55).contains(&value)));
        // More work was found.
        progress.set(1, 4);
        wait(&mut jobs, &mut now, 1.0);
        assert!(jobs.shown().all(|job| job.bar.value > 0.45));
        jobs.finish(id);
        wait(&mut jobs, &mut now, 3.0);
        assert!(jobs.is_empty());
    }

    #[test]
    fn important_operations_stay_readable() {
        let mut jobs = Jobs::default();
        let mut now = Instant::now();
        let (id, _) = jobs.add("Empty", true);
        jobs.finish(id);
        wait(&mut jobs, &mut now, 0.5);
        assert_eq!(jobs.shown().count(), 1);
        wait(&mut jobs, &mut now, 3.0);
        assert!(jobs.is_empty());
    }
}
