//! The vehicles of a session, on the game's thread: a [`Fleet`] in the
//! session's scope.
//!
//! Every frame, before physics takes its steps, [`drive`] looks at each
//! vehicle: its files when they are ready or changed, what its last step
//! showed, and what is asked of it now. A vehicle that rests is a comparison.
//!
//! Until its files are read a vehicle's body is switched off, or it would fall
//! through the ground for want of wheels.

use std::collections::HashSet;
use std::sync::Arc;

use audio_api::{Told, voices};
use glam::{DQuat, DVec3, EulerRot, Vec3};
use npcs_api::MoverHere;
use parking_lot::Mutex;
use physics_api::body::{BodyType, RigidBody};
use physics_api::drive::BodyDriverHere;
use pulsar_class::replication::{self, Replicated};
use pulsar_events::EventHub;
use pulsar_scene_model::attachments::{self, ComponentInstanceId, NewInstance};
use pulsar_scene_model::helm::Helm;
use pulsar_scene_model::hierarchy_transform::{world_transform_of, write_transforms};
use pulsar_scene_model::world_ext::SceneWorldExt;
use pulsar_scene_model::{Name, TransformValue};
use pulsar_scenedb::{Entity, World};
use pulsar_treads::Tread;
use pulsar_world_registry::pulsar_component_lifecycle::{ActorCx, ActorTable, ViewPose};
use pulsar_world_registry::{
    ComponentPayload, SessionScope, SystemContext, attach_component, get_component_property,
    set_component_property,
};
use serde_json::{Value, json};
use vehicles_assets::resolved::{BodyShape, BodyShapeKind, ResolvedVehicle};
use vehicles_sim::engine::to_rpm;
use vehicles_sim::{Readout, Vehicle, VehicleState, WheelReadout};

use crate::component::{BODY_CLASS_NAME, SimulationDetail, VehicleComponent};
use crate::course::{Course, Side};
use crate::driver::{Driven, Link, VehicleDriver};
use crate::events::{self, Happening};
use crate::files::{self, Loaded, Order};
use crate::input::Player;
use crate::npc::NpcDriver;
use crate::online::{self, Seat};
use crate::problems::Problems;
use crate::settings::{self, Settings};
use crate::sound::{self, Sounds};
use crate::wheels::{self, Show};
use crate::wish::Wish;

pub(crate) const MESH: &str = "StaticMeshComponent";
pub(crate) const COLLIDER: &str = "ColliderComponent";

/// On the component of a vehicle that drives: what it was made of.
struct Made(Arc<Loaded>);

struct Car {
    instance: Entity,
    object: Entity,
    /// What people call the object.
    name: String,
    player: Player,
    order: Order,
    /// Of the files, as last asked for.
    revision: u64,
    /// The files asked for are not here yet.
    waiting: bool,
    running: Option<Running>,
    sounds: Sounds,
    seat: Seat,
    /// Its body goes where this machine's simulation pushes it: it is this
    /// machine's word, or that of a player here who does not wait for it.
    goes: bool,
    /// The player on another machine who drives it.
    driver: online::Driver,
    /// What both of the machines that simulate it know of each other.
    course: Arc<Mutex<Course>>,
    /// How physics moved the body before it was only shown here.
    was: Option<BodyType>,
}

struct Running {
    loaded: Arc<Loaded>,
    link: Arc<Link>,
    show: Show,
    asked: Wish,
    /// Of the driver, as last looked at.
    steps: u64,
}

/// Every vehicle of a session.
pub struct Fleet {
    driver: Arc<VehicleDriver>,
    /// What NPCs drive them by.
    npcs: Arc<NpcDriver>,
    /// The vehicle whose component carries the driver for physics to find, and
    /// the mover for NPCs.
    home: Option<Entity>,
    cars: Vec<Car>,
    problems: Problems,
    moves: Vec<(Entity, TransformValue)>,
    happened: Vec<Happening>,
    treads: Vec<Tread>,
    /// What the vehicles sound like this frame, and the wheels it is heard of.
    told: Vec<Told>,
    wheels: Vec<WheelReadout>,
    /// Somebody plays it.
    heard: bool,
}

