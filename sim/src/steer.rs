//! From the steering wheel to each wheel's angle.

use glam::Vec3;

use crate::drift::{self, Help};
use crate::spec::VehicleSpec;
use crate::state::BodyMotion;

/// The body's slide is only steered against above this speed, m/s.
const SLIDING_ABOVE: f32 = 3.0;

/// Below this speed the grip does not limit the steering, m/s.
const LIMITED_ABOVE: f32 = 3.0;
/// The rear axle's slide past which the tail counts as out, radians.
const SLIDES: f32 = 0.1;
/// The share of the tire's peak slip angle left above what the turn itself
/// asks of the wheels.
const SLIP_ROOM: f32 = 0.05;
/// The share of the tipping force the steering may ask for.
const TIPPING_ROOM: f32 = 0.7;

/// What the vehicle and the ground allow of a turn.
struct Limits {
    /// The largest angle the tires can use, radians.
    grip: f32,
    /// The largest that does not tip the vehicle over, radians; infinite for
    /// one that slides before it tips.
    tipping: f32,
}

/// The angles past which steering at `speed` m/s is of no use, on ground
/// with the grip factor `ground` under `gravity` m/s².
fn limits(spec: &VehicleSpec, speed: f32, ground: f32, gravity: f32) -> Limits {
    let front = spec
        .wheels
        .iter()
        .min_by(|a, b| a.mount.z.total_cmp(&b.mount.z));
    let (front_z, peak) = front.map_or((0.0, 0.14), |w| (w.mount.z, w.tire.peak_angle));
    let wheelbase = (spec.steering.pivot - front_z).abs().max(0.1);
    let grip = spec
        .wheels
        .iter()
        .map(|wheel| wheel.tire.grip[1])
        .fold(f32::INFINITY, f32::min);
    let grip = if grip.is_finite() {
        grip * ground
    } else {
        ground
    };
    // Half the track of the narrowest axle over the height of the centre of
    // mass: the sideways g at which the inner wheels lift.
    let mut track = f32::INFINITY;
    let mut floor = 0.0;
    for axle in 0..spec.axles.len() {
        let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
        for (_, wheel) in spec.wheels_of(axle) {
            left = left.min(wheel.mount.x);
            right = right.max(wheel.mount.x);
        }
        if right - left > 0.1 {
            track = track.min(right - left);
        }
    }
    for wheel in &spec.wheels {
        floor += (wheel.mount.y - wheel.radius) / spec.wheels.len() as f32;
    }
    let height = (spec.body.center_of_mass.y - floor).max(0.01);
    let tips_at = track / (2.0 * height);
    let turn = |sideways: f32| (wheelbase * sideways * gravity / speed.powi(2).max(1.0)).atan();
    Limits {
        grip: turn(grip) + SLIP_ROOM * peak,
        tipping: if tips_at < grip {
            turn(TIPPING_ROOM * tips_at)
        } else {
            f32::INFINITY
        },
    }
}

/// `angle` kept within `limit` either side of straight ahead. With the tail
/// out (`slide`, the rear axle's angle), the side that steers against it
/// reaches as far past `travel` (where the front goes): that is never taken
/// away.
fn within(angle: f32, limit: f32, travel: f32, slide: f32) -> f32 {
    let right = if slide > SLIDES { travel.max(0.0) } else { 0.0 };
    let left = if slide < -SLIDES {
        travel.min(0.0)
    } else {
        0.0
    };
    angle.clamp(left - limit, right + limit)
}

