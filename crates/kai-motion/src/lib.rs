//! Shared motion system for the TUI and the GUI.
//!
//! One vocabulary of occasions (`Motion`) with token durations inspired by
//! Material Design 3 (short 50–200ms, medium 250–400ms, long 450–600ms) and
//! easing curves from easings.net. Both surfaces sample the same functions,
//! so a message entering, an approval pulsing or a run finishing feels like
//! the same product everywhere.
//!
//! Reduced motion is a first-class citizen: with it enabled every duration
//! collapses to zero and decorative loops (pulse/shimmer) hold still.

use std::time::Duration;

/// What kind of moment is being animated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Motion {
    /// Micro feedback: hover, selection, toggle (short).
    Micro,
    /// A message/card entering (fade + slide).
    Enter,
    /// A panel expanding/collapsing (shared axis).
    Expand,
    /// Switching between peers with no container relationship (fade through).
    FadeThrough,
    /// Window/panel swap on navigation.
    Navigate,
    /// Approval waiting for a human: attention pulse (looping).
    Attention,
    /// Work in progress: spinner/shimmer (looping).
    Loading,
    /// A run finished successfully: confirmation burst.
    Success,
    /// Something failed: shake + settle.
    Error,
    /// Ambient, decorative only (disabled under reduced motion).
    Ambient,
}

impl Motion {
    /// Token duration for this occasion (Material-style scale).
    pub fn duration(&self) -> Duration {
        use Motion::*;
        match self {
            Micro => Duration::from_millis(150),
            Enter => Duration::from_millis(250),
            Expand => Duration::from_millis(300),
            FadeThrough => Duration::from_millis(350),
            Navigate => Duration::from_millis(400),
            Attention => Duration::from_millis(1200),
            Loading => Duration::from_millis(900),
            Success => Duration::from_millis(700),
            Error => Duration::from_millis(450),
            Ambient => Duration::from_millis(2400),
        }
    }

    pub fn easing(&self) -> Easing {
        use Motion::*;
        match self {
            Micro | Enter | Expand | FadeThrough | Navigate => Easing::EmphasizedOut,
            Attention => Easing::EaseInOut,
            Loading => Easing::Linear,
            Success => Easing::EaseOutBack,
            Error => Easing::EaseOutCubic,
            Ambient => Easing::EaseInOut,
        }
    }

