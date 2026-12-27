//! GPUI interface for unis.

pub mod actions;
pub mod components;
pub mod format;
pub mod i18n;
pub mod inventory;
pub mod leftover;
pub mod locator;
pub mod row_motion;
pub mod scroll_motion;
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

/// Start the GUI event loop.
pub fn run() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            inventory::bind_keys(cx);

            let available = cx
                .primary_display()
                .map(|display| display.visible_bounds().size);
            let preferred = size(px(1200.), px(760.));
            let initial = match available {
                Some(available) => size(
                    preferred.width.min(available.width * 0.94),
                    preferred.height.min(available.height * 0.92),
                ),
                None => preferred,
            };
            let minimum = match available {
                Some(available) => size(
                    px(900.).min(available.width),
                    px(560.).min(available.height),
                ),
                None => size(px(900.), px(560.)),
            };
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, initial, cx)),
                window_min_size: Some(minimum),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                window.set_window_title("unis");
                Theme::sync_system_appearance(Some(window), cx);
                cx.new(|cx| InventoryView::new(window, cx))
            })
            .detach_and_log_err(cx);
        });
}
