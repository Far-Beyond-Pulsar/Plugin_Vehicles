//! What the plugin registers for the editor (the `editor` feature).

use std::sync::Arc;

use engine_backend::subsystems::render::{EditorLines, EditorLinesRegistration};
use plugin_manager::PluginEditorProvider;
use vehicles_editor::common::viewport::GuideLines;
use vehicles_editor::{PROVIDER, VehicleFilesProvider};

pub(crate) fn build(p: &mut pulsar_plugins::PluginBuilder) {
    // `.vwheel` files.
    p.add(PluginEditorProvider {
        origin: p.origin(),
        id: PROVIDER,
        create: || {
            Arc::new(VehicleFilesProvider {
                origin: pulsar_plugins::origin!(),
            })
        },
    });
    // The same files for an assistant: read, check and write them, and drive
    // the test bench.
    for format in vehicles_editor::formats::formats(p.origin()) {
        p.add(format);
    }
    p.add(vehicles_editor::bench_tool::registration(p.origin()));
    // The size guides in an editor's own 3D view; nothing in any level.
    p.add(EditorLinesRegistration {
        origin: p.origin(),
        name: "vehicles.guides",
        new: |_| Box::new(GuideLines::default()),
    });
    // The wheels' rays and forces while a level plays (Project Settings >
    // Vehicles > Debug).
    p.add(EditorLinesRegistration {
        origin: p.origin(),
        name: "vehicles.debug",
        new: |_| Box::new(WheelForces::default()),
    });
}

#[derive(Default)]
struct WheelForces {
    drawn: bool,
}

impl EditorLines for WheelForces {
    fn poll(&mut self, world: &pulsar_scenedb::World) -> Option<Vec<helio::WorldVertex>> {
        let lines = vehicles_component::debug::lines(world);
        let was = std::mem::replace(&mut self.drawn, !lines.is_empty());
        (was || self.drawn).then(|| {
            lines
                .into_iter()
                .flat_map(|(ends, color)| {
                    ends.map(|position| helio::WorldVertex { position, color })
                })
                .collect()
        })
    }
}
