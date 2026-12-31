//! The test bench as an MCP tool, `vehicle_bench`: what the strip under the
//! editors shows, in numbers. It makes the vehicle and drives it with the
//! bench's own [`Setup`], and writes nothing.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use plugin_editor_api::{CheckedAsset, DocumentId, FsContext, ProblemLevel};
use pulsar_mcp::{Annotations, McpToolRegistration, ToolResult};
use serde_json::{Map, Value, json};
use vehicles_assets::{
    ENGINE_EXTENSION, EngineFile, Files as _, VEHICLE_EXTENSION, VehicleFile, WHEEL_EXTENSION,
    WheelFile,
};
use vehicles_sim::bench::{Outcome, Test};

use crate::common::bench::{Drive, Part, Setup, TestCar};
use crate::common::project::Project;
use crate::common::words;
use crate::formats::checked;

/// How long the tests of one call may take, seconds: usually, and at most.
const LIMIT: f64 = 20.0;
const LONGEST: f64 = 60.0;

const DESCRIPTION: &str = "Drive a .vehicle, or a .vengine or .vwheel in a vehicle, through the test bench of the vehicle editors and return the numbers. Changes nothing. \
Pass `text` to try a change before you write it: every test is then driven with the saved file too, as `before`. The same input gives the same numbers. Unsaved changes in an open editor are not seen. \
Tests: `corner` (a 25 m circle, faster and faster): `grip_g` is the most it held, `front_to_rear_grip_use` above 1 means that the front lets go first (it runs wide) and below 1 the rear (it spins). \
`jump` (a ramp at 60 km/h): `past_bump_stop_mm` above 0 means that an axle bottomed out. \
`brake` (from 100 km/h): `distance_m` is null when it did not stop, `locked_share` is the share of the stop an axle's wheels stood still. \
`launch` (full throttle from rest): `seconds_to_100_kmh` is null when it never got there. \
`hill` (full throttle up a 35 % grade): `climbed_m` below 0 means that it rolled back. \
`drift` (a handbrake turn at 70 km/h, then holding the slide). \
Lists are by axle, front to back. `bad` marks a result hardly anyone wants. \
`problems` are what the check of the file finds; where a value cannot be used, the test is driven with the value `repair` uses, which the problem names. \
A vehicle whose wheel file is not in the project cannot be driven, and one whose engine is not there only rolls, as in the game.";

const SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "file": { "type": "string", "description": "Path of the .vehicle, .vengine or .vwheel to test: from the project's folder, or a full path inside it." },
    "text": { "type": "string", "description": "What the file would hold: tested instead of the saved file, and not written." },
    "test": { "type": "string", "enum": ["corner", "jump", "brake", "launch", "hill", "drift"], "description": "One test. Omit for all six." },
    "vehicle": { "type": "string", "description": "For an engine or a wheel: the path of the .vehicle to test it in, or `example` for the plugin's hatchback. One that does not name the file gets it in place of its own. Omit for the project's first vehicle that names it, else its first vehicle, else the hatchback." },
    "surface": { "type": "string", "description": "The surface it is driven on, by the name its wheels know it (default `default`). A name they do not know counts as `default`; the answer lists the names." },
    "seconds": { "type": "number", "description": "Time limit of the tests, 1 to 60 (default 20). Tests that did not end in time are listed as `unfinished`." }
  },
  "required": ["file"]
}"#;

/// The tool. The root crate, `origin`, registers it.
pub fn registration(origin: &'static str) -> McpToolRegistration {
    McpToolRegistration {
        origin,
        name: "vehicle_bench",
        title: "Test drive a vehicle",
        description: DESCRIPTION,
        input_schema: SCHEMA,
        annotations: Annotations::READ_ONLY,
        call: |arguments| match call(arguments) {
            Ok(answer) => ToolResult::json(&answer),
            Err(why) => ToolResult::error(why),
        },
    }
}

fn call(arguments: &str) -> Result<Value, String> {
    let started = Instant::now();
    let arguments: Value =
        serde_json::from_str(arguments).map_err(|e| format!("the arguments are not JSON: {e}"))?;
    let seconds = match &arguments["seconds"] {
        Value::Null => LIMIT,
        given => given.as_f64().ok_or("`seconds` must be a number")?,
    };
    let limit = Duration::from_secs_f64(seconds.clamp(1.0, LONGEST));
    let root = engine_state::get_project_path().ok_or("no project is open")?;
    drive(&PathBuf::from(root), &arguments, &mut || {
        started.elapsed() < limit
    })
}

