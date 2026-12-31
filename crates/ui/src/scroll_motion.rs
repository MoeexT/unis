//! Smooth wheel scrolling for list surfaces.
//!
//! A wheel detent travels one scroll line per system setting; three lines
//! (Windows' default) move 100 px. Motion follows three first-order lags
//! in series, a critically damped response that starts without a jolt and
//! settles in roughly 170 ms for one notch. Notches add their motion to a
//! running glide, while a direction reversal drops the old travel instead
//! of queueing it. Reduced and off motion leave GPUI's direct scrolling in
//! place.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::base::Scrollbar;
use gpui_kit::*;

/// Scroll distance per wheel line, as used by Chromium on Windows: a
/// three-line detent moves 100 px.
const WHEEL_PIXELS_PER_LINE: f32 = 100.0 / 3.0;
/// Rate of each of the three lag stages (per second). One notch is within
/// half a pixel of its end at about 170 ms.
const SPRING_OMEGA: f32 = 55.0;
/// A glide ends within this distance of its target (px).
const SPRING_SETTLE: f32 = 0.5;
/// A glide ends by then however far it goes (seconds).
const SPRING_LONGEST: f32 = 0.4;
const EPSILON: f32 = 0.01;
/// Width reserved at the trailing edge of scrollable result lists for the
/// 16 px overlay scrollbar plus a small gap, so row actions stay clickable.
pub(crate) const SCROLLBAR_GUTTER: Pixels = px(20.);

#[derive(Debug, Clone, Copy, Default)]
struct Motion {
    /// Velocity over the distance, per second.
    rate: f32,
    /// Acceleration over the distance, per second squared.
    accel: f32,
}

/// What is left of the distance at `t` seconds into a segment and its
/// normalized motion there, for three first-order lags in series.
fn spring_response(motion: Motion, t: f32) -> (f32, Motion) {
    let omega = SPRING_OMEGA;
    let a = 1.0;
    let b = omega * a - motion.rate;
    let c = (omega * omega * a - 2.0 * omega * motion.rate - motion.accel) / 2.0;
    let decay = (-omega * t).exp();
    let p = a + (b + c * t) * t;
    let dp = b + 2.0 * c * t;
    let left = p * decay;
    let left_rate = (dp - omega * p) * decay;
    let left_accel = (2.0 * c - 2.0 * omega * dp + omega * omega * p) * decay;
    (
        left,
        Motion {
            rate: -left_rate,
            accel: -left_accel,
        },
    )
}

/// Seconds a segment of `distance` px takes from `motion`.
fn spring_duration(distance: f32, motion: Motion) -> f32 {
    let distance = distance.abs();
    let close = |t: f32| spring_response(motion, t).0 * distance <= SPRING_SETTLE;
    if close(0.0) {
        return 0.0;
    }
    if !close(SPRING_LONGEST) {
        return SPRING_LONGEST;
    }
    let (mut low, mut high) = (0.0f32, SPRING_LONGEST);
    for _ in 0..24 {
        let mid = (low + high) / 2.0;
        if close(mid) {
            high = mid;
        } else {
            low = mid;
        }
    }
    high
}

