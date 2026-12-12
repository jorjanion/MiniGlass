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

/// Paired X/Y spring physics value for smooth 2D UI motion.
#[derive(Debug, Clone, Copy)]
pub struct Spring2D {
    pub x: SpringValue,
    pub y: SpringValue,
}

impl Spring2D {
    pub fn new(x: f32, y: f32) -> Self {
        Self {
            x: SpringValue::new(x),
            y: SpringValue::new(y),
        }
    }

    pub fn with_params(x: f32, y: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            x: SpringValue::with_params(x, stiffness, damping),
            y: SpringValue::with_params(y, stiffness, damping),
        }
    }

    pub fn set_target(&mut self, x: f32, y: f32) {
        self.x.set_target(x);
        self.y.set_target(y);
    }

    pub fn set_params(&mut self, stiffness: f32, damping: f32) {
        self.x.stiffness = stiffness;
        self.x.damping = damping;
        self.y.stiffness = stiffness;
        self.y.damping = damping;
    }

    pub fn snap(&mut self, x: f32, y: f32) {
        self.x.snap(x);
        self.y.snap(y);
    }

    pub fn value(&self) -> [f32; 2] {
        [self.x.value, self.y.value]
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let ax = self.x.step(dt);
        let ay = self.y.step(dt);
        ax || ay
    }

    pub fn step_with_epsilon(&mut self, dt: f32, pos_eps: f32, vel_eps: f32) -> bool {
        let ax = self.x.step_with_epsilon(dt, pos_eps, vel_eps);
        let ay = self.y.step_with_epsilon(dt, pos_eps, vel_eps);
        ax || ay
    }

    pub fn is_active(&self) -> bool {
        self.x.is_active() || self.y.is_active()
    }
}

/// Snapshot of an `OriginTransition` at the current frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OriginTransitionSample {
    /// Uniform scale factor around the anchor origin.
    pub scale: f32,
    /// Translation `[dx, dy]` in DIPs combining anchor-preserving scale offset and slide.
    pub offset: [f32; 2],
    /// Opacity in `0.0..=1.0`.
    pub opacity: f32,
    /// Clamped progress in `0.0..=1.0`.
    pub progress: f32,
}

impl OriginTransitionSample {
    /// Applies this transition's scale and offset to a rectangle `[x, y, w, h]` in DIPs.
    pub fn transform_rect(&self, rect: [f32; 4]) -> [f32; 4] {
        [
            rect[0] * self.scale + self.offset[0],
            rect[1] * self.scale + self.offset[1],
            rect[2] * self.scale,
            rect[3] * self.scale,
        ]
    }
}

/// Spring-driven transition for popups, menus, and flyouts expanding from an anchor point.
#[derive(Debug, Clone, Copy)]
pub struct OriginTransition {
    pub progress: SpringValue,
    pub offset_spring: Spring2D,
    pub anchor: [f32; 2],
    pub min_scale: f32,
    pub max_scale: f32,
    pub slide_from: [f32; 2],
    open_stiffness: f32,
    open_damping: f32,
    close_stiffness: f32,
    close_damping: f32,
}

impl OriginTransition {
    /// Creates a closed transition anchored at `anchor` (in surface-local DIPs).
    pub fn new(anchor: [f32; 2]) -> Self {
        Self {
            progress: SpringValue::with_params(0.0, 440.0, 28.0),
            offset_spring: Spring2D::with_params(0.0, 0.0, 440.0, 28.0),
            anchor,
            min_scale: 0.90,
            max_scale: 1.04,
            slide_from: [0.0, 0.0],
            open_stiffness: 440.0,
            open_damping: 28.0,
            close_stiffness: 620.0,
            close_damping: 38.0,
        }
    }

    /// Sets an initial slide offset in DIPs applied while closed and eased to `[0, 0]` on open.
    pub fn with_slide(mut self, slide_from: [f32; 2]) -> Self {
        self.slide_from = slide_from;
        self.offset_spring.snap(slide_from[0], slide_from[1]);
        self
    }

    /// Overrides the starting scale when closed (clamped to `0.1..=1.0`).
    pub fn with_min_scale(mut self, min_scale: f32) -> Self {
        self.min_scale = min_scale.clamp(0.1, 1.0);
        self
    }

    /// Overrides spring parameters used for opening and closing.
    pub fn with_spring_params(
        mut self,
        open_stiffness: f32,
        open_damping: f32,
        close_stiffness: f32,
        close_damping: f32,
    ) -> Self {
        self.open_stiffness = open_stiffness;
        self.open_damping = open_damping;
        self.close_stiffness = close_stiffness;
        self.close_damping = close_damping;
        self.progress.stiffness = open_stiffness;
        self.progress.damping = open_damping;
        self.offset_spring.set_params(open_stiffness, open_damping);
        self
    }

    pub fn set_anchor(&mut self, anchor: [f32; 2]) {
        self.anchor = anchor;
    }

