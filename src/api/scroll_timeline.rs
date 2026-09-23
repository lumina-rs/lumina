//! Scroll-driven progress: a declarative mapping from a scroll container's
//! position, or an element's passage through its viewport, to `t ∈ [0, 1]`,
//! and the keyframes that turn `t` into a style.
//!
//! A [`ScrollTimeline`] names the container, the axis, and the range of
//! travel that spans 0..1. [`ScrollKeyframes`] interpolate a stack of
//! [`StyleOverride`]s by that progress. The tree evaluates both once per
//! frame after layout, when the offset and the laid-out bounds are both
//! current, and folds the result into the view's effective style below the
//! interaction states — so a hover highlight still wins on a parallax card.
//! No build closure runs and no layout pass runs while the page scrolls.
//!
//! Progress tracks the scroll exactly. Logic that must react to scroll
//! position by changing *what is built* (loading the next page, swapping a
//! section's content) stays on the scroll signal; this is for style.
//!
//! ```ignore
//! // A caption that fades and rises as its section enters the viewport.
//! View::new()
//!     .text("Two screens. One motion.")
//!     .scroll_timeline(ScrollTimeline::view(ViewRange::Entry).range(0.0, 0.6))
//!     .scroll_keyframes([
//!         (0.0, StyleOverride::new().opacity(0.0).translation(0.0, 32.0)),
//!         (1.0, StyleOverride::new()),
//!     ])
//! ```

use std::borrow::Cow;

use crate::api::{Style, StyleOverride};
use crate::math::TimingFunction;

/// The axis a timeline measures along.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimelineAxis {
    /// The container's vertical scroll position.
    #[default]
    Vertical,
    /// The container's horizontal scroll position.
    Horizontal,
}

/// Which scroll container drives a timeline.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ScrollSource {
    /// The nearest ancestor with [`Overflow::Scroll`](crate::api::Overflow::Scroll)
    /// that has something to scroll on the timeline's axis. An ancestor whose
    /// content fits is skipped, so a wrapper viewport does not capture the
    /// timeline; if none can scroll, the nearest is used and reads 0.
    #[default]
    Nearest,
    /// The farthest such scroll ancestor: the page.
    Root,
    /// A scroll container by key. It need not be an ancestor.
    Key(Cow<'static, str>),
}

/// Which part of an element's passage through the viewport spans 0..1.
///
/// "Leading" and "trailing" are in scroll direction: for a vertical axis the
/// leading edge is the top and the viewport's trailing edge is its bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewRange {
    /// 0 when the element's leading edge meets the viewport's trailing edge,
    /// 1 when its trailing edge leaves the viewport's leading edge.
    #[default]
    Cover,
    /// 0 when the element first fits entirely inside the viewport, 1 when it
    /// last does. An element longer than the viewport spans instead the
    /// travel during which it covers the viewport entirely.
    Contain,
    /// 0 as the leading edge appears, 1 when the element is fully inside.
    Entry,
    /// 0 as the trailing edge starts to leave, 1 when the element is fully
    /// outside.
    Exit,
}

/// What a timeline measures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TimelineKind {
    /// The container's own progress: 0 at the start of its scrollable range,
    /// 1 at the end.
    Scroll,
    /// This element's progress through the container's viewport.
    View {
        /// The span of the passage that maps to 0..1.
        range: ViewRange,
        /// Logical pixels shaved off the viewport's `[leading, trailing]`
        /// edges before measuring, so a sticky header or a bottom bar does
        /// not count as visible area.
        inset: [f32; 2],
    },
}

/// A declarative source of scroll progress for one view.
///
/// Build one with [`ScrollTimeline::scroll`] or [`ScrollTimeline::view`] and
/// attach it with [`View::scroll_timeline`](crate::api::View::scroll_timeline).
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollTimeline {
    /// The container whose position is measured.
    pub source: ScrollSource,
    /// The axis measured.
    pub axis: TimelineAxis,
    /// Container progress or element passage.
    pub kind: TimelineKind,
    /// Sub-range of the kind's natural range, as fractions. `[0.2, 0.6]`
    /// remaps that window to 0..1 and clamps outside it.
    pub range: [f32; 2],
    /// Easing applied to the clamped progress.
    pub timing: TimingFunction,
}

