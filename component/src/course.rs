//! A vehicle that two machines simulate: the server, whose word counts, and
//! the player's who drives it, so that they need not wait for the server.
//!
//! Both simulate it by the same numbered [`Asks`], one for each step of
//! physics:
//!
//! - the player's machine is ahead ([`Ahead`]): it plays each ask at once,
//!   keeps how the vehicle stood before it, and sends it;
//! - the server follows ([`Follow`]): it plays one ask a step, in order, and
//!   tells how the vehicle stood before it ([`Answer`]);
//! - where that is not how it stood here before the same ask, the player's
//!   machine moves it by most of the difference, a part of it in each step.
//!
//! Nothing is simulated again: that would take the whole scene back with the
//! vehicle. What it did since the ask is turned and moved along with where it
//! was then, which is what it would have done there on the same ground. Where
//! the ground is another one, the next answers say what is still wrong.
//!
//! Two machines agree only on a vehicle that goes through the world by itself
//! ([`StepScene::is_free`](physics_api::drive::StepScene::is_free)). One that
//! pulls a trailer, or is on a ship, the server answers for without a
//! [`Stand`], and the player sees it as everyone does.

use std::collections::VecDeque;

use glam::{DVec3, Quat, Vec3};
use physics_api::drive::BodyState;
use pulsar_scene_model::helm::{MAX_ANSWER, MAX_ASK};
use vehicles_sim::VehicleState;
use vehicles_sim::state::EngineMode;

use crate::online::Asks;

/// Asks the player's machine keeps: those the server has not answered.
const MOST_KEPT: usize = 240;
/// Asks sent at once, at most: again, so that one that gets lost is not missed.
const MOST_SENT: usize = 32;
/// Asks that wait on the server, at most.
const MOST_WAITING: usize = 64;
/// More than these waiting are too many: the vehicle would answer late.
const TOO_MANY: usize = 12;
/// Asks that wait when the server begins to play them, the first included.
const LEAD: u32 = 2;
/// So many steps in a row the server goes on as before when no ask came, and
/// takes it that this is what was asked. Then it waits.
const GUESSES: u32 = 3;
/// After so many steps without an ask the player is not heard any more.
const PATIENCE: u32 = 15;
/// Steps the server looks at to see whether asks come late or wait for long.
const WINDOW: u32 = 60;

/// How long the player's machine takes to put most of a difference right,
/// seconds.
const SETTLES: f32 = 0.1;
/// What is found wrong is as old as the way there and back, and the wheels may
/// have put it right since. So only a part of it is put right, and the next
/// answers tell what is left. This much of where the vehicle is on the ground
/// and where it heads, which nothing but the driver puts right:
const OF_THE_WAY: f32 = 0.8;
/// This much of its speeds along the ground, which the tyres slow down:
const OF_THE_SPEED: f32 = 0.4;
/// And of its height and its lean, which swing on the springs, this many
/// seconds of what is that old, and never more than of its speeds. More would
/// make a vehicle that stands bounce higher and higher: each answer would push
/// against a swing that is over.
const OF_THE_SWING: f32 = 0.05;
/// Further off than this, metres and radians, it is put right at once.
const A_JUMP: f32 = 3.0;
const A_TURN: f32 = 1.0;
/// Nearer than this, two stands are one: metres, radians, m/s and rad/s.
const SAME_PLACE: f32 = 0.005;
const SAME_TURN: f32 = 0.003;
const SAME_SPEED: f32 = 0.05;
/// After so many answers in a row with another gear or a dead engine, the
/// player's machine takes the server's.
const WRONG_GEARS: u32 = 20;

/// Where a body is and how it moves, as [`BodyState`] has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stand {
    pub position: DVec3,
    pub rotation: Quat,
    pub linear: Vec3,
    pub angular: Vec3,
}

impl From<&BodyState> for Stand {
    fn from(body: &BodyState) -> Self {
        Self {
            position: body.position,
            rotation: body.rotation,
            linear: body.linear,
            angular: body.angular,
        }
    }
}

