//! Everything that moves in the window. Nothing is redrawn once it has settled.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rexplorer_ui::Spring;

/// Distance the files travel when a place opens.
const TRAVEL: f32 = 26.0;
/// Time a thumbnail takes to appear.
pub const APPEAR: Duration = Duration::from_millis(180);

/// Tab as drawn: it outlives the real one while it shrinks.
#[derive(Debug)]
pub struct Slot {
    pub id: u64,
    pub name: String,
    /// Share of a full width, from 0 to 1.
    pub presence: Spring,
}

/// How strongly an item is lit.
#[derive(Debug, Clone, Copy)]
struct Glow {
    hover: Spring,
    selected: Spring,
}

#[derive(Debug)]
pub struct Motion {
    pub slots: Vec<Slot>,
    /// Place of the active tab among the slots, fractional while it slides.
    pub active: Spring,
    /// Height of the row of tabs, from 0 to 1.
    pub tab_bar: Spring,
    /// Arrival of the files, from 0 to 1.
    pub entrance: Spring,
    /// Side the files come from: 1 for the right, -1 for the left, 0 for nowhere.
    side: f32,
    /// The files of the new place are not there yet.
    waiting: bool,
    /// Position of the highlight of the sidebar, and whether it shows.
    pub place: Spring,
    pub place_shown: Spring,
    pub trash_shown: Spring,
    /// Search field, from a button to a full field.
    pub search: Spring,
    /// Handle of the view switch: 0 for icons, 1 for the list.
    pub view: Spring,
    /// Arrival of the glass, once what lies behind the window is known.
    pub glass: Spring,
    glows: HashMap<PathBuf, Glow>,
    /// Pictures are appearing until then.
    appearing: Option<Instant>,
}

fn quick(value: f32) -> Spring {
    Spring::new(value, 900.0, 60.0)
}

fn glide(value: f32) -> Spring {
    Spring::new(value, 380.0, 34.0)
}

impl Motion {
    pub fn new(icon_view: bool) -> Self {
        Self {
            slots: Vec::new(),
            active: glide(0.0),
            tab_bar: glide(0.0),
            entrance: glide(1.0),
            side: 0.0,
            waiting: false,
            place: glide(0.0),
            place_shown: quick(0.0),
            trash_shown: quick(0.0),
            search: glide(0.0),
            view: glide(if icon_view { 0.0 } else { 1.0 }),
            glass: glide(0.0),
            glows: HashMap::new(),
            appearing: None,
        }
    }

    fn springs(&mut self) -> impl Iterator<Item = &mut Spring> {
        [
            &mut self.active,
            &mut self.tab_bar,
            &mut self.entrance,
            &mut self.place,
            &mut self.place_shown,
            &mut self.trash_shown,
            &mut self.search,
            &mut self.view,
            &mut self.glass,
        ]
        .into_iter()
        .chain(self.slots.iter_mut().map(|slot| &mut slot.presence))
        .chain(
            self.glows
                .values_mut()
                .flat_map(|glow| [&mut glow.hover, &mut glow.selected]),
        )
    }

    pub fn is_animating(&self) -> bool {
        [
            &self.active,
            &self.tab_bar,
            &self.entrance,
            &self.place,
            &self.place_shown,
            &self.trash_shown,
            &self.search,
            &self.view,
            &self.glass,
        ]
        .into_iter()
        .chain(self.slots.iter().map(|slot| &slot.presence))
        .chain(
            self.glows
                .values()
                .flat_map(|glow| [&glow.hover, &glow.selected]),
        )
        .any(Spring::is_animating)
            || self.appearing.is_some()
    }

    pub fn tick(&mut self, now: Instant) {
        for spring in self.springs() {
            spring.tick(now);
        }
        self.drop_closed_tabs();
        self.glows.retain(|_, glow| {
            glow.hover.value > 0.0 || glow.selected.value > 0.0 || glow.is_moving()
        });
        self.appearing = self.appearing.filter(|end| now < *end);
    }

