//! GPUI interface for unis.

pub mod actions;
pub mod changelog;
pub mod cleanup_page;
pub mod components;
pub mod context_menu;
pub mod format;
mod group_list;
pub mod i18n;
pub mod inventory;
pub mod leftover;
pub mod locator;
pub mod m8_flows;
pub mod row_motion;
pub mod scroll_motion;
pub mod settings_page;
pub mod task;
pub mod theme;

pub use actions::{AppActions, SystemActions};
pub use i18n::Locale;
pub use inventory::{
    IconSource, InventorySource, InventoryView, NoopIconSource, SettingsBackend, SystemIconSource,
    SystemInventorySource, SystemSettingsBackend,
};
pub use leftover::LeftoverPreviewView;

use gpui_kit::component::{Theme, TitleBar};
use gpui_kit::*;
use unis_core::WindowPlacement;

/// Start the GUI event loop.
pub fn run() {
    if unis_app::relaunch_without_redirection_guard() {
        return;
    }

    let initial_settings = unis_app::load_ui_settings().unwrap_or_default();
    let _self_heal = unis_app::initialize_runtime_observability(&initial_settings);
    let graphics_guard =
        unis_app::arm_graphics_startup_guard(initial_settings.diagnostics.force_software_rendering);
    let _instance_guard = if initial_settings.single_instance {
        match unis_app::acquire_single_instance() {
            unis_app::SingleInstanceOutcome::Primary(guard) => Some(guard),
            unis_app::SingleInstanceOutcome::AlreadyRunning { .. } => {
                unis_app::flush_diagnostic_logs();
                return;
            }
        }
    } else {
        None
    };

    let graphics_guard_cell = std::sync::Arc::new(graphics_guard);
    let guard_for_window = graphics_guard_cell.clone();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            inventory::bind_keys(cx);

            let available = cx.primary_display().map(|display| display.visible_bounds());
            let preferred = size(px(1200.), px(760.));
            let initial_size = match available {
                Some(bounds) => size(
                    preferred.width.min(bounds.size.width * 0.94),
                    preferred.height.min(bounds.size.height * 0.92),
                ),
                None => preferred,
            };
            let minimum = match available {
                Some(bounds) => size(
                    px(900.).min(bounds.size.width),
                    px(560.).min(bounds.size.height),
                ),
                None => size(px(900.), px(560.)),
            };
            let window_bounds = resolve_initial_window_bounds(
                initial_settings
                    .remember_window_placement
                    .then_some(initial_settings.window_placement)
                    .flatten(),
                available,
                initial_size,
                cx,
            );
            let options = WindowOptions {
                window_bounds: Some(window_bounds),
                window_min_size: Some(minimum),
                ..TitleBar::window_options()
            };
            let guard_inner = guard_for_window.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title("unis");
                Theme::sync_system_appearance(Some(window), cx);
                if let Some(guard) = guard_inner.as_ref() {
                    guard.mark_succeeded();
                }
                unis_app::settle_startup_update_state(true);
                cx.new(|cx| InventoryView::new(window, cx))
            })
            .detach_and_log_err(cx);
        });

    unis_app::flush_diagnostic_logs();
}

fn resolve_initial_window_bounds(
    saved: Option<WindowPlacement>,
    available: Option<Bounds<Pixels>>,
    default_size: Size<Pixels>,
    cx: &App,
) -> WindowBounds {
    let Some(saved) = saved else {
        return WindowBounds::centered(None, default_size, cx);
    };
    let work_area = available.map(|rect| {
        (
            f32::from(rect.origin.x).round() as i32,
            f32::from(rect.origin.y).round() as i32,
            f32::from(rect.size.width).round().max(0.) as u32,
            f32::from(rect.size.height).round().max(0.) as u32,
        )
    });
    let clamped = clamp_window_placement(saved, work_area);
    let bounds = Bounds::new(
        point(px(clamped.x as f32), px(clamped.y as f32)),
        size(px(clamped.width as f32), px(clamped.height as f32)),
    );
    if clamped.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

/// Clamp a saved window placement into a display work area (pure helper for tests and startup).
pub fn clamp_window_placement(
    saved: WindowPlacement,
    work_area: Option<(i32, i32, u32, u32)>,
) -> WindowPlacement {
    let mut placement = saved.clamped();
    if let Some((origin_x, origin_y, area_w, area_h)) = work_area {
        let max_w = area_w.max(unis_core::WINDOW_MIN_WIDTH);
        let max_h = area_h.max(unis_core::WINDOW_MIN_HEIGHT);
        placement.width = placement.width.min(max_w);
        placement.height = placement.height.min(max_h);
        let max_x = origin_x.saturating_add(area_w.saturating_sub(placement.width) as i32);
        let max_y = origin_y.saturating_add(area_h.saturating_sub(placement.height) as i32);
        placement.x = placement.x.clamp(origin_x, max_x.max(origin_x));
        placement.y = placement.y.clamp(origin_y, max_y.max(origin_y));
    }
    placement
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn clamps_offscreen_window_placement_back_onto_primary_work_area() {
        let saved = WindowPlacement {
            x: 4000,
            y: -500,
            width: 2400,
            height: 1400,
            maximized: false,
        };
        let clamped = clamp_window_placement(saved, Some((0, 0, 1920, 1040)));
        assert_eq!(clamped.width, 1920);
        assert_eq!(clamped.height, 1040);
        assert_eq!(clamped.x, 0);
        assert_eq!(clamped.y, 0);
        assert!(!clamped.maximized);
    }

    #[core::prelude::v1::test]
    fn preserves_valid_in_bounds_placement_and_maximized_flag() {
        let saved = WindowPlacement {
            x: 150,
            y: 90,
            width: 1280,
            height: 800,
            maximized: true,
        };
        let clamped = clamp_window_placement(saved, Some((0, 0, 1920, 1040)));
        assert_eq!(clamped, saved);
    }
}
