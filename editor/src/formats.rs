//! The plugin's files for an assistant ([`AssetFormat`]): how each is laid
//! out, what is wrong with a text, and the editor that has it open.
//!
//! What a field is, is written here ([`Kind::FIELDS`]). Its default, its words
//! and what a value there must be come from `vehicles_assets`.
//!
//! Nothing is repaired: a value `repair` would change is a problem that stops
//! the write, and so is a file that cannot be used at all ([`Kind::stops`]).
//! Whatever else `vehicles_assets` finds is a warning: the editor saves such a
//! file, and the game drives it.

use std::path::Path;

use gpui::{App, Context};
use plugin_editor_api::{
    AssetEditor, AssetFormat, AssetProblem, CheckedAsset, EditsAsset, OpenAssetState, ProblemLevel,
};
use serde_json::{Map, Value, json};
use vehicles_assets::engine::{ClutchData, EngineKind, GearboxData, ShiftMode, SoundData};
use vehicles_assets::vehicle::{
    AssistData, AxleData, DifferentialData, DifferentialKind, PartData, PlaceData, SeatData,
    ShapeData, ShapeKind,
};
use vehicles_assets::wheel::{Contact, SurfaceData};
use vehicles_assets::{
    ENGINE_EXTENSION, EngineFile, Files, Finding, Overrides, Reference, Repair, Severity,
    VEHICLE_EXTENSION, VehicleFile, WHEEL_EXTENSION, WheelFile, resolve, validate_vehicle,
};

use crate::common::document::{Asset, Document, State};
use crate::common::project::Project;

/// Stands for any name in a map ([`Kind::whole`], [`Kind::FIELDS`]).
const ANY: &str = "<name>";

/// A field of a file, for a reader that has never seen one.
pub(crate) struct Field {
    /// As findings name it, with `[]` for every item of a list.
    at: &'static str,
    about: &'static str,
    /// The words it can hold; empty: it is no word.
    words: &'static [&'static str],
    /// It may be left out, and then has no value.
    optional: bool,
    /// The file is not read without it.
    required: bool,
}

const fn field(at: &'static str, about: &'static str) -> Field {
    Field {
        at,
        about,
        words: &[],
        optional: false,
        required: false,
    }
}

const fn optional(at: &'static str, about: &'static str) -> Field {
    Field {
        optional: true,
        ..field(at, about)
    }
}

const fn word(at: &'static str, about: &'static str, words: &'static [&'static str]) -> Field {
    Field {
        words,
        ..field(at, about)
    }
}

/// One of the three files.
pub(crate) trait Kind: Asset {
    const EXTENSION: &'static str;
    const TITLE: &'static str;
    const SUMMARY: &'static str;
    const FIELDS: &'static [Field];

    /// One that has every field and one item in every list, with the usual
    /// values where there are any.
    fn whole() -> Self;
    /// A small one that works.
    fn example() -> Self;
    fn repairs(&self) -> Vec<Repair>;
    /// What is wrong with it, judged with the files it names.
    fn findings_with(&self, _files: &dyn Files) -> Vec<Finding> {
        self.findings()
    }
    /// Whether the error `finding`, about no value that repair would change,
    /// leaves a file that cannot be used.
    fn stops(&self, _finding: &Finding, _files: &dyn Files) -> bool {
        false
    }
}

const VERSION: Field = Field {
    required: true,
    ..field("version", "The version of the format.")
};
const ID: Field = field(
    "id",
    "The file's own id, a UUID, by which other files name it. Keep it when you change a file; give a new file a new one.",
);

