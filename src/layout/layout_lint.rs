//! Debug-build layout lints: fill requests that went unmet, zero-min-size
//! items compressed below their content, and text with no colour to inherit.
//!
//! Flexbox and grid hand out *free space*, and free space only exists inside
//! a definitely-sized container. A `flex_grow`, percent-sized, or `fr`-track
//! child of a content-sized parent therefore lays out to zero (or, for a
//! scroll container, to its whole content) without any error: the pane is
//! simply empty, or never scrolls. The rule is documented, but a rule in a
//! document does not fire when violated. This pass runs after every layout in
//! debug builds and reports each finding once per node path, naming the
//! parent that failed to bound it. Release builds compile it out.

use crate::api::{
    AlignItems, Dimension, Display, FlexDirection, GridTrack, Overflow, Position, Style,
    TrackBound, View,
};

use super::view_tree::ViewTree;

/// A layout axis, named the way the style builders name it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Axis {
    Width,
    Height,
}

impl Axis {
    fn name(self) -> &'static str {
        match self {
            Axis::Width => "width",
            Axis::Height => "height",
        }
    }

    fn size_of(self, style: &Style) -> Dimension {
        match self {
            Axis::Width => style.width,
            Axis::Height => style.height,
        }
    }

    fn min_size_of(self, style: &Style) -> Dimension {
        match self {
            Axis::Width => style.min_width,
            Axis::Height => style.min_height,
        }
    }

    fn insets_of(self, style: &Style) -> (Dimension, Dimension) {
        let [top, right, bottom, left] = style.insets();
        match self {
            Axis::Width => (left, right),
            Axis::Height => (top, bottom),
        }
    }

    fn laid_out(self, layout: &taffy::Layout) -> f32 {
        match self {
            Axis::Width => layout.size.width,
            Axis::Height => layout.size.height,
        }
    }

    /// The far edge of a child's border box on this axis, in its parent's
    /// content coordinates.
    fn far_edge(self, layout: &taffy::Layout) -> f32 {
        match self {
            Axis::Width => layout.location.x + layout.size.width,
            Axis::Height => layout.location.y + layout.size.height,
        }
    }
}

/// What a node reported, so a repeat on the same path stays silent.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Finding {
    /// A fill request laid out to zero.
    Collapsed(Axis),
    /// A scroll container's fill request went unmet: it grew to its content
    /// and will never scroll.
    Unfilled(Axis),
    /// A zero-min-size item shrank below its content with overflow visible.
    Compressed(Axis),
    /// The `ViewTree` root declared insets or margins that Taffy ignores.
    RootInsets,
    /// An unsized text view laid out to zero because `compute_layout` ran
    /// without a `TextMeasurer`.
    UnmeasuredText,
}

/// Why a child asked its parent for space on an axis.
#[derive(Clone, Copy, Debug)]
enum FillRequest {
    FlexGrow,
    Percent(f32),
    GridFr,
}

impl FillRequest {
    fn describe(self, axis: Axis) -> String {
        match self {
            FillRequest::FlexGrow => "flex_grow".to_string(),
            FillRequest::Percent(p) => format!("{}_percent({p})", axis.name()),
            FillRequest::GridFr => "an fr track".to_string(),
        }
    }
}

fn track_has_fr(track: &GridTrack) -> bool {
    match track {
        GridTrack::Fr(f) => *f > 0.0,
        GridTrack::MinMax { max, .. } => matches!(max, TrackBound::Fr(f) if *f > 0.0),
        GridTrack::Repeat { tracks, .. } => tracks.iter().any(track_has_fr),
        _ => false,
    }
}

/// The parent's flex main axis.
fn main_axis(parent: &Style) -> Axis {
    match parent.flex_direction {
        FlexDirection::Row | FlexDirection::RowReverse => Axis::Width,
        FlexDirection::Column | FlexDirection::ColumnReverse => Axis::Height,
    }
}

