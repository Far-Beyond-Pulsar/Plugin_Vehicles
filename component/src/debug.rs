//! The wheels of the vehicles in play as lines: what each looks along, where
//! it touches, the load on it and the tire's force. The plugin's root hands
//! them to the editor viewport.

use std::sync::atomic::{AtomicBool, Ordering};

use glam::{DVec3, Vec3};
use pulsar_scenedb::World;

use crate::component::VehicleComponent;
use crate::driver::WheelLines;

const RAY_ON_GROUND: [f32; 4] = [0.35, 0.9, 0.45, 1.0];
const RAY_IN_AIR: [f32; 4] = [0.95, 0.3, 0.25, 1.0];
const CONTACT: [f32; 4] = [1.0, 0.85, 0.2, 1.0];
const LOAD: [f32; 4] = [0.3, 0.65, 1.0, 1.0];
const TIRE: [f32; 4] = [1.0, 0.35, 0.9, 1.0];

/// A force of the vehicle's whole weight is drawn this long, metres.
const WEIGHT_LENGTH: f32 = 3.0;
/// Half the length of the cross at a contact, metres.
const CROSS: f64 = 0.08;

/// Whether the project asked for the lines; set each frame of play.
static DRAW: AtomicBool = AtomicBool::new(false);

pub(crate) fn set(draw: bool) {
    DRAW.store(draw, Ordering::Relaxed);
}

/// A line: two ends and a colour.
pub type Line = ([DVec3; 2], [f32; 4]);

fn wheel(lines: &WheelLines, weight: f32, out: &mut Vec<Line>) {
    let color = match lines.contact {
        Some(_) => RAY_ON_GROUND,
        None => RAY_IN_AIR,
    };
    let end = lines.contact.map_or(lines.ray[1], |contact| {
        let way = (lines.ray[1] - lines.ray[0]).normalize_or_zero();
        lines.ray[0] + way * (contact - lines.ray[0]).dot(way)
    });
    out.push(([lines.ray[0], end], color));
    let Some(at) = lines.contact else {
        return;
    };
    for axis in [DVec3::X, DVec3::Y, DVec3::Z] {
        out.push(([at - axis * CROSS, at + axis * CROSS], CONTACT));
    }
    let scale = WEIGHT_LENGTH / weight.max(1.0);
    let arrow = |force: Vec3| [at, at + (force * scale).as_dvec3()];
    out.push((arrow(lines.load), LOAD));
    out.push((arrow(lines.tire), TIRE));
}

/// The lines of every vehicle in play; none while the setting is off or
/// nothing plays.
pub fn lines(world: &World) -> Vec<Line> {
    let mut out = Vec::new();
    if !DRAW.load(Ordering::Relaxed) {
        return out;
    }
    for (_, vehicle) in world.query::<&VehicleComponent>() {
        let Some(link) = &vehicle.kept.live else {
            continue;
        };
        link.look(|shown| {
            for lines in &shown.lines {
                wheel(lines, shown.weight, &mut out);
            }
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wheel_in_the_air_is_its_ray_alone() {
        let mut lines = WheelLines {
            ray: [DVec3::Y, DVec3::ZERO],
            ..WheelLines::default()
        };
        let mut out = Vec::new();
        wheel(&lines, 1000.0, &mut out);
        assert_eq!(out, [(lines.ray, RAY_IN_AIR)]);

        lines.contact = Some(DVec3::Y * 0.25);
        lines.load = Vec3::Y * 500.0;
        out.clear();
        wheel(&lines, 1000.0, &mut out);
        assert_eq!(out.len(), 6);
        assert_eq!(out[0], ([DVec3::Y, DVec3::Y * 0.25], RAY_ON_GROUND));
        assert_eq!(out[4].0[1], DVec3::Y * 1.75);
    }
}