impl Fleet {
    fn new(hub: &EventHub) -> Self {
        events::register(hub);
        let mut problems = Problems::default();
        problems.clear();
        Self {
            driver: Arc::default(),
            npcs: Arc::default(),
            home: None,
            cars: Vec::new(),
            problems,
            moves: Vec::new(),
            happened: Vec::new(),
            treads: Vec::new(),
            told: Vec::new(),
            wheels: Vec::new(),
            heard: false,
        }
    }
}

/// The vehicle's lifecycle: it joins and leaves its session's [`Fleet`]. It has
/// no tick, so a vehicle costs its class nothing.
pub fn actor() -> ActorTable {
    ActorTable {
        component_type: pulsar_scenedb::component_id::<VehicleComponent>,
        type_name: std::any::type_name::<VehicleComponent>(),
        instances: |world, out| {
            out.extend(world.query::<&VehicleComponent>().map(|(entity, _)| entity));
        },
        is_instance: |world, entity| world.get::<VehicleComponent>(entity).is_some(),
        construct: None,
        begin_play: Some(begin_play),
        tick: None,
        end_play: None,
        end_play_world: Some(end_play),
        handler_events: &[],
        event: None,
    }
}

fn begin_play(world: &mut World, cx: &mut ActorCx<'_>, instance: Entity) {
    let (hub, object) = (cx.events, cx.entity);
    let name = match world.get::<Name>(object) {
        Some(name) if !name.0.is_empty() => name.0.clone(),
        _ => world.stable_id_of(object).unwrap_or("a vehicle").to_owned(),
    };
    let fleet = cx.session.get_or_insert_with(|| Fleet::new(hub));
    fleet.cars.retain(|car| car.instance != instance);
    let car = Car {
        instance,
        object,
        name,
        player: Player::new(hub, object),
        order: Order::default(),
        revision: 0,
        waiting: true,
        running: None,
        sounds: Sounds::default(),
        seat: Seat::Here,
        goes: true,
        course: Arc::default(),
        driver: online::Driver::default(),
        was: None,
    };
    if replication::has_authority(world) {
        // The players near it see it without a component that says so, and one
        // of them may drive it.
        world.insert(object, Replicated);
        world.insert(object, Helm::default());
    }
    let at = fleet
        .cars
        .partition_point(|car| car.instance.bits() < instance.bits());
    fleet.cars.insert(at, car);
    // From the start, or an NPC on it would walk it before it drives.
    fleet.npcs.join(object, instance);
    fleet.settle(world);
}

fn end_play(world: &mut World, cx: &mut ActorCx<'_>) {
    let (object, instance) = (cx.entity, cx.instance);
    let Some(fleet) = cx.session.resource_mut::<Fleet>() else {
        return;
    };
    let is_it = |car: &Car| match instance {
        Some(instance) => car.instance == instance,
        None => car.object == object,
    };
    let Some(at) = fleet.cars.iter().position(is_it) else {
        return;
    };
    let mut car = fleet.cars.remove(at);
    car.sounds.end(car.instance, &mut fleet.told);
    voices::tell(world, &mut fleet.told);
    fleet.npcs.leave(car.instance);
    if let Some(running) = &car.running {
        fleet.driver.leave(running.link.clone());
        running.show.end(world);
        // Switched on again it goes on as it was.
        if let Some(mut vehicle) = world.get_mut::<VehicleComponent>(car.instance) {
            vehicle.kept.saved.state = Some(running.link.state());
            vehicle.kept.live = None;
        }
        world.remove::<Made>(car.instance);
    }
    release(world, &car);
    simulate(world, &mut car);
    online::ask_no_more(world, car.object);
    if fleet.home == Some(car.instance) {
        world.remove::<BodyDriverHere>(car.instance);
        world.remove::<MoverHere>(car.instance);
        fleet.home = None;
        fleet.settle(world);
    }
}

/// The level is left: its vehicles are gone already.
pub fn level_ended(_world: &mut World, scope: &mut SessionScope) {
    let empty = |fleet: &mut Fleet| fleet.cars.is_empty();
    if scope.resource_mut::<Fleet>().is_some_and(empty) {
        scope.remove_resource::<Fleet>();
    }
}

/// The system `pulsar.vehicles.drive`.
pub fn drive(ctx: &mut SystemContext<'_>) {
    let scope = ctx.runtime.scope_mut();
    let view = scope
        .resource::<ViewPose>()
        .map(|view| DVec3::from(view.position));
    // Out of the scope while the world and the events are used too.
    let Some(mut fleet) = scope.remove_resource::<Fleet>() else {
        return;
    };
    if !fleet.cars.is_empty() {
        profiling::profile_scope!("Vehicles::drive");
        fleet.frame(ctx.world, ctx.events, ctx.delta_seconds, view);
    }
    fleet.problems.publish();
    ctx.runtime.scope_mut().insert_resource(fleet);
}

