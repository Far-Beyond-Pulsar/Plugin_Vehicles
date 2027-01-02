//! The Vehicle editor (`.vehicle`): where the wheels, the mass, the seats and
//! the shapes are, the springs, steering and brakes, and what a change does to
//! how it drives.

mod inspector;
pub(crate) mod plan;
pub(crate) mod templates;

use std::path::PathBuf;
use std::sync::Arc;

use editor_task_queue::{TaskDescription, TaskDuration};
use glam::Vec3;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Task, Window, div,
};
use plugin_editor_api::{Redo, Undo, UndoService};
use rust_i18n::t;
use ui::button::{Button, ButtonGroup, ButtonVariants as _};
use ui::confirm::ConfirmHost;
use ui::dock::{Panel, PanelEvent};
use ui::menu::{DropdownMenu as _, PopupMenuItem};
use ui::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, h_flex, v_flex,
};
use ui_asset_editor::toolbar::{document_controls, file_banners, status_tag};
use ui_common::in_task::InTask as _;
use vehicles_assets::{
    Document as _, Files as _, Finding, Reference, VehicleFile, WheelFile, validate_vehicle,
};
use vehicles_sim::bench::Outcome;

use crate::common::bench::{Bench, BenchEvent, Drive, Part, Try};
use crate::common::chrome;
use crate::common::document::{self, Document};
use crate::common::project::{self, OrExample, Project};
use crate::common::shell::{Shell, Width};
use crate::common::viewport::{Look, Prop, Stage, Viewport};
use inspector::Inspector;
use plan::{PlanChart, PlanEvent};

/// The editor's id: tabs are restored by it.
pub const EDITOR: &str = "vehicle-editor";

/// What a new `.vehicle` holds.
pub(crate) fn new_file() -> VehicleFile {
    templates::make(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Plan,
    Size,
}

const VIEWS: [(View, &str); 2] = [
    (View::Plan, "Vehicles.Vehicle.ViewPlan"),
    (View::Size, "Vehicles.Vehicle.ViewSize"),
];

/// The values that move a result.
fn tries(drive: &Drive) -> &'static [Try] {
    const COM: Try = Try {
        label: "Vehicles.Vehicle.ComHeight",
        field: "center_of_mass[1]",
    };
    const ROLL: Try = Try {
        label: "Vehicles.Vehicle.AntiRoll",
        field: "axles[0].suspension.anti_roll",
    };
    const SPRING: Try = Try {
        label: "Vehicles.Vehicle.Frequency",
        field: "axles[0].suspension.frequency",
    };
    const BRAKES: Try = Try {
        label: "Vehicles.Vehicle.BrakeTorque",
        field: "brakes.max_torque",
    };
    const MASS: Try = Try {
        label: "Vehicles.Vehicle.Mass",
        field: "mass",
    };
    const FINAL: Try = Try {
        label: "Vehicles.Vehicle.FinalDrive",
        field: "final_drive",
    };
    match drive.run.outcome {
        Outcome::Corner { .. } | Outcome::Drift { .. } => &[COM, ROLL],
        Outcome::Jump { .. } => &[SPRING],
        Outcome::Brake { .. } => &[BRAKES, COM],
        Outcome::Launch { .. } | Outcome::Hill { .. } => &[FINAL, MASS],
    }
}

/// What reading the files a vehicle names found.
#[derive(Default)]
struct Checked {
    findings: Vec<Finding>,
    /// By axle: radius, width and mesh of its wheel.
    wheels: Vec<((f32, f32), Option<Reference>)>,
}

fn check(file: &VehicleFile, project: &Project) -> Checked {
    let files = OrExample(project);
    let wheel = |reference: &Reference| {
        let text = files.path(reference).and_then(|path| files.text(&path));
        let wheel = text.and_then(|text| WheelFile::load(&text).ok());
        wheel.map_or((plan::WHEEL, None), |wheel| {
            let size = (wheel.radius as f32, wheel.width as f32);
            (size, wheel.mesh.filter(|mesh| !mesh.is_empty()))
        })
    };
    Checked {
        findings: validate_vehicle(file, &files),
        wheels: file.axles.iter().map(|axle| wheel(&axle.wheel)).collect(),
    }
}