/// The gear a vehicle is in and what its engine does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Drive {
    pub gear: i8,
    pub mode: EngineMode,
    /// rad/s.
    pub speed: f32,
}

impl Drive {
    pub fn of(state: &VehicleState) -> Self {
        Self {
            gear: state.gear.gear,
            mode: state.engine.mode,
            speed: state.engine.speed,
        }
    }

    pub fn give(&self, state: &mut VehicleState) {
        state.gear.gear = self.gear;
        (state.engine.mode, state.engine.speed) = (self.mode, self.speed);
    }

    fn is_as(&self, other: &Self) -> bool {
        (self.gear, self.mode) == (other.gear, other.mode)
    }
}

/// What the server says of a vehicle before it played ask `number`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Answer {
    pub number: u32,
    /// `None`: no other machine can tell where it goes.
    pub stand: Option<Stand>,
    pub drive: Drive,
}

impl Answer {
    const BYTES: usize = 4 + 6 + 24 + 16 + 12 + 12;

    pub fn to_bytes(self) -> Vec<u8> {
        const { assert!(Self::BYTES <= MAX_ANSWER) };
        let mut bytes = Vec::with_capacity(Self::BYTES);
        bytes.extend(self.number.to_le_bytes());
        let Some(stand) = self.stand else {
            return bytes;
        };
        let mode = match self.drive.mode {
            EngineMode::Off => 0,
            EngineMode::Running => 1,
            EngineMode::Stalled => 2,
        };
        bytes.extend(self.drive.gear.to_le_bytes());
        bytes.push(mode);
        bytes.extend(self.drive.speed.to_le_bytes());
        bytes.extend(stand.position.to_array().map(f64::to_le_bytes).concat());
        bytes.extend(stand.rotation.to_array().map(f32::to_le_bytes).concat());
        for speed in [stand.linear, stand.angular] {
            bytes.extend(speed.to_array().map(f32::to_le_bytes).concat());
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (number, rest) = bytes.split_first_chunk()?;
        let number = u32::from_le_bytes(*number);
        if rest.is_empty() {
            return Some(Self {
                number,
                stand: None,
                drive: Drive::default(),
            });
        }
        if bytes.len() != Self::BYTES {
            return None;
        }
        let (gear, rest) = rest.split_first_chunk()?;
        let (&mode, rest) = rest.split_first()?;
        let (speed, rest) = rest.split_first_chunk()?;
        let (position, rest) = rest.split_at(24);
        let double = |at: usize| position[at * 8..].first_chunk().copied();
        let single = |at: usize| rest[at * 4..].first_chunk().copied();
        let doubles = [double(0)?, double(1)?, double(2)?].map(f64::from_le_bytes);
        let mut singles = [0.0; 10];
        for (at, value) in singles.iter_mut().enumerate() {
            *value = f32::from_le_bytes(single(at)?);
        }
        let [x, y, z, w, a, b, c, d, e, f] = singles;
        let stand = Stand {
            position: DVec3::from_array(doubles),
            rotation: Quat::from_xyzw(x, y, z, w),
            linear: Vec3::new(a, b, c),
            angular: Vec3::new(d, e, f),
        };
        let speed = f32::from_le_bytes(*speed);
        let is_one = stand.position.is_finite()
            && stand.rotation.is_normalized()
            && stand.linear.is_finite()
            && stand.angular.is_finite()
            && speed.is_finite();
        is_one.then_some(Self {
            number,
            stand: Some(stand),
            drive: Drive {
                gear: i8::from_le_bytes(*gear),
                mode: match mode {
                    0 => EngineMode::Off,
                    1 => EngineMode::Running,
                    _ => EngineMode::Stalled,
                },
                speed,
            },
        })
    }
}

// ── The player's machine ────────────────────────────────────────────────────

/// How a vehicle stood before an ask was played.
#[derive(Clone, Copy, Debug)]
struct Kept {
    number: u32,
    asks: Asks,
    /// `None`: it was only shown here.
    stand: Option<Stand>,
    drive: Drive,
}

/// What is still wrong of where a vehicle is, against where it stood at
/// `from`: all it did since goes with that.
#[derive(Clone, Copy, Debug)]
struct Owed {
    from: DVec3,
    by: Vec3,
    turn: Quat,
    linear: Vec3,
    angular: Vec3,
}

impl Owed {
    /// What brings `here` to `there`.
    fn between(here: &Stand, there: &Stand) -> Self {
        let turn = there.rotation * here.rotation.inverse();
        // The short way round.
        let turn = if turn.w < 0.0 { -turn } else { turn }.normalize();
        Self {
            from: here.position,
            by: (there.position - here.position).as_vec3(),
            turn,
            linear: there.linear - turn * here.linear,
            angular: there.angular - turn * here.angular,
        }
    }

