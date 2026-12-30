//! Vehicles in a multiplayer game: who drives one, and what the others see.
//!
//! The server simulates every vehicle, and one is driven by the player whom
//! its object belongs to (`Owner`: "Set Owner", or a player who controls it).
//! Nobody's is driven by the server's scripts and NPCs. [`Seat`] is what that
//! makes of a vehicle on this machine:
//!
//! - the owner's machine sends what they hold down ([`Asks`]) through the
//!   object's [`Helm`], and the server presses the vehicle's pedals with it;
//! - the owner does not wait for that: their machine simulates the vehicle too,
//!   and puts right what the server had otherwise ([`crate::course`]);
//! - the server tells everyone near where the vehicle is, as of any object,
//!   and what its pedals and gear are (replicated properties);
//! - every other player's machine moves the body there and runs the same simulation
//!   under it without pushing anything, so wheels turn and steer, tires
//!   squeal and engines sound without being sent.

use parking_lot::Mutex;
use pulsar_class::replication::{self, Copied, PlayerId};
use pulsar_scene_model::helm::Helm;
use pulsar_scenedb::{Entity, World};

use crate::component::VehicleComponent;
use crate::course::{Answer, Course};
use crate::wish::Wish;

/// What this machine has to do with a vehicle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Seat {
    /// It simulates it, and what is asked of it is asked here.
    Here,
    /// It simulates it for this player on another machine, who drives.
    Theirs(PlayerId),
    /// The player here drives it, and the server decides how it goes.
    Mine,
    /// It shows what another machine simulates.
    Shown,
}

impl Seat {
    pub fn of(world: &World, object: Entity) -> Self {
        let owner = replication::owner_of(world, object);
        let is_local = owner == Some(replication::local_player(world));
        // Another server has it, whoever drives it.
        if world.get::<Copied>(object).is_some() {
            return Self::Shown;
        }
        match owner {
            _ if is_local && !replication::has_authority(world) => Self::Mine,
            _ if !replication::has_authority(world) => Self::Shown,
            Some(player) if !is_local => Self::Theirs(player),
            _ => Self::Here,
        }
    }
}

/// What a player holds down, as it is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Asks {
    throttle: i16,
    steer: i16,
    brake: u8,
    handbrake: u8,
    clutch: u8,
    automatic: bool,
    gear: Option<i8>,
    /// How often they asked to be put back on the wheels.
    resets: u8,
}

/// No gear is asked for. No gearbox has as many.
const NO_GEAR: i8 = i8::MIN;

impl Asks {
    pub const BYTES: usize = 10;

    /// Of a [`VehicleComponent::wish`], which is in range.
    pub fn of(wish: &Wish, resets: u8) -> Self {
        let whole = |value: f32| (value * f32::from(i16::MAX)).round() as i16;
        let pedal = |value: f32| (value * f32::from(u8::MAX)).round() as u8;
        Self {
            throttle: whole(wish.throttle),
            steer: whole(wish.steer),
            brake: pedal(wish.brake),
            handbrake: pedal(wish.handbrake),
            clutch: pedal(wish.clutch),
            automatic: wish.automatic,
            gear: wish.gear,
            resets,
        }
    }

    pub fn to_bytes(self) -> [u8; Self::BYTES] {
        let [t0, t1] = self.throttle.to_le_bytes();
        let [s0, s1] = self.steer.to_le_bytes();
        let gear = self.gear.unwrap_or(NO_GEAR).to_le_bytes()[0];
        [
            t0,
            t1,
            s0,
            s1,
            self.brake,
            self.handbrake,
            self.clutch,
            u8::from(self.automatic),
            gear,
            self.resets,
        ]
    }

