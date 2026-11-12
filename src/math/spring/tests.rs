//! Each damping regime, the presets and the edges of the input range.

use super::reference::{FRAME_RATES, displacement_after};
use super::*;
use std::time::Duration;

/// One spring of each damping regime, the presets among them, and one on
/// either side of critical damping close enough to tell a regime's
/// formula from its neighbour's limit.
const REGIMES: [Transition; 9] = [
    Transition::SNAPPY,
    Transition::SMOOTH,
    Transition::GENTLE,
    Transition::BOUNCY,
    Transition::spring(Duration::from_millis(500), 0.8),
    Transition::spring(Duration::from_millis(300), 1e-4),
    Transition::spring(Duration::from_millis(300), -1e-4),
    Transition::spring(Duration::from_millis(400), -0.5),
    Transition::spring(Duration::from_millis(600), -0.9),
];

/// `spring`'s state after each frame of `seconds` at `fps`, beside the
/// closed form's from the same start.
fn against_the_curve(
    mut spring: Spring1D,
    fps: u32,
    seconds: f64,
    mut check: impl FnMut(u32, (f32, f32), (f64, f64)),
) {
    let (transition, target) = (spring.transition, spring.target);
    let start = (
        f64::from(spring.current - target),
        f64::from(spring.velocity),
    );
    for frame in 1..=(seconds * f64::from(fps)).round() as u32 {
        spring.update(1.0 / fps as f32);
        let (displacement, velocity) = displacement_after(
            transition,
            start.0,
            start.1,
            f64::from(frame) / f64::from(fps),
        );
        check(
            frame,
            (spring.position(), spring.velocity),
            (displacement + f64::from(target), velocity),
        );
    }
}

#[test]
fn a_spring_traces_one_curve_at_every_frame_rate() {
    for transition in REGIMES {
        for fps in FRAME_RATES {
            // 300 px of travel over the second most of it happens in.
            let mut spring = Spring1D::new(50.0).configure(transition);
            spring.set_target(350.0);
            against_the_curve(spring, fps, 1.0, |frame, (x, v), (curve_x, curve_v)| {
                // f32 rounding carried through up to 240 steps: under a
                // hundredth of a pixel, and the same share of the speed.
                assert!(
                    (f64::from(x) - curve_x).abs() < 0.01,
                    "{transition:?} at {fps} fps, frame {frame}: {x}, the curve is at {curve_x}"
                );
                assert!(
                    (f64::from(v) - curve_v).abs()
                        < 0.01 * f64::from(transition.angular_frequency()),
                    "{transition:?} at {fps} fps, frame {frame}: {v} px/s, the curve {curve_v}"
                );
            });
        }
    }
}

#[test]
fn snappy_has_0_38_of_its_way_left_50_ms_after_release() {
    // (1 + ωt)·e^(−ωt) at ωt = 2π · 50 ms / 150 ms.
    let phase = std::f64::consts::TAU / 3.0;
    let left = (1.0 + phase) * (-phase).exp();
    assert!((left - 0.381).abs() < 5e-4, "the closed form leaves {left}");

    for (fps, frames) in [(20, 1), (60, 3), (120, 6), (240, 12)] {
        let (mut x, mut v) = (0.0, 0.0);
        for _ in 0..frames {
            (x, v) = spring_step(x, v, 1.0, Transition::SNAPPY, 1.0 / fps as f32);
        }
        assert!(
            (f64::from(1.0 - x) - left).abs() < 1e-5,
            "{fps} fps leaves {}, the spring {left}",
            1.0 - x
        );
    }
}