    fn is_small(&self) -> bool {
        self.by.length() < SAME_PLACE
            && self.angle() < SAME_TURN
            && self.linear.length() < SAME_SPEED
            && self.angular.length() < SAME_SPEED
    }

    fn is_a_jump(&self) -> bool {
        self.by.length() > A_JUMP || self.angle() > A_TURN
    }

    fn angle(&self) -> f32 {
        self.turn.to_scaled_axis().length()
    }

    /// `part` of it, which is taken off.
    fn take(&mut self, part: f32) -> Self {
        let turn = Quat::IDENTITY.slerp(self.turn, part);
        let taken = Self {
            from: self.from,
            by: self.by * part,
            turn,
            linear: self.linear * part,
            angular: self.angular * part,
        };
        self.from += taken.by.as_dvec3();
        self.by -= taken.by;
        self.turn = (self.turn * turn.inverse()).normalize();
        self.linear -= taken.linear;
        self.angular -= taken.angular;
        taken
    }

    /// What of it to give a vehicle whose own upward direction is `up`, when
    /// it was found wrong `age` seconds ago.
    fn damped(&self, up: Vec3, age: f32) -> Self {
        let swing = (OF_THE_SWING / age.max(f32::EPSILON)).min(OF_THE_SPEED);
        let part = |it: Vec3, along: f32, across: f32| {
            let upward = up * it.dot(up);
            upward * along + (it - upward) * across
        };
        let turn = part(self.turn.to_scaled_axis(), OF_THE_WAY, swing);
        Self {
            from: self.from,
            by: part(self.by, swing, OF_THE_WAY),
            turn: Quat::from_scaled_axis(turn),
            linear: part(self.linear, swing, OF_THE_SPEED),
            angular: part(self.angular, OF_THE_SPEED, swing),
        }
    }

    fn give(&self, stand: &mut Stand) {
        let arm = (stand.position - self.from).as_vec3();
        stand.position = self.from + (self.turn * arm + self.by).as_dvec3();
        stand.rotation = (self.turn * stand.rotation).normalize();
        stand.linear = self.turn * stand.linear + self.linear;
        stand.angular = self.turn * stand.angular + self.angular;
    }
}

/// The vehicle on the machine of the player who drives it.
#[derive(Debug, Default)]
pub(crate) struct Ahead {
    newest: u32,
    kept: VecDeque<Kept>,
    /// The newest number the server answered.
    answered: u32,
    owed: Option<Owed>,
    /// The server says that it cannot be told where it goes.
    refused: bool,
    /// Something holds it here, which the server moves.
    pub tied: bool,
    /// Answers in a row that had another gear or engine.
    wrong: u32,
    drive: Option<Drive>,
}

impl Ahead {
    /// Whether it is simulated here, or only shown.
    pub fn goes(&self) -> bool {
        !self.refused && !self.tied
    }