/// The string argument `name`, if it is given.
fn text<'a>(arguments: &'a Value, name: &str) -> Result<Option<&'a str>, String> {
    match &arguments[name] {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text)),
        _ => Err(format!("`{name}` must be a string")),
    }
}

/// The full path `path` from the project's folder `root`; `None`: it is not in
/// there.
fn below(root: &Path, path: &Path) -> Option<PathBuf> {
    let (root, full) = (DocumentId::for_path(root), DocumentId::for_path(path));
    let folder = format!("{}/", root.as_str().trim_end_matches('/'));
    let rest = full.as_str().strip_prefix(&folder)?;
    // As it is spelled: an id has one case on Windows.
    let parts: Vec<_> = path.components().collect();
    let own = Path::new(rest).components().count();
    Some(parts[parts.len().checked_sub(own)?..].iter().collect())
}

/// `path`, from the project's folder or a full one, as the files of the project
/// at `root` name it; an error when it leaves the project.
fn inside(root: &Path, path: &str) -> Result<String, String> {
    let outside = || format!("{path} must be a path inside the project's folder");
    let given = Path::new(path);
    let from_root = if given.has_root() {
        below(root, given).ok_or_else(outside)?
    } else {
        PathBuf::from(path.replace('\\', "/"))
    };
    let mut parts = Vec::new();
    for part in from_root.components() {
        match part {
            Component::CurDir => {}
            // A colon names a drive, or a hidden stream of another file.
            Component::Normal(name) if !name.to_string_lossy().contains(':') => {
                parts.push(name.to_string_lossy());
            }
            _ => return Err(outside()),
        }
    }
    let inside = parts.join("/");
    // A plugin's folder is no place on disk, so no link leads out of it.
    let full = root.join(&inside);
    let allowed = engine_fs::virtual_fs::is_mounted(&full)
        || FsContext::unrestricted(root.to_path_buf()).is_allowed(&full);
    allowed.then_some(inside).ok_or_else(outside)
}

fn name(test: Test) -> &'static str {
    match test {
        Test::Corner => "corner",
        Test::Jump => "jump",
        Test::Brake => "brake",
        Test::Launch => "launch",
        Test::Hill => "hill",
        Test::Drift => "drift",
    }
}

/// What `arguments` ask of the project at `root`, for as long as `go_on` says
/// yes.
fn drive(root: &Path, arguments: &Value, go_on: &mut dyn FnMut() -> bool) -> Result<Value, String> {
    type Check = fn(&Project, &str, &str) -> Result<CheckedAsset, String>;
    let path = inside(root, text(arguments, "file")?.ok_or("`file` is required")?)?;
    let extension = Path::new(&path).extension().and_then(|e| e.to_str());
    let (part, check) = match extension.unwrap_or_default() {
        VEHICLE_EXTENSION => (Part::Vehicle, checked::<VehicleFile> as Check),
        ENGINE_EXTENSION => (Part::Engine, checked::<EngineFile> as Check),
        WHEEL_EXTENSION => (Part::Wheel, checked::<WheelFile> as Check),
        _ => return Err(format!("{path} is no .vehicle, .vengine or .vwheel")),
    };
    let car = match text(arguments, "vehicle")? {
        None => TestCar::Any,
        Some(_) if part == Part::Vehicle => {
            return Err("`vehicle` is for testing an engine or a wheel; leave it out".into());
        }
        Some("example") => TestCar::Example,
        Some(vehicle) => TestCar::File(inside(root, vehicle)?),
    };
    let tests = match text(arguments, "test")? {
        None => Test::ALL.to_vec(),
        Some(wanted) => {
            let found = Test::ALL.into_iter().find(|test| name(*test) == wanted);
            vec![found.ok_or_else(|| {
                let known = Test::ALL.map(name).join(", ");
                format!("no test is called {wanted}; there are {known}")
            })?]
        }
    };

    let project = Arc::new(Project::read(root));
    let saved = project.text(&path);
    let (now, before) = match text(arguments, "text")? {
        Some(text) => (text.to_owned(), saved),
        None => {
            let missing = || format!("{path} is not in the project, or cannot be read");
            (saved.ok_or_else(missing)?, None)
        }
    };
    let found = check(&project, &path, &now)?;
    let setup = Setup {
        project,
        part,
        path: path.clone(),
        car,
        surface: text(arguments, "surface")?.unwrap_or("default").into(),
        or_example: false,
    };
    let now = setup.spec(&now)?;
    let before = before.map(|text| setup.spec(&text));

    let (mut results, mut unfinished) = (Map::new(), Vec::new());
    for test in tests {
        let Some(driven) = setup.drive_while(&now, test, go_on)? else {
            unfinished.push(name(test));
            continue;
        };
        let mut result = json!({ "now": numbers(&driven) });
        if let Some(Ok(before)) = &before {
            let Some(driven) = setup.drive_while(before, test, go_on)? else {
                unfinished.push(name(test));
                continue;
            };
            result["before"] = numbers(&driven);
        }
        results.insert(name(test).into(), result);
    }
    if results.is_empty() {
        return Err(
            "no test ended within the time limit; ask for one test, or for more `seconds`".into(),
        );
    }

    let (spec, car) = &now;
    let surface = spec.surfaces.index(&setup.surface);
    let problems = found.problems.iter().map(|problem| {
        let level = match problem.level {
            ProblemLevel::Error => "error",
            ProblemLevel::Warning => "warning",
            ProblemLevel::Note => "note",
        };
        json!({ "level": level, "at": problem.at, "message": problem.message })
    });
    let mut answer = json!({
        "file": path,
        "vehicle": car,
        "has_engine": spec.drive.is_some(),
        "surface": spec.surfaces.name(surface),
        "surfaces": spec.surfaces.0,
        "tests": results,
        "unfinished": unfinished,
        "problems": problems.collect::<Vec<_>>(),
    });
    if let Some(Err(why)) = before {
        answer["before_cannot_be_driven"] = json!(why);
    }
    Ok(answer)
}