fn fill_request(child: &Style, parent: &Style, axis: Axis) -> Option<FillRequest> {
    if let Dimension::Percent(p) = axis.size_of(child)
        && p > 0.0
    {
        return Some(FillRequest::Percent(p));
    }
    match parent.display {
        Display::Grid => {
            let tracks = match axis {
                Axis::Width => parent.grid_template_columns(),
                Axis::Height => parent.grid_template_rows(),
            };
            (matches!(axis.size_of(child), Dimension::Auto) && tracks.iter().any(track_has_fr))
                .then_some(FillRequest::GridFr)
        }
        Display::Flex => {
            (main_axis(parent) == axis && child.flex_grow > 0.0).then_some(FillRequest::FlexGrow)
        }
    }
}

/// Whether `node`'s size on `axis` can be read off its styles as definite.
///
/// Errs towards "definite": a percent, a grid cell, a flex item that grows on
/// its parent's main axis, or one stretched on the cross axis all *may* be
/// definite depending on ancestors this function does not walk, and a quiet
/// false negative beats a false warning. What is left — an `auto` size in a
/// context that never stretches it — is content-sized for certain.
fn is_statically_definite(node: &Style, parent: Option<&Style>, axis: Axis) -> bool {
    match axis.size_of(node) {
        Dimension::Px(_) | Dimension::Percent(_) => true,
        Dimension::MinContent | Dimension::MaxContent | Dimension::FitContent => false,
        Dimension::Auto => {
            let Some(parent) = parent else {
                return false;
            };
            if node.position == Position::Absolute {
                let (start, end) = axis.insets_of(node);
                return !matches!(start, Dimension::Auto) && !matches!(end, Dimension::Auto);
            }
            match parent.display {
                Display::Grid => true,
                Display::Flex if main_axis(parent) == axis => node.flex_grow > 0.0,
                Display::Flex => parent.align_items == AlignItems::Stretch,
            }
        }
    }
}

/// A view with nothing of its own to show: a spacer, a stretch strut, a
/// slot waiting for content. Laying out to zero loses nothing. A leaf that
/// paints — a divider's line, a bordered box — is content.
fn is_empty_leaf(view: &View) -> bool {
    view.children.is_empty()
        && view.text_content.is_none()
        && view.style.background.alpha() <= 0.0
        && !view.style.has_visible_border()
}

fn describe_view(view: &View, path: &[usize]) -> String {
    if path.is_empty() {
        return "the root view".to_string();
    }
    let path: Vec<String> = path.iter().map(usize::to_string).collect();
    let path = path.join("/");
    match view.key.as_deref() {
        Some(key) if !key.starts_with("__") => format!("'{key}' (path {path})"),
        _ => format!("view at path {path}"),
    }
}

struct Frame<'a> {
    parent: &'a View,
    grandparent: Option<&'a View>,
    path: Vec<usize>,
    /// An ancestor already reported this frame or earlier: its subtree
    /// collapsed as a consequence, so it stays silent.
    reported_above: bool,
}

impl ViewTree {
    /// Reports unmet fill requests, zero-min-size items compressed below their
    /// content, ignored root insets, and (when `check_unmeasured_text` is set)
    /// unsized text views laid out to zero without a `TextMeasurer`, once per
    /// node path for the life of this tree.
    pub(super) fn lint_layout(&mut self) {
        self.lint_layout_inner(false);
    }

    /// Like [`lint_layout`](Self::lint_layout), also warning on unsized text
    /// views that laid out to `0 px` because `compute_layout` ran without a
    /// [`TextMeasurer`](super::TextMeasurer).
    pub(super) fn lint_layout_without_text_measurer(&mut self) {
        self.lint_layout_inner(true);
    }

    fn lint_layout_inner(&mut self, check_unmeasured_text: bool) {
        let mut findings: Vec<(Vec<usize>, Finding)> = Vec::new();
        self.lint_root_insets(&mut findings);
        if check_unmeasured_text {
            self.lint_unmeasured_text_node(&self.root, &[], &mut findings);
        }
        self.lint_children(
            Frame {
                parent: &self.root,
                grandparent: None,
                path: Vec::new(),
                reported_above: false,
            },
            check_unmeasured_text,
            &mut findings,
        );
        for (path, finding) in findings {
            self.reported_layout_findings.insert((path, finding));
        }
    }

