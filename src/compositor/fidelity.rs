//! What a frame drew less of than its scene asked for.
//!
//! A frame *drops* when something the scene asked for is absent: an element,
//! a glyph, a morph fragment, or an effect on content that is drawn (a
//! backdrop blur, a filter). It *degrades* when everything is present but
//! approximated, such as a blur clamped to the deepest chain the pipeline
//! has. Every place the engine does either counts it in a [`FidelityReport`].
//!
//! The report accumulates until the frame's owner takes it: some drops
//! happen before the compositor's render call (transformed trees, the scene
//! walk, image decodes), and the compositor has several render entry points.
//! A window keeps the report for inspection and logs when a kind starts; a
//! headless frame that dropped content is an error unless the caller allowed
//! that kind.

use std::fmt;

/// Something a scene asked for that a frame did not draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Dropped {
    /// A transformed tree's screen transition, shared-element morphs and
    /// overlays. Retained for `0.1.x` compatibility; transformed trees now
    /// render their transitions and overlays above the transformed image.
    TransformedTreeOverlays,
    /// Text instances cut off at the end of the text instance buffer.
    TextInstance,
    /// Glyphs with no room in a full glyph atlas.
    Glyph,
    /// Backdrop regions composited without their blur.
    BackdropBlur,
    /// Backdrop regions in a frame with feedback enabled. Retained for `0.2.x`
    /// compatibility; feedback frames now capture and blur backdrop regions
    /// directly over the live feedback buffer.
    FeedbackBackdrop,
    /// Backdrops that quads ask for, by their material or their flag, in a
    /// render call with no backdrop pass: `render_to_view`, or `render` and
    /// `render_instances` given no backdrop regions. Each quad draws its own
    /// fill, without the blur and the composite over it.
    SimplePathBackdrop,
    /// A filtered element inside a filtered ancestor: it renders as its own
    /// layer, which the ancestor's filter never reaches.
    NestedFilter,
    /// A filtered element in a tree drawn flat, which applies no filters:
    /// the clipped verbs draw it filtered.
    FlatPathFilter,
    /// Vibrant text inside a filter layer, drawn without the filter.
    VibrantTextFilter,
    /// Text on the clipped path routed to an overlay phase the frame does not
    /// have. Retained for `0.1.x` compatibility; overlay text now carries its
    /// overlay phase tag and creates its own phase even without quad groups.
    OverlayText,
    /// An image whose decode or rasterization failed; its view renders
    /// without it.
    Image,
    /// Text that reached rendering in a build without the `text` feature.
    TextFeature,
    /// Content that shows but is longer than the largest texture the device
    /// holds: a transition screen shrunk so far that what shows of it is past
    /// the device's texture side. The middle of what shows is drawn.
    OverDeviceLimit,
    /// A quad whose appearance or polygon has no row in its GPU table, the
    /// table being as long as the device binds (a million appearances, half
    /// a million polygons in the 128 MiB lumina asks for): it is not drawn.
    /// Or a text whose appearance has no row in the glyph style table, as
    /// long as the device binds (1.3 million): its outlined or
    /// distance-field glyphs draw in the table's first appearance.
    TableFull,
}

impl Dropped {
    /// Every kind, in the order reports list them.
    pub const ALL: [Self; 14] = [
        Self::TransformedTreeOverlays,
        Self::TextInstance,
        Self::Glyph,
        Self::BackdropBlur,
        Self::FeedbackBackdrop,
        Self::SimplePathBackdrop,
        Self::NestedFilter,
        Self::FlatPathFilter,
        Self::VibrantTextFilter,
        Self::OverlayText,
        Self::Image,
        Self::TextFeature,
        Self::OverDeviceLimit,
        Self::TableFull,
    ];

