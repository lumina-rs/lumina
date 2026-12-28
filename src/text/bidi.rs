//! Physical alignment mapping and bidirectional visual-stop helpers for
//! [`TextBuffer`](super::TextBuffer).
//!
//! `parley` handles `BaseDirection::Ltr`, `BaseDirection::Rtl`,
//! `BaseDirection::Auto`, and all Unicode `BidiClass::B` paragraph separators
//! natively during analysis, so no directional prefix injection is needed.

use std::collections::HashSet;

use crate::api::ResolvedDirection;
use crate::api::text_content::TextAlign;

/// Collapses an explicit paragraph direction to `None` when `parley`'s
/// `BaseDirection::Auto` produces the identical base direction for `text`.
///
/// This lets `TextMeasurer` (which shapes with `direction: None`) and
/// `QueuedText` (which carries `Some(ResolvedDirection::Ltr)`) share a single
/// `BufferCache` entry for all LTR/ASCII text instead of shaping every label
/// twice.
#[inline]
pub(crate) fn effective_shaping_direction(
    text: &str,
    direction: Option<ResolvedDirection>,
) -> Option<ResolvedDirection> {
    let target = direction?;
    if target == ResolvedDirection::Ltr && text.is_ascii() {
        return None;
    }
    Some(target)
}

/// Physical horizontal alignment applied inside a shaped [`TextBuffer`](super::TextBuffer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum PhysicalAlign {
    Left = 0,
    Center = 1,
    Right = 2,
}

impl PhysicalAlign {
    /// Resolves logical [`TextAlign`] against a view's [`ResolvedDirection`] to
    /// a physical alignment (`Left`, `Center`, or `Right`).
    #[inline]
    pub(crate) const fn from_logical(align: TextAlign, direction: ResolvedDirection) -> Self {
        match (align, direction) {
            (TextAlign::Start, ResolvedDirection::Ltr)
            | (TextAlign::End, ResolvedDirection::Rtl) => Self::Left,
            (TextAlign::End, ResolvedDirection::Ltr)
            | (TextAlign::Start, ResolvedDirection::Rtl) => Self::Right,
            (TextAlign::Center, _) => Self::Center,
        }
    }

    /// Converts to `parley::Alignment`.
    #[inline]
    pub(crate) const fn to_parley(self) -> parley::Alignment {
        match self {
            Self::Left => parley::Alignment::Left,
            Self::Center => parley::Alignment::Center,
            Self::Right => parley::Alignment::Right,
        }
    }
}

/// One caret stop along a visual row, in strictly left-to-right visual order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct VisualStop {
    /// Logical x coordinate relative to the text buffer origin.
    pub(crate) x: f32,
    /// Raw absolute UTF-8 byte offset in the source text.
    pub(crate) byte: usize,
    /// Visual-to-logical affinity at this stop (meaningful at bidi run seams).
    pub(crate) affinity: crate::text::CursorAffinity,
}

/// A collapsed visual cluster on a row.
#[derive(Debug, Clone, Copy)]
struct VisualCluster {
    x_min: f32,
    x_max: f32,
    abs_start: usize,
    abs_end: usize,
    is_rtl: bool,
    is_space: bool,
}

impl VisualCluster {
    #[inline]
    fn left_byte(self) -> usize {
        if self.is_rtl {
            self.abs_end
        } else {
            self.abs_start
        }
    }

    #[inline]
    fn right_byte(self) -> usize {
        if self.is_rtl {
            self.abs_start
        } else {
            self.abs_end
        }
    }
}

/// Returns the logical x coordinate for a caret on an empty visual line
/// (relative to the buffer origin).
pub(crate) fn empty_line_cursor_x(
    line: &parley::Line<'_, usize>,
    layout: &parley::Layout<usize>,
    align: Option<PhysicalAlign>,
    max_width_phys: Option<f32>,
    inv_scale: f32,
) -> f32 {
    let metrics = line.metrics();
    let base_x = metrics.inline_min_coord + metrics.offset;
    let Some(phys_width) = max_width_phys else {
        return base_x * inv_scale;
    };
    let effective = align.unwrap_or(if layout.is_rtl() {
        PhysicalAlign::Right
    } else {
        PhysicalAlign::Left
    });
    let phys_x = match effective {
        PhysicalAlign::Left => 0.0,
        PhysicalAlign::Center => phys_width * 0.5,
        PhysicalAlign::Right => phys_width,
    };
    phys_x * inv_scale
}

