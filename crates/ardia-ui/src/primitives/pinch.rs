use gpui::{PinchEvent, TouchPhase};

pub const PINCH_OPEN_AT: f32 = 0.3;
pub const PINCH_CLOSE_AT: f32 = -0.25;
pub const SPREAD_TO_TAB: f32 = 0.4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinchOutcome {
    Open,
    Close,
    Stay,
}

pub fn pinch_outcome(magnification: f32) -> PinchOutcome {
    if magnification >= PINCH_OPEN_AT {
        PinchOutcome::Open
    } else if magnification <= PINCH_CLOSE_AT {
        PinchOutcome::Close
    } else {
        PinchOutcome::Stay
    }
}

fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PinchFollow {
    pub progress: f32,
    pub expand: f32,
}

pub fn pinch_follow(magnification: f32, start_scale: f32) -> PinchFollow {
    if magnification >= 0.0 {
        return PinchFollow {
            progress: 1.0,
            expand: unit(magnification / SPREAD_TO_TAB),
        };
    }
    let span = 1.0 - start_scale;
    PinchFollow {
        progress: if span.abs() < f32::EPSILON {
            0.0
        } else {
            unit((1.0 + magnification - start_scale) / span)
        },
        expand: 0.0,
    }
}

pub fn pinch_shrink(magnification: f32, smallest: f32) -> f32 {
    smallest.max((1.0 + magnification).min(1.0))
}

pub trait PinchMotion {
    fn reduce(&self) -> bool;
    fn idle(&self) -> bool;
    fn accepts(&mut self) -> bool;
    fn yields_after_spread(&self) -> f32;
    fn yielded(&mut self);
    fn begin(&mut self);
    fn follow(&mut self, magnification: f32);
    fn settle(&mut self);
    fn close(&mut self);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PinchTracker {
    magnification: f32,
    owned: bool,
}

impl PinchTracker {
    pub fn magnification(&self) -> f32 {
        self.magnification
    }

    pub fn owns_gesture(&self) -> bool {
        self.owned
    }

    pub fn step(&mut self, event: &PinchEvent, motion: &mut impl PinchMotion) {
        if event.phase == TouchPhase::Started {
            self.magnification = 0.0;
            self.owned = !motion.idle() && motion.accepts();
        }
        if event.delta.is_finite() {
            self.magnification += event.delta;
        }
        if self.owned {
            self.owned = pinch_gesture_step(motion, event.phase, self.magnification);
        }
        if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.magnification = 0.0;
            self.owned = false;
        }
    }
}

pub fn pinch_gesture_step(
    motion: &mut impl PinchMotion,
    phase: TouchPhase,
    magnification: f32,
) -> bool {
    if motion.idle() {
        return true;
    }
    if magnification > motion.yields_after_spread() {
        motion.yielded();
        if !motion.reduce() {
            motion.settle();
        }
        return false;
    }
    pinch_step(motion, phase, magnification);
    true
}