impl Fleet {
    fn frame(&mut self, world: &mut World, hub: &EventHub, seconds: f32, view: Option<DVec3>) {
        let settings = Settings::read(engine_state::settings::global_config());
        self.driver.set(&settings);
        crate::debug::set(settings.debug_draw);
        self.settle(world);
        self.heard = !self.cars.is_empty() && voices::is_answered(world);
        let mut cars = std::mem::take(&mut self.cars);
        for car in &mut cars {
            self.sync(car, world, hub, seconds, view, &settings);
        }
        self.cars = cars;
        voices::tell(world, &mut self.told);
        write_transforms(world, &self.moves);
        self.moves.clear();
    }

    /// Keep the driver where physics finds it: on a vehicle that lives.
    fn settle(&mut self, world: &mut World) {
        let there = |home: &Entity| world.get::<BodyDriverHere>(*home).is_some();
        if self.home.as_ref().is_some_and(there) {
            return;
        }
        let mut cars = self.cars.iter().map(|car| car.instance);
        self.home = cars.find(|car| world.is_alive(*car));
        if let Some(home) = self.home {
            world.insert(home, BodyDriverHere(self.driver.clone()));
            world.insert(home, MoverHere(self.npcs.clone()));
        }
    }

    fn sync(
        &mut self,
        car: &mut Car,
        world: &mut World,
        hub: &EventHub,
        seconds: f32,
        view: Option<DVec3>,
        settings: &Settings,
    ) {
        self.seat(car, world);
        if matches!(car.seat, Seat::Theirs(_) | Seat::Shown) {
            car.player.ignore();
        }
        if !car.player.is_quiet() {
            let vehicle = world.get_mut::<VehicleComponent>(car.instance);
            let reset = vehicle.is_some_and(|mut vehicle| car.player.drive(&mut vehicle));
            if reset {
                car.sounds.reset();
            }
            if reset && let Err(why) = crate::component::set_upright(world, car.instance) {
                tracing::warn!("vehicles: `{}` cannot be put upright: {why}", car.name);
            }
        }
        match car.seat {
            Seat::Here | Seat::Theirs(_) => online::tell(world, car.instance),
            Seat::Mine => online::ask(world, car.object, car.instance, &car.course, car.goes),
            Seat::Shown => online::show(world, car.instance),
        }
        let Some(vehicle) = world.get::<VehicleComponent>(car.instance) else {
            return;
        };
        let mut wish = vehicle.wish();
        if !car.goes {
            wish.engaged = Some(vehicle.gear.clamp(-100, 100) as i8);
        }
        let simple = vehicle.simulation_detail == SimulationDetail::Simple;
        let rays = simple || settings.rays_only;
        let revision = files::revision();
        let same = car.order.vehicle == *vehicle.vehicle_asset
            && car.order.engine == *vehicle.engine_asset
            && car.order.wheel == *vehicle.wheel_asset
            && car.order.rays == rays;
        if !same {
            car.order = Order {
                vehicle: vehicle.vehicle_asset.to_string(),
                engine: vehicle.engine_asset.to_string(),
                wheel: vehicle.wheel_asset.to_string(),
                rays,
            };
        }
        if !same || revision != car.revision {
            (car.waiting, car.revision) = (true, revision);
        }
        if car.waiting {
            self.load(car, world);
        }
        if let Some(running) = &mut car.running {
            if running.asked != wish {
                running.asked = wish;
                running.link.ask(wish);
            }
            // Someone replaced the component by a copy of it.
            let vehicle = world.get::<VehicleComponent>(car.instance);
            if vehicle.is_some_and(|vehicle| vehicle.kept.live.is_none())
                && let Some(mut vehicle) = world.get_mut::<VehicleComponent>(car.instance)
            {
                vehicle.kept.live = Some(running.link.clone());
            }
            self.show(car, world, hub, seconds, view, settings);
        }
    }

