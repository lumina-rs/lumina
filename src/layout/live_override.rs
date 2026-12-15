//! Runtime style/text live-editing overrides on [`ViewTree`].
//!
//! Stores per-key property overrides so live edits sent from DevTools / Lumina
//! Builder apply immediately without a rebuild, survive reactive `set_root` and
//! `patch_subtree` rebuilds, and restore pristine base values (including design
//! tokens and per-edge borders) on single-field or full reset.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use crate::api::design::{Radius, Space};
use crate::api::{
    AlignItems, Color, Dimension, FlexDirection, JustifyContent, Resolved, View, ViewId,
};
use crate::layout::view_tree::{ViewTree, view_at_in, view_at_mut_in};
use crate::tools::{KeyStability, LiveProperty, LivePropertyField, LiveStyleSnapshot};

/// Saved base values captured from a `View` before live overrides mutate it.
///
/// Storing the native `Style` / `TextContent` types preserves design tokens
/// (`Space`, `Radius`), per-edge border configurations, and inherited vs
/// explicit text colors on reset.
#[derive(Debug, Default, Clone)]
struct SavedOriginals {
    padding: Option<[Resolved<Space>; 4]>,
    margin: Option<[f32; 4]>,
    gap: Option<Resolved<Space>>,
    width: Option<Dimension>,
    height: Option<Dimension>,
    min_width: Option<Dimension>,
    min_height: Option<Dimension>,
    max_width: Option<Dimension>,
    max_height: Option<Dimension>,
    flex_direction: Option<FlexDirection>,
    justify_content: Option<JustifyContent>,
    align_items: Option<AlignItems>,
    flex_grow: Option<f32>,
    flex_shrink: Option<f32>,
    background: Option<Color>,
    border_edges: Option<[Option<(f32, Color)>; 4]>,
    corner_radii: Option<[Resolved<Radius>; 4]>,
    opacity: Option<f32>,
    text: Option<String>,
    font_size: Option<f32>,
    style_text_color: Option<Option<Color>>,
    tc_color: Option<Option<Color>>,
}

impl SavedOriginals {
    fn clear(&mut self) {
        *self = Self::default();
    }

    fn capture_for(&mut self, field: LivePropertyField, view: &View) {
        match field {
            LivePropertyField::Padding => {
                self.padding
                    .get_or_insert_with(|| view.style.padding_resolved());
            }
            LivePropertyField::Margin => {
                self.margin.get_or_insert_with(|| view.style.margin_px());
            }
            LivePropertyField::Gap => {
                self.gap.get_or_insert_with(|| view.style.gap_resolved());
            }
            LivePropertyField::Width => {
                self.width.get_or_insert(view.style.width);
            }
            LivePropertyField::Height => {
                self.height.get_or_insert(view.style.height);
            }
            LivePropertyField::MinWidth => {
                self.min_width.get_or_insert(view.style.min_width);
            }
            LivePropertyField::MinHeight => {
                self.min_height.get_or_insert(view.style.min_height);
            }
            LivePropertyField::MaxWidth => {
                self.max_width.get_or_insert(view.style.max_width);
            }
            LivePropertyField::MaxHeight => {
                self.max_height.get_or_insert(view.style.max_height);
            }
            LivePropertyField::FlexDirection => {
                self.flex_direction.get_or_insert(view.style.flex_direction);
            }
            LivePropertyField::JustifyContent => {
                self.justify_content
                    .get_or_insert(view.style.justify_content);
            }
            LivePropertyField::AlignItems => {
                self.align_items.get_or_insert(view.style.align_items);
            }
            LivePropertyField::FlexGrow => {
                self.flex_grow.get_or_insert(view.style.flex_grow);
            }
            LivePropertyField::FlexShrink => {
                self.flex_shrink.get_or_insert(view.style.flex_shrink);
            }
            LivePropertyField::Background => {
                self.background.get_or_insert(view.style.background);
            }
            LivePropertyField::BorderWidth | LivePropertyField::BorderColor => {
                self.border_edges
                    .get_or_insert_with(|| view.style.border_edges());
            }
            LivePropertyField::CornerRadius => {
                self.corner_radii
                    .get_or_insert_with(|| view.style.corner_radii_resolved());
            }
            LivePropertyField::Opacity => {
                self.opacity.get_or_insert(view.style.opacity);
            }
            LivePropertyField::Text => {
                if let Some(tc) = view.text_content.as_deref() {
                    self.text.get_or_insert_with(|| tc.text.clone());
                }
            }
            LivePropertyField::FontSize => {
                if let Some(tc) = view.text_content.as_deref() {
                    self.font_size.get_or_insert(tc.font_size);
                }
            }
            LivePropertyField::TextColor => {
                self.style_text_color.get_or_insert(view.style.text_color);
                if let Some(tc) = view.text_content.as_deref() {
                    self.tc_color.get_or_insert(tc.color);
                }
            }
        }
    }

