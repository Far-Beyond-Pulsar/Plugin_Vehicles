//! A session's vehicles inside the physics steps: what physics finds becomes
//! what [`vehicles_sim`] is told, and what that answers becomes pushes.
//!
//! The simulation's thread owns the vehicles. The game thread never waits for
//! a step: it leaves vehicles that come and go in a list, a [`Wish`] behind a
//! lock of its own, and reads what the last step left in [`Shown`].
//!
//! # Repeatability
//!
//! Wishes are taken once a frame, before the frame's steps, vehicles are
//! stepped each from its own state and the scene as the step finds it, and
//! their pushes come out in the order of their objects, on however many
//! threads they were worked out.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use glam::{DVec3, Mat3, Vec3};
use parking_lot::Mutex;
use physics_api::drive::{BodyDriver, BodyState, Member, Motion, Place, Step, StepPush, StepScene};
use physics_api::world::{Filter, Hit, Placed, Ray, Shape};
use pulsar_scenedb::Entity;
use pulsar_treads::soft::Foot;
use pulsar_treads::{Kind, Tread};
use rayon::prelude::*;
use vehicles_sim::spec::WheelSpec;
use vehicles_sim::state::WheelImpulse;
use vehicles_sim::{
    BodyMotion, Probe, ProbeHit, ProbeShape, Readout, SoftGround, StepOutput, SurfaceIndex,
    Vehicle, VehicleSpec, VehicleState, WheelReadout,
};

use crate::course::{Answer, Course, Drive, Side, Stand};
use crate::events::{Happening, Watch};
use crate::online::Asks;
use crate::settings::Settings;
use crate::wish::Wish;

/// Happenings kept for a game thread that does not come for them.
const MOST_HAPPENINGS: usize = 64;

/// How a wheel stood at the end of a step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelPose {
    /// Radians, positive to the right.
    pub steer: f32,
    /// How far it has turned, radians, 0 to 2 pi.
    pub angle: f32,
    /// Metres from full droop.
    pub compression: f32,
    /// Radians per second.
    pub speed: f32,
}

/// One wheel's ray and forces in the last step, for the debug draw.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelLines {
    /// The ray (or the way the wheel was swept), from its start to its end.
    pub ray: [DVec3; 2],
    /// Where it touches the ground.
    pub contact: Option<DVec3>,
    /// What holds the wheel up, newtons.
    pub load: Vec3,
    /// What the tire pushes with along the ground, newtons.
    pub tire: Vec3,
}

/// A tire's tread presses on the ground with this, about, N/m²: what it is
/// blown up to.
const TIRE_PRESSURE: f32 = 220_000.0;

/// Slower than this, m/s, a wheel counts as about to set off ahead.
const ROLLS_ON: f32 = 0.3;

/// How one wheel rolled over the ground since the game thread last asked.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rolled {
    /// Where it touches the ground now, in the world. `None`: it does not.
    pub at: Option<DVec3>,
    /// Out of the ground, and the way it points along it.
    pub up: Vec3,
    pub forward: Vec3,
    /// How far it came over the ground, metres.
    pub went: Vec3,
    /// How fast the tread is dragged over the ground, m/s.
    pub slides: Vec3,
    /// Newtons.
    pub load: f32,
    /// It came down from the air.
    pub lands: bool,
}

impl Rolled {
    /// The tread it is, of wheel `part` of `who`, if it did anything to the
    /// ground: one that stands has pressed it already.
    pub fn tread(&self, who: Entity, part: usize, wheel: &WheelSpec) -> Option<Tread> {
        let at = self.at?;
        let moves = self.went.length() > 1.0e-3 || self.slides.length() > 0.05;
        if !moves && !self.lands {
            return None;
        }
        let length = self.load / (TIRE_PRESSURE * wheel.width.max(0.01));
        Some(Tread {
            who,
            part: part as u16,
            kind: Kind::Wheel,
            at,
            went: self.went,
            up: self.up,
            forward: self.forward,
            size: [length.clamp(0.02, wheel.radius.max(0.02)), wheel.width],
            load: self.load,
            slides: self.slides,
            speed: self.slides.length(),
            lands: self.lands,
        })
    }
}

/// What a vehicle's last step left for the game thread.
#[derive(Clone, Debug)]
pub struct Shown {
    /// Steps so far; the same number: nothing new.
    pub steps: u64,
    /// How long the last one was, seconds.
    pub seconds: f32,
    /// Whether the vehicle is simulated. Where it is not, nothing is heard.
    pub simulated: bool,
    /// What to go on from ([`Vehicle::restore`]).
    pub state: VehicleState,
    pub readout: Readout,
    /// By wheel: load, slip, skid speed, ... For sounds and effects too.
    pub wheels: Vec<WheelReadout>,
    /// By wheel: where it touches the ground, in the world.
    pub contacts: Vec<Option<DVec3>>,
    /// By wheel, a step earlier.
    pub before: Vec<WheelPose>,
    /// By wheel: what the last step looked for and pushed with, in the world.
    pub lines: Vec<WheelLines>,
    /// The vehicle's weight, newtons: what the drawn forces are measured by.
    pub weight: f32,
    /// By wheel.
    rolled: Vec<Rolled>,
    happened: Vec<Happening>,
}