    /// See who drives `car` now, and hear them if they play elsewhere.
    fn seat(&mut self, car: &mut Car, world: &mut World) {
        let before = std::mem::replace(&mut car.seat, Seat::of(world, car.object));
        if car.seat != before {
            car.driver = online::Driver::default();
            car.course.lock().take(match car.seat {
                Seat::Theirs(_) => Side::Follows,
                Seat::Mine => Side::Ahead,
                Seat::Here | Seat::Shown => Side::Alone,
            });
            if before == Seat::Mine {
                online::ask_no_more(world, car.object);
            }
            match car.seat {
                // Who drove it has left it, and may have left the game.
                Seat::Here | Seat::Theirs(_) if matches!(before, Seat::Theirs(_)) => {
                    online::let_go(world, car.instance, 1.0);
                }
                // The feet were another one's until now.
                Seat::Mine => {
                    online::let_go(world, car.instance, 0.0);
                    if let Some(mut vehicle) = world.get_mut::<VehicleComponent>(car.instance) {
                        vehicle.handbrake = 0.0;
                    }
                }
                _ => {}
            }
        }
        let goes = match car.seat {
            Seat::Here | Seat::Theirs(_) => true,
            Seat::Mine => car.running.is_some() && car.course.lock().ahead.goes(),
            Seat::Shown => false,
        };
        if std::mem::replace(&mut car.goes, goes) != goes
            && let Some(running) = &car.running
        {
            running.link.show_only(!goes);
        }
        if goes {
            simulate(world, car);
        } else if car.was.is_none()
            && let Some((bodies, body)) = body_of(world, car.object)
        {
            car.was = bodies.body_type.get(world, body).copied();
            bodies.body_type.set(world, body, BodyType::Kinematic);
        }
        if let Seat::Theirs(player) = car.seat {
            let (object, instance) = (car.object, car.instance);
            let resets = car
                .driver
                .follow(world, object, instance, player, &car.course);
            if resets && let Err(why) = crate::component::set_upright(world, instance) {
                tracing::warn!("vehicles: `{}` cannot be put upright: {why}", car.name);
            }
        }
    }

    /// The files of `car` were asked for: use them once they are read.
    fn load(&mut self, car: &mut Car, world: &mut World) {
        if car.order.vehicle.trim().is_empty() {
            car.waiting = false;
            self.stop(car, world);
            self.problems.forget(&car.name);
            self.problems.no_file(&car.name);
            return;
        }
        let Some(outcome) = files::get(&car.order) else {
            if car.running.is_none() {
                hold(world, car);
            }
            return;
        };
        car.waiting = false;
        self.problems.forget(&car.name);
        match outcome {
            Ok(loaded) => self.start(car, world, loaded),
            // One that drives goes on as it did: its file is being edited.
            Err(why) => self.problems.file(&car.name, &car.order.vehicle, &why),
        }
        release(world, car);
    }

    fn stop(&mut self, car: &mut Car, world: &mut World) {
        car.sounds.end(car.instance, &mut self.told);
        if let Some(running) = car.running.take() {
            self.driver.leave(running.link.clone());
            running.show.end(world);
            if let Some(mut vehicle) = world.get_mut::<VehicleComponent>(car.instance) {
                vehicle.kept.live = None;
            }
            world.remove::<Made>(car.instance);
        }
        release(world, car);
    }

