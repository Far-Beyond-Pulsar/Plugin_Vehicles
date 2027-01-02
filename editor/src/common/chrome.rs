//! What surrounds every vehicle editor besides the file's own controls
//! ([`ui_asset_editor::toolbar`]): its sections and findings.

use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, div,
};
use rust_i18n::t;
use ui::button::{Button, ButtonVariants as _};
use ui::menu::{DropdownMenu as _, PopupMenuItem};
use ui::{ActiveTheme as _, Sizable as _, StyledExt as _, v_flex};
use ui_common::chrome;
use vehicles_assets::{Finding, Severity};

use super::bench::{Bench, TestCar};
use super::document::{Asset, Document};

/// How many findings the file has; `None`: nothing to say.
pub fn status_bar<A: Asset>(doc: &Entity<Document<A>>, cx: &App) -> Option<AnyElement> {
    let read = doc.read(cx);
    let count = if read.is_open() {
        read.asset().findings().len()
    } else {
        0
    };
    let text = match count {
        0 => return None,
        1 => t!("Vehicles.Status.Finding").to_string(),
        _ => t!("Vehicles.Status.Findings", count = count).to_string(),
    };
    let bar = chrome::status_bar(cx)
        .text_xs()
        .text_color(cx.theme().warning)
        .child(text);
    Some(bar.into_any_element())
}

/// The vehicle a part is tested on, and the others it can be.
pub fn car_menu(bench: &Entity<Bench>, cx: &App) -> impl IntoElement + use<> {
    let bench = bench.clone();
    let read = bench.read(cx);
    let name = read.car_name().unwrap_or_default();
    let label = if name.is_empty() {
        t!("Vehicles.Bench.Car").to_string()
    } else {
        t!("Vehicles.Bench.TestedIn", name = name).to_string()
    };
    let (project, chosen) = (read.project().clone(), read.car().clone());
    Button::new("test-car")
        .ghost()
        .small()
        .label(label)
        .tooltip(t!("Vehicles.Bench.CarTip").to_string())
        .popup_menu(move |mut menu, _, _| {
            let files = project.vehicles.iter().map(|path| {
                let name = path.rsplit('/').next().unwrap_or(path);
                (name.to_owned(), TestCar::File(path.clone()))
            });
            let any = (t!("Vehicles.Bench.AnyCar").to_string(), TestCar::Any);
            let shipped = (t!("Vehicles.Bench.Example").to_string(), TestCar::Example);
            for (name, car) in std::iter::once(any).chain(files).chain([shipped]) {
                let bench = bench.clone();
                let item = PopupMenuItem::new(name).checked(chosen == car);
                menu = menu.item(item.on_click(move |_, _, cx| {
                    let car = car.clone();
                    bench.update(cx, |bench, cx| bench.set_car(car, cx));
                }));
            }
            menu.scrollable()
        })
}

/// A titled part of an inspector.
pub fn section(
    title: impl Into<SharedString>,
    rows: impl IntoIterator<Item = AnyElement>,
) -> impl IntoElement {
    v_flex()
        .w_full()
        .gap_1()
        .px_3()
        .py_2()
        .child(div().pb_1().text_sm().font_semibold().child(title.into()))
        .children(rows)
}

/// What `vehicles_assets` says about the value at `at`, under its row.
pub fn findings_at(findings: &[Finding], at: &str, cx: &App) -> Vec<AnyElement> {
    findings_where(findings, at, |finding| finding.at == at, cx)
}

/// What it says about `list` and everything in it.
pub fn findings_in(findings: &[Finding], list: &str, cx: &App) -> Vec<AnyElement> {
    let inside = |finding: &Finding| {
        let rest = finding.at.strip_prefix(list);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['[', '.']))
    };
    findings_where(findings, list, inside, cx)
}

fn findings_where(
    findings: &[Finding],
    at: &str,
    which: impl Fn(&Finding) -> bool,
    cx: &App,
) -> Vec<AnyElement> {
    let theme = cx.theme();
    let here = findings.iter().filter(|finding| which(finding));
    here.map(|finding| {
        let color = match finding.severity {
            Severity::Error => theme.danger,
            Severity::Warning => theme.warning,
        };
        let selector = format!("finding-{at}");
        v_flex()
            .debug_selector(move || selector)
            .w_full()
            .px_2()
            .py_1()
            .rounded(theme.radius)
            .text_xs()
            .bg(color.opacity(0.12))
            .border_1()
            .border_color(color.opacity(0.4))
            .child(finding.what.clone())
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(finding.fix.clone()),
            )
            .into_any_element()
    })
    .collect()
}