/// Pixel delta carried by one wheel event, or `None` for events another
/// path should handle (horizontal and page-sized wheel input).
fn wheel_scroll_pixels(delta: ScrollDelta) -> Option<f32> {
    match delta {
        ScrollDelta::Pixels(pixels) => {
            if pixels.y == px(0.0) || pixels.x.abs() > pixels.y.abs() {
                None
            } else {
                Some(pixels.y.as_f32())
            }
        }
        ScrollDelta::Lines(lines) => {
            if lines.y == 0.0 || lines.x.abs() > lines.y.abs() {
                None
            } else {
                Some(lines.y * WHEEL_PIXELS_PER_LINE)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct ScrollSpring {
    /// Position at the last push or frame evaluation.
    current: f32,
    /// Final position of the running segment.
    target: f32,
    /// Segment start and end. Equal to `target` while idle.
    from: f32,
    start: Option<Instant>,
    motion: Motion,
    duration: f32,
    /// Instantaneous motion of the segment (px/s and px/s²).
    velocity: f32,
    accel: f32,
    /// The offset last written to the scroll handle.
    last_written: f32,
    active: bool,
    initialized: bool,
}

impl ScrollSpring {
    fn reset(&mut self, offset: f32, max: f32) {
        let offset = offset.clamp(-max, 0.0);
        *self = Self {
            current: offset,
            target: offset,
            from: offset,
            start: None,
            motion: Motion::default(),
            duration: 0.0,
            velocity: 0.0,
            accel: 0.0,
            last_written: offset,
            active: false,
            initialized: true,
        };
    }

    fn value_at(&self, now: Instant) -> f32 {
        if !self.active {
            return self.target;
        }
        let Some(start) = self.start else {
            return self.target;
        };
        let elapsed = now.saturating_duration_since(start).as_secs_f32();
        if elapsed >= self.duration {
            return self.target;
        }
        let (left, _) = spring_response(self.motion, elapsed);
        let progress = (1.0 - left).clamp(0.0, 1.0);
        self.from + (self.target - self.from) * progress
    }

    fn motion_px_at(&self, now: Instant) -> (f32, f32) {
        if !self.active {
            return (0.0, 0.0);
        }
        let Some(start) = self.start else {
            return (0.0, 0.0);
        };
        let elapsed = now.saturating_duration_since(start).as_secs_f32();
        if elapsed >= self.duration {
            return (0.0, 0.0);
        }
        let (_, motion) = spring_response(self.motion, elapsed);
        let distance = self.target - self.from;
        (distance * motion.rate, distance * motion.accel)
    }

    fn start_segment(&mut self, from: f32, to: f32, motion: Motion, now: Instant) {
        self.from = from;
        self.target = to;
        self.motion = motion;
        self.start = Some(now);
        let distance = to - from;
        self.duration = spring_duration(distance, motion);
        self.current = from;
        self.velocity = distance * motion.rate;
        self.accel = distance * motion.accel;
        self.active = (to - self.last_written).abs() > EPSILON;
    }

    /// Reconciles the handle offset with external scrolling, such as a
    /// scrollbar drag or a programmatic jump.
    ///
    /// Scrollbar drags must stay one-to-one with the pointer, so external
    /// changes are followed directly instead of being animated.
    fn sync_external(&mut self, offset: f32, max: f32) {
        let offset = offset.clamp(-max, 0.0);
        if !self.initialized || (offset - self.last_written).abs() > EPSILON {
            self.reset(offset, max);
            return;
        }
        if !self.active {
            self.current = offset;
            self.target = offset;
            self.from = offset;
            self.velocity = 0.0;
            self.accel = 0.0;
            self.last_written = offset;
        }
    }

    /// Adds a wheel step to the upcoming target and returns whether motion
    /// is active afterwards.
    fn push(&mut self, delta: f32, offset: f32, max: f32, now: Instant) -> bool {
        if delta.abs() <= EPSILON {
            return false;
        }
        self.sync_external(offset, max);
        let current = self.value_at(now).clamp(-max, 0.0);
        let pending = if self.active {
            self.target - current
        } else {
            0.0
        };
        let base = if pending * delta < 0.0 {
            current
        } else {
            self.target
        };
        let new_target = (base + delta).clamp(-max, 0.0);
        if self.active && (new_target - self.target).abs() <= EPSILON {
            self.current = current;
            return true;
        }
        if (new_target - current).abs() <= EPSILON {
            self.from = current;
            self.target = current;
            self.start = Some(now);
            self.motion = Motion::default();
            self.duration = 0.0;
            self.current = current;
            self.velocity = 0.0;
            self.accel = 0.0;
            self.active = (current - self.last_written).abs() > EPSILON;
            return self.active;
        }
        let (velocity, accel) = self.motion_px_at(now);
        let distance = new_target - current;
        let motion = if velocity * distance > 0.0 {
            Motion {
                rate: velocity / distance,
                accel: accel / distance,
            }
        } else {
            Motion::default()
        };
        self.start_segment(current, new_target, motion, now);
        self.active
    }

    /// Advances the glide to `now`, returning whether the handle should be
    /// written this frame.
    fn step(&mut self, now: Instant, max: f32) -> bool {
        if !self.active {
            return false;
        }
        let clamped_target = self.target.clamp(-max, 0.0);
        if (clamped_target - self.target).abs() > EPSILON
            || self.from < -max - EPSILON
            || self.from > EPSILON
        {
            let current = self.value_at(now).clamp(-max, 0.0);
            let (velocity, accel) = self.motion_px_at(now);
            let distance = clamped_target - current;
            let motion = if velocity * distance > 0.0 {
                Motion {
                    rate: velocity / distance,
                    accel: accel / distance,
                }
            } else {
                Motion::default()
            };
            self.start_segment(current, clamped_target, motion, now);
            if !self.active {
                return false;
            }
        }
        let elapsed = self
            .start
            .map(|start| now.saturating_duration_since(start).as_secs_f32())
            .unwrap_or(0.0);
        if elapsed >= self.duration {
            self.current = self.target;
            self.from = self.target;
            self.velocity = 0.0;
            self.accel = 0.0;
            self.active = false;
            return true;
        }
        let (left, motion) = spring_response(self.motion, elapsed);
        let progress = (1.0 - left).clamp(0.0, 1.0);
        let distance = self.target - self.from;
        self.current = (self.from + distance * progress).clamp(-max, 0.0);
        self.velocity = distance * motion.rate;
        self.accel = distance * motion.accel;
        true
    }
}

#[derive(Default)]
struct SmoothScrollState {
    spring: ScrollSpring,
}

/// Wraps a scrollable child and gives vertical wheel input a critically
/// damped target. Disabled instances leave GPUI's native immediate scrolling
/// intact.
pub struct SmoothScroll {
    id: ElementId,
    handle: ScrollHandle,
    child: AnyElement,
    enabled: bool,
    defer_to: Vec<ScrollHandle>,
    notify_entity: Option<EntityId>,
}

/// Draws a vertical scrollbar as an overlay sibling of the scroll container.
///
/// Keeping the overlay outside the scrolling content gives the scrollbar the
/// full viewport height; a scrollbar parented to the scrolled element can
/// shrink its track as the content moves.
pub fn vertical_scrollbar_overlay(id: &'static str, handle: &ScrollHandle) -> Stateful<Div> {
    div().id(id).absolute().inset_0().child(
        Scrollbar::vertical(handle)
            .id(format!("{id}-bar"))
            .viewport_from_layout(),
    )
}

impl SmoothScroll {
    pub fn new(
        id: impl Into<ElementId>,
        handle: ScrollHandle,
        child: impl IntoElement,
        enabled: bool,
    ) -> Self {
        Self {
            id: id.into(),
            handle,
            child: child.into_any_element(),
            enabled,
            defer_to: Vec::new(),
            notify_entity: None,
        }
    }

    /// Re-render the owning view while the spring moves the offset so pinned
    /// headers follow the same frames as the virtual list content.
    pub fn notify_entity(mut self, entity: EntityId) -> Self {
        self.notify_entity = Some(entity);
        self
    }

    /// Leave wheel input to a nested scroll handle while that inner region can
    /// still move in the requested direction. At an inner edge, the outer
    /// surface takes over again.
    pub fn defer_to(mut self, handle: ScrollHandle) -> Self {
        self.defer_to.push(handle);
        self
    }
}

pub struct SmoothScrollPrepaint {
    state: Rc<RefCell<SmoothScrollState>>,
    hitbox: Hitbox,
}

impl Element for SmoothScroll {
    type RequestLayoutState = ();
    type PrepaintState = SmoothScrollPrepaint;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let state = window.with_element_state(
            id.expect("smooth scroll needs an element id"),
            |state: Option<Rc<RefCell<SmoothScrollState>>>, _| {
                let state = state.unwrap_or_default();
                (state.clone(), state)
            },
        );
        let now = cx.background_executor().now();
        let offset = self.handle.offset();
        let max = self.handle.max_offset().y.as_f32().max(0.0);
        {
            let mut state = state.borrow_mut();
            if !self.enabled || max <= 0.0 {
                state.spring.reset(offset.y.as_f32(), max);
            } else {
                state.spring.sync_external(offset.y.as_f32(), max);
                if state.spring.step(now, max) {
                    self.handle
                        .set_offset(point(offset.x, px(state.spring.current)));
                    state.spring.last_written = state.spring.current;
                    if state.spring.active {
                        if let Some(entity) = self.notify_entity {
                            cx.notify(entity);
                        }
                        window.request_animation_frame();
                    }
                }
            }
        }
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.child.prepaint(window, cx);
        SmoothScrollPrepaint { state, hitbox }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if !self.enabled {
            self.child.paint(window, cx);
            return;
        }
        let state = prepaint.state.clone();
        let hitbox = prepaint.hitbox.id;
        let handle = self.handle.clone();
        let defer_to = self.defer_to.clone();
        let view = window.current_view();
        // Capture listeners run in registration order, and list children install
        // their own scroll handler while painting. Register first so wheel input
        // is taken before the child's native immediate scroll can consume it.
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                return;
            }
            let Some(delta) = wheel_scroll_pixels(event.delta) else {
                return;
            };
            if defer_to.iter().any(|nested| {
                nested_scroll_can_consume(
                    nested.bounds(),
                    window.mouse_position(),
                    nested.offset().y,
                    nested.max_offset().y,
                    delta,
                )
            }) {
                return;
            }
            let offset = handle.offset();
            let max = handle.max_offset().y.as_f32().max(0.0);
            if max <= 0.0 {
                return;
            }
            let now = cx.background_executor().now();
            let active = {
                let mut state = state.borrow_mut();
                state.spring.push(delta, offset.y.as_f32(), max, now)
            };
            cx.stop_propagation();
            if active {
                cx.notify(view);
            }
        });
        self.child.paint(window, cx);
    }
}