impl Shown {
    pub fn pose(&self, wheel: usize) -> WheelPose {
        let state = self.state.wheels.get(wheel);
        let steer = self.wheels.get(wheel).map_or(0.0, |wheel| wheel.steer);
        state.map_or_else(WheelPose::default, |state| WheelPose {
            steer,
            angle: state.angle,
            compression: state.compression,
            speed: state.speed,
        })
    }
}

/// What the two threads share of one vehicle.
#[derive(Debug)]
pub struct Link {
    pub spec: Arc<VehicleSpec>,
    wish: Mutex<Wish>,
    /// Another machine simulates it, and says where the body is.
    is_shown: AtomicBool,
    /// How it goes when a player drives it over a network.
    course: Arc<Mutex<Course>>,
    shown: Mutex<Shown>,
}

impl Link {
    fn new(vehicle: &Vehicle, course: Arc<Mutex<Course>>) -> Self {
        let spec = vehicle.spec().clone();
        let count = spec.wheels.len();
        let mut shown = Shown {
            steps: 0,
            seconds: 0.0,
            simulated: true,
            state: vehicle.state().clone(),
            readout: Readout {
                gear: vehicle.state().gear.gear,
                engine: vehicle.state().engine.mode,
                engine_speed: vehicle.state().engine.speed,
                ..Readout::default()
            },
            wheels: vec![WheelReadout::default(); count],
            contacts: vec![None; count],
            before: vec![WheelPose::default(); count],
            lines: vec![WheelLines::default(); count],
            weight: 0.0,
            rolled: vec![Rolled::default(); count],
            happened: Vec::with_capacity(MOST_HAPPENINGS),
        };
        for wheel in 0..count {
            shown.wheels[wheel].steer =
                vehicles_sim::steer::wheel_angle(&spec, wheel, shown.state.steer);
            shown.before[wheel] = shown.pose(wheel);
        }
        Self {
            spec,
            wish: Mutex::default(),
            is_shown: AtomicBool::new(false),
            course,
            shown: Mutex::new(shown),
        }
    }

    /// Asked for from the next frame's steps on.
    pub fn ask(&self, wish: Wish) {
        *self.wish.lock() = wish;
    }

    /// From the next step on it is only shown here, on a body that is put
    /// where another machine has it, or it is simulated here again.
    pub fn show_only(&self, is_shown: bool) {
        self.is_shown.store(is_shown, Ordering::Relaxed);
    }

    /// Look at the last step. The simulation waits meanwhile: be brief.
    pub fn look<R>(&self, look: impl FnOnce(&Shown) -> R) -> R {
        look(&self.shown.lock())
    }

    pub fn state(&self) -> VehicleState {
        self.look(|shown| shown.state.clone())
    }

    /// Take how each wheel rolled since the last call.
    pub fn rolled(&self, mut take: impl FnMut(usize, Rolled)) {
        for (wheel, rolled) in self.shown.lock().rolled.iter_mut().enumerate() {
            take(wheel, *rolled);
            (rolled.went, rolled.lands) = (Vec3::ZERO, false);
        }
    }

    /// Take what happened since the last call.
    pub fn happened(&self, out: &mut Vec<Happening>) {
        out.append(&mut self.shown.lock().happened);
    }
}

/// A vehicle on an object's body.
pub struct Driven {
    /// The object with the body.
    pub object: Entity,
    pub vehicle: Vehicle,
    pub link: Arc<Link>,
    /// As of this frame.
    wish: Wish,
    /// What the last step was given.
    given: Wish,
    reach: f32,
    watch: Watch,
    hits: Vec<Option<ProbeHit>>,
    /// By wheel: the ray looked along.
    rays: Vec<[DVec3; 2]>,
    /// By wheel: whom it stands on.
    ground: Vec<Option<Entity>>,
    pushes: Vec<StepPush>,
    /// It was simulated in the last step.
    moving: bool,
    /// How a body that is put where it is seems to go.
    seen: Seen,
}

impl Driven {
    pub fn new(object: Entity, vehicle: Vehicle) -> Self {
        Self::on(object, vehicle, Arc::default())
    }

    /// One that goes on with what `course` has of it.
    pub(crate) fn on(object: Entity, vehicle: Vehicle, course: Arc<Mutex<Course>>) -> Self {
        let count = vehicle.spec().wheels.len();
        let state = vehicle.state();
        Self {
            object,
            link: Arc::new(Link::new(&vehicle, course)),
            wish: Wish::default(),
            given: Wish::default(),
            reach: reach(vehicle.spec()),
            watch: Watch::new(count, state.engine.mode, state.gear.gear),
            hits: Vec::with_capacity(count),
            rays: Vec::with_capacity(count),
            ground: Vec::with_capacity(count),
            // Each wheel pushes the body and the ground, and the air pushes too.
            pushes: Vec::with_capacity(count * 2 + 1),
            moving: true,
            seen: Seen::default(),
            vehicle,
        }
    }

    /// Go on telling what happens where `old` stops.
    fn follow(&mut self, old: Driven) {
        self.watch.follow(old.watch);
        old.link.happened(&mut self.link.shown.lock().happened);
    }

    /// Where it has to be before the step, if the server had it elsewhere.
    fn place(&self, step: &Step, scene: &dyn StepScene) -> Option<Place> {
        let mut course = self.link.course.lock();
        if course.side() != Side::Ahead {
            return None;
        }
        let body = scene.body(self.object)?;
        if body.motion != Motion::Dynamic {
            return None;
        }
        let to = course.ahead.correct(&Stand::from(&body), step.seconds)?;
        Some(Place {
            object: self.object,
            position: to.position,
            rotation: to.rotation,
            linear: to.linear,
            angular: to.angular,
        })
    }