/// The wheels and the body's mesh in 3D, with the shapes and the centre of
/// mass as lines.
fn stage(file: &VehicleFile, checked: &Checked) -> Stage {
    let at = |place: [f64; 3]| Vec3::from_array(place.map(|v| v as f32));
    let mut props = Vec::new();
    if let Some(mesh) = file.mesh.as_ref().filter(|mesh| !mesh.is_empty()) {
        props.push(Prop {
            look: Look::Mesh(mesh.clone()),
            position: Vec3::ZERO,
            rotation: Vec3::ZERO,
            scale: Vec3::ONE,
        });
    }
    let mut guides = Vec::new();
    for (a, axle) in file.axles.iter().enumerate() {
        let wheel = checked.wheels.get(a);
        let (radius, width) = wheel.map_or(plan::WHEEL, |w| w.0);
        let mesh = wheel.and_then(|w| w.1.clone());
        for place in &axle.wheels {
            props.push(match &mesh {
                Some(mesh) => Prop {
                    look: Look::Mesh(mesh.clone()),
                    position: at(place.mount),
                    rotation: Vec3::ZERO,
                    scale: Vec3::ONE,
                },
                None => Prop {
                    look: Look::Cylinder,
                    position: at(place.mount),
                    rotation: Vec3::new(0.0, 0.0, 90.0),
                    scale: Vec3::new(2.0 * radius, width, 2.0 * radius),
                },
            });
        }
    }
    for shape in &file.shapes {
        let (centre, half) = (at(shape.center), Vec3::from_array(plan::half(shape)));
        let corner = |i: usize| {
            let side = |bit: usize| if i & bit == 0 { -1.0 } else { 1.0 };
            centre + half * Vec3::new(side(1), side(2), side(4))
        };
        for i in 0..8 {
            for bit in [1, 2, 4] {
                if i & bit == 0 {
                    guides.push([corner(i), corner(i | bit)]);
                }
            }
        }
    }
    let mass = at(file.center_of_mass);
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        guides.push([mass - axis * 0.15, mass + axis * 0.15]);
    }
    let all = guides.iter().flatten();
    let (low, high) = all.fold((mass, mass), |(l, h), p| (l.min(*p), h.max(*p)));
    Stage {
        props,
        guides,
        centre: (low + high) * 0.5,
        radius: (high - low).length() * 0.5,
    }
}

pub struct VehicleEditor {
    pub(crate) doc: Entity<Document<VehicleFile>>,
    pub(crate) bench: Entity<Bench>,
    pub(crate) plan: Entity<PlanChart>,
    pub(crate) viewport: Entity<Viewport>,
    inspector: Inspector,
    project: Arc<Project>,
    checked: Checked,
    _checking: Option<Task<()>>,
    pub(crate) view: View,
    /// Its tab is in front.
    active: bool,
    width: Width,
    confirm: ConfirmHost,
    focus: FocusHandle,
    _project: Option<Task<()>>,
    _changes: [Subscription; 3],
}

impl VehicleEditor {
    /// `origin` is the package that registered the editor: it owns the 3D
    /// view's renderer.
    pub fn new(
        path: PathBuf,
        root: Option<PathBuf>,
        undo: Option<&UndoService>,
        origin: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let relative = Project::relative(root.as_deref(), &path);
        let doc = cx.new(|cx| crate::common::document::open(path.clone(), undo, cx));
        let bench = cx.new(|_| Bench::new(Part::Vehicle, relative.clone(), tries));
        let plan = cx.new(|cx| PlanChart::new(doc.clone(), cx));
        let viewport = cx.new(|cx| Viewport::new(origin, root.clone(), &relative, cx));
        let on_edit = cx.observe(&doc, |this, _, cx| this.edited(cx));
        let on_bench = cx.subscribe_in(&bench, window, |this, _, event, window, cx| {
            if let BenchEvent::Try(field) = event {
                if field.starts_with("axles[0]") {
                    this.select_axle(0, cx);
                }
                this.inspector.point_at(field, window, cx);
            }
            cx.notify();
        });
        let on_plan = cx.subscribe(&plan, |_, _, PlanEvent::Picked, cx| cx.notify());
        let inspector = Inspector::new(&doc, root.clone(), window, cx);
        let _project = root.map(|root| {
            project::follow(root, path, cx, |this: &mut Self, project, cx| {
                this.project = project.clone();
                this.bench
                    .update(cx, |bench, cx| bench.set_project(project, cx));
                this.check(cx);
                cx.notify();
            })
        });
        Self {
            doc,
            bench,
            plan,
            viewport,
            inspector,
            project: Arc::default(),
            checked: Checked::default(),
            _checking: None,
            view: View::Plan,
            active: true,
            width: Width::default(),
            confirm: ConfirmHost::new(cx),
            focus: cx.focus_handle(),
            _project,
            _changes: [on_edit, on_bench, on_plan],
        }
    }

