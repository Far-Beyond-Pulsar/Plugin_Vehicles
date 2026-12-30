//! What a vehicle sounds like: its engine by speed and open throttle, its
//! skidding tires, the gear going in and what it lands on or hits, told to the
//! audio plugin's voices (`audio_api`). Only changes are told, and once in a
//! while everything that loops, so that a session of audio that began since
//! hears it too.

use std::sync::Arc;

use audio_api::{Told, Voice};
use pulsar_scenedb::Entity;
use vehicles_assets::resolved::{Cues, EngineSound};
use vehicles_sim::{Readout, WheelReadout};

use crate::events::{Happening, SKIDS_FROM, SKIDS_UNTIL};

const ENGINE: u32 = 0;
const SKID: u32 = 1;
const SHIFT: u32 = 2;
const IMPACT: u32 = 3;

/// An engine slower than this is not heard, and one below `FULL` fades in, rad/s.
const SILENT: f32 = 5.0;
const FULL: f32 = 30.0;
/// The tread speed at which a skid is as loud as it gets, m/s.
const LOUDEST_SKID: f32 = 9.0;
/// A spring pushed in faster than this landed hard, m/s.
const LANDS: f32 = 1.5;
/// The speed lost or gained at once that is a hit, m/s, and how fast, m/s².
const HITS: f32 = 2.5;
const AT_ONCE: f32 = 30.0;
/// What loops is told again this often, seconds.
const AGAIN: f32 = 1.0;
/// For how long after a reset a change of speed is not heard, seconds.
const CALM: f32 = 0.25;

/// What the last steps of a vehicle showed.
pub(crate) struct Now<'a> {
    pub readout: &'a Readout,
    pub wheels: &'a [WheelReadout],
    pub happened: &'a [Happening],
    /// The time they took.
    pub seconds: f32,
}

#[derive(Debug)]
struct Loop {
    sound: Arc<str>,
    volume: f32,
    pitch: f32,
}

/// What one vehicle is heard by.
#[derive(Debug, Default)]
pub(crate) struct Sounds {
    engine: Option<Loop>,
    skid: Option<Loop>,
    speed: Option<f32>,
    since: f32,
    /// Seconds in which a change of speed is no hit: the vehicle was just set upright.
    calm: f32,
}

impl Sounds {
    /// The steps of a vehicle with these sounds, on the component `on`, showed `now`.
    pub fn hear(
        &mut self,
        on: Entity,
        engine: Option<&EngineSound>,
        cues: &Cues,
        now: &Now<'_>,
        told: &mut Vec<Told>,
    ) {
        let readout = now.readout;
        let engine =
            engine.filter(|engine| readout.engine_speed > SILENT && engine.recorded_speed > 0.0);
        let engine = engine.map(|engine| {
            let loud = if engine.volume.0.is_empty() {
                1.0
            } else {
                engine.volume.at(readout.throttle)
            };
            let fade = (readout.engine_speed / FULL).min(1.0);
            let pitch = readout.engine_speed / engine.recorded_speed;
            (
                engine.sound.as_str(),
                loud.clamp(0.0, 1.0) * fade,
                pitch.clamp(0.25, 4.0),
            )
        });
        keep(&mut self.engine, voice(on, ENGINE), engine, told);

        let dragged = now.wheels.iter().filter(|wheel| wheel.on_ground);
        let dragged = dragged.fold(0.0f32, |most, wheel| most.max(wheel.skid_speed));
        let from = if self.skid.is_some() {
            SKIDS_UNTIL
        } else {
            SKIDS_FROM
        };
        let skid = (!cues.skid.is_empty() && dragged > from).then(|| {
            let loud = (dragged - SKIDS_UNTIL) / (LOUDEST_SKID - SKIDS_UNTIL);
            (cues.skid.as_str(), loud.clamp(0.1, 1.0), 1.0)
        });
        keep(&mut self.skid, voice(on, SKID), skid, told);

        let mut landed = 0.0f32;
        for happening in now.happened {
            match *happening {
                // Into neutral nothing goes in.
                Happening::GearChanged(gear) if gear != 0 => {
                    once(voice(on, SHIFT), &cues.shift, 1.0, told);
                }
                Happening::Landed(_, speed) if speed > LANDS => {
                    landed = landed.max((speed - 1.0) / 4.0);
                }
                _ => {}
            }
        }
        let changed = self.speed.replace(readout.speed);
        let changed = changed.map_or(0.0, |was| (readout.speed - was).abs());
        let calm = self.calm > 0.0;
        self.calm = (self.calm - now.seconds).max(0.0);
        if !calm && changed > HITS && changed > AT_ONCE * now.seconds {
            landed = landed.max(changed / 12.0);
        }
        if landed > 0.0 {
            once(voice(on, IMPACT), &cues.impact, landed.min(1.0), told);
        }
    }

    /// The vehicle is put somewhere else: it stops at once without having hit anything.
    pub fn reset(&mut self) {
        self.calm = CALM;
    }

    /// `seconds` of the game went by.
    pub fn again(&mut self, on: Entity, seconds: f32, told: &mut Vec<Told>) {
        self.since += seconds;
        if self.since < AGAIN {
            return;
        }
        self.since = 0.0;
        for (part, looping) in [(ENGINE, &self.engine), (SKID, &self.skid)] {
            if let Some(looping) = looping {
                told.push(say(voice(on, part), looping));
            }
        }
    }