    /// What is asked of it in the coming step, before which its body is `body`.
    fn asked(&mut self, body: &BodyState, scene: &dyn StepScene) -> Wish {
        let mut course = self.link.course.lock();
        let course = &mut *course;
        let is_dynamic = body.motion == Motion::Dynamic;
        let drive = Drive::of(self.vehicle.state());
        let asks = match course.side() {
            Side::Alone => return self.wish,
            Side::Ahead => {
                if let Some(drive) = course.ahead.take_drive() {
                    let mut state = self.vehicle.state().clone();
                    drive.give(&mut state);
                    self.vehicle.restore(&state);
                }
                course.ahead.tied = !scene.is_free(self.object);
                let asks = Asks::of(&self.wish, course.resets);
                let stand = is_dynamic.then(|| Stand::from(body));
                course.ahead.play(asks, stand, drive);
                asks
            }
            Side::Follows => {
                let Some((number, asks)) = course.follow.play() else {
                    return self.wish;
                };
                if let Some(number) = number {
                    let is_free = is_dynamic && scene.is_free(self.object);
                    course.answer = Some(Answer {
                        number,
                        stand: is_free.then(|| Stand::from(body)),
                        drive,
                    });
                }
                asks
            }
        };
        Wish {
            engine_on: self.wish.engine_on,
            engaged: self.wish.engaged,
            ..asks.wish()
        }
    }

    fn step(&mut self, step: &Step, inner_rate: f32, scene: &dyn StepScene) {
        self.pushes.clear();
        self.moving = false;
        let body = scene.body(self.object);
        let wish = match &body {
            Some(body) => self.asked(body, scene),
            None => self.wish,
        };
        let is_shown = self.link.is_shown.load(Ordering::Relaxed);
        let body = body.and_then(|body| match body.motion {
            Motion::Dynamic => {
                self.seen = Seen::default();
                Some(body)
            }
            Motion::Moved if is_shown => {
                Some(self.seen.follow(body, self.vehicle.spec(), step.seconds))
            }
            _ => None,
        });
        self.link.shown.lock().simulated = body.is_some();
        let Some(body) = body else {
            return;
        };
        // A resting vehicle whose brake is let go may roll away.
        let touched = wish != self.given;
        // One that is put where it is never sleeps.
        let asleep = body.asleep || (body.motion == Motion::Moved && self.seen.rests());
        let rests = asleep && self.vehicle.output().resting;
        if rests && !touched {
            return;
        }
        self.moving = true;
        self.given = wish;
        let motion = motion(&body);
        let controls = wish.controls(&self.vehicle, motion.forward_speed());
        let filter = Filter {
            ignore: &[self.object],
            ..Filter::default()
        };
        self.hits.clear();
        self.ground.clear();
        self.rays.clear();
        let spec = self.vehicle.spec().clone();
        for probe in self.vehicle.probes(&motion) {
            let found = cast(scene, probe, body.center_of_mass, &filter);
            let start = body.center_of_mass + probe.start.as_dvec3();
            let end = start + (probe.direction * probe.length).as_dvec3();
            self.rays.push([start, end]);
            self.ground.push(found.as_ref().and_then(|hit| hit.object));
            self.hits.push(found.map(|hit| {
                let surface = spec.surfaces.index(hit.surface);
                let told = told(scene, &hit, body.center_of_mass, surface);
                wade(scene, &spec, self.hits.len(), &body, &hit, told, &filter)
            }));
        }
        // In a physics grid the pull is the grid's, turned as it is.
        let gravity = scene.frame_gravity(self.object).unwrap_or(step.gravity);
        let weight = body.mass * gravity.length();
        let step = vehicles_sim::Step {
            seconds: step.seconds,
            gravity,
            inner_rate,
        };
        let output = self.vehicle.step(&step, &motion, &controls, &self.hits);
        let wake = touched || !output.resting;
        // Where another machine simulates it, what it does to the body and the
        // ground is done there.
        if !is_shown {
            push(
                &body,
                self.object,
                output,
                wake,
                &self.ground,
                &mut self.pushes,
            );
        }
        self.show(&body, step.seconds, weight);
    }