    /// Any bytes of the right number are something a player could hold down.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let &[
            t0,
            t1,
            s0,
            s1,
            brake,
            handbrake,
            clutch,
            automatic,
            gear,
            resets,
        ] = bytes
        else {
            return None;
        };
        Some(Self {
            throttle: i16::from_le_bytes([t0, t1]),
            steer: i16::from_le_bytes([s0, s1]),
            brake,
            handbrake,
            clutch,
            automatic: automatic != 0,
            gear: Some(i8::from_le_bytes([gear])).filter(|gear| *gear != NO_GEAR),
            resets,
        })
    }

    /// What a vehicle is asked by these, on every machine the same. The key is
    /// not theirs.
    pub fn wish(&self) -> Wish {
        let whole = |value: i16| (f32::from(value) / f32::from(i16::MAX)).max(-1.0);
        let pedal = |value: u8| f32::from(value) / f32::from(u8::MAX);
        Wish {
            throttle: whole(self.throttle),
            brake: pedal(self.brake),
            steer: whole(self.steer),
            handbrake: pedal(self.handbrake),
            clutch: pedal(self.clutch),
            automatic: self.automatic,
            gear: self.gear,
            engine_on: false,
            engaged: None,
        }
    }

    fn press(&self, vehicle: &mut VehicleComponent) {
        let wish = self.wish();
        vehicle.throttle = wish.throttle;
        vehicle.steer = wish.steer;
        vehicle.brake = wish.brake;
        vehicle.handbrake = wish.handbrake;
        vehicle.clutch = wish.clutch;
        vehicle.automatic = wish.automatic;
        if wish.gear.is_some() {
            vehicle.kept.saved.gear = wish.gear;
        }
    }
}

/// What a server knows of the player who drives a vehicle.
#[derive(Debug, Default)]
pub(crate) struct Driver {
    /// What was played last of what they ask; `None`: they are not heard.
    last: Option<Asks>,
    /// [`Asks::resets`] as they last said.
    resets: Option<u8>,
}

impl Driver {
    /// Hand what the `player` who drives the vehicle `instance` on `object`
    /// asks to the simulation, by `course`, and show on its pedals what that
    /// plays. Whether they ask to be put back on the wheels.
    pub fn follow(
        &mut self,
        world: &mut World,
        object: Entity,
        instance: Entity,
        player: PlayerId,
        course: &Mutex<Course>,
    ) -> bool {
        let is_new = |helm: &Helm| helm.has_news();
        let heard = if world.get::<Helm>(object).is_some_and(is_new) {
            world
                .get_mut::<Helm>(object)
                .and_then(|mut helm| helm.take())
        } else {
            None
        };
        let (playing, answer) = {
            let mut course = course.lock();
            // What the one before them said last may come late.
            if let Some((_, bytes)) = heard.filter(|(from, _)| *from == player) {
                course.follow.hear(&bytes);
            }
            (course.follow.playing(), course.answer.take())
        };
        if let Some(answer) = answer
            && let Some(mut helm) = world.get_mut::<Helm>(object)
        {
            helm.answer(&answer.to_bytes());
        }
        let before = std::mem::replace(&mut self.last, playing);
        let Some(asks) = playing else {
            // Once: a script of the server may press them after that.
            if before.is_some() {
                let_go(world, instance, 0.0);
            }
            return false;
        };
        if before != Some(asks)
            && let Some(mut vehicle) = world.get_mut::<VehicleComponent>(instance)
        {
            asks.press(&mut vehicle);
        }
        let before = self.resets.replace(asks.resets);
        before.is_some_and(|before| before != asks.resets)
    }
}

/// Nobody works the pedals of the vehicle `instance` any more.
pub(crate) fn let_go(world: &mut World, instance: Entity, brake: f32) {
    if let Some(mut vehicle) = world.get_mut::<VehicleComponent>(instance) {
        (vehicle.throttle, vehicle.steer, vehicle.brake) = (0.0, 0.0, brake);
    }
}

/// So few steps from nothing to a full pedal are told to the players: nobody
/// sees or hears a finer one, and a pedal that is as it was is not sent.
const STEPS: f32 = 64.0;

/// Tell the players what drives the vehicle `instance`, which is simulated
/// here.
pub(crate) fn tell(world: &mut World, instance: Entity) {
    let Some(vehicle) = world.get::<VehicleComponent>(instance) else {
        return;
    };
    let wish = vehicle.wish();
    let round = |pedal: f32| (pedal * STEPS).round() / STEPS;
    let pedals = [wish.throttle, wish.brake, wish.steer].map(round);
    let handbrake = round(wish.handbrake);
    if (vehicle.pedals, vehicle.handbrake_pull) == (pedals, handbrake) {
        return;
    }
    if let Some(mut vehicle) = world.get_mut::<VehicleComponent>(instance) {
        (vehicle.pedals, vehicle.handbrake_pull) = (pedals, handbrake);
    }
}