    fn lint_root_insets(&self, findings: &mut Vec<(Vec<usize>, Finding)>) {
        let style = &self.root.style;
        let dir = self.root_direction();
        let has_insets = style
            .insets_for(dir)
            .iter()
            .any(|d| !matches!(d, Dimension::Auto));
        let has_margin = style.margin_px_for(dir).iter().any(|&px| px != 0.0);
        if has_insets || has_margin {
            let finding = Finding::RootInsets;
            if self.is_new_finding(&[], finding) {
                let root = describe_view(&self.root, &[]);
                tracing::warn!(
                    "layout: {root} sets insets or margins, which Taffy ignores on the \
                     ViewTree root (the root is always placed at (0, 0)). Move the offset \
                     onto a child view or wrap the content in a container with padding."
                );
            }
            findings.push((Vec::new(), finding));
        }
    }

    fn lint_unmeasured_text_node(
        &self,
        view: &View,
        path: &[usize],
        findings: &mut Vec<(Vec<usize>, Finding)>,
    ) {
        if view
            .text_content
            .as_deref()
            .is_some_and(|tc| !tc.text.is_empty())
            && let Some(layout) = self.layout_of(view)
        {
            let is_content_sized = |d| {
                matches!(
                    d,
                    Dimension::Auto
                        | Dimension::MinContent
                        | Dimension::MaxContent
                        | Dimension::FitContent
                )
            };
            let zero_auto_w = is_content_sized(view.style.width) && layout.size.width <= 0.0;
            let zero_auto_h = is_content_sized(view.style.height) && layout.size.height <= 0.0;
            if zero_auto_w || zero_auto_h {
                let finding = Finding::UnmeasuredText;
                if self.is_new_finding(path, finding) {
                    let who = describe_view(view, path);
                    tracing::warn!(
                        "layout: {who} has text with an auto dimension that laid out to 0 px \
                         because ViewTree::compute_layout has no TextMeasurer. Call \
                         ViewTree::compute_layout_with_text(...) or give the view an explicit \
                         width and height."
                    );
                }
                findings.push((path.to_vec(), finding));
            }
        }
    }

    fn layout_of(&self, view: &View) -> Option<&taffy::Layout> {
        let node = self.view_to_node.get(&view.id())?;
        self.layout.get_layout(*node).ok()
    }

    fn lint_children(
        &self,
        frame: Frame<'_>,
        check_unmeasured_text: bool,
        findings: &mut Vec<(Vec<usize>, Finding)>,
    ) {
        let Some(parent_layout) = self.layout_of(frame.parent) else {
            return;
        };
        for (index, child) in frame.parent.children.iter().enumerate() {
            let mut path = frame.path.clone();
            path.push(index);
            let Some(layout) = self.layout_of(child) else {
                continue;
            };
            let mut reported = frame.reported_above;
            if !reported {
                for axis in [Axis::Width, Axis::Height] {
                    if let Some(finding) =
                        self.lint_child(&frame, child, &path, layout, parent_layout, axis)
                    {
                        reported = true;
                        findings.push((path.clone(), finding));
                    }
                }
                if !reported && check_unmeasured_text {
                    self.lint_unmeasured_text_node(child, &path, findings);
                }
            }
            self.lint_children(
                Frame {
                    parent: child,
                    grandparent: Some(frame.parent),
                    path,
                    reported_above: reported,
                },
                check_unmeasured_text,
                findings,
            );
        }
    }