    /// Leave the step's outcome for the game thread.
    fn show(&mut self, body: &BodyState, seconds: f32, weight: f32) {
        let output = self.vehicle.output();
        let mut shown = self.link.shown.lock();
        let shown = &mut *shown;
        for wheel in 0..shown.before.len() {
            shown.before[wheel] = shown.pose(wheel);
        }
        shown.steps += 1;
        shown.seconds = seconds;
        shown.state.copy_from(self.vehicle.state());
        shown.readout = output.readout;
        shown.wheels.copy_from_slice(&output.readouts);
        for ((contact, hit), wheel) in shown.contacts.iter_mut().zip(&self.hits).zip(&shown.wheels)
        {
            let touching = hit.filter(|_| wheel.on_ground);
            *contact = touching.map(|hit| body.center_of_mass + hit.point.as_dvec3());
        }
        shown.weight = weight;
        for (index, lines) in shown.lines.iter_mut().enumerate() {
            let contact = shown.contacts[index];
            let normal = self
                .hits
                .get(index)
                .copied()
                .flatten()
                .map(|hit| hit.normal);
            let load = normal.filter(|_| contact.is_some()).unwrap_or(Vec3::ZERO)
                * shown.wheels[index].load;
            let push = output.wheels[index].impulse / seconds.max(1.0e-6);
            *lines = WheelLines {
                ray: self.rays.get(index).copied().unwrap_or_default(),
                contact,
                load,
                tire: if contact.is_some() {
                    push - load
                } else {
                    Vec3::ZERO
                },
            };
        }
        for (wheel, rolled) in shown.rolled.iter_mut().enumerate() {
            let hit = self.hits.get(wheel).copied().flatten();
            let (Some(at), Some(hit)) = (shown.contacts[wheel], hit) else {
                (rolled.at, rolled.went) = (None, Vec3::ZERO);
                continue;
            };
            let along = |way: Vec3| way.reject_from_normalized(hit.normal);
            let (right, ahead) = shown.wheels[wheel].steer.sin_cos();
            let points = along(body.rotation * Vec3::new(right, 0.0, -ahead));
            // What it does to the ground is against what the ground does to it.
            let drags = -along(shown.lines[wheel].tire).normalize_or_zero();
            *rolled = Rolled {
                at: Some(at),
                up: hit.normal,
                forward: points.normalize_or(hit.normal.any_orthonormal_vector()),
                went: rolled.went + along(body.velocity_at(at) - hit.ground_velocity) * seconds,
                slides: drags * shown.wheels[wheel].skid_speed,
                load: shown.wheels[wheel].load,
                lands: rolled.lands || rolled.at.is_none(),
            };
        }
        let happened = &mut shown.happened;
        self.watch.step(output, seconds, |happening| {
            if happened.len() < MOST_HAPPENINGS {
                happened.push(happening);
            }
        });
    }
}

/// How long [`Seen`] takes to get most of the way to a new speed, seconds. The
/// body is put on once a frame, so in single steps it stands or leaps.
const STEADY: f32 = 0.1;
/// Faster than this, m/s, nothing drives: it was put there.
const A_JUMP: f32 = 180.0;
/// Slower than this, m/s and rad/s, it is not seen to go.
const UNSEEN: f32 = 0.01;

/// How a body goes that is put where another machine has it.
#[derive(Clone, Copy, Debug, Default)]
struct Seen {
    linear: Vec3,
    angular: Vec3,
}

impl Seen {
    /// `body` as if it were simulated here: with its speed, and as heavy as
    /// `spec` has it. One that is put somewhere weighs nothing, and has no
    /// centre of mass of its own.
    fn follow(&mut self, body: BodyState, spec: &VehicleSpec, seconds: f32) -> BodyState {
        let part = 1.0 - (-seconds / STEADY).exp();
        if body.linear.length() < A_JUMP {
            self.linear = self.linear.lerp(body.linear, part);
            self.angular = self.angular.lerp(body.angular, part);
        }
        if self.linear.length() < UNSEEN && self.angular.length() < UNSEEN {
            *self = Self::default();
        }
        let axes = Mat3::from_quat(body.rotation);
        let own = Mat3::from_diagonal(spec.body.inertia.recip());
        let center = body.rotation * spec.body.center_of_mass;
        BodyState {
            center_of_mass: body.position + center.as_dvec3(),
            linear: self.linear,
            angular: self.angular,
            mass: spec.body.mass,
            inverse_inertia: axes * own * axes.transpose(),
            ..body
        }
    }

    fn rests(&self) -> bool {
        self.linear == Vec3::ZERO && self.angular == Vec3::ZERO
    }
}

/// How far from the object's origin the wheels of `spec` look for ground,
/// metres.
fn reach(spec: &VehicleSpec) -> f32 {
    let reaches = spec.wheels.iter().map(|wheel| {
        let size = wheel.radius.hypot(wheel.width);
        wheel.mount.length() + wheel.suspension.droop + size
    });
    reaches.fold(0.0, f32::max)
}

/// `body` as the simulation of a vehicle is told of it.
fn motion(body: &BodyState) -> BodyMotion {
    BodyMotion {
        rotation: body.rotation,
        linear: body.linear,
        angular: body.angular,
        mass: body.mass,
        inverse_inertia: body.inverse_inertia,
    }
}

fn cast(scene: &dyn StepScene, probe: &Probe, center: DVec3, filter: &Filter) -> Option<Hit> {
    let start = center + probe.start.as_dvec3();
    match probe.shape {
        ProbeShape::Point => {
            let ray = Ray::new(start, probe.direction, probe.length);
            scene.raycast(&ray, filter)
        }
        ProbeShape::Cylinder {
            radius,
            width,
            rotation,
        } => {
            let height = width;
            let wheel = Placed::at(Shape::Cylinder { radius, height }, start).rotated(rotation);
            scene.sweep(&wheel, probe.direction, probe.length, filter)
        }
    }
}

/// `hit`, from `center`, with what its ground does.
fn told(scene: &dyn StepScene, hit: &Hit, center: DVec3, surface: SurfaceIndex) -> ProbeHit {
    let ground = hit.object.and_then(|object| scene.body(object));
    let dynamic = ground.filter(|ground| ground.motion == Motion::Dynamic);
    ProbeHit {
        distance: hit.distance,
        point: (hit.point - center).as_vec3(),
        normal: hit.normal,
        surface,
        ground_velocity: ground.map_or(Vec3::ZERO, |ground| ground.velocity_at(hit.point)),
        ground_inverse_mass: dynamic.map_or(0.0, |ground| {
            let place = (hit.point - ground.center_of_mass).as_vec3();
            motion(&ground).inverse_mass_at(place, hit.normal)
        }),
        soft: None,
    }
}

