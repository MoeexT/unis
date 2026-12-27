use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::px;
use unis_core::{
    AppSource, ColumnWidths, EffectiveMotion, INSTALL_DATE_COLUMN_MIN_WIDTH, InstallScope,
    InstalledApp, NAME_COLUMN_MIN_WIDTH, PUBLISHER_COLUMN_MIN_WIDTH, SIZE_COLUMN_MIN_WIDTH,
    VERSION_COLUMN_MIN_WIDTH,
};

use crate::theme;

use super::{
    AppCategory, AppFilter, AppSortKey, AppTable, Locale, SortDirection, fit_column_widths,
};

#[test]
fn table_delegate_filters_hides_and_sorts_indices() {
    let mut table = AppTable::new(Locale::En);
    let mut system = test_app("system", "Zeta Component");
    system.system_component = true;
    let mut big = test_app("big", "Beta");
    big.estimated_size_kb = Some(2048);
    let mut small = test_app("small", "alpha");
    small.estimated_size_kb = Some(100);
    let snapshot: Arc<[InstalledApp]> = Arc::from(vec![system, big, small].into_boxed_slice());

    table.replace_snapshot(snapshot, AppFilter::new());
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.app_id_at(0), Some("small"));
    assert_eq!(table.app_id_at(1), Some("big"));

    table.set_sort(AppSortKey::Size, SortDirection::Descending);
    assert_eq!(table.app_id_at(0), Some("big"));
    assert_eq!(table.app_id_at(1), Some("small"));

    table.set_filter(AppFilter {
        query: "zeta".to_string(),
        category: AppCategory::SystemComponents,
        ..AppFilter::default()
    });
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.app_id_at(0), Some("system"));

    table.set_filter(AppFilter::new());
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.row_of_id("big"), Some(0));
    assert_eq!(table.row_of_id("system"), None);

    table.reset_sort();
    assert_eq!(table.app_id_at(0), Some("small"));
}

#[test]
fn row_motion_starts_only_when_an_added_row_is_rendered() {
    let mut big = test_app("big", "Beta");
    let mut small = test_app("small", "alpha");
    small.estimated_size_kb = Some(100);
    big.estimated_size_kb = Some(2048);
    let snapshot: Arc<[InstalledApp]> = Arc::from(vec![big, small].into_boxed_slice());
    let alpha_only = AppFilter {
        query: "alpha".to_string(),
        ..Default::default()
    };

    let mut table = AppTable::new(Locale::En);
    table.replace_snapshot(snapshot, AppFilter::new());
    let start = Instant::now();
    let full = theme::motion_spec(EffectiveMotion::Full);
    table.set_filter_with_motion(alpha_only.clone(), full, start);
    table.set_filter_with_motion(AppFilter::new(), full, start);
    assert!(
        table.row_entries.is_empty(),
        "offscreen rows must not start animation state before rendering"
    );
    assert!(table.pending_row_entries.contains_key("big"));
    let entering = table.row_frame(1, full, start);
    assert!(entering.active);
    assert!(entering.opacity < 0.1);
    assert_eq!(entering.offset, full.row_offset);
    assert!(table.pending_row_entries.is_empty());
    assert!(table.row_entries.contains_key("big"));
    let settled = table.row_frame(1, full, start + Duration::from_millis(200));
    assert!(!settled.active);
    assert_eq!(settled.opacity, 1.0);
    assert!(!table.row_entries.contains_key("big"));

    let reduced = theme::motion_spec(EffectiveMotion::Reduced);
    table.set_filter_with_motion(alpha_only.clone(), reduced, start);
    table.set_filter_with_motion(AppFilter::new(), reduced, start);
    let entering = table.row_frame(1, reduced, start);
    assert!(entering.active);
    assert_eq!(entering.offset, px(0.));
    assert!(entering.opacity < 1.0);

    let off = theme::motion_spec(EffectiveMotion::Off);
    table.set_filter_with_motion(alpha_only, off, start);
    table.set_filter_with_motion(AppFilter::new(), off, start);
    assert!(table.pending_row_entries.is_empty());
    let immediate = table.row_frame(1, off, start);
    assert!(!immediate.active);
    assert_eq!(immediate.opacity, 1.0);
    assert_eq!(immediate.offset, px(0.));
}

const COLUMN_MINIMUMS: [u16; 5] = [
    NAME_COLUMN_MIN_WIDTH,
    PUBLISHER_COLUMN_MIN_WIDTH,
    VERSION_COLUMN_MIN_WIDTH,
    SIZE_COLUMN_MIN_WIDTH,
    INSTALL_DATE_COLUMN_MIN_WIDTH,
];

fn sum_widths(widths: ColumnWidths) -> i32 {
    widths.to_array().into_iter().map(i32::from).sum()
}

