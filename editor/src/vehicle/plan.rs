//! The vehicle from above and from the side, front to the left: where the
//! wheels, the centre of mass, the seats and the collision shapes are, each
//! dragged to where it should be.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, Entity, EventEmitter, IntoElement, Pixels, Point, Render, Subscription,
    Window, point, px,
};
use rust_i18n::t;
use ui::ActiveTheme as _;
use vehicles_assets::VehicleFile;
use vehicles_assets::vehicle::{ShapeData, ShapeKind};

use crate::common::chart::{Align, dashed, dot, line, text};
use crate::common::document::Document;
use crate::common::drag::{self, DragChart};

/// Places are kept to the centimetre.
const SNAP: f64 = 0.01;
/// The share of the chart's height the view from above has.
const ABOVE: f32 = 0.55;
/// A wheel whose file is not read yet, radius and width.
pub(crate) const WHEEL: (f32, f32) = (0.31, 0.2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum What {
    Wheel { axle: usize, wheel: usize },
    CentreOfMass,
    Seat(usize),
    Shape(usize),
}

/// A point that can be dragged, in one of the two views.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Handle {
    pub what: What,
    pub side: bool,
}

/// Metres to pixels for both views, which share the axis along the vehicle.
#[derive(Clone, Copy, Debug)]
struct Frame {
    /// Pixels per metre.
    scale: f32,
    /// The z in the middle of the chart, and the y in the middle of the side
    /// view.
    middle: (f32, f32),
    /// The pixel of that z, of x = 0 above and of the middle y beside.
    at: (f32, f32, f32),
}

impl Frame {
    fn of(file: &VehicleFile, radius: f32, bounds: Bounds<Pixels>) -> Self {
        let mut z = (-1.0f32, 1.0f32);
        let mut y = (0.0f32, 1.0f32);
        let mut x = 0.8f32;
        let mut take = |center: [f64; 3], half: [f32; 3]| {
            let c = center.map(|v| v as f32);
            x = x.max(c[0].abs() + half[0]);
            y = (y.0.min(c[1] - half[1]), y.1.max(c[1] + half[1]));
            z = (z.0.min(c[2] - half[2]), z.1.max(c[2] + half[2]));
        };
        for axle in &file.axles {
            for place in &axle.wheels {
                take(place.mount, [0.15, radius, radius]);
            }
        }
        for shape in &file.shapes {
            take(shape.center, half(shape));
        }
        for seat in &file.seats {
            take(seat.at, [0.1; 3]);
        }
        take(file.center_of_mass, [0.1; 3]);
        let width = f32::from(bounds.size.width).max(1.0);
        let height = f32::from(bounds.size.height).max(1.0);
        let (above, beside) = (height * ABOVE, height * (1.0 - ABOVE));
        let scale = ((width - 40.0) / (z.1 - z.0 + 0.4))
            .min((above - 30.0) / (2.0 * x + 0.3))
            .min((beside - 30.0) / (y.1 - y.0 + 0.3))
            .max(5.0);
        let left = f32::from(bounds.left());
        let top = f32::from(bounds.top());
        Self {
            scale,
            middle: ((z.0 + z.1) * 0.5, (y.0 + y.1) * 0.5),
            at: (
                left + width * 0.5,
                top + above * 0.5,
                top + above + beside * 0.5,
            ),
        }
    }

    /// From above: nose left, the vehicle's right (+x) up.
    fn above(&self, x: f32, z: f32) -> Point<Pixels> {
        point(self.along(z), px(self.at.1 - x * self.scale))
    }

    fn beside(&self, y: f32, z: f32) -> Point<Pixels> {
        point(
            self.along(z),
            px(self.at.2 - (y - self.middle.1) * self.scale),
        )
    }

    fn along(&self, z: f32) -> Pixels {
        px(self.at.0 + (z - self.middle.0) * self.scale)
    }

    fn of_place(&self, place: [f64; 3], side: bool) -> Point<Pixels> {
        let [x, y, z] = place.map(|v| v as f32);
        if side {
            self.beside(y, z)
        } else {
            self.above(x, z)
        }
    }