    /// It plays `asks` in the coming step, before which it stands like this.
    pub fn play(&mut self, asks: Asks, stand: Option<Stand>, drive: Drive) {
        self.newest += 1;
        self.kept.push_back(Kept {
            number: self.newest,
            asks,
            stand,
            drive,
        });
        while self.kept.len() > MOST_KEPT {
            self.kept.pop_front();
        }
    }

    /// The server says how it stood.
    pub fn hear(&mut self, answer: &Answer) {
        if answer.number <= self.answered || answer.number > self.newest {
            return;
        }
        self.answered = answer.number;
        while self
            .kept
            .front()
            .is_some_and(|kept| kept.number < answer.number)
        {
            self.kept.pop_front();
        }
        self.refused = answer.stand.is_none();
        self.owed = None;
        let (Some(kept), Some(there)) = (self.kept.front(), answer.stand) else {
            return;
        };
        if kept.drive.is_as(&answer.drive) {
            self.wrong = 0;
        } else {
            self.wrong += 1;
            if self.wrong > WRONG_GEARS {
                self.wrong = 0;
                self.drive = Some(answer.drive);
            }
        }
        let owed = kept.stand.map(|here| Owed::between(&here, &there));
        self.owed = owed.filter(|owed| !owed.is_small());
    }

    /// Where it has to be instead of at `now`, before a step of `seconds`.
    pub fn correct(&mut self, now: &Stand, seconds: f32) -> Option<Stand> {
        let owed = self.owed.as_mut()?;
        let is_a_jump = owed.is_a_jump();
        let part = if is_a_jump {
            1.0
        } else {
            1.0 - (-seconds / SETTLES).exp()
        };
        let taken = owed.take(part);
        if is_a_jump {
            self.owed = None;
        }
        // It went there all the time, for the answers to come: they are not to
        // find the same again before what is done now can show.
        for stand in self.kept.iter_mut().filter_map(|kept| kept.stand.as_mut()) {
            taken.give(stand);
        }
        let mut now = *now;
        if is_a_jump {
            taken.give(&mut now);
        } else {
            let age = (self.newest - self.answered) as f32 * seconds;
            taken.damped(now.rotation * Vec3::Y, age).give(&mut now);
        }
        Some(now)
    }

    /// The gear and engine of the server, if those here are not to be trusted.
    pub fn take_drive(&mut self) -> Option<Drive> {
        self.drive.take()
    }

    /// What to send: the number of the first ask, and the asks from there on.
    /// Equal ones that follow each other are written once, after how many they
    /// are. Empty when there are none.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut runs: Vec<(u8, Asks)> = Vec::new();
        let mut first = None;
        let most = (MAX_ASK - 4) / (1 + Asks::BYTES);
        for kept in self.kept.iter().rev().take(MOST_SENT) {
            // The newest is sent though it was answered: it is still held.
            if kept.number <= self.answered && first.is_some() {
                break;
            }
            let full = runs.len() == most;
            match runs.last_mut() {
                Some((count, asks)) if *asks == kept.asks => *count += 1,
                _ if full => break,
                _ => runs.push((1, kept.asks)),
            }
            first = Some(kept.number);
        }
        let Some(first) = first else {
            return Vec::new();
        };
        let runs = runs.into_iter().rev();
        let runs = runs.flat_map(|(count, asks)| std::iter::once(count).chain(asks.to_bytes()));
        first.to_le_bytes().into_iter().chain(runs).collect()
    }
}

// ── The server ──────────────────────────────────────────────────────────────

/// The asks of another machine, as [`Ahead::to_bytes`] writes them, each with
/// its number. Nothing when they are none.
fn read(bytes: &[u8]) -> Vec<(u32, Asks)> {
    let Some((first, runs)) = bytes.split_first_chunk() else {
        return Vec::new();
    };
    let mut number = u32::from_le_bytes(*first);
    let mut asked = Vec::new();
    for run in runs.chunks(1 + Asks::BYTES) {
        let (count, asks) = (run[0], Asks::from_bytes(&run[1..]));
        let Some(asks) = asks.filter(|_| asked.len() + usize::from(count) <= MOST_SENT) else {
            return Vec::new();
        };
        for _ in 0..count {
            asked.push((number, asks));
            number = number.saturating_add(1);
        }
    }
    asked
}