#[test]
fn fitted_columns_shrink_toward_their_minimums_only_when_needed() {
    let preferred = ColumnWidths::default();
    assert_eq!(fit_column_widths(preferred, 744.0), preferred);
    assert_eq!(fit_column_widths(preferred, 900.0), preferred);

    let fitted = fit_column_widths(preferred, 588.0);
    assert_eq!(fitted.to_array(), [198, 130, 83, 80, 97]);
    for (width, minimum) in fitted.to_array().into_iter().zip(COLUMN_MINIMUMS) {
        assert!(width >= minimum);
    }
    assert_eq!(sum_widths(fitted), 588);
    assert_eq!(sum_widths(fit_column_widths(preferred, 600.7)), 600);

    let minimums = ColumnWidths::from_array(COLUMN_MINIMUMS);
    assert_eq!(sum_widths(minimums), 492);
    assert_eq!(fit_column_widths(preferred, 492.0), minimums);
    assert_eq!(fit_column_widths(preferred, 300.0), minimums);
    assert_eq!(fit_column_widths(preferred, 0.0), preferred);
    assert_eq!(fit_column_widths(preferred, f32::NAN), preferred);

    let mostly_minimum = ColumnWidths::from_array([400, 100, 72, 72, 88]);
    let fitted = fit_column_widths(mostly_minimum, 500.0);
    assert_eq!(fitted.to_array(), [168, 100, 72, 72, 88]);
}

#[test]
fn column_resize_trades_width_with_the_right_neighbor() {
    let mut table = AppTable::new(Locale::En);
    table.set_column_widths(ColumnWidths::default());
    table.set_available_width(Some(px(936.)));

    let reported = ColumnWidths::from_array([300, 180, 100, 92, 112]);
    let updated = table.preferred_widths_after_resize(reported);
    assert_eq!(updated.to_array(), [300, 140, 100, 92, 112]);
    table.set_column_widths(updated);

    // Size asks for 30, but Install date can only give up 24 before
    // reaching its minimum, so the divider stops there.
    let reported = ColumnWidths::from_array([300, 140, 100, 122, 112]);
    let updated = table.preferred_widths_after_resize(reported);
    assert_eq!(updated.to_array(), [300, 140, 100, 116, 88]);
    table.set_column_widths(updated);

    // Dragging further does not grow Size into unused window space.
    let reported = ColumnWidths::from_array([300, 140, 100, 180, 88]);
    assert_eq!(table.preferred_widths_after_resize(reported), updated);

    // Moving back trades the width back to Install date.
    let reported = ColumnWidths::from_array([300, 140, 100, 104, 88]);
    let updated = table.preferred_widths_after_resize(reported);
    assert_eq!(updated.to_array(), [300, 140, 100, 104, 100]);
    table.set_column_widths(updated);

    // The rightmost column has no neighbor and may use spare width.
    let reported = ColumnWidths::from_array([300, 140, 100, 104, 120]);
    let updated = table.preferred_widths_after_resize(reported);
    assert_eq!(updated.to_array(), [300, 140, 100, 104, 120]);
}

#[test]
fn fitted_column_resize_preserves_unrelated_columns() {
    let mut table = AppTable::new(Locale::En);
    let preferred = ColumnWidths::default();
    table.set_column_widths(preferred);
    table.set_available_width(Some(px(588.)));
    let fitted = table.display_column_widths();
    assert_eq!(fitted.to_array(), [198, 130, 83, 80, 97]);

    let reported = ColumnWidths::from_array([228, 130, 83, 80, 97]);
    let updated = table.preferred_widths_after_resize(reported);
    table.set_column_widths(updated);
    let refitted = table.display_column_widths();
    assert_eq!(refitted.to_array(), [228, 100, 83, 80, 97]);
    assert_eq!(sum_widths(refitted), 588);
    assert!(updated.name > preferred.name);

    // Publisher is at its minimum, and the fitted table has no spare
    // width, so the divider cannot push Name wider.
    let reported = ColumnWidths::from_array([248, 100, 83, 80, 97]);
    assert_eq!(table.preferred_widths_after_resize(reported), updated);

    // A report that matches the fitted layout leaves preferences alone.
    let current = table.display_column_widths();
    assert_eq!(
        table.preferred_widths_after_resize(current),
        table.column_widths
    );

    // Widening restores the saved preferences, led by the widened column.
    table.set_available_width(Some(px(900.)));
    let restored = table.display_column_widths();
    assert!(restored.name > preferred.name);
    assert_eq!(restored.publisher, unis_core::PUBLISHER_COLUMN_MIN_WIDTH);
    assert_eq!(sum_widths(restored), sum_widths(updated));
}

fn test_app(id: &str, name: &str) -> InstalledApp {
    InstalledApp {
        id: id.to_string(),
        name: name.to_string(),
        version: None,
        publisher: None,
        install_location: None,
        display_icon: None,
        uninstall_string: None,
        quiet_uninstall_string: None,
        estimated_size_kb: None,
        install_date: None,
        source: AppSource::Registry {
            hive: unis_core::RegistryHive::LocalMachine,
            view: unis_core::RegistryView::Registry64,
            key: id.to_string(),
        },
        install_scope: InstallScope::Machine,
        system_component: false,
        is_update: false,
    }
}