    fn lint_child(
        &self,
        frame: &Frame<'_>,
        child: &View,
        path: &[usize],
        layout: &taffy::Layout,
        parent_layout: &taffy::Layout,
        axis: Axis,
    ) -> Option<Finding> {
        let parent_style = &frame.parent.style;
        let grandparent_style = frame.grandparent.map(|gp| &gp.style);
        let parent_content_sized = !is_statically_definite(parent_style, grandparent_style, axis);
        let size = axis.laid_out(layout);
        let axis_name = axis.name();

        if let Some(request) = fill_request(&child.style, parent_style, axis)
            && !is_empty_leaf(child)
        {
            if size <= 0.0 && (axis.laid_out(parent_layout) > 0.0 || parent_content_sized) {
                let finding = Finding::Collapsed(axis);
                if self.is_new_finding(path, finding) {
                    let parent = describe_view(frame.parent, &frame.path[..]);
                    let child = describe_view(child, path);
                    match request {
                        FillRequest::GridFr => tracing::warn!(
                            "layout: {child} sits in an fr track of grid {parent} but laid out \
                             to 0 px {axis_name}: the grid has no definite {axis_name}, so its \
                             fr tracks resolved to zero. Give the grid a {axis_name} \
                             ({axis_name}_percent(100.0), or a bounded ancestor)."
                        ),
                        request if parent_content_sized => {
                            let request = request.describe(axis);
                            tracing::warn!(
                                "layout: {child} asks to fill its {axis_name} ({request}) but \
                                 laid out to 0 px: its parent {parent} is content-sized \
                                 ({axis_name}: auto), so there is no free space to take. Give \
                                 the parent a definite {axis_name} ({axis_name}, \
                                 {axis_name}_percent, or flex_grow inside a bounded container)."
                            );
                        }
                        request => {
                            let request = request.describe(axis);
                            tracing::warn!(
                                "layout: {child} asks to fill its {axis_name} ({request}) but \
                                 laid out to 0 px: its siblings inside {parent} consumed every \
                                 pixel of the parent's {axis_name}."
                            );
                        }
                    }
                }
                return Some(finding);
            }
            if child.style.overflow == Overflow::Scroll
                && parent_content_sized
                && !matches!(request, FillRequest::GridFr)
            {
                let finding = Finding::Unfilled(axis);
                if self.is_new_finding(path, finding) {
                    let parent = describe_view(frame.parent, &frame.path[..]);
                    let child = describe_view(child, path);
                    let request = request.describe(axis);
                    tracing::warn!(
                        "layout: {child} asks to fill its {axis_name} ({request}) but its \
                         parent {parent} is content-sized ({axis_name}: auto), so it grew to \
                         its whole content ({size:.0} px) and will never scroll. Give the \
                         parent a definite {axis_name} ({axis_name}, {axis_name}_percent, or \
                         flex_grow inside a bounded container)."
                    );
                }
                return Some(finding);
            }
        }

        if matches!(axis.min_size_of(&child.style), Dimension::Px(px) if px <= 0.0)
            && child.style.overflow == Overflow::Visible
        {
            let extent = child
                .children
                .iter()
                .filter(|c| c.style.position != Position::Absolute)
                .filter_map(|c| self.layout_of(c))
                .map(|l| axis.far_edge(l))
                .fold(0.0, f32::max);
            if extent > size + 0.5 {
                let finding = Finding::Compressed(axis);
                if self.is_new_finding(path, finding) {
                    let child = describe_view(child, path);
                    tracing::warn!(
                        "layout: {child} was compressed to {size:.0} px {axis_name} below its \
                         {extent:.0} px of content: min_{axis_name}(0.0) let flex shrink it and \
                         overflow is visible, so the excess paints over whatever follows. \
                         Scroll the content (Overflow::Scroll) or drop the zero minimum."
                    );
                }
                return Some(finding);
            }
        }
        None
    }

    fn is_new_finding(&self, path: &[usize], finding: Finding) -> bool {
        !self
            .reported_layout_findings
            .contains(&(path.to_vec(), finding))
    }