#[test]
fn a_retargeted_spring_carries_on_from_its_position_and_velocity() {
    for transition in REGIMES {
        // The curve the first 100 ms follow, and where it leaves the
        // spring: the start of the second curve, toward the new target.
        let (x, v) = displacement_after(transition, -300.0, 0.0, 0.1);
        let (turned_at, turned_velocity) = (x + 350.0, v);

        for fps in FRAME_RATES {
            let mut spring = Spring1D::new(50.0).configure(transition);
            spring.set_target(350.0);
            for _ in 0..fps / 10 {
                spring.update(1.0 / fps as f32);
            }
            assert!(
                (f64::from(spring.position()) - turned_at).abs() < 0.01,
                "{transition:?} at {fps} fps turns at {}, the curve at {turned_at}",
                spring.position()
            );

            let before = (spring.position(), spring.velocity);
            spring.set_target(120.0);
            assert_eq!(
                (spring.position(), spring.velocity),
                before,
                "retargeting moves nothing by itself"
            );

            let mut continued = Spring1D::new(turned_at as f32)
                .configure(transition)
                .with_velocity(turned_velocity as f32);
            continued.set_target(120.0);
            against_the_curve(continued, fps, 0.3, |frame, _, (curve_x, _)| {
                spring.update(1.0 / fps as f32);
                assert!(
                    (f64::from(spring.position()) - curve_x).abs() < 0.01,
                    "{transition:?} at {fps} fps, frame {frame} after the turn: {}, the curve is at {curve_x}",
                    spring.position()
                );
            });
        }
    }
}

#[test]
fn an_instant_spring_is_at_its_target_whatever_time_passed() {
    for dt in [1.0 / 60.0, 0.0, -1.0, f32::NAN] {
        assert_eq!(
            spring_step(20.0, 300.0, 80.0, Transition::INSTANT, dt),
            (80.0, 0.0),
            "after {dt} s"
        );

        let mut spring = Spring1D::new(0.0).configure(Transition::INSTANT);
        spring.set_target(1.0);
        assert!(!spring.update(dt), "at rest after {dt} s");
        assert_eq!(spring.position(), 1.0, "after {dt} s");

        let mut spring = Spring::new(Vec2::ZERO).configure(Transition::INSTANT);
        spring.set_target(Vec2::new(40.0, -90.0));
        assert!(!spring.update(dt), "at rest after {dt} s");
        assert_eq!(spring.position(), Vec2::new(40.0, -90.0), "after {dt} s");
    }
}

#[test]
fn no_time_moves_nothing() {
    for dt in [0.0, -0.016, f32::NEG_INFINITY, f32::NAN] {
        assert_eq!(
            spring_step(20.3, 300.7, 80.1, Transition::SMOOTH, dt),
            (20.3, 300.7),
            "after {dt} s"
        );
    }
}

#[test]
fn all_the_time_there_is_arrives() {
    for transition in REGIMES {
        assert_eq!(
            spring_step(20.0, 300.0, 80.0, transition, f32::INFINITY),
            (80.0, 0.0),
            "{transition:?}"
        );
    }
}

#[test]
fn the_longest_spring_pulls_on_nothing_and_keeps_its_velocity() {
    let longest = Transition::spring(Duration::MAX, 0.3);
    let (x, v) = spring_step(10.0, 4.0, 500.0, longest, 0.5);
    assert_eq!((x, v), (12.0, 4.0));
}

#[test]
fn heavy_damping_over_a_long_step_stays_exact() {
    // cosh and sinh of this step overflow f32; the motion itself is a
    // small, ordinary number.
    let heavy = Transition::spring(Duration::from_millis(250), -0.5);
    let (x, v) = spring_step(0.0, 0.0, 100.0, heavy, 30.0);
    let (curve_x, curve_v) = displacement_after(heavy, -100.0, 0.0, 30.0);
    assert!((f64::from(x) - (curve_x + 100.0)).abs() < 1e-4, "at {x}");
    assert!((f64::from(v) - curve_v).abs() < 1e-4, "moving at {v}");

    // The most damped spring there is creeps, and says so in finite
    // numbers.
    let most_damped = Transition::spring(Duration::from_millis(250), -1.0);
    let (x, v) = spring_step(0.0, 0.0, 100.0, most_damped, 1.0);
    let (curve_x, _) = displacement_after(most_damped, -100.0, 0.0, 1.0);
    assert!(x > 0.0 && x < 0.01, "at {x}");
    assert!((f64::from(x) - (curve_x + 100.0)).abs() < 1e-5, "at {x}");
    assert!(v > 0.0 && v.is_finite(), "moving at {v}");
}

