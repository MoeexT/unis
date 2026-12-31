//! Shared metrics for collapsible grouped lists with pinned section headers.

use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::{Pixels, Size, px};
use unis_core::EffectiveMotion;

use crate::theme::{self, MotionSpec};

const COLLAPSED_OPACITY: f32 = 0.05;

/// Flattened grouped rows plus the cumulative layout needed for pinned headers.
pub(crate) struct GroupedList<Row> {
    pub rows: Rc<Vec<Row>>,
    pub sizes: Rc<Vec<Size<Pixels>>>,
    pub tops: Rc<Vec<Pixels>>,
    pub header_rows: Vec<usize>,
    /// Nesting depth of each entry in `header_rows`; 0 is an outermost header.
    pub header_levels: Vec<u8>,
}

impl<Row> Default for GroupedList<Row> {
    fn default() -> Self {
        Self {
            rows: Rc::new(Vec::new()),
            sizes: Rc::new(Vec::new()),
            tops: Rc::new(Vec::new()),
            header_rows: Vec::new(),
            header_levels: Vec::new(),
        }
    }
}

impl<Row> GroupedList<Row> {
    pub fn new(rows: Vec<Row>, header_rows: Vec<usize>, height: impl Fn(&Row) -> Pixels) -> Self {
        let mut sizes = Vec::with_capacity(rows.len());
        let mut tops = Vec::with_capacity(rows.len());
        let mut top = px(0.);
        for row in &rows {
            tops.push(top);
            let height = height(row);
            sizes.push(Size {
                width: px(0.),
                height,
            });
            top += height;
        }
        let header_levels = vec![0; header_rows.len()];
        Self {
            rows: Rc::new(rows),
            sizes: Rc::new(sizes),
            tops: Rc::new(tops),
            header_rows,
            header_levels,
        }
    }

