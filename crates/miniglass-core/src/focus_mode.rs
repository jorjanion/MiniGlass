//! Pomodoro style focus timer.
//!
//! [`FocusModeState`] is a plain state machine without threads or timers of its own. The host
//! calls [`FocusModeState::tick`] with the elapsed time while the timer is running, so there is
//! no background work (and no CPU use) when the mode is idle or paused.

use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusPhase {
    #[default]
    Idle,
    Work,
    ShortBreak,
    LongBreak,
}

impl FocusPhase {
    pub fn is_break(self) -> bool {
        matches!(self, FocusPhase::ShortBreak | FocusPhase::LongBreak)
    }
}

/// Durations (in minutes) and cadence of the Pomodoro cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusDurations {
    pub work_min: u32,
    pub short_break_min: u32,
    pub long_break_min: u32,
    /// Number of completed work sessions before a long break.
    pub sessions_before_long_break: u32,
}

impl Default for FocusDurations {
    fn default() -> Self {
        Self {
            work_min: 25,
            short_break_min: 5,
            long_break_min: 15,
            sessions_before_long_break: 4,
        }
    }
}

impl FocusDurations {
    fn phase_duration(&self, phase: FocusPhase) -> Duration {
        let minutes = match phase {
            FocusPhase::Idle => 0,
            FocusPhase::Work => self.work_min,
            FocusPhase::ShortBreak => self.short_break_min,
            FocusPhase::LongBreak => self.long_break_min,
        };
        Duration::from_secs(u64::from(minutes.max(1)) * 60 * u64::from(phase != FocusPhase::Idle))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FocusModeState {
    durations: FocusDurations,
    phase: FocusPhase,
    paused: bool,
    remaining: Duration,
    completed_work_sessions: u32,
}

impl Default for FocusModeState {
    fn default() -> Self {
        Self::new(FocusDurations::default())
    }
}

impl FocusModeState {
    pub fn new(durations: FocusDurations) -> Self {
        Self {
            durations,
            phase: FocusPhase::Idle,
            paused: false,
            remaining: Duration::ZERO,
            completed_work_sessions: 0,
        }
    }

    pub fn durations(&self) -> FocusDurations {
        self.durations
    }

    /// Replaces the durations. The phase in progress keeps its current remaining time.
    pub fn set_durations(&mut self, durations: FocusDurations) {
        self.durations = durations;
    }

    pub fn phase(&self) -> FocusPhase {
        self.phase
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// `true` when the host should keep calling [`FocusModeState::tick`].
    pub fn is_running(&self) -> bool {
        self.phase != FocusPhase::Idle && !self.paused
    }

    /// `true` while the user is inside a work session (used to dim secondary widgets).
    pub fn is_focusing(&self) -> bool {
        self.phase == FocusPhase::Work
    }

    pub fn remaining(&self) -> Duration {
        self.remaining
    }

    pub fn completed_work_sessions(&self) -> u32 {
        self.completed_work_sessions
    }

    /// Fraction of the current phase already elapsed, `0.0` when idle.
    pub fn progress(&self) -> f32 {
        let total = self.durations.phase_duration(self.phase);
        if total.is_zero() {
            return 0.0;
        }
        (1.0 - self.remaining.as_secs_f32() / total.as_secs_f32()).clamp(0.0, 1.0)
    }

    /// Remaining time formatted as `MM:SS` (rounded up to the next second).
    pub fn format_remaining(&self) -> String {
        let secs = self.remaining.as_secs() + u64::from(self.remaining.subsec_nanos() > 0);
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }

    fn enter_phase(&mut self, phase: FocusPhase) {
        self.phase = phase;
        self.paused = false;
        self.remaining = self.durations.phase_duration(phase);
    }

    /// Starts a fresh work session from any state.
    pub fn start_work(&mut self) {
        self.enter_phase(FocusPhase::Work);
    }

    /// Pauses a running phase or resumes a paused one. When idle it starts a work session.
    pub fn toggle_pause(&mut self) {
        if self.phase == FocusPhase::Idle {
            self.start_work();
        } else {
            self.paused = !self.paused;
        }
    }

    /// Stops the timer and clears the session counter.
    pub fn reset(&mut self) {
        self.phase = FocusPhase::Idle;
        self.paused = false;
        self.remaining = Duration::ZERO;
        self.completed_work_sessions = 0;
    }

    fn next_phase(&mut self) -> FocusPhase {
        match self.phase {
            FocusPhase::Idle => FocusPhase::Work,
            FocusPhase::Work => {
                self.completed_work_sessions += 1;
                let cycle = self.durations.sessions_before_long_break.max(1);
                if self.completed_work_sessions.is_multiple_of(cycle) {
                    FocusPhase::LongBreak
                } else {
                    FocusPhase::ShortBreak
                }
            }
            FocusPhase::ShortBreak | FocusPhase::LongBreak => FocusPhase::Work,
        }
    }

    /// Jumps to the next phase of the cycle (work, then a short or long break, then work again).
    pub fn skip_phase(&mut self) {
        let next = self.next_phase();
        self.enter_phase(next);
    }

    /// Advances the timer by `dt`. Returns the new phase when a phase boundary was crossed.
    ///
    /// Does nothing while idle or paused. A long `dt` (for example after the PC slept) advances
    /// at most one phase, so the user is never dropped several phases ahead.
    pub fn tick(&mut self, dt: Duration) -> Option<FocusPhase> {
        if !self.is_running() {
            return None;
        }
        if dt < self.remaining {
            self.remaining -= dt;
            return None;
        }
        let next = self.next_phase();
        self.enter_phase(next);
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    #[test]
    fn default_durations_are_25_5_15() {
        let d = FocusDurations::default();
        assert_eq!((d.work_min, d.short_break_min, d.long_break_min), (25, 5, 15));
    }

    #[test]
    fn idle_does_not_tick() {
        let mut s = FocusModeState::default();
        assert_eq!(s.phase(), FocusPhase::Idle);
        assert!(!s.is_running());
        assert_eq!(s.tick(MIN), None);
        assert_eq!(s.phase(), FocusPhase::Idle);
    }

    #[test]
    fn work_counts_down_then_short_break() {
        let mut s = FocusModeState::default();
        s.start_work();
        assert!(s.is_running());
        assert_eq!(s.remaining(), 25 * MIN);
        assert_eq!(s.tick(10 * MIN), None);
        assert_eq!(s.remaining(), 15 * MIN);
        assert_eq!(s.tick(15 * MIN), Some(FocusPhase::ShortBreak));
        assert_eq!(s.remaining(), 5 * MIN);
        assert_eq!(s.completed_work_sessions(), 1);
        assert_eq!(s.tick(5 * MIN), Some(FocusPhase::Work));
    }

    #[test]
    fn fourth_session_leads_to_long_break() {
        let mut s = FocusModeState::default();
        s.start_work();
        for _ in 0..3 {
            s.skip_phase();
            assert_eq!(s.phase(), FocusPhase::ShortBreak);
            s.skip_phase();
            assert_eq!(s.phase(), FocusPhase::Work);
        }
        s.skip_phase();
        assert_eq!(s.phase(), FocusPhase::LongBreak);
        assert_eq!(s.remaining(), 15 * MIN);
        assert_eq!(s.completed_work_sessions(), 4);
    }

    #[test]
    fn pause_freezes_the_clock() {
        let mut s = FocusModeState::default();
        s.start_work();
        s.tick(MIN);
        s.toggle_pause();
        assert!(s.is_paused());
        assert!(!s.is_running());
        assert_eq!(s.tick(10 * MIN), None);
        assert_eq!(s.remaining(), 24 * MIN);
        s.toggle_pause();
        assert!(s.is_running());
    }

    #[test]
    fn toggle_pause_while_idle_starts_work() {
        let mut s = FocusModeState::default();
        s.toggle_pause();
        assert_eq!(s.phase(), FocusPhase::Work);
        assert!(s.is_running());
    }

    #[test]
    fn reset_returns_to_idle() {
        let mut s = FocusModeState::default();
        s.start_work();
        s.skip_phase();
        s.reset();
        assert_eq!(s.phase(), FocusPhase::Idle);
        assert_eq!(s.completed_work_sessions(), 0);
        assert_eq!(s.remaining(), Duration::ZERO);
        assert_eq!(s.progress(), 0.0);
    }

    #[test]
    fn huge_tick_advances_only_one_phase() {
        let mut s = FocusModeState::default();
        s.start_work();
        assert_eq!(s.tick(Duration::from_secs(3600 * 5)), Some(FocusPhase::ShortBreak));
        assert_eq!(s.remaining(), 5 * MIN);
    }

    #[test]
    fn formats_and_progress() {
        let mut s = FocusModeState::default();
        s.start_work();
        assert_eq!(s.format_remaining(), "25:00");
        s.tick(Duration::from_millis(500));
        assert_eq!(s.format_remaining(), "25:00");
        s.tick(Duration::from_secs(750) - Duration::from_millis(500));
        assert_eq!(s.format_remaining(), "12:30");
        assert!((s.progress() - 0.5).abs() < 0.001);
    }

    #[test]
    fn zero_minute_config_is_clamped() {
        let mut s = FocusModeState::new(FocusDurations {
            work_min: 0,
            short_break_min: 0,
            long_break_min: 0,
            sessions_before_long_break: 0,
        });
        s.start_work();
        assert_eq!(s.remaining(), MIN);
        s.skip_phase();
        assert_eq!(s.phase(), FocusPhase::LongBreak);
    }
}
