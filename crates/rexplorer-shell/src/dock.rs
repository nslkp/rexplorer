//! Motion of the dock: icons growing under the pointer, sliding into place and bouncing.
//!
//! Positions are logical pixels from the middle of the dock.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, PI};
use std::time::{Duration, Instant};

use rexplorer_ui::Spring;

use crate::catalog::{DockEntry, IconSource};

const SLOT: f32 = 54.0;
const PADDING: f32 = 7.0;
const ICON: f32 = 40.0;
/// Size of the icon right under the pointer.
const ICON_MAGNIFIED: f32 = 58.0;
/// Reach of the magnification, in slots.
const REACH: f32 = 2.4;

const BOUNCE_HEIGHT: f32 = 16.0;
const BOUNCE: Duration = Duration::from_millis(480);
/// An application without a window by then does not bounce any longer.
const BOUNCE_LIMIT: Duration = Duration::from_secs(5);

/// Drawing of one icon.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    pub center: f32,
    pub size: f32,
    /// Height above its resting place.
    pub rise: f32,
    /// Size of the mark under open applications: 0 hidden, 1 a dot, 2 the active one.
    pub mark: f32,
}

#[derive(Debug, Clone, Default)]
pub struct Layout {
    pub left: f32,
    pub right: f32,
    /// In the order of the entries.
    pub places: Vec<Place>,
}

#[derive(Debug)]
struct Motion {
    center: Spring,
    /// 0 when the icon has just been added, 1 once in place.
    presence: Spring,
    mark: Spring,
    launched: Option<Instant>,
    has_window: bool,
}

impl Motion {
    fn rise(&self, now: Instant) -> f32 {
        self.launched.map_or(0.0, |since| {
            let turn = now.saturating_duration_since(since).as_secs_f32() / BOUNCE.as_secs_f32();
            BOUNCE_HEIGHT * (PI * turn.fract()).sin()
        })
    }

    /// Stops the bounce, but only on landing.
    fn land(&mut self, now: Instant) {
        if let Some(since) = self.launched {
            let elapsed = now.saturating_duration_since(since);
            let before = elapsed.saturating_sub(Duration::from_millis(34));
            let landing =
                elapsed.as_millis() / BOUNCE.as_millis() != before.as_millis() / BOUNCE.as_millis();
            if elapsed >= BOUNCE_LIMIT || (self.has_window && landing) {
                self.launched = None;
            }
        }
    }
}

#[derive(Debug)]
pub struct Dock {
    motions: HashMap<IconSource, Motion>,
    width: Spring,
    /// 0 in place, 1 out of the screen.
    away: Spring,
    /// 0 at rest, 1 with the pointer over the dock.
    zoom: Spring,
    pointer: f32,
    /// Icon that the user drags, and where.
    held: Option<(IconSource, f32)>,
    now: Instant,
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            motions: HashMap::new(),
            width: Spring::smooth(0.0),
            away: Spring::smooth(0.0),
            zoom: Spring::smooth(0.0),
            pointer: 0.0,
            held: None,
            now: Instant::now(),
        }
    }
}

#[allow(clippy::cast_precision_loss)] // Counts of icons.
const fn count(value: usize) -> f32 {
    value as f32
}

/// Resting center of the icon shown at `position`, from the left.
fn resting_center(position: usize, entries: usize) -> f32 {
    (count(position) + 0.5 - count(entries) / 2.0) * SLOT
}

impl Dock {
    /// Follows a change of the entries. `mirrored` puts the first one on the right.
    pub fn arrange(&mut self, entries: &[DockEntry], active: Option<&IconSource>, mirrored: bool) {
        self.motions
            .retain(|icon, _| entries.iter().any(|entry| entry.icon == *icon));
        let first_time = self.width.target <= 0.0;
        let total = entries.len();
        for (index, entry) in entries.iter().enumerate() {
            let position = if mirrored { total - 1 - index } else { index };
            let center = resting_center(position, total);
            let motion = self
                .motions
                .entry(entry.icon.clone())
                .or_insert_with(|| Motion {
                    center: Spring::smooth(center),
                    presence: Spring::bouncy(0.0),
                    mark: Spring::bouncy(0.0),
                    launched: None,
                    has_window: false,
                });
            motion.center.set_target(center);
            motion.presence.set_target(1.0);
            motion.has_window = !entry.windows.is_empty();
            motion.mark.set_target(if !motion.has_window {
                0.0
            } else if active == Some(&entry.icon) {
                2.0
            } else {
                1.0
            });
        }
        let width = count(total) * SLOT + 2.0 * PADDING;
        if first_time {
            self.width.snap_to(width);
        } else {
            self.width.set_target(width);
        }
    }

    /// Slides out of the screen, or back.
    pub fn hide(&mut self, hidden: bool) {
        self.away.set_target(if hidden { 1.0 } else { 0.0 });
    }

    /// Whether it is out of the screen or leaving.
    pub const fn is_hidden(&self) -> bool {
        self.away.target > 0.5
    }

    /// How far it is on its way out: 0 in place, 1 out of the screen.
    pub const fn away(&self) -> f32 {
        self.away.value
    }

    /// Width without the pointer.
    pub const fn resting_width(&self) -> f32 {
        self.width.target
    }

    pub fn point_at(&mut self, x: f32) {
        self.pointer = x;
        self.zoom.set_target(1.0);
    }

    pub fn leave(&mut self) {
        self.zoom.set_target(0.0);
    }