    fn restore_onto(&self, view: &mut View) {
        if let Some(padding) = self.padding {
            view.style.set_padding_resolved(padding);
        }
        if let Some(margin) = self.margin {
            view.style.set_margin_px(margin);
        }
        if let Some(gap) = self.gap {
            view.style.set_gap_resolved(gap);
        }
        if let Some(width) = self.width {
            view.style.width = width;
        }
        if let Some(height) = self.height {
            view.style.height = height;
        }
        if let Some(min_width) = self.min_width {
            view.style.min_width = min_width;
        }
        if let Some(min_height) = self.min_height {
            view.style.min_height = min_height;
        }
        if let Some(max_width) = self.max_width {
            view.style.max_width = max_width;
        }
        if let Some(max_height) = self.max_height {
            view.style.max_height = max_height;
        }
        if let Some(flex_direction) = self.flex_direction {
            view.style.flex_direction = flex_direction;
        }
        if let Some(justify_content) = self.justify_content {
            view.style.justify_content = justify_content;
        }
        if let Some(align_items) = self.align_items {
            view.style.align_items = align_items;
        }
        if let Some(flex_grow) = self.flex_grow {
            view.style.flex_grow = flex_grow;
        }
        if let Some(flex_shrink) = self.flex_shrink {
            view.style.flex_shrink = flex_shrink;
        }
        if let Some(background) = self.background {
            view.style.background = background;
        }
        if let Some(border_edges) = self.border_edges {
            view.style.set_border_edges(border_edges);
        }
        if let Some(corner_radii) = self.corner_radii {
            view.style.set_corner_radii_resolved(corner_radii);
        }
        if let Some(opacity) = self.opacity {
            view.style.opacity = opacity;
        }
        if let Some(ref text) = self.text
            && let Some(tc) = view.text_content.as_deref_mut()
        {
            tc.text.clone_from(text);
        }
        if let Some(font_size) = self.font_size
            && let Some(tc) = view.text_content.as_deref_mut()
        {
            tc.font_size = font_size;
        }
        if let Some(style_tc) = self.style_text_color {
            view.style.text_color = style_tc;
        }
        if let Some(tc_color) = self.tc_color
            && let Some(tc) = view.text_content.as_deref_mut()
        {
            tc.color = tc_color;
        }
    }
}

/// Active live overrides and saved originals for a single view key.
#[derive(Debug, Default, Clone)]
pub(super) struct LiveOverrideEntry {
    /// Deterministic order guarantees `BorderWidth` applies before `BorderColor`.
    overrides: BTreeMap<LivePropertyField, LiveProperty>,
    originals: SavedOriginals,
}

/// Keyed table of active live-editing overrides owned by [`ViewTree`].
#[derive(Debug, Default)]
pub(super) struct LiveOverrideMap {
    entries: HashMap<Cow<'static, str>, LiveOverrideEntry>,
}

impl LiveOverrideMap {
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn total_override_count(&self) -> usize {
        self.entries.values().map(|e| e.overrides.len()).sum()
    }

    pub(super) fn overridden_fields(&self, key: &str) -> Vec<LivePropertyField> {
        self.entries
            .get(key)
            .map(|e| e.overrides.keys().copied().collect())
            .unwrap_or_default()
    }

    pub(super) fn reapply_subtree(&mut self, view: &mut View) {
        if self.entries.is_empty() {
            return;
        }
        if let Some(ref key) = view.key
            && let Some(entry) = self.entries.get_mut(key.as_ref())
        {
            // Refresh originals from the freshly built base view so a later
            // reset restores the current base rather than a stale prior frame.
            entry.originals.clear();
            for (&field, prop) in &entry.overrides {
                entry.originals.capture_for(field, view);
                apply_sanitized_property(view, prop);
            }
        }
        for child in &mut view.children {
            self.reapply_subtree(child);
        }
    }
}

fn sanitize_dimension(dim: Dimension) -> Option<Dimension> {
    match dim {
        Dimension::Auto => Some(Dimension::Auto),
        Dimension::Px(v) if v.is_finite() => Some(Dimension::Px(v.max(0.0))),
        Dimension::Percent(v) if v.is_finite() => Some(Dimension::Percent(v.max(0.0))),
        Dimension::Px(_) | Dimension::Percent(_) => None,
    }
}