    /// The vehicle drives no more.
    pub fn end(&mut self, on: Entity, told: &mut Vec<Told>) {
        keep(&mut self.engine, voice(on, ENGINE), None, told);
        keep(&mut self.skid, voice(on, SKID), None, told);
        self.speed = None;
    }
}

fn voice(on: Entity, part: u32) -> Voice {
    Voice { on, part }
}

fn say(voice: Voice, looping: &Loop) -> Told {
    Told::Loop {
        voice,
        sound: looping.sound.clone(),
        volume: looping.volume,
        pitch: looping.pitch,
    }
}

/// Bring a loop to `wanted` (sound, volume, pitch), telling what changed
/// enough to be heard.
fn keep(
    looping: &mut Option<Loop>,
    voice: Voice,
    wanted: Option<(&str, f32, f32)>,
    told: &mut Vec<Told>,
) {
    let Some((sound, volume, pitch)) = wanted else {
        if looping.take().is_some() {
            told.push(Told::Stop { voice });
        }
        return;
    };
    let same = looping.as_ref().is_some_and(|was| {
        *was.sound == *sound
            && (was.volume - volume).abs() < 0.01
            && (was.pitch - pitch).abs() < 0.005
    });
    if same {
        return;
    }
    // The name is kept, not made again for each change.
    let name = looping.take().filter(|was| *was.sound == *sound);
    let sound = name.map_or_else(|| Arc::from(sound), |was| was.sound);
    let now = Loop {
        sound,
        volume,
        pitch,
    };
    told.push(say(voice, &now));
    *looping = Some(now);
}

fn once(voice: Voice, sound: &str, volume: f32, told: &mut Vec<Told>) {
    if !sound.is_empty() {
        told.push(Told::Once {
            voice,
            sound: Arc::from(sound),
            volume,
            pitch: 1.0,
        });
    }
}

#[cfg(test)]
mod tests {
    use vehicles_sim::Curve;

    use super::*;

    fn sounds_of_a_car() -> (EngineSound, Cues) {
        let engine = EngineSound {
            sound: "engine.wav".to_owned(),
            recorded_speed: 300.0,
            volume: Curve(vec![[0.0, 0.5], [1.0, 1.0]]),
        };
        let cues = Cues {
            shift: "shift.wav".to_owned(),
            skid: "skid.wav".to_owned(),
            impact: "impact.wav".to_owned(),
        };
        (engine, cues)
    }

    fn told(sounds: &mut Sounds, readout: Readout, skid: f32, happened: &[Happening]) -> Vec<Told> {
        let wheels = [WheelReadout {
            on_ground: true,
            skid_speed: skid,
            ..WheelReadout::default()
        }];
        let now = Now {
            readout: &readout,
            wheels: &wheels,
            happened,
            seconds: 0.02,
        };
        let mut told = Vec::new();
        let (engine, cues) = sounds_of_a_car();
        sounds.hear(Entity::from_bits(1), Some(&engine), &cues, &now, &mut told);
        told
    }

    #[test]
    fn the_engine_is_higher_when_faster_and_is_told_only_what_changes() {
        let mut sounds = Sounds::default();
        let running = Readout {
            engine_speed: 450.0,
            throttle: 1.0,
            ..Readout::default()
        };
        let first = told(&mut sounds, running, 0.0, &[]);
        assert!(
            matches!(&first[..], [Told::Loop { volume, pitch, .. }] if *volume == 1.0 && *pitch == 1.5),
            "{first:?}"
        );
        assert_eq!(told(&mut sounds, running, 0.0, &[]), []);
        let off = told(&mut sounds, Readout::default(), 0.0, &[]);
        assert!(matches!(&off[..], [Told::Stop { .. }]), "{off:?}");
    }

    #[test]
    fn a_skid_starts_and_ends_and_cues_play_once() {
        let mut sounds = Sounds::default();
        let still = Readout::default();
        assert_eq!(told(&mut sounds, still, 1.5, &[]), [], "not yet a skid");
        assert_eq!(told(&mut sounds, still, 3.0, &[]).len(), 1);
        assert_eq!(
            told(&mut sounds, still, 1.5, &[]).len(),
            1,
            "quieter, still on"
        );
        let end = told(&mut sounds, still, 0.5, &[]);
        assert!(matches!(&end[..], [Told::Stop { .. }]), "{end:?}");
        let cues = told(
            &mut sounds,
            still,
            0.0,
            &[Happening::GearChanged(2), Happening::Landed(0, 4.0)],
        );
        assert_eq!(cues.len(), 2, "{cues:?}");
    }

    #[test]
    fn a_sudden_stop_is_a_hit() {
        let mut sounds = Sounds::default();
        let at = |speed| Readout {
            speed,
            ..Readout::default()
        };
        assert_eq!(told(&mut sounds, at(20.0), 0.0, &[]), []);
        assert_eq!(told(&mut sounds, at(19.8), 0.0, &[]), [], "braking");
        let hit = told(&mut sounds, at(5.0), 0.0, &[]);
        assert!(matches!(&hit[..], [Told::Once { .. }]), "{hit:?}");
    }
}