    /// The file was read or changed: everything that is made from it follows.
    fn edited(&mut self, cx: &mut Context<Self>) {
        if self.doc.read(cx).is_open() {
            self.bench
                .update(cx, |bench, cx| bench.follow(&self.doc, cx));
            self.show_stage(cx);
            self.check(cx);
        }
        cx.notify();
    }

    fn show_stage(&mut self, cx: &mut Context<Self>) {
        let stage = stage(self.doc.read(cx).asset(), &self.checked);
        self.viewport.update(cx, |view, cx| view.show(stage, cx));
    }

    /// Reads what the vehicle names, off the UI thread.
    fn check(&mut self, cx: &mut Context<Self>) {
        if !self.doc.read(cx).is_open() {
            return;
        }
        let (file, project) = (self.doc.read(cx).asset().clone(), self.project.clone());
        self._checking = Some(cx.in_task(
            TaskDescription::new(
                t!("Vehicles.Task.Check").to_string(),
                "vehicles.editor",
                TaskDuration::Short,
            ),
            move |_| check(&file, &project),
            |this, checked, cx| {
                let sizes = checked.wheels.iter().map(|w| w.0).collect();
                this.plan.update(cx, |plan, cx| {
                    plan.wheels = sizes;
                    cx.notify();
                });
                this.checked = checked;
                this.show_stage(cx);
                cx.notify();
            },
        ));
    }

    pub(crate) fn select_axle(&mut self, axle: usize, cx: &mut Context<Self>) {
        self.plan.update(cx, |plan, cx| {
            plan.axle = axle;
            cx.notify();
        });
        cx.notify();
    }

    pub(crate) fn show_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        let shown = self.active && view == View::Size;
        self.viewport
            .update(cx, |viewport, cx| viewport.set_visible(shown, cx));
        cx.notify();
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let views = VIEWS.into_iter().enumerate().map(|(i, (view, label))| {
            Button::new(("view", i))
                .debug_selector(move || format!("view-{i}"))
                .label(t!(label).to_string())
                .selected(self.view == view)
        });
        let open = self.doc.read(cx).is_open();
        let mirror = self.plan.read(cx).mirror;
        let doc = self.doc.clone();
        let templates = Button::new("template")
            .debug_selector(|| "template".into())
            .ghost()
            .small()
            .label(t!("Vehicles.Vehicle.StartFrom").to_string())
            .tooltip(t!("Vehicles.Vehicle.StartFromTip").to_string())
            .disabled(!open)
            .popup_menu(move |mut menu, _, _| {
                for (i, name) in templates::names().enumerate() {
                    let doc = doc.clone();
                    let item = PopupMenuItem::new(t!(name).to_string());
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        doc.update(cx, |doc, cx| start_from(doc, i, cx));
                    }));
                }
                menu
            });
        h_flex()
            .w_full()
            .flex_wrap()
            .gap_2()
            .child(document_controls("vehicles", &self.doc, &self.confirm, cx))
            .child(
                ButtonGroup::new("views")
                    .outline()
                    .small()
                    .children(views)
                    .on_click(cx.listener(|this, chosen: &Vec<usize>, _, cx| {
                        if let Some((view, _)) = chosen.first().and_then(|i| VIEWS.get(*i)) {
                            this.show_view(*view, cx);
                        }
                    })),
            )
            .child(
                Button::new("mirror")
                    .debug_selector(|| "mirror".into())
                    .outline()
                    .small()
                    .selected(mirror)
                    .label(t!("Vehicles.Vehicle.Mirror").to_string())
                    .tooltip(t!("Vehicles.Vehicle.MirrorTip").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.plan.update(cx, |plan, cx| {
                            plan.mirror = !plan.mirror;
                            cx.notify();
                        });
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .child(templates)
            .child(status_tag(&self.doc, cx))
    }

    fn centre(&self, cx: &App) -> gpui::AnyElement {
        let view = match self.view {
            View::Plan => self.plan.clone().into_any_element(),
            View::Size => self.viewport.clone().into_any_element(),
        };
        // What the fields say about their own values is under them.
        let alone = if self.doc.read(cx).is_open() {
            self.doc.read(cx).asset().validate()
        } else {
            Vec::new()
        };
        let theme = cx.theme();
        let others = self.checked.findings.iter().filter(|f| !alone.contains(f));
        let others: Vec<_> = others
            .take(3)
            .map(|finding| {
                div()
                    .debug_selector(|| "vehicle-finding".into())
                    .w_full()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .bg(theme.warning.opacity(0.12))
                    .child(format!("{} {}", finding.what, finding.fix))
            })
            .collect();
        v_flex()
            .size_full()
            .children(others)
            .child(div().flex_1().min_h_0().child(view))
            .into_any_element()
    }
}