    /// `place` moved to `at` in the view it is dragged in.
    fn moved(&self, place: [f64; 3], at: Point<Pixels>, side: bool) -> [f64; 3] {
        let snap = |v: f32| (f64::from(v) / SNAP).round() * SNAP;
        let [mut x, mut y, _] = place;
        let z = snap(self.middle.0 + (f32::from(at.x) - self.at.0) / self.scale);
        if side {
            y = snap(self.middle.1 + (self.at.2 - f32::from(at.y)) / self.scale);
        } else {
            x = snap((self.at.1 - f32::from(at.y)) / self.scale);
        }
        [x, y, z]
    }
}

/// Half of a shape's extent along x, y and z, its rotation left out.
pub(crate) fn half(shape: &ShapeData) -> [f32; 3] {
    let radius = shape.radius.unwrap_or(0.5) as f32;
    match shape.kind {
        ShapeKind::Sphere => [radius; 3],
        ShapeKind::Capsule => {
            let tall = shape.height.unwrap_or(0.0) as f32 * 0.5 + radius;
            [radius, tall, radius]
        }
        ShapeKind::Box | ShapeKind::Other(_) => {
            shape.size.unwrap_or([1.0; 3]).map(|v| v as f32 * 0.5)
        }
    }
}

fn place_of(file: &VehicleFile, what: What) -> Option<[f64; 3]> {
    match what {
        What::Wheel { axle, wheel } => {
            let place = file.axles.get(axle)?.wheels.get(wheel)?;
            Some(place.mount)
        }
        What::CentreOfMass => Some(file.center_of_mass),
        What::Seat(i) => file.seats.get(i).map(|seat| seat.at),
        What::Shape(i) => file.shapes.get(i).map(|shape| shape.center),
    }
}

/// Puts `what` at `to`. An axle stays straight: its wheels share the place
/// along the vehicle and the height; with `mirror`, the wheel on the other
/// side moves the other way.
pub(crate) fn put(file: &mut VehicleFile, what: What, to: [f64; 3], side: bool, mirror: bool) {
    match what {
        What::Wheel { axle, wheel } => {
            let Some(axle) = file.axles.get_mut(axle) else {
                return;
            };
            let Some(from) = axle.wheels.get(wheel).map(|place| place.mount) else {
                return;
            };
            let across = axle
                .wheels
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != wheel)
                .find(|(_, other)| mirror && (other.mount[0] + from[0]).abs() < 0.05)
                .map(|(i, _)| i);
            for (i, place) in axle.wheels.iter_mut().enumerate() {
                place.mount[2] = to[2];
                if side {
                    place.mount[1] = to[1];
                }
                if !side && i == wheel {
                    place.mount[0] = to[0];
                }
                if !side && Some(i) == across {
                    place.mount[0] = -to[0];
                }
            }
        }
        What::CentreOfMass => file.center_of_mass = to,
        What::Seat(i) => {
            if let Some(seat) = file.seats.get_mut(i) {
                // Where one gets out goes along with the seat.
                seat.exit[2] += to[2] - seat.at[2];
                seat.at = to;
            }
        }
        What::Shape(i) => {
            if let Some(shape) = file.shapes.get_mut(i) {
                shape.center = to;
            }
        }
    }
}

struct Drag {
    handle: Handle,
    /// Kept while dragging, so the chart holds still under the pointer.
    frame: Frame,
    /// From the pointer to the point taken hold of.
    off: Point<Pixels>,
}

pub(crate) enum PlanEvent {
    /// A wheel was taken hold of: its axle is the one shown.
    Picked,
}

pub struct PlanChart {
    doc: Entity<Document<VehicleFile>>,
    /// By axle: the radius and width of its wheel.
    pub(crate) wheels: Vec<(f32, f32)>,
    /// The axle the inspector shows.
    pub(crate) axle: usize,
    pub(crate) mirror: bool,
    drag: Option<Drag>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    _drawn_again: Subscription,
}