    /// Reports a text view that resolved no colour of its own and none from
    /// any ancestor, once per node path. Black is invisible on every dark
    /// theme, and nothing else says why the text is missing.
    pub(super) fn warn_black_text_fallback(&self, view: &View) {
        let Some(path) = self.view_paths.get(&view.id()) else {
            return;
        };
        if !self.reported_black_text.borrow_mut().insert(path.clone()) {
            return;
        }
        let view = describe_view(view, path);
        tracing::warn!(
            "text: {view} has no colour and no ancestor sets one; falling back to black. \
             Set text_color on it or on a containing view (a themed root is the usual place)."
        );
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex};

    use tracing_subscriber::fmt::MakeWriter;

    use crate::api::{AlignItems, GridTrack, Overflow, Style, View};
    use crate::layout::ViewTree;

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Write for Capture {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Capture {
        type Writer = Capture;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// Lays `root` out twice at 800×600 and returns every warning line.
    /// Two passes prove the once-per-path dedup.
    fn warnings_for(root: View) -> Vec<String> {
        let capture = Capture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(capture.clone())
            .with_max_level(tracing::Level::WARN)
            .without_time()
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout(800.0, 600.0).expect("layout");
            tree.compute_layout(800.0, 600.0).expect("layout");
        });
        let output = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        output
            .lines()
            .filter(|line| line.contains("layout:"))
            .map(str::to_string)
            .collect()
    }

    fn window(child: View) -> View {
        View::new()
            .style(Style::new().width(800.0).height(600.0).column())
            .child(child)
    }

    /// A content-sized column: the shape every collapse has in common.
    fn bare_vstack(child: View) -> View {
        View::new().style(Style::new().column()).child(child)
    }

    fn bounded_vstack(child: View) -> View {
        View::new()
            .style(
                Style::new()
                    .column()
                    .height_percent(100.0)
                    .width_percent(100.0),
            )
            .child(child)
    }

    /// A virtualized list: fills, measures its rows after layout, so its
    /// intrinsic height is zero.
    fn list() -> View {
        View::new()
            .key("list")
            .style(Style::new().flex_grow(1.0).min_height(0.0))
            .child(View::new().style(Style::new().column()))
    }

    fn empty_state() -> View {
        View::new()
            .key("empty-state")
            .style(Style::new().width_percent(100.0).height_percent(100.0))
            .child(View::new().style(Style::new().column()))
    }

    fn form() -> View {
        View::new()
            .key("form")
            .style(Style::new().grid_columns([GridTrack::Auto, GridTrack::Fr(1.0)]))
            .child(View::new().style(Style::new().width(80.0).height(20.0)))
            .child(
                View::new()
                    .key("field")
                    .style(Style::new().height(20.0))
                    .child(View::new().style(Style::new().height(20.0))),
            )
    }

    fn filling_scroll() -> View {
        View::new()
            .key("scroll")
            .style(
                Style::new()
                    .flex_grow(1.0)
                    .min_height(0.0)
                    .overflow(Overflow::Scroll),
            )
            .child(
                View::new()
                    .style(Style::new().column())
                    .child(View::new().style(Style::new().height(2000.0))),
            )
    }

    #[test]
    fn flex_grow_in_content_sized_column_warns_once() {
        let warnings = warnings_for(window(bare_vstack(list())));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(warnings[0].contains("'list'"), "{}", warnings[0]);
        assert!(
            warnings[0].contains("fill its height (flex_grow)"),
            "{}",
            warnings[0]
        );
        assert!(warnings[0].contains("is content-sized"), "{}", warnings[0]);
    }

    #[test]
    fn percent_height_in_content_sized_column_warns_once() {
        let warnings = warnings_for(window(bare_vstack(empty_state())));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(
            warnings[0].contains("height_percent(100)"),
            "{}",
            warnings[0]
        );
    }

    #[test]
    fn grid_fr_columns_in_content_sized_row_warn_once() {
        let row = View::new().style(Style::new().row()).child(form());
        let warnings = warnings_for(window(row));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(warnings[0].contains("'field'"), "{}", warnings[0]);
        assert!(
            warnings[0].contains("fr track of grid 'form'"),
            "{}",
            warnings[0]
        );
    }

