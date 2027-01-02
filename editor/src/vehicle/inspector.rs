//! The vehicle's values: the body, one axle at a time, steering, brakes,
//! seats and shapes. Places can also be dragged in the plan.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Styled as _, Subscription, Window, div, px,
};
use rust_i18n::t;
use ui::button::{Button, ButtonGroup, ButtonVariants as _};
use ui::input::{InputEvent, InputState, TextInput};
use ui::{Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use vehicles_assets::vehicle::{
    AxleData, DifferentialKind, PartData, PlaceData, SeatData, ShapeData, ShapeKind, VehicleFile,
};
use vehicles_assets::{ENGINE_EXTENSION, Finding, WHEEL_EXTENSION};

use super::VehicleEditor;
use crate::common::chrome::{findings_at, findings_in, section};
use crate::common::document::{Asset as _, Document};
use crate::common::fields::{self, NumberField, NumberSpec, row, wide_row};
use crate::common::slot::{AssetSlot, MESHES, SOUNDS};

type Doc = Entity<Document<VehicleFile>>;
type Field = NumberField<VehicleFile>;
type Spec = NumberSpec<VehicleFile>;

/// More axles than any vehicle has.
const MOST_AXLES: usize = 8;

/// A number somewhere in the file; `at` finds it, or not now.
fn number(
    field: impl Into<String>,
    label: &'static str,
    range: [f64; 3],
    at: impl for<'a> Fn(&'a mut VehicleFile) -> Option<&'a mut f64> + Clone + 'static,
) -> Spec {
    let read = at.clone();
    NumberSpec::new(
        field,
        label,
        range,
        move |file: &VehicleFile| read(&mut file.clone()).map(|value| *value),
        move |file: &mut VehicleFile, value| {
            if let Some(there) = at(file) {
                *there = value;
            }
        },
    )
}

/// Metres, to the millimetre.
const PLACE: [f64; 3] = [-100.0, 100.0, 0.05];

fn metres(spec: Spec) -> Spec {
    spec.shown("m", 1.0, 2)
}

fn percent(spec: Spec) -> Spec {
    spec.shown("%", 100.0, 0)
}

fn body() -> Vec<Spec> {
    let com = |i: usize, label| {
        metres(number(
            format!("center_of_mass[{i}]"),
            label,
            PLACE,
            move |f| f.center_of_mass.get_mut(i),
        ))
    };
    vec![
        number("mass", "Vehicles.Vehicle.Mass", [1.0, 1.0e6, 25.0], |f| {
            Some(&mut f.mass)
        })
        .shown("kg", 1.0, 0),
        com(1, "Vehicles.Vehicle.ComHeight"),
        com(2, "Vehicles.Vehicle.ComAlong"),
        com(0, "Vehicles.Vehicle.ComAcross"),
        number(
            "final_drive",
            "Vehicles.Vehicle.FinalDrive",
            [0.1, 50.0, 0.1],
            |f| Some(&mut f.final_drive),
        ),
    ]
}

/// The mean of a coordinate of an axle's wheels, set on all of them.
fn axle_place(a: usize, k: usize, label: &'static str) -> Spec {
    let spec = NumberSpec::new(
        format!("axles[{a}].wheels.mount[{k}]"),
        label,
        PLACE,
        move |file: &VehicleFile| {
            let wheels = &file.axles.get(a)?.wheels;
            let sum: f64 = wheels.iter().map(|w| w.mount[k]).sum();
            (!wheels.is_empty()).then(|| sum / wheels.len() as f64)
        },
        move |file, value| {
            if let Some(axle) = file.axles.get_mut(a) {
                for wheel in &mut axle.wheels {
                    wheel.mount[k] = value;
                }
            }
        },
    );
    metres(spec)
}

/// The distance between the outermost wheels of an axle.
fn track(a: usize) -> Spec {
    let spec = NumberSpec::new(
        format!("axles[{a}].track"),
        "Vehicles.Vehicle.Track",
        // Never nothing: the wheels of a track of zero cannot be told apart again.
        [0.05, 50.0, 0.05],
        move |file: &VehicleFile| {
            let wheels = &file.axles.get(a)?.wheels;
            let most = wheels.iter().map(|w| w.mount[0].abs()).fold(0.0, f64::max);
            (wheels.len() > 1).then_some(2.0 * most)
        },
        move |file, value| {
            if let Some(axle) = file.axles.get_mut(a) {
                for wheel in &mut axle.wheels {
                    let x = &mut wheel.mount[0];
                    if x.abs() > 1.0e-6 {
                        *x = x.signum() * value.max(0.05) * 0.5;
                    }
                }
            }
        },
    );
    metres(spec)
}