impl EventEmitter<PlanEvent> for PlanChart {}

impl PlanChart {
    pub fn new(doc: Entity<Document<VehicleFile>>, cx: &mut Context<Self>) -> Self {
        let _drawn_again = cx.observe(&doc, |_, _, cx| cx.notify());
        Self {
            doc,
            wheels: Vec::new(),
            axle: 0,
            mirror: true,
            drag: None,
            bounds: Rc::default(),
            _drawn_again,
        }
    }

    fn wheel(&self, axle: usize) -> (f32, f32) {
        self.wheels.get(axle).copied().unwrap_or(WHEEL)
    }

    fn frame(&self, file: &VehicleFile) -> Frame {
        if let Some(drag) = &self.drag {
            return drag.frame;
        }
        let radius = self.wheels.iter().map(|w| w.0).fold(WHEEL.0, f32::max);
        Frame::of(file, radius, self.bounds.get())
    }

    /// Where the draggable points are. A wheel comes before what lies under
    /// it.
    pub(crate) fn handles(&self, cx: &App) -> Vec<(Handle, Point<Pixels>)> {
        let file = self.doc.read(cx).asset();
        let frame = self.frame(file);
        let wheels = file.axles.iter().enumerate().flat_map(|(axle, data)| {
            (0..data.wheels.len()).map(move |wheel| What::Wheel { axle, wheel })
        });
        let all = wheels
            .chain([What::CentreOfMass])
            .chain((0..file.seats.len()).map(What::Seat))
            .chain((0..file.shapes.len()).map(What::Shape));
        all.filter_map(|what| place_of(file, what).map(|place| (what, place)))
            .flat_map(|(what, place)| {
                [false, true].map(|side| (Handle { what, side }, frame.of_place(place, side)))
            })
            .collect()
    }

    fn outline(points: &[Point<Pixels>], width: f32, color: gpui::Hsla, window: &mut Window) {
        let mut around = points.to_vec();
        around.extend(points.first().copied());
        line(&around, width, color, window);
    }
}

impl DragChart for PlanChart {
    fn bounds(&self) -> &Rc<Cell<Bounds<Pixels>>> {
        &self.bounds
    }

    fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn press(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.doc.read(cx).is_open() {
            return;
        }
        let handles = self.handles(cx);
        let Some(handle) = drag::nearest(handles.iter().copied(), at) else {
            return;
        };
        let Some((_, there)) = handles.into_iter().find(|(h, _)| *h == handle) else {
            return;
        };
        let frame = self.frame(self.doc.read(cx).asset());
        self.drag = Some(Drag {
            handle,
            frame,
            off: there - at,
        });
        if let What::Wheel { axle, .. } = handle.what {
            self.axle = axle;
            cx.emit(PlanEvent::Picked);
        }
        cx.notify();
    }

    fn pull(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        let (handle, frame, at) = (drag.handle, drag.frame, at + drag.off);
        let mirror = self.mirror;
        self.doc.update(cx, |doc, cx| {
            let Some(place) = place_of(doc.asset(), handle.what) else {
                return;
            };
            let to = frame.moved(place, at, handle.side);
            if to != place {
                doc.edit_field("Vehicles.Vehicle.Move", "drag", cx, |file| {
                    put(file, handle.what, to, handle.side, mirror);
                });
            }
        });
    }