fn sanitize_color(rgba: [f32; 4]) -> Option<[f32; 4]> {
    if rgba.iter().all(|c| c.is_finite()) {
        Some([
            rgba[0].clamp(0.0, 1.0),
            rgba[1].clamp(0.0, 1.0),
            rgba[2].clamp(0.0, 1.0),
            rgba[3].clamp(0.0, 1.0),
        ])
    } else {
        None
    }
}

fn sanitize_non_neg_4(vals: [f32; 4]) -> Option<[f32; 4]> {
    if vals.iter().all(|v| v.is_finite()) {
        Some([
            vals[0].max(0.0),
            vals[1].max(0.0),
            vals[2].max(0.0),
            vals[3].max(0.0),
        ])
    } else {
        None
    }
}

fn sanitize_finite_4(vals: [f32; 4]) -> Option<[f32; 4]> {
    vals.iter().all(|v| v.is_finite()).then_some(vals)
}

/// Validates and clamps untrusted wire inputs so `NaN`/`Inf` or out-of-range
/// values can never poison Taffy layout or GPU buffers.
fn sanitize_property(prop: LiveProperty) -> Option<LiveProperty> {
    match prop {
        LiveProperty::Padding(v) => Some(LiveProperty::Padding(sanitize_non_neg_4(v)?)),
        LiveProperty::Margin(v) => Some(LiveProperty::Margin(sanitize_finite_4(v)?)),
        LiveProperty::Gap(v) if v.is_finite() => Some(LiveProperty::Gap(v.max(0.0))),
        LiveProperty::Width(d) => Some(LiveProperty::Width(sanitize_dimension(d)?)),
        LiveProperty::Height(d) => Some(LiveProperty::Height(sanitize_dimension(d)?)),
        LiveProperty::MinWidth(d) => Some(LiveProperty::MinWidth(sanitize_dimension(d)?)),
        LiveProperty::MinHeight(d) => Some(LiveProperty::MinHeight(sanitize_dimension(d)?)),
        LiveProperty::MaxWidth(d) => Some(LiveProperty::MaxWidth(sanitize_dimension(d)?)),
        LiveProperty::MaxHeight(d) => Some(LiveProperty::MaxHeight(sanitize_dimension(d)?)),
        LiveProperty::FlexDirection(d) => Some(LiveProperty::FlexDirection(d)),
        LiveProperty::JustifyContent(j) => Some(LiveProperty::JustifyContent(j)),
        LiveProperty::AlignItems(a) => Some(LiveProperty::AlignItems(a)),
        LiveProperty::FlexGrow(v) if v.is_finite() => Some(LiveProperty::FlexGrow(v.max(0.0))),
        LiveProperty::FlexShrink(v) if v.is_finite() => Some(LiveProperty::FlexShrink(v.max(0.0))),
        LiveProperty::Background(c) => Some(LiveProperty::Background(sanitize_color(c)?)),
        LiveProperty::BorderWidth(v) if v.is_finite() => {
            Some(LiveProperty::BorderWidth(v.max(0.0)))
        }
        LiveProperty::BorderColor(c) => Some(LiveProperty::BorderColor(sanitize_color(c)?)),
        LiveProperty::CornerRadius(v) => Some(LiveProperty::CornerRadius(sanitize_non_neg_4(v)?)),
        LiveProperty::Opacity(v) if v.is_finite() => Some(LiveProperty::Opacity(v.clamp(0.0, 1.0))),
        LiveProperty::Text(s) => Some(LiveProperty::Text(s)),
        LiveProperty::FontSize(v) if v.is_finite() && v > 0.0 => Some(LiveProperty::FontSize(v)),
        LiveProperty::TextColor(c) => Some(LiveProperty::TextColor(sanitize_color(c)?)),
        LiveProperty::Gap(_)
        | LiveProperty::FlexGrow(_)
        | LiveProperty::FlexShrink(_)
        | LiveProperty::BorderWidth(_)
        | LiveProperty::Opacity(_)
        | LiveProperty::FontSize(_) => None,
    }
}

fn srgba_to_color(c: [f32; 4]) -> Color {
    Color::srgba(c[0], c[1], c[2], c[3])
}

fn representative_border(edges: [Option<(f32, Color)>; 4]) -> (f32, [f32; 4]) {
    for edge in edges.into_iter().flatten() {
        if edge.0 > 0.0 {
            return (edge.0, edge.1.to_srgba());
        }
    }
    if let Some(edge) = edges.into_iter().flatten().next() {
        return (edge.0.max(0.0), edge.1.to_srgba());
    }
    (0.0, [0.0, 0.0, 0.0, 0.0])
}