    fn drop_closed_tabs(&mut self) {
        while let Some(index) = self
            .slots
            .iter()
            .position(|slot| slot.presence.target == 0.0 && !slot.presence.is_animating())
        {
            self.slots.remove(index);
            // A slot without width: nothing jumps.
            self.renumber(index, -1.0);
        }
    }

    /// Follows the numbering of the slots, when one comes or goes at `index`.
    #[allow(clippy::cast_precision_loss)] // A few tabs.
    fn renumber(&mut self, index: usize, by: f32) {
        let index = index as f32;
        if self.active.value >= index {
            self.active.value = (self.active.value + by).max(0.0);
        }
        if self.active.target >= index {
            self.active.target = (self.active.target + by).max(0.0);
        }
    }

    /// Follows the real tabs, given with their name.
    #[allow(clippy::cast_precision_loss)] // A few tabs.
    pub fn set_tabs(&mut self, tabs: &[(u64, String)], active: u64) {
        let first_time = self.slots.is_empty();
        let mut after = 0;
        for (id, name) in tabs {
            if let Some(index) = self.slots.iter().position(|slot| slot.id == *id) {
                name.clone_into(&mut self.slots[index].name);
                after = index + 1;
                continue;
            }
            let mut presence = glide(0.0);
            if first_time {
                presence.snap_to(1.0);
            } else {
                presence.set_target(1.0);
            }
            self.slots.insert(
                after,
                Slot {
                    id: *id,
                    name: name.clone(),
                    presence,
                },
            );
            self.renumber(after, 1.0);
            after += 1;
        }
        for slot in &mut self.slots {
            if tabs.iter().all(|(id, _)| *id != slot.id) {
                slot.presence.set_target(0.0);
            }
        }
        if let Some(index) = self.slots.iter().position(|slot| slot.id == active) {
            self.active.set_target(index as f32);
        }
        if first_time {
            self.active.snap_to(self.active.target);
        }
        self.tab_bar
            .set_target(if tabs.len() > 1 { 1.0 } else { 0.0 });
    }

    /// Left edge and width of each slot in a row of the given width, and of the highlight.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )] // A few tabs.
    pub fn tab_places(&self, width: f32) -> (Vec<(f32, f32)>, (f32, f32)) {
        let shares: Vec<f32> = self
            .slots
            .iter()
            .map(|slot| slot.presence.value.clamp(0.0, 1.0))
            .collect();
        let total = shares.iter().sum::<f32>().max(1.0);
        let mut left = 0.0;
        let places: Vec<(f32, f32)> = shares
            .iter()
            .map(|share| {
                let place = (left, share / total * width);
                left += place.1;
                place
            })
            .collect();
        let last = places.len().saturating_sub(1);
        let at = self.active.value.clamp(0.0, last as f32);
        let (from, part) = (at.floor() as usize, at.fract());
        let place = |index: usize| places.get(index.min(last)).copied().unwrap_or((0.0, width));
        let ((x1, w1), (x2, w2)) = (place(from), place(from + 1));
        let highlight = (x1 + (x2 - x1) * part, w1 + (w2 - w1) * part);
        (places, highlight)
    }

    /// Another place opens: its files will come from `side`.
    pub fn leave(&mut self, side: f32) {
        self.side = side;
        self.entrance.snap_to(0.0);
        self.waiting = true;
        self.glows.clear();
    }

    /// The files are there.
    pub fn arrive(&mut self) {
        if self.waiting {
            self.waiting = false;
            self.entrance.set_target(1.0);
        }
    }

    pub fn offset(&self) -> f32 {
        (1.0 - self.entrance.value) * TRAVEL * self.side
    }

    /// Opacity of the files.
    pub fn opacity(&self) -> f32 {
        self.entrance.value.clamp(0.0, 1.0)
    }

