//! Damped spring physics engine powering smooth, organic transitions across all `rexplorer-ui` widgets.
//!
//! Uses sub-stepped semi-implicit Euler integration (max sub-step `1/240 s`, clamped total `dt`)
//! so animations stay unconditionally stable across 60–240 Hz displays and settle cleanly to zero
//! CPU usage when idle.

use std::time::Instant;

const MAX_FRAME_DT: f32 = 0.05;
const MAX_SUBSTEP_DT: f32 = 1.0 / 240.0;
const POS_EPSILON: f32 = 0.0005;
const VEL_EPSILON: f32 = 0.002;

/// 1D damped harmonic spring oscillator.
#[derive(Debug, Clone, Copy)]
pub struct Spring {
    /// Current interpolated value.
    pub value: f32,
    /// Current velocity (units per second).
    pub velocity: f32,
    /// Target equilibrium value.
    pub target: f32,
    /// Spring stiffness (`k`).
    pub stiffness: f32,
    /// Damping coefficient (`c`).
    pub damping: f32,
    last_tick: Option<Instant>,
}

impl Spring {
    /// Creates a spring at rest at `initial` with custom `stiffness` and `damping`.
    #[must_use]
    pub const fn new(initial: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            stiffness,
            damping,
            last_tick: None,
        }
    }

    /// Crisp, responsive spring for hover/press micro-scale (`0.97`), focus halos, and typing pulses.
    #[must_use]
    pub const fn snappy(initial: f32) -> Self {
        Self::new(initial, 460.0, 34.0)
    }

    /// Elastic, slightly playful spring for gliding segmented pills, toggles, and slider droplets.
    #[must_use]
    pub const fn bouncy(initial: f32) -> Self {
        Self::new(initial, 340.0, 23.0)
    }

    /// Smooth, critically-damped glide for context menu open/hover highlight and progress fills.
    #[must_use]
    pub const fn smooth(initial: f32) -> Self {
        Self::new(initial, 290.0, 30.0)
    }

    /// Updates the spring target; returns `true` if motion is now needed.
    pub fn set_target(&mut self, target: f32) -> bool {
        if (self.target - target).abs() > POS_EPSILON {
            self.target = target;
            if self.last_tick.is_none() {
                self.last_tick = Some(Instant::now());
            }
            return true;
        }
        self.is_animating()
    }

    /// Immediately snaps the spring to `value` with zero velocity.
    pub fn snap_to(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
        self.last_tick = None;
    }

    /// Adds an instantaneous impulse to velocity (e.g. subtle typing or press kick).
    pub fn impulse(&mut self, delta_velocity: f32) {
        self.velocity += delta_velocity;
        if self.last_tick.is_none() {
            self.last_tick = Some(Instant::now());
        }
    }

    /// Returns `true` while the spring has not yet settled at `target`.
    #[must_use]
    pub fn is_animating(&self) -> bool {
        (self.value - self.target).abs() > POS_EPSILON || self.velocity.abs() > VEL_EPSILON
    }

    /// Advances the spring simulation up to `now`.
    ///
    /// Returns `true` if the spring is still in motion and requires another redraw frame.
    pub fn tick(&mut self, now: Instant) -> bool {
        if !self.is_animating() {
            self.value = self.target;
            self.velocity = 0.0;
            self.last_tick = None;
            return false;
        }

        let dt = self
            .last_tick
            .map_or(1.0 / 60.0, |prev| {
                now.saturating_duration_since(prev).as_secs_f32()
            })
            .clamp(0.0, MAX_FRAME_DT);
        self.last_tick = Some(now);

        self.advance(dt)
    }

    /// Advances the spring by an explicit `dt` in seconds (deterministic, useful in unit tests).
    pub fn advance(&mut self, total_dt: f32) -> bool {
        let mut remaining = total_dt.clamp(0.0, MAX_FRAME_DT);
        while remaining > 0.0 {
            let step = remaining.min(MAX_SUBSTEP_DT);
            let displacement = self.value - self.target;
            let accel = -self.stiffness * displacement - self.damping * self.velocity;
            self.velocity += accel * step;
            self.value += self.velocity * step;
            remaining -= step;
        }

        if !self.is_animating() {
            self.value = self.target;
            self.velocity = 0.0;
            self.last_tick = None;
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_converges_smoothly_to_target() {
        let mut spring = Spring::bouncy(0.0);
        spring.set_target(1.0);
        for _ in 0..120 {
            spring.advance(1.0 / 60.0);
        }
        assert!((spring.value - 1.0).abs() < 0.002);
        assert!(!spring.is_animating());
    }
}