#[test]
fn a_bouncy_spring_overshoots_by_what_its_damping_says() {
    // The first peak of a damped oscillation from rest passes the target
    // by e^(−πζ/√(1 − ζ²)) of the travel.
    for (transition, fps) in [
        (Transition::BOUNCY, 240),
        (Transition::spring(Duration::from_millis(400), 0.5), 240),
        (Transition::spring(Duration::from_millis(400), 0.5), 20),
    ] {
        let zeta = f64::from(transition.damping_ratio());
        let overshoot = (-std::f64::consts::PI * zeta / (1.0 - zeta * zeta).sqrt()).exp();

        let mut spring = Spring1D::new(20.0).configure(transition);
        spring.set_target(200.0);
        let positions: Vec<f32> = (0..2 * fps)
            .map(|_| {
                spring.update(1.0 / fps as f32);
                spring.position()
            })
            .collect();
        let peak = positions.iter().copied().fold(f32::MIN, f32::max);
        let peak_frame = positions.iter().position(|&x| x == peak).unwrap_or(0);

        // A sample lands within half a frame of the true peak, where the
        // curve is flat: at 20 fps that hides up to a fifth of this
        // overshoot, at 240 fps none to speak of.
        let expected = 200.0 + 180.0 * overshoot;
        let hidden = if fps == 20 {
            0.2 * 180.0 * overshoot
        } else {
            0.05
        };
        assert!(
            f64::from(peak) <= expected + 0.01 && f64::from(peak) > expected - hidden,
            "{transition:?} at {fps} fps peaks at {peak}, the curve at {expected}"
        );
        assert!(
            positions[peak_frame..].iter().any(|&x| x < 200.0),
            "{transition:?} at {fps} fps never swings back under the target"
        );
    }
}

#[test]
fn spring1d_set_position_leaves_target_and_velocity() {
    let mut spring = Spring1D::new(0.0);
    spring.set_target(1.0);
    spring.set_velocity(3.0);
    spring.set_position(0.4);
    assert_eq!(spring.current, 0.4);
    assert_eq!(spring.target, 1.0);
    assert_eq!(spring.velocity, 3.0);
}

#[test]
fn spring1d_seeded_velocity_carries_into_update() {
    // At rest exactly on target: only the seeded velocity can move it.
    let mut spring = Spring1D::new(0.5);
    spring.set_velocity(2.0);
    spring.update(1.0 / 60.0);
    assert!(
        spring.current > 0.5,
        "positive seeded velocity must push the spring forward"
    );
}

#[test]
fn spring1d_with_velocity_launches_from_momentum() {
    assert_eq!(Spring1D::new(0.0).with_velocity(30.0).velocity, 30.0);

    // Momentum carries the spring even when it starts already at its
    // target (no spring force yet), where a spring from rest stays put.
    let mut moving = Spring1D::new(0.0).with_velocity(50.0);
    moving.set_target(0.0);
    let mut resting = Spring1D::new(0.0);
    resting.set_target(0.0);
    moving.update(1.0 / 60.0);
    resting.update(1.0 / 60.0);
    assert!(
        moving.position() > resting.position(),
        "initial velocity should launch the spring: moving={}, resting={}",
        moving.position(),
        resting.position()
    );
}

#[test]
fn spring1d_comes_to_rest_on_its_target() {
    for transition in REGIMES {
        let mut spring = Spring1D::new(0.0).configure(transition);
        spring.set_target(10.0);

        let frames = (0..6000).take_while(|_| spring.update(1.0 / 60.0)).count();
        assert!(frames < 6000, "{transition:?} never came to rest");
        assert_eq!(spring.current, spring.target, "{transition:?}");
        assert_eq!(spring.velocity, 0.0, "{transition:?}");
        assert!(!spring.is_animating(), "{transition:?}");
    }
}

#[test]
fn spring1d_lands_once_it_is_within_reach_and_slow() {
    let mut spring = Spring1D::new(99.9995).with_velocity(0.0005);
    spring.set_target(100.0);
    assert!(!spring.update(1.0 / 60.0));
    assert_eq!((spring.position(), spring.velocity), (100.0, 0.0));

    // Passing through the target at speed is not arriving.
    let mut passing = Spring1D::new(99.9995)
        .configure(Transition::BOUNCY)
        .with_velocity(40.0);
    passing.set_target(100.0);
    assert!(passing.update(1.0 / 240.0));
    assert!(passing.position() > 100.0);
}