    #[test]
    fn grid_fr_columns_under_align_start_warn_once() {
        let column = View::new()
            .style(Style::new().column().align(AlignItems::Start))
            .child(form());
        let warnings = warnings_for(window(column));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(warnings[0].contains("'field'"), "{}", warnings[0]);
    }

    #[test]
    fn filling_scroll_in_content_sized_column_warns_once() {
        let warnings = warnings_for(window(bare_vstack(filling_scroll())));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(warnings[0].contains("'scroll'"), "{}", warnings[0]);
        assert!(
            warnings[0].contains("grew to its whole content (2000 px) and will never scroll"),
            "{}",
            warnings[0]
        );
    }

    #[test]
    fn bounded_versions_stay_silent() {
        for child in [list(), empty_state(), form(), filling_scroll()] {
            let warnings = warnings_for(window(bounded_vstack(child)));
            assert!(warnings.is_empty(), "{warnings:#?}");
        }
    }

    #[test]
    fn stretched_cross_axis_counts_as_bounded() {
        // A column child of a column stretches to the parent's width, so a
        // grid inside it has a definite width without saying so.
        let warnings = warnings_for(window(bare_vstack(form())));
        assert!(warnings.is_empty(), "{warnings:#?}");
    }

    #[test]
    fn collapsed_subtree_reports_only_its_top() {
        let outer = View::new()
            .key("outer")
            .style(Style::new().column().height_percent(100.0))
            .child(list());
        let warnings = warnings_for(window(bare_vstack(outer)));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(warnings[0].contains("'outer'"), "{}", warnings[0]);
    }

    #[test]
    fn spacers_squeezed_out_stay_silent() {
        // hstack([label, spacer(), button]) inside a hugging row: the spacer
        // has nothing to show, so its zero width is not a collapse.
        let row = View::new()
            .style(Style::new().row())
            .child(View::new().style(Style::new().width(80.0).height(20.0)))
            .child(View::new().style(Style::new().flex_grow(1.0)))
            .child(View::new().style(Style::new().width(80.0).height(20.0)));
        let hugging = View::new()
            .style(Style::new().column().align(AlignItems::Start))
            .child(row);
        let warnings = warnings_for(window(hugging));
        assert!(warnings.is_empty(), "{warnings:#?}");
    }

    /// A divider is a leaf too, but it paints a line: losing it is a loss.
    #[test]
    fn painted_leaves_still_warn() {
        let divider = View::new().key("divider").style(
            Style::new()
                .width_percent(100.0)
                .height(1.0)
                .background(crate::api::Color::WHITE),
        );
        // A content-sized root: a golden scene rendering a bare screen.
        let hugging = View::new()
            .style(Style::new().column())
            .child(View::new().style(Style::new().width(108.0).height(40.0)))
            .child(divider);
        let warnings = warnings_for(hugging);
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(warnings[0].contains("'divider'"), "{}", warnings[0]);
    }

    #[test]
    fn definite_zero_parent_is_deliberate() {
        // A disclosure collapsed to height 0 by animation: its filling child
        // is zero on purpose.
        let collapsed = View::new()
            .style(Style::new().column().height(0.0))
            .child(list());
        let warnings = warnings_for(window(collapsed));
        assert!(warnings.is_empty(), "{warnings:#?}");
    }

    #[test]
    fn siblings_consuming_the_parent_are_named() {
        let column = View::new()
            .style(Style::new().column().height_percent(100.0))
            .child(View::new().style(Style::new().height(600.0).flex_shrink(0.0)))
            .child(list());
        let warnings = warnings_for(window(column));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(warnings[0].contains("siblings inside"), "{}", warnings[0]);
    }

