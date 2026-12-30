//! Vehicles to start a `.vehicle` from: the plugin's examples, and a trailer.
//!
//! A template names the plugin's own wheels and engines where the engine serves
//! them, by id and by path, so it drives at once. It has no id of its own: the
//! file it is put in keeps its id.

use vehicles_assets::vehicle::{AxleData, PlaceData, ShapeData, ShapeKind};
use vehicles_assets::{Document as _, Reference, VehicleFile};

use crate::common::project::PLUGIN_FOLDER;

/// Locale key and the shipped file; `None`: the trailer, made here.
const TEMPLATES: [(&str, Option<&str>); 6] = [
    (
        "Vehicles.Vehicle.Hatchback",
        Some(include_str!(
            "../../../examples_assets/examples/vehicles/hatchback.vehicle"
        )),
    ),
    (
        "Vehicles.Vehicle.SportsCar",
        Some(include_str!(
            "../../../examples_assets/examples/vehicles/sports_car.vehicle"
        )),
    ),
    (
        "Vehicles.Vehicle.Offroader",
        Some(include_str!(
            "../../../examples_assets/examples/vehicles/offroader.vehicle"
        )),
    ),
    (
        "Vehicles.Vehicle.Truck",
        Some(include_str!(
            "../../../examples_assets/examples/vehicles/six_wheel_truck.vehicle"
        )),
    ),
    (
        "Vehicles.Vehicle.Electric",
        Some(include_str!(
            "../../../examples_assets/examples/vehicles/electric_car.vehicle"
        )),
    ),
    ("Vehicles.Vehicle.Trailer", None),
];

/// The locale keys, in order.
pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    TEMPLATES.iter().map(|(name, _)| *name)
}

fn served(reference: &mut Reference) {
    if !reference.hint.is_empty() && !reference.hint.starts_with(PLUGIN_FOLDER) {
        reference.hint = format!("{PLUGIN_FOLDER}{}", reference.hint);
    }
}

fn shipped(text: &str) -> VehicleFile {
    let mut file = VehicleFile::load(text).unwrap_or_default();
    file.id.clear();
    file.engine.iter_mut().for_each(served);
    for axle in &mut file.axles {
        served(&mut axle.wheel);
    }
    file
}

/// One braked axle under a box, pulled by a joint the level makes.
fn trailer() -> VehicleFile {
    let car = shipped(TEMPLATES[0].1.unwrap_or_default());
    let wheel = car.axles.first().map(|axle| axle.wheel.clone());
    let place = |name: &str, x: f64| PlaceData {
        name: name.into(),
        mount: [x, 0.31, 0.0],
        ..PlaceData::default()
    };
    VehicleFile {
        mass: 500.0,
        center_of_mass: [0.0, 0.55, 0.0],
        shapes: vec![ShapeData {
            kind: ShapeKind::Box,
            center: [0.0, 0.7, 0.0],
            size: Some([1.4, 0.5, 2.0]),
            ..ShapeData::default()
        }],
        engine: None,
        axles: vec![AxleData {
            name: "axle".into(),
            wheel: wheel.unwrap_or_default(),
            brake: 0.3,
            wheels: vec![place("L", -0.78), place("R", 0.78)],
            ..AxleData::default()
        }],
        ..VehicleFile::default()
    }
}

/// Template `index`; past the end, the first.
pub(crate) fn make(index: usize) -> VehicleFile {
    let (_, text) = TEMPLATES.get(index).unwrap_or(&TEMPLATES[0]);
    text.map_or_else(trailer, shipped)
}

#[cfg(test)]
mod tests {
    use vehicles_assets::{Overrides, resolve};

    use super::{make, names};
    use crate::common::project::Example;

    #[::core::prelude::v1::test]
    fn every_template_can_be_simulated() {
        for (i, name) in names().enumerate() {
            let file = make(i);
            assert!(file.id.is_empty(), "{name}");
            assert_eq!(file.validate(), [], "{name}");
            let resolved = resolve(&file, &Example, &Overrides::default());
            let resolved = resolved.unwrap_or_else(|error| panic!("{name}: {error}"));
            assert!(resolved.missing.is_empty(), "{name}");
        }
    }
}
