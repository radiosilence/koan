//! How things move under a finger and after it lets go, as iOS moves them:
//! the numbers every gesture in the kit is built on, so that a scroll, a
//! swipe back, a sheet pulled down and a row swiped feel like one platform
//! in every app.
//!
//! - `Decay`: momentum after a fling, the velocity multiplied by a rate once
//!   a millisecond (`UIScrollView.DecelerationRate`), and where it would come
//!   to rest (`project`), which is what a release decides by.
//! - `Spring`: a spring of unit mass named by its response and bounce, as
//!   SwiftUI names one, and the presets the system uses.
//! - `rubber_band`: how far content shows pulled past an end.
//! - `commits`: whether a release goes on or comes back, from where it was
//!   let go and where its momentum would carry it.
//! - `snap`: the resting place nearest to where a fling would end.
//!
//! The derivations, the measurements and their sources are in
//! `docs/design/motion.md`. Positions are in points (or any unit the caller
//! keeps to) and velocities in those units a second.

use std::f32::consts::PI;
use std::time::Duration;

/// Momentum after a release: the velocity is multiplied by `rate` once a
/// millisecond, so it decays exponentially and the motion has a closed form.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decay {
    rate: f32,
}

impl Decay {
    /// A scroll view's deceleration (`.normal`): the velocity halves every
    /// 346 ms, and a fling travels half its speed's worth of a second.
    pub const NORMAL: Decay = Decay { rate: 0.998 };

    /// Paged and snapped content's deceleration (`.fast`): the velocity
    /// halves every 69 ms.
    pub const FAST: Decay = Decay { rate: 0.99 };

    /// How close to its end a decay counts as stopped, in points.
    pub const REST: f32 = 0.5;

    /// A decay at `rate` a millisecond, between 0 and 1.
    pub fn new(rate: f32) -> Self {
        Self {
            rate: rate.clamp(0.5, 0.9999),
        }
    }

    /// The exponent a second: the velocity at `t` is `v0 · e^(k·t)`.
    fn k(self) -> f32 {
        1000.0 * self.rate.ln()
    }

    /// The velocity `t` after a release at `velocity`.
    pub fn velocity_at(self, velocity: f32, t: Duration) -> f32 {
        velocity * (self.k() * t.as_secs_f32()).exp()
    }

    /// How far it has travelled `t` after a release at `velocity`.
    pub fn offset_at(self, velocity: f32, t: Duration) -> f32 {
        let k = self.k();
        velocity * ((k * t.as_secs_f32()).exp() - 1.0) / k
    }

    /// How far a release at `velocity` travels before it rests: what a
    /// release is judged by (UIKit's `project`, exact rather than Apple's
    /// slide's approximation, so the motion lands where it was judged to).
    pub fn project(self, velocity: f32) -> f32 {
        -velocity / self.k()
    }

    /// How long a release at `velocity` takes to come within `REST` of where
    /// it rests: three to four seconds for a typical fling, the long tail
    /// iOS has.
    pub fn duration(self, velocity: f32) -> Duration {
        let k = self.k();
        let left = velocity.abs() / -k;
        if left <= Self::REST {
            return Duration::ZERO;
        }
        Duration::from_secs_f32((-k * Self::REST / velocity.abs()).ln() / k)
    }
}

/// A damped spring of unit mass, as `Animated::throw` and the kit's
/// releases run one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    /// The stiffness, per second squared.
    pub stiffness: f32,
    /// The damping, per second.
    pub damping: f32,
}

impl Spring {
    /// The navigation stack's push and pop, and the keyboard: Core
    /// Animation's mass-3, stiffness-1000 curve, critically damped. It
    /// settles in half a second.
    pub const PUSH: Spring = Spring::critical(0.344);

    /// SwiftUI's default and `.smooth`: half a second, no bounce.
    pub const SMOOTH: Spring = Spring::critical(0.5);

    /// `.snappy`: half a second, a little bounce.
    pub const SNAPPY: Spring = Spring {
        stiffness: 157.913_67,
        damping: 21.362_83,
    };