/// Applies an already-sanitized property onto `view`. Returns `false` if the
/// property does not apply to this view (e.g. `Text` / `FontSize` on a view
/// with no `TextContent`).
fn apply_sanitized_property(view: &mut View, prop: &LiveProperty) -> bool {
    match prop {
        LiveProperty::Padding(px) => view.style.set_padding_px(*px),
        LiveProperty::Margin(px) => view.style.set_margin_px(*px),
        LiveProperty::Gap(px) => view.style.set_gap_px(*px),
        LiveProperty::Width(d) => view.style.width = *d,
        LiveProperty::Height(d) => view.style.height = *d,
        LiveProperty::MinWidth(d) => view.style.min_width = *d,
        LiveProperty::MinHeight(d) => view.style.min_height = *d,
        LiveProperty::MaxWidth(d) => view.style.max_width = *d,
        LiveProperty::MaxHeight(d) => view.style.max_height = *d,
        LiveProperty::FlexDirection(d) => view.style.flex_direction = *d,
        LiveProperty::JustifyContent(j) => view.style.justify_content = *j,
        LiveProperty::AlignItems(a) => view.style.align_items = *a,
        LiveProperty::FlexGrow(v) => view.style.flex_grow = *v,
        LiveProperty::FlexShrink(v) => view.style.flex_shrink = *v,
        LiveProperty::Background(c) => view.style.background = srgba_to_color(*c),
        LiveProperty::BorderWidth(w) => {
            if *w <= 0.0 {
                view.style.set_border_edges([None; 4]);
            } else {
                let edges = view.style.border_edges();
                let color = edges
                    .into_iter()
                    .flatten()
                    .next()
                    .map_or(Color::WHITE, |(_, c)| c);
                view.style.set_border_edges([Some((*w, color)); 4]);
            }
        }
        LiveProperty::BorderColor(c) => {
            let color = srgba_to_color(*c);
            let mut edges = view.style.border_edges();
            let mut any_declared = false;
            for (w, existing_color) in edges.iter_mut().flatten() {
                *existing_color = color;
                any_declared = *w > 0.0 || any_declared;
            }
            if !any_declared {
                // Setting a border color on a borderless view makes it visible
                // with a default 1px uniform stroke.
                edges = [Some((1.0, color)); 4];
            }
            view.style.set_border_edges(edges);
        }
        LiveProperty::CornerRadius(px) => view.style.set_corner_radii_px(*px),
        LiveProperty::Opacity(v) => view.style.opacity = *v,
        LiveProperty::Text(text) => {
            let Some(tc) = view.text_content.as_deref_mut() else {
                return false;
            };
            tc.text.clone_from(text);
        }
        LiveProperty::FontSize(size) => {
            let Some(tc) = view.text_content.as_deref_mut() else {
                return false;
            };
            tc.font_size = *size;
        }
        LiveProperty::TextColor(c) => {
            let color = srgba_to_color(*c);
            view.style.text_color = Some(color);
            if let Some(tc) = view.text_content.as_deref_mut() {
                tc.color = Some(color);
            }
        }
    }
    true
}

fn key_stability_of(key: Option<&str>) -> KeyStability {
    match key {
        Some(k) if !k.starts_with("__") => KeyStability::Explicit,
        _ => KeyStability::Positional,
    }
}

fn build_style_snapshot(
    view: &View,
    overridden_fields: Vec<LivePropertyField>,
    total_override_count: usize,
) -> LiveStyleSnapshot {
    let (border_width, border_color) = representative_border(view.style.border_edges());
    let text_color = view
        .text_content
        .as_deref()
        .and_then(|tc| tc.color)
        .or(view.style.text_color)
        .map(Color::to_srgba);

    LiveStyleSnapshot {
        id: view.id().0,
        key_stability: key_stability_of(view.key.as_deref()),
        padding: view.style.padding_px(),
        margin: view.style.margin_px(),
        gap: view.style.gap_px(),
        width: view.style.width,
        height: view.style.height,
        min_width: view.style.min_width,
        min_height: view.style.min_height,
        max_width: view.style.max_width,
        max_height: view.style.max_height,
        flex_direction: view.style.flex_direction,
        justify_content: view.style.justify_content,
        align_items: view.style.align_items,
        flex_grow: view.style.flex_grow,
        flex_shrink: view.style.flex_shrink,
        background: view.style.background.to_srgba(),
        border_width,
        border_color,
        corner_radius: view.style.corner_radii_px(),
        opacity: view.style.opacity,
        text: view.text_content.as_deref().map(|tc| tc.text.clone()),
        font_size: view.text_content.as_deref().map(|tc| tc.font_size),
        text_color,
        overridden_fields,
        total_override_count,
    }
}

