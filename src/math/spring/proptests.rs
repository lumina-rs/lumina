//! What holds for any spring a caller can describe, at any frame rate.

use super::reference::{FRAME_RATES, displacement_after};
use super::*;
use proptest::prelude::*;
use std::ops::Range;
use std::time::Duration;

/// Durations of any length within a range of seconds.
fn durations(seconds: Range<f32>) -> impl Strategy<Value = Duration> {
    seconds.prop_map(Duration::from_secs_f32)
}

/// Any duration a caller can pass: all of them, and the ten seconds from
/// zero that a draw over all of them never lands in.
fn any_duration() -> impl Strategy<Value = Duration> {
    prop_oneof![
        any::<Duration>(),
        (0_u64..10_000_000_000).prop_map(Duration::from_nanos),
    ]
}

/// Any spring a caller can describe that moves in a time worth testing:
/// 50 ms to 2 s, from heavily overdamped to undamped.
fn transitions() -> impl Strategy<Value = Transition> {
    (durations(0.05..2.0), -0.95_f32..=1.0)
        .prop_map(|(duration, bounce)| Transition::spring(duration, bounce))
}

proptest! {
    #[test]
    fn spring_step_is_finite_for_any_spring_and_time(
        current in -1e30_f32..1e30,
        velocity in -1e30_f32..1e30,
        target in -1e30_f32..1e30,
        duration in any_duration(),
        bounce in any::<f32>(),
        dt in any::<f32>(),
    ) {
        let transition = Transition::spring(duration, bounce);
        let (position, velocity) = spring_step(current, velocity, target, transition, dt);
        prop_assert!(position.is_finite(), "position {position} from {transition:?} over {dt} s");
        prop_assert!(velocity.is_finite(), "velocity {velocity} from {transition:?} over {dt} s");
    }

    /// The property the closed form exists for: however an interval is
    /// cut into frames, the spring ends it in the same place.
    #[test]
    fn one_step_lands_where_many_do(
        transition in transitions(),
        start in -1000.0_f32..1000.0,
        velocity in -5000.0_f32..5000.0,
        target in -1000.0_f32..1000.0,
        dt in 0.001_f32..0.5,
        frames in 2_u8..=24,
    ) {
        let (whole, whole_velocity) = spring_step(start, velocity, target, transition, dt);
        let (mut position, mut speed) = (start, velocity);
        for _ in 0..frames {
            (position, speed) =
                spring_step(position, speed, target, transition, dt / f32::from(frames));
        }

        // Each step rounds to f32, a few parts in 10⁷ of the motion's
        // scale; 24 of them stay well inside one part in 10⁴.
        let omega = transition.angular_frequency();
        let scale = (start - target).abs() + velocity.abs() / omega + 1.0;
        prop_assert!(
            (position - whole).abs() < 1e-4 * scale,
            "{frames} frames reach {position}, one step {whole} ({transition:?}, {dt} s)"
        );
        prop_assert!(
            (speed - whole_velocity).abs() < 1e-4 * scale * omega,
            "{frames} frames move at {speed}, one step {whole_velocity} ({transition:?}, {dt} s)"
        );
    }

    #[test]
    fn spring_step_traces_the_closed_form_at_every_frame_rate(
        transition in transitions(),
        start in -1000.0_f32..1000.0,
        velocity in -5000.0_f32..5000.0,
        target in -1000.0_f32..1000.0,
    ) {
        let omega = transition.angular_frequency();
        let scale = (start - target).abs() + velocity.abs() / omega + 1.0;
        for fps in FRAME_RATES {
            let dt = 1.0 / fps as f32;
            let (mut position, mut speed) = (start, velocity);
            for frame in 1..=fps {
                (position, speed) = spring_step(position, speed, target, transition, dt);
                let (expected, expected_speed) = displacement_after(
                    transition,
                    f64::from(start - target),
                    f64::from(velocity),
                    f64::from(frame) / f64::from(fps),
                );
                // f32 rounding carried through up to 240 steps.
                prop_assert!(
                    (f64::from(position - target) - expected).abs() < 1e-4 * f64::from(scale),
                    "{fps} fps, frame {frame}: at {position}, the curve is at {}",
                    expected + f64::from(target)
                );
                prop_assert!(
                    (f64::from(speed) - expected_speed).abs() < 1e-4 * f64::from(scale * omega),
                    "{fps} fps, frame {frame}: moving at {speed}, the curve at {expected_speed}"
                );
            }
        }
    }

    #[test]
    fn spring_step_converges_to_target(
        duration in durations(0.05..1.0),
        bounce in -0.5_f32..0.5,
    ) {
        let target = 100.0;
        let transition = Transition::spring(duration, bounce);
        for fps in FRAME_RATES {
            let dt = 1.0 / fps as f32;
            let (mut pos, mut vel) = (0.0_f32, 0.0_f32);
            for _ in 0..5 * fps {
                (pos, vel) = spring_step(pos, vel, target, transition, dt);
            }
            prop_assert!(
                (pos - target).abs() < 1.0,
                "spring did not converge at {fps}fps: pos={pos}, target={target}, {transition:?}"
            );
        }
    }

    #[test]
    fn spring1d_is_finite_whatever_it_is_configured_with(
        start in -1e6_f32..1e6,
        target in -1e6_f32..1e6,
        duration in any_duration(),
        bounce in any::<f32>(),
    ) {
        let mut spring = Spring1D::new(start).configure(Transition::spring(duration, bounce));
        spring.set_target(target);
        for _ in 0..60 {
            spring.update(1.0 / 60.0);
        }
        prop_assert!(spring.position().is_finite(), "Spring1D position is not finite");
        prop_assert!(spring.velocity.is_finite(), "Spring1D velocity is not finite");
    }

    #[test]
    fn critically_damped_spring1d_never_overshoots(
        start in -1000.0_f32..1000.0,
        target in -1000.0_f32..1000.0,
        duration in durations(0.05..2.0),
        fps in prop::sample::select(FRAME_RATES.to_vec()),
    ) {
        // Critical damping is the fastest approach that never passes the
        // target: from rest, every sample is nearer than the last.
        let mut spring = Spring1D::new(start).configure(Transition::spring(duration, 0.0));
        spring.set_target(target);
        let toward = (target - start).signum();
        let mut previous = start;
        for _ in 0..5 * fps {
            spring.update(1.0 / fps as f32);
            let x = spring.position();
            prop_assert!((x - previous) * toward >= 0.0, "turned back to {x} from {previous}");
            prop_assert!((target - x) * toward >= 0.0, "passed {target}, at {x}");
            previous = x;
        }
    }

    // --- Spring (2D) property tests ---

    #[test]
    fn spring_is_finite_whatever_it_is_configured_with(
        start_x in -1000.0_f32..1000.0,
        start_y in -1000.0_f32..1000.0,
        target_x in -1000.0_f32..1000.0,
        target_y in -1000.0_f32..1000.0,
        duration in any_duration(),
        bounce in any::<f32>(),
        dt in 0.001_f32..0.02,
    ) {
        let mut spring = Spring::new(Vec2::new(start_x, start_y))
            .configure(Transition::spring(duration, bounce));
        spring.set_target(Vec2::new(target_x, target_y));
        for _ in 0..120 {
            spring.update(dt);
            prop_assert!(spring.position().is_finite(), "at {:?}", spring.position());
            prop_assert!(spring.velocity.is_finite(), "moving at {:?}", spring.velocity);
        }
    }

    #[test]
    fn spring_converges_to_target(
        start_x in -1000.0_f32..1000.0,
        start_y in -1000.0_f32..1000.0,
        target_x in -1000.0_f32..1000.0,
        target_y in -1000.0_f32..1000.0,
        duration in durations(0.1..1.5),
        bounce in -0.8_f32..0.5,
    ) {
        let start = Vec2::new(start_x, start_y);
        let target = Vec2::new(target_x, target_y);
        let mut spring = Spring::new(start).configure(Transition::spring(duration, bounce));
        spring.set_target(target);
        // 60 seconds at 60fps — very generous for highly overdamped springs
        for _ in 0..3600 {
            spring.update(1.0 / 60.0);
        }
        let distance = (spring.position() - target).length();
        prop_assert!(distance < 1.0,
            "Spring did not converge: distance={}, pos={:?}, target={:?}",
            distance, spring.position(), target);
    }

    #[test]
    fn spring_settled_means_at_target(
        start_x in -1000.0_f32..1000.0,
        start_y in -1000.0_f32..1000.0,
        target_x in -1000.0_f32..1000.0,
        target_y in -1000.0_f32..1000.0,
        transition in transitions(),
    ) {
        let mut spring = Spring::new(Vec2::new(start_x, start_y)).configure(transition);
        spring.set_target(Vec2::new(target_x, target_y));
        for _ in 0..5000 {
            if !spring.update(1.0 / 60.0) {
                prop_assert_eq!(spring.position(), spring.target);
                prop_assert_eq!(spring.velocity, Vec2::ZERO);
                prop_assert!(!spring.is_animating());
                break;
            }
        }
    }

    #[test]
    fn spring_retarget_preserves_position(
        start_x in -1000.0_f32..1000.0,
        start_y in -1000.0_f32..1000.0,
        target1_x in -1000.0_f32..1000.0,
        target1_y in -1000.0_f32..1000.0,
        target2_x in -1000.0_f32..1000.0,
        target2_y in -1000.0_f32..1000.0,
        transition in transitions(),
        steps_before in 1_usize..30,
    ) {
        let mut spring = Spring::new(Vec2::new(start_x, start_y)).configure(transition);
        spring.set_target(Vec2::new(target1_x, target1_y));
        for _ in 0..steps_before {
            spring.update(1.0 / 60.0);
        }
        let before = (spring.position(), spring.velocity);
        spring.set_target(Vec2::new(target2_x, target2_y));
        prop_assert_eq!((spring.position(), spring.velocity), before);
    }
}
