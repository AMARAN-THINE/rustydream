//! Gliding: an atom that moved one tile is drawn on its way there. BYOND reference, "Gliding":
//! `glide_size` is in pixels per server tick along a straight line; 0 is automatic, at least 4 and
//! more where that is needed to keep up.
use std::time::Instant;

pub const TILE: f32 = 32.0;
const AUTOMATIC: f32 = 4.0;
/// Behind by more than this it jumps.
const FARTHEST: f32 = 4.0 * TILE;
/// No more than this is kept in hand for steps that come late, in seconds.
const MOST: f32 = 0.12;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glide {
    /// Where it was drawn when it moved, in pixels from where it is.
    from: (f32, f32),
    /// Pixels per second.
    speed: f32,
    start: Instant,
    /// How long the step was meant to take, in seconds.
    meant: f32,
    /// Seconds after `start` when it shall be there.
    due: f32,
}

/// What decides the speed.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    pub glide_size: f32,
    /// LONG_GLIDE: a diagonal takes no longer than a straight step.
    pub long: bool,
    /// Seconds per server tick.
    pub tick: f32,
    /// Seconds longer than meant to be on the way, see [`Lateness`].
    pub slack: f32,
}

/// How late steps come. BYOND's client is through with a step just when the next is due, so that each one held up by the network is a halt.
/// We stay on the way a little longer, by as much as steps were late not long ago: somebody who walks on never stands still, with a good
/// connection nothing is added.
#[derive(Debug, Clone, Copy, Default)]
pub struct Lateness(f32);

impl Lateness {
    /// The next step came now, after `before`.
    pub fn step(&mut self, before: &Glide, now: Instant) {
        let late = now.saturating_duration_since(before.start).as_secs_f32() - before.meant;
        // Later still: they had stopped.
        if late < 2.0 * MOST {
            self.0 = (self.0 * 0.985).max(late.min(MOST));
        }
    }

    pub fn slack(&self) -> f32 {
        self.0
    }
}

impl Glide {
    /// It moved by `by` tiles just now; `before` is its last glide, over or not. `None`: a jump.
    pub fn step(before: Option<&Glide>, by: (i32, i32), pace: Pace, now: Instant) -> Option<Glide> {
        if by == (0, 0) || by.0.abs() > 1 || by.1.abs() > 1 {
            return None;
        }
        let rest = before.map_or((0.0, 0.0), |g| g.offset(now));
        let from = (rest.0 - by.0 as f32 * TILE, rest.1 - by.1 as f32 * TILE);
        let far = from.0.hypot(from.1);
        if far > FARTHEST {
            return None;
        }
        let mut speed = if pace.glide_size > 0.0 {
            pace.glide_size / pace.tick
        } else {
            // As fast as it takes its steps.
            let since = before.map(|g| now.duration_since(g.start).as_secs_f32()).filter(|s| (0.02..1.0).contains(s));
            (AUTOMATIC / pace.tick).max(since.map_or(0.0, |s| TILE / s))
        };
        if pace.long && by.0 != 0 && by.1 != 0 {
            speed *= std::f32::consts::SQRT_2;
        }
        // Together with what is left of the last step.
        let step = TILE * (by.0 as f32).hypot(by.1 as f32);
        let meant = step / speed;
        // A step after the other keeps the pace of the first, however late this one came; the cushion is refilled little by little.
        let full = meant + pace.slack.min(meant);
        let due = match before.map(|g| g.due - now.duration_since(g.start).as_secs_f32()) {
            Some(left) if left > 0.0 => (left + meant + (full - left - meant) * 0.1).clamp(meant * 0.5, full),
            _ => full,
        };
        Some(Glide { from, speed: far / due, start: now, meant, due })
    }

    /// Pixels from where it is to where it is drawn.
    pub fn offset(&self, now: Instant) -> (f32, f32) {
        let far = self.from.0.hypot(self.from.1);
        let left = far - self.speed * now.saturating_duration_since(self.start).as_secs_f32();
        if left <= 0.0 || far == 0.0 {
            return (0.0, 0.0);
        }
        (self.from.0 * left / far, self.from.1 * left / far)
    }

    pub fn over(&self, now: Instant) -> bool {
        self.offset(now) == (0.0, 0.0)
    }

    /// Too long ago to say anything about the pace.
    pub fn old(&self, now: Instant) -> bool {
        self.over(now) && now.saturating_duration_since(self.start).as_secs_f32() > 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const PACE: Pace = Pace { glide_size: 8.0, long: false, tick: 0.025, slack: 0.0 };

    #[test]
    fn one_step() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        // 8 pixels per 25 ms: 100 ms for a tile.
        let g = Glide::step(None, (1, 0), PACE, t).unwrap();
        assert_eq!((g.offset(t), g.offset(ms(50)), g.offset(ms(100))), ((-32.0, 0.0), (-16.0, 0.0), (0.0, 0.0)));
        assert!(!g.over(ms(99)) && g.over(ms(101)) && !g.old(ms(500)) && g.old(ms(1200)));
        // A diagonal is longer, unless LONG_GLIDE
        let d = Glide::step(None, (1, -1), PACE, t).unwrap();
        assert!(!d.over(ms(135)) && d.over(ms(145)) && d.offset(ms(50)).0 == -d.offset(ms(50)).1);
        assert!(Glide::step(None, (1, -1), Pace { long: true, ..PACE }, t).unwrap().over(ms(101)));
        // Teleports, and no move at all
        assert!([(2, 0), (0, -2), (0, 0)].iter().all(|&by| Glide::step(None, by, PACE, t).is_none()));
    }