/// To a thousandth: more is noise.
fn number(value: f32) -> f64 {
    (f64::from(value) * 1000.0).round() / 1000.0
}

fn list(values: &[f32], scale: f32) -> Vec<f64> {
    values.iter().map(|value| number(value * scale)).collect()
}

fn numbers(drive: &Drive) -> Value {
    let outcome = &drive.run.outcome;
    let mut result = match outcome {
        Outcome::Corner {
            grip,
            lean,
            balance,
            spun,
            rolled_over,
            lifted,
        } => json!({
            "grip_g": number(*grip),
            "lean_degrees": number(lean.to_degrees()),
            "front_to_rear_grip_use": number(*balance),
            "spun": spun,
            "rolled_over": rolled_over,
            "wheel_lifted_seconds": number(*lifted),
        }),
        Outcome::Jump { air_time, bottomed } => json!({
            "air_time_seconds": number(*air_time),
            "past_bump_stop_mm": list(bottomed, 1000.0),
        }),
        Outcome::Brake {
            distance,
            locked,
            abs_worked,
        } => json!({
            "distance_m": distance.map(number),
            "locked_share": list(locked, 1.0),
            "abs_worked": abs_worked,
        }),
        Outcome::Launch { seconds, speed } => json!({
            "seconds_to_100_kmh": seconds.map(number),
            "end_speed_kmh": number(speed * 3.6),
        }),
        Outcome::Drift { angle, held, spun } => json!({
            "angle_degrees": number(angle.to_degrees()),
            "held_seconds": number(*held),
            "spun": spun,
        }),
        Outcome::Hill { climbed, stalled } => json!({
            "climbed_m": number(*climbed),
            "stalled": stalled,
        }),
    };
    result["bad"] = json!(words::is_bad(outcome));
    result
}

#[cfg(test)]
mod tests {
    use engine_fs::virtual_fs;

    use super::*;
    use crate::common::project::{EXAMPLE, Example};

    const ENGINE: &str = "examples/engines/small_petrol.vengine";
    const WHEEL: &str = "examples/wheels/road16.vwheel";