/// Replaces the file's values with template `i`, as one step to undo. The
/// file keeps its id and what this build does not know.
pub(crate) fn start_from(
    doc: &mut Document<VehicleFile>,
    i: usize,
    cx: &mut Context<Document<VehicleFile>>,
) {
    doc.edit_field("Vehicles.Vehicle.StartFrom", "", cx, |file| {
        let mut new = templates::make(i);
        new.id.clone_from(&file.id);
        new.extra.clone_from(&file.extra);
        *file = new;
    });
}

impl EventEmitter<PanelEvent> for VehicleEditor {}

impl Focusable for VehicleEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        let asked = self.confirm.focus_handle(cx);
        asked.unwrap_or_else(|| self.focus.clone())
    }
}

impl Panel for VehicleEditor {
    fn panel_name(&self) -> &'static str {
        EDITOR
    }

    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        Some(document::tab_name(self.doc.read(cx)))
    }

    fn tab_icon(&self, _: &App) -> Option<IconName> {
        Some(crate::provider::VEHICLE_ICON)
    }

    fn tab_unsaved(&self, cx: &App) -> bool {
        self.doc.read(cx).is_dirty()
    }

    fn can_save_tab(&self, cx: &App) -> bool {
        self.doc.read(cx).is_open()
    }

    fn save_tab(&mut self, _: &mut Window, cx: &mut App) -> ui::dock::SaveTab {
        self.doc.update(cx, |doc, cx| doc.save_then(cx))
    }

    fn panel_file_path(&self, cx: &App) -> Option<PathBuf> {
        self.doc.read(cx).path().map(PathBuf::from)
    }

    fn title(&self, _: &Window, cx: &App) -> gpui::AnyElement {
        document::tab_name(self.doc.read(cx)).into_any_element()
    }

    fn set_active(&mut self, active: bool, _: &mut Window, cx: &mut App) {
        self.active = active;
        let shown = active && self.view == View::Size;
        self.viewport
            .update(cx, |viewport, cx| viewport.set_visible(shown, cx));
    }
}

impl Render for VehicleEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.doc.read(cx).is_loading() {
            return ui_common::document_io::loading_view(cx);
        }
        let shell = Shell {
            toolbar: self.toolbar(cx).into_any_element(),
            banners: file_banners("vehicles", &self.doc, cx),
            centre: self.centre(cx),
            bench: self.bench.clone().into_any_element(),
            inspector: self.inspector_element(window, cx),
            status: chrome::status_bar(&self.doc, cx),
        };
        let (background, foreground) = (cx.theme().background, cx.theme().foreground);
        let content = shell
            .element(&self.width, cx.entity_id(), cx)
            .relative()
            .key_context("VehicleEditor")
            .track_focus(&self.focus)
            .bg(background)
            .text_color(foreground)
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.doc.update(cx, Document::undo)))
            .on_action(cx.listener(|this, _: &Redo, _, cx| this.doc.update(cx, Document::redo)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.modifiers.secondary() && event.keystroke.key == "s" {
                    this.doc.update(cx, Document::save);
                    cx.stop_propagation();
                }
            }));
        self.confirm.wrap(content).into_any_element()
    }
}