impl Kind for EngineFile {
    const EXTENSION: &'static str = ENGINE_EXTENSION;
    const TITLE: &'static str = "Vehicle engine";
    const SUMMARY: &'static str = "An engine or electric motor with its torque curve, clutch, gearbox and sound; a .vehicle names it.";
    const FIELDS: &'static [Field] = &[
        VERSION,
        ID,
        word("kind", "What drives it.", EngineKind::WORDS),
        field("torque", "Torque at full throttle: [rpm, N·m] points."),
        field(
            "drag",
            "Braking with the throttle closed (a motor's regeneration): [N·m, N·m per rpm].",
        ),
        field("inertia", "kg·m², the flywheel included."),
        field("idle", "rpm. A motor has none."),
        field("red_line", "No fuel past this, rpm."),
        field(
            "stall",
            "It stops running below this, rpm; set it below `idle`. A motor never stalls.",
        ),
        optional("clutch", "Left out: the usual clutch. A motor has none."),
        field(
            "clutch.torque",
            "The most it passes on, N·m; set it above the engine's peak.",
        ),
        field("clutch.engage_time", "Seconds."),
        word("gearbox.mode", "Who changes gear.", ShiftMode::WORDS),
        field(
            "gearbox.ratios",
            "Forward gears, first gear (the largest) first.",
        ),
        field("gearbox.reverse", "Reverse gears, as positive numbers."),
        field(
            "gearbox.efficiency",
            "Share of the torque that reaches the wheels.",
        ),
        field(
            "gearbox.shift_time",
            "Seconds a shift interrupts the drive.",
        ),
        field(
            "gearbox.hold_time",
            "Seconds an automatic box stays in a gear at least.",
        ),
        field(
            "gearbox.eco_rpm",
            "Where an automatic box shifts up with the throttle barely open, rpm.",
        ),
        field(
            "gearbox.power_rpm",
            "Where it shifts up at full throttle, rpm; set it below `red_line`.",
        ),
        optional(
            "gearbox.shift_asset",
            "The sound of a gear going in: a project path or an asset id. Left out: silent.",
        ),
        optional("sound", "One looping recording. Left out: silent."),
        field(
            "sound.sound_asset",
            "The recording: a project path or an asset id.",
        ),
        field("sound.rpm", "The engine speed it was recorded at."),
        field(
            "sound.volume",
            "[throttle from 0 to 1, loudness from 0 to 1] points.",
        ),
    ];

    fn whole() -> Self {
        Self {
            clutch: Some(ClutchData::default()),
            gearbox: GearboxData {
                shift_asset: "shift.wav".into(),
                ..GearboxData::default()
            },
            sound: Some(SoundData::default()),
            ..Self::default()
        }
    }

    fn example() -> Self {
        Self {
            clutch: Some(ClutchData::default()),
            ..Self::default()
        }
    }

    fn repairs(&self) -> Vec<Repair> {
        self.clone().repair()
    }
}

impl Kind for WheelFile {
    const EXTENSION: &'static str = WHEEL_EXTENSION;
    const TITLE: &'static str = "Vehicle wheel";
    const SUMMARY: &'static str =
        "A wheel's size, its tire and how it grips each surface; the axles of a .vehicle name it.";
    const FIELDS: &'static [Field] = &[
        VERSION,
        ID,
        field("radius", "Of the tire's outside, m."),
        field("width", "m."),
        field("mass", "kg, tire and disc included."),
        field("inertia", "About the axle, kg·m². 0: from mass and radius."),
        word(
            "contact",
            "How the ground under it is found.",
            Contact::WORDS,
        ),
        field(
            "tire.grip",
            "Peak force over load: [drive and brake, cornering]. Around 1 on a road.",
        ),
        field("tire.peak_slip", "Slip at the forward peak; 0.1 is 10 %."),
        field(
            "tire.peak_angle",
            "Slip angle at the sideways peak, degrees.",
        ),
        field("tire.slide", "Share of the peak a sliding tire keeps."),
        field(
            "tire.load_sensitivity",
            "Share of grip lost at twice the rated load.",
        ),
        field("tire.reference_load", "The rated load, N."),
        field("tire.relaxation", "Relaxation length, m."),
        field(
            "tire.rolling_resistance",
            "Force against rolling, as a share of the load.",
        ),
        field(
            "tire.skid_asset",
            "The sound of a tire that starts to slide: a project path or an asset id. Empty: silent.",
        ),
        field(
            "surfaces",
            "An object by the `surface` name of a physics material. A surface that is not in it counts as `default`; without `default` it grips fully.",
        ),
        field("surfaces.<name>.grip", "Multiplies the tire's grip."),
        field(
            "surfaces.<name>.rolling",
            "Multiplies its rolling resistance.",
        ),
        field(
            "surfaces.<name>.drag",
            "Force against the way over the ground, N per m/s.",
        ),
        optional(
            "mesh",
            "What it looks like: a reference, { \"id\": asset id, \"hint\": project path }.",
        ),
    ];

    fn whole() -> Self {
        Self {
            surfaces: [(ANY.to_owned(), SurfaceData::default())].into(),
            mesh: Some(Reference::new("id", "hint")),
            ..Self::default()
        }
    }

    fn example() -> Self {
        let ice = SurfaceData {
            grip: 0.12,
            ..SurfaceData::default()
        };
        let surfaces = [("default", SurfaceData::default()), ("ice", ice)];
        Self {
            surfaces: surfaces.map(|(name, on)| (name.to_owned(), on)).into(),
            ..Self::default()
        }
    }

    fn repairs(&self) -> Vec<Repair> {
        self.clone().repair()
    }

    /// The editor's undo cannot tell a surface without a name from its parent.
    fn stops(&self, finding: &Finding, _: &dyn Files) -> bool {
        finding.at == "surfaces" && self.surfaces.contains_key("")
    }
}