    /// Drive `car` as `loaded` says, from where it is: keeping its speed and
    /// gear when it already drives, or was saved driving.
    fn start(&mut self, car: &mut Car, world: &mut World, loaded: Arc<Loaded>) {
        for finding in &loaded.findings {
            self.problems
                .about(&car.name, &finding.at, &finding.what, &finding.fix);
        }
        if body_of(world, car.object).is_none() {
            self.problems.no_component(&car.name, BODY_CLASS_NAME);
        }
        // A change to another vehicle's files has every one look again.
        let same = |running: &Running| Arc::ptr_eq(&running.loaded, &loaded);
        if car.running.as_ref().is_some_and(same) {
            return;
        }
        let spec = loaded.vehicle.spec.clone();
        let mut simulated = match Vehicle::new(spec.clone()) {
            Ok(simulated) => simulated,
            Err(error) => {
                let why = error.to_string();
                self.problems.file(&car.name, &car.order.vehicle, &why);
                return;
            }
        };
        let Some(vehicle) = world.get::<VehicleComponent>(car.instance) else {
            return;
        };
        let (wish, mut saved) = (vehicle.wish(), vehicle.kept.saved.clone());
        let old = car.running.take();
        let state = old
            .as_ref()
            .map(|old| old.link.state())
            .or(saved.state.take());
        if !state.is_some_and(|state| simulated.restore(&state)) {
            let speed = forward_speed(world, car.object);
            simulated.restore(&VehicleState::rolling(&spec, speed));
        }

        balance(world, car.object, &loaded.vehicle);
        smooth(world, car);
        let same_shapes = old.as_ref().is_some_and(|old| {
            let was = &old.loaded.vehicle;
            was.shapes == loaded.vehicle.shapes && was.layer == loaded.vehicle.layer
        });
        if !same_shapes {
            shape(world, car.object, &loaded.vehicle, &mut saved.made);
        }
        if !loaded.vehicle.mesh.is_empty() {
            let mesh = instances_of(world, car.object, MESH).next();
            let own = mesh.and_then(|mesh| property(world, mesh, MESH, "mesh_asset"));
            let was = old.as_ref().map(|old| json!(old.loaded.vehicle.mesh));
            if own.is_some_and(|own| own == json!("") || Some(own) == was) {
                set(
                    world,
                    car.object,
                    MESH,
                    "mesh_asset",
                    json!(loaded.vehicle.mesh),
                );
            }
        }
        for part in std::iter::once(car.object).chain(world.descendants_of(Some(car.object))) {
            wheels::movable(world, part);
        }
        let mut show = Show::new(
            world,
            car.object,
            &car.name,
            &loaded.vehicle,
            &mut saved.rest,
            &mut self.problems,
        );

        let driven = Driven::on(car.object, simulated, car.course.clone());
        let link = driven.link.clone();
        link.ask(wish);
        link.show_only(!car.goes);
        if let Some(old) = old {
            self.driver.replace(old.link, driven);
            show.follow(old.show, world);
        } else {
            self.driver.join(driven);
        }
        if let Some(mut vehicle) = world.get_mut::<VehicleComponent>(car.instance) {
            vehicle.kept.saved = saved;
            vehicle.kept.live = Some(link.clone());
        }
        world.insert(car.instance, Made(loaded.clone()));
        car.running = Some(Running {
            loaded,
            link,
            show,
            asked: wish,
            steps: 0,
        });
    }

    /// Show what the last steps of `car` did.
    fn show(
        &mut self,
        car: &mut Car,
        world: &mut World,
        hub: &EventHub,
        seconds: f32,
        view: Option<DVec3>,
        settings: &Settings,
    ) {
        let Some(running) = &mut car.running else {
            return;
        };
        let (steps, step, readout, simulated) = running
            .link
            .look(|shown| (shown.steps, shown.seconds, shown.readout, shown.simulated));
        let new = steps - running.steps;
        if new > 0 {
            running.steps = steps;
            running.link.happened(&mut self.happened);
            if self.heard && simulated {
                self.wheels.clear();
                running
                    .link
                    .look(|shown| self.wheels.extend_from_slice(&shown.wheels));
                let now = sound::Now {
                    readout: &readout,
                    wheels: &self.wheels,
                    happened: &self.happened,
                    seconds: new as f32 * step,
                };
                let vehicle = &running.loaded.vehicle;
                let engine = vehicle.engine_sound.as_ref();
                let cues = &vehicle.cues;
                car.sounds
                    .hear(car.instance, engine, cues, &now, &mut self.told);
            }
            for happening in self.happened.drain(..) {
                events::publish(hub, car.object, happening);
            }
            tell(world, car.instance, &readout, car.goes);
            // Taken in any case: what nobody listened to is over.
            let mut treads = std::mem::take(&mut self.treads);
            running.link.rolled(|wheel, rolled| {
                let spec = &running.link.spec.wheels[wheel];
                treads.extend(rolled.tread(car.object, wheel, spec));
            });
            pulsar_treads::press(world, treads.drain(..));
            self.treads = treads;
        }
        if !simulated {
            car.sounds.end(car.instance, &mut self.told);
        }
        if self.heard {
            car.sounds.again(car.instance, seconds, &mut self.told);
        }
        if !running.show.advance(seconds, new, step) {
            return;
        }
        let far = view.is_some_and(|view| {
            let at = world_transform_of(world, car.object).map(|at| DVec3::from(at.position));
            at.is_some_and(|at| at.distance(view) > f64::from(settings.wheel_distance))
        });
        if !far {
            running.show.pose(
                world,
                &running.link,
                seconds,
                &car.name,
                &mut self.problems,
                &mut self.moves,
            );
        }
    }
}