    /// What one is, what several are, and why it was dropped.
    fn describe(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::TransformedTreeOverlays => (
                "transformed tree's overlays",
                "transformed trees' overlays",
                "a tree drawn as one image renders its content alone",
            ),
            Self::TextInstance => ("text instance", "text instances", "text buffer full"),
            Self::Glyph => ("glyph", "glyphs", "glyph atlas full"),
            Self::BackdropBlur => ("backdrop blur", "backdrop blurs", "over the blur budget"),
            Self::FeedbackBackdrop => (
                "backdrop region",
                "backdrop regions",
                "a feedback frame draws no backdrop",
            ),
            Self::SimplePathBackdrop => (
                "backdrop",
                "backdrops",
                "this render call has no backdrop pass",
            ),
            Self::NestedFilter => (
                "nested filter",
                "nested filters",
                "an ancestor's filter does not reach a filtered descendant",
            ),
            Self::FlatPathFilter => (
                "filter on the flat path",
                "filters on the flat path",
                "a flat frame applies no filters; draw the tree clipped",
            ),
            Self::VibrantTextFilter => (
                "vibrant text run",
                "vibrant text runs",
                "vibrant text is not filtered",
            ),
            Self::OverlayText => (
                "text run above the overlays",
                "text runs above the overlays",
                "its z is in an overlay band the frame does not have",
            ),
            Self::Image => ("image", "images", "decode failed"),
            Self::TextFeature => ("text run", "text runs", "built without the `text` feature"),
            Self::OverDeviceLimit => (
                "region past the device's texture side",
                "regions past the device's texture side",
                "what shows is longer than the largest texture the device holds",
            ),
            Self::TableFull => (
                "quad",
                "quads",
                "its row did not fit a GPU table as long as the device binds",
            ),
        }
    }
}

/// Something a frame drew, but approximately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Degraded {
    /// A backdrop blur whose σ is past the deepest DualFilter chain, drawn at
    /// that chain's σ.
    BlurReach,
    /// A transformed tree past the frame's image budget, or with a side past
    /// the device's longest texture, drawn primitive by primitive rather than
    /// as one image: its opacity applies to each
    /// primitive, so translucent content shows through itself, and its text
    /// rasterizes at the scaled size.
    TransformedTree,
    /// An image held at fewer pixels than its source or its box asks for,
    /// because the device's largest texture is shorter: drawn softer.
    Image,
    /// A frame rendered at fewer pixels than its window, because the window
    /// is longer than the device's largest texture: the surface presents it
    /// scaled up, softer.
    Resolution,
    /// A raster glyph larger than `text::MAX_RASTER_PX_PER_EM`, drawn from
    /// its raster at that size, stretched: in its own place and shape,
    /// softer. Scalable text is drawn from distance fields and has no such
    /// size.
    Glyph,
}

impl Degraded {
    /// Every kind, in the order reports list them.
    pub const ALL: [Self; 5] = [
        Self::BlurReach,
        Self::TransformedTree,
        Self::Image,
        Self::Resolution,
        Self::Glyph,
    ];

    fn describe(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::BlurReach => (
                "backdrop blur",
                "backdrop blurs",
                "clamped to the blur chain's reach",
            ),
            Self::TransformedTree => (
                "transformed tree",
                "transformed trees",
                "drawn primitive by primitive, past the frame's image budget or the device's texture side",
            ),
            Self::Image => (
                "image",
                "images",
                "held at the device's largest texture, short of its source or box",
            ),
            Self::Resolution => (
                "frame",
                "frames",
                "rendered smaller than its window, which is longer than the device's largest texture",
            ),
            Self::Glyph => (
                "glyph",
                "glyphs",
                "past the largest glyph raster, drawn from it stretched",
            ),
        }
    }
}

const DROPPED_KINDS: usize = Dropped::ALL.len();
const DEGRADED_KINDS: usize = Degraded::ALL.len();

/// What a frame could not draw as its scene asked: content or effects
/// dropped, and effects drawn approximately.
///
/// Read it from [`Compositor::take_fidelity_report`](crate::Compositor::take_fidelity_report),
/// [`Renderer::last_fidelity_report`](crate::Renderer::last_fidelity_report) or
/// [`HeadlessContext::last_fidelity_report`](crate::HeadlessContext::last_fidelity_report).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FidelityReport {
    dropped: [u32; DROPPED_KINDS],
    degraded: [u32; DEGRADED_KINDS],
}

impl FidelityReport {
    /// How many of `kind` the frame dropped.
    pub fn dropped(&self, kind: Dropped) -> u32 {
        self.dropped[kind as usize]
    }

    /// How many of `kind` the frame drew approximately.
    pub fn degraded(&self, kind: Degraded) -> u32 {
        self.degraded[kind as usize]
    }

    /// Whether nothing the scene asked for is missing. Degradations do not
    /// count: everything they approximate was drawn.
    pub fn is_complete(&self) -> bool {
        self.dropped.iter().all(|&count| count == 0)
    }

