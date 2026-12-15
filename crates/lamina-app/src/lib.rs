//! lamina-app: the Tauri shell and the typed command bridge between the Rust core and the
//! TypeScript UI (Requirement 15.3).
//!
//! * [`dto`], [`error`] and [`events`] define the types that cross the bridge. TypeScript
//!   bindings are generated from them by `specta` into `ui/src/bindings.ts`.
//! * [`core::AppCore`] holds all bridge logic and has no Tauri types, so it is unit-tested
//!   without a window or a GPU.
//! * [`commands`] are thin Tauri wrappers around `AppCore`.

pub mod commands;
pub mod core;
pub mod dto;
pub mod error;
pub mod events;

use specta_typescript::Typescript;
use tauri_specta::{collect_commands, collect_events, Builder};

/// Where the generated TypeScript bindings are written, relative to this crate.
pub const BINDINGS_PATH: &str = "../../ui/src/bindings.ts";

/// The command and event registry. Used both to run the app and to generate bindings.
pub fn bridge_builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            commands::new_document,
            commands::open_document,
            commands::save_document,
            commands::restore_recovery,
            commands::pending_recovery,
            commands::discard_pending_recovery,
            commands::autosave_tick,
            commands::input_event,
            commands::set_tool,
            commands::undo,
            commands::redo,
            commands::set_viewport,
            commands::set_pixel_grid,
            commands::get_layers,
            commands::select_nodes,
            commands::set_node_property,
            commands::ruler_ticks,
            commands::export_svg,
            commands::attach_surface,
            commands::render_frame,
        ])
        .events(collect_events![
            events::LayersChanged,
            events::SelectionChanged,
            events::Notification,
            events::DirtyChanged,
        ])
}

/// TypeScript source for the bridge, as written to [`BINDINGS_PATH`].
pub fn typescript_bindings() -> Result<String, String> {
    bridge_builder().export_str(Typescript::default()).map_err(|e| e.to_string())
}

/// Starts the desktop app. Debug builds also refresh the TypeScript bindings.
pub fn run() {
    let builder = bridge_builder();

    #[cfg(debug_assertions)]
    if let Err(e) = builder.export(Typescript::default(), BINDINGS_PATH) {
        eprintln!("lamina: could not write TypeScript bindings: {e}");
    }

    tauri::Builder::default()
        .manage(commands::AppState::default())
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            builder.mount_events(app);
            // Keep autosave files of untitled documents in the app data directory.
            use tauri::Manager as _;
            if let Ok(dir) = app.path().app_data_dir() {
                app.state::<commands::AppState>().set_recovery_dir(dir.join("recovery"));
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Lamina");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ui/src/bindings.ts` must match the Rust types. Run with `LAMINA_UPDATE_BINDINGS=1` to
    /// rewrite it after changing a command or type.
    #[test]
    fn typescript_bindings_are_current() {
        let generated = typescript_bindings().expect("bindings generate");
        for name in [
            "newDocument", "openDocument", "saveDocument", "inputEvent", "undo", "redo", "setViewport",
            "getLayers", "setNodeProperty", "exportSvg", "restoreRecovery", "layersChanged",
            "selectionChanged", "notification", "dirtyChanged",
        ] {
            assert!(generated.contains(name), "bindings are missing `{name}`");
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(BINDINGS_PATH);
        if std::env::var_os("LAMINA_UPDATE_BINDINGS").is_some() {
            std::fs::write(&path, &generated).expect("write bindings");
            return;
        }
        let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
        let norm = |s: &str| s.replace("\r\n", "\n").trim().to_owned();
        assert_eq!(
            norm(&on_disk),
            norm(&generated),
            "ui/src/bindings.ts is stale; run `LAMINA_UPDATE_BINDINGS=1 cargo test -p lamina-app`"
        );
    }
}