impl Kind for VehicleFile {
    const EXTENSION: &'static str = VEHICLE_EXTENSION;
    const TITLE: &'static str = "Vehicle";
    const SUMMARY: &'static str = "A car, truck or trailer: mass, collision shapes, axles with their springs and wheels, steering, brakes, air and seats, and the engine it names.";
    const FIELDS: &'static [Field] = &[
        VERSION,
        ID,
        field("mass", "kg, wheels included."),
        field(
            "center_of_mass",
            "A place. Keep it between the wheels; on a single axle only left and right count, as a drawbar carries the rest.",
        ),
        field("inertia", "About x, y and z, kg·m². 0: from the shapes."),
        optional("mesh", "The body's mesh: a reference."),
        field(
            "shapes",
            "What the body collides with. They must stay above the bottom of the tires.",
        ),
        word("shapes[].kind", "", ShapeKind::WORDS),
        field("shapes[].center", "A place."),
        optional("shapes[].rotation", "Degrees about x, then y, then z."),
        optional("shapes[].size", "A box's full sides, m."),
        optional("shapes[].radius", "A sphere's or a capsule's, m."),
        optional("shapes[].height", "A capsule's straight part, along y, m."),
        field("layer", "The body's collision layer."),
        optional(
            "engine",
            "The .vengine: a reference. Left out or null: a trailer.",
        ),
        field(
            "final_drive",
            "Ratio between the gearbox and the driven wheels; larger pulls harder and tops out sooner.",
        ),
        field("axles", "In any order, two wheels each as a rule."),
        field("axles[].name", ""),
        field(
            "axles[].wheel",
            "The .vwheel every place on this axle carries: a reference.",
        ),
        field(
            "axles[].steer",
            "Share of the steering angle; negative steers the other way.",
        ),
        field("axles[].driven", "Whether the engine turns it."),
        field(
            "axles[].brake",
            "Share of `brakes.max_torque`. Those of all axles add up to 1.",
        ),
        field("axles[].handbrake", "Share of `brakes.handbrake_torque`."),
        field(
            "axles[].suspension.frequency",
            "Ride frequency, Hz. Around 1.5 for a car; more is stiffer.",
        ),
        field(
            "axles[].suspension.damping",
            "[bump, rebound], as a share of critical damping.",
        ),
        field(
            "axles[].suspension.travel.bump",
            "Room up from the resting place, m.",
        ),
        field(
            "axles[].suspension.travel.droop",
            "Room down from the resting place, m.",
        ),
        field(
            "axles[].suspension.anti_roll",
            "N per metre of difference across the axle. More at one end makes that end let go sooner.",
        ),
        word(
            "axles[].differential.kind",
            "What couples the two sides of the axle.",
            DifferentialKind::WORDS,
        ),
        field(
            "axles[].differential.preload",
            "A limited slip's limit without drive, N·m.",
        ),
        field(
            "axles[].differential.power",
            "Share of the driving torque added to that limit.",
        ),
        field(
            "axles[].differential.coast",
            "Share of the braking torque added to that limit.",
        ),
        optional(
            "axles[].differential.split",
            "Not used on an axle; see `center_differential.split`.",
        ),
        field("axles[].wheels", "The places of its wheels."),
        field(
            "axles[].wheels[].name",
            "What scripts and messages call it, such as FL. No two are the same.",
        ),
        field(
            "axles[].wheels[].mount",
            "The wheel's centre at rest: a place.",
        ),
        optional(
            "axles[].wheels[].part",
            "What moves with it. Left out: the child object `Wheel_<name>`.",
        ),
        optional("axles[].wheels[].part.object", "A child object's name."),
        optional(
            "axles[].wheels[].part.bone",
            "A bone of the body's skeletal mesh.",
        ),
        word(
            "center_differential.kind",
            "What couples the driven axles; `none` counts as `open`.",
            DifferentialKind::WORDS,
        ),
        field(
            "center_differential.preload",
            "A limited slip's limit without drive, N·m.",
        ),
        field(
            "center_differential.power",
            "Share of the driving torque added to that limit.",
        ),
        field(
            "center_differential.coast",
            "Share of the braking torque added to that limit.",
        ),
        optional(
            "center_differential.split",
            "The frontmost driven axle's share of the torque. Left out or 0: all driven axles alike.",
        ),
        field(
            "steering.max_angle",
            "The largest wheel angle over the speed: [m/s, degrees] points.",
        ),
        field("steering.rate", "Degrees per second."),
        field(
            "steering.ackermann",
            "0: both wheels the same angle, 1: each on its own circle.",
        ),
        field(
            "steering.counter_steer",
            "How much the steering helps against a slide.",
        ),
        field("brakes.max_torque", "All wheels at full pedal, N·m."),
        field(
            "brakes.handbrake_torque",
            "All wheels at full handbrake, N·m.",
        ),
        field("brakes.abs", "Lets go of a wheel that locks."),
        field("brakes.traction_control", ""),
        field("brakes.auto_hold", ""),
        optional("assists.drift", "Helps to start and hold a slide. 0: off."),
        optional(
            "assists.grip_steering",
            "Keeps the steering to what the tires hold. 0: off.",
        ),
        optional("assists.speed_limit", "km/h. 0: none."),
        field("aero.drag_area", "Drag coefficient times frontal area, m²."),
        field(
            "aero.lift_area",
            "Downforce coefficient times area at the [front, rear] axle, m²; negative lifts.",
        ),
        field("aero.center", "Where the drag acts: a place."),
        field("seats", ""),
        field("seats[].name", ""),
        field("seats[].at", "A place."),
        field(
            "seats[].exit",
            "Where whoever sat there stands after getting out: a place.",
        ),
        optional(
            "impact_asset",
            "The sound of the body hitting something: a project path or an asset id. Left out: silent.",
        ),
    ];

    fn whole() -> Self {
        let named = || Reference::new("id", "hint");
        let differential = || DifferentialData {
            split: 0.5,
            ..DifferentialData::default()
        };
        Self {
            mesh: Some(named()),
            shapes: vec![ShapeData {
                rotation: Some([0.0; 3]),
                size: Some([1.0; 3]),
                radius: Some(0.5),
                height: Some(1.0),
                ..ShapeData::default()
            }],
            engine: Some(named()),
            axles: vec![AxleData {
                wheel: named(),
                differential: differential(),
                wheels: vec![PlaceData {
                    part: Some(PartData {
                        object: Some("object".into()),
                        bone: Some("bone".into()),
                        ..PartData::default()
                    }),
                    ..PlaceData::default()
                }],
                ..AxleData::default()
            }],
            center_differential: differential(),
            assists: AssistData {
                drift: 0.5,
                ..AssistData::default()
            },
            seats: vec![SeatData::default()],
            impact_asset: "impact.wav".into(),
            ..Self::default()
        }
    }

    fn example() -> Self {
        crate::vehicle::new_file()
    }

    fn repairs(&self) -> Vec<Repair> {
        self.clone().repair()
    }

    fn findings_with(&self, files: &dyn Files) -> Vec<Finding> {
        validate_vehicle(self, files)
    }

    /// The game cannot make a vehicle of it, for the reason the finding gives.
    fn stops(&self, finding: &Finding, files: &dyn Files) -> bool {
        resolve(self, files, &Overrides::default())
            .is_err_and(|error| error.to_string() == finding.what)
    }
}