fn axle_fields(a: usize, limited: bool) -> Vec<Spec> {
    let of = move |name: &str| format!("axles[{a}].{name}");
    macro_rules! value {
        ($name:literal, $label:literal, $range:expr, $($path:tt)+) => {
            number(of($name), $label, $range, move |f: &mut VehicleFile| {
                f.axles.get_mut(a).map(|axle| &mut axle.$($path)+)
            })
        };
    }
    const SHARE: [f64; 3] = [0.0, 1.0, 0.05];
    let mut all = vec![
        axle_place(a, 2, "Vehicles.Vehicle.Along"),
        axle_place(a, 1, "Vehicles.Vehicle.Height"),
        track(a),
        percent(value!(
            "steer",
            "Vehicles.Vehicle.Steer",
            [-1.0, 1.0, 0.05],
            steer
        )),
        percent(value!("brake", "Vehicles.Vehicle.Brake", SHARE, brake)),
        percent(value!(
            "handbrake",
            "Vehicles.Vehicle.Handbrake",
            SHARE,
            handbrake
        )),
        value!(
            "suspension.frequency",
            "Vehicles.Vehicle.Frequency",
            [0.2, 20.0, 0.05],
            suspension.frequency
        )
        .shown("Hz", 1.0, 2),
        percent(value!(
            "suspension.damping[0]",
            "Vehicles.Vehicle.Bump",
            [0.0, 5.0, 0.05],
            suspension.damping[0]
        )),
        percent(value!(
            "suspension.damping[1]",
            "Vehicles.Vehicle.Rebound",
            [0.0, 5.0, 0.05],
            suspension.damping[1]
        )),
        metres(value!(
            "suspension.travel.bump",
            "Vehicles.Vehicle.TravelUp",
            [0.0, 5.0, 0.01],
            suspension.travel.bump
        )),
        metres(value!(
            "suspension.travel.droop",
            "Vehicles.Vehicle.TravelDown",
            [0.0, 5.0, 0.01],
            suspension.travel.droop
        )),
        value!(
            "suspension.anti_roll",
            "Vehicles.Vehicle.AntiRoll",
            [0.0, 1.0e7, 500.0],
            suspension.anti_roll
        )
        .shown("N/m", 1.0, 0),
    ];
    if limited {
        all.extend([
            value!(
                "differential.preload",
                "Vehicles.Vehicle.Preload",
                [0.0, 1.0e6, 10.0],
                differential.preload
            )
            .shown("N·m", 1.0, 0),
            percent(value!(
                "differential.power",
                "Vehicles.Vehicle.LockPower",
                [0.0, 10.0, 0.05],
                differential.power
            )),
            percent(value!(
                "differential.coast",
                "Vehicles.Vehicle.LockCoast",
                [0.0, 10.0, 0.05],
                differential.coast
            )),
        ]);
    }
    all
}

fn steering() -> Vec<Spec> {
    vec![
        number(
            "steering.rate",
            "Vehicles.Vehicle.SteerRate",
            [1.0, 2000.0, 10.0],
            |f| Some(&mut f.steering.rate),
        )
        .shown("°/s", 1.0, 0),
        percent(number(
            "steering.ackermann",
            "Vehicles.Vehicle.Ackermann",
            [0.0, 1.0, 0.05],
            |f| Some(&mut f.steering.ackermann),
        )),
        percent(number(
            "steering.counter_steer",
            "Vehicles.Vehicle.CounterSteer",
            [0.0, 1.0, 0.05],
            |f| Some(&mut f.steering.counter_steer),
        )),
    ]
}

/// Point `i` of the lock-over-speed curve: its speed and its angle.
fn lock(i: usize) -> [Spec; 2] {
    [
        number(
            format!("steering.max_angle[{i}][0]"),
            "Vehicles.Vehicle.LockSpeed",
            [0.0, 300.0, 5.0 / 3.6],
            move |f| f.steering.max_angle.get_mut(i).map(|p| &mut p[0]),
        )
        .shown("km/h", 3.6, 0),
        number(
            format!("steering.max_angle[{i}][1]"),
            "Vehicles.Vehicle.LockAngle",
            [0.0, 85.0, 1.0],
            move |f| f.steering.max_angle.get_mut(i).map(|p| &mut p[1]),
        )
        .shown("°", 1.0, 0),
    ]
}

fn brakes() -> Vec<Spec> {
    const TORQUE: [f64; 3] = [0.0, 1.0e7, 100.0];
    vec![
        number(
            "brakes.max_torque",
            "Vehicles.Vehicle.BrakeTorque",
            TORQUE,
            |f| Some(&mut f.brakes.max_torque),
        )
        .shown("N·m", 1.0, 0),
        number(
            "brakes.handbrake_torque",
            "Vehicles.Vehicle.HandbrakeTorque",
            TORQUE,
            |f| Some(&mut f.brakes.handbrake_torque),
        )
        .shown("N·m", 1.0, 0),
    ]
}