pub fn pinch_step(motion: &mut impl PinchMotion, phase: TouchPhase, magnification: f32) {
    if motion.idle() {
        return;
    }
    if phase == TouchPhase::Started && !motion.reduce() {
        motion.begin();
    }
    if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
        let outcome = if phase == TouchPhase::Ended {
            pinch_outcome(magnification)
        } else {
            PinchOutcome::Stay
        };
        match outcome {
            PinchOutcome::Close => motion.close(),
            PinchOutcome::Open | PinchOutcome::Stay => {
                if !motion.reduce() {
                    motion.settle();
                }
            }
        }
        return;
    }
    if !motion.reduce() {
        motion.follow(magnification);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Log {
        reduce: bool,
        idle: bool,
        accepts: bool,
        calls: Vec<String>,
    }

    impl Default for Log {
        fn default() -> Self {
            Log {
                reduce: false,
                idle: false,
                accepts: true,
                calls: Vec::new(),
            }
        }
    }

    impl PinchMotion for Log {
        fn reduce(&self) -> bool {
            self.reduce
        }
        fn idle(&self) -> bool {
            self.idle
        }
        fn accepts(&mut self) -> bool {
            self.accepts
        }
        fn yields_after_spread(&self) -> f32 {
            0.02
        }
        fn yielded(&mut self) {
            self.calls.push("yielded".into());
        }
        fn begin(&mut self) {
            self.calls.push("begin".into());
        }
        fn follow(&mut self, magnification: f32) {
            self.calls.push(format!("follow {magnification:.2}"));
        }
        fn settle(&mut self) {
            self.calls.push("settle".into());
        }
        fn close(&mut self) {
            self.calls.push("close".into());
        }
    }

    fn gesture(log: &mut Log, steps: &[(TouchPhase, f32)]) -> PinchTracker {
        let mut tracker = PinchTracker::default();
        for (phase, delta) in steps {
            tracker.step(
                &PinchEvent {
                    phase: *phase,
                    delta: *delta,
                    ..Default::default()
                },
                log,
            );
        }
        tracker
    }

    #[test]
    fn outcomes_use_the_old_thresholds() {
        assert_eq!(pinch_outcome(0.3), PinchOutcome::Open);
        assert_eq!(pinch_outcome(-0.25), PinchOutcome::Close);
        assert_eq!(pinch_outcome(0.1), PinchOutcome::Stay);
    }

    #[test]
    fn follow_matches_the_old_curve_and_the_window_only_shrinks() {
        assert_eq!(
            pinch_follow(0.2, 0.6),
            PinchFollow {
                progress: 1.0,
                expand: 0.5
            }
        );
        let shrink = pinch_follow(-0.2, 0.6);
        assert!((shrink.progress - 0.5).abs() < 1e-5 && shrink.expand == 0.0);
        assert_eq!(pinch_shrink(0.4, 0.5), 1.0);
        assert!((pinch_shrink(-0.2, 0.5) - 0.8).abs() < 1e-5);
        assert_eq!(pinch_shrink(-0.8, 0.5), 0.5);
    }

    #[test]
    fn a_step_follows_then_settles_or_closes_and_a_spread_never_opens() {
        let mut log = Log::default();
        pinch_step(&mut log, TouchPhase::Started, 0.0);
        pinch_step(&mut log, TouchPhase::Moved, 0.1);
        pinch_step(&mut log, TouchPhase::Ended, 0.1);
        assert_eq!(log.calls, ["begin", "follow 0.00", "follow 0.10", "settle"]);
        let mut log = Log::default();
        pinch_step(&mut log, TouchPhase::Ended, 0.5);
        pinch_step(&mut log, TouchPhase::Cancelled, -0.5);
        assert_eq!(log.calls, ["settle", "settle"]);
        let mut reduced = Log {
            reduce: true,
            ..Log::default()
        };
        pinch_step(&mut reduced, TouchPhase::Started, 0.0);
        pinch_step(&mut reduced, TouchPhase::Ended, -0.3);
        assert_eq!(reduced.calls, ["close"]);
        let mut idle = Log {
            idle: true,
            ..Log::default()
        };
        pinch_step(&mut idle, TouchPhase::Ended, -0.5);
        assert!(idle.calls.is_empty());
    }

    #[test]
    fn a_gesture_is_owned_or_left_to_the_page_as_it_begins() {
        let mut declined = Log {
            accepts: false,
            ..Log::default()
        };
        let tracker = gesture(
            &mut declined,
            &[
                (TouchPhase::Started, 0.0),
                (TouchPhase::Moved, -0.3),
                (TouchPhase::Ended, 0.0),
            ],
        );
        assert!(declined.calls.is_empty(), "{:?}", declined.calls);
        assert!(!tracker.owns_gesture());
        let mut accepted = Log::default();
        gesture(
            &mut accepted,
            &[
                (TouchPhase::Started, 0.0),
                (TouchPhase::Moved, -0.3),
                (TouchPhase::Ended, 0.0),
            ],
        );
        assert_eq!(accepted.calls.last().map(String::as_str), Some("close"));
    }

    #[test]
    fn a_gesture_that_spreads_past_the_limit_yields_for_good_with_or_without_reduce_motion() {
        for reduce in [false, true] {
            let mut spread = Log {
                reduce,
                ..Log::default()
            };
            gesture(
                &mut spread,
                &[
                    (TouchPhase::Started, 0.0),
                    (TouchPhase::Moved, 0.2),
                    (TouchPhase::Moved, 0.2),
                    (TouchPhase::Moved, -0.4),
                    (TouchPhase::Moved, -0.3),
                    (TouchPhase::Ended, 0.0),
                ],
            );
            assert!(
                !spread.calls.iter().any(|c| c == "close"),
                "{reduce}: {:?}",
                spread.calls
            );
            assert_eq!(spread.calls.iter().filter(|c| *c == "yielded").count(), 1);
            let mut pinch = Log {
                reduce,
                ..Log::default()
            };
            gesture(
                &mut pinch,
                &[
                    (TouchPhase::Started, 0.0),
                    (TouchPhase::Moved, 0.01),
                    (TouchPhase::Moved, -0.31),
                    (TouchPhase::Ended, 0.0),
                ],
            );
            assert_eq!(
                pinch.calls.last().map(String::as_str),
                Some("close"),
                "{reduce}: {:?}",
                pinch.calls
            );
        }
    }
}