    pub fn is_looping(&self) -> bool {
        matches!(self, Motion::Attention | Motion::Loading | Motion::Ambient)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Easing {
    Linear,
    /// Cubic-bezier(0.2, 0, 0, 1)-ish standard emphasized decelerate.
    EmphasizedOut,
    EaseOutCubic,
    EaseInOut,
    EaseOutBack,
    EaseOutBounce,
}

pub fn ease(easing: Easing, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match easing {
        Easing::Linear => t,
        Easing::EaseOutCubic => 1.0 - (1.0 - t).powi(3),
        Easing::EaseInOut => {
            if t < 0.5 {
                4.0 * t * t * t
            } else {
                1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
            }
        }
        Easing::EmphasizedOut => {
            // Fast attack, long settle: cubic-bezier(0.05, 0.7, 0.1, 1) approximated
            // by a quartic ease-out blended with ease-out cubic.
            let quartic = 1.0 - (1.0 - t).powi(4);
            let cubic = 1.0 - (1.0 - t).powi(3);
            0.6 * quartic + 0.4 * cubic
        }
        Easing::EaseOutBack => {
            let c1 = 1.70158f32;
            let c3 = c1 + 1.0;
            1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
        }
        Easing::EaseOutBounce => {
            let n1 = 7.5625f32;
            let d1 = 2.75f32;
            if t < 1.0 / d1 {
                n1 * t * t
            } else if t < 2.0 / d1 {
                let t = t - 1.5 / d1;
                n1 * t * t + 0.75
            } else if t < 2.5 / d1 {
                let t = t - 2.25 / d1;
                n1 * t * t + 0.9375
            } else {
                let t = t - 2.625 / d1;
                n1 * t * t + 0.984375
            }
        }
    }
}

/// A damped spring sampled at `t` in 0..=1 mapped over `duration`.
/// Small overshoot that settles — used for celebrations and selections.
pub fn spring(t: f32, stiffness: f32, damping: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 {
        return 1.0;
    }
    let decay = (-damping * 12.0 * t).exp();
    let osc = (stiffness * 18.0 * t).cos();
    (1.0 - decay * osc).clamp(0.0, 1.15)
}

/// Per-frame pulse in 0..=1 (smooth up/down), for attention/loading loops.
pub fn pulse(elapsed: Duration, period: Duration, reduced: MotionPrefs) -> f32 {
    if reduced.reduced || period.is_zero() {
        return 0.5;
    }
    let t = (elapsed.as_secs_f32() / period.as_secs_f32()).fract();
    // Triangular wave through ease-in-out: 0 -> 1 -> 0 each period.
    ease(
        Easing::EaseInOut,
        if t < 0.5 { t * 2.0 } else { (1.0 - t) * 2.0 },
    )
}

/// Error shake offset in -1..=1, decaying. `burst` is 0..=1 elapsed fraction.
pub fn shake(elapsed: Duration, duration: Duration, reduced: MotionPrefs) -> f32 {
    if reduced.reduced || duration.is_zero() {
        return 0.0;
    }
    let t = (elapsed.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0);
    if t >= 1.0 {
        return 0.0;
    }
    let decay = 1.0 - t;
    ((elapsed.as_millis() as f32 / 28.0).sin()) * decay
}

/// One running animation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anim {
    pub motion: Motion,
    pub delay: Duration,
}

impl Anim {
    pub fn new(motion: Motion) -> Self {
        Self {
            motion,
            delay: Duration::ZERO,
        }
    }
    pub fn delayed(motion: Motion, delay: Duration) -> Self {
        Self { motion, delay }
    }

    /// Eased progress 0..=1 after `elapsed` (including delay). Looping
    /// motions return the phase within the current cycle.
    pub fn progress(&self, elapsed: Duration, prefs: MotionPrefs) -> f32 {
        if prefs.reduced {
            return 1.0;
        }
        let total = self.motion.duration();
        if total.is_zero() {
            return 1.0;
        }
        let since = elapsed.saturating_sub(self.delay);
        let t = if self.motion.is_looping() {
            (since.as_secs_f32() / total.as_secs_f32()).fract()
        } else {
            since.as_secs_f32() / total.as_secs_f32()
        };
        ease(self.motion.easing(), t.clamp(0.0, 1.0))
    }

    pub fn is_done(&self, elapsed: Duration, prefs: MotionPrefs) -> bool {
        if prefs.reduced || self.motion.is_looping() {
            return prefs.reduced;
        }
        elapsed >= self.delay + self.motion.duration()
    }
}

/// Stagger helper: delay for the `index`-th item of an entering group.
pub fn stagger(index: usize, step_ms: u64, cap_ms: u64) -> Duration {
    Duration::from_millis(((index as u64) * step_ms).min(cap_ms))
}

/// User motion preferences. Reduced motion collapses durations and freezes
/// decorative loops (spinner/caret still communicate state, without moving).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MotionPrefs {
    pub reduced: bool,
}

impl MotionPrefs {
    pub fn full() -> Self {
        Self { reduced: false }
    }
    pub fn reduced() -> Self {
        Self { reduced: true }
    }

    /// Resolve from the environment: `KAI_REDUCED_MOTION=1|0` wins; otherwise
    /// the GTK/KDE settings portal value when available via gsettings.
    pub fn from_env() -> Self {
        if let Ok(v) = std::env::var("KAI_REDUCED_MOTION") {
            let v = v.trim().to_lowercase();
            if v == "1" || v == "true" || v == "yes" {
                return Self::reduced();
            }
            if v == "0" || v == "false" || v == "no" {
                return Self::full();
            }
        }
        Self::from_gsettings()
    }