fn advanced() -> Vec<Spec> {
    let inertia = |i: usize, label| {
        number(
            format!("inertia[{i}]"),
            label,
            [0.0, 1.0e9, 50.0],
            move |f| f.inertia.get_mut(i),
        )
        .shown("kg·m²", 1.0, 0)
    };
    vec![
        inertia(0, "Vehicles.Vehicle.InertiaX"),
        inertia(1, "Vehicles.Vehicle.InertiaY"),
        inertia(2, "Vehicles.Vehicle.InertiaZ"),
        percent(number(
            "center_differential.split",
            "Vehicles.Vehicle.Split",
            [0.0, 1.0, 0.05],
            |f| Some(&mut f.center_differential.split),
        )),
        number(
            "aero.drag_area",
            "Vehicles.Vehicle.DragArea",
            [0.0, 100.0, 0.05],
            |f| Some(&mut f.aero.drag_area),
        )
        .shown("m²", 1.0, 2),
        number(
            "aero.lift_area[0]",
            "Vehicles.Vehicle.DownforceFront",
            [-100.0, 100.0, 0.05],
            |f| Some(&mut f.aero.lift_area[0]),
        )
        .shown("m²", 1.0, 2),
        number(
            "aero.lift_area[1]",
            "Vehicles.Vehicle.DownforceRear",
            [-100.0, 100.0, 0.05],
            |f| Some(&mut f.aero.lift_area[1]),
        )
        .shown("m²", 1.0, 2),
        percent(number(
            "assists.drift",
            "Vehicles.Vehicle.DriftAssist",
            [0.0, 1.0, 0.1],
            |f| Some(&mut f.assists.drift),
        )),
        percent(number(
            "assists.grip_steering",
            "Vehicles.Vehicle.GripSteering",
            [0.0, 1.0, 0.1],
            |f| Some(&mut f.assists.grip_steering),
        )),
        number(
            "assists.speed_limit",
            "Vehicles.Vehicle.SpeedLimit",
            [0.0, 1000.0, 5.0],
            |f| Some(&mut f.assists.speed_limit),
        )
        .shown("km/h", 1.0, 0),
    ]
}

fn seat(i: usize) -> Vec<Spec> {
    let at = |exit: bool, k: usize, label| {
        let name = if exit { "exit" } else { "at" };
        metres(number(
            format!("seats[{i}].{name}[{k}]"),
            label,
            PLACE,
            move |f| {
                let seat = f.seats.get_mut(i)?;
                let place = if exit { &mut seat.exit } else { &mut seat.at };
                place.get_mut(k)
            },
        ))
    };
    vec![
        at(false, 2, "Vehicles.Vehicle.Along"),
        at(false, 0, "Vehicles.Vehicle.Across"),
        at(false, 1, "Vehicles.Vehicle.Height"),
        at(true, 2, "Vehicles.Vehicle.ExitAlong"),
        at(true, 0, "Vehicles.Vehicle.ExitAcross"),
    ]
}

fn shape(i: usize, kind: &ShapeKind) -> Vec<Spec> {
    const EXTENT: [f64; 3] = [0.01, 100.0, 0.05];
    let centre = |k: usize, label| {
        metres(number(
            format!("shapes[{i}].center[{k}]"),
            label,
            PLACE,
            move |f| f.shapes.get_mut(i)?.center.get_mut(k),
        ))
    };
    let size = |k: usize, label| {
        metres(number(
            format!("shapes[{i}].size[{k}]"),
            label,
            EXTENT,
            move |f| f.shapes.get_mut(i)?.size.get_or_insert([1.0; 3]).get_mut(k),
        ))
    };
    let mut all = vec![
        centre(2, "Vehicles.Vehicle.Along"),
        centre(0, "Vehicles.Vehicle.Across"),
        centre(1, "Vehicles.Vehicle.Height"),
    ];
    let radius = || {
        metres(number(
            format!("shapes[{i}].radius"),
            "Vehicles.Vehicle.Radius",
            EXTENT,
            move |f| Some(f.shapes.get_mut(i)?.radius.get_or_insert(0.5)),
        ))
    };
    match kind {
        ShapeKind::Sphere => all.push(radius()),
        ShapeKind::Capsule => {
            all.push(radius());
            all.push(metres(number(
                format!("shapes[{i}].height"),
                "Vehicles.Vehicle.Straight",
                [0.0, 100.0, 0.05],
                move |f| Some(f.shapes.get_mut(i)?.height.get_or_insert(0.0)),
            )));
        }
        ShapeKind::Box | ShapeKind::Other(_) => all.extend([
            size(2, "Vehicles.Vehicle.Length"),
            size(0, "Vehicles.Vehicle.Width"),
            size(1, "Vehicles.Vehicle.Tall"),
        ]),
    }
    all
}

type ReadText = Rc<dyn Fn(&VehicleFile) -> Option<String>>;