/// Builds the strictly left-to-right sequence of visual caret stops for `line`.
///
/// Serves as the single source of truth for caret geometry (`get_cursor_pos`),
/// click hit-testing (`hit_rows_with_bounds`), and visual Left/Right navigation
/// so all three agree on every pure LTR, pure RTL, and mixed-bidi row.
pub(crate) fn visual_stops_for_line(
    line: &parley::Line<'_, usize>,
    layout: &parley::Layout<usize>,
    align: Option<PhysicalAlign>,
    max_width_phys: Option<f32>,
    inv_scale: f32,
) -> Vec<VisualStop> {
    let mut clusters: Vec<VisualCluster> = Vec::new();
    let metrics = line.metrics();
    let mut x = metrics.inline_min_coord + metrics.offset;

    for run in line.runs() {
        let rtl = run.is_rtl();
        for cluster in run.visual_clusters() {
            let range = cluster.text_range();
            let adv = cluster.advance();
            if cluster.is_hard_line_break() {
                x += adv;
                continue;
            }
            // Soft-wrap trailing whitespace hangs off the end of a wrapped line;
            // keep visible clusters and in-line spaces, skipping zero-advance
            // break markers only.
            let x_min = x;
            let x_max = x + adv;
            x = x_max;
            if range.is_empty() {
                continue;
            }
            clusters.push(VisualCluster {
                x_min,
                x_max,
                abs_start: range.start,
                abs_end: range.end,
                is_rtl: rtl,
                is_space: cluster.is_space_or_nbsp(),
            });
        }
    }

    // Soft-wrap trailing whitespace hangs off the end of a wrapped line; drop
    // those logical-trailing space clusters so the caret after a swallowed wrap
    // space moves to the start of the next visual row instead of hanging past
    // the wrap width.
    if line.break_reason() == parley::BreakReason::Regular && metrics.hanging_advance > 0.0 {
        let mut logical_end = line.text_range().end;
        while let Some(pos) = clusters
            .iter()
            .position(|c| c.abs_end == logical_end && c.is_space)
        {
            logical_end = clusters[pos].abs_start;
            clusters.remove(pos);
        }
    }

    if clusters.is_empty() {
        let empty_x = empty_line_cursor_x(line, layout, align, max_width_phys, inv_scale);
        let line_start = line.text_range().start;
        return vec![VisualStop {
            x: empty_x,
            byte: line_start,
            affinity: crate::text::CursorAffinity::After,
        }];
    }

    clusters.sort_by(|a, b| a.x_min.total_cmp(&b.x_min));

    #[derive(Clone, Copy)]
    enum Slot {
        Single {
            x: f32,
            byte: usize,
            affinity: crate::text::CursorAffinity,
        },
        Seam {
            x: f32,
            left: (usize, bool, crate::text::CursorAffinity),
            right: (usize, bool, crate::text::CursorAffinity),
        },
    }

    let mut slots: Vec<Slot> = Vec::with_capacity(clusters.len() + 1);
    let mut used_bytes: HashSet<usize> = HashSet::with_capacity(clusters.len() + 1);

    let first = clusters[0];
    let first_byte = first.left_byte();
    let first_aff = if first.is_rtl {
        crate::text::CursorAffinity::Before
    } else {
        crate::text::CursorAffinity::After
    };
    used_bytes.insert(first_byte);
    slots.push(Slot::Single {
        x: first.x_min * inv_scale,
        byte: first_byte,
        affinity: first_aff,
    });

    for pair in clusters.windows(2) {
        let left_c = pair[0];
        let right_c = pair[1];
        let stop_x = ((left_c.x_max + right_c.x_min) * 0.5) * inv_scale;
        let l_byte = left_c.right_byte();
        let r_byte = right_c.left_byte();
        if l_byte == r_byte {
            used_bytes.insert(l_byte);
            slots.push(Slot::Single {
                x: stop_x,
                byte: l_byte,
                affinity: crate::text::CursorAffinity::After,
            });
        } else {
            let l_aff = if left_c.is_rtl {
                crate::text::CursorAffinity::After
            } else {
                crate::text::CursorAffinity::Before
            };
            let r_aff = if right_c.is_rtl {
                crate::text::CursorAffinity::Before
            } else {
                crate::text::CursorAffinity::After
            };
            slots.push(Slot::Seam {
                x: stop_x,
                left: (l_byte, left_c.is_rtl, l_aff),
                right: (r_byte, right_c.is_rtl, r_aff),
            });
        }
    }

    let last = clusters[clusters.len() - 1];
    let last_byte = last.right_byte();
    let last_aff = if last.is_rtl {
        crate::text::CursorAffinity::After
    } else {
        crate::text::CursorAffinity::Before
    };
    used_bytes.insert(last_byte);
    slots.push(Slot::Single {
        x: last.x_max * inv_scale,
        byte: last_byte,
        affinity: last_aff,
    });

    let layout_rtl = layout.is_rtl();
    let mut stops = Vec::with_capacity(slots.len());
    for slot in slots {
        match slot {
            Slot::Single { x, byte, affinity } => {
                stops.push(VisualStop { x, byte, affinity });
            }
            Slot::Seam {
                x,
                left: (lb, l_rtl, la),
                right: (rb, r_rtl, ra),
            } => {
                let l_used = used_bytes.contains(&lb);
                let r_used = used_bytes.contains(&rb);
                let (byte, affinity) = match (l_used, r_used) {
                    (false, true) => (lb, la),
                    (true, false) => (rb, ra),
                    // Prefer the outer (paragraph-direction) run when both or neither are fresh.
                    _ if l_rtl == layout_rtl => (lb, la),
                    _ if r_rtl == layout_rtl => (rb, ra),
                    _ => (lb, la),
                };
                used_bytes.insert(byte);
                stops.push(VisualStop { x, byte, affinity });
            }
        }
    }

    stops
}