/// Write the readouts on the component, if they differ. The gear is the word of
/// the machine that simulates it, not of one that only shows it.
fn tell(world: &mut World, instance: Entity, readout: &Readout, simulates: bool) {
    let now = |vehicle: &VehicleComponent| {
        vehicle.speed == readout.speed
            && vehicle.forward_speed == readout.forward_speed
            && vehicle.rpm == to_rpm(readout.engine_speed)
            && (vehicle.gear == i32::from(readout.gear) || !simulates)
            && vehicle.is_shifting == readout.shifting
            && vehicle.grounded_wheels == readout.grounded_wheels as i32
            && vehicle.longitudinal_g == readout.acceleration.x
            && vehicle.lateral_g == readout.acceleration.y
    };
    if world.get::<VehicleComponent>(instance).is_none_or(now) {
        return;
    }
    if let Some(mut vehicle) = world.get_mut::<VehicleComponent>(instance) {
        vehicle.speed = readout.speed;
        vehicle.forward_speed = readout.forward_speed;
        vehicle.rpm = to_rpm(readout.engine_speed);
        if simulates {
            vehicle.gear = i32::from(readout.gear);
        }
        vehicle.is_shifting = readout.shifting;
        vehicle.grounded_wheels = readout.grounded_wheels as i32;
        vehicle.longitudinal_g = readout.acceleration.x;
        vehicle.lateral_g = readout.acceleration.y;
    }
}

/// Have physics move the body of `car` as before it was only shown here.
fn simulate(world: &mut World, car: &mut Car) {
    if let Some(was) = car.was.take()
        && let Some((bodies, body)) = body_of(world, car.object)
    {
        bodies.body_type.set(world, body, was);
    }
}

/// Switch the body of `car` off until its files are read.
fn hold(world: &mut World, car: &Car) {
    let Some((bodies, body)) = body_of(world, car.object) else {
        return;
    };
    if bodies.enabled.get(world, body) != Some(&true) {
        return;
    }
    if let Some(mut vehicle) = world.get_mut::<VehicleComponent>(car.instance) {
        vehicle.kept.saved.held = true;
    }
    bodies.enabled.set(world, body, false);
}

fn release(world: &mut World, car: &Car) {
    let held = world.get::<VehicleComponent>(car.instance);
    if held.is_some_and(|vehicle| vehicle.kept.saved.held) {
        if let Some(mut vehicle) = world.get_mut::<VehicleComponent>(car.instance) {
            vehicle.kept.saved.held = false;
        }
        if let Some((bodies, body)) = body_of(world, car.object) {
            bodies.enabled.set(world, body, true);
        }
    }
}

fn forward_speed(world: &World, object: Entity) -> f32 {
    let velocity = body_of(world, object)
        .and_then(|(bodies, body)| bodies.linear_velocity.get(world, body).copied());
    let pose = world_transform_of(world, object);
    let ahead = pose.map_or(DVec3::NEG_Z, |pose| rotation(&pose) * DVec3::NEG_Z);
    velocity.map_or(0.0, |velocity| Vec3::from(velocity).dot(ahead.as_vec3()))
}

/// Weigh the body as the vehicle's file says.
fn balance(world: &mut World, object: Entity, vehicle: &ResolvedVehicle) {
    let Some((bodies, at)) = body_of(world, object) else {
        return;
    };
    let body = &vehicle.spec.body;
    bodies.mass.set(world, at, body.mass);
    bodies.custom_center_of_mass.set(world, at, true);
    let center = body.center_of_mass.to_array();
    bodies.center_of_mass.set(world, at, center);
    bodies.inertia.set(world, at, body.inertia.to_array());
}

/// Show the body between physics steps, if the vehicle asks for it.
fn smooth(world: &mut World, car: &Car) {
    let vehicle = world.get::<VehicleComponent>(car.instance);
    let smooth = vehicle.is_none_or(|vehicle| vehicle.smooth_motion);
    if let Some((bodies, body)) = body_of(world, car.object) {
        bodies.smooth_motion.set(world, body, smooth);
    }
}