/// The three file types. The root crate, `origin`, registers them.
pub fn formats(origin: &'static str) -> [AssetFormat; 3] {
    [
        format::<VehicleFile>(origin),
        format::<EngineFile>(origin),
        format::<WheelFile>(origin),
    ]
}

fn format<K: Kind>(origin: &'static str) -> AssetFormat {
    AssetFormat {
        origin,
        extension: K::EXTENSION,
        title: K::TITLE,
        summary: K::SUMMARY,
        describe: describe::<K>,
        check: |at, text| checked::<K>(&Project::read(&at.project), &at.relative, text),
        editor: Some(AssetEditor::of::<Document<K>>()),
    }
}

/// The JSON pointer of a field's `at` in [`Kind::whole`].
fn pointer(at: &str) -> String {
    format!("/{}", at.replace("[]", ".0").replace('.', "/"))
}

fn has_fields(value: &Value) -> bool {
    match value {
        Value::Object(_) => true,
        Value::Array(items) => items.iter().any(has_fields),
        _ => false,
    }
}

/// The pointers of the numbers in `value`, itself or in its lists.
fn numbers(value: &Value, at: String) -> Vec<String> {
    match value {
        Value::Number(_) => vec![at],
        Value::Array(items) => {
            let items = items.iter().enumerate();
            items
                .flat_map(|(i, item)| numbers(item, format!("{at}/{i}")))
                .collect()
        }
        _ => Vec::new(),
    }
}

