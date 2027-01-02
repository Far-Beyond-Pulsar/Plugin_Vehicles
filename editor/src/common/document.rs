//! The vehicle editors' document: [`ui_asset_editor::document`] with what is
//! the vehicle editors' own.
//!
//! The value is the file as written, with what this build does not know. It is
//! never repaired behind the author's back: `vehicles_assets` says what cannot
//! be used ([`Asset::findings`]), the editor shows it at the value, and only
//! what is simulated is repaired.

use std::path::PathBuf;

use gpui::{Context, SharedString};
use plugin_editor_api::UndoService;
use rust_i18n::t;
use ui_asset_editor::document::{Kind, Text};
use vehicles_assets::Finding;

/// One of the plugin's files, as an editor sees it.
pub trait Asset: vehicles_assets::Document + Clone + PartialEq + Default + Send + 'static {
    /// The file's own id. A new file gets one when it is first saved.
    fn id(&mut self) -> &mut String;
    /// What is wrong with the file alone.
    fn findings(&self) -> Vec<Finding>;
    /// What "start over" gives in place of an unreadable file.
    fn fresh() -> Self {
        Self::default()
    }
}

impl Asset for vehicles_assets::WheelFile {
    fn id(&mut self) -> &mut String {
        &mut self.id
    }

    fn findings(&self) -> Vec<Finding> {
        self.validate()
    }
}

impl Asset for vehicles_assets::EngineFile {
    fn id(&mut self) -> &mut String {
        &mut self.id
    }

    fn findings(&self) -> Vec<Finding> {
        self.validate()
    }
}

impl Asset for vehicles_assets::VehicleFile {
    fn id(&mut self) -> &mut String {
        &mut self.id
    }

    fn findings(&self) -> Vec<Finding> {
        self.validate()
    }

    fn fresh() -> Self {
        crate::vehicle::new_file()
    }
}

/// The vehicle editors' [`Kind`] of all three files.
pub struct Editors;

pub type Document<A> = ui_asset_editor::document::Document<Editors, A>;

impl<A: Asset> Kind<A> for Editors {
    const LOG_NAME: &'static str = "vehicles";
    /// A locale key, as the label of every edit is.
    const START_OVER: &'static str = "Vehicles.File.StartOver";

    fn shared_fields() -> &'static [&'static str] {
        &[]
    }

    fn new_default() -> A {
        A::fresh()
    }

    /// A file without an id gets one here; the next save writes it, and it is
    /// not an edit of the author's.
    fn parse(text: &str) -> Result<(A, Vec<String>), String> {
        let mut value = A::load(text).map_err(|error| error.to_string())?;
        if value.id().is_empty() {
            *value.id() = uuid::Uuid::new_v4().to_string();
        }
        Ok((value, Vec::new()))
    }

    fn to_text(asset: &A) -> String {
        asset.save()
    }

    fn format() -> Option<(&'static str, u32)> {
        Some(("version", vehicles_assets::document::VERSION))
    }

    /// [`vehicles_assets::LoadError::Newer`] says it all.
    fn newer_text(error: &str) -> String {
        error.to_owned()
    }

    fn text(text: Text<'_>) -> String {
        match text {
            Text::NewDocument => t!("Vehicles.File.New"),
            Text::Edit(label) => t!(label),
            Text::Save => t!("Vehicles.File.Save"),
            Text::SaveTip => t!("Vehicles.File.SaveTip"),
            Text::RevertTip => t!("Vehicles.File.RevertTip"),
            Text::Undo => t!("Vehicles.File.Undo"),
            Text::UndoNamed(name) => t!("Vehicles.File.UndoNamed", name = name),
            Text::Redo => t!("Vehicles.File.Redo"),
            Text::RedoNamed(name) => t!("Vehicles.File.RedoNamed", name = name),
            Text::StatusUnreadable => t!("Vehicles.Status.ReadOnly"),
            Text::StatusSaveFailed => t!("Vehicles.Status.SaveFailed"),
            Text::StatusUnsaved => t!("Vehicles.Status.Unsaved"),
            Text::StatusNotOnDisk => t!("Vehicles.Status.NotOnDisk"),
            Text::StatusReloaded => t!("Vehicles.Status.Reloaded"),
            Text::StatusSaved => t!("Vehicles.Status.Saved"),
            Text::BannerUnreadable(why) => t!("Vehicles.File.Unreadable", why = why),
            Text::StartOver => t!("Vehicles.File.StartOver"),
            Text::BannerSaveFailed(why) => t!("Vehicles.File.NotSaved", why = why),
            Text::BannerRepaired(notes) => t!("Vehicles.File.Repaired", notes = notes),
            Text::Dismiss => t!("Vehicles.File.Dismiss"),
            Text::BannerChangedOnDisk => t!("Vehicles.File.ChangedElsewhere"),
            Text::KeepMine => t!("Vehicles.File.KeepMine"),
            Text::LoadTheirs => t!("Vehicles.File.LoadTheirs"),
            Text::CancelSave => t!("Vehicles.File.CancelSave"),
        }
        .to_string()
    }
}

/// Reads the file and follows it on disk, sharing its history with `undo`.
pub fn open<A: Asset>(
    path: PathBuf,
    undo: Option<&UndoService>,
    cx: &mut Context<Document<A>>,
) -> Document<A> {
    let mut doc = Document::open(Some(path), cx);
    if let Some(undo) = undo {
        doc.adopt_undo(undo);
    }
    doc
}

/// The file's name with its extension, which tells the three files apart.
pub fn tab_name<A: Asset>(doc: &Document<A>) -> SharedString {
    let name = doc.path().and_then(|path| path.file_name());
    name.map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
        .into()
}
