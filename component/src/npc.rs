//! NPCs drive: the vehicles as movers of the NPC plugin's movement contract
//! (`npcs_api`). The NPC plugin finds the way; here it is turned into the
//! same pedals a player or a script sets.

use std::collections::BTreeMap;

use glam::{DVec2, DVec3};
use npcs_api::{Body, Mover, Order, Progress};
use parking_lot::Mutex;
use pulsar_scene_model::hierarchy_transform::world_transform_of;
use pulsar_scenedb::{Entity, World};

use crate::autopilot::{Drive, Pedals, Pilot, Sense};
use crate::component::VehicleComponent;
use crate::session::rotation;

/// Slower than this, m/s, a vehicle that was let go stands.
const STANDS: f32 = 0.3;
/// The reach of one whose files are not read yet, metres.
const REACH: f32 = 2.5;

/// The vehicles of a session as the NPC plugin sees them.
#[derive(Default)]
pub(crate) struct NpcDriver(Mutex<Driven>);

#[derive(Default)]
struct Driven {
    /// Each vehicle's object, and its component.
    cars: BTreeMap<u64, Entity>,
    /// Those an NPC drives or has just let go of, by object.
    held: BTreeMap<u64, Held>,
}

struct Held {
    pilot: Pilot,
    /// Ordered in this frame.
    ordered: bool,
}

impl NpcDriver {
    pub(crate) fn join(&self, object: Entity, instance: Entity) {
        self.0.lock().cars.insert(object.bits(), instance);
    }

    pub(crate) fn leave(&self, instance: Entity) {
        self.0.lock().cars.retain(|_, &mut car| car != instance);
    }
}

impl Mover for NpcDriver {
    fn bodies(&self, world: &World, out: &mut Vec<Body>) {
        for (&object, &instance) in &self.0.lock().cars {
            let Some(vehicle) = world.get::<VehicleComponent>(instance) else {
                continue;
            };
            let spec = vehicle.kept.live.as_ref().map(|link| &link.spec);
            let reach = spec.map_or(REACH, |spec| {
                let reach = spec.wheels.iter();
                let reach = reach.map(|wheel| wheel.mount.x.hypot(wheel.mount.z) + wheel.radius);
                reach.fold(0.0, f32::max)
            });
            out.push(Body {
                object: Entity::from_bits(object),
                reach,
            });
        }
    }

    fn drive(&self, world: &mut World, orders: &[Order], out: &mut Vec<Progress>) {
        let driven = &mut *self.0.lock();
        for held in driven.held.values_mut() {
            held.ordered = false;
        }
        for order in orders {
            let key = order.object.bits();
            let Some(&instance) = driven.cars.get(&key) else {
                out.push(Progress::Failed("the vehicle is gone".into()));
                continue;
            };
            let held = driven.held.entry(key).or_insert_with(|| Held {
                pilot: Pilot::default(),
                ordered: true,
            });
            held.ordered = true;
            out.push(steer(world, instance, order, &mut held.pilot));
        }
        let cars = &driven.cars;
        driven.held.retain(|object, held| {
            // Brought to a stop, then parked and let be.
            held.ordered
                || cars
                    .get(object)
                    .is_some_and(|&instance| !stop(world, instance))
        });
    }
}

fn steer(world: &mut World, instance: Entity, order: &Order, pilot: &mut Pilot) -> Progress {
    let Some(vehicle) = world.get::<VehicleComponent>(instance) else {
        return Progress::Failed("the vehicle is gone".into());
    };
    let live = vehicle.kept.live.as_ref();
    // Its files are still being read.
    let Some(spec) = live.map(|link| link.spec.clone()) else {
        return Progress::Moving;
    };
    let forward_speed = f64::from(vehicle.forward_speed);
    let Some(pose) = world_transform_of(world, order.object) else {
        return Progress::Failed("the vehicle is nowhere".into());
    };
    let at = DVec3::from(pose.position);
    let back = rotation(&pose).inverse();
    // Seen from above, in the vehicle's axes: it looks along -Z.
    let own = |way: DVec3| {
        let way = back * way;
        DVec2::new(way.x, -way.z)
    };
    let size = spec.wheels.iter();
    let size = size.map(|wheel| wheel.mount.x.hypot(wheel.mount.z));
    let size = f64::from(size.fold(0.0f32, f32::max));
    let sense = Sense {
        next: own(order.next - at),
        then: own(order.then - order.next),
        left: order.left,
        goal: DVec2::new(order.goal.x, order.goal.z),
        forward_speed,
        speed: f64::from(order.speed),
        // A vehicle cannot put its middle on a point.
        arrive: f64::from(order.stop_within).max(size + 0.5),
    };
    match pilot.drive(&sense, order.seconds) {
        Drive::Arrived => Progress::Arrived,
        Drive::Stuck => Progress::Failed("the vehicle is stuck".into()),
        Drive::Go(pedals) => {
            press(world, instance, pedals, 0.0);
            Progress::Moving
        }
    }
}

/// Brake one that was let go. Whether it is done with.
fn stop(world: &mut World, instance: Entity) -> bool {
    let Some(vehicle) = world.get::<VehicleComponent>(instance) else {
        return true;
    };
    let stands = vehicle.kept.live.is_none() || vehicle.speed < STANDS;
    let handbrake = if stands && vehicle.parks_for_npcs {
        1.0
    } else {
        0.0
    };
    let pedals = Pedals {
        brake: if stands { 0.0 } else { 1.0 },
        ..Pedals::default()
    };
    press(world, instance, pedals, handbrake);
    stands
}

/// Write the pedals on the component, if they differ.
fn press(world: &mut World, instance: Entity, pedals: Pedals, handbrake: f32) {
    let same = |vehicle: &VehicleComponent| {
        vehicle.throttle == pedals.throttle
            && vehicle.brake == pedals.brake
            && vehicle.steer == pedals.steer
            && vehicle.handbrake == handbrake
            && vehicle.automatic
            && vehicle.engine_on
    };
    if world.get::<VehicleComponent>(instance).is_none_or(same) {
        return;
    }
    if let Some(mut vehicle) = world.get_mut::<VehicleComponent>(instance) {
        vehicle.throttle = pedals.throttle;
        vehicle.brake = pedals.brake;
        vehicle.steer = pedals.steer;
        vehicle.handbrake = handbrake;
        vehicle.automatic = true;
        vehicle.engine_on = true;
    }
}