/// What a value at `at` must be: what repair says of one that is far too small
/// or far too large.
fn must_be<K: Kind>(whole: &Value, at: &str) -> Vec<&'static str> {
    let at = pointer(at);
    let mut found = Vec::new();
    for place in whole
        .pointer(&at)
        .map(|value| numbers(value, at.clone()))
        .unwrap_or_default()
    {
        for wrong in [-1.0e15, 1.0e15] {
            let mut file = whole.clone();
            if let Some(number) = file.pointer_mut(&place) {
                *number = json!(wrong);
            }
            // The version is no such number.
            let Ok(file) = serde_json::from_value::<K>(file) else {
                continue;
            };
            for needs in file.repairs().into_iter().map(|repair| repair.needs) {
                if needs != "a number" && !found.contains(&needs) {
                    found.push(needs);
                }
            }
        }
    }
    found
}

fn describe<K: Kind>() -> String {
    let whole = serde_json::to_value(K::whole()).unwrap_or_default();
    let mut file = Map::new();
    for field in K::FIELDS {
        let mut said = Map::new();
        if !field.about.is_empty() {
            said.insert("about".into(), json!(field.about));
        }
        let usual = whole.pointer(&pointer(field.at));
        if field.required {
            said.insert("required".into(), json!(true));
        } else if field.optional {
            said.insert("optional".into(), json!(true));
        } else if let Some(usual) = usual.filter(|value| !has_fields(value)) {
            said.insert("default".into(), usual.clone());
        }
        if !field.words.is_empty() {
            said.insert("choices".into(), json!(field.words));
        }
        let needs = must_be::<K>(&whole, field.at);
        if !needs.is_empty() {
            said.insert("must_be".into(), json!(needs));
        }
        file.insert(field.at.into(), said.into());
    }
    let example: Value = serde_json::from_str(&K::example().save()).unwrap_or_default();
    json!({
        "file": file,
        "example": example,
        "notes": [
            "Paths in `file` and in problems read `axles[0].wheels[1].mount`; `[]` is every item of a list.",
            "A field with a default can be left out.",
            "A place is [x, y, z] in metres from the object's origin: +y up, -z ahead, +x right.",
            "A reference is { \"id\": the id in the file it names, \"hint\": that file's project path }. The id finds it, else the hint.",
            "Write the wheels before the vehicle that names them: a vehicle without its wheels does not work and is refused.",
            "Values are never repaired in a file. One that cannot be used is an error that names what `repair` would put there, which is what the game drives with until the file is corrected.",
            "A field this build does not know is kept, and a warning names it.",
            "`vehicle_bench` drives tests with a file, or with a text before it is written.",
        ],
    })
    .to_string()
}

/// The fields of `file` that `whole` does not have.
fn unknown(file: &Value, whole: &Value, at: &str, found: &mut Vec<String>) {
    match (file, whole) {
        (Value::Object(file), Value::Object(whole)) => {
            for (name, value) in file {
                let at = if at.is_empty() {
                    name.clone()
                } else {
                    format!("{at}.{name}")
                };
                match whole.get(ANY).or_else(|| whole.get(name)) {
                    Some(known) => unknown(value, known, &at, found),
                    None => found.push(at),
                }
            }
        }
        (Value::Array(items), Value::Array(whole)) => {
            for (i, item) in items.iter().enumerate() {
                if let Some(known) = whole.first() {
                    unknown(item, known, &format!("{at}[{i}]"), found);
                }
            }
        }
        _ => {}
    }
}

