//! Shared one-shot motion for visible list rows.

use std::time::Instant;

use gpui_kit::*;

use crate::theme::{self, MotionSpec};

const START_OPACITY: f32 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowFrame {
    pub opacity: f32,
    pub offset: Pixels,
    pub active: bool,
}

pub fn enter(spec: MotionSpec, started_at: Instant, now: Instant) -> RowFrame {
    let progress = theme::motion_progress(started_at, now, spec.row_fade);
    if progress >= 1.0 {
        return RowFrame {
            opacity: 1.0,
            offset: px(0.),
            active: false,
        };
    }
    let eased = theme::ease_out_cubic(progress);
    RowFrame {
        opacity: START_OPACITY + (1.0 - START_OPACITY) * eased,
        offset: spec.row_offset * (1.0 - eased),
        active: true,
    }
}

pub fn leave(spec: MotionSpec, removed_at: Instant, now: Instant) -> RowFrame {
    let progress = theme::motion_progress(removed_at, now, spec.row_fade);
    if progress >= 1.0 {
        return RowFrame {
            opacity: 0.0,
            offset: px(0.),
            active: false,
        };
    }
    RowFrame {
        opacity: 1.0 - theme::ease_out_cubic(progress),
        offset: px(0.),
        active: true,
    }
}

pub fn stable_row_hash(value: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui_kit::px;
    use unis_core::EffectiveMotion;

    use super::{enter, leave};
    use crate::theme::motion_spec;

    #[test]
    fn full_motion_fades_and_settles_rows_without_overshoot() {
        let start = Instant::now();
        let spec = motion_spec(EffectiveMotion::Full);
        let first = enter(spec, start, start);
        assert!(first.active);
        assert!(first.opacity < 0.1);
        assert_eq!(first.offset, spec.row_offset);
        let settled = enter(spec, start, start + Duration::from_millis(200));
        assert!(!settled.active);
        assert_eq!(settled.opacity, 1.0);
        assert_eq!(settled.offset, px(0.));
    }

    #[test]
    fn reduced_motion_keeps_fade_only_and_off_is_immediate() {
        let start = Instant::now();
        let reduced = motion_spec(EffectiveMotion::Reduced);
        let frame = enter(reduced, start, start + Duration::from_millis(25));
        assert_eq!(frame.offset, px(0.));
        assert!(frame.active);

        let off = motion_spec(EffectiveMotion::Off);
        let frame = enter(off, start, start);
        assert!(!frame.active);
        assert_eq!(frame.opacity, 1.0);
        let gone = leave(off, start, start);
        assert!(!gone.active);
        assert_eq!(gone.opacity, 0.0);
    }

    #[test]
    fn leaving_rows_fade_to_zero_and_then_stop() {
        let start = Instant::now();
        let spec = motion_spec(EffectiveMotion::Full);
        let first = leave(spec, start, start);
        assert!(first.active);
        assert_eq!(first.opacity, 1.0);
        assert_eq!(first.offset, px(0.));
        let done = leave(spec, start, start + Duration::from_millis(200));
        assert!(!done.active);
        assert_eq!(done.opacity, 0.0);
    }
}