impl Default for ScrollTimeline {
    fn default() -> Self {
        Self::scroll()
    }
}

impl ScrollTimeline {
    /// The nearest scroll ancestor's vertical progress, linear over its full
    /// range.
    pub const fn scroll() -> Self {
        Self {
            source: ScrollSource::Nearest,
            axis: TimelineAxis::Vertical,
            kind: TimelineKind::Scroll,
            range: [0.0, 1.0],
            timing: TimingFunction::Linear,
        }
    }

    /// This element's vertical passage through the nearest scroll ancestor's
    /// viewport, over `range`, with no inset.
    pub const fn view(range: ViewRange) -> Self {
        Self {
            source: ScrollSource::Nearest,
            axis: TimelineAxis::Vertical,
            kind: TimelineKind::View {
                range,
                inset: [0.0, 0.0],
            },
            range: [0.0, 1.0],
            timing: TimingFunction::Linear,
        }
    }

    /// Chooses the container.
    pub fn source(mut self, source: ScrollSource) -> Self {
        self.source = source;
        self
    }

    /// Chooses the axis.
    pub const fn axis(mut self, axis: TimelineAxis) -> Self {
        self.axis = axis;
        self
    }

    /// Shrinks the viewport by `leading` and `trailing` logical pixels before
    /// measuring an element's passage. Ignored by [`TimelineKind::Scroll`].
    pub const fn inset(mut self, leading: f32, trailing: f32) -> Self {
        if let TimelineKind::View { inset, .. } = &mut self.kind {
            *inset = [leading, trailing];
        }
        self
    }

    /// Remaps the fraction `start..end` of the natural range to 0..1.
    pub const fn range(mut self, start: f32, end: f32) -> Self {
        self.range = [start, end];
        self
    }

    /// Eases the clamped progress.
    pub const fn timing(mut self, timing: TimingFunction) -> Self {
        self.timing = timing;
        self
    }

    /// Evaluates progress for the axis-projected `geometry`.
    ///
    /// Pure: the tree supplies the geometry after layout each frame. The
    /// result is clamped to 0..1 before easing. A container with nothing to
    /// scroll reads 0; an empty span (a zero-length element, an empty
    /// sub-range) reads as a step at its position.
    pub fn progress(&self, geometry: &TimelineGeometry) -> f32 {
        let raw = match self.kind {
            TimelineKind::Scroll => {
                let max = geometry.content - geometry.viewport;
                if max > 0.0 {
                    geometry.scroll / max
                } else {
                    0.0
                }
            }
            TimelineKind::View { range, inset } => {
                let [lead, trail] = inset;
                let [e0, e1] = geometry.element;
                let enter_start = e0 - (geometry.viewport - trail);
                let enter_end = e1 - (geometry.viewport - trail);
                let exit_start = e0 - lead;
                let exit_end = e1 - lead;
                let (start, end) = match range {
                    ViewRange::Cover => (enter_start, exit_end),
                    ViewRange::Entry => (enter_start, enter_end),
                    ViewRange::Exit => (exit_start, exit_end),
                    ViewRange::Contain => (enter_end.min(exit_start), enter_end.max(exit_start)),
                };
                ratio(geometry.scroll - start, end - start)
            }
        };
        let [start, end] = self.range;
        let t = ratio(raw - start, end - start).clamp(0.0, 1.0);
        self.timing.evaluate(t)
    }
}

/// `numerator / denominator`, reading a non-positive denominator as a step
/// at zero: 1 once the numerator is reached, 0 before.
fn ratio(numerator: f32, denominator: f32) -> f32 {
    if denominator > 0.0 {
        numerator / denominator
    } else if numerator >= 0.0 {
        1.0
    } else {
        0.0
    }
}

/// The inputs to [`ScrollTimeline::progress`], projected onto the timeline's
/// axis in layout space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimelineGeometry {
    /// The container's scroll position: how far its content has moved
    /// towards the leading edge. Zero at rest, positive when scrolled.
    pub scroll: f32,
    /// The viewport's length.
    pub viewport: f32,
    /// The scrollable content's length.
    pub content: f32,
    /// The element's leading and trailing edges in content space: relative
    /// to the viewport's leading edge at scroll zero.
    pub element: [f32; 2],
}