impl ViewTree {
    /// Re-applies active live overrides onto `self.root` after keys are
    /// assigned. Zero-cost when no live overrides are active.
    pub(super) fn reapply_live_overrides(&mut self) {
        if self.live_overrides.is_empty() {
            return;
        }
        self.live_overrides.reapply_subtree(&mut self.root);
    }

    /// Re-applies active live overrides onto a freshly keyed replacement
    /// subtree during [`patch_subtree`](Self::patch_subtree).
    pub(super) fn reapply_live_overrides_in_subtree(&mut self, subtree: &mut View) {
        if self.live_overrides.is_empty() {
            return;
        }
        self.live_overrides.reapply_subtree(subtree);
    }

    fn mark_live_override_dirty(&mut self) {
        self.layout_styles_stale = true;
        self.rebuild_counter += 1;
        self.content_changed_after_rebuild = true;
    }

    /// Returns the total number of active live property overrides across this
    /// tree and all mounted overlay trees.
    #[must_use]
    pub fn live_override_count(&self) -> usize {
        let mut total = self.live_overrides.total_override_count();
        for layer in &self.overlays {
            total += layer.tree.live_override_count();
        }
        total
    }

    /// Returns the authored editable style and active override state for
    /// `view_id` (searching both the main tree and mounted overlays).
    #[must_use]
    pub fn live_style_snapshot(&self, view_id: ViewId) -> Option<LiveStyleSnapshot> {
        let total = self.live_override_count();
        self.live_style_snapshot_with_total(view_id, total)
    }

    fn live_style_snapshot_with_total(
        &self,
        view_id: ViewId,
        total_override_count: usize,
    ) -> Option<LiveStyleSnapshot> {
        if let Some(view) = view_at_in(&self.root, &self.view_paths, view_id) {
            let overridden = view
                .key
                .as_deref()
                .map(|k| self.live_overrides.overridden_fields(k))
                .unwrap_or_default();
            return Some(build_style_snapshot(view, overridden, total_override_count));
        }
        for layer in &self.overlays {
            if let Some(snap) = layer
                .tree
                .live_style_snapshot_with_total(view_id, total_override_count)
            {
                return Some(snap);
            }
        }
        None
    }

    /// Applies a typed live property override to `view_id` (searching both the
    /// main tree and mounted overlays).
    ///
    /// The override applies immediately in place, marks layout and scene caches
    /// dirty for the next frame, and persists by stable key across reactive
    /// `set_root` / `patch_subtree` rebuilds until cleared.
    ///
    /// Returns `true` if the property was valid and applied.
    pub fn set_live_property(&mut self, view_id: ViewId, property: LiveProperty) -> bool {
        let Some(sanitized) = sanitize_property(property) else {
            return false;
        };
        if self.set_live_property_local(view_id, sanitized.clone()) {
            return true;
        }
        for layer in &mut self.overlays {
            if layer.tree.set_live_property(view_id, sanitized.clone()) {
                self.content_changed_after_rebuild = true;
                return true;
            }
        }
        false
    }

    fn set_live_property_local(&mut self, view_id: ViewId, property: LiveProperty) -> bool {
        let Some(view) = view_at_mut_in(&mut self.root, &self.view_paths, view_id) else {
            return false;
        };
        let Some(key) = view.key.clone() else {
            return false;
        };

        // Reject text-leaf-only patches cleanly before mutating or recording.
        if matches!(property, LiveProperty::Text(_) | LiveProperty::FontSize(_))
            && view.text_content.is_none()
        {
            return false;
        }

        let field = property.field();
        let entry = self.live_overrides.entries.entry(key).or_default();
        // Restore originals first if this property interacts with another
        // override on the same underlying storage (e.g. BorderWidth / BorderColor),
        // then replay in deterministic order so behavior matches rebuilds.
        if matches!(
            field,
            LivePropertyField::BorderWidth | LivePropertyField::BorderColor
        ) {
            entry.originals.restore_onto(view);
            view.resolve_design_tokens(&self.design_tokens);
            entry.overrides.insert(field, property);
            entry.originals.clear();
            for (&f, prop) in &entry.overrides {
                entry.originals.capture_for(f, view);
                apply_sanitized_property(view, prop);
            }
        } else {
            entry.originals.capture_for(field, view);
            apply_sanitized_property(view, &property);
            entry.overrides.insert(field, property);
        }

        self.mark_live_override_dirty();
        true
    }