/// The steering angle `seconds` after `angle`, radians, positive to the
/// right: towards `input` (-1 to 1) of the largest angle at this speed, as
/// fast as the wheels turn, with the counter-steering help.
pub fn advance(
    spec: &VehicleSpec,
    input: f32,
    body: &BodyMotion,
    angle: f32,
    seconds: f32,
    help: &Help,
    ground: Ground,
) -> f32 {
    let steering = &spec.steering;
    let speed = body.linear.length();
    let most = steering.max_angle.peak();
    let curve = steering.max_angle.at(speed);
    let mut target = input.clamp(-1.0, 1.0) * (curve + (most - curve) * help.widen);
    // Where the front of the vehicle goes, as a wheel angle.
    let front = spec
        .wheels
        .iter()
        .map(|wheel| wheel.mount.z)
        .fold(f32::INFINITY, f32::min);
    let front = Vec3::new(
        spec.body.center_of_mass.x,
        spec.body.center_of_mass.y,
        front,
    );
    let place = body.rotation * (front - spec.body.center_of_mass);
    let moving = body.rotation.inverse() * body.velocity_at(place);
    let travel = if speed > SLIDING_ABOVE && moving.z < 0.0 {
        moving.x.atan2(-moving.z)
    } else {
        0.0
    };
    if help.follow > 0.0 && travel != 0.0 {
        // Held still the wheels go with the travel; turning them moves the
        // slide from there.
        let held = travel + input.clamp(-1.0, 1.0) * curve;
        target += (held - target) * help.follow;
    }
    if steering.counter_steer > 0.0 && speed > SLIDING_ABOVE {
        // Towards where the body goes, by the angle of its slide.
        let right = body.linear.dot(body.rotation * Vec3::X);
        let forward = body.forward_speed();
        if forward > 0.0 {
            let fade = ((speed - SLIDING_ABOVE) / SLIDING_ABOVE).min(1.0);
            target += steering.counter_steer * fade * right.atan2(forward);
        }
    }
    let mut target = target.clamp(-most, most);
    let help_grip = spec.assists.grip_steering;
    if help_grip > 0.0 && speed > LIMITED_ABOVE {
        let limits = limits(spec, speed, ground.grip, ground.gravity);
        let slide = drift::rear_slide(spec, body).angle;
        let held = within(target, limits.grip, travel, slide);
        // A slide that is asked for takes the grip limit back; the tipping
        // one stays.
        target += (held - target) * help_grip * (1.0 - help.widen);
        let upright = within(target, limits.tipping, travel, slide);
        target += (upright - target) * help_grip;
    }
    let turn = steering.rate * seconds.max(0.0);
    let angle = if angle.is_finite() { angle } else { 0.0 };
    let result = angle + (target - angle).clamp(-turn, turn);
    if result.is_finite() {
        result.clamp(-most, most)
    } else {
        angle
    }
}

/// What the steering assist takes from the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ground {
    /// The grip factor of the surfaces under the wheels.
    pub grip: f32,
    /// m/s².
    pub gravity: f32,
}

impl Default for Ground {
    fn default() -> Self {
        Self {
            grip: 1.0,
            gravity: 9.81,
        }
    }
}

/// The angle of wheel `index` at the steering angle `angle`, radians: its
/// axle's share, turned more on the inside of the bend.
pub fn wheel_angle(spec: &VehicleSpec, index: usize, angle: f32) -> f32 {
    let Some(wheel) = spec.wheels.get(index) else {
        return 0.0;
    };
    let axle = angle * spec.axles[wheel.axle].steer;
    // Ackermann: all wheels roll about one centre on the pivot's line,
    // `tan d_w = L tan d / (L - x tan d)`.
    let ahead = spec.steering.pivot - wheel.mount.z;
    let (mut middle, mut count) = (0.0, 0.0);
    for (_, other) in spec.wheels_of(wheel.axle) {
        middle += other.mount.x;
        count += 1.0;
    }
    let aside = wheel.mount.x - middle / f32::max(count, 1.0);
    let rest = ahead - aside * axle.tan();
    if ahead.abs() < 0.01 || rest * ahead <= 0.0 {
        return axle.clamp(-1.5, 1.5);
    }
    let true_angle = (ahead * axle.tan() / rest).atan();
    let result = axle + spec.steering.ackermann * (true_angle - axle);
    if result.is_finite() {
        result.clamp(-1.5, 1.5)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample;

    #[test]
    fn the_inner_wheel_turns_further_and_both_about_one_centre() {
        let spec = sample::hatchback();
        let (left, right) = (wheel_angle(&spec, 0, 0.3), wheel_angle(&spec, 1, 0.3));
        assert!(right > 0.3 && left < 0.3, "{left} {right}");
        // Both axle lines meet the rear axle's line at one point.
        let centre = |i: usize, angle: f32| spec.wheels[i].mount.x + 2.5 / angle.tan();
        assert!((centre(0, left) - centre(1, right)).abs() < 1.0e-3);
        assert_eq!(wheel_angle(&spec, 2, 0.3), 0.0);
    }
}