#[test]
fn a_shorter_spring1d_is_further_along() {
    let mut fast = Spring1D::new(0.0).configure(Transition::SNAPPY);
    let mut slow = Spring1D::new(0.0).configure(Transition::GENTLE);
    fast.set_target(100.0);
    slow.set_target(100.0);

    for _ in 0..6 {
        fast.update(1.0 / 60.0);
        slow.update(1.0 / 60.0);
    }
    assert!(
        fast.position() > slow.position(),
        "fast={}, slow={}",
        fast.position(),
        slow.position()
    );
}

#[test]
fn spring1d_snap_to_target() {
    let mut spring = Spring1D::new(0.0);
    spring.set_target(100.0);
    spring.velocity = 50.0;

    spring.snap_to_target();

    assert_eq!(spring.position(), 100.0);
    assert_eq!(spring.velocity, 0.0);
    assert!(!spring.is_animating());
}

#[test]
fn spring_moves_each_axis_as_its_own_spring() {
    for transition in REGIMES {
        for fps in FRAME_RATES {
            let dt = 1.0 / fps as f32;
            let mut spring = Spring::new(Vec2::new(40.0, 700.0)).configure(transition);
            spring.set_target(Vec2::new(520.0, 90.0));
            let (mut x, mut vx) = (40.0, 0.0);
            let (mut y, mut vy) = (700.0, 0.0);
            // The first 150 ms, before any of these is near enough to land.
            for _ in 0..(0.15 * fps as f32) as u32 {
                assert!(spring.update(dt));
                (x, vx) = spring_step(x, vx, 520.0, transition, dt);
                (y, vy) = spring_step(y, vy, 90.0, transition, dt);
                assert_eq!(
                    spring.position(),
                    Vec2::new(x, y),
                    "{transition:?}, {fps} fps"
                );
                assert_eq!(
                    spring.velocity,
                    Vec2::new(vx, vy),
                    "{transition:?}, {fps} fps"
                );
            }
        }
    }
}

#[test]
fn spring_comes_to_rest_on_its_target() {
    for transition in REGIMES {
        let mut spring = Spring::new(Vec2::ZERO).configure(transition);
        spring.set_target(Vec2::new(10.0, 10.0));

        let frames = (0..6000).take_while(|_| spring.update(1.0 / 60.0)).count();
        assert!(frames < 6000, "{transition:?} never came to rest");
        assert_eq!(spring.current, spring.target, "{transition:?}");
        assert_eq!(spring.velocity, Vec2::ZERO, "{transition:?}");
    }
}

#[test]
fn spring_lands_within_half_a_pixel_when_slow() {
    let mut near = Spring::new(Vec2::new(99.7, 50.0));
    near.set_target(Vec2::new(100.0, 50.0));
    assert!(near.is_animating(), "0.3 px is still a distance");
    assert!(!near.update(1.0 / 60.0));
    assert_eq!(near.position(), Vec2::new(100.0, 50.0));

    // How slow is a speed, not a distance per frame: the same state
    // lands or keeps going at any frame rate alike.
    for fps in FRAME_RATES {
        let dt = 1.0 / fps as f32;
        let mut crossing = Spring::new(Vec2::new(99.9, 50.0)).configure(Transition::BOUNCY);
        crossing.set_target(Vec2::new(100.0, 50.0));
        crossing.velocity = Vec2::new(200.0, 0.0);
        assert!(
            crossing.update(dt),
            "{fps} fps landed a spring crossing at speed"
        );
        assert!(crossing.position().x > 100.0, "{fps} fps");

        let mut drifting = Spring::new(Vec2::new(99.9, 50.0)).configure(Transition::BOUNCY);
        drifting.set_target(Vec2::new(100.0, 50.0));
        drifting.velocity = Vec2::new(8.0, 0.0);
        assert!(
            !drifting.update(dt),
            "{fps} fps kept a settled spring going"
        );
    }
}

#[test]
fn spring_can_be_interrupted() {
    let mut spring = Spring::new(Vec2::ZERO);
    spring.set_target(Vec2::new(100.0, 0.0));
    for _ in 0..10 {
        spring.update(1.0 / 60.0);
    }

    spring.set_target(Vec2::new(-100.0, 0.0));
    for _ in 0..120 {
        spring.update(1.0 / 60.0);
    }

    assert_eq!(spring.position(), Vec2::new(-100.0, 0.0));
}