    pub fn with_header_levels(mut self, levels: Vec<u8>) -> Self {
        debug_assert_eq!(levels.len(), self.header_rows.len());
        self.header_levels = levels;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PinnedRow {
    pub row: usize,
    pub slide: Pixels,
}

/// Returns the section header that should stay pinned at the viewport top.
///
/// `scroll_top` is measured in content coordinates. The header is only pinned
/// after its own row has scrolled out; as the next header approaches, `slide`
/// moves the pinned copy up by its own height so the next header pushes it out.
pub(crate) fn pinned_row(
    scroll_top: Pixels,
    header_rows: &[usize],
    tops: &[Pixels],
    sizes: &[Size<Pixels>],
) -> Option<PinnedRow> {
    let scroll_top = scroll_top.max(px(0.));
    let next_header_index =
        header_rows.partition_point(|row| tops.get(*row).is_some_and(|top| *top <= scroll_top));
    let current = *header_rows.get(next_header_index.checked_sub(1)?)?;
    let current_top = *tops.get(current)?;
    if scroll_top <= current_top {
        return None;
    }
    let height = sizes.get(current)?.height;
    let slide = header_rows
        .get(next_header_index)
        .and_then(|next| {
            let next_top = *tops.get(*next)?;
            let gap = next_top - scroll_top;
            (gap < height).then_some(gap - height)
        })
        .unwrap_or(px(0.));
    Some(PinnedRow {
        row: current,
        slide,
    })
}

/// One header in a stack of nested sticky headers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PinnedHeader {
    pub row: usize,
    /// Distance from the viewport top to this header's slot.
    pub slot: Pixels,
    /// Push-off translation within the slot; negative while being pushed out.
    pub slide: Pixels,
}

/// Returns the nested sticky headers for `scroll_top`.
///
/// A section header sticks at the viewport top once it scrolls past it, and an
/// app sub-group sticks beneath its section once its own top reaches that
/// slot. Each header is pushed out by the next header at its own level or
/// shallower; deeper headers tuck behind their parent.
pub(crate) fn pinned_headers(
    scroll_top: Pixels,
    header_rows: &[usize],
    header_levels: &[u8],
    tops: &[Pixels],
    sizes: &[Size<Pixels>],
) -> Vec<PinnedHeader> {
    let scroll_top = scroll_top.max(px(0.));
    let level_of = |index: usize| header_levels.get(index).copied().unwrap_or(0);
    let top_of = |index: usize| -> Option<Pixels> {
        header_rows
            .get(index)
            .and_then(|row| tops.get(*row))
            .copied()
    };
    let height_of = |index: usize| -> Pixels {
        header_rows
            .get(index)
            .and_then(|row| sizes.get(*row))
            .map(|size| size.height)
            .unwrap_or(px(0.))
    };

    // A header sticks once its top reaches the slot beneath its active
    // ancestors. A header that sticks replaces every header at its level or
    // deeper, since those belonged to the previous sibling group.
    let mut active: Vec<Option<usize>> = Vec::new();
    for index in 0..header_rows.len() {
        let Some(top) = top_of(index) else {
            continue;
        };
        let level = usize::from(level_of(index));
        if active.len() <= level {
            active.resize(level + 1, None);
        }
        let mut slot = px(0.);
        for ancestor in active.iter().take(level).flatten() {
            slot += height_of(*ancestor);
        }
        if top - scroll_top < slot {
            active[level] = Some(index);
            active.truncate(level + 1);
        }
    }
    let chain: Vec<usize> = active.into_iter().flatten().collect();
    if chain.is_empty() {
        return Vec::new();
    }

    let mut pinned = Vec::with_capacity(chain.len());
    let mut slot = px(0.);
    for &header_index in &chain {
        let row = header_rows[header_index];
        let height = height_of(header_index);
        let level = level_of(header_index);
        let next_top = (header_index + 1..header_rows.len())
            .find(|&index| level_of(index) <= level)
            .and_then(top_of);
        let slide = next_top
            .map(|next_top| (next_top - scroll_top - (slot + height)).min(px(0.)))
            .unwrap_or(px(0.));
        if slide > -height {
            pinned.push(PinnedHeader { row, slot, slide });
        }
        slot += height;
    }
    pinned
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CollapsePhase {
    Collapsing,
    Expanding,
}

/// One-shot accordion motion for the rows below a group header.
#[derive(Debug, Clone)]
pub(crate) struct GroupCollapseMotion {
    pub key: String,
    pub range: Range<usize>,
    pub started_at: Instant,
    pub phase: CollapsePhase,
    pub from_scale: f32,
    pub from_opacity: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GroupMotionFrame {
    pub height_scale: f32,
    pub opacity: f32,
    pub active: bool,
}

impl GroupCollapseMotion {
    pub fn new(
        key: String,
        range: Range<usize>,
        phase: CollapsePhase,
        started_at: Instant,
        from_scale: f32,
        from_opacity: f32,
    ) -> Self {
        Self {
            key,
            range,
            started_at,
            phase,
            from_scale: from_scale.clamp(0., 1.),
            from_opacity: from_opacity.clamp(0., 1.),
        }
    }

    pub fn frame(
        &self,
        now: Instant,
        level: EffectiveMotion,
        spec: MotionSpec,
    ) -> GroupMotionFrame {
        let (target_scale, target_opacity) = match self.phase {
            CollapsePhase::Collapsing => (0.0, 0.0),
            CollapsePhase::Expanding => (1.0, 1.0),
        };
        let progress = theme::motion_progress(self.started_at, now, spec.group_settle);
        if progress >= 1.0 || spec.group_settle.is_zero() {
            return GroupMotionFrame {
                height_scale: target_scale,
                opacity: target_opacity,
                active: false,
            };
        }
        let eased = theme::ease_out_cubic(progress);
        let opacity = self.from_opacity + (target_opacity - self.from_opacity) * eased;
        match level {
            EffectiveMotion::Full => GroupMotionFrame {
                height_scale: self.from_scale + (target_scale - self.from_scale) * eased,
                opacity,
                active: true,
            },
            EffectiveMotion::Reduced => GroupMotionFrame {
                height_scale: 1.0,
                opacity,
                active: true,
            },
            EffectiveMotion::Off => GroupMotionFrame {
                height_scale: target_scale,
                opacity: target_opacity,
                active: false,
            },
        }
    }
}

impl CollapsePhase {
    pub fn reversed(self) -> Self {
        match self {
            Self::Collapsing => Self::Expanding,
            Self::Expanding => Self::Collapsing,
        }
    }
}

impl GroupMotionFrame {
    pub fn entering() -> Self {
        Self {
            height_scale: 0.0,
            opacity: COLLAPSED_OPACITY,
            active: true,
        }
    }

    pub fn fully_open() -> Self {
        Self {
            height_scale: 1.0,
            opacity: 1.0,
            active: false,
        }
    }
}

/// Rows nested below `header_row`, stopping at the next sibling or ancestor.
pub(crate) fn descendant_range<Row>(
    rows: &[Row],
    header_row: usize,
    level: impl Fn(&Row) -> u8,
) -> Range<usize> {
    let Some(header) = rows.get(header_row) else {
        let end = rows.len();
        return end..end;
    };
    let header_level = level(header);
    let end = (header_row + 1..rows.len())
        .find(|index| level(&rows[*index]) <= header_level)
        .unwrap_or(rows.len());
    header_row + 1..end
}

/// Builds the virtual-list sizes and pinned-header tops for an accordion frame.
pub(crate) fn scaled_layout(
    sizes: &[Size<Pixels>],
    range: Range<usize>,
    height_scale: f32,
) -> (Rc<Vec<Size<Pixels>>>, Rc<Vec<Pixels>>) {
    let scale = height_scale.clamp(0., 1.);
    let mut scaled = sizes.to_vec();
    let end = range.end.min(scaled.len());
    for size in scaled.iter_mut().take(end).skip(range.start) {
        size.height *= scale;
    }
    let mut tops = Vec::with_capacity(scaled.len());
    let mut top = px(0.);
    for size in &scaled {
        tops.push(top);
        top += size.height;
    }
    (Rc::new(scaled), Rc::new(tops))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui_kit::{px, size};
    use unis_core::EffectiveMotion;

    use super::{
        CollapsePhase, GroupCollapseMotion, descendant_range, pinned_headers, pinned_row,
        scaled_layout,
    };
    use crate::theme::motion_spec;

    #[test]
    fn pinned_row_waits_for_the_header_to_scroll_out_and_pushes_off() {
        let header_rows = [0, 4];
        let tops = [px(0.), px(48.), px(100.), px(160.), px(220.)];
        let sizes = [
            size(px(0.), px(48.)),
            size(px(0.), px(60.)),
            size(px(0.), px(60.)),
            size(px(0.), px(60.)),
            size(px(0.), px(48.)),
        ];

        assert!(pinned_row(px(0.), &header_rows, &tops, &sizes).is_none());
        assert_eq!(
            pinned_row(px(60.), &header_rows, &tops, &sizes),
            Some(super::PinnedRow {
                row: 0,
                slide: px(0.),
            })
        );
        assert_eq!(
            pinned_row(px(200.), &header_rows, &tops, &sizes),
            Some(super::PinnedRow {
                row: 0,
                slide: px(-28.),
            })
        );
        assert!(pinned_row(px(220.), &header_rows, &tops, &sizes).is_none());
    }

    #[test]
    fn nested_headers_stack_and_tuck_behind_their_parent() {
        let header_rows = [0, 2, 4, 6];
        let header_levels = [0, 1, 1, 0];
        let tops = [
            px(0.),
            px(40.),
            px(120.),
            px(300.),
            px(380.),
            px(420.),
            px(520.),
            px(560.),
        ];
        let sizes = [
            size(px(0.), px(40.)),
            size(px(0.), px(80.)),
            size(px(0.), px(44.)),
            size(px(0.), px(80.)),
            size(px(0.), px(44.)),
            size(px(0.), px(40.)),
            size(px(0.), px(40.)),
            size(px(0.), px(40.)),
        ];

        assert!(pinned_headers(px(0.), &header_rows, &header_levels, &tops, &sizes).is_empty());
        let section = pinned_headers(px(10.), &header_rows, &header_levels, &tops, &sizes);
        assert_eq!(
            section,
            vec![super::PinnedHeader {
                row: 0,
                slot: px(0.),
                slide: px(0.),
            }]
        );

        let not_yet = pinned_headers(px(79.), &header_rows, &header_levels, &tops, &sizes);
        assert_eq!(not_yet.len(), 1);
        assert_eq!(not_yet[0].row, 0);

        let at_slot = pinned_headers(px(80.), &header_rows, &header_levels, &tops, &sizes);
        assert_eq!(
            at_slot.len(),
            1,
            "a header resting at its slot needs no overlay"
        );

        let stacked = pinned_headers(px(140.), &header_rows, &header_levels, &tops, &sizes);
        assert_eq!(stacked.len(), 2);
        assert_eq!(stacked[0].row, 0);
        assert_eq!(stacked[0].slot, px(0.));
        assert_eq!(stacked[1].row, 2);
        assert_eq!(stacked[1].slot, px(40.));
        assert_eq!(stacked[1].slide, px(0.));

        let pushing = pinned_headers(px(310.), &header_rows, &header_levels, &tops, &sizes);
        assert_eq!(pushing[0].slide, px(0.));
        assert_eq!(pushing[1].slide, px(-14.));

        let next_app = pinned_headers(px(341.), &header_rows, &header_levels, &tops, &sizes);
        assert_eq!(next_app.len(), 2);
        assert_eq!(next_app[1].row, 4);
        assert_eq!(next_app[1].slot, px(40.));
        assert_eq!(next_app[1].slide, px(0.));

        let section_only = pinned_headers(px(480.), &header_rows, &header_levels, &tops, &sizes);
        assert_eq!(section_only.len(), 1);
        assert_eq!(section_only[0].row, 0);

        let leaving = pinned_headers(px(500.), &header_rows, &header_levels, &tops, &sizes);
        assert_eq!(leaving.len(), 1);
        assert_eq!(leaving[0].row, 0);
        assert_eq!(leaving[0].slide, px(-20.));

        assert!(pinned_headers(px(520.), &header_rows, &header_levels, &tops, &sizes).is_empty());
    }

    #[test]
    fn collapse_and_expand_animate_height_and_opacity_then_settle() {
        let start = Instant::now();
        let full = motion_spec(EffectiveMotion::Full);
        let collapse = GroupCollapseMotion::new(
            "section".to_string(),
            1..4,
            CollapsePhase::Collapsing,
            start,
            1.0,
            1.0,
        );
        let opening = collapse.frame(start, EffectiveMotion::Full, full);
        assert!(opening.active);
        assert_eq!(opening.height_scale, 1.0);
        let middle = collapse.frame(
            start + Duration::from_millis(80),
            EffectiveMotion::Full,
            full,
        );
        assert!(middle.active);
        assert!(middle.height_scale > 0.0 && middle.height_scale < 1.0);
        assert!(middle.opacity > 0.0 && middle.opacity < 1.0);
        let closed = collapse.frame(
            start + Duration::from_millis(240),
            EffectiveMotion::Full,
            full,
        );
        assert!(!closed.active);
        assert_eq!(closed.height_scale, 0.0);
        assert_eq!(closed.opacity, 0.0);

        let expand = GroupCollapseMotion::new(
            "section".to_string(),
            1..4,
            CollapsePhase::Expanding,
            start,
            0.0,
            0.05,
        );
        let middle = expand.frame(
            start + Duration::from_millis(80),
            EffectiveMotion::Full,
            full,
        );
        assert!(middle.active);
        assert!(middle.height_scale > 0.0 && middle.height_scale < 1.0);
        let opened = expand.frame(
            start + Duration::from_millis(240),
            EffectiveMotion::Full,
            full,
        );
        assert!(!opened.active);
        assert_eq!(opened.height_scale, 1.0);
        assert_eq!(opened.opacity, 1.0);
    }

    #[test]
    fn reduced_group_motion_fades_without_moving_rows_and_off_is_immediate() {
        let start = Instant::now();
        let reduced_spec = motion_spec(EffectiveMotion::Reduced);
        let motion = GroupCollapseMotion::new(
            "app".to_string(),
            2..6,
            CollapsePhase::Collapsing,
            start,
            1.0,
            1.0,
        );
        let reduced = motion.frame(
            start + Duration::from_millis(40),
            EffectiveMotion::Reduced,
            reduced_spec,
        );
        assert!(reduced.active);
        assert_eq!(reduced.height_scale, 1.0);
        assert!(reduced.opacity < 1.0);

        let off = motion.frame(
            start,
            EffectiveMotion::Off,
            motion_spec(EffectiveMotion::Off),
        );
        assert!(!off.active);
        assert_eq!(off.height_scale, 0.0);
    }

    #[test]
    fn descendant_ranges_stop_at_the_next_sibling_or_ancestor() {
        let rows = [
            (0u8, "section"),
            (1, "app"),
            (2, "kind"),
            (3, "item"),
            (2, "next-kind"),
            (3, "item"),
            (1, "next-app"),
            (0, "next-section"),
        ];
        assert_eq!(descendant_range(&rows, 0, |row| row.0), 1..7);
        assert_eq!(descendant_range(&rows, 1, |row| row.0), 2..6);
        assert_eq!(descendant_range(&rows, 2, |row| row.0), 3..4);
    }

    #[test]
    fn scaled_layout_only_changes_rows_inside_the_animated_group() {
        let sizes = [
            size(px(0.), px(40.)),
            size(px(0.), px(80.)),
            size(px(0.), px(60.)),
        ];
        let (scaled, tops) = scaled_layout(&sizes, 1..3, 0.5);
        assert_eq!(scaled[0].height, px(40.));
        assert_eq!(scaled[1].height, px(40.));
        assert_eq!(scaled[2].height, px(30.));
        assert_eq!(tops[0], px(0.));
        assert_eq!(tops[1], px(40.));
        assert_eq!(tops[2], px(80.));
    }
}