    /// Clears a single live property override on `view_id`, restoring its
    /// underlying base value immediately.
    ///
    /// Returns `true` if an active override was removed.
    pub fn clear_live_property(&mut self, view_id: ViewId, field: LivePropertyField) -> bool {
        if self.clear_live_property_local(view_id, field) {
            return true;
        }
        for layer in &mut self.overlays {
            if layer.tree.clear_live_property(view_id, field) {
                self.content_changed_after_rebuild = true;
                return true;
            }
        }
        false
    }

    fn clear_live_property_local(&mut self, view_id: ViewId, field: LivePropertyField) -> bool {
        let Some(view) = view_at_mut_in(&mut self.root, &self.view_paths, view_id) else {
            return false;
        };
        let Some(key) = view.key.clone() else {
            return false;
        };
        let Some(entry) = self.live_overrides.entries.get_mut(key.as_ref()) else {
            return false;
        };
        if !entry.overrides.contains_key(&field) {
            return false;
        }

        // Restore all base values, drop the target field, and replay remaining overrides.
        entry.originals.restore_onto(view);
        view.resolve_design_tokens(&self.design_tokens);
        entry.overrides.remove(&field);
        if entry.overrides.is_empty() {
            self.live_overrides.entries.remove(key.as_ref());
        } else {
            entry.originals.clear();
            for (&f, prop) in &entry.overrides {
                entry.originals.capture_for(f, view);
                apply_sanitized_property(view, prop);
            }
        }

        self.mark_live_override_dirty();
        true
    }

    /// Clears every active live property override across this tree and all
    /// mounted overlays, restoring all affected views to their base values.
    ///
    /// Returns `true` if at least one override was cleared.
    pub fn clear_all_live_properties(&mut self) -> bool {
        let mut cleared = false;
        if !self.live_overrides.is_empty() {
            let drained = std::mem::take(&mut self.live_overrides.entries);
            for (key, entry) in drained {
                if let Some(&view_id) = self.key_to_id.get(key.as_ref())
                    && let Some(view) = view_at_mut_in(&mut self.root, &self.view_paths, view_id)
                {
                    entry.originals.restore_onto(view);
                    view.resolve_design_tokens(&self.design_tokens);
                }
            }
            self.mark_live_override_dirty();
            cleared = true;
        }
        for layer in &mut self.overlays {
            if layer.tree.clear_all_live_properties() {
                cleared = true;
                self.content_changed_after_rebuild = true;
            }
        }
        cleared
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::{Density, DesignTokens, Radius, Space};
    use crate::api::{Color, Style, View};
    use crate::layout::OverlayLayer;

    fn id_of(tree: &ViewTree, key: &str) -> ViewId {
        *tree.key_to_id.get(key).expect("key present")
    }

    fn sample_tree() -> ViewTree {
        let label = View::new()
            .key("title")
            .text("Hello")
            .font_size(14.0)
            .text_color(Color::srgba(0.1, 0.2, 0.3, 1.0));

        let card = View::new()
            .key("card")
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .padding(Space::Md)
                    .margin(4.0)
                    .gap(Space::Sm)
                    .background(Color::srgba(0.2, 0.3, 0.4, 1.0))
                    .border_bottom(1.0, Color::srgba(0.5, 0.5, 0.5, 1.0))
                    .corner_radius(Radius::Md)
                    .opacity(0.9),
            )
            .child(label);

        let unkeyed = View::new().style(Style::new().width(50.0).height(50.0));

        let root = View::new()
            .style(Style::new().width(800.0).height(600.0).column())
            .children(vec![card, unkeyed]);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(800.0, 600.0).expect("layout");
        tree
    }

    #[test]
    fn style_snapshot_reads_authored_values_and_key_stability() {
        let tree = sample_tree();
        let card_id = id_of(&tree, "card");
        let title_id = id_of(&tree, "title");
        let unkeyed_id = tree.root().child_views()[1].id();

        let card = tree.live_style_snapshot(card_id).expect("card snap");
        assert_eq!(card.key_stability, KeyStability::Explicit);
        assert_eq!(card.width, Dimension::Px(200.0));
        assert_eq!(card.height, Dimension::Px(100.0));
        assert_eq!(card.margin, [4.0; 4]);
        assert!((card.border_width - 1.0).abs() < 1e-4);
        assert!((card.opacity - 0.9).abs() < 1e-4);
        assert!(card.text.is_none());
        assert!(card.overridden_fields.is_empty());

        let title = tree.live_style_snapshot(title_id).expect("title snap");
        assert_eq!(title.text.as_deref(), Some("Hello"));
        assert_eq!(title.font_size, Some(14.0));
        assert!(title.text_color.is_some());

        let unkeyed = tree.live_style_snapshot(unkeyed_id).expect("unkeyed snap");
        assert_eq!(unkeyed.key_stability, KeyStability::Positional);
    }