/// `told` with the snow, mud, sand or water that wheel `index` is about to
/// roll through, if any lies there.
fn wade(
    scene: &dyn StepScene,
    spec: &VehicleSpec,
    index: usize,
    body: &BodyState,
    hit: &Hit,
    told: ProbeHit,
    filter: &Filter,
) -> ProbeHit {
    let wheel = &spec.wheels[index];
    // Not under it: there it has pressed it down already.
    let goes = body.velocity_at(hit.point) - told.ground_velocity;
    let goes = goes.reject_from_normalized(hit.normal);
    let way = if goes.length() > ROLLS_ON {
        goes.normalize()
    } else {
        body.rotation * Vec3::NEG_Z
    };
    let ahead = Foot {
        place: hit.point + (way * wheel.radius).as_dvec3(),
        normal: hit.normal,
        pascals: TIRE_PRESSURE,
    };
    let Some(soft) = scene.soft(&ahead, filter) else {
        return told;
    };
    if soft.depth <= 0.0 {
        return told;
    }
    let on = |surface: SurfaceIndex| wheel.tire.surfaces.get(usize::from(surface.0));
    // A tire that is made for it knows how it holds there. Others hold as it says, and where they
    // do not sink in it as the ground below lets them too.
    let known = spec.surfaces.find(soft.surface);
    let below = on(told.surface).map_or(1.0, |ground| ground.grip);
    let grip = match known.and_then(on) {
        Some(own) => own.grip,
        None if soft.sinks > 0.0 => soft.grip,
        None => soft.grip * below,
    };
    ProbeHit {
        surface: known.unwrap_or(told.surface),
        soft: Some(SoftGround {
            grip,
            sinks: soft.sinks,
        }),
        ..told
    }
}

/// What `output` asks of the body, and the other half of it of the ground.
fn push(
    body: &BodyState,
    object: Entity,
    output: &StepOutput,
    wake: bool,
    ground: &[Option<Entity>],
    out: &mut Vec<StepPush>,
) {
    for (WheelImpulse { impulse, point }, ground) in output.wheels.iter().zip(ground) {
        if *impulse == Vec3::ZERO {
            continue;
        }
        let point = body.center_of_mass + point.as_dvec3();
        out.push(StepPush::at(object, *impulse, point).waking(wake));
        if let Some(ground) = ground {
            out.push(StepPush::at(*ground, -*impulse, point).waking(wake));
        }
    }
    let air = output.air;
    if air.linear != Vec3::ZERO || air.angular != Vec3::ZERO {
        let air_push = StepPush::on(object, air.linear).twisting(air.angular);
        out.push(air_push.waking(wake));
    }
}

/// A vehicle that comes or goes.
enum Change {
    Join(Box<Driven>),
    /// In the place of the one behind the link.
    Replace(Arc<Link>, Box<Driven>),
    Leave(Arc<Link>),
}

/// Put `driven` in its place by object.
fn join(vehicles: &mut Vec<Driven>, driven: Driven) {
    let after = driven.object.bits();
    let at = vehicles.partition_point(|other| other.object.bits() <= after);
    vehicles.insert(at, driven);
}

/// Every vehicle of a session, for physics to call.
#[derive(Default)]
pub struct VehicleDriver {
    /// Left by the game thread, taken before a frame's steps.
    changes: Mutex<Vec<Change>>,
    /// The simulation's, by object: the order their pushes come out in.
    vehicles: Mutex<Vec<Driven>>,
    /// [`Settings::inner_rate`]'s bits; 0 before anyone set it.
    inner_rate: AtomicU32,
    parallel_from: AtomicUsize,
}

impl VehicleDriver {
    /// Drive `vehicle` from the next frame on.
    pub fn join(&self, vehicle: Driven) {
        self.changes.lock().push(Change::Join(Box::new(vehicle)));
    }

    /// Drive `vehicle` in the place of the one behind `old`: what happened to
    /// that and was not told yet, and what goes on (a wheel in the air, a
    /// skid), is the new one's.
    pub fn replace(&self, old: Arc<Link>, vehicle: Driven) {
        let vehicle = Box::new(vehicle);
        self.changes.lock().push(Change::Replace(old, vehicle));
    }

    /// Let go of the vehicle behind `link`.
    pub fn leave(&self, link: Arc<Link>) {
        self.changes.lock().push(Change::Leave(link));
    }

    pub fn set(&self, settings: &Settings) {
        let rate = settings.inner_rate.to_bits();
        self.inner_rate.store(rate, Ordering::Relaxed);
        let from = settings.parallel_from;
        self.parallel_from.store(from, Ordering::Relaxed);
    }
}