    /// `.bouncy`: half a second, a visible bounce. For a release with
    /// momentum; a tap's motion never bounces.
    pub const BOUNCY: Spring = Spring {
        stiffness: 157.913_67,
        damping: 17.592_92,
    };

    /// `.interactiveSpring`: quick and nearly still, for a value chasing a
    /// finger.
    pub const INTERACTIVE: Spring = Spring {
        stiffness: 1_754.596_3,
        damping: 72.047_19,
    };

    /// A dialog or an action sheet coming and going.
    pub const DIALOG: Spring = Spring {
        stiffness: 522.35,
        damping: 45.71,
    };

    /// A critically damped spring of `response` seconds, the period it
    /// would have undamped: the quickest that never overshoots.
    pub const fn critical(response: f32) -> Spring {
        let omega = 2.0 * PI / response;
        Spring {
            stiffness: omega * omega,
            damping: 2.0 * omega,
        }
    }

    /// The spring SwiftUI makes of a perceptual duration (`response`, in
    /// seconds) and a `bounce`: 0 is critically damped, 0.3 bounces visibly,
    /// below 0 is slower to arrive without overshooting.
    pub fn new(response: f32, bounce: f32) -> Spring {
        let response = response.max(0.01);
        let zeta = if bounce >= 0.0 {
            1.0 - bounce.min(1.0)
        } else {
            1.0 / (1.0 + bounce.max(-0.99))
        };
        Spring {
            stiffness: (2.0 * PI / response).powi(2),
            damping: 4.0 * PI * zeta / response,
        }
    }

    /// Its damping ratio: 1 is critical, below bounces.
    pub fn ratio(self) -> f32 {
        self.damping / (2.0 * self.stiffness.sqrt())
    }

    /// Where it stands `t` after setting off `from` its end with `velocity`
    /// (both relative to the end), closed form, so any frame rate draws the
    /// same curve.
    pub fn displacement(self, from: f32, velocity: f32, t: f32) -> f32 {
        let omega = self.stiffness.sqrt();
        let zeta = self.ratio();
        if zeta < 1.0 - 1e-4 {
            let beta = zeta * omega;
            let wd = omega * (1.0 - zeta * zeta).sqrt();
            (-beta * t).exp()
                * (from * (wd * t).cos() + (velocity + beta * from) / wd * (wd * t).sin())
        } else if zeta > 1.0 + 1e-4 {
            let root = (zeta * zeta - 1.0).sqrt();
            let (r1, r2) = (-omega * (zeta - root), -omega * (zeta + root));
            let a = (velocity - r2 * from) / (r1 - r2);
            a * (r1 * t).exp() + (from - a) * (r2 * t).exp()
        } else {
            (-omega * t).exp() * (from + (velocity + omega * from) * t)
        }
    }
}

/// How much of a finger's travel past an end shows: UIKit's constant.
const RUBBER: f32 = 0.55;

/// How far content shows pulled for a finger `past` its end, in a view
/// `dimension` long along the pull: it follows at first and gives less the
/// further it goes, never reaching the whole dimension.
pub fn rubber_band(past: f32, dimension: f32) -> f32 {
    let dimension = dimension.max(1.0);
    past.signum() * (1.0 - 1.0 / (past.abs() * RUBBER / dimension + 1.0)) * dimension
}

/// The finger travel that shows content pulled `shown`: `rubber_band`
/// undone.
pub fn rubber_band_travel(shown: f32, dimension: f32) -> f32 {
    let dimension = dimension.max(1.0);
    let shown = shown.abs().min(dimension * 0.99) * shown.signum();
    shown.signum() * dimension * (1.0 / (1.0 - shown.abs() / dimension) - 1.0) / RUBBER
}