    #[test]
    fn immediate_edit_updates_layout_and_clears_back_to_original_token() {
        let mut tree = sample_tree();
        let card_id = id_of(&tree, "card");

        let before = tree.get_bounds(card_id).unwrap();
        assert!((before.width - 200.0).abs() < 0.5);

        assert!(tree.set_live_property(card_id, LiveProperty::Width(Dimension::Px(320.0))));
        assert!(tree.set_live_property(card_id, LiveProperty::Padding([20.0, 20.0, 20.0, 20.0])));
        assert_eq!(tree.live_override_count(), 2);

        tree.compute_layout(800.0, 600.0).unwrap();
        let after = tree.get_bounds(card_id).unwrap();
        assert!((after.width - 320.0).abs() < 0.5);
        assert_eq!(tree.get_computed_padding(card_id).unwrap(), [20.0; 4]);

        let snap = tree.live_style_snapshot(card_id).unwrap();
        assert_eq!(
            snap.overridden_fields,
            vec![LivePropertyField::Padding, LivePropertyField::Width]
        );
        assert_eq!(snap.total_override_count, 2);

        // Clear Padding and verify original Space::Md token was restored, not
        // frozen at an older px value, by changing DesignTokens afterwards.
        assert!(tree.clear_live_property(card_id, LivePropertyField::Padding));
        assert_eq!(tree.live_override_count(), 1);
        let compact = DesignTokens {
            density: Density {
                scale: 0.5,
                ..Density::default()
            },
            ..DesignTokens::default()
        };
        tree.set_design_tokens(compact);
        tree.compute_layout(800.0, 600.0).unwrap();
        assert_eq!(
            tree.get_computed_padding(card_id).unwrap(),
            [compact.space(Space::Md); 4]
        );

        // Width override still active until cleared.
        assert!((tree.get_bounds(card_id).unwrap().width - 320.0).abs() < 0.5);
        assert!(tree.clear_all_live_properties());
        assert_eq!(tree.live_override_count(), 0);
        tree.compute_layout(800.0, 600.0).unwrap();
        assert!((tree.get_bounds(card_id).unwrap().width - 200.0).abs() < 0.5);
    }

    #[test]
    fn overrides_persist_across_set_root_and_refresh_base_originals() {
        let mut tree = sample_tree();
        let card_id = id_of(&tree, "card");
        let unkeyed_id = tree.root().child_views()[1].id();

        assert!(tree.set_live_property(card_id, LiveProperty::Width(Dimension::Px(400.0))));
        assert!(tree.set_live_property(unkeyed_id, LiveProperty::Opacity(0.25)));

        // Rebuild with a brand-new base width (260.0) on "card".
        let rebuilt_root = View::new()
            .style(Style::new().width(800.0).height(600.0).column())
            .children(vec![
                View::new()
                    .key("card")
                    .style(Style::new().width(260.0).height(100.0)),
                View::new().style(Style::new().width(50.0).height(50.0)),
            ]);
        tree.set_root(rebuilt_root).unwrap();
        tree.compute_layout(800.0, 600.0).unwrap();

        let new_card_id = id_of(&tree, "card");
        let new_unkeyed_id = tree.root().child_views()[1].id();
        assert_ne!(new_card_id, card_id);

        // Both explicit-key and positional overrides survived ViewId churn.
        assert!((tree.get_bounds(new_card_id).unwrap().width - 400.0).abs() < 0.5);
        assert!((tree.live_style_snapshot(new_unkeyed_id).unwrap().opacity - 0.25).abs() < 1e-4);

        // Clearing card's width restores the *new* base width (260.0), not old 200.0.
        assert!(tree.clear_live_property(new_card_id, LivePropertyField::Width));
        tree.compute_layout(800.0, 600.0).unwrap();
        assert!((tree.get_bounds(new_card_id).unwrap().width - 260.0).abs() < 0.5);
    }