    #[test]
    fn steps_that_come_early_join_up() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let a = Glide::step(None, (0, 1), PACE, t).unwrap();
        let b = Glide::step(Some(&a), (0, 1), PACE, ms(75)).unwrap();
        // No jump in the picture: 8 pixels short of the old tile is 40 short of the new one.
        assert_eq!((a.offset(ms(75)), b.offset(ms(75))), ((0.0, -8.0), (0.0, -40.0)));
        assert!(b.over(ms(176)));
        // Hopelessly behind
        assert!((0..9).try_fold(a, |g, _| Glide::step(Some(&g), (0, 1), PACE, t)).is_none());
    }

    #[test]
    fn automatic_speed() {
        let (t, auto) = (Instant::now(), Pace { glide_size: 0.0, ..PACE });
        let ms = |n| t + Duration::from_millis(n);
        // 4 pixels per 25 ms: 200 ms
        let a = Glide::step(None, (1, 0), auto, t).unwrap();
        assert!(!a.over(ms(195)) && a.over(ms(201)));
        // Steps every 100 ms: it keeps up.
        let mut g = a;
        for i in 1..20 {
            g = Glide::step(Some(&g), (1, 0), auto, ms(i * 100)).unwrap();
            assert!(g.offset(ms(i * 100)).0 >= -60.0);
        }
        assert!(g.offset(ms(2000)).0.abs() < 8.0, "{:?}", g.offset(ms(2000)));
    }

    /// Ten seconds of walking, eight steps a second, over the Wi-Fi of a handheld: delays in ms, by ping, 2026-12-31.
    /// How many of 480 pictures show no movement, how many of them in a row, and the most pixels between two.
    /// (These are there and back; a step only comes, so it is better than this.)
    fn walk(cushion: bool) -> (usize, usize, f32) {
        const DELAYS: [f32; 150] = [1.7, 1.4, 1.7, 1.8, 8.6, 1.1, 1.6, 1.6, 0.9, 5.1, 2.4, 5.5, 1.7, 1.9, 1.0, 0.9, 1.1, 3.7, 1.4, 1.4, 1.1, 1.5, 1.4, 29.8, 25.2, 1.6, 6.4, 1.2, 2.7, 2.1, 3.5, 1.1, 1.2, 1.1, 0.9, 1.4, 1.0, 1.4, 11.6, 5.0, 1.4, 1.5, 1.0, 1.6, 4.4, 1.2, 2.3, 3.5, 1.3, 1.0, 2.1, 2.7, 2.6, 5.0, 1.8, 3.2, 4.6, 6.6, 62.9, 143.0, 41.6, 115.0, 13.5, 93.4, 2.5, 67.1, 5.0, 106.0, 6.3, 71.6, 1.2, 20.7, 66.7, 1.8, 13.8, 62.1, 1.1, 31.4, 85.2, 1.3, 26.1, 73.8, 3.8, 22.2, 93.4, 1.0, 19.0, 77.4, 1.5, 11.9, 59.7, 150.0, 47.7, 69.2, 1.5, 1.1, 2.7, 6.1, 1.1, 0.7, 1.0, 1.3, 6.3, 1.2, 1.6, 1.4, 1.4, 4.1, 62.8, 0.8, 1.0, 3.4, 3.5, 1.0, 1.1, 18.6, 0.9, 1.9, 1.2, 3.8, 1.0, 21.3, 1.3, 1.0, 23.6, 1.0, 0.9, 1.0, 16.3, 1.1, 1.4, 3.9, 0.9, 4.1, 1.1, 6.7, 20.8, 2.9, 1.5, 28.6, 1.6, 1.0, 1.1, 46.9, 5.2, 3.9, 4.8, 1.6, 3.5, 2.2];
        let t = Instant::now();
        let at = |s: f32| t + Duration::from_secs_f32(s);
        let (mut late, mut glide, mut steps, mut came, mut last) = (Lateness::default(), None::<Glide>, 0, 0.0f32, None::<f32>);
        let (mut still, mut row, mut longest, mut most) = (0, 0, 0, 0.0f32);
        for picture in 0..600 {
            let now = picture as f32 / 60.0;
            loop {
                // Nothing overtakes: TCP.
                let arrives = came.max(steps as f32 * 0.125 + DELAYS[steps % DELAYS.len()] / 1000.0);
                if arrives > now {
                    break;
                }
                (came, steps) = (arrives, steps + 1);
                if let Some(g) = &glide {
                    late.step(g, at(arrives));
                }
                let pace = Pace { glide_size: 32.0 / 5.0, long: false, tick: 0.025, slack: if cushion { late.slack() } else { 0.0 } };
                glide = Glide::step(glide.as_ref(), (1, 0), pace, at(arrives));
                assert!(glide.is_some(), "no jumps");
            }
            let place = steps as f32 * TILE + glide.as_ref().map_or(0.0, |g| g.offset(at(now)).0);
            // The first two seconds are for learning how late they come.
            if let Some(l) = last.filter(|_| now > 2.0) {
                let stands = place - l < 0.5;
                still += stands as usize;
                row = if stands { row + 1 } else { 0 };
                longest = longest.max(row);
                most = most.max(place - l);
            }
            last = Some(place);
        }
        (still, longest, most)
    }

    #[test]
    fn a_bad_network_does_not_halt_a_walk() {
        let (before, after) = (walk(false), walk(true));
        println!("pictures without movement, in a row, most pixels between two: {before:?} -> {after:?}");
        assert!(before.0 > 20 && before.1 > 2 && after.0 * 5 < before.0 && after.1 <= 1 && after.2 < before.2, "{before:?} {after:?}");
    }
}