/// A name in the file, typed.
struct Name {
    input: Entity<InputState>,
    get: ReadText,
    _change: Subscription,
}

impl Name {
    fn new(
        doc: &Doc,
        field: String,
        get: impl Fn(&VehicleFile) -> Option<String> + 'static,
        set: impl Fn(&mut VehicleFile, String) + 'static,
        window: &mut Window,
        cx: &mut Context<VehicleEditor>,
    ) -> Self {
        let get: ReadText = Rc::new(get);
        let value = get(doc.read(cx).asset()).unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
        let (doc, set) = (doc.clone(), Rc::new(set));
        let _change = cx.subscribe(&input, move |_, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                let set = set.clone();
                doc.update(cx, |doc, cx| {
                    doc.edit_field("Vehicles.Vehicle.Rename", field.clone(), cx, |file| {
                        set(file, text);
                    });
                });
            }
        });
        Self {
            input,
            get,
            _change,
        }
    }

    fn element(&self, doc: &Doc, window: &mut Window, cx: &mut App) -> AnyElement {
        let read = doc.read(cx);
        let (open, value) = (read.is_open(), (self.get)(read.asset()).unwrap_or_default());
        let focused = self.input.focus_handle(cx).contains_focused(window, cx);
        if !focused && self.input.read(cx).value().as_ref() != value {
            self.input
                .update(cx, |input, cx| input.set_value_silent(value, window, cx));
        }
        div()
            .w(px(150.0))
            .flex_none()
            .child(TextInput::new(&self.input).small().disabled(!open))
            .into_any_element()
    }
}

/// The names of one wheel: its own, and of what turns with it.
struct WheelNames {
    name: Name,
    part: Name,
}

fn wheel_names(
    doc: &Doc,
    a: usize,
    w: usize,
    window: &mut Window,
    cx: &mut Context<VehicleEditor>,
) -> WheelNames {
    fn place(file: &VehicleFile, a: usize, w: usize) -> Option<&PlaceData> {
        file.axles.get(a)?.wheels.get(w)
    }
    fn place_mut(file: &mut VehicleFile, a: usize, w: usize) -> Option<&mut PlaceData> {
        file.axles.get_mut(a)?.wheels.get_mut(w)
    }
    let name = Name::new(
        doc,
        format!("axles[{a}].wheels[{w}].name"),
        move |file| place(file, a, w).map(|p| p.name.clone()),
        move |file, text| {
            if let Some(place) = place_mut(file, a, w) {
                place.name = text;
            }
        },
        window,
        cx,
    );
    // Asked once: an emptied field holds neither, and what is typed next belongs where the
    // old name was.
    let bone = place(doc.read(cx).asset(), a, w)
        .and_then(|p| p.part.as_ref())
        .is_some_and(|p| p.bone.is_some());
    let part = Name::new(
        doc,
        format!("axles[{a}].wheels[{w}].part"),
        move |file| {
            let part = place(file, a, w)?.part.as_ref()?;
            part.bone.clone().or_else(|| part.object.clone())
        },
        move |file, text| {
            let Some(place) = place_mut(file, a, w) else {
                return;
            };
            let part = place.part.get_or_insert_with(PartData::default);
            let text = Some(text).filter(|text| !text.is_empty());
            if bone {
                part.bone = text;
            } else {
                part.object = text;
            }
        },
        window,
        cx,
    );
    WheelNames { name, part }
}

/// What the fields that come and go were made for.
#[derive(Clone, Debug, PartialEq)]
struct Built {
    axle: usize,
    wheels: usize,
    limited: bool,
    curve: usize,
    seats: usize,
    shapes: Vec<ShapeKind>,
}

impl Built {
    fn of(file: &VehicleFile, axle: usize) -> Self {
        let data = file.axles.get(axle);
        Self {
            axle,
            wheels: data.map_or(0, |a| a.wheels.len()),
            limited: data.is_some_and(|a| a.differential.kind == DifferentialKind::LimitedSlip),
            curve: file.steering.max_angle.len(),
            seats: file.seats.len(),
            shapes: file.shapes.iter().map(|s| s.kind.clone()).collect(),
        }
    }
}

pub(super) struct Inspector {
    body: Vec<Field>,
    steering: Vec<Field>,
    brakes: Vec<Field>,
    advanced: Vec<Field>,
    axle: Vec<Field>,
    names: Vec<WheelNames>,
    curve: Vec<Field>,
    seats: Vec<Vec<Field>>,
    shapes: Vec<Vec<Field>>,
    built: Option<Built>,
    engine: AssetSlot,
    mesh: AssetSlot,
    impact: AssetSlot,
    wheel: AssetSlot,
    show_advanced: bool,
    /// The field the bench last pointed at.
    pointed: Option<&'static str>,
}