/// Press the pedals of the vehicle `instance` as whoever simulates it said.
/// What a script here did to them is undone: it does not drive.
pub(crate) fn show(world: &mut World, instance: Entity) {
    let Some(vehicle) = world.get::<VehicleComponent>(instance) else {
        return;
    };
    let [throttle, brake, steer] = vehicle.pedals;
    let told = [throttle, brake, steer, vehicle.handbrake_pull];
    if [
        vehicle.throttle,
        vehicle.brake,
        vehicle.steer,
        vehicle.handbrake,
    ] == told
    {
        return;
    }
    if let Some(mut vehicle) = world.get_mut::<VehicleComponent>(instance) {
        (vehicle.throttle, vehicle.brake, vehicle.steer) = (throttle, brake, steer);
        vehicle.handbrake = vehicle.handbrake_pull;
    }
}

/// Send what the player here asks of the vehicle `instance` on `object`, and
/// hear how it goes on the server. `is_ahead`: it is simulated here too, by
/// `course`, and does not wait for that.
pub(crate) fn ask(
    world: &mut World,
    object: Entity,
    instance: Entity,
    course: &Mutex<Course>,
    is_ahead: bool,
) {
    let resets = world
        .get::<VehicleComponent>(instance)
        .map_or(0, |vehicle| vehicle.kept.resets);
    if world.get::<Helm>(object).is_none() {
        world.insert(object, Helm::default());
    }
    let answered = |helm: &Helm| helm.is_answered();
    let answer = if world.get::<Helm>(object).is_some_and(answered) {
        world
            .get_mut::<Helm>(object)
            .and_then(|mut helm| helm.take_answer())
    } else {
        None
    };
    let asks = {
        let mut course = course.lock();
        course.resets = resets;
        if let Some(answer) = answer.and_then(|bytes| Answer::from_bytes(&bytes)) {
            course.ahead.hear(&answer);
        }
        course.ahead.to_bytes()
    };
    let same = |helm: &Helm| helm.asks() == asks && helm.is_ahead() == is_ahead;
    if !world.get::<Helm>(object).is_some_and(same)
        && let Some(mut helm) = world.get_mut::<Helm>(object)
    {
        helm.ask(&asks);
        helm.go_ahead(is_ahead);
    }
}

