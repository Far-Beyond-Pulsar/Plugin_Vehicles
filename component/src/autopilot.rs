//! Which pedals get a vehicle to a point: the driving of an NPC, from numbers
//! alone.
//!
//! Places are in the vehicle's own axes seen from above, as `(right, ahead)`
//! metres.

use std::f64::consts::PI;

use glam::DVec2;

/// The angle to the point, radians, that takes all of the steering.
const FULL_LOCK: f64 = 0.6;
/// A point further round than this, radians, and nearer than
/// [`BACK_WITHIN`], is backed up to.
const BEHIND: f64 = 2.0;
const BACK_WITHIN: f64 = 12.0;
/// Metres per second backwards at most.
const BACK_SPEED: f64 = 2.5;
/// Metres per second squared it counts on slowing by.
const SLOWING: f64 = 2.5;
/// Metres per second it still goes in a bend and up to the end.
const CRAWL: f64 = 1.5;
/// Seconds of standing still before it tries the other way, how long it does,
/// and how often.
const STUCK: f32 = 3.0;
const BACK_OUT: f32 = 1.5;
const TRIES: u32 = 3;
/// Seconds without getting a metre nearer before it gives up: going round in
/// circles.
const NO_NEARER: f32 = 30.0;
/// A goal that moves this far, metres, is another one.
const MOVED: f64 = 2.0;