impl BodyDriver for VehicleDriver {
    fn name(&self) -> &'static str {
        "vehicles.drive"
    }

    fn members(&self, out: &mut Vec<Member>) {
        let mut vehicles = self.vehicles.lock();
        for change in self.changes.lock().drain(..) {
            match change {
                Change::Join(driven) => join(&mut vehicles, *driven),
                Change::Replace(link, mut driven) => {
                    let old = vehicles.iter().position(|d| Arc::ptr_eq(&d.link, &link));
                    if let Some(old) = old {
                        driven.follow(vehicles.remove(old));
                    }
                    join(&mut vehicles, *driven);
                }
                Change::Leave(link) => vehicles.retain(|d| !Arc::ptr_eq(&d.link, &link)),
            }
        }
        for driven in vehicles.iter_mut() {
            driven.wish = *driven.link.wish.lock();
            out.push(Member {
                object: driven.object,
                reach: driven.reach,
            });
        }
    }

    fn place(&self, step: &Step, scene: &dyn StepScene, out: &mut Vec<Place>) {
        let vehicles = self.vehicles.lock();
        out.extend(vehicles.iter().filter_map(|it| it.place(step, scene)));
    }

    fn step(&self, step: &Step, scene: &dyn StepScene, out: &mut Vec<StepPush>) {
        let mut vehicles = self.vehicles.lock();
        let inner_rate = match self.inner_rate.load(Ordering::Relaxed) {
            0 => Settings::default().inner_rate,
            bits => f32::from_bits(bits),
        };
        let moving = vehicles.iter().filter(|driven| driven.moving).count();
        if moving >= self.parallel_from.load(Ordering::Relaxed).max(2) {
            let share = vehicles
                .len()
                .div_ceil(rayon::current_num_threads().max(1) * 2)
                .max(2);
            vehicles.par_chunks_mut(share).for_each(|vehicles| {
                for driven in vehicles {
                    driven.step(step, inner_rate, scene);
                }
            });
        } else {
            for driven in vehicles.iter_mut() {
                driven.step(step, inner_rate, scene);
            }
        }
        for driven in vehicles.iter() {
            out.extend_from_slice(&driven.pushes);
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::{Mat3, Quat};
    use physics_api::world::{Found, LayerMask};
    use pulsar_scenedb::World;
    use vehicles_sim::BodyImpulse;

    use pulsar_treads::soft::Soft;

    use super::*;

    /// A raft at rest 1000 km out, with a body of its own on it.
    struct Raft {
        raft: Entity,
        car: Entity,
        /// How far below a probe's start its deck is, metres.
        below: f32,
        swept: Mutex<Option<Placed>>,
        /// What lies on it more than 25 cm ahead of a wheel at z = 0.
        lies: Soft,
        /// It does not drift.
        still: bool,
        /// The car is put where another machine has it.
        put: bool,
    }

    const FAR: DVec3 = DVec3::new(1.0e6, 0.0, 0.0);

    fn state(position: DVec3, linear: Vec3) -> BodyState {
        BodyState {
            position,
            rotation: Quat::IDENTITY,
            center_of_mass: position,
            linear,
            angular: Vec3::ZERO,
            mass: 500.0,
            inverse_inertia: Mat3::ZERO,
            motion: Motion::Dynamic,
            asleep: false,
        }
    }

    impl StepScene for Raft {
        fn body(&self, object: Entity) -> Option<BodyState> {
            let goes = if self.still { Vec3::ZERO } else { Vec3::X };
            let raft = (object == self.raft).then(|| state(FAR, goes));
            let mut car = state(FAR + DVec3::Y, Vec3::ZERO);
            if self.put {
                // As physics has one that it does not move.
                (car.motion, car.mass, car.center_of_mass) = (Motion::Moved, 0.0, DVec3::ZERO);
                car.linear = Vec3::NEG_Z * 10.0;
            }
            raft.or_else(|| (object == self.car).then_some(car))
        }
        fn layers(&self, _names: &str) -> LayerMask {
            LayerMask::ALL
        }
        fn raycast(&self, ray: &Ray, filter: &Filter) -> Option<Hit> {
            assert_eq!(filter.ignore, [self.car]);
            Some(Hit {
                found: Found {
                    object: Some(self.raft),
                    component: None,
                    layers: LayerMask::ALL,
                    surface: "ice",
                },
                point: ray.origin - DVec3::Y * f64::from(self.below),
                normal: Vec3::Y,
                distance: self.below,
            })
        }
        fn sweep(&self, shape: &Placed, _: Vec3, _: f32, _: &Filter) -> Option<Hit> {
            *self.swept.lock() = Some(*shape);
            None
        }
        fn soft(&self, foot: &Foot, filter: &Filter) -> Option<Soft> {
            assert_eq!((foot.pascals, foot.normal), (TIRE_PRESSURE, Vec3::Y));
            assert_eq!(filter.ignore, [self.car]);
            Some(if foot.place.z < -0.25 {
                self.lies
            } else {
                Soft::default()
            })
        }
    }

    fn step(index: u64) -> Step {
        Step {
            index,
            seconds: 1.0 / 60.0,
            gravity: Vec3::Y * -9.81,
        }
    }

    fn raft() -> Raft {
        let mut world = World::new();
        Raft {
            raft: world.spawn(),
            car: world.spawn(),
            below: 0.75,
            swept: Mutex::default(),
            lies: Soft::default(),
            still: false,
            put: false,
        }
    }

    #[test]
    fn a_hit_far_from_the_origin_is_told_from_the_centre_of_mass() {
        let scene = raft();
        let center = FAR + DVec3::Y;
        let probe = Probe {
            start: Vec3::new(0.25, 0.0, -1.5),
            direction: Vec3::NEG_Y,
            length: 1.0,
            shape: ProbeShape::Point,
        };
        let filter = Filter {
            ignore: &[scene.car],
            ..Filter::default()
        };
        let hit = cast(&scene, &probe, center, &filter).unwrap();
        let told = told(&scene, &hit, center, SurfaceIndex(1));
        assert_eq!(told.point, Vec3::new(0.25, -0.75, -1.5));
        assert_eq!(told.ground_velocity, Vec3::X);
        assert_eq!(told.ground_inverse_mass, 1.0 / 500.0);

        // A wheel lies along its axle: the cylinder's Y is turned to X.
        let rotation = Quat::from_rotation_arc(Vec3::Y, Vec3::X);
        let wheel = Probe {
            shape: ProbeShape::Cylinder {
                radius: 0.3,
                width: 0.2,
                rotation,
            },
            ..probe
        };
        assert!(cast(&scene, &wheel, center, &filter).is_none());
        let swept = scene.swept.lock().unwrap();
        assert_eq!(swept.rotation, rotation);
        assert_eq!(
            swept.shape,
            Shape::Cylinder {
                radius: 0.3,
                height: 0.2
            }
        );
    }

    /// It is asked for what lies ahead of the wheel, not in its own rut, and a
    /// tire that knows snow holds in it as its file says.
    #[test]
    fn a_wheel_wades_through_what_lies_ahead() {
        let mut scene = raft();
        scene.lies = Soft {
            depth: 0.3,
            sinks: 0.2,
            surface: "snow",
            grip: 0.33,
            ..Soft::default()
        };
        let mut spec = vehicles_sim::sample::hatchback();
        let body = scene.body(scene.car).unwrap();
        let ray = Ray::new(FAR + DVec3::Y * 0.5, Vec3::NEG_Y, 1.0);
        let filter = Filter {
            ignore: &[scene.car],
            ..Filter::default()
        };
        let hit = scene.raycast(&ray, &filter).unwrap();
        let told = |spec: &VehicleSpec, scene: &Raft| {
            let told = told(scene, &hit, body.center_of_mass, SurfaceIndex::DEFAULT);
            wade(scene, spec, 0, &body, &hit, told, &filter)
        };
        let soft = told(&spec, &scene).soft;
        // The raft goes to the right under a car at rest: it rolls to the left.
        assert_eq!(soft, None);
        scene.still = true;
        let on = told(&spec, &scene);
        let snow = |grip| Some(SoftGround { grip, sinks: 0.2 });
        assert_eq!((on.surface, on.soft), (SurfaceIndex::DEFAULT, snow(0.33)));
        spec.surfaces.0.push("snow".into());
        let winter = vehicles_sim::spec::SurfaceGrip {
            grip: 0.6,
            ..Default::default()
        };
        for wheel in &mut spec.wheels {
            wheel.tire.surfaces.push(winter);
        }
        let on = told(&spec, &scene);
        assert_eq!(
            (spec.surfaces.name(on.surface), on.soft),
            ("snow", snow(0.6))
        );
        // On a wet road it holds less than on that road dry, whatever that is.
        scene.lies = Soft {
            depth: 0.0004,
            grip: 0.7,
            ..Soft::default()
        };
        for wheel in &mut spec.wheels {
            wheel.tire.surfaces[0].grip = 0.5;
        }
        let on = told(&spec, &scene);
        let road = SoftGround {
            grip: 0.35,
            sinks: 0.0,
        };
        assert_eq!((on.surface, on.soft), (SurfaceIndex::DEFAULT, Some(road)));
    }

    #[test]
    fn what_carries_a_wheel_gets_the_other_half_of_its_push() {
        let scene = raft();
        let body = scene.body(scene.car).unwrap();
        let output = StepOutput {
            wheels: vec![
                WheelImpulse {
                    impulse: Vec3::Y * 40.0,
                    point: Vec3::X,
                },
                WheelImpulse::default(),
            ],
            air: BodyImpulse {
                linear: Vec3::Z,
                angular: Vec3::X,
            },
            ..StepOutput::default()
        };
        let mut out = Vec::new();
        push(
            &body,
            scene.car,
            &output,
            false,
            &[Some(scene.raft), None],
            &mut out,
        );
        let at = body.center_of_mass + DVec3::X;
        assert_eq!(
            out,
            [
                StepPush::at(scene.car, Vec3::Y * 40.0, at).waking(false),
                StepPush::at(scene.raft, Vec3::Y * -40.0, at).waking(false),
                StepPush::on(scene.car, Vec3::Z)
                    .twisting(Vec3::X)
                    .waking(false),
            ]
        );
    }

    /// What another machine simulates rolls here and pushes nothing.
    #[test]
    fn a_vehicle_that_is_shown_turns_its_wheels() {
        let mut scene = raft();
        scene.put = true;
        (scene.below, scene.still) = (0.4, true);
        let spec = Arc::new(vehicles_sim::sample::hatchback());
        let driver = VehicleDriver::default();
        let driven = Driven::new(scene.car, Vehicle::new(spec.clone()).unwrap());
        let link = driven.link.clone();
        driver.join(driven);
        let mut pushes = Vec::new();
        let mut run = |steps: u64| {
            driver.members(&mut Vec::new());
            (0..steps).for_each(|index| driver.step(&step(index), &scene, &mut pushes));
            link.look(|shown| (shown.simulated, shown.steps, shown.wheels[0].speed))
        };
        assert_eq!(run(5), (false, 0, 0.0), "nobody says where it is");
        link.show_only(true);
        let (simulated, steps, speed) = run(120);
        assert!(simulated && steps == 120);
        let rolls = speed * spec.wheels[0].radius;
        assert!((rolls - 10.0).abs() < 1.0, "{rolls}");
        assert_eq!(link.look(|shown| shown.readout.grounded_wheels), 4);
        assert_eq!(pushes, []);
    }

    #[test]
    fn a_vehicle_steps_with_physics() {
        let scene = raft();
        let spec = std::sync::Arc::new(vehicles_sim::sample::hatchback());
        let driver = VehicleDriver::default();
        let vehicle = Vehicle::new(spec.clone()).unwrap();
        let car = Driven::new(scene.car, vehicle);
        let link = car.link.clone();
        driver.join(car);
        let mut members = Vec::new();
        driver.members(&mut members);
        assert_eq!(members[0].object, scene.car);
        let lowest = spec.wheels[0].mount.length() + spec.wheels[0].radius;
        assert!(members[0].reach > lowest, "{members:?}");

        driver.step(&step(0), &scene, &mut Vec::new());
        let vehicles = driver.vehicles.lock();
        let hits = &vehicles[0].hits;
        assert_eq!(hits.len(), 4);
        let surface = hits[0].unwrap().surface;
        assert_eq!(spec.surfaces.name(surface), "ice");
        drop(vehicles);
        assert_eq!(link.look(|shown| shown.steps), 1);

        driver.leave(link);
        members.clear();
        driver.members(&mut members);
        assert_eq!(members, []);
    }

    #[test]
    fn one_that_is_replaced_in_the_air_tells_that_it_landed() {
        let mut scene = raft();
        let driver = VehicleDriver::default();
        let car = || {
            let spec = std::sync::Arc::new(vehicles_sim::sample::hatchback());
            Driven::new(scene.car, Vehicle::new(spec).unwrap())
        };
        let [first, second] = [car(), car()];
        let [before, after] = [&first, &second].map(|car| car.link.clone());
        driver.join(first);
        driver.members(&mut Vec::new());
        // On the raft, then well above it.
        for (below, steps) in [(0.4, 5), (50.0, 20)] {
            scene.below = below;
            for index in 0..steps {
                driver.step(&step(index), &scene, &mut Vec::new());
            }
        }
        driver.replace(before.clone(), second);
        driver.members(&mut Vec::new());
        assert_eq!(driver.vehicles.lock().len(), 1);
        scene.below = 0.4;
        driver.step(&step(0), &scene, &mut Vec::new());

        let mut told = Vec::new();
        before.happened(&mut told);
        assert_eq!(told, [], "the new one tells it");
        after.happened(&mut told);
        for wheel in 0..4 {
            let left = |told: &Happening| *told == Happening::LeftGround(wheel);
            let landed =
                |told: &Happening| matches!(told, Happening::Landed(at, _) if *at == wheel);
            assert_eq!(told.iter().filter(|told| left(told)).count(), 1, "{told:?}");
            assert_eq!(
                told.iter().filter(|told| landed(told)).count(),
                1,
                "{told:?}"
            );
        }
    }

    /// The raft goes along +X at 1 m/s under a car that stands: its wheels
    /// come 1 m a second along -X over the deck, however many steps passed.
    #[test]
    fn the_wheels_tell_how_they_go_over_the_ground() {
        let mut scene = raft();
        scene.below = 0.4;
        let driver = VehicleDriver::default();
        let spec = std::sync::Arc::new(vehicles_sim::sample::hatchback());
        let car = Driven::new(scene.car, Vehicle::new(spec.clone()).unwrap());
        let link = car.link.clone();
        driver.join(car);
        driver.members(&mut Vec::new());
        let treads = |steps: u64| {
            for index in 0..steps {
                driver.step(&step(index), &scene, &mut Vec::new());
            }
            let mut treads = Vec::new();
            link.rolled(|wheel, rolled| {
                treads.extend(rolled.tread(scene.car, wheel, &spec.wheels[wheel]));
            });
            treads
        };
        let first = treads(5);
        assert_eq!(first.len(), 4);
        for (part, tread) in first.iter().enumerate() {
            assert!(tread.lands && tread.load > 0.0, "{tread:?}");
            assert_eq!((usize::from(tread.part), tread.up), (part, Vec3::Y));
            assert!(tread.forward.distance(Vec3::NEG_Z) < 1.0e-3, "{tread:?}");
        }
        let seconds = step(0).seconds * 10.0;
        for tread in treads(10) {
            assert!(!tread.lands);
            let went = tread.went.distance(Vec3::NEG_X * seconds);
            assert!(went < 1.0e-4, "{tread:?}");
        }
    }

    #[test]
    fn many_vehicles_push_the_same_on_any_number_of_threads() {
        // Near enough for the wheels to stand on it.
        let scene = Raft {
            below: 0.4,
            ..raft()
        };
        let pushes = |parallel_from| {
            let driver = VehicleDriver::default();
            driver.set(&Settings {
                parallel_from,
                ..Settings::default()
            });
            for index in 0..40 {
                let spec = std::sync::Arc::new(vehicles_sim::sample::hatchback());
                let car = Driven::new(scene.car, Vehicle::new(spec).unwrap());
                car.link.ask(Wish {
                    steer: index as f32 / 40.0,
                    throttle: 1.0,
                    engine_on: true,
                    automatic: true,
                    ..Wish::default()
                });
                driver.join(car);
            }
            driver.members(&mut Vec::new());
            let mut all = Vec::new();
            for index in 0..30 {
                driver.step(&step(index), &scene, &mut all);
            }
            all
        };
        let one_by_one = pushes(1000);
        assert!(!one_by_one.is_empty());
        assert!(one_by_one == pushes(1));
    }
}