fn made(
    doc: &Doc,
    specs: impl IntoIterator<Item = Spec>,
    window: &mut Window,
    cx: &mut Context<VehicleEditor>,
) -> Vec<Field> {
    specs
        .into_iter()
        .map(|spec| NumberField::new(doc, spec, window, cx))
        .collect()
}

impl Inspector {
    pub fn new(
        doc: &Doc,
        root: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<VehicleEditor>,
    ) -> Self {
        let engine = AssetSlot::new(
            "vehicle-engine",
            &[ENGINE_EXTENSION],
            root.clone(),
            window,
            cx,
            |this: &mut VehicleEditor, picked, cx| {
                this.doc.update(cx, |doc, cx| {
                    doc.edit_field("Vehicles.Vehicle.Engine", "", cx, |file| {
                        file.engine = Some(picked);
                    });
                });
            },
        );
        let mesh = AssetSlot::new(
            "vehicle-mesh",
            &MESHES,
            root.clone(),
            window,
            cx,
            |this: &mut VehicleEditor, picked, cx| {
                this.doc.update(cx, |doc, cx| {
                    doc.edit_field("Vehicles.Vehicle.Mesh", "", cx, |file| {
                        file.mesh = Some(picked);
                    });
                });
            },
        );
        let impact = AssetSlot::new(
            "vehicle-impact",
            &SOUNDS,
            root.clone(),
            window,
            cx,
            |this: &mut VehicleEditor, picked, cx| {
                this.doc.update(cx, |doc, cx| {
                    doc.edit_field("Vehicles.Vehicle.Impact", "", cx, |file| {
                        file.impact_asset = picked.hint;
                    });
                });
            },
        );
        let wheel = AssetSlot::new(
            "vehicle-wheel",
            &[WHEEL_EXTENSION],
            root,
            window,
            cx,
            |this: &mut VehicleEditor, picked, cx| {
                let axle = this.plan.read(cx).axle;
                this.doc.update(cx, |doc, cx| {
                    doc.edit_field("Vehicles.Vehicle.Wheel", "", cx, |file| {
                        // The last axle may have been removed since it was picked.
                        let axle = axle.min(file.axles.len().saturating_sub(1));
                        if let Some(axle) = file.axles.get_mut(axle) {
                            axle.wheel = picked;
                        }
                    });
                });
            },
        );
        Self {
            body: made(doc, body(), window, cx),
            steering: made(doc, steering(), window, cx),
            brakes: made(doc, brakes(), window, cx),
            advanced: made(doc, advanced(), window, cx),
            axle: Vec::new(),
            names: Vec::new(),
            curve: Vec::new(),
            seats: Vec::new(),
            shapes: Vec::new(),
            built: None,
            engine,
            mesh,
            impact,
            wheel,
            show_advanced: false,
            pointed: None,
        }
    }

    /// Marks `field` and puts the keyboard there.
    pub fn point_at(&mut self, field: &'static str, window: &mut Window, cx: &mut App) {
        self.pointed = Some(field);
        let shown = self.body.iter().chain(&self.axle).chain(&self.brakes);
        let mut shown = shown.chain(&self.steering);
        if let Some(found) = shown.find(|f| f.field() == field) {
            found.focus(window, cx);
        }
    }

    /// Makes the fields of what the file has now.
    fn follow(
        &mut self,
        doc: &Doc,
        axle: usize,
        window: &mut Window,
        cx: &mut Context<VehicleEditor>,
    ) {
        let built = Built::of(doc.read(cx).asset(), axle);
        if self.built.as_ref() == Some(&built) {
            return;
        }
        let specs = if built.wheels > 0 {
            axle_fields(axle, built.limited)
        } else {
            Vec::new()
        };
        self.axle = made(doc, specs, window, cx);
        self.names = (0..built.wheels)
            .map(|w| wheel_names(doc, axle, w, window, cx))
            .collect();
        self.curve = made(doc, (0..built.curve).flat_map(lock), window, cx);
        self.seats = (0..built.seats)
            .map(|i| made(doc, seat(i), window, cx))
            .collect();
        self.shapes = built
            .shapes
            .iter()
            .enumerate()
            .map(|(i, kind)| made(doc, shape(i, kind), window, cx))
            .collect();
        self.built = Some(built);
    }
}

