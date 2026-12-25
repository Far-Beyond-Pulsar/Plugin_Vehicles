//! The drift assist: it reads from the pedals and the wheel that the driver
//! wants to slide, then helps to start the slide and to hold it.
//!
//! The slide is read at the rear axle: at the centre of mass a full-lock turn
//! that does not slide at all already shows a large angle. Two numbers carry
//! over ([`DriftState`]): `intent` rises while the handbrake is held, and
//! `control` while the driver counter-steers a slide with the throttle open.
//! A lift or the brake drops `control` at once, so that steering against a
//! slide to get out of it still works.
//!
//! The help itself:
//!
//! - **Start.** While the slide is asked for and still shallow, the rear
//!   tires hold less sideways, the more the further the wheel is turned.
//! - **Steer.** The wheels may turn further than the speed curve allows, and
//!   follow where the front of the vehicle goes, so that a wheel held still
//!   holds the slide and turning it changes its angle ([`crate::steer`]).
//! - **Catch.** Past a slide that can still be held the rear tires grip more,
//!   a driven rear gets less throttle, and the body's turn is damped.
//!
//! At strength 0 nothing here does anything.

use glam::Vec3;

use crate::spec::VehicleSpec;
use crate::state::{BodyMotion, Controls, DriftState};

/// Slower than this, m/s, the way a vehicle moves says nothing.
const MOVING: f32 = 1.0;
/// How fast `intent` rises and `control` falls, shares a second.
const INTENT_RISE: f32 = 3.3;
const INTENT_FALL: f32 = 1.0;
const CONTROL_FALL: f32 = 4.0;
/// The slide from which the driver can hold it, radians, without and with
/// intent.
const HOLDS_FROM: [f32; 2] = [0.35, 0.14];
/// The slide past which it is caught, and where the catch is at its most,
/// radians. How far ahead the slide is looked at, seconds.
const CATCH_FROM: f32 = 0.70;
const CATCH_FULL: f32 = 1.05;
const LOOK_AHEAD: f32 = 0.15;
/// The slide up to which starting is helped, radians.
const START_BELOW: f32 = 0.45;
/// The most sideways grip taken off the rear to start, and added to catch.
const LOOSEN: f32 = 0.45;
const HOLD_ON: f32 = 0.5;
/// The most throttle taken off a driven rear to catch.
const LIFT: f32 = 0.8;
/// How fast the catch damps the turn of the body, shares a second.
const DAMP: f32 = 4.0;

/// How the rear axle moves over the ground.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Slide {
    /// Between where the vehicle points and where its rear goes, radians;
    /// positive with the tail moving to the right. 0 when slow or backwards.
    pub angle: f32,
    /// m/s.
    pub speed: f32,
}

/// What the assist does to this step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Help {
    /// How far the steering may go past the speed curve, 0 to 1.
    pub widen: f32,
    /// How much of the way the wheels follow where the front goes, 0 to 1.
    pub follow: f32,
    /// Multiplies the rear tires' sideways force.
    pub rear_grip: f32,
    /// Multiplies the throttle.
    pub throttle: f32,
    /// How fast the turn that deepens the slide is damped, shares a second.
    pub damping: f32,
}

impl Default for Help {
    fn default() -> Self {
        Self {
            widen: 0.0,
            follow: 0.0,
            rear_grip: 1.0,
            throttle: 1.0,
            damping: 0.0,
        }
    }
}

/// The place (from the object's origin) midway between the wheels of the
/// rearmost axle.
pub fn rear_axle(spec: &VehicleSpec) -> Vec3 {
    let rear = spec
        .wheels
        .iter()
        .map(|wheel| wheel.mount.z)
        .fold(f32::NEG_INFINITY, f32::max);
    let (mut sum, mut count) = (Vec3::ZERO, 0.0);
    for wheel in spec.wheels.iter().filter(|w| w.mount.z > rear - 0.05) {
        sum += wheel.mount;
        count += 1.0;
    }
    sum / f32::max(count, 1.0)
}

/// How the rear axle of `body` slides.
pub fn rear_slide(spec: &VehicleSpec, body: &BodyMotion) -> Slide {
    let place = body.rotation * (rear_axle(spec) - spec.body.center_of_mass);
    let moving = body.rotation.inverse() * body.velocity_at(place);
    let (forward, right) = (-moving.z, moving.x);
    let speed = forward.hypot(right);
    let angle = if speed > MOVING && forward > 0.0 {
        right.atan2(forward)
    } else {
        0.0
    };
    Slide { angle, speed }
}

fn toward(value: f32, target: f32, step: f32) -> f32 {
    value + (target - value).clamp(-step, step)
}

/// How far `value` is from `from` (0) to `to` (1).
fn part(from: f32, to: f32, value: f32) -> f32 {
    ((value - from) / (to - from)).clamp(0.0, 1.0)
}

/// Reads the driver for `seconds` and says how to help.
pub fn advance(
    spec: &VehicleSpec,
    body: &BodyMotion,
    controls: &Controls,
    seconds: f32,
    state: &mut DriftState,
) -> Help {
    let strength = spec.assists.drift;
    if strength <= 0.0 || seconds <= 0.0 {
        *state = DriftState::default();
        return Help::default();
    }
    let slide = rear_slide(spec, body);
    let size = slide.angle.abs();
    let rate = (size - state.slide.abs()) / seconds;
    state.slide = slide.angle;

    let rear = spec
        .wheels
        .iter()
        .max_by(|a, b| a.mount.z.total_cmp(&b.mount.z));
    let peak = rear.map_or(0.14, |wheel| wheel.tire.peak_angle);
    if controls.handbrake > 0.0 {
        let step = INTENT_RISE * controls.handbrake * seconds;
        state.intent = toward(state.intent, 1.0, step);
    } else if size < peak {
        state.intent = toward(state.intent, 0.0, INTENT_FALL * seconds);
    }

    let from = HOLDS_FROM[0] + (HOLDS_FROM[1] - HOLDS_FROM[0]) * state.intent * strength;
    // Positive: the wheel is turned against the slide.
    let against = controls.steer * slide.angle.signum();
    let backs_off = controls.brake > 0.1
        || controls.throttle < 0.15
        || (against < -0.5 && rate > 0.0 && size > CATCH_FROM);
    if size < from || backs_off {
        state.control = toward(state.control, 0.0, CONTROL_FALL * seconds);
    } else if against > -0.3 && controls.throttle >= 0.3 {
        let rise = if state.intent > 0.5 {
            INTENT_RISE
        } else {
            INTENT_FALL
        };
        state.control = toward(state.control, 1.0, rise * seconds);
    }

    let asked = state.intent.max(state.control);
    let ahead = size + LOOK_AHEAD * rate.max(0.0);
    let catching = part(CATCH_FROM, CATCH_FULL, ahead) * strength * part(0.05, 0.3, asked);
    let starting =
        state.intent * (1.0 - state.control) * (1.0 - part(0.5, 1.0, size / START_BELOW));
    Help {
        widen: asked * strength,
        follow: state.control * strength,
        rear_grip: 1.0 - LOOSEN * strength * starting * controls.steer.abs() + HOLD_ON * catching,
        throttle: 1.0 - LIFT * catching,
        damping: DAMP * catching,
    }
}