/// Style stops interpolated by scroll progress.
///
/// Between two stops each animatable field runs from the earlier stop's
/// value to the later stop's; a field a stop leaves out reads as the built
/// style's value, so `(1.0, StyleOverride::new())` is "back to normal".
/// Before the first stop the first applies fully; after the last, the last
/// does. The relative overrides (`opacity`, `brightness`, `saturation`)
/// scale the built value and hold once set — fade with `subtree_opacity`,
/// which is absolute.
#[derive(Debug, Clone, Default)]
pub struct ScrollKeyframes {
    frames: Vec<(f32, StyleOverride)>,
}

impl ScrollKeyframes {
    /// Resolves every stop's design-token steps against `tokens`.
    pub(crate) fn resolve_design_tokens(&mut self, tokens: &crate::api::design::DesignTokens) {
        for (_, stop) in &mut self.frames {
            stop.resolve_design_tokens(tokens);
        }
    }

    /// Sorts `frames` by stop. A `width_percent` in any stop is dropped with
    /// a warning: the timeline is evaluated after layout by design, and a
    /// layout property driven by scroll would relayout every frame.
    pub fn new(frames: impl IntoIterator<Item = (f32, StyleOverride)>) -> Self {
        let mut frames: Vec<_> = frames
            .into_iter()
            .map(|(stop, mut style)| {
                if style.width_percent.take().is_some() {
                    tracing::warn!(
                        stop,
                        "scroll keyframes cannot drive width_percent; the stop's width is ignored"
                    );
                }
                (stop, style)
            })
            .collect();
        frames.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self { frames }
    }

    /// Two stops: the base style at 0, `at_end` at 1.
    pub fn to(at_end: StyleOverride) -> Self {
        Self::new([(0.0, StyleOverride::new()), (1.0, at_end)])
    }

    /// The sorted stops.
    pub fn frames(&self) -> &[(f32, StyleOverride)] {
        &self.frames
    }