/// What is asked of it, and how it goes now.
#[derive(Clone, Copy, Debug)]
pub struct Sense {
    /// The point to head for.
    pub next: DVec2,
    /// From it to the point after; zero at the end.
    pub then: DVec2,
    /// Metres of the way left.
    pub left: f64,
    /// Where the way leads, in the world, seen from above.
    pub goal: DVec2,
    /// Metres per second, backwards below 0.
    pub forward_speed: f64,
    /// Metres per second to go at.
    pub speed: f64,
    /// How near the end counts as there, metres.
    pub arrive: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pedals {
    /// -1 to 1; below 0 backwards, as an automatic takes it.
    pub throttle: f32,
    pub brake: f32,
    pub steer: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drive {
    Go(Pedals),
    Arrived,
    Stuck,
}

/// What it keeps of one drive from frame to frame.
#[derive(Clone, Copy, Debug)]
pub struct Pilot {
    goal: DVec2,
    nearest: f64,
    since_nearer: f32,
    standing: f32,
    backing_out: f32,
    tries: u32,
}

impl Default for Pilot {
    fn default() -> Self {
        Self {
            goal: DVec2::NAN,
            nearest: f64::INFINITY,
            since_nearer: 0.0,
            standing: 0.0,
            backing_out: 0.0,
            tries: 0,
        }
    }
}

impl Pilot {
    /// A frame of `seconds`.
    pub fn drive(&mut self, sense: &Sense, seconds: f32) -> Drive {
        if !self.goal.is_finite() || self.goal.distance(sense.goal) > MOVED {
            *self = Self {
                goal: sense.goal,
                ..Self::default()
            };
        }
        if sense.left <= sense.arrive {
            return Drive::Arrived;
        }
        if sense.speed <= 0.0 {
            return Drive::Go(Pedals {
                brake: 1.0,
                ..Pedals::default()
            });
        }
        if sense.left < self.nearest - 1.0 {
            // Well on its way again.
            if sense.left < self.nearest - 5.0 {
                self.tries = 0;
            }
            (self.nearest, self.since_nearer) = (sense.left, 0.0);
        } else {
            self.since_nearer += seconds;
        }
        if sense.forward_speed.abs() < 0.5 {
            self.standing += seconds;
        } else {
            self.standing = 0.0;
        }
        if self.standing > STUCK && self.backing_out <= 0.0 {
            if self.tries >= TRIES {
                return Drive::Stuck;
            }
            self.tries += 1;
            (self.backing_out, self.standing) = (BACK_OUT, 0.0);
        }
        if self.since_nearer > NO_NEARER {
            return Drive::Stuck;
        }
        let mut pedals = pedals(sense);
        if self.backing_out > 0.0 {
            self.backing_out -= seconds;
            // The other way, turned the other way.
            let way = if heads_back(sense) { 1.0 } else { -1.0 };
            pedals = Pedals {
                throttle: 0.6 * way,
                brake: 0.0,
                steer: -pedals.steer,
            };
        }
        Drive::Go(pedals)
    }
}

fn heads_back(sense: &Sense) -> bool {
    let angle = sense.next.x.atan2(sense.next.y);
    angle.abs() > BEHIND && sense.next.length() < BACK_WITHIN
}

/// The pedals for this moment.
pub fn pedals(sense: &Sense) -> Pedals {
    let to = sense.next;
    let angle = to.x.atan2(to.y);
    let backwards = heads_back(sense);
    let steer = if backwards {
        to.x.atan2(-to.y) / FULL_LOCK
    } else {
        angle / FULL_LOCK
    };
    let crawl = CRAWL.min(sense.speed);
    let mut cruise = sense.speed;
    if backwards {
        cruise = cruise.min(BACK_SPEED);
    } else {
        // Slow while it points elsewhere, and before the bend ahead.
        let turned = (1.0 - angle.abs() * 1.2 / PI).max(0.0);
        cruise = cruise.min((sense.speed * turned).max(crawl));
        if sense.then.length() > 0.1 && to.length() > 0.1 {
            let bend = to.angle_to(sense.then).abs();
            let corner = (sense.speed * (1.0 - bend / PI).powi(2)).max(crawl);
            cruise = cruise.min((corner * corner + 2.0 * SLOWING * to.length()).sqrt());
        }
    }
    let rest = (sense.left - sense.arrive).max(0.0);
    cruise = cruise.min((2.0 * SLOWING * rest).sqrt().max(crawl));

    let way = if backwards { -1.0 } else { 1.0 };
    let along = sense.forward_speed * way;
    let over = along - cruise;
    let (throttle, brake) = if along < -0.8 {
        // Rolling the other way: an automatic brakes first.
        (0.5, 0.0)
    } else if over > 0.5 {
        (0.0, (over * 0.25).min(1.0))
    } else {
        ((0.15 - over * 0.3).clamp(0.0, 1.0), 0.0)
    };
    Pedals {
        throttle: (throttle * way) as f32,
        brake: brake as f32,
        steer: steer.clamp(-1.0, 1.0) as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sense(right: f64, ahead: f64) -> Sense {
        let next = DVec2::new(right, ahead);
        Sense {
            next,
            then: DVec2::ZERO,
            left: next.length(),
            goal: next,
            forward_speed: 0.0,
            speed: 10.0,
            arrive: 2.0,
        }
    }

    #[test]
    fn it_steers_to_the_side_of_the_point() {
        assert_eq!(pedals(&sense(0.0, 30.0)).steer, 0.0);
        assert!(pedals(&sense(10.0, 30.0)).steer > 0.0);
        assert!(pedals(&sense(-10.0, 30.0)).steer < 0.0);
        assert!(pedals(&sense(0.0, 30.0)).throttle > 0.0);
    }

    #[test]
    fn it_backs_up_to_a_point_close_behind_and_turns_to_one_far_behind() {
        let close = pedals(&sense(1.0, -6.0));
        assert!(close.throttle < 0.0 && close.steer > 0.0, "{close:?}");
        let far = pedals(&sense(1.0, -40.0));
        assert!(far.throttle > 0.0 && far.steer == 1.0, "{far:?}");
    }

    #[test]
    fn it_brakes_before_the_end() {
        let mut near = sense(0.0, 5.0);
        near.forward_speed = 10.0;
        assert!(pedals(&near).brake > 0.0);
    }

    #[test]
    fn it_arrives_and_a_vehicle_that_cannot_move_gives_up() {
        let mut pilot = Pilot::default();
        assert_eq!(pilot.drive(&sense(0.0, 1.0), 0.1), Drive::Arrived);
        let wall = sense(0.0, 30.0);
        let ended = (0..400).map(|_| pilot.drive(&wall, 0.1));
        let mut backed = false;
        let mut stuck = false;
        for drive in ended {
            match drive {
                Drive::Go(pedals) => backed |= pedals.throttle < 0.0,
                Drive::Stuck => stuck = true,
                Drive::Arrived => panic!("it is not there"),
            }
        }
        assert!(backed && stuck);
    }
}
