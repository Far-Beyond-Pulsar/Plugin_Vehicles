//! The drift and steering assists and the speed limiter, measured on the
//! bench.

use std::sync::Arc;

use glam::Vec3;
use vehicles_sim::bench::{Bench, Outcome, Test, Track, run};
use vehicles_sim::sample;
use vehicles_sim::{Controls, Selector, Step, SurfaceIndex, VehicleSpec};

fn rear_driven() -> VehicleSpec {
    let mut spec = sample::hatchback();
    spec.axles[0].drive_share = 0.0;
    spec.axles[1].drive_share = 1.0;
    spec
}

fn drift(mut spec: VehicleSpec, strength: f32) -> (f32, f32, bool) {
    spec.assists.drift = strength;
    let run = run(Arc::new(spec), Test::Drift, SurfaceIndex::DEFAULT).unwrap();
    let Outcome::Drift { angle, held, spun } = run.outcome else {
        panic!("{:?}", run.outcome)
    };
    (angle.to_degrees(), held, spun)
}

#[test]
fn the_drift_assist_holds_the_slide_longer_without_spinning() {
    for (name, spec) in [("front", sample::hatchback()), ("rear", rear_driven())] {
        let off = drift(spec.clone(), 0.0);
        let half = drift(spec.clone(), 0.5);
        let on = drift(spec, 1.0);
        println!("{name}: off {off:?} half {half:?} on {on:?}");
        assert!(!on.2, "{name}: it spun with the assist: {on:?}");
        assert!(on.1 > off.1 + 0.3 || off.2, "{name}: {off:?} {on:?}");
        assert!(on.0 > 15.0 && on.0 < 75.0, "{name}: {on:?}");
        if name == "rear" {
            assert!(half.1 > 3.0 && on.1 > 3.0, "{half:?} {on:?}");
        }
    }
}

/// Full lock at speed: the sideways force and the slide of the front tires,
/// and how far the body leans.
fn full_lock(spec: VehicleSpec, speed: f32) -> (f32, f32, bool) {
    let spec = Arc::new(spec);
    let mut bench = Bench::new(spec.clone(), Track::LEVEL).unwrap();
    let step = Step::default();
    let held = Controls {
        brake: 1.0,
        ..Controls::default()
    };
    for _ in 0..60 {
        bench.step(&held, &step);
    }
    bench.linear = Vec3::NEG_Z * speed;
    let rolling = vehicles_sim::VehicleState::rolling(&spec, speed);
    assert!(bench.vehicle().restore(&rolling));
    let controls = Controls {
        steer: 1.0,
        engine_on: true,
        selector: Selector::Neutral,
        ..Controls::default()
    };
    let (mut front, mut lean, mut over) = (0.0f32, 0.0f32, false);
    for _ in 0..180 {
        let output = bench.step(&controls, &step);
        let slide = output.readouts[0].slip_angle.abs();
        front = front.max(slide);
        let up = bench.rotation * Vec3::Y;
        lean = lean.max(up.y.clamp(-1.0, 1.0).acos());
        over |= up.y < 0.25;
    }
    (front.to_degrees(), lean.to_degrees(), over)
}

#[test]
fn the_steering_assist_keeps_the_front_tires_from_being_overturned() {
    let off = full_lock(sample::hatchback(), 30.0);
    let mut spec = sample::hatchback();
    spec.assists.grip_steering = 1.0;
    let on = full_lock(spec, 30.0);
    println!("off {off:?} on {on:?}");
    assert!(on.0 < off.0 - 1.0, "{off:?} {on:?}");
    assert!(on.0 < 9.0, "{on:?}");
}

#[test]
fn the_steering_assist_keeps_a_tall_vehicle_on_its_wheels() {
    // As tall for its track as a bus.
    let mut spec = sample::hatchback();
    spec.body.center_of_mass.y = 1.6;
    spec.body.inertia.z = 1400.0;
    spec.axles[0].anti_roll = 40_000.0;
    let off = full_lock(spec.clone(), 20.0);
    spec.assists.grip_steering = 1.0;
    let on = full_lock(spec, 20.0);
    println!("off {off:?} on {on:?}");
    assert!(off.2, "it should tip without the assist: {off:?}");
    assert!(!on.2, "{on:?}");
}

#[test]
fn the_limiter_holds_the_road_speed() {
    let mut spec = sample::hatchback();
    spec.assists.speed_limit = 15.0;
    let mut bench = Bench::new(Arc::new(spec), Track::LEVEL).unwrap();
    let step = Step::default();
    let controls = Controls {
        throttle: 1.0,
        engine_on: true,
        selector: Selector::Drive,
        ..Controls::default()
    };
    let mut fastest = 0.0f32;
    for _ in 0..1200 {
        let speed = bench.step(&controls, &step).readout.speed;
        fastest = fastest.max(speed);
    }
    let end = bench.linear.length();
    assert!(fastest < 15.6, "{fastest}");
    assert!(end > 14.0, "{end}");
}

#[test]
fn the_drift_test_measures_the_steering_assist() {
    for spec in [sample::hatchback(), rear_driven()] {
        let off = drift(spec.clone(), 0.0);
        let mut helped = spec;
        helped.assists.grip_steering = 1.0;
        let on = drift(helped, 0.0);
        println!("grip steering: off {off:?} on {on:?}");
        assert!(on.0 < off.0 || (off.2 && !on.2), "{off:?} {on:?}");
    }
}
