// SPDX-License-Identifier: GPL-3.0-only

//! What fingers on the terminal mean.
//!
//! One finger scrolls, and a flick keeps going. A tap clicks. A finger that rests selects, and two
//! fingers change the size of the text. This module only follows the fingers; the terminal box
//! decides what a tap or a scrolled distance does in the program that is running.

use cosmic::iced::{Point, touch::Finger};
use std::time::{Duration, Instant};

/// How far a finger moves before it scrolls.
const SLOP: f32 = 8.0;
/// Only the end of the movement counts for the speed of a flick.
const VELOCITY_WINDOW: Duration = Duration::from_millis(90);
/// A finger that rests this long before it is lifted does not flick.
const REST_BEFORE_LIFT: Duration = Duration::from_millis(60);
/// Time constant of the friction, in seconds.
const FRICTION: f32 = 0.38;
/// Speeds in pixels per second.
const MIN_FLING: f32 = 80.0;
const MAX_FLING: f32 = 6000.0;
/// The distance between two fingers changes by this factor for one step of the text size.
const ZOOM_STEP: f32 = 1.12;
/// Fingers that are close together say little about a zoom.
const MIN_SPREAD: f32 = 40.0;

/// What to do after an event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    None,
    Tap(Point),
    /// Pixels, positive when the finger moves down
    Scroll(f32),
    /// Steps, positive for larger text
    Zoom(i32),
    /// The end of the selection follows the finger.
    Select(Point),
    /// The finger that selected was lifted.
    Selected(Point),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Mode {
    #[default]
    Idle,
    Pressed,
    /// The finger stopped a fling, so it does not tap.
    Caught,
    Scrolling,
    Selecting,
    Pinching {
        spread: f32,
    },
    /// Wait until every finger is up.
    Done,
}

#[derive(Debug, Default)]
pub struct Touch {
    mode: Mode,
    fingers: Vec<(Finger, Point)>,
    start: Point,
    samples: Vec<(Instant, f32)>,
    fling: Option<(f32, Instant)>,
}

impl Touch {
    /// Whether a finger is on the terminal.
    pub fn is_down(&self) -> bool {
        !self.fingers.is_empty()
    }

    pub fn is_flinging(&self) -> bool {
        self.fling.is_some()
    }

    pub fn press(&mut self, id: Finger, position: Point, now: Instant) {
        let was_flinging = self.fling.take().is_some();
        self.fingers.retain(|(finger, _)| *finger != id);
        self.fingers.push((id, position));

        self.mode = match self.fingers[..] {
            [_] => {
                self.start = position;
                self.samples = vec![(now, position.y)];
                if was_flinging {
                    Mode::Caught
                } else {
                    Mode::Pressed
                }
            }
            [(_, a), (_, b)] if self.mode != Mode::Selecting => Mode::Pinching {
                spread: a.distance(b).max(MIN_SPREAD),
            },
            _ => Mode::Done,
        };
    }

    pub fn moved(&mut self, id: Finger, position: Point, now: Instant) -> Action {
        let Some((_, last)) = self.fingers.iter_mut().find(|(finger, _)| *finger == id) else {
            return Action::None;
        };
        let distance = position.y - last.y;
        *last = position;

        match self.mode {
            Mode::Pressed | Mode::Caught => {
                self.samples.push((now, position.y));
                if self.start.distance(position) > SLOP {
                    self.mode = Mode::Scrolling;
                }
                Action::None
            }
            Mode::Scrolling => {
                self.samples.push((now, position.y));
                self.samples
                    .retain(|(at, _)| now.duration_since(*at) <= VELOCITY_WINDOW);
                Action::Scroll(distance)
            }
            Mode::Selecting => Action::Select(position),
            Mode::Pinching { spread } => {
                let [(_, a), (_, b)] = self.fingers[..] else {
                    return Action::None;
                };
                let new = a.distance(b).max(MIN_SPREAD);
                let steps = ((new / spread).ln() / ZOOM_STEP.ln()).trunc();
                if steps == 0.0 {
                    return Action::None;
                }
                self.mode = Mode::Pinching {
                    spread: spread * ZOOM_STEP.powf(steps),
                };
                Action::Zoom(steps as i32)
            }
            Mode::Idle | Mode::Done => Action::None,
        }
    }

    pub fn lifted(&mut self, id: Finger, position: Point, now: Instant) -> Action {
        let Some(index) = self.fingers.iter().position(|(finger, _)| *finger == id) else {
            return Action::None;
        };
        self.fingers.remove(index);

        if self.is_down() {
            self.mode = Mode::Done;
            return Action::None;
        }

        match std::mem::take(&mut self.mode) {
            Mode::Pressed => Action::Tap(position),
            Mode::Scrolling => {
                self.fling = self.velocity(now).map(|velocity| (velocity, now));
                Action::None
            }
            Mode::Selecting => Action::Selected(position),
            _ => Action::None,
        }
    }

    /// The compositor took the finger, for example for a gesture.
    pub fn lost(&mut self, id: Finger) {
        // A finger is also reported as lost after it was lifted.
        if self.fingers.iter().any(|(finger, _)| *finger == id) {
            *self = Self::default();
        }
    }