    #[test]
    fn overrides_persist_across_patch_subtree() {
        let mut tree = sample_tree();
        let title_id = id_of(&tree, "title");
        assert!(tree.set_live_property(title_id, LiveProperty::Text("Patched".into())));

        let replacement_card = View::new()
            .key("card")
            .style(Style::new().width(200.0).height(100.0))
            .child(
                View::new()
                    .key("title")
                    .text("Fresh from app")
                    .font_size(14.0),
            );
        tree.patch_subtree("card", replacement_card).unwrap();

        let new_title_id = id_of(&tree, "title");
        assert_eq!(
            tree.live_style_snapshot(new_title_id)
                .unwrap()
                .text
                .as_deref(),
            Some("Patched")
        );

        // Clearing restores "Fresh from app" from the patched subtree.
        assert!(tree.clear_live_property(new_title_id, LivePropertyField::Text));
        assert_eq!(
            tree.live_style_snapshot(new_title_id)
                .unwrap()
                .text
                .as_deref(),
            Some("Fresh from app")
        );
    }

    #[test]
    fn border_width_and_color_compose_and_restore_per_edge_base() {
        let mut tree = sample_tree();
        let card_id = id_of(&tree, "card");

        assert!(tree.set_live_property(card_id, LiveProperty::BorderWidth(3.0)));
        assert!(tree.set_live_property(card_id, LiveProperty::BorderColor([1.0, 0.0, 0.0, 1.0])));
        let edges = tree.view_at(card_id).unwrap().style.border_edges();
        assert!(
            edges
                .iter()
                .all(|e| matches!(e, Some((w, _)) if (*w - 3.0).abs() < 1e-4))
        );

        // Clearing only BorderWidth restores original bottom-only border, then
        // re-applies BorderColor onto that bottom edge.
        assert!(tree.clear_live_property(card_id, LivePropertyField::BorderWidth));
        let edges = tree.view_at(card_id).unwrap().style.border_edges();
        assert!(edges[0].is_none());
        assert!(edges[1].is_none());
        assert!(
            matches!(edges[2], Some((w, c)) if (w - 1.0).abs() < 1e-4 && c.to_srgba()[0] > 0.99)
        );
        assert!(edges[3].is_none());

        // Clearing BorderColor too restores the exact original gray bottom border.
        assert!(tree.clear_live_property(card_id, LivePropertyField::BorderColor));
        let edges = tree.view_at(card_id).unwrap().style.border_edges();
        assert!(
            matches!(edges[2], Some((w, c)) if (w - 1.0).abs() < 1e-4 && (c.to_srgba()[0] - 0.5).abs() < 0.02)
        );
    }

    #[test]
    fn overlay_views_support_snapshot_edit_and_clear_all() {
        let mut tree = sample_tree();
        let modal = View::new()
            .key("modal-box")
            .style(Style::new().width(120.0).height(80.0).opacity(1.0));
        let modal_id = modal.id();
        let mut modal_tree = ViewTree::new(modal).unwrap();
        modal_tree.compute_layout(800.0, 600.0).unwrap();
        tree.set_overlay(OverlayLayer::new("modal", modal_tree));

        assert!(tree.live_style_snapshot(modal_id).is_some());
        assert!(tree.set_live_property(modal_id, LiveProperty::Opacity(0.4)));
        assert_eq!(tree.live_override_count(), 1);
        assert!((tree.live_style_snapshot(modal_id).unwrap().opacity - 0.4).abs() < 1e-4);

        assert!(tree.clear_all_live_properties());
        assert_eq!(tree.live_override_count(), 0);
        assert!((tree.live_style_snapshot(modal_id).unwrap().opacity - 1.0).abs() < 1e-4);
    }

    #[test]
    fn rejects_non_finite_and_inapplicable_text_patches() {
        let mut tree = sample_tree();
        let card_id = id_of(&tree, "card");

        assert!(!tree.set_live_property(card_id, LiveProperty::Opacity(f32::NAN)));
        assert!(!tree.set_live_property(card_id, LiveProperty::Gap(f32::INFINITY)));
        assert!(!tree.set_live_property(card_id, LiveProperty::Width(Dimension::Px(f32::NAN))));
        assert!(!tree.set_live_property(card_id, LiveProperty::Text("nope".into())));
        assert!(!tree.set_live_property(card_id, LiveProperty::FontSize(20.0)));
        let title_id = id_of(&tree, "title");
        assert!(!tree.set_live_property(title_id, LiveProperty::FontSize(0.0)));
        assert!(!tree.set_live_property(title_id, LiveProperty::FontSize(-4.0)));
        assert_eq!(tree.live_override_count(), 0);
    }
}