    /// `base` with the stops applied at progress `t`.
    pub fn apply(&self, base: &Style, t: f32) -> Style {
        let (Some(first), Some(last)) = (self.frames.first(), self.frames.last()) else {
            return base.clone();
        };
        if t <= first.0 {
            return base.apply_override(&first.1, 1.0);
        }
        if t >= last.0 {
            return base.apply_override(&last.1, 1.0);
        }
        // `t` is strictly inside (first.0, last.0), so a stop at or before it
        // exists and is not the last: the next stop exists and is later.
        let i = self
            .frames
            .iter()
            .rposition(|(stop, _)| *stop <= t)
            .unwrap_or(0);
        let (s0, k0) = &self.frames[i];
        let (s1, k1) = &self.frames[i + 1];
        let u = (t - s0) / (s1 - s0);
        let from = base.apply_override(k0, 1.0);
        let to = k1.clone().or(&StyleOverride::from_style(base));
        from.apply_override(&to, u)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    fn view_geometry(scroll: f32) -> TimelineGeometry {
        // A 100-tall element whose top sits 500 into 1000 of content, seen
        // through a 300-tall viewport.
        TimelineGeometry {
            scroll,
            viewport: 300.0,
            content: 1000.0,
            element: [500.0, 600.0],
        }
    }

    #[test]
    fn scroll_kind_spans_the_scrollable_range() {
        let timeline = ScrollTimeline::scroll();
        let at = |scroll| {
            timeline.progress(&TimelineGeometry {
                scroll,
                viewport: 300.0,
                content: 1000.0,
                element: [0.0, 0.0],
            })
        };
        assert!(near(at(0.0), 0.0));
        assert!(near(at(350.0), 0.5));
        assert!(near(at(700.0), 1.0));
        assert!(near(at(900.0), 1.0), "overscroll clamps");
        assert!(near(at(-50.0), 0.0), "rubber-band clamps");
    }

    #[test]
    fn scroll_kind_with_nothing_to_scroll_is_zero() {
        let timeline = ScrollTimeline::scroll();
        let g = TimelineGeometry {
            scroll: 0.0,
            viewport: 300.0,
            content: 200.0,
            element: [0.0, 0.0],
        };
        assert!(near(timeline.progress(&g), 0.0));
    }

    #[test]
    fn cover_runs_from_first_pixel_in_to_last_pixel_out() {
        let timeline = ScrollTimeline::view(ViewRange::Cover);
        // Leading edge meets the viewport's bottom at scroll 200; trailing
        // edge leaves the top at scroll 600.
        assert!(near(timeline.progress(&view_geometry(200.0)), 0.0));
        assert!(near(timeline.progress(&view_geometry(400.0)), 0.5));
        assert!(near(timeline.progress(&view_geometry(600.0)), 1.0));
        assert!(near(timeline.progress(&view_geometry(0.0)), 0.0));
        assert!(near(timeline.progress(&view_geometry(700.0)), 1.0));
    }

    #[test]
    fn entry_runs_while_the_element_crosses_the_trailing_edge() {
        let timeline = ScrollTimeline::view(ViewRange::Entry);
        assert!(near(timeline.progress(&view_geometry(200.0)), 0.0));
        assert!(near(timeline.progress(&view_geometry(250.0)), 0.5));
        assert!(near(timeline.progress(&view_geometry(300.0)), 1.0));
    }

    #[test]
    fn exit_runs_while_the_element_crosses_the_leading_edge() {
        let timeline = ScrollTimeline::view(ViewRange::Exit);
        assert!(near(timeline.progress(&view_geometry(500.0)), 0.0));
        assert!(near(timeline.progress(&view_geometry(550.0)), 0.5));
        assert!(near(timeline.progress(&view_geometry(600.0)), 1.0));
    }

    #[test]
    fn contain_spans_full_visibility_for_a_short_element() {
        let timeline = ScrollTimeline::view(ViewRange::Contain);
        // Fully inside from scroll 300 (bottom edge enters) to 500 (top edge leaves).
        assert!(near(timeline.progress(&view_geometry(300.0)), 0.0));
        assert!(near(timeline.progress(&view_geometry(400.0)), 0.5));
        assert!(near(timeline.progress(&view_geometry(500.0)), 1.0));
    }

    #[test]
    fn contain_spans_full_coverage_for_a_tall_element() {
        let timeline = ScrollTimeline::view(ViewRange::Contain);
        // 800 tall in a 300 viewport: covers it from scroll 100 to 600.
        let g = |scroll| TimelineGeometry {
            scroll,
            viewport: 300.0,
            content: 2000.0,
            element: [100.0, 900.0],
        };
        assert!(near(timeline.progress(&g(100.0)), 0.0));
        assert!(near(timeline.progress(&g(350.0)), 0.5));
        assert!(near(timeline.progress(&g(600.0)), 1.0));
    }

    #[test]
    fn insets_shrink_the_viewport() {
        // A 50px bar at the bottom: the element "enters" 50px later.
        let timeline = ScrollTimeline::view(ViewRange::Entry).inset(0.0, 50.0);
        assert!(near(timeline.progress(&view_geometry(250.0)), 0.0));
        assert!(near(timeline.progress(&view_geometry(350.0)), 1.0));

        // A 60px header at the top: the element "exits" 60px earlier.
        let timeline = ScrollTimeline::view(ViewRange::Exit).inset(60.0, 0.0);
        assert!(near(timeline.progress(&view_geometry(440.0)), 0.0));
        assert!(near(timeline.progress(&view_geometry(540.0)), 1.0));
    }

    #[test]
    fn sub_range_remaps_and_clamps() {
        let timeline = ScrollTimeline::scroll().range(0.25, 0.75);
        let at = |scroll| {
            timeline.progress(&TimelineGeometry {
                scroll,
                viewport: 0.0,
                content: 100.0,
                element: [0.0, 0.0],
            })
        };
        assert!(near(at(10.0), 0.0));
        assert!(near(at(25.0), 0.0));
        assert!(near(at(50.0), 0.5));
        assert!(near(at(75.0), 1.0));
        assert!(near(at(90.0), 1.0));
    }

    #[test]
    fn empty_sub_range_is_a_step() {
        let timeline = ScrollTimeline::scroll().range(0.5, 0.5);
        let at = |scroll| {
            timeline.progress(&TimelineGeometry {
                scroll,
                viewport: 0.0,
                content: 100.0,
                element: [0.0, 0.0],
            })
        };
        assert!(near(at(49.0), 0.0));
        assert!(near(at(50.0), 1.0));
    }

    #[test]
    fn timing_eases_the_clamped_progress() {
        let timeline = ScrollTimeline::scroll().timing(TimingFunction::EaseIn);
        let g = TimelineGeometry {
            scroll: 50.0,
            viewport: 0.0,
            content: 100.0,
            element: [0.0, 0.0],
        };
        let eased = timeline.progress(&g);
        assert!(
            eased < 0.5,
            "ease-in is below linear at the midpoint: {eased}"
        );
        assert!(near(TimingFunction::EaseIn.evaluate(0.5), eased));
    }

    #[test]
    fn horizontal_axis_uses_the_same_math() {
        // The axis is a projection choice made by the tree; the math is
        // identical, so a horizontal timeline evaluates the same geometry.
        let vertical = ScrollTimeline::view(ViewRange::Cover);
        let horizontal = ScrollTimeline::view(ViewRange::Cover).axis(TimelineAxis::Horizontal);
        let g = view_geometry(400.0);
        assert!(near(vertical.progress(&g), horizontal.progress(&g)));
    }

    #[test]
    fn keyframes_hold_then_fade_with_three_stops() {
        let frames = ScrollKeyframes::new([
            (0.0, StyleOverride::new().translation(0.0, 0.0)),
            (0.5, StyleOverride::new().translation(0.0, 100.0)),
            (1.0, StyleOverride::new().translation(0.0, 0.0)),
        ]);
        let base = Style::new();
        let y = |t| frames.apply(&base, t).translation[1];
        assert!(near(y(0.0), 0.0));
        assert!(near(y(0.25), 50.0));
        assert!(near(y(0.5), 100.0));
        assert!(near(y(0.75), 50.0));
        assert!(near(y(1.0), 0.0));
    }

    #[test]
    fn keyframes_clamp_outside_the_stops() {
        let frames = ScrollKeyframes::new([
            (0.2, StyleOverride::new().translation(0.0, 0.0)),
            (0.8, StyleOverride::new().translation(0.0, 100.0)),
        ]);
        let base = Style::new();
        let y = |t| frames.apply(&base, t).translation[1];
        assert!(near(y(0.0), 0.0));
        assert!(near(y(1.0), 100.0));
        assert!(near(y(0.5), 50.0));
    }

    #[test]
    fn a_field_a_stop_omits_reads_as_the_built_style() {
        let frames = ScrollKeyframes::new([
            (0.0, StyleOverride::new().scale(0.5).translation(0.0, 40.0)),
            (1.0, StyleOverride::new()),
        ]);
        let base = Style::new().translation(0.0, 10.0);
        let mid = frames.apply(&base, 0.5);
        assert!(near(mid.scale_3d[0], 0.75));
        assert!(near(mid.translation[1], 25.0));
        let end = frames.apply(&base, 1.0);
        assert!(near(end.scale_3d[0], 1.0));
        assert!(near(end.translation[1], 10.0));
    }

    #[test]
    fn stops_are_sorted_on_construction() {
        let frames = ScrollKeyframes::new([
            (1.0, StyleOverride::new().translation(0.0, 100.0)),
            (0.0, StyleOverride::new().translation(0.0, 0.0)),
        ]);
        assert!(near(frames.frames()[0].0, 0.0));
        assert!(near(frames.apply(&Style::new(), 0.25).translation[1], 25.0));
    }

    #[test]
    fn to_is_base_then_end() {
        let frames = ScrollKeyframes::to(StyleOverride::new().translation(0.0, 100.0));
        let base = Style::new();
        assert!(near(frames.apply(&base, 0.0).translation[1], 0.0));
        assert!(near(frames.apply(&base, 0.5).translation[1], 50.0));
        assert!(near(frames.apply(&base, 1.0).translation[1], 100.0));
    }

    #[test]
    fn width_percent_is_rejected() {
        let frames = ScrollKeyframes::new([(1.0, StyleOverride::new().width_percent(50.0))]);
        assert!(frames.frames()[0].1.width_percent.is_none());
    }

    #[test]
    fn empty_keyframes_leave_the_base_alone() {
        let base = Style::new().translation(0.0, 30.0);
        assert!(near(
            ScrollKeyframes::default().apply(&base, 0.7).translation[1],
            30.0
        ));
    }
}