    /// The finger rested. Returns where, if this starts a selection.
    pub fn rested(&mut self) -> Option<Point> {
        matches!(self.mode, Mode::Pressed | Mode::Caught).then(|| {
            self.mode = Mode::Selecting;
            self.fingers[0].1
        })
    }

    /// The distance that a flick moved the text since the last frame.
    pub fn frame(&mut self, now: Instant) -> Option<f32> {
        let (velocity, last) = self.fling?;
        let elapsed = now.duration_since(last).as_secs_f32();
        let slower = velocity * (-elapsed / FRICTION).exp();

        self.fling = (slower.abs() > MIN_FLING / 4.0).then_some((slower, now));
        Some((velocity - slower) * FRICTION)
    }

    pub fn stop(&mut self) {
        self.fling = None;
    }

    fn velocity(&self, now: Instant) -> Option<f32> {
        let (first, last) = (self.samples.first()?, self.samples.last()?);
        let elapsed = last.0.duration_since(first.0).as_secs_f32();

        if now.duration_since(last.0) > REST_BEFORE_LIFT || elapsed < 0.001 {
            return None;
        }
        let velocity = (last.1 - first.1) / elapsed;
        (velocity.abs() > MIN_FLING).then(|| velocity.clamp(-MAX_FLING, MAX_FLING))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Finger = Finger(1);
    const B: Finger = Finger(2);

    fn at(y: f32) -> Point {
        Point::new(50.0, y)
    }

    fn ms(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn a_short_touch_taps() {
        let now = Instant::now();
        let mut touch = Touch::default();
        touch.press(A, at(10.0), now);
        assert_eq!(touch.moved(A, at(14.0), ms(now, 20)), Action::None);
        assert_eq!(
            touch.lifted(A, at(14.0), ms(now, 40)),
            Action::Tap(at(14.0))
        );
        touch.lost(A);
        assert!(!touch.is_down());
    }

    #[test]
    fn a_flick_keeps_going_and_a_finger_catches_it() {
        let now = Instant::now();
        let mut touch = Touch::default();
        touch.press(A, at(300.0), now);
        for step in 1..=10 {
            let _ = touch.moved(A, at(300.0 - 20.0 * step as f32), ms(now, 10 * step));
        }
        assert_eq!(touch.lifted(A, at(100.0), ms(now, 105)), Action::None);
        assert!(touch.is_flinging());

        let mut distance = 0.0;
        for step in 1..=20 {
            distance += touch.frame(ms(now, 105 + 16 * step)).unwrap_or_default();
        }
        assert!(distance < -200.0, "{distance}");

        touch.press(A, at(200.0), ms(now, 500));
        assert!(!touch.is_flinging());
        assert_eq!(touch.lifted(A, at(200.0), ms(now, 520)), Action::None);
    }

    #[test]
    fn a_fling_ends() {
        let now = Instant::now();
        let mut touch = Touch {
            fling: Some((3000.0, now)),
            ..Touch::default()
        };
        let mut frames = 0;
        while touch.is_flinging() {
            frames += 1;
            let _ = touch.frame(ms(now, 16 * frames));
            assert!(frames < 300);
        }
        assert_eq!(touch.frame(ms(now, 16 * (frames + 1))), None);
    }

    #[test]
    fn a_finger_that_rests_before_it_is_lifted_does_not_flick() {
        let now = Instant::now();
        let mut touch = Touch::default();
        touch.press(A, at(0.0), now);
        let _ = touch.moved(A, at(50.0), ms(now, 20));
        assert_eq!(touch.moved(A, at(90.0), ms(now, 40)), Action::Scroll(40.0));
        let _ = touch.lifted(A, at(90.0), ms(now, 200));
        assert!(!touch.is_flinging());
    }

    #[test]
    fn a_resting_finger_selects() {
        let now = Instant::now();
        let mut touch = Touch::default();
        touch.press(A, at(10.0), now);
        assert_eq!(touch.rested(), Some(at(10.0)));
        assert_eq!(
            touch.moved(A, at(60.0), ms(now, 600)),
            Action::Select(at(60.0))
        );
        assert_eq!(
            touch.lifted(A, at(60.0), ms(now, 700)),
            Action::Selected(at(60.0))
        );
    }

    #[test]
    fn two_fingers_zoom_and_do_not_tap_afterwards() {
        let now = Instant::now();
        let mut touch = Touch::default();
        touch.press(A, at(100.0), now);
        touch.press(B, at(200.0), now);
        assert_eq!(touch.rested(), None);
        assert_eq!(touch.moved(B, at(205.0), now), Action::None);
        assert_eq!(touch.moved(B, at(230.0), now), Action::Zoom(2));
        assert_eq!(touch.moved(B, at(195.0), now), Action::Zoom(-2));
        assert_eq!(touch.lifted(B, at(195.0), now), Action::None);
        assert_eq!(touch.moved(A, at(300.0), now), Action::None);
        assert_eq!(touch.lifted(A, at(300.0), now), Action::None);
        assert!(!touch.is_down());
    }
}