    /// Begins springing toward the fully open state.
    pub fn open(&mut self) {
        self.progress.stiffness = self.open_stiffness;
        self.progress.damping = self.open_damping;
        self.progress.set_target(1.0);
        self.offset_spring
            .set_params(self.open_stiffness, self.open_damping);
        self.offset_spring.set_target(0.0, 0.0);
    }

    /// Begins springing toward the closed state.
    pub fn close(&mut self) {
        self.progress.stiffness = self.close_stiffness;
        self.progress.damping = self.close_damping;
        self.progress.set_target(0.0);
        self.offset_spring
            .set_params(self.close_stiffness, self.close_damping);
        self.offset_spring
            .set_target(self.slide_from[0], self.slide_from[1]);
    }

    /// Immediately snaps to the fully open resting state.
    pub fn snap_open(&mut self) {
        self.progress.snap(1.0);
        self.offset_spring.snap(0.0, 0.0);
    }

    /// Immediately snaps to the fully closed resting state.
    pub fn snap_closed(&mut self) {
        self.progress.snap(0.0);
        self.offset_spring.snap(self.slide_from[0], self.slide_from[1]);
    }

    /// Advances both springs by `dt` seconds. Returns `true` if still animating.
    pub fn step(&mut self, dt: f32) -> bool {
        let p = self.progress.step(dt);
        let o = self.offset_spring.step(dt);
        p || o
    }

    pub fn is_active(&self) -> bool {
        self.progress.is_active() || self.offset_spring.is_active()
    }

    /// Returns `true` once a closing transition has effectively vanished.
    pub fn is_closed(&self) -> bool {
        self.progress.target <= 0.001 && self.progress.value <= 0.02
    }

    /// Evaluates the current scale, `[dx, dy]` translation offset, and opacity.
    pub fn sample(&self) -> OriginTransitionSample {
        let raw = self.progress.value;
        let t = raw.clamp(0.0, 1.0);
        let scale = (self.min_scale + (1.0 - self.min_scale) * raw)
            .clamp(self.min_scale.min(1.0), self.max_scale);
        let slide = self.offset_spring.value();
        let dx = self.anchor[0] * (1.0 - scale) + slide[0];
        let dy = self.anchor[1] * (1.0 - scale) + slide[1];
        OriginTransitionSample {
            scale,
            offset: [dx, dy],
            opacity: t,
            progress: t,
        }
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
    fn spring_2d_converges_on_both_axes() {
        let mut s = Spring2D::new(0.0, 0.0);
        s.set_target(120.0, -48.0);
        for _ in 0..360 {
            s.step(1.0 / 180.0);
        }
        let v = s.value();
        assert!((v[0] - 120.0).abs() < 0.05);
        assert!((v[1] - (-48.0)).abs() < 0.05);
        assert!(!s.is_active());

        s.snap(10.0, 20.0);
        assert_eq!(s.value(), [10.0, 20.0]);
        assert!(!s.is_active());
    }

    #[test]
    fn origin_transition_opens_and_closes_from_anchor() {
        let anchor = [200.0, 80.0];
        let mut tr = OriginTransition::new(anchor).with_slide([0.0, -8.0]);

        let closed = tr.sample();
        assert!((closed.scale - 0.90).abs() < 1e-5);
        assert_eq!(closed.opacity, 0.0);
        assert!((closed.offset[0] - anchor[0] * 0.10).abs() < 1e-4);
        assert!((closed.offset[1] - (anchor[1] * 0.10 - 8.0)).abs() < 1e-4);

        tr.open();
        for _ in 0..360 {
            tr.step(1.0 / 180.0);
        }
        let open = tr.sample();
        assert!((open.scale - 1.0).abs() < 1e-3);
        assert!((open.opacity - 1.0).abs() < 1e-3);
        assert!(open.offset[0].abs() < 1e-2);
        assert!(open.offset[1].abs() < 1e-2);
        assert!(!tr.is_active());

        let rect = [20.0, 20.0, 220.0, 140.0];
        let transformed = open.transform_rect(rect);
        for i in 0..4 {
            assert!((transformed[i] - rect[i]).abs() < 1e-2);
        }

        tr.close();
        for _ in 0..360 {
            tr.step(1.0 / 180.0);
        }
        assert!(tr.is_closed());
        let after_close = tr.sample();
        assert!((after_close.opacity).abs() < 1e-3);
    }

    #[test]
    fn origin_transition_preserves_anchor_point_when_no_slide() {
        let anchor = [150.0, 60.0];
        let mut tr = OriginTransition::new(anchor);
        tr.open();
        tr.step(1.0 / 60.0);
        let sample = tr.sample();
        let mapped_x = anchor[0] * sample.scale + sample.offset[0];
        let mapped_y = anchor[1] * sample.scale + sample.offset[1];
        assert!((mapped_x - anchor[0]).abs() < 1e-4);
        assert!((mapped_y - anchor[1]).abs() < 1e-4);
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