/// The first body on `object`, and what is asked of it.
fn body_of(world: &World, object: Entity) -> Option<(RigidBody, Entity)> {
    let bodies = RigidBody::resolve()?;
    let body = bodies.on(world, object)?;
    Some((bodies, body))
}

/// Give `object` the file's colliders, in place of those `made` earlier,
/// unless its author gave it some.
fn shape(
    world: &mut World,
    object: Entity,
    vehicle: &ResolvedVehicle,
    made: &mut Vec<ComponentInstanceId>,
) {
    for old in made.drain(..) {
        if let Some(old) = attachments::instance_by_id(world, old) {
            attachments::detach(world, old);
        }
    }
    let wheels: HashSet<Entity> = wheels::objects(world, object, vehicle)
        .into_iter()
        .collect();
    let below = world.descendants_of(Some(object)).into_iter();
    let mut parts = std::iter::once(object).chain(below.filter(|part| !wheels.contains(part)));
    let solid = |part: Entity| {
        instances_of(world, part, COLLIDER).any(|collider| attachments::is_enabled(world, collider))
    };
    if parts.any(solid) {
        return;
    }
    let layer = settings::layer(engine_state::settings::global_config(), &vehicle.layer);
    for shape in &vehicle.shapes {
        let spec = NewInstance::new(COLLIDER);
        let id = spec.id;
        let payload = ComponentPayload::Json(collider(shape, layer));
        match attach_component(world, object, spec, payload) {
            Ok(_) => made.push(id),
            Err(error) => tracing::warn!("vehicles: a body shape cannot be made: {error}"),
        }
    }
}

/// `shape` as physics' collider component holds it.
fn collider(shape: &BodyShape, layer: &str) -> Value {
    let mut data = match shape.kind {
        BodyShapeKind::Box { size } => {
            json!({ "shape": "Box", "half_extents": (size * 0.5).to_array() })
        }
        BodyShapeKind::Sphere { radius } => json!({ "shape": "Sphere", "radius": radius }),
        BodyShapeKind::Capsule { radius, height } => {
            json!({ "shape": "Capsule", "radius": radius, "height": height, "axis": "Y" })
        }
    };
    data["center"] = json!(shape.center.to_array());
    data["layer"] = json!(layer);
    let (y, x, z) = shape.rotation.to_euler(EulerRot::YXZ);
    if [x, y, z] != [0.0; 3] {
        data["rotation"] = json!([x, y, z].map(f32::to_degrees));
    }
    data
}

// ── Other plugins' components, by class name ────────────────────────────────

/// The instances of `class` on `object`.
pub(crate) fn instances_of<'a>(
    world: &'a World,
    object: Entity,
    class: &'a str,
) -> impl Iterator<Item = Entity> + 'a {
    let instances = attachments::instances(world, object).into_iter();
    instances.filter(move |instance| {
        attachments::meta(world, *instance).is_some_and(|meta| meta.class_name == class)
    })
}

pub(crate) fn property(world: &World, instance: Entity, class: &str, name: &str) -> Option<Value> {
    get_component_property(world, instance, class, 0, name).ok()
}

/// Write a property of the first `class` on `object`, if it differs.
pub(crate) fn set(world: &mut World, object: Entity, class: &str, name: &str, value: Value) {
    let Some(instance) = instances_of(world, object, class).next() else {
        return;
    };
    if property(world, instance, class, name).as_ref() == Some(&value) {
        return;
    }
    if let Err(error) = set_component_property(world, instance, class, 0, name, value) {
        tracing::warn!("vehicles: {class}.{name} cannot be set: {error}");
    }
}

pub(crate) fn rotation(pose: &TransformValue) -> DQuat {
    let [x, y, z] = pose.rotation.map(|angle| f64::from(angle).to_radians());
    DQuat::from_euler(EulerRot::YXZ, y, x, z)
}

/// Where the seat `name` is and where one gets out of it, in the vehicle's
/// axes.
pub(crate) fn seat(world: &World, instance: Entity, name: &str) -> Result<(Vec3, Vec3), String> {
    let made = world.get::<Made>(instance);
    let made = made.ok_or("the vehicle does not drive (yet)")?;
    let mut seats = made.0.vehicle.seats.iter();
    let seat = seats.find(|seat| seat.name == name);
    let seat = seat.ok_or_else(|| format!("the vehicle has no seat `{name}`"))?;
    Ok((seat.at, seat.exit))
}