/// What the file at `relative` would be with `text`, judged with the files the
/// project has, as the game does.
pub(crate) fn checked<K: Kind>(
    project: &Project,
    relative: &str,
    text: &str,
) -> Result<CheckedAsset, String> {
    let mut file = K::load(text).map_err(|error| error.to_string())?;
    let problem = |level, at: &str, message: String| AssetProblem {
        level,
        at: at.to_owned(),
        message,
    };
    // Of this file: a value in one it names does not stop it.
    let repairs = file.repairs();
    let findings = file.findings_with(project).into_iter();
    let mut problems: Vec<_> = findings
        .map(|finding| {
            let unusable = finding.severity == Severity::Error
                && (repairs.iter().any(|repair| repair.at == finding.at)
                    || file.stops(&finding, project));
            let level = if unusable {
                ProblemLevel::Error
            } else {
                ProblemLevel::Warning
            };
            let message = format!("{}; {}", finding.what, finding.fix);
            problem(level, &finding.at, message)
        })
        .collect();

    let (value, whole) = (
        serde_json::to_value(&file),
        serde_json::to_value(K::whole()),
    );
    let mut names = Vec::new();
    unknown(
        &value.unwrap_or_default(),
        &whole.unwrap_or_default(),
        "",
        &mut names,
    );
    problems.extend(names.iter().map(|at| {
        let message = "this build does not know this field; it is kept and does nothing";
        problem(ProblemLevel::Warning, at, message.into())
    }));

    let id = file.id().clone();
    if id.is_empty() {
        let message = "the file has no id, so others find it only by its path; give it a new UUID";
        problems.push(problem(ProblemLevel::Note, "id", message.into()));
    } else if let Some(other) = project.with_id(&id).filter(|other| *other != relative) {
        let message = format!(
            "{relative} and {other} have the same id, so a reference to it can find either; the one other files refer to must keep it, and the copy needs a new UUID"
        );
        problems.push(problem(ProblemLevel::Warning, "id", message));
    }
    problems.sort_by_key(|problem| problem.level);
    Ok(CheckedAsset {
        text: file.save(),
        problems,
    })
}

impl<A: Asset> EditsAsset for Document<A> {
    fn asset_path(&self) -> Option<&Path> {
        Some(self.path())
    }

    fn asset_state(&self, _: &App) -> OpenAssetState {
        match self.state() {
            State::Loading => OpenAssetState::Reading,
            State::Unreadable(why) | State::Newer(why) => OpenAssetState::Unreadable(why.clone()),
            State::Open => OpenAssetState::Ready {
                text: self.text(),
                saved: !self.is_dirty(),
                save_failed: self.save_error().map(str::to_owned),
            },
        }
    }