/// Words of which one is chosen.
fn choice(
    id: impl Into<gpui::ElementId>,
    words: &[(&'static str, bool)],
    open: bool,
    cx: &mut Context<VehicleEditor>,
    chosen: impl Fn(&mut VehicleEditor, usize, &mut Context<VehicleEditor>) + 'static,
) -> AnyElement {
    let buttons = words.iter().enumerate().map(|(i, (label, on))| {
        let label = *label;
        Button::new(("choice", i))
            .debug_selector(move || format!("{label}-{i}"))
            .label(t!(label).to_string())
            .selected(*on)
    });
    ButtonGroup::new(id)
        .outline()
        .xsmall()
        .disabled(!open)
        .children(buttons)
        .on_click(cx.listener(move |this, picked: &Vec<usize>, _, cx| {
            if let Some(i) = picked.first() {
                chosen(this, *i, cx);
            }
        }))
        .into_any_element()
}

/// A button that changes the file.
fn change(
    id: &'static str,
    number: usize,
    label: &'static str,
    enabled: bool,
    cx: &mut Context<VehicleEditor>,
    act: impl Fn(&mut VehicleFile) + 'static,
) -> AnyElement {
    let act = Rc::new(act);
    Button::new((id, number))
        .debug_selector(move || format!("{id}-{number}"))
        .ghost()
        .xsmall()
        .label(t!(label).to_string())
        .disabled(!enabled)
        .on_click(cx.listener(move |this, _, _, cx| {
            let act = act.clone();
            this.doc.update(cx, |doc, cx| {
                doc.edit_field(label, "", cx, |file| act(file));
            });
        }))
        .into_any_element()
}

/// A wheel name no wheel has: `L3` and `R3`.
fn free_pair(file: &VehicleFile) -> usize {
    let taken = |n: usize| {
        let names = [format!("L{n}"), format!("R{n}")];
        let mut wheels = file.axles.iter().flat_map(|a| &a.wheels);
        wheels.any(|w| names.contains(&w.name))
    };
    (2..).find(|n| !taken(*n)).unwrap_or(2)
}

/// Another axle like `like`, behind the rearmost one.
fn add_axle(file: &mut VehicleFile, like: usize) {
    let n = free_pair(file);
    let rear = file
        .axles
        .iter()
        .flat_map(|a| a.wheels.iter().map(|w| w.mount[2]))
        .fold(None, |most: Option<f64>, z| {
            Some(most.map_or(z, |m| m.max(z)))
        });
    let mut axle = file
        .axles
        .get(like)
        .cloned()
        .unwrap_or_else(AxleData::default);
    axle.name = format!("axle {n}");
    axle.driven = false;
    axle.steer = 0.0;
    let half = axle
        .wheels
        .iter()
        .map(|w| w.mount[0].abs())
        .fold(0.0, f64::max);
    let half = if half > 0.0 { half } else { 0.75 };
    let height = axle.wheels.first().map_or(0.31, |w| w.mount[1]);
    let z = rear.map_or(0.0, |z| z + 1.0);
    let place = |side: &str, x: f64| PlaceData {
        name: format!("{side}{n}"),
        mount: [x, height, z],
        ..PlaceData::default()
    };
    axle.wheels = vec![place("L", -half), place("R", half)];
    file.axles.push(axle);
}

impl VehicleEditor {
    pub(super) fn inspector_element(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let doc = self.doc.clone();
        let file = doc.read(cx).asset().clone();
        let open = doc.read(cx).is_open();
        let a = self
            .plan
            .read(cx)
            .axle
            .min(file.axles.len().saturating_sub(1));
        self.inspector.follow(&doc, a, window, cx);
        let findings: Vec<Finding> = if open { file.findings() } else { Vec::new() };
        let inspector = &self.inspector;
        let (pointed, show) = (inspector.pointed, inspector.show_advanced);
        let rows = |fields: &[Field], window: &mut Window, cx: &mut Context<Self>| {
            fields::rows(fields, &doc, &findings, pointed, window, cx)
        };

        // The body.
        let mut body = rows(&inspector.body, window, cx);
        let engine = file.engine.as_ref().map_or("", |r| &r.hint);
        let engine_slot = inspector.engine.element(engine, open, cx);
        body.push(wide_row(
            t!("Vehicles.Vehicle.Engine").to_string(),
            engine_slot,
        ));
        if file.engine.is_some() {
            body.push(change(
                "no-engine",
                0,
                "Vehicles.Vehicle.NoEngine",
                open,
                cx,
                |file| file.engine = None,
            ));
        }
        let mesh = file.mesh.as_ref().map_or("", |r| &r.hint);
        let mesh_slot = inspector.mesh.element(mesh, open, cx);
        body.push(wide_row(t!("Vehicles.Vehicle.Mesh").to_string(), mesh_slot));

        // One axle.
        let mut axles = Vec::new();
        let tabs = file.axles.iter().enumerate().map(|(i, axle)| {
            let label = if axle.name.is_empty() {
                t!("Vehicles.Axle.Middle", number = i + 1).to_string()
            } else {
                axle.name.clone()
            };
            Button::new(("axle", i))
                .debug_selector(move || format!("axle-{i}"))
                .label(label)
                .selected(i == a)
        });
        axles.push(
            ButtonGroup::new("axles")
                .outline()
                .xsmall()
                .children(tabs)
                .on_click(cx.listener(|this, chosen: &Vec<usize>, _, cx| {
                    if let Some(i) = chosen.first() {
                        this.select_axle(*i, cx);
                    }
                }))
                .into_any_element(),
        );
        let count = file.axles.len();
        axles.push(
            h_flex()
                .gap_1()
                .child(change(
                    "add-axle",
                    0,
                    "Vehicles.Vehicle.AddAxle",
                    open && count < MOST_AXLES,
                    cx,
                    move |file| add_axle(file, a),
                ))
                .child(change(
                    "remove-axle",
                    0,
                    "Vehicles.Vehicle.RemoveAxle",
                    open && count > 1,
                    cx,
                    move |file| {
                        if file.axles.len() > 1 && a < file.axles.len() {
                            file.axles.remove(a);
                        }
                    },
                ))
                .into_any_element(),
        );
        axles.extend(findings_at(&findings, "axles", cx));
        if let Some(axle) = file.axles.get(a) {
            let slot = inspector.wheel.element(&axle.wheel.hint, open, cx);
            axles.push(wide_row(t!("Vehicles.Vehicle.Wheel").to_string(), slot));
            let driven = choice(
                "driven",
                &[
                    ("Vehicles.Vehicle.Driven", axle.driven),
                    ("Vehicles.Vehicle.NotDriven", !axle.driven),
                ],
                open,
                cx,
                move |this, i, cx| {
                    this.doc.update(cx, |doc, cx| {
                        doc.edit_field("Vehicles.Vehicle.Driven", "", cx, |file| {
                            if let Some(axle) = file.axles.get_mut(a) {
                                axle.driven = i == 0;
                            }
                        });
                    });
                },
            );
            axles.push(driven);
            axles.extend(rows(&inspector.axle, window, cx));
            let kind = &axle.differential.kind;
            let differential = choice(
                "differential",
                &[
                    ("Vehicles.Vehicle.Open", *kind == DifferentialKind::Open),
                    (
                        "Vehicles.Vehicle.LimitedSlip",
                        *kind == DifferentialKind::LimitedSlip,
                    ),
                    ("Vehicles.Vehicle.Locked", *kind == DifferentialKind::Locked),
                ],
                open,
                cx,
                move |this, i, cx| {
                    let kind = [
                        DifferentialKind::Open,
                        DifferentialKind::LimitedSlip,
                        DifferentialKind::Locked,
                    ];
                    this.doc.update(cx, |doc, cx| {
                        doc.edit_field("Vehicles.Vehicle.Differential", "", cx, |file| {
                            if let Some(axle) = file.axles.get_mut(a) {
                                axle.differential.kind = kind[i.min(2)].clone();
                            }
                        });
                    });
                },
            );
            let label = t!("Vehicles.Vehicle.Differential").to_string();
            axles.push(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(label))
                    .child(differential)
                    .into_any_element(),
            );
            for (w, names) in inspector.names.iter().enumerate() {
                let name = names.name.element(&doc, window, cx);
                let part = names.part.element(&doc, window, cx);
                let bone = axle
                    .wheels
                    .get(w)
                    .and_then(|p| p.part.as_ref())
                    .is_some_and(|p| p.bone.is_some());
                let label = t!("Vehicles.Vehicle.WheelName", number = w + 1).to_string();
                axles.push(row(label, false, name, cx));
                let label = if bone {
                    t!("Vehicles.Vehicle.Bone")
                } else {
                    t!("Vehicles.Vehicle.Object")
                };
                axles.push(row(label.to_string(), false, part, cx));
            }
        }

        // Steering.
        let mut steering = rows(&inspector.steering, window, cx);
        steering.extend(rows(&inspector.curve, window, cx));
        let points = file.steering.max_angle.len();
        steering.push(
            h_flex()
                .gap_1()
                .child(change(
                    "add-point",
                    0,
                    "Vehicles.Vehicle.AddPoint",
                    open,
                    cx,
                    |file| {
                        let curve = &mut file.steering.max_angle;
                        let [speed, angle] = curve.last().copied().unwrap_or([0.0, 35.0]);
                        curve.push([speed + 10.0, (angle * 0.7).round()]);
                    },
                ))
                .child(change(
                    "remove-point",
                    0,
                    "Vehicles.Vehicle.RemovePoint",
                    open && points > 1,
                    cx,
                    |file| {
                        if file.steering.max_angle.len() > 1 {
                            file.steering.max_angle.pop();
                        }
                    },
                ))
                .into_any_element(),
        );
        steering.extend(findings_in(&findings, "steering.max_angle", cx));

        // Brakes.
        let mut brakes = rows(&inspector.brakes, window, cx);
        let flags = [
            ("abs", "Vehicles.Vehicle.Abs", file.brakes.abs),
            (
                "traction",
                "Vehicles.Vehicle.Traction",
                file.brakes.traction_control,
            ),
            ("hold", "Vehicles.Vehicle.AutoHold", file.brakes.auto_hold),
        ];
        for (k, (id, label, on)) in flags.into_iter().enumerate() {
            let button = Button::new(id)
                .debug_selector(move || id.into())
                .outline()
                .xsmall()
                .selected(on)
                .disabled(!open)
                .label(t!(label).to_string())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.doc.update(cx, |doc, cx| {
                        doc.edit_field(label, "", cx, |file| {
                            let brakes = &mut file.brakes;
                            let flag = match k {
                                0 => &mut brakes.abs,
                                1 => &mut brakes.traction_control,
                                _ => &mut brakes.auto_hold,
                            };
                            *flag = !*flag;
                        });
                    });
                }));
            brakes.push(button.into_any_element());
        }

        // Seats.
        let mut seats = Vec::new();
        for (i, fields) in inspector.seats.iter().enumerate() {
            let name = file
                .seats
                .get(i)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            seats.push(div().text_sm().child(name).into_any_element());
            seats.extend(rows(fields, window, cx));
            seats.push(change(
                "remove-seat",
                i,
                "Vehicles.Vehicle.RemoveSeat",
                open,
                cx,
                move |file| {
                    if i < file.seats.len() {
                        file.seats.remove(i);
                    }
                },
            ));
        }
        seats.push(change(
            "add-seat",
            0,
            "Vehicles.Vehicle.AddSeat",
            open,
            cx,
            |file| {
                let driver = file.seats.is_empty();
                let n = file.seats.len() + 1;
                let x = if driver { -0.35 } else { 0.35 };
                file.seats.push(SeatData {
                    name: if driver {
                        "driver".into()
                    } else {
                        format!("seat {n}")
                    },
                    at: [x, 0.55, 0.0],
                    exit: [x * 4.0, 0.0, 0.0],
                    ..SeatData::default()
                });
            },
        ));

        // Collision shapes.
        let mut shapes = Vec::new();
        for (i, fields) in inspector.shapes.iter().enumerate() {
            let kind = file
                .shapes
                .get(i)
                .map(|s| s.kind.clone())
                .unwrap_or_default();
            shapes.push(choice(
                ("shape-kind", i),
                &[
                    ("Vehicles.Vehicle.Box", kind == ShapeKind::Box),
                    ("Vehicles.Vehicle.Sphere", kind == ShapeKind::Sphere),
                    ("Vehicles.Vehicle.Capsule", kind == ShapeKind::Capsule),
                ],
                open,
                cx,
                move |this, k, cx| {
                    let kinds = [ShapeKind::Box, ShapeKind::Sphere, ShapeKind::Capsule];
                    this.doc.update(cx, |doc, cx| {
                        doc.edit_field("Vehicles.Vehicle.Shape", "", cx, |file| {
                            if let Some(shape) = file.shapes.get_mut(i) {
                                shape.kind = kinds[k.min(2)].clone();
                            }
                        });
                    });
                },
            ));
            shapes.extend(rows(fields, window, cx));
            shapes.push(change(
                "remove-shape",
                i,
                "Vehicles.Vehicle.RemoveShape",
                open,
                cx,
                move |file| {
                    if i < file.shapes.len() {
                        file.shapes.remove(i);
                    }
                },
            ));
        }
        shapes.push(change(
            "add-shape",
            0,
            "Vehicles.Vehicle.AddShape",
            open,
            cx,
            |file| {
                file.shapes.push(ShapeData {
                    center: [0.0, 0.8, 0.0],
                    size: Some([1.6, 0.6, 2.0]),
                    ..ShapeData::default()
                });
            },
        ));

        let toggle = fields::advanced_button(show, cx, |this: &mut Self| {
            this.inspector.show_advanced = !this.inspector.show_advanced;
        });
        let advanced = show.then(|| {
            let mut found = rows(&inspector.advanced, window, cx);
            let impact = inspector.impact.element(&file.impact_asset, open, cx);
            found.push(wide_row(t!("Vehicles.Vehicle.Impact").to_string(), impact));
            v_flex().gap_1().px_3().pb_3().children(found)
        });

        v_flex()
            .w_full()
            .child(section(t!("Vehicles.Vehicle.Body").to_string(), body))
            .child(section(t!("Vehicles.Vehicle.Axles").to_string(), axles))
            .child(section(
                t!("Vehicles.Vehicle.Steering").to_string(),
                steering,
            ))
            .child(section(t!("Vehicles.Vehicle.Brakes").to_string(), brakes))
            .child(section(t!("Vehicles.Vehicle.Seats").to_string(), seats))
            .child(section(t!("Vehicles.Vehicle.Shapes").to_string(), shapes))
            .child(div().px_1().child(toggle))
            .children(advanced)
            .into_any_element()
    }
}