fn nested_scroll_can_consume(
    bounds: Bounds<Pixels>,
    cursor: Point<Pixels>,
    offset: Pixels,
    max_offset: Pixels,
    delta: f32,
) -> bool {
    if !bounds.contains(&cursor) || max_offset <= px(0.) || delta.abs() <= EPSILON {
        return false;
    }
    if delta < 0.0 {
        offset > -max_offset + px(EPSILON)
    } else {
        offset < px(-EPSILON)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{
        ScrollSpring, WHEEL_PIXELS_PER_LINE, nested_scroll_can_consume, wheel_scroll_pixels,
    };
    use gpui_kit::{Bounds, ScrollDelta, point, px, size};

    #[test]
    fn wheel_events_use_scroll_standard_pixels_and_ignore_other_axes() {
        let lines = wheel_scroll_pixels(ScrollDelta::Lines(point(0.0, -3.0))).unwrap();
        assert!((lines + 3.0 * WHEEL_PIXELS_PER_LINE).abs() < 0.001);
        assert!((lines + 100.0).abs() < 0.001);

        let pixels = wheel_scroll_pixels(ScrollDelta::Pixels(point(px(0.0), px(-12.5))))
            .expect("vertical pixel delta");
        assert_eq!(pixels, -12.5);
        assert!(wheel_scroll_pixels(ScrollDelta::Lines(point(1.0, 0.0))).is_none());
        assert!(wheel_scroll_pixels(ScrollDelta::Pixels(point(px(1.0), px(0.0)))).is_none());
    }

    #[test]
    fn nested_scroll_consumes_only_inside_its_bounds_and_while_it_has_room() {
        let bounds = Bounds::new(point(px(10.), px(20.)), size(px(200.), px(100.)));
        let inside = point(px(50.), px(50.));
        let outside = point(px(5.), px(50.));

        assert!(nested_scroll_can_consume(
            bounds,
            inside,
            px(0.),
            px(400.),
            -100.0,
        ));
        assert!(!nested_scroll_can_consume(
            bounds,
            inside,
            px(-400.),
            px(400.),
            -100.0,
        ));
        assert!(nested_scroll_can_consume(
            bounds,
            inside,
            px(-400.),
            px(400.),
            100.0,
        ));
        assert!(!nested_scroll_can_consume(
            bounds,
            inside,
            px(0.),
            px(400.),
            100.0,
        ));
        assert!(!nested_scroll_can_consume(
            bounds,
            outside,
            px(0.),
            px(400.),
            -100.0,
        ));
    }

    #[test]
    fn one_notch_starts_promptly_and_settles_without_extra_frames() {
        let start = Instant::now();
        let mut spring = ScrollSpring::default();
        spring.reset(0.0, 4_000.0);
        assert!(spring.push(-100.0, 0.0, 4_000.0, start));
        assert!((spring.target + 100.0).abs() < 0.001);

        assert!(spring.step(start + Duration::from_millis(16), 4_000.0));
        assert!(
            spring.current < -5.0 && spring.current > -8.0,
            "a notch moves at once without a jolt: {}",
            spring.current
        );

        let mut now = start;
        let mut previous = 0.0;
        for _ in 0..30 {
            now += Duration::from_millis(16);
            spring.step(now, 4_000.0);
            assert!(
                spring.current <= previous + 0.01 && spring.current >= -100.01,
                "glide must stay monotonic and not pass its target: {previous} -> {}",
                spring.current
            );
            previous = spring.current;
        }
        assert!(!spring.active, "one notch settles within half a second");
        assert_eq!(spring.current, -100.0);
        assert_eq!(spring.target, -100.0);
        assert!(!spring.step(now + Duration::from_millis(16), 4_000.0));
        assert!(!spring.step(now + Duration::from_secs(10), 4_000.0));
    }

    #[test]
    fn fast_wheel_input_accumulates_past_the_old_lag_cap_and_settles() {
        let start = Instant::now();
        let mut spring = ScrollSpring::default();
        spring.reset(0.0, 4_000.0);
        for _ in 0..20 {
            spring.push(-120.0, 0.0, 4_000.0, start);
            assert!(spring.active);
        }
        assert!(
            (spring.target + 2_400.0).abs() < 0.01,
            "rapid notches must reach their full target: {}",
            spring.target
        );

        let mut now = start;
        for _ in 0..30 {
            now += Duration::from_millis(16);
            spring.step(now, 4_000.0);
        }
        assert!(!spring.active, "a long glide still settles promptly");
        assert_eq!(spring.current, -2_400.0);
        assert!(!spring.step(now + Duration::from_millis(16), 4_000.0));
        assert!(!spring.step(now + Duration::from_secs(10), 4_000.0));
    }

    #[test]
    fn reversing_direction_does_not_queue_the_previous_target() {
        let start = Instant::now();
        let mut spring = ScrollSpring::default();
        spring.reset(-200.0, 1_000.0);
        assert!(spring.push(-120.0, -200.0, 1_000.0, start));
        assert!((spring.target + 320.0).abs() < 0.001);
        assert!(spring.push(40.0, -200.0, 1_000.0, start));
        assert!((spring.target + 160.0).abs() < 0.001);
        assert!(spring.velocity.abs() < 0.01);

        spring.step(start + Duration::from_millis(48), 1_000.0);
        let moved = spring.current;
        spring.push(
            80.0,
            spring.last_written,
            1_000.0,
            start + Duration::from_millis(48),
        );
        assert!(
            spring.target > moved,
            "reversing turns toward the new target from where the content is"
        );
        assert!(
            spring.velocity >= 0.0,
            "old direction is dropped on reversal"
        );
    }

    #[test]
    fn consecutive_notches_add_motion_without_overshoot_or_stall() {
        let start = Instant::now();
        let mut spring = ScrollSpring::default();
        spring.reset(0.0, 4_000.0);
        let mut now = start;
        let mut previous = 0.0;
        for frame in 0..60 {
            if frame == 2 || frame == 5 {
                spring.push(-100.0, spring.last_written, 4_000.0, now);
            }
            now += Duration::from_millis(8);
            spring.step(now, 4_000.0);
            assert!(
                spring.current <= previous + 0.01 && spring.current >= -200.01,
                "frame {frame}: {previous} -> {}",
                spring.current
            );
            previous = spring.current;
        }
        assert!(!spring.active);
        assert_eq!(spring.current, -200.0);
    }

    #[test]
    fn external_scroll_changes_follow_the_pointer_without_gliding() {
        let mut spring = ScrollSpring::default();
        spring.sync_external(-40.0, 1_000.0);
        spring.sync_external(-130.0, 1_000.0);
        assert_eq!(spring.current, -130.0);
        assert_eq!(spring.target, -130.0);
        assert!(!spring.active);

        let start = Instant::now();
        spring.reset(0.0, 1_000.0);
        spring.push(-100.0, 0.0, 1_000.0, start);
        assert!(spring.active);
        spring.sync_external(-10.0, 1_000.0);
        assert_eq!(spring.current, -10.0);
        assert!(!spring.active, "a drag cancels an in-flight wheel glide");

        spring.reset(0.0, 1_000.0);
        spring.sync_external(-12.0, 1_000.0);
        assert_eq!(spring.current, -12.0);
        assert!(!spring.active);
    }
}
