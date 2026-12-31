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
pub mod dialog;
pub mod dto;
pub mod error;
pub mod events;
pub mod linkwatch;
pub mod prefs;
pub mod smart;
pub mod warpgrid;

/// Test helper: tests that read or change `LAMINA_NO_GPU` or create a GPU device take this lock,
/// so the process-wide variable cannot flip while another test is rendering.
#[cfg(test)]
pub(crate) mod gpu_guard {
    use std::sync::{Mutex, MutexGuard};

    static LOCK: Mutex<()> = Mutex::new(());

    /// Holds the lock; restores `LAMINA_NO_GPU` to its earlier value when dropped.
    pub(crate) struct GpuGuard {
        _lock: MutexGuard<'static, ()>,
        previous: Option<std::ffi::OsString>,
    }

    /// Takes the lock and leaves `LAMINA_NO_GPU` as it is.
    pub(crate) fn lock() -> GpuGuard {
        let lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        GpuGuard { _lock: lock, previous: std::env::var_os("LAMINA_NO_GPU") }
    }

    /// Takes the lock and forces the CPU path until the guard drops.
    pub(crate) fn force_cpu() -> GpuGuard {
        let g = lock();
        std::env::set_var("LAMINA_NO_GPU", "1");
        g
    }

    impl Drop for GpuGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(v) => std::env::set_var("LAMINA_NO_GPU", v),
                None => std::env::remove_var("LAMINA_NO_GPU"),
            }
        }
    }
}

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
            commands::create_snapshot,
            commands::list_snapshots,
            commands::restore_snapshot,
            commands::restore_recovery,
            commands::pending_recovery,
            commands::discard_pending_recovery,
            commands::autosave_tick,
            commands::input_event,
            commands::set_tool,
            commands::undo,
            commands::redo,
            commands::get_history,
            commands::get_style,
            commands::open_document_dialog,
            commands::save_document_dialog,
            commands::export_svg_dialog,
            commands::set_viewport,
            commands::set_pixel_grid,
            commands::get_layers,
            commands::select_nodes,
            commands::set_node_property,
            commands::ruler_ticks,
            commands::set_guides,
            commands::get_smart_guides,
            commands::measure_at,
            commands::get_corner_widget,
            commands::get_pen_overlay,
            commands::live_corner_update,
            commands::commit_live_corner,
            commands::export_svg,
            commands::attach_surface,
            commands::render_frame,
            commands::set_frame_scale,
            commands::fit_view,
            commands::get_workspace,
            commands::set_workspace,
            commands::warp_preset,
            commands::warp_preview,
            commands::warp_apply,
            commands::set_perspective_grid,
            commands::get_perspective_grid,
            commands::snap_to_grid,
            commands::adjustments::adjustment_default,
            commands::adjustments::adjustment_create,
            commands::adjustments::adjustment_get,
            commands::adjustments::adjustment_set,
            commands::adjustments::adjustment_import_cube_dialog,
            commands::effects::fx_styles_get,
            commands::effects::fx_styles_set,
            commands::effects::fx_styles_css,
            commands::effects::fx_filters_get,
            commands::effects::fx_filter_add,
            commands::effects::fx_filter_set,
            commands::effects::fx_filter_remove,
            commands::appearance::get_appearance,
            commands::appearance::set_appearance,
            commands::appearance::reorder_appearance_item,
            commands::appearance::preview_offset_path,
            commands::appearance::offset_path,
            commands::appearance::expand_appearance,
            commands::shapebuilder::apply_boolean,
            commands::shapebuilder::shape_builder_begin,
            commands::shapebuilder::shape_builder_event,
            commands::shapebuilder::shape_builder_end,
            commands::symbols::get_symbols,
            commands::symbols::create_symbol,
            commands::symbols::update_symbol,
            commands::symbols::place_symbol,
            commands::symbols::get_symbol_instance,
            commands::symbols::set_symbol_tint,
            commands::symbols::set_symbol_transform,
            commands::symbols::reset_symbol_overrides,
            commands::symbols::delete_symbol,
            commands::patternblend::pattern_preview,
            commands::patternblend::pattern_apply,
            commands::patternblend::pattern_list,
            commands::patternblend::pattern_remove,
            commands::patternblend::blend_create,
            commands::patternblend::blend_update,
            commands::patternblend::blend_get,
            commands::tracecode::trace_preview,
            commands::tracecode::trace_apply,
            commands::tracecode::code_create,
            commands::tracecode::code_update,
            commands::tracecode::code_get,
            commands::raster::import_image,
            commands::raster::import_image_dialog,
            commands::retouch::retouch_target,
            commands::retouch::retouch_stroke,
            commands::retouch::retouch_spot_heal,
            commands::retouch::retouch_liquify,
            commands::retouch::retouch_liquify_end,
            commands::retouch::retouch_puppet_warp,
            commands::retouch::retouch_mesh_transform,
            commands::retouch::retouch_perspective_crop,
            commands::retouch::inpaint_available,
            commands::retouch::inpaint_remove,
            commands::retouch::inpaint_extend,
            commands::brush::brush_import_tip,
            commands::brush::brush_import_tip_dialog,
            commands::brush::brush_configure,
            commands::brush::brush_event,
            commands::brush::brush_cancel,
            commands::masks::mask_get,
            commands::masks::mask_add,
            commands::masks::mask_set_clip,
            commands::masks::mask_remove,
            commands::masks::mask_set_inverted,
            commands::masks::mask_paint,
            commands::masks::mask_refine,
            commands::masks::channels_get,
            commands::masks::channel_set_visible,
            commands::masks::channel_save_selection,
            commands::masks::channel_load,
            commands::masks::channel_delete,
            commands::smartcontainer::smart_container_create,
            commands::smartcontainer::smart_container_replace,
            commands::smartcontainer::smart_container_set_warp,
            commands::smartcontainer::smart_container_get,
            commands::smartcontainer::smart_container_missing,
            commands::smartcontainer::smart_container_pick_image,
            commands::selection::selection_set_tool,
            commands::selection::selection_input,
            commands::selection::selection_get,
            commands::selection::selection_select_all,
            commands::selection::selection_clear,
            commands::selection::selection_invert,
            commands::selection::selection_feather,
            commands::selection::selection_set_quick_mask,
            commands::swatches::list_swatches,
            commands::swatches::create_swatch,
            commands::swatches::edit_swatch,
            commands::swatches::delete_swatch,
            commands::swatches::apply_swatch,
            commands::swatches::list_swatch_books,
            commands::swatches::import_swatch_book,
            commands::swatches::export_swatch_book,
            commands::swatches::add_book_swatch,
            commands::swatches::recolor_palette,
            commands::swatches::recolor_preview,
            commands::swatches::recolor_apply,
            commands::swatches::harmony_wheel,
            commands::pages::pages_list,
            commands::pages::page_thumbnail,
            commands::pages::page_add,
            commands::pages::spread_add,
            commands::pages::parent_page_add,
            commands::pages::page_set_parent,
            commands::pages::page_override_item,
            commands::pages::page_set_grid,
            commands::pages::page_set_section,
            commands::pages::baseline_set,
            commands::pages::brand_generate,
            commands::text::text_create,
            commands::text::text_get,
            commands::text::text_edit,
            commands::text::text_set_style,
            commands::text::styles_list,
            commands::text::style_define,
            commands::text::style_edit,
            commands::text::style_apply,
            commands::text::text_thread,
            commands::text::text_wrap_set,
            commands::text::toc_insert,
            commands::text::note_insert,
            commands::text::glyph_list,
            commands::text::text_to_outlines,
            commands::tables::table_create,
            commands::tables::table_get,
            commands::tables::table_edit_cell,
            commands::tables::table_set_style,
            commands::tables::merge_fields,
            commands::tables::data_merge_dialog,
            commands::prepress::preflight_run,
            commands::prepress::prepress_separations,
            commands::prepress::prepress_tac_limit,
            commands::prepress::dieline_list,
            commands::prepress::dieline_tag,
            commands::prepress::dieline_untag,
            commands::prepress::package_dialog,
            commands::pdfexport::export_pdf,
            commands::pdfexport::export_pdf_dialog,
            commands::slices::slices_list,
            commands::slices::save_as_pick_dialog,
            commands::slices::export_image,
            commands::slices::slice_add,
            commands::slices::slice_edit,
            commands::slices::slice_remove,
            commands::slices::slices_export_dialog,
            commands::slices::animation_export_dialog,
            commands::autolayout::autolayout_get,
            commands::autolayout::autolayout_set,
            commands::autolayout::child_sizing_set,
            commands::autolayout::absolute_set,
            commands::autolayout::z_index_set,
            commands::autolayout::pins_set,
            commands::autolayout::breakpoints_list,
            commands::autolayout::breakpoints_set,
            commands::autolayout::frame_size_get,
            commands::autolayout::frame_resize_preview,
            commands::autolayout::frame_resize_cancel,
            commands::autolayout::frame_resize_commit,
            commands::autolayout::breakpoint_resize_to,
            commands::components::components_list,
            commands::components::override_properties,
            commands::components::component_create,
            commands::components::component_edit,
            commands::components::component_instance_create,
            commands::components::instance_get,
            commands::components::instance_variant_set,
            commands::components::instance_override_set,
            commands::components::instance_override_reset,
            commands::components::instance_prop_set,
            commands::components::instance_slot_fill,
            commands::components::instance_detach,
            commands::components::component_diff,
            commands::connectors::connector_anchor_at,
            commands::connectors::connector_create,
            commands::connectors::connector_set_ends,
            commands::connectors::connector_set_style,
            commands::connectors::connectors_list,
            commands::connectors::section_create,
            commands::connectors::section_set_collapsed,
            commands::connectors::sections_list,
            commands::connectors::set_wireframe,
            commands::connectors::get_wireframe,
            commands::comments::comments_list,
            commands::comments::comment_add,
            commands::comments::comment_reply,
            commands::comments::comment_set_status,
            commands::comments::comment_delete,
            commands::comments::comment_anchor,
            commands::comments::comments_export_json,
            commands::comments::comments_export_dialog,
            commands::tokens::tokens_list,
            commands::tokens::token_collection_create,
            commands::tokens::token_mode_add,
            commands::tokens::token_value_set,
            commands::tokens::token_bind,
            commands::tokens::token_unbind,
            commands::tokens::token_mode_override_set,
            commands::tokens::token_node_info,
            commands::tokens::tokens_import_dialog,
            commands::tokens::tokens_export_dialog,
            commands::tokens::tokens_export_platform_dialog,
            commands::inspect::inspect_node,
            commands::inspect::inspect_measure,
            commands::inspect::inspect_pin,
            commands::inspect::inspect_annotations,
            commands::inspect::annotation_add,
            commands::inspect::annotation_edit,
            commands::inspect::annotation_remove,
            commands::jobs::jobs_list,
            commands::jobs::job_cancel,
            commands::jobs::jobs_clear_finished,
            commands::play::play_targets,
            commands::interactions::interactions_list,
            commands::interactions::interaction_node_at,
            commands::interactions::interaction_connect,
            commands::interactions::interaction_add,
            commands::interactions::interaction_edit,
            commands::interactions::interaction_remove,
            commands::interactions::variables_list,
            commands::interactions::variable_set,
            commands::interactions::flows_list,
            commands::interactions::flow_add,
            commands::a11y::a11y_audit,
            commands::a11y::a11y_apply_fix,
            commands::a11y::a11y_get,
            commands::a11y::a11y_set_alt,
            commands::a11y::a11y_set_decorative,
            commands::a11y::a11y_set_role,
            commands::a11y::a11y_set_order,
            commands::a11y::a11y_set_view,
            commands::a11y::view_fx_get,
            commands::a11y::view_effects_frame,
            commands::colour::colour_settings_get,
            commands::colour::colour_settings_set,
            commands::colour::colour_builtin_profiles,
            commands::colour::colour_choose_profile,
            commands::colour::colour_set_view,
            commands::play::play_start,
            commands::play::play_view,
            commands::play::play_event,
            commands::play::play_tick,
            commands::play::play_stop,
            commands::play::play_behavior_get,
            commands::play::play_behavior_set,
        ])
        .events(collect_events![
            events::LayersChanged,
            events::SelectionChanged,
            events::Notification,
            events::DirtyChanged,
            events::HistoryChanged,
            events::JobProgress,
        ])
        // Results of background jobs travel as JSON in `JobInfoDto::payload`. No command
        // returns these types any more, so register them for the UI to parse the payload.
        .typ::<core::pdfexport::PdfExportOutcomeDto>()
        .typ::<core::prepress::PackageReportDto>()
        .typ::<core::tables::MergeReportDto>()
        .typ::<core::slices::SliceExportReportDto>()
}

/// TypeScript source for the bridge, as written to [`BINDINGS_PATH`].
pub fn typescript_bindings() -> Result<String, String> {
    bridge_builder().export_str(Typescript::default()).map_err(|e| e.to_string())
}

/// Starts the desktop app. Debug builds also refresh the TypeScript bindings.
pub fn run() {
    // Installed fonts become available to text layout and rendering (Req 36.7).
    lamina_text::global_fonts().add_provider(std::sync::Arc::new(lamina_text::SystemFonts::scan()));
    let builder = bridge_builder();

    #[cfg(debug_assertions)]
    if let Err(e) = builder.export(Typescript::default(), BINDINGS_PATH) {
        eprintln!("lamina: could not write TypeScript bindings: {e}");
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(commands::AppState::default())
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            builder.mount_events(app);
            // Keep autosave files of untitled documents in the app data directory.
            use tauri::Manager as _;
            if let Ok(dir) = app.path().app_data_dir() {
                app.state::<commands::AppState>().set_recovery_dir(dir.join("recovery"));
                app.state::<commands::AppState>().set_prefs_dir(dir);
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