/// The vehicle on the server, which another machine's player drives.
#[derive(Debug, Default)]
pub(crate) struct Follow {
    waiting: VecDeque<(u32, Asks)>,
    /// The number of the ask to play next; 0: it waits for the first.
    next: u32,
    /// What is played now; `None`: the player is not heard.
    playing: Option<Asks>,
    /// Steps in a row without an ask.
    missed: u32,
    /// Steps of this window, those without an ask in it, and the fewest asks
    /// that waited in one after its own was taken.
    seen: u32,
    late: u32,
    spare: usize,
}

impl Follow {
    /// What the player sent.
    pub fn hear(&mut self, bytes: &[u8]) {
        for (number, asks) in read(bytes) {
            let newest = self.waiting.back().map(|(newest, _)| *newest);
            if number >= self.next && newest.is_none_or(|newest| number > newest) {
                self.waiting.push_back((number, asks));
            }
        }
        while self.waiting.len() > MOST_WAITING {
            self.waiting.pop_front();
        }
    }

    pub fn playing(&self) -> Option<Asks> {
        self.playing
    }

    /// What to play in the coming step, and its number if it is an ask of its
    /// own; `None`: the player is not heard.
    pub fn play(&mut self) -> Option<(Option<u32>, Asks)> {
        if self.next == 0 {
            // Older ones came with it.
            let (newest, _) = *self.waiting.back()?;
            self.begin_at((newest + 1).saturating_sub(LEAD).max(1));
        }
        let is_late = self.waiting.is_empty();
        self.late += u32::from(is_late);
        self.spare = self.spare.min(self.waiting.len().saturating_sub(1));
        self.seen += 1;
        if self.seen >= WINDOW {
            let (late, spare) = (self.late, self.spare);
            (self.seen, self.late, self.spare) = (0, 0, usize::MAX);
            if late >= 2 && !is_late {
                // Give them a step more to come from now on.
                return self.playing.map(|asks| (None, asks));
            }
            if spare >= 2 {
                self.begin_at(self.next + 1);
            }
        }
        if self.waiting.len() > TOO_MANY {
            let newest = self.waiting.back().map_or(0, |(newest, _)| *newest);
            self.begin_at((newest + 1).saturating_sub(LEAD));
        }
        if is_late {
            return self.miss();
        }
        self.missed = 0;
        let number = self.next;
        self.next += 1;
        // One that was lost each time it was sent is like the one before.
        if let Some((_, asks)) = self.waiting.pop_front_if(|(first, _)| *first == number) {
            self.playing = Some(asks);
        }
        let asks = self.playing.or(self.waiting.front().map(|(_, asks)| *asks));
        self.playing = asks;
        asks.map(|asks| (Some(number), asks))
    }

    fn miss(&mut self) -> Option<(Option<u32>, Asks)> {
        self.missed += 1;
        if self.missed > PATIENCE {
            // Whatever they say next is where to go on: they may have begun
            // to count anew.
            *self = Self::default();
            return None;
        }
        let guess = (self.missed <= GUESSES).then(|| {
            self.next += 1;
            self.next - 1
        });
        self.playing.map(|asks| (guess, asks))
    }

    fn begin_at(&mut self, number: u32) {
        self.next = number;
        while self.waiting.front().is_some_and(|(n, _)| *n < number) {
            self.waiting.pop_front();
        }
    }
}

// ── Both ────────────────────────────────────────────────────────────────────

/// Which of the machines this is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Side {
    /// Nobody else simulates the vehicle.
    #[default]
    Alone,
    Ahead,
    Follows,
}