    /// The kinds the frame dropped, with their counts.
    pub fn dropped_kinds(&self) -> impl Iterator<Item = (Dropped, u32)> + '_ {
        Dropped::ALL
            .into_iter()
            .map(|kind| (kind, self.dropped(kind)))
            .filter(|&(_, count)| count > 0)
    }

    /// The kinds the frame drew approximately, with their counts.
    pub fn degraded_kinds(&self) -> impl Iterator<Item = (Degraded, u32)> + '_ {
        Degraded::ALL
            .into_iter()
            .map(|kind| (kind, self.degraded(kind)))
            .filter(|&(_, count)| count > 0)
    }

    pub(crate) fn note_dropped(&mut self, kind: Dropped, count: usize) {
        let slot = &mut self.dropped[kind as usize];
        *slot = slot.saturating_add(u32::try_from(count).unwrap_or(u32::MAX));
    }

    pub(crate) fn note_degraded(&mut self, kind: Degraded, count: usize) {
        let slot = &mut self.degraded[kind as usize];
        *slot = slot.saturating_add(u32::try_from(count).unwrap_or(u32::MAX));
    }

    /// Adds every count in `other` into `self` with saturating arithmetic.
    pub(crate) fn merge(&mut self, other: &Self) {
        for (dst, src) in self.dropped.iter_mut().zip(other.dropped) {
            *dst = dst.saturating_add(src);
        }
        for (dst, src) in self.degraded.iter_mut().zip(other.degraded) {
            *dst = dst.saturating_add(src);
        }
    }

    /// Per-kind difference `self - earlier` (clamped at zero), used to isolate
    /// what a single sub-pass or cached scroll container added to a frame's report.
    pub(crate) fn saturating_sub(&self, earlier: &Self) -> Self {
        let mut delta = Self::default();
        for ((dst, a), b) in delta
            .dropped
            .iter_mut()
            .zip(self.dropped)
            .zip(earlier.dropped)
        {
            *dst = a.saturating_sub(b);
        }
        for ((dst, a), b) in delta
            .degraded
            .iter_mut()
            .zip(self.degraded)
            .zip(earlier.degraded)
        {
            *dst = a.saturating_sub(b);
        }
        delta
    }

    /// The kinds present here and absent from `previous`: what started this
    /// frame, for logging once rather than every frame.
    pub(crate) fn started_since(&self, previous: &Self) -> Self {
        let mut started = Self::default();
        for kind in Dropped::ALL {
            if previous.dropped(kind) == 0 {
                started.dropped[kind as usize] = self.dropped(kind);
            }
        }
        for kind in Degraded::ALL {
            if previous.degraded(kind) == 0 {
                started.degraded[kind as usize] = self.degraded(kind);
            }
        }
        started
    }

    /// Whether the report holds nothing at all.
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// `3 glyphs (glyph atlas full); 1 backdrop blur approximated (…)`.
impl fmt::Display for FidelityReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        let mut item =
            |f: &mut fmt::Formatter<'_>, count: u32, words: (&str, &str, &str), verb: &str| {
                let separator = if first { "" } else { "; " };
                first = false;
                let (one, many, why) = words;
                let noun = if count == 1 { one } else { many };
                write!(f, "{separator}{count} {noun}{verb} ({why})")
            };
        for (kind, count) in self.dropped_kinds() {
            item(f, count, kind.describe(), "")?;
        }
        for (kind, count) in self.degraded_kinds() {
            item(f, count, kind.describe(), " approximated")?;
        }
        if first {
            f.write_str("nothing dropped or approximated")?;
        }
        Ok(())
    }
}

/// Warns about the kinds `report` holds that `previous` did not: once when a
/// drop starts, rather than every frame it lasts.
pub(crate) fn warn_on_start(report: &FidelityReport, previous: &FidelityReport) {
    let started = report.started_since(previous);
    if !started.is_empty() {
        tracing::warn!("the frame drew less than its scene asked for: {started}");
    }
}

/// Which drops a frame's owner accepts. By default none: a frame that
/// dropped anything fails the owner's check.
#[derive(Debug, Clone, Default)]
pub(crate) struct DropPolicy {
    allowed: [Option<&'static str>; DROPPED_KINDS],
    tolerate_all: bool,
}

impl DropPolicy {
    /// Accepts drops of `kind`; `reason` says why they are expected.
    pub(crate) fn allow(&mut self, kind: Dropped, reason: &'static str) {
        self.allowed[kind as usize] = Some(reason);
    }

    /// Accepts every drop: the owner presents whatever was drawn and reads
    /// the report itself.
    pub(crate) fn tolerate_all(&mut self) {
        self.tolerate_all = true;
    }