    pub fn bounce(&mut self, icon: &IconSource) {
        self.now = Instant::now();
        if let Some(motion) = self.motions.get_mut(icon) {
            motion.launched = Some(self.now);
        }
    }

    /// Has `icon` follow the pointer, its middle at `x`.
    pub fn hold(&mut self, icon: &IconSource, x: f32) {
        let half = self.width.target / 2.0 - PADDING - SLOT / 2.0;
        self.held = Some((icon.clone(), x.clamp(-half.max(0.0), half.max(0.0))));
    }

    /// Lets it slide into its slot.
    pub fn release(&mut self) {
        self.held = None;
    }

    pub const fn held(&self) -> Option<&IconSource> {
        match &self.held {
            Some((icon, _)) => Some(icon),
            None => None,
        }
    }

    /// Slot under `x`, in the order of `total` entries.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Clamped to the slots.
    pub fn slot_at(x: f32, total: usize, mirrored: bool) -> usize {
        let last = total.saturating_sub(1);
        let position = (x / SLOT + count(total) / 2.0).clamp(0.0, count(last)) as usize;
        if mirrored { last - position } else { position }
    }

    pub fn is_moving(&self) -> bool {
        self.held.is_some()
            || self.width.is_animating()
            || self.away.is_animating()
            || self.zoom.is_animating()
            || self.motions.values().any(|motion| {
                motion.launched.is_some()
                    || motion.center.is_animating()
                    || motion.presence.is_animating()
                    || motion.mark.is_animating()
            })
    }

    pub fn tick(&mut self, now: Instant) {
        self.now = now;
        self.width.tick(now);
        self.away.tick(now);
        self.zoom.tick(now);
        for motion in self.motions.values_mut() {
            motion.center.tick(now);
            motion.presence.tick(now);
            motion.mark.tick(now);
            motion.land(now);
        }
        if let Some((icon, x)) = &self.held
            && let Some(motion) = self.motions.get_mut(icon)
        {
            motion.center.value = *x;
            motion.center.velocity = 0.0;
        }
    }

    /// Entry under `x`. The magnification never moves the point under the pointer, so resting
    /// places are enough.
    pub fn entry_at(&self, x: f32, entries: &[DockEntry]) -> Option<usize> {
        entries.iter().position(|entry| {
            self.motions
                .get(&entry.icon)
                .is_some_and(|motion| (x - motion.center.target).abs() <= SLOT / 2.0)
        })
    }

    pub fn resting_center(&self, icon: &IconSource) -> f32 {
        self.motions
            .get(icon)
            .map_or(0.0, |motion| motion.center.target)
    }

    pub fn layout(&self, entries: &[DockEntry]) -> Layout {
        let zoom = self.zoom.value.clamp(0.0, 1.0);
        let slots: Vec<(f32, f32)> = entries
            .iter()
            .filter_map(|entry| self.motions.get(&entry.icon))
            .map(|motion| {
                let center = motion.center.value;
                let distance = ((center - self.pointer) / (SLOT * REACH)).abs();
                let pull = if distance < 1.0 {
                    (FRAC_PI_2 * distance).cos().powi(2)
                } else {
                    0.0
                };
                (center, (ICON_MAGNIFIED - ICON) * pull * zoom)
            })
            .collect();
        let half = self.width.value / 2.0;
        let places = entries
            .iter()
            .filter_map(|entry| self.motions.get(&entry.icon))
            .zip(&slots)
            .map(|(motion, &(center, extra))| Place {
                center: center + pushed(center, self.pointer, &slots),
                size: (ICON + extra) * motion.presence.value.clamp(0.0, 1.1),
                rise: motion.rise(self.now),
                mark: motion.mark.value.clamp(0.0, 2.2),
            })
            .collect();
        Layout {
            left: -half + pushed(-half, self.pointer, &slots),
            right: half + pushed(half, self.pointer, &slots),
            places,
        }
    }
}

/// How far the growth of the `(center, extra width)` slots between `pointer` and `x` moves `x`.
fn pushed(x: f32, pointer: f32, slots: &[(f32, f32)]) -> f32 {
    let (from, to) = (x.min(pointer), x.max(pointer));
    let distance: f32 = slots
        .iter()
        .map(|&(center, extra)| {
            let overlap = to.min(center + SLOT / 2.0) - from.max(center - SLOT / 2.0);
            extra * (overlap / SLOT).clamp(0.0, 1.0)
        })
        .sum();
    if x < pointer { -distance } else { distance }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_and_comes_back() {
        let mut dock = Dock::default();
        assert!(!dock.is_hidden() && !dock.is_moving());
        dock.hide(true);
        assert!(dock.is_hidden() && dock.is_moving());
        dock.hide(false);
        assert!(!dock.is_hidden());
    }

    #[test]
    fn finds_the_slot_under_the_pointer() {
        assert_eq!(Dock::slot_at(-60.0, 3, false), 0);
        assert_eq!(Dock::slot_at(0.0, 3, false), 1);
        assert_eq!(Dock::slot_at(900.0, 3, false), 2);
        assert_eq!(Dock::slot_at(-900.0, 3, true), 2);
    }

    #[test]
    fn magnification_pushes_neighbours_away_from_the_pointer() {
        let slots = [(-54.0, 10.0), (0.0, 18.0), (54.0, 10.0)];
        assert!(pushed(0.0, 0.0, &slots).abs() < 0.001);
        assert!((pushed(54.0, 0.0, &slots) - 14.0).abs() < 0.001);
        assert!((pushed(-54.0, 0.0, &slots) + 14.0).abs() < 0.001);
    }
}
