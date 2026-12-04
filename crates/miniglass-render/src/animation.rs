/// Smooth cubic ease-out (0..1 -> 0..1)
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Smooth cubic ease-in-out (0..1 -> 0..1)
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Spring physics value for fluid 180Hz macOS/Apple-style UI motion.
#[derive(Debug, Clone, Copy)]
pub struct SpringValue {
    pub value: f32,
    pub target: f32,
    pub velocity: f32,
    pub stiffness: f32,
    pub damping: f32,
}

impl SpringValue {
    pub fn new(initial: f32) -> Self {
        Self {
            value: initial,
            target: initial,
            velocity: 0.0,
            stiffness: 340.0,
            damping: 28.0,
        }
    }

    pub fn with_params(initial: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            value: initial,
            target: initial,
            velocity: 0.0,
            stiffness,
            damping,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    /// Advances the spring by `dt` seconds (sub-stepped for stability at any refresh rate).
    /// Returns `true` if still animating.
    pub fn step(&mut self, dt: f32) -> bool {
        self.step_with_epsilon(dt, 0.0008, 0.002)
    }

    /// Advances the spring by `dt` seconds and snaps to `target` once within the given
    /// position and velocity thresholds.
    pub fn step_with_epsilon(&mut self, dt: f32, pos_eps: f32, vel_eps: f32) -> bool {
        let mut remaining = dt.clamp(0.0, 0.05);
        while remaining > 0.0 {
            let sub = remaining.min(1.0 / 240.0);
            let force = (self.target - self.value) * self.stiffness;
            let accel = force - self.velocity * self.damping;
            self.velocity += accel * sub;
            self.value += self.velocity * sub;
            remaining -= sub;
        }

        if (self.target - self.value).abs() < pos_eps && self.velocity.abs() < vel_eps {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }

    pub fn is_active(&self) -> bool {
        (self.target - self.value).abs() >= 0.0008 || self.velocity.abs() >= 0.002
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_converges_smoothly_to_target() {
        let mut s = SpringValue::new(0.0);
        s.set_target(1.0);
        for _ in 0..360 {
            s.step(1.0 / 180.0);
        }
        assert!((s.value - 1.0).abs() < 0.01);
        assert!(!s.is_active());
    }

    #[test]
    fn easing_bounds_are_exact() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert_eq!(ease_in_out_cubic(0.0), 0.0);
        assert_eq!(ease_in_out_cubic(1.0), 1.0);
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 1e-6);
    }
}