/// What the game's thread and the simulation's share of a vehicle that is
/// driven over a network.
#[derive(Debug, Default)]
pub(crate) struct Course {
    side: Side,
    pub ahead: Ahead,
    pub follow: Follow,
    /// The server's word on the last step.
    pub answer: Option<Answer>,
    /// [`Kept::resets`](crate::component::Kept::resets) here.
    pub resets: u8,
}

impl Course {
    pub fn side(&self) -> Side {
        self.side
    }

    /// This machine is `side` from now on, of a player who was not there
    /// before.
    pub fn take(&mut self, side: Side) {
        self.side = side;
        (self.follow, self.answer) = (Follow::default(), None);
        // The numbers go on: what the server says of older ones is no news.
        self.ahead = Ahead {
            newest: self.ahead.newest,
            answered: self.ahead.newest,
            ..Ahead::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component::VehicleComponent;

    const STEP: f32 = 1.0 / 60.0;

    fn asks(throttle: f32) -> Asks {
        let held = VehicleComponent {
            throttle,
            ..VehicleComponent::default()
        };
        Asks::of(&held.wish(), 0)
    }

    fn stand(x: f64, z: f64) -> Stand {
        Stand {
            position: DVec3::new(x, 0.0, z),
            rotation: Quat::IDENTITY,
            linear: Vec3::ZERO,
            angular: Vec3::ZERO,
        }
    }

    /// A car on flat ground: it gains speed where it points, and turns.
    fn go(stand: &mut Stand, asks: Asks) {
        let throttle = asks.wish().throttle;
        stand.linear = stand.rotation * Vec3::NEG_Z * (stand.linear.length() + throttle * 0.1);
        stand.rotation = (Quat::from_rotation_y(0.01) * stand.rotation).normalize();
        stand.position += (stand.linear * STEP).as_dvec3();
    }

    #[test]
    fn what_is_sent_arrives() {
        let mut ahead = Ahead::default();
        assert!(ahead.to_bytes().is_empty());
        for step in 0..100 {
            let throttle = if step < 90 { 1.0 } else { step as f32 / 100.0 };
            ahead.play(asks(throttle), None, Drive::default());
        }
        let bytes = ahead.to_bytes();
        assert!(bytes.len() <= MAX_ASK);
        let read_ = read(&bytes);
        assert_eq!(read_.len(), MOST_SENT);
        assert_eq!(read_[0], (69, asks(1.0)));
        assert_eq!(read_.last(), Some(&(100, asks(0.99))));
        // Each another one: the newest that fit.
        for step in 0..100 {
            ahead.play(asks(step as f32 / 100.0), None, Drive::default());
        }
        let bytes = ahead.to_bytes();
        assert!(bytes.len() <= MAX_ASK && bytes.len() > MAX_ASK - 12);
        assert_eq!(read(&bytes).last(), Some(&(200, asks(0.99))));

        // What is not of this kind is nothing.
        assert!(read(&bytes[..bytes.len() - 1]).is_empty());
        assert!(read(&[1, 0]).is_empty());
        let many = [&[1, 0, 0, 0, 255][..], &asks(1.0).to_bytes()].concat();
        assert!(read(&many).is_empty());

        let answer = Answer {
            number: 7,
            stand: Some(Stand {
                linear: Vec3::X,
                angular: Vec3::NEG_Y,
                ..stand(1.0e7, -2.5)
            }),
            drive: Drive {
                gear: -1,
                mode: EngineMode::Running,
                speed: 90.0,
            },
        };
        assert_eq!(Answer::from_bytes(&answer.to_bytes()), Some(answer));
        let none = Answer {
            stand: None,
            drive: Drive::default(),
            ..answer
        };
        assert_eq!(Answer::from_bytes(&none.to_bytes()), Some(none));
        assert_eq!(Answer::from_bytes(&answer.to_bytes()[1..]), None);
        assert_eq!(Answer::from_bytes(&[255; Answer::BYTES]), None);
    }

    /// The server is 6 steps away, one datagram in four is lost and others are
    /// late. Something pushes the car there, and nobody told the player.
    #[test]
    fn both_machines_agree_after_a_push_and_losses() {
        let (mut ahead, mut follow) = (Ahead::default(), Follow::default());
        let (mut here, mut there) = (stand(0.0, 0.0), stand(0.0, 0.0));
        let (mut up, mut down) = (VecDeque::new(), VecDeque::new());
        let (mut furthest, mut longest) = (0.0_f32, 0.0_f32);
        for step in 0..900_u32 {
            let ask = asks(if (step / 50) % 2 == 0 { 0.5 } else { -0.5 });
            let before = here;
            if let Some(to) = ahead.correct(&here, STEP) {
                here = to;
            }
            let moved = (here.position - before.position).as_vec3().length();
            if step > 200 {
                longest = longest.max(moved);
            }
            ahead.play(ask, Some(here), Drive::default());
            go(&mut here, ask);
            up.push_back((step % 4 != 0).then(|| ahead.to_bytes()));
            // Two steps later every now and then.
            while up.len() > if step % 7 < 2 { 8 } else { 6 } {
                if let Some(bytes) = up.pop_front().flatten() {
                    follow.hear(&bytes);
                }
            }
            if step == 500 {
                there.position.x += 0.8;
                there.rotation = Quat::from_rotation_y(0.2) * there.rotation;
            }
            let mut answer = None;
            if let Some((number, asks)) = follow.play() {
                answer = number.map(|number| Answer {
                    number,
                    stand: Some(there),
                    drive: Drive::default(),
                });
                go(&mut there, asks);
            }
            down.push_back(answer.filter(|_| step % 4 != 1));
            if down.len() > 6
                && let Some(answer) = down.pop_front().flatten()
            {
                if let Some(kept) = ahead.kept.iter().find(|kept| kept.number == answer.number) {
                    let apart = kept.stand.unwrap().position - answer.stand.unwrap().position;
                    let settled = (300..500).contains(&step) || step > 600;
                    if settled {
                        furthest = furthest.max(apart.as_vec3().length());
                    }
                }
                ahead.hear(&answer);
            }
        }
        assert!(furthest < 0.02, "{furthest} m apart before the same ask");
        assert!(longest < 0.3, "it glides there: {longest} m in a step");
        assert!(ahead.kept.len() < 30, "{}", ahead.kept.len());
    }

    /// A car that stands on its springs on both machines, and swings on the
    /// player's. However far the server is, that swing dies away.
    #[test]
    fn a_swing_is_not_kept_up_by_answers_that_come_late() {
        // Swings a second, and what part of them the dampers take.
        for (swings, damping) in [(1.0, 0.2), (1.5, 0.2), (2.0, 0.3), (3.0, 1.0)] {
            for steps_away in [3, 6, 12, 20, 30, 45] {
                let mut ahead = Ahead::default();
                let mut here = stand(0.0, 0.0);
                here.position.y = 0.05;
                let mut last = 0.0_f64;
                for step in 1..=900_u32 {
                    if let Some(to) = ahead.correct(&here, STEP) {
                        here = to;
                    }
                    ahead.play(asks(0.0), Some(here), Drive::default());
                    let rate = swings * std::f32::consts::TAU;
                    let pull = -rate * rate * here.position.y as f32;
                    here.linear.y += (pull - 2.0 * damping * rate * here.linear.y) * STEP;
                    here.position.y += f64::from(here.linear.y * STEP);
                    if let Some(number) = step.checked_sub(steps_away).filter(|it| *it > 0) {
                        ahead.hear(&Answer {
                            number,
                            stand: Some(stand(0.0, 0.0)),
                            drive: Drive::default(),
                        });
                    }
                    if step > 800 {
                        last = last.max(here.position.y.abs());
                    }
                }
                assert!(
                    last < 0.02,
                    "{last} m at {swings} a second, {steps_away} steps away"
                );
            }
        }
    }

    #[test]
    fn what_is_far_off_is_put_right_at_once() {
        let mut ahead = Ahead::default();
        ahead.play(asks(0.0), Some(stand(0.0, 0.0)), Drive::default());
        ahead.play(asks(0.0), Some(stand(1.0, 0.0)), Drive::default());
        let answer = |number, stand| Answer {
            number,
            stand,
            drive: Drive::default(),
        };
        // It turned round there, so what came after it went the other way.
        let turned = Stand {
            rotation: Quat::from_rotation_y(std::f32::consts::PI),
            ..stand(10.0, 0.0)
        };
        ahead.hear(&answer(1, Some(turned)));
        let now = ahead.correct(&stand(2.0, 0.0), STEP).unwrap();
        assert!(now.position.distance(DVec3::X * 8.0) < 1.0e-5, "{now:?}");
        assert_eq!(ahead.correct(&now, STEP), None);
        // An older answer says nothing, and a small difference is none.
        ahead.hear(&answer(1, Some(stand(0.0, 0.0))));
        let kept = ahead.kept.back().unwrap().stand.unwrap();
        ahead.hear(&answer(
            2,
            Some(Stand {
                position: kept.position + DVec3::X * 0.001,
                ..kept
            }),
        ));
        assert_eq!(ahead.correct(&now, STEP), None);
        // One that answers for nothing yet.
        ahead.hear(&answer(3, None));
        assert!(ahead.goes());
        ahead.play(asks(0.0), None, Drive::default());
        ahead.hear(&answer(3, None));
        assert!(!ahead.goes(), "the server says it cannot be told");
    }

    #[test]
    fn a_gear_that_stays_wrong_is_the_servers() {
        let mut ahead = Ahead::default();
        let third = Drive {
            gear: 3,
            ..Drive::default()
        };
        for number in 1..=WRONG_GEARS + 1 {
            assert_eq!(ahead.take_drive(), None, "a shift may be under way");
            ahead.play(asks(0.0), Some(stand(0.0, 0.0)), Drive::default());
            ahead.hear(&Answer {
                number,
                stand: Some(stand(0.0, 0.0)),
                drive: third,
            });
        }
        assert_eq!(ahead.take_drive(), Some(third));
    }

    #[test]
    fn a_player_who_is_not_heard_does_not_drive_and_may_begin_anew() {
        let mut follow = Follow::default();
        assert_eq!(follow.play(), None);
        let mut ahead = Ahead::default();
        let say = |ahead: &mut Ahead, follow: &mut Follow| {
            ahead.play(asks(1.0), None, Drive::default());
            follow.hear(&ahead.to_bytes());
        };
        for number in 1..=50 {
            say(&mut ahead, &mut follow);
            assert_eq!(follow.play(), Some((Some(number), asks(1.0))));
        }
        let silent = (0..PATIENCE).map(|_| follow.play());
        let silent: Vec<_> = silent.collect();
        assert_eq!(silent[2], Some((Some(53), asks(1.0))), "it is a guess");
        assert_eq!(silent[3], Some((None, asks(1.0))));
        assert_eq!((follow.play(), follow.playing()), (None, None));
        // They count from 1 again, as after a new start of their game.
        let mut ahead = Ahead::default();
        say(&mut ahead, &mut follow);
        assert_eq!(follow.play(), Some((Some(1), asks(1.0))));
    }

    #[test]
    fn nobody_plays_more_than_an_ask_a_step_or_waits_for_long() {
        let mut follow = Follow::default();
        let mut ahead = Ahead::default();
        // Three times as many asks as there are steps.
        for step in 1..=200 {
            for _ in 0..3 {
                ahead.play(asks(1.0), None, Drive::default());
            }
            follow.hear(&ahead.to_bytes());
            assert!(follow.play().is_some());
            assert!(follow.waiting.len() <= TOO_MANY, "{step}");
        }
    }
}