    /// `report`, as an error, when it dropped a kind this policy does not
    /// accept.
    pub(crate) fn check(&self, report: &FidelityReport) -> Result<(), FidelityReport> {
        if self.tolerate_all {
            return Ok(());
        }
        let unexpected = report
            .dropped_kinds()
            .any(|(kind, _)| self.allowed[kind as usize].is_none());
        if unexpected { Err(*report) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_is_listed_in_declaration_order() {
        // The counters index by discriminant, so `ALL` must match it.
        for (index, kind) in Dropped::ALL.into_iter().enumerate() {
            assert_eq!(kind as usize, index, "{kind:?}");
        }
        for (index, kind) in Degraded::ALL.into_iter().enumerate() {
            assert_eq!(kind as usize, index, "{kind:?}");
        }
    }

    #[test]
    fn counts_saturate_instead_of_wrapping() {
        let mut report = FidelityReport::default();
        report.note_dropped(Dropped::Glyph, usize::MAX);
        report.note_dropped(Dropped::Glyph, 1);
        assert_eq!(report.dropped(Dropped::Glyph), u32::MAX);
    }

    #[test]
    fn degradation_alone_leaves_the_frame_complete() {
        let mut report = FidelityReport::default();
        report.note_degraded(Degraded::BlurReach, 4);
        assert!(report.is_complete());
        assert!(!report.is_empty());
    }

    #[test]
    fn display_names_each_kind_once_with_its_cause() {
        let mut report = FidelityReport::default();
        assert_eq!(report.to_string(), "nothing dropped or approximated");
        report.note_dropped(Dropped::Glyph, 3);
        report.note_dropped(Dropped::TextInstance, 1);
        report.note_degraded(Degraded::TransformedTree, 1);
        report.note_degraded(Degraded::BlurReach, 2);
        assert_eq!(
            report.to_string(),
            "1 text instance (text buffer full); 3 glyphs (glyph atlas full); \
             2 backdrop blurs approximated (clamped to the blur chain's reach); \
             1 transformed tree approximated (drawn primitive by primitive, \
             past the frame's image budget or the device's texture side)"
        );
    }

    #[test]
    fn started_since_keeps_only_new_kinds() {
        let mut previous = FidelityReport::default();
        previous.note_dropped(Dropped::Glyph, 5);
        let mut current = FidelityReport::default();
        current.note_dropped(Dropped::Glyph, 6);
        current.note_dropped(Dropped::Image, 1);
        let started = current.started_since(&previous);
        assert_eq!(started.dropped(Dropped::Glyph), 0);
        assert_eq!(started.dropped(Dropped::Image), 1);
    }

    #[test]
    fn policy_fails_unallowed_drops_and_passes_the_rest() {
        let mut report = FidelityReport::default();
        report.note_degraded(Degraded::BlurReach, 1);
        let mut policy = DropPolicy::default();
        assert_eq!(policy.check(&report), Ok(()), "a degradation never fails");

        report.note_dropped(Dropped::BackdropBlur, 2);
        assert_eq!(policy.check(&report), Err(report));

        policy.allow(
            Dropped::BackdropBlur,
            "drives the region budget past its limit",
        );
        assert_eq!(policy.check(&report), Ok(()));

        report.note_dropped(Dropped::Glyph, 1);
        assert_eq!(
            policy.check(&report),
            Err(report),
            "one allowed kind hides no other"
        );

        policy.tolerate_all();
        assert_eq!(policy.check(&report), Ok(()));
    }

    #[test]
    fn merge_and_saturating_sub_preserve_every_kind() {
        let mut before = FidelityReport::default();
        before.note_dropped(Dropped::Glyph, 2);
        before.note_degraded(Degraded::Glyph, 3);

        let mut after = before;
        after.note_dropped(Dropped::Glyph, 4);
        after.note_dropped(Dropped::NestedFilter, 1);
        after.note_degraded(Degraded::Glyph, 5);
        after.note_degraded(Degraded::BlurReach, 2);

        let delta = after.saturating_sub(&before);
        assert_eq!(delta.dropped(Dropped::Glyph), 4);
        assert_eq!(delta.dropped(Dropped::NestedFilter), 1);
        assert_eq!(delta.degraded(Degraded::Glyph), 5);
        assert_eq!(delta.degraded(Degraded::BlurReach), 2);

        let mut replayed = FidelityReport::default();
        replayed.merge(&delta);
        assert_eq!(replayed, delta);
    }
}