    #[test]
    fn zero_min_height_compressed_below_content_warns() {
        // page().fixed() with a body taller than the page: the body's text
        // line boxes cannot shrink, so the body keeps its height while the
        // zero-min inner does not.
        let inner = View::new()
            .key("page-inner")
            .style(Style::new().column().flex_grow(1.0).min_height(0.0))
            .child(View::new().style(Style::new().height(2000.0).flex_shrink(0.0)));
        let warnings = warnings_for(window(inner));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(warnings[0].contains("'page-inner'"), "{}", warnings[0]);
        assert!(
            warnings[0].contains("compressed to 600 px height below its 2000 px"),
            "{}",
            warnings[0]
        );
    }

    struct FixedMeasurer;

    impl crate::layout::TextMeasurer for FixedMeasurer {
        fn measure_text(
            &mut self,
            text: &str,
            font_size: f32,
            line_height: f32,
            _max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            (text.len() as f32 * font_size * 0.6, line_height)
        }
    }

    /// Lays `root` out with text and walks its positioned text twice,
    /// returning every text warning line.
    fn text_warnings_for(root: View) -> Vec<String> {
        let capture = Capture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(capture.clone())
            .with_max_level(tracing::Level::WARN)
            .without_time()
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout_with_text(800.0, 600.0, &mut FixedMeasurer)
                .expect("layout");
            let _ = tree.generate_positioned_text(None);
            let _ = tree.generate_positioned_text(None);
        });
        let output = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        output
            .lines()
            .filter(|line| line.contains("text:"))
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn uncoloured_text_warns_once() {
        let warnings = text_warnings_for(window(View::new().key("caption").text("hello")));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(warnings[0].contains("'caption'"), "{}", warnings[0]);
        assert!(
            warnings[0].contains("falling back to black"),
            "{}",
            warnings[0]
        );
    }

    #[test]
    fn inherited_text_colour_is_silent() {
        let root = View::new()
            .style(
                Style::new()
                    .width(800.0)
                    .height(600.0)
                    .text_color(crate::api::Color::WHITE),
            )
            .child(View::new().text("hello"));
        let warnings = text_warnings_for(root);
        assert!(warnings.is_empty(), "{warnings:#?}");
    }

    #[test]
    fn scrolling_container_may_hold_taller_content() {
        let scroll = View::new()
            .style(
                Style::new()
                    .column()
                    .flex_grow(1.0)
                    .min_height(0.0)
                    .overflow(Overflow::Scroll),
            )
            .child(View::new().style(Style::new().height(2000.0)));
        let warnings = warnings_for(window(scroll));
        assert!(warnings.is_empty(), "{warnings:#?}");
    }

    #[test]
    fn root_insets_warn_once() {
        let root = View::new().style(Style::new().width(200.0).height(100.0).left(40.0));
        let warnings = warnings_for(root);
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(
            warnings[0].contains("Taffy ignores on the ViewTree root"),
            "{}",
            warnings[0]
        );
    }

    #[test]
    fn unmeasured_text_in_compute_layout_warns_once() {
        let warnings = warnings_for(window(View::new().key("title").text("hello")));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(warnings[0].contains("'title'"), "{}", warnings[0]);
        assert!(
            warnings[0].contains("compute_layout_with_text"),
            "{}",
            warnings[0]
        );
    }

    #[test]
    fn explicitly_sized_text_in_compute_layout_is_silent() {
        let warnings = warnings_for(window(
            View::new()
                .style(Style::new().width(120.0).height(24.0))
                .text("hello"),
        ));
        assert!(warnings.is_empty(), "{warnings:#?}");
    }

    #[test]
    fn text_in_compute_layout_with_text_is_silent() {
        let capture = Capture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(capture.clone())
            .with_max_level(tracing::Level::WARN)
            .without_time()
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let mut tree =
                ViewTree::new(window(View::new().key("title").text("hello"))).expect("tree");
            tree.compute_layout_with_text(800.0, 600.0, &mut FixedMeasurer)
                .expect("layout");
        });
        let output = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        let layout_warnings: Vec<&str> = output
            .lines()
            .filter(|line| line.contains("layout:"))
            .collect();
        assert!(layout_warnings.is_empty(), "{layout_warnings:#?}");
    }
}