    /// A project with the shipped hatchback, its wheel and its engine.
    fn project() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        for path in [EXAMPLE, ENGINE, WHEEL] {
            let to = folder.path().join(path);
            virtual_fs::create_dir_all(to.parent().unwrap()).unwrap();
            virtual_fs::write_file(&to, Example.text(path).unwrap().as_bytes()).unwrap();
        }
        folder
    }

    fn ask(folder: &tempfile::TempDir, arguments: Value) -> Result<Value, String> {
        drive(folder.path(), &arguments, &mut || true)
    }

    #[::core::prelude::v1::test]
    fn a_vehicle_is_driven_through_every_test() {
        let folder = project();
        let said = ask(&folder, json!({ "file": EXAMPLE })).unwrap();
        assert_eq!(said["vehicle"], "hatchback.vehicle");
        assert_eq!(said["has_engine"], true);
        assert_eq!(said["problems"], json!([]));
        assert_eq!(said["unfinished"], json!([]));
        let now = |test: &str| &said["tests"][test]["now"];
        assert!(now("corner")["grip_g"].as_f64().unwrap() > 0.5);
        assert_eq!(
            now("jump")["past_bump_stop_mm"].as_array().unwrap().len(),
            2
        );
        assert!(now("brake")["distance_m"].as_f64().unwrap() > 20.0);
        assert!(now("launch")["seconds_to_100_kmh"].as_f64().unwrap() > 3.0);
        assert!(now("hill")["climbed_m"].as_f64().unwrap() > 0.0);
        assert!(now("drift")["angle_degrees"].is_number());
        assert!(said["tests"]["corner"]["before"].is_null());

        let ice = json!({ "file": EXAMPLE, "test": "brake", "surface": "ice" });
        let ice = ask(&folder, ice).unwrap();
        assert_eq!(ice["surface"], "ice");
        assert_ne!(ice["tests"]["brake"], said["tests"]["brake"]);
    }

    #[::core::prelude::v1::test]
    fn a_change_to_an_engine_is_compared_and_not_written() {
        let folder = project();
        let saved = Example.text(ENGINE).unwrap();
        let mut stronger: Value = serde_json::from_str(&saved).unwrap();
        for point in stronger["torque"].as_array_mut().unwrap() {
            point[1] = json!(point[1].as_f64().unwrap() * 1.5);
        }
        let said = ask(
            &folder,
            json!({
                "file": ENGINE, "vehicle": EXAMPLE, "test": "launch", "text": stronger.to_string(),
            }),
        )
        .unwrap();
        let launch = &said["tests"]["launch"];
        let seconds = |side: &str| launch[side]["seconds_to_100_kmh"].as_f64().unwrap();
        assert!(seconds("now") < seconds("before"), "{launch}");
        let on_disk = virtual_fs::read_to_string(&folder.path().join(ENGINE)).unwrap();
        assert_eq!(on_disk, saved);
    }

    #[::core::prelude::v1::test]
    fn an_example_does_not_stand_in_for_a_file_the_project_lacks() {
        let folder = project();
        virtual_fs::delete_path(&folder.path().join(ENGINE)).unwrap();
        let asked = || json!({ "file": EXAMPLE, "test": "launch" });
        let said = ask(&folder, asked()).unwrap();
        assert_eq!(said["has_engine"], false);
        let problems = said["problems"].as_array().unwrap();
        assert!(problems.iter().any(|p| p["at"] == "engine"), "{said}");

        virtual_fs::delete_path(&folder.path().join(WHEEL)).unwrap();
        let why = ask(&folder, asked()).unwrap_err();
        assert!(why.contains("not in the project"), "{why}");
    }

    #[::core::prelude::v1::test]
    fn a_full_path_in_the_project_is_the_file_there() {
        let folder = project();
        let full = |path: &str| folder.path().join(path).to_string_lossy().into_owned();
        let said = ask(
            &folder,
            json!({ "file": full(ENGINE), "vehicle": full(EXAMPLE), "test": "brake" }),
        )
        .unwrap();
        assert_eq!(said["file"], ENGINE);
        assert_eq!(said["vehicle"], "hatchback.vehicle");

        // Beside the project, with the project's name at the start of its own.
        let beside = format!("{}-else/a.vehicle", folder.path().display());
        for outside in [beside, full("../a.vehicle")] {
            let why = ask(&folder, json!({ "file": outside })).unwrap_err();
            assert!(why.contains("project's folder"), "{why}");
        }
    }

    #[::core::prelude::v1::test]
    fn what_cannot_be_driven_says_why() {
        let folder = project();
        let why = |arguments| ask(&folder, arguments).unwrap_err();
        assert!(why(json!({})).contains("`file`"));
        assert!(why(json!({ "file": "../else.vehicle" })).contains("project's folder"));
        assert!(why(json!({ "file": "C:/else.vehicle" })).contains("project's folder"));
        assert!(why(json!({ "file": "a.txt" })).contains(".vehicle"));
        assert!(why(json!({ "file": "gone.vehicle" })).contains("not in the project"));
        assert!(why(json!({ "file": EXAMPLE, "test": "fly" })).contains("corner"));
        let broken = json!({ "file": EXAMPLE, "text": "{ \"version\": 1 }" });
        assert!(why(broken).contains("no wheels"));

        let stopped = drive(folder.path(), &json!({ "file": EXAMPLE }), &mut || false);
        assert!(stopped.unwrap_err().contains("time limit"));
    }

    #[::core::prelude::v1::test]
    fn it_says_that_it_only_reads() {
        let tool = registration("tests");
        assert!(tool.annotations.read_only);
        let schema: Value = serde_json::from_str(tool.input_schema).unwrap();
        let known = &schema["properties"]["test"]["enum"];
        assert_eq!(*known, json!(Test::ALL.map(name)));
    }
}
