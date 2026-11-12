//! The textbook spring in `f64`, which the tests measure `spring_step` against.

use crate::api::Transition;

/// Where the displacement `x0`, moving at `v0`, is `t` seconds later: the
/// textbook solution of `x'' = −ω²·x − 2ζω·x'` in each damping regime,
/// in `f64`, written without anything [`spring_step`](super::spring_step)
/// is built from.
pub fn displacement_after(transition: Transition, x0: f64, v0: f64, t: f64) -> (f64, f64) {
    // The duration in the f32 seconds `spring_step` works from, so both
    // describe one spring.
    let omega = std::f64::consts::TAU / f64::from(transition.duration().as_secs_f32());
    let zeta = f64::from(transition.damping_ratio());
    if zeta < 1.0 {
        let ringing = omega * (1.0 - zeta * zeta).sqrt();
        let (a, b) = (x0, (v0 + zeta * omega * x0) / ringing);
        let decay = (-zeta * omega * t).exp();
        let (sin, cos) = (ringing * t).sin_cos();
        (
            decay * (a * cos + b * sin),
            decay
                * ((b * ringing - zeta * omega * a) * cos - (a * ringing + zeta * omega * b) * sin),
        )
    } else if zeta == 1.0 {
        let b = v0 + omega * x0;
        let decay = (-omega * t).exp();
        (decay * (x0 + b * t), decay * (b - omega * (x0 + b * t)))
    } else {
        let root = (zeta * zeta - 1.0).sqrt();
        let (slow, fast) = (-omega * (zeta - root), -omega * (zeta + root));
        let a = (v0 - fast * x0) / (slow - fast);
        let b = x0 - a;
        let (slow_decay, fast_decay) = ((slow * t).exp(), (fast * t).exp());
        (
            a * slow_decay + b * fast_decay,
            a * slow * slow_decay + b * fast * fast_decay,
        )
    }
}

/// The frame rates a spring has to trace one curve at.
pub const FRAME_RATES: [u32; 5] = [20, 30, 60, 120, 240];