    fn replace_asset(&mut self, text: &str, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.is_open() || self.conflict() {
            return Err("its editor cannot save it now".into());
        }
        let mut new = A::load(text).map_err(|error| error.to_string())?;
        self.agree_on_id(&mut new);
        self.edit("Vehicles.File.Replace", "", cx, |file| *file = new);
        self.save(cx);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use vehicles_assets::Document as _;

    use super::*;
    use crate::common::project::{Example, with_examples};

    /// Every field of `whole`, as [`Kind::FIELDS`] names them.
    fn fields(value: &Value, at: &str, found: &mut Vec<String>) {
        match value {
            // A reference is one field.
            Value::Object(map) if !(map.len() == 2 && map.contains_key("hint")) => {
                for (name, value) in map {
                    let dot = if at.is_empty() { "" } else { "." };
                    fields(value, &format!("{at}{dot}{name}"), found);
                }
            }
            Value::Array(items) if items.first().is_some_and(Value::is_object) => {
                fields(&items[0], &format!("{at}[]"), found);
            }
            _ => found.push(at.to_owned()),
        }
    }

    /// In a project with the examples.
    fn check<K: Kind>(text: &str) -> CheckedAsset {
        check_at::<K>("mine", text)
    }

    fn check_at<K: Kind>(relative: &str, text: &str) -> CheckedAsset {
        let (_folder, project) = with_examples();
        checked::<K>(&project, relative, text).unwrap()
    }

    fn described<K: Kind>() -> Value {
        serde_json::from_str(&describe::<K>()).unwrap()
    }

    fn describes_itself<K: Kind>() {
        let whole = serde_json::to_value(K::whole()).unwrap();
        assert_eq!(K::whole().repairs(), [], "{}", K::TITLE);
        let mut there = Vec::new();
        fields(&whole, "", &mut there);
        for at in there {
            assert!(
                K::FIELDS.iter().any(|f| f.at == at),
                "{at} is not described"
            );
        }
        for field in K::FIELDS {
            let found = whole.pointer(&pointer(field.at));
            assert!(found.is_some(), "{} is no field", field.at);
        }
        let example = described::<K>()["example"].to_string();
        let checked = check::<K>(&example);
        assert!(checked.works(), "{:?}", checked.problems);
        // Only that it has no id yet.
        let levels: Vec<_> = checked.problems.iter().map(|p| p.level).collect();
        assert_eq!(levels, [ProblemLevel::Note], "{:?}", checked.problems);
    }

    #[::core::prelude::v1::test]
    fn every_field_is_described_and_the_examples_pass() {
        describes_itself::<EngineFile>();
        describes_itself::<WheelFile>();
        describes_itself::<VehicleFile>();
    }

    #[::core::prelude::v1::test]
    fn ranges_words_and_defaults_are_the_codes_own() {
        let engine = &described::<EngineFile>()["file"];
        assert_eq!(engine["gearbox.mode"]["choices"], json!(ShiftMode::WORDS));
        assert_eq!(engine["idle"]["default"], 850.0);
        assert_eq!(engine["idle"]["must_be"], json!(["from 0 to the red line"]));
        assert_eq!(engine["clutch"]["optional"], true);
        let vehicle = &described::<VehicleFile>()["file"];
        let steer = &vehicle["axles[].steer"];
        assert_eq!(steer["must_be"], json!(["from -1 to 1"]));
        assert!(vehicle["axles"]["default"].is_null());
        let wheel = &described::<WheelFile>()["file"];
        let grip = &wheel["surfaces.<name>.grip"];
        assert_eq!(grip["must_be"], json!(["0 or more"]));
        for file in [engine, vehicle, wheel] {
            assert_eq!(file["version"]["required"], true);
            assert!(file["version"].get("default").is_none());
        }
    }

    #[::core::prelude::v1::test]
    fn shipped_files_have_no_problems() {
        fn problems<K: Kind>(path: &str) -> Vec<AssetProblem> {
            check_at::<K>(path, &Example.text(path).unwrap()).problems
        }
        let engine = problems::<EngineFile>("examples/engines/truck_diesel.vengine");
        assert_eq!(engine, []);
        assert_eq!(problems::<WheelFile>(WHEEL), []);
        let vehicle = problems::<VehicleFile>("examples/vehicles/hatchback.vehicle");
        assert_eq!(vehicle, []);
    }

    const WHEEL: &str = "examples/wheels/road16.vwheel";

    #[::core::prelude::v1::test]
    fn an_example_the_project_lacks_is_missing() {
        let mut vehicle = VehicleFile::example();
        for axle in &mut vehicle.axles {
            axle.wheel = Reference::new("", WHEEL);
        }
        let engine = "examples/engines/small_petrol.vengine";
        vehicle.engine = Some(Reference::new("", engine));
        let text = vehicle.save();
        let there = check::<VehicleFile>(&text);
        assert!(there.works(), "{:?}", there.problems);
        assert_eq!(level_at(&there, "engine"), None);

        let folder = tempfile::tempdir().unwrap();
        let check = || {
            let project = Project::read(folder.path());
            checked::<VehicleFile>(&project, "mine", &text).unwrap()
        };
        let at = "axles[0].wheel";
        assert_eq!(level_at(&check(), at), Some(ProblemLevel::Error));

        // Without its engine the game still makes it, and it rolls.
        let path = folder.path().join(WHEEL);
        engine_fs::virtual_fs::create_dir_all(path.parent().unwrap()).unwrap();
        let wheel = Example.text(WHEEL).unwrap();
        engine_fs::virtual_fs::write_file(&path, wheel.as_bytes()).unwrap();
        let rolls = check();
        assert!(rolls.works(), "{:?}", rolls.problems);
        assert_eq!(level_at(&rolls, "engine"), Some(ProblemLevel::Warning));
    }

    #[::core::prelude::v1::test]
    fn a_wrong_file_is_refused_with_the_reason() {
        let project = Project::default();
        let engine = |text: &str| checked::<EngineFile>(&project, "mine", text);
        let why = engine("{ \"version\": 1, \"torque\": 3 }").unwrap_err();
        assert!(why.contains("line 1"), "{why}");
        let why = engine("{ \"version\": 99 }").unwrap_err();
        assert!(why.contains("newer version"), "{why}");

        // Said, and not repaired.
        let broken = engine("{ \"version\": 1, \"id\": \"a\", \"inertia\": -1 }").unwrap();
        assert!(!broken.works());
        assert_eq!(broken.problems[0].at, "inertia");
        assert!(broken.problems[0].message.contains("repair uses 0.18"));
        let kept: Value = serde_json::from_str(&broken.text).unwrap();
        assert_eq!(kept["inertia"], -1);

        let mut lost = VehicleFile::example();
        lost.axles[0].wheel = Reference::new("", "gone.vwheel");
        let lost = check::<VehicleFile>(&lost.save());
        assert!(!lost.works());
        assert!(level_at(&lost, "axles[0].wheel") == Some(ProblemLevel::Error));

        let mut nameless = WheelFile::example();
        nameless.surfaces.insert(String::new(), Default::default());
        let nameless = check::<WheelFile>(&nameless.save());
        assert_eq!(level_at(&nameless, "surfaces"), Some(ProblemLevel::Error));
    }

    fn level_at(checked: &CheckedAsset, at: &str) -> Option<ProblemLevel> {
        let mut problems = checked.problems.iter();
        problems.find(|p| p.at == at).map(|p| p.level)
    }

    #[::core::prelude::v1::test]
    fn what_the_game_drives_is_a_warning() {
        let mut odd = VehicleFile::example();
        odd.center_of_mass[2] = 2.0;
        odd.axles[0].wheels[1].name = odd.axles[0].wheels[0].name.clone();
        let odd = check::<VehicleFile>(&odd.save());
        assert!(odd.works(), "{:?}", odd.problems);
        for at in ["center_of_mass", "axles[0].wheels[1].name"] {
            assert_eq!(level_at(&odd, at), Some(ProblemLevel::Warning), "{at}");
        }
    }

    #[::core::prelude::v1::test]
    fn only_a_named_files_own_values_do_not_stop_the_write() {
        // A surface can be called what a path into another file looks like.
        let mut wheel = WheelFile::example();
        let broken = SurfaceData {
            grip: -1.0,
            ..SurfaceData::default()
        };
        wheel.surfaces.insert("wet > dry".into(), broken);
        let text = wheel.save();
        let own = check::<WheelFile>(&text);
        let at = "surfaces.wet > dry.grip";
        assert_eq!(level_at(&own, at), Some(ProblemLevel::Error));

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("odd.vwheel");
        engine_fs::virtual_fs::write_file(&path, text.as_bytes()).unwrap();
        let mut vehicle = VehicleFile::example();
        for axle in &mut vehicle.axles {
            axle.wheel = Reference::new("", "odd.vwheel");
        }
        let project = Project::read(folder.path());
        let checked = checked::<VehicleFile>(&project, "mine", &vehicle.save()).unwrap();
        assert!(checked.works(), "{:?}", checked.problems);
        let at = format!("axles[0].wheel > {at}");
        assert_eq!(level_at(&checked, &at), Some(ProblemLevel::Warning));
    }

    #[::core::prelude::v1::test]
    fn a_shared_id_names_both_files_and_blames_neither() {
        let folder = tempfile::tempdir().unwrap();
        let mut wheel = WheelFile::example();
        wheel.id = "4b1c0f5e-1f0e-4a53-9a55-0f6a2f1b7c11".into();
        let text = wheel.save();
        // The copy comes first by name.
        for name in ["a copy.vwheel", "original.vwheel"] {
            let path = folder.path().join(name);
            engine_fs::virtual_fs::write_file(&path, text.as_bytes()).unwrap();
        }
        let project = Project::read(folder.path());
        let checked = checked::<WheelFile>(&project, "original.vwheel", &text).unwrap();
        let said = checked.problems.iter().find(|p| p.at == "id").unwrap();
        assert_eq!(said.level, ProblemLevel::Warning);
        for part in ["a copy.vwheel", "original.vwheel", "must keep it"] {
            assert!(said.message.contains(part), "{}", said.message);
        }
    }

    /// Puts a field no build knows into every object of `value`.
    fn mark(value: &mut Value, marked: &mut usize) {
        match value {
            Value::Object(map) => {
                map.values_mut().for_each(|value| mark(value, marked));
                // Everything in this one is a surface.
                if !map.contains_key(ANY) {
                    map.insert("from_the_future".into(), json!({ "kept": [1, null] }));
                    *marked += 1;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|value| mark(value, marked)),
            _ => {}
        }
    }

    fn keeps_what_it_does_not_know<K: Kind>() {
        let mut file: Value = serde_json::from_str(&K::whole().save()).unwrap();
        let mut marked = 0;
        mark(&mut file, &mut marked);
        let checked = check::<K>(&file.to_string());
        let kept: Value = serde_json::from_str(&checked.text).unwrap();
        assert_eq!(kept, file, "{}", K::TITLE);
        let named = |p: &&AssetProblem| p.at.ends_with("from_the_future");
        let named: Vec<_> = checked.problems.iter().filter(named).collect();
        assert_eq!(named.len(), marked, "{named:?}");
        assert!(named.iter().all(|p| p.level == ProblemLevel::Warning));
    }

    #[::core::prelude::v1::test]
    fn unknown_fields_are_kept_and_named_everywhere() {
        keeps_what_it_does_not_know::<EngineFile>();
        keeps_what_it_does_not_know::<WheelFile>();
        keeps_what_it_does_not_know::<VehicleFile>();
    }
}