    fn from_gsettings() -> Self {
        let out = std::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "enable-animations"])
            .output();
        match out {
            Ok(o) if o.status.success() => {
                let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if v == "false" {
                    Self::reduced()
                } else {
                    Self::full()
                }
            }
            Ok(_) => Self::full(),
            Err(_) => Self::full(),
        }
    }

    pub fn duration_for(&self, motion: Motion) -> Duration {
        if self.reduced {
            Duration::ZERO
        } else {
            motion.duration()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_endpoints_are_exact() {
        for e in [
            Easing::Linear,
            Easing::EmphasizedOut,
            Easing::EaseOutCubic,
            Easing::EaseInOut,
            Easing::EaseOutBounce,
        ] {
            assert_eq!(ease(e, 0.0), 0.0, "{e:?}");
            assert_eq!(ease(e, 1.0), 1.0, "{e:?}");
        }
        // ease-out-back overshoots above 1 near the end, then settles at 1.
        let mid = ease(Easing::EaseOutBack, 0.85);
        assert!(mid > 1.0, "back should overshoot, got {mid}");
        assert_eq!(ease(Easing::EaseOutBack, 1.0), 1.0);
    }

    #[test]
    fn emphasized_is_monotonic_and_fast_early() {
        let mut prev = 0.0f32;
        for i in 0..=20 {
            let v = ease(Easing::EmphasizedOut, i as f32 / 20.0);
            assert!(v >= prev - 1e-6, "not monotonic at {i}: {v} < {prev}");
            prev = v;
        }
        // By 25% of the time it should already be most of the way there.
        assert!(ease(Easing::EmphasizedOut, 0.25) > 0.6);
    }

    #[test]
    fn durations_follow_the_token_scale() {
        assert!(Motion::Micro.duration() < Motion::Enter.duration());
        assert!(Motion::Enter.duration() < Motion::Navigate.duration());
        assert!(Motion::Navigate.duration() < Motion::Success.duration());
        assert!(Motion::Attention.is_looping() && Motion::Loading.is_looping());
        assert!(!Motion::Enter.is_looping());
    }

    #[test]
    fn reduced_motion_completes_instantly_and_freezes_loops() {
        let a = Anim::new(Motion::Enter);
        assert_eq!(a.progress(Duration::ZERO, MotionPrefs::reduced()), 1.0);
        assert!(a.is_done(Duration::ZERO, MotionPrefs::reduced()));
        assert_eq!(
            pulse(
                Duration::from_secs(3),
                Duration::from_secs(1),
                MotionPrefs::reduced()
            ),
            0.5
        );
        assert_eq!(
            shake(
                Duration::from_millis(30),
                Motion::Error.duration(),
                MotionPrefs::reduced()
            ),
            0.0
        );
    }

    #[test]
    fn progress_respects_delay_and_finishes() {
        let a = Anim::delayed(Motion::Micro, Duration::from_millis(100));
        let full = MotionPrefs::full();
        assert_eq!(a.progress(Duration::from_millis(50), full), 0.0);
        assert!(a.progress(Duration::from_millis(100 + 75), full) > 0.4);
        assert!(a.is_done(Duration::from_millis(100) + Motion::Micro.duration(), full));
        assert!(!a.is_done(Duration::from_millis(100), full));
    }

    #[test]
    fn spring_settles_at_one_and_overshoots_a_little() {
        assert_eq!(spring(1.0, 1.0, 0.25), 1.0);
        let peak = (0..=100)
            .map(|i| spring(i as f32 / 100.0, 1.0, 0.25))
            .fold(0.0f32, f32::max);
        assert!(peak > 1.0 && peak < 1.2, "peak {peak}");
    }

    #[test]
    fn shake_decays_to_zero() {
        let d = Motion::Error.duration();
        let at_end = shake(d, d, MotionPrefs::full());
        assert_eq!(at_end, 0.0);
        let early = shake(Duration::from_millis(28), d, MotionPrefs::full()).abs();
        assert!(early > 0.2, "early shake should be visible: {early}");
    }

    #[test]
    fn stagger_caps_total_delay() {
        assert_eq!(stagger(0, 40, 200), Duration::ZERO);
        assert_eq!(stagger(2, 40, 200), Duration::from_millis(80));
        assert_eq!(stagger(99, 40, 200), Duration::from_millis(200));
    }
}