/// Whether a release `at` a progress from 0 to 1, moving at `velocity`
/// progress a second, goes on to 1 rather than back to 0: where its
/// momentum would carry it is past half way, and it was not flung back. A
/// swipe back, a sheet pulled down, a drawer: one screen a second is enough
/// to go however little it travelled.
pub fn commits(at: f32, velocity: f32) -> bool {
    // A finger moving back toward where it started meant to stay.
    if velocity < -0.15 {
        return false;
    }
    at + Decay::NORMAL.project(velocity) > 0.5
}

/// The resting place in `stops` nearest to where a release at `from`
/// moving at `velocity` would come to rest under `decay`; `from` itself
/// when there are none.
pub fn snap(from: f32, velocity: f32, decay: Decay, stops: &[f32]) -> f32 {
    let end = from + decay.project(velocity);
    stops
        .iter()
        .copied()
        .min_by(|a, b| (a - end).abs().total_cmp(&(b - end).abs()))
        .unwrap_or(from)
}

/// The page a pager lands on, released `at` a position counted in pages
/// moving at `velocity` pages a second, having started on `began`: a flick
/// moves one page its way, a slow drag the nearest page, and never more
/// than one from where it began.
pub fn page(at: f32, velocity: f32, began: i64, pages: i64) -> i64 {
    // A flick is anything faster than a fifth of a page a second.
    let lean = if velocity.abs() > 0.2 {
        0.5 * velocity.signum()
    } else {
        0.0
    };
    ((at + lean).round() as i64)
        .clamp(began - 1, began + 1)
        .clamp(0, (pages - 1).max(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32, within: f32) -> bool {
        (a - b).abs() <= within
    }

    #[test]
    fn a_fling_travels_half_its_speed_and_stops_in_seconds() {
        let normal = Decay::NORMAL;
        assert!(near(normal.project(1000.0), 499.5, 0.5));
        assert!(near(Decay::FAST.project(1000.0), 99.5, 0.2));
        // Its velocity halves every 346 ms.
        let half = normal.velocity_at(1000.0, Duration::from_millis(346));
        assert!(near(half, 500.0, 2.0), "{half}");
        // It ends where it was projected to.
        let long = normal.offset_at(1000.0, Duration::from_secs(30));
        assert!(near(long, normal.project(1000.0), 0.01));
        // The long tail: 3.1 s for 500 pt/s, 3.8 s for 2000.
        assert!(near(normal.duration(500.0).as_secs_f32(), 3.10, 0.02));
        assert!(near(normal.duration(2000.0).as_secs_f32(), 3.80, 0.02));
        assert_eq!(normal.duration(0.5), Duration::ZERO);
        // At its duration it is within `REST` of the end.
        let t = normal.duration(2000.0);
        let left = normal.project(2000.0) - normal.offset_at(2000.0, t);
        assert!(near(left, Decay::REST, 0.01), "{left}");
    }

    #[test]
    fn springs_match_apples_numbers() {
        // `Spring(duration: 0.5, bounce: 0.3)` is (1, 157.9, 17.6).
        let bouncy = Spring::new(0.5, 0.3);
        assert!(near(bouncy.stiffness, 157.9, 0.1) && near(bouncy.damping, 17.6, 0.1));
        let same = |a: Spring, b: Spring| {
            near(a.stiffness, b.stiffness, 1e-2) && near(a.damping, b.damping, 1e-3)
        };
        assert!(same(bouncy, Spring::BOUNCY));
        assert!(same(Spring::new(0.5, 0.15), Spring::SNAPPY));
        let smooth = Spring::new(0.5, 0.0);
        assert!(near(smooth.stiffness, Spring::SMOOTH.stiffness, 0.01));
        assert!(near(smooth.damping, Spring::SMOOTH.damping, 0.01));
        // `.interactiveSpring`: response 0.15, damping fraction 0.86.
        let interactive = Spring::new(0.15, 0.14);
        assert!(near(
            interactive.stiffness,
            Spring::INTERACTIVE.stiffness,
            0.5
        ));
        assert!(near(interactive.damping, Spring::INTERACTIVE.damping, 0.05));
        // The push is Core Animation's mass 3, stiffness 1000, critically
        // damped: within 1e-3 of its end at half a second.
        assert!(near(Spring::PUSH.stiffness, 1000.0 / 3.0, 1.0));
        assert!(near(Spring::PUSH.ratio(), 1.0, 1e-4));
        assert!(Spring::PUSH.displacement(1.0, 0.0, 0.506).abs() < 1.1e-3);
        assert!(Spring::PUSH.displacement(1.0, 0.0, 0.45).abs() > 1e-3);
        // Below zero, it is overdamped.
        assert!(Spring::new(0.5, -0.5).ratio() > 1.5);
    }

    #[test]
    fn a_spring_starts_where_and_as_fast_as_it_was_let_go() {
        for spring in [Spring::PUSH, Spring::BOUNCY, Spring::new(0.4, -0.5)] {
            let (from, velocity) = (-0.4, 3.0);
            assert!(near(spring.displacement(from, velocity, 0.0), from, 1e-5));
            let dt = 1e-4;
            let moved = (spring.displacement(from, velocity, dt) - from) / dt;
            assert!(near(moved, velocity, 0.05), "{moved}");
            assert!(spring.displacement(from, velocity, 3.0).abs() < 1e-3);
        }
        // A bouncy one passes its end; a critical one never does.
        let over =
            (0..200).any(|i| Spring::BOUNCY.displacement(1.0, 0.0, i as f32 / 200.0) < -0.01);
        let never = (0..200).all(|i| Spring::PUSH.displacement(1.0, 0.0, i as f32 / 200.0) >= 0.0);
        assert!(over && never);
    }

    #[test]
    fn the_rubber_band_gives_less_the_further_it_goes() {
        let first = rubber_band(100.0, 800.0);
        assert!(first < 100.0 * RUBBER + 1e-3);
        assert!(rubber_band(200.0, 800.0) - first < first);
        assert!(rubber_band(1e6, 800.0) < 800.0);
        assert_eq!(rubber_band(-100.0, 800.0), -first);
        for past in [-300.0, -1.0, 0.0, 5.0, 250.0] {
            assert!(near(
                rubber_band_travel(rubber_band(past, 800.0), 800.0),
                past,
                1e-2
            ));
        }
    }

    #[test]
    fn a_release_goes_on_by_where_its_momentum_takes_it() {
        // Past half and still: on. Short of half and still: back.
        assert!(commits(0.6, 0.0));
        assert!(!commits(0.4, 0.0));
        // A screen a second goes from the very start.
        assert!(commits(0.02, 1.0));
        assert!(!commits(0.02, 0.8));
        // Flung back, it stays however far it went.
        assert!(!commits(0.9, -0.5));
    }

    #[test]
    fn a_fling_snaps_to_the_stop_nearest_its_end() {
        let stops = [0.0, 300.0, 600.0];
        assert_eq!(snap(100.0, 0.0, Decay::NORMAL, &stops), 0.0);
        assert_eq!(snap(100.0, 800.0, Decay::NORMAL, &stops), 600.0);
        assert_eq!(snap(100.0, 400.0, Decay::NORMAL, &stops), 300.0);
        assert_eq!(snap(5.0, 0.0, Decay::NORMAL, &[]), 5.0);
    }

    #[test]
    fn a_pager_moves_one_page_a_flick() {
        assert_eq!(page(1.3, 0.0, 1, 5), 1);
        assert_eq!(page(1.6, 0.0, 1, 5), 2);
        assert_eq!(page(1.1, 2.0, 1, 5), 2);
        assert_eq!(page(0.9, -2.0, 1, 5), 0);
        // A flick back from a little way on returns to where it began.
        assert_eq!(page(1.1, -2.0, 1, 5), 1);
        // Never two pages from where it began, nor past either end.
        assert_eq!(page(2.9, 5.0, 1, 5), 2);
        assert_eq!(page(0.1, -5.0, 0, 5), 0);
        assert_eq!(page(3.8, 5.0, 4, 5), 4);
    }
}