    fn let_go(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.doc.update(cx, |doc, _| doc.end_gesture());
            cx.notify();
        }
    }

    fn paint(&self, window: &mut Window, cx: &mut App) {
        let theme = cx.theme();
        let (ink, muted, faint) = (theme.foreground, theme.muted_foreground, theme.border);
        let (picked, mass, seat) = (theme.info, theme.warning, theme.success);
        let back = theme.background;
        let file = self.doc.read(cx).asset().clone();
        let frame = self.frame(&file);
        let bounds = self.bounds.get();

        // The ground beside, the middle line above.
        let ends = [bounds.left() + px(8.0), bounds.right() - px(8.0)];
        let ground = frame.beside(0.0, 0.0).y;
        line(&ends.map(|x| point(x, ground)), 1.0, muted, window);
        let middle = frame.above(0.0, 0.0).y;
        dashed(&ends.map(|x| point(x, middle)), 1.0, faint, window);
        let corner = bounds.origin + point(px(8.0), px(6.0));
        let name = t!("Vehicles.Vehicle.FromAbove").to_string();
        text(name, corner, Align::Left, muted, window, cx);
        let below = point(
            corner.x,
            bounds.top() + bounds.size.height * ABOVE + px(2.0),
        );
        let name = t!("Vehicles.Vehicle.FromSide").to_string();
        text(name, below, Align::Left, muted, window, cx);

        for shape in &file.shapes {
            let [hx, hy, hz] = half(shape);
            let [x, y, z] = shape.center.map(|v| v as f32);
            let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
            let above = corners.map(|(a, b)| frame.above(x + a * hx, z + b * hz));
            let beside = corners.map(|(a, b)| frame.beside(y + a * hy, z + b * hz));
            Self::outline(&above, 1.0, muted, window);
            Self::outline(&beside, 1.0, muted, window);
        }

        for (a, axle) in file.axles.iter().enumerate() {
            let (radius, width) = self.wheel(a);
            let (color, thick) = if a == self.axle {
                (picked, 2.5)
            } else {
                (ink, 1.5)
            };
            let mut across: Vec<_> = axle.wheels.iter().map(|place| place.mount).collect();
            across.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let joined: Vec<_> = across.iter().map(|m| frame.of_place(*m, false)).collect();
            line(&joined, 1.0, color, window);
            for place in &axle.wheels {
                let [x, y, z] = place.mount.map(|v| v as f32);
                let half = width * 0.5;
                let above = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                    .map(|(a, b)| frame.above(x + a * half, z + b * radius));
                Self::outline(&above, thick, color, window);
                let round: Vec<_> = (0..32)
                    .map(|i| {
                        let (sin, cos) = (i as f32 / 32.0 * std::f32::consts::TAU).sin_cos();
                        frame.beside(y + sin * radius, z + cos * radius)
                    })
                    .collect();
                Self::outline(&round, thick, color, window);
            }
        }

        for (handle, at) in self.handles(cx) {
            match handle.what {
                What::Wheel { axle, .. } => {
                    let edge = if axle == self.axle { picked } else { ink };
                    dot(at, 5.0, back, Some(edge), window);
                }
                What::CentreOfMass => {
                    dot(at, 6.0, mass, Some(back), window);
                    let name = t!("Vehicles.Vehicle.CentreMark").to_string();
                    let beside = at + point(px(9.0), px(-7.0));
                    text(name, beside, Align::Left, mass, window, cx);
                }
                What::Seat(_) => dot(at, 5.0, seat, Some(back), window),
                What::Shape(_) => dot(at, 3.5, muted, None, window),
            }
        }
    }
}

impl Render for PlanChart {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        drag::element(self, "plan-chart", cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{What, put};
    use crate::vehicle::templates;

    #[::core::prelude::v1::test]
    fn an_axle_stays_straight_and_mirrored() {
        let mut file = templates::make(0);
        let wheel = What::Wheel { axle: 0, wheel: 0 };
        put(&mut file, wheel, [-0.8, 0.31, -1.4], false, true);
        let at: Vec<_> = file.axles[0].wheels.iter().map(|w| w.mount).collect();
        assert_eq!(at, [[-0.8, 0.31, -1.4], [0.8, 0.31, -1.4]]);
        put(&mut file, wheel, [-0.9, 0.4, -1.4], false, false);
        assert_eq!(file.axles[0].wheels[1].mount[0], 0.8);
        // From the side: the height of both, the width of neither.
        put(&mut file, wheel, [0.0, 0.35, -1.3], true, true);
        let at: Vec<_> = file.axles[0].wheels.iter().map(|w| w.mount).collect();
        assert_eq!(at, [[-0.9, 0.35, -1.3], [0.8, 0.35, -1.3]]);
    }
}