/// The player here does not drive what is on `object` any more.
pub(crate) fn ask_no_more(world: &mut World, object: Entity) {
    let asks = |helm: &Helm| helm.is_ahead() || !helm.asks().is_empty();
    if world.get::<Helm>(object).is_some_and(asks)
        && let Some(mut helm) = world.get_mut::<Helm>(object)
    {
        helm.ask(&[]);
        helm.go_ahead(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::course::{Ahead, Drive};

    const ANN: PlayerId = 1;

    fn world() -> (World, Entity, Entity) {
        let mut world = World::new();
        let (object, instance) = (world.spawn(), world.spawn());
        world.insert(object, Helm::default());
        world.insert(instance, VehicleComponent::default());
        (world, object, instance)
    }

    #[test]
    fn what_is_held_down_arrives() {
        let mut held = VehicleComponent {
            throttle: -0.5,
            brake: 1.0,
            steer: f32::NAN,
            handbrake: 7.0,
            clutch: 0.2,
            automatic: false,
            ..VehicleComponent::default()
        };
        held.kept.saved.gear = Some(-1);
        let asks = Asks::from_bytes(&Asks::of(&held.wish(), 0).to_bytes()).unwrap();
        let mut car = VehicleComponent::default();
        asks.press(&mut car);
        let (here, there) = (held.wish(), car.wish());
        assert!((here.throttle - there.throttle).abs() < 1.0e-4);
        assert!((here.clutch - there.clutch).abs() < 0.003);
        assert_eq!((there.brake, there.steer, there.handbrake), (1.0, 0.0, 1.0));
        assert_eq!((there.automatic, there.gear), (false, Some(-1)));
        assert_eq!(Asks::from_bytes(&[0; 9]), None);
        // Whatever is sent, no pedal goes further than it can.
        let wild = Asks::from_bytes(&[0, 0x80, 0, 0x80, 255, 255, 255, 9, 0x80, 1]).unwrap();
        wild.press(&mut car);
        assert_eq!((car.throttle, car.steer, car.brake), (-1.0, -1.0, 1.0));
        assert_eq!(wild.gear, None);
    }

    #[test]
    fn the_seat_is_the_owners() {
        let (mut world, object, _) = world();
        assert_eq!(Seat::of(&world, object), Seat::Here, "a game alone");
        replication::set_owner(&mut world, object, Some(0));
        assert_eq!(Seat::of(&world, object), Seat::Here, "the host's");
        replication::set_owner(&mut world, object, Some(ANN));
        assert_eq!(Seat::of(&world, object), Seat::Theirs(ANN));
        world.insert(object, Copied);
        assert_eq!(Seat::of(&world, object), Seat::Shown, "another server's");
        world.remove::<Copied>(object);

        replication::mirror_server(&mut world, ANN);
        assert_eq!(Seat::of(&world, object), Seat::Mine);
        replication::set_owner(&mut world, object, Some(2));
        assert_eq!(Seat::of(&world, object), Seat::Shown);
        replication::set_owner(&mut world, object, None);
        assert_eq!(Seat::of(&world, object), Seat::Shown);
    }

    #[test]
    fn a_driver_who_is_not_heard_lets_go() {
        let (mut world, object, instance) = world();
        let mut driver = Driver::default();
        // Each of the players has it on their own machine.
        let mut courses = [Ahead::default(), Ahead::default()];
        let there = Mutex::<Course>::default();
        let mut number = 0;
        // They say it, the simulation plays it, and the game looks at that.
        let mut say = |world: &mut World, from: PlayerId, throttle: f32, resets: u8| {
            let held = VehicleComponent {
                throttle,
                ..VehicleComponent::default()
            };
            let here = &mut courses[usize::from(from != ANN)];
            here.play(Asks::of(&held.wish(), resets), None, Drive::default());
            number += 1;
            let mut helm = world.get_mut::<Helm>(object).unwrap();
            helm.hear(from, number, here.to_bytes());
            drop(helm);
            driver.follow(world, object, instance, ANN, &there);
            there.lock().follow.play();
            driver.follow(world, object, instance, ANN, &there)
        };
        let throttle = |world: &World| world.get::<VehicleComponent>(instance).unwrap().throttle;

        // What they asked before the server knew them is no wish to be reset.
        assert!(!say(&mut world, ANN, 1.0, 3));
        assert_eq!(throttle(&world), 1.0);
        assert!(say(&mut world, ANN, 1.0, 4));
        assert!(!say(&mut world, 2, 0.5, 0));
        assert_eq!(throttle(&world), 1.0, "somebody else's word");

        for _ in 0..20 {
            there.lock().follow.play();
        }
        assert!(!say(&mut world, 2, 0.5, 0));
        assert_eq!(throttle(&world), 0.0);
        assert!(!say(&mut world, ANN, 1.0, 4));
        assert_eq!(throttle(&world), 1.0, "they are back");
    }

    #[test]
    fn everyone_sees_the_pedals() {
        let (mut world, _, instance) = world();
        let mut vehicle = world.get_mut::<VehicleComponent>(instance).unwrap();
        (vehicle.throttle, vehicle.steer, vehicle.handbrake) = (-0.5, 0.3, 1.0);
        drop(vehicle);
        tell(&mut world, instance);
        let told = world.get::<VehicleComponent>(instance).unwrap();
        let (pedals, handbrake) = (told.pedals, told.handbrake_pull);
        assert_eq!((pedals, handbrake), ([-0.5, 0.0, 0.296875], 1.0));

        let (mut there, _, instance) = self::world();
        let mut vehicle = there.get_mut::<VehicleComponent>(instance).unwrap();
        (vehicle.pedals, vehicle.handbrake_pull) = (pedals, handbrake);
        vehicle.throttle = 1.0;
        drop(vehicle);
        show(&mut there, instance);
        let shown = there.get::<VehicleComponent>(instance).unwrap().wish();
        assert_eq!((shown.throttle, shown.steer), (-0.5, 0.296875));
        assert_eq!(shown.handbrake, 1.0);
    }
}