    /// Lights the items on screen. `at_once` when they were just brought there: only what changes
    /// under the eyes fades.
    pub fn light(&mut self, items: &[(&PathBuf, bool)], hovered: Option<&PathBuf>, at_once: bool) {
        // Items that left the screen.
        if self.glows.len() > items.len() + 200 {
            self.glows
                .retain(|path, _| items.iter().any(|(item, _)| *item == path));
        }
        for (path, selected) in items.iter().copied() {
            let is_hovered = hovered == Some(path);
            if !selected && !is_hovered && !self.glows.contains_key(path) {
                continue;
            }
            let glow = self.glows.entry(path.clone()).or_insert(Glow {
                hover: quick(0.0),
                selected: quick(0.0),
            });
            let (hover, select) = (f32::from(is_hovered), f32::from(selected));
            if at_once {
                glow.selected.snap_to(select);
                glow.hover.snap_to(hover);
            } else {
                glow.selected.set_target(select);
                glow.hover.set_target(hover);
            }
        }
    }

    /// Light of an item: hovered, and selected.
    pub fn glow(&self, path: &PathBuf) -> (f32, f32) {
        self.glows.get(path).map_or((0.0, 0.0), |glow| {
            (
                glow.hover.value.clamp(0.0, 1.0),
                glow.selected.value.clamp(0.0, 1.0),
            )
        })
    }

    pub fn pictures_appear(&mut self) {
        self.appearing = Some(Instant::now() + APPEAR);
    }
}

impl Glow {
    fn is_moving(&self) -> bool {
        self.hover.is_animating() || self.selected.is_animating()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(motion: &mut Motion) {
        let mut now = Instant::now();
        for _ in 0..400 {
            now += Duration::from_millis(8);
            motion.tick(now);
        }
        assert!(!motion.is_animating());
    }

    fn tabs(ids: &[u64]) -> Vec<(u64, String)> {
        ids.iter().map(|id| (*id, format!("tab {id}"))).collect()
    }

    #[test]
    fn tabs_grow_then_shrink() {
        let mut motion = Motion::new(true);
        motion.set_tabs(&tabs(&[1]), 1);
        assert!(!motion.is_animating(), "nothing moves at the start");

        motion.set_tabs(&tabs(&[1, 2]), 2);
        let (places, _) = motion.tab_places(100.0);
        assert!(places[1].1 < 1.0, "a new tab starts from nothing");
        settle(&mut motion);
        let (places, highlight) = motion.tab_places(100.0);
        assert_eq!(places, [(0.0, 50.0), (50.0, 50.0)]);
        assert_eq!(highlight, (50.0, 50.0));

        // The first one closes: the highlight stays on the second.
        motion.set_tabs(&tabs(&[2]), 2);
        assert_eq!(motion.slots.len(), 2);
        settle(&mut motion);
        assert_eq!(motion.slots.len(), 1);
        assert_eq!(motion.tab_places(100.0).1, (0.0, 100.0));
        assert!(motion.tab_bar.value.abs() < 0.001);
    }

    #[test]
    fn a_tab_opened_before_the_active_one_does_not_move_the_highlight_to_another() {
        let mut motion = Motion::new(true);
        motion.set_tabs(&tabs(&[1, 2]), 2);
        settle(&mut motion);
        motion.set_tabs(&tabs(&[1, 3, 2]), 2);
        assert!((motion.active.value - 2.0).abs() < 0.001);
        settle(&mut motion);
        let (places, highlight) = motion.tab_places(90.0);
        assert!((places[2].0 - highlight.0).abs() < 0.01);
    }

    #[test]
    fn files_wait_for_their_folder() {
        let mut motion = Motion::new(true);
        motion.leave(1.0);
        assert!(!motion.is_animating(), "nothing to draw while waiting");
        assert!(motion.offset() > 0.0);
        motion.arrive();
        assert!(motion.is_animating());
        settle(&mut motion);
        assert!(motion.offset().abs() < 0.05 && motion.opacity() > 0.99);
    }

    #[test]
    fn the_light_goes_out() {
        let mut motion = Motion::new(true);
        let path = PathBuf::from("a");
        motion.light(&[(&path, true)], None, false);
        assert!(motion.glow(&path).1 < 0.01 && motion.is_animating());
        settle(&mut motion);
        assert!((motion.glow(&path).1 - 1.0).abs() < 0.001);
        motion.light(&[(&path, false)], None, false);
        settle(&mut motion);
        assert!(motion.glows.is_empty());
    }
}
