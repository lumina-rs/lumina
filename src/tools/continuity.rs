//! The continuity test, run by the engine.
//!
//! The design guide asks that a change the user causes moves as one thing:
//! every region it moves travels, or is instant by decision. This module
//! finds the regions that did neither. Feed a [`ContinuityRecorder`] the
//! [`ViewTree::painted_regions`](crate::layout::ViewTree::painted_regions) of
//! every frame an interaction plays out over, then [`finish`](ContinuityRecorder::finish)
//! it for a [`ContinuityReport`].
//!
//! # What counts as a jump
//!
//! A region's placement relative to what carries it (its
//! [`Local`](crate::layout::Local)) changes on a frame by more than a floor,
//! at more than [`JUMP_RATIO`] times the speed of the frames either side.
//! Speeds, not deltas, so a dropped frame reads as the same motion over a
//! longer step. A critically damped spring's per-frame speed changes by well
//! under that ratio even on its first frame from rest; a snap goes from rest
//! to its whole distance and back to rest.
//!
//! Appearing and disappearing are jumps in opacity. Regions an engine
//! primitive carries ([`Carrier`]) are trusted, including on the frame they
//! are handed to or from their live view: each primitive ends exactly where
//! the live view is.
//!
//! # Outermost only
//!
//! Placement is judged relative to the parent, so a child moved by its
//! parent is not reported. A region that appears or disappears together with
//! its parent is not reported either: the parent's line covers it.

use std::collections::HashMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::layout::{Local, PaintedRegion, Rect};

/// Frames a recorder keeps; 10 s at 60 Hz. Later frames are dropped and the
/// report says it was truncated.
pub const MAX_FRAMES: usize = 600;

/// A frame's speed must exceed the larger of its neighbours' by this factor
/// to be a jump.
pub const JUMP_RATIO: f32 = 4.0;

/// The frame duration the rest floors below are stated per.
const NOMINAL_DT: f32 = 1.0 / 60.0;

/// The longest step a change is spread over when judging its speed: a few
/// dropped frames. An app that idles presents nothing until something
/// changes, so the frame after a click can arrive seconds after the one
/// before it; the change still happened between two presented frames, and
/// dividing it by the idle time would hide any jump that ends one.
const MAX_STEP: f32 = 4.0 * NOMINAL_DT;

/// A change at or under a floor is not a jump, however sudden: a rounding
/// shimmer, not something a person sees move.
const FLOOR_PX: f32 = 2.0;
const FLOOR_OPACITY: f32 = 0.25;
/// Relative change in content scale.
const FLOOR_SCALE: f32 = 0.02;

/// Per-frame change a neighbour is treated as having at least, so a jump from
/// rest must still clear [`JUMP_RATIO`] times this. Also the change below
/// which a region counts as at rest when deciding whether anything moved.
const REST_PX: f32 = 0.5;
const REST_OPACITY: f32 = 0.05;
const REST_SCALE: f32 = 0.005;

/// Opacity at or below this is not painted.
const INVISIBLE: f32 = 0.001;

/// Collects painted regions frame by frame for one interaction.
#[derive(Debug, Default)]
pub struct ContinuityRecorder {
    frames: Vec<Frame>,
    truncated: bool,
}

#[derive(Debug)]
struct Frame {
    dt: f32,
    regions: Vec<PaintedRegion>,
}

impl ContinuityRecorder {
    /// An empty recording.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one presented frame: the time since the previous one, and
    /// what it painted. The first frame is the baseline; its `dt` is unused.
    pub fn push(&mut self, dt: f32, regions: Vec<PaintedRegion>) {
        if self.frames.len() >= MAX_FRAMES {
            self.truncated = true;
            return;
        }
        self.frames.push(Frame { dt, regions });
    }

    /// Frames recorded so far.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Whether nothing has been recorded.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Analyses the recording.
    pub fn finish(self) -> ContinuityReport {
        analyse(&self.frames, self.truncated)
    }
}

/// What a recording found.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ContinuityReport {
    /// Jumps while some other region moved continuously: the guideline's
    /// failure, a part that snaps beside a part that glides.
    pub beside_motion: Vec<Discontinuity>,
    /// Jumps in a recording where nothing moved continuously. The guideline
    /// allows a wholly instant change when it is decided; these are listed so
    /// someone confirms it was.
    pub instant: Vec<Discontinuity>,
    /// Frames analysed.
    pub frames: usize,
    /// Whether frames past [`MAX_FRAMES`] were dropped.
    pub truncated: bool,
}

impl ContinuityReport {
    /// Whether nothing jumped.
    pub fn is_continuous(&self) -> bool {
        self.beside_motion.is_empty() && self.instant.is_empty()
    }
}

/// One region's jump on one frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Discontinuity {
    /// The region's readable name.
    pub name: String,
    /// The region's key.
    pub key: String,
    /// The frame it jumped on, counted from the first recorded frame.
    pub frame: usize,
    /// What changed.
    pub changes: Vec<Change>,
    /// Painted window rect `[x, y, w, h]` on the frame before, if painted.
    pub before: Option<[f32; 4]>,
    /// Painted window rect on the frame of the jump, if painted.
    pub after: Option<[f32; 4]>,
}

/// A kind of jump.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Change {
    /// Arrived painted, with nothing fading or carrying it in.
    Appeared,
    /// Stopped being painted, with nothing fading or carrying it out.
    Disappeared,
    /// Its box moved without changing size.
    Moved,
    /// Its box changed size.
    Resized,
    /// The scale it paints its children at changed.
    Rescaled,
    /// The offset it places its children from changed: a scroll jump.
    Scrolled,
    /// Its own opacity changed.
    Faded,
}

impl Change {
    fn label(self) -> &'static str {
        match self {
            Self::Appeared => "appeared",
            Self::Disappeared => "disappeared",
            Self::Moved => "moved",
            Self::Resized => "resized",
            Self::Rescaled => "rescaled",
            Self::Scrolled => "scrolled",
            Self::Faded => "faded",
        }
    }
}

impl fmt::Display for ContinuityReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let truncated = if self.truncated { " (truncated)" } else { "" };
        if self.is_continuous() {
            return write!(f, "continuous over {} frames{truncated}", self.frames);
        }
        writeln!(f, "{} frames{truncated}", self.frames)?;
        for (title, list) in [
            ("snap beside motion", &self.beside_motion),
            ("instant", &self.instant),
        ] {
            if list.is_empty() {
                continue;
            }
            writeln!(f, "{title} ({}):", list.len())?;
            for d in list {
                writeln!(f, "  {d}")?;
            }
        }
        Ok(())
    }
}

impl fmt::Display for Discontinuity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let changes: Vec<&str> = self.changes.iter().map(|c| c.label()).collect();
        let rect = |r: Option<[f32; 4]>| match r {
            Some([x, y, w, h]) => format!("[{x:.0},{y:.0} {w:.0}×{h:.0}]"),
            None => "—".to_owned(),
        };
        write!(
            f,
            "{}  {}  {} → {}  frame {}",
            self.name,
            changes.join(", "),
            rect(self.before),
            rect(self.after),
            self.frame
        )
    }
}

// ============================================================================
// Analysis
// ============================================================================

/// A region's samples across the recording, one slot per frame.
struct Track<'a> {
    samples: Vec<Option<&'a PaintedRegion>>,
    /// Its latest sample painted by its live view, not a carrier.
    live: Option<&'a PaintedRegion>,
    /// The track of that sample's parent.
    parent: Option<usize>,
}

impl Track<'_> {
    /// Whether `region`, found under this track's identity with its parent on
    /// `parent`, is still the view this track follows.
    ///
    /// A declared key is the view wherever it moves. A path identity names
    /// a view only under its parent, so under a different parent it is a
    /// different view; so is a different role, unless the box is unchanged:
    /// a container re-wrapped in place is the same region on screen.
    fn continues_as(&self, region: &PaintedRegion, parent: Option<usize>) -> bool {
        let Some(live) = self.live else {
            return true;
        };
        region.declared
            || (self.parent == parent && (live.role == region.role || live.rect == region.rect))
    }
}

fn analyse(frames: &[Frame], truncated: bool) -> ContinuityReport {
    let n = frames.len();
    let mut tracks: Vec<Track<'_>> = Vec::new();
    // The track each identity, and each engine key, last belonged to.
    let mut by_identity: HashMap<&str, usize> = HashMap::new();
    let mut by_key: HashMap<&str, usize> = HashMap::new();
    // Per frame: identity → track, for resolving parents on that frame.
    let mut frame_ids: Vec<HashMap<&str, usize>> = Vec::with_capacity(n);

    for (i, frame) in frames.iter().enumerate() {
        let mut this_frame = HashMap::with_capacity(frame.regions.len());
        for region in &frame.regions {
            // Parents precede their children in a frame, so the parent's
            // track for this frame is already known.
            let parent = region
                .parent
                .as_deref()
                .and_then(|p| this_frame.get(p).copied());
            // A carrier names the view it carries by engine key, and a morph
            // continues the view it flew out of; both join that view's track.
            let joined = if region.carrier.is_some() {
                by_identity
                    .get(region.identity.as_ref())
                    .or_else(|| by_key.get(region.key.as_ref()))
                    .copied()
            } else {
                by_identity
                    .get(region.identity.as_ref())
                    .copied()
                    .filter(|&id| tracks[id].continues_as(region, parent))
            }
            .or_else(|| {
                region
                    .continues
                    .as_deref()
                    .and_then(|from| by_key.get(from).copied())
            });
            let id = joined.unwrap_or_else(|| {
                tracks.push(Track {
                    samples: vec![None; n],
                    live: None,
                    parent: None,
                });
                tracks.len() - 1
            });
            if region.carrier.is_none() {
                tracks[id].live = Some(region);
                tracks[id].parent = parent;
            }
            tracks[id].samples[i] = Some(region);
            by_identity.insert(region.identity.as_ref(), id);
            by_key.insert(region.key.as_ref(), id);
            this_frame.insert(region.identity.as_ref(), id);
        }
        frame_ids.push(this_frame);
    }

    let dt = |i: usize| frames[i].dt.clamp(f32::EPSILON, MAX_STEP);
    let parent_at = |region: &PaintedRegion, i: usize| -> Option<&PaintedRegion> {
        let parent = region.parent.as_deref()?;
        let id = *frame_ids[i].get(parent)?;
        tracks[id].samples[i]
    };

    let mut found: Vec<(usize, Discontinuity)> = Vec::new();
    let mut moved_continuously = vec![false; tracks.len()];

    for (id, track) in tracks.iter().enumerate() {
        for i in 1..n {
            let (prev, cur) = (track.samples[i - 1], track.samples[i]);

            if let (Some(p), Some(c)) = (prev, cur)
                && (p.carrier.is_some() || c.carrier.is_some())
            {
                if placement_change(&p.local, &c.local).any_above_rest() {
                    moved_continuously[id] = true;
                }
                continue;
            }
            if prev.is_some_and(|r| r.carrier.is_some()) || cur.is_some_and(|r| r.carrier.is_some())
            {
                continue;
            }

            let shown = |r: Option<&PaintedRegion>| {
                r.is_some_and(|r| r.opacity >= FLOOR_OPACITY && visible(r))
            };
            let present = |r: Option<&PaintedRegion>| r.is_some_and(|r| r.opacity > INVISIBLE);

            if let Some(c) = cur
                && shown(cur)
                && !present(prev)
            {
                let parent_arrived = parent_at(c, i).is_some_and(|parent| {
                    parent.carrier.is_some()
                        || !present(parent_at_prev(&tracks, &frame_ids, parent, i))
                });
                if !parent_arrived {
                    found.push((id, discontinuity(c, i, vec![Change::Appeared], prev, cur)));
                }
                continue;
            }
            if let Some(p) = prev
                && shown(prev)
                && !present(cur)
            {
                let parent_left = parent_at(p, i - 1).is_some_and(|parent| {
                    let now = parent_now(&tracks, &frame_ids, parent, i);
                    now.is_none_or(|r| r.carrier.is_some() || r.opacity <= INVISIBLE)
                });
                if !parent_left {
                    found.push((
                        id,
                        discontinuity(p, i, vec![Change::Disappeared], prev, cur),
                    ));
                }
                continue;
            }

            let (Some(p), Some(c)) = (prev, cur) else {
                continue;
            };
            let change = placement_change(&p.local, &c.local);
            let before = speeds_at(track, i - 1, &dt);
            let after = speeds_at(track, i + 1, &dt);
            let now = change.per_second(dt(i));
            let mut changes = Vec::new();
            if change.edges > FLOOR_PX
                && now.edges > JUMP_RATIO * before.edges.max(after.edges).max(REST_PX / NOMINAL_DT)
            {
                changes.push(if change.size > FLOOR_PX {
                    Change::Resized
                } else {
                    Change::Moved
                });
            }
            if change.scale > FLOOR_SCALE
                && now.scale
                    > JUMP_RATIO * before.scale.max(after.scale).max(REST_SCALE / NOMINAL_DT)
            {
                changes.push(Change::Rescaled);
            }
            if change.offset > FLOOR_PX
                && now.offset
                    > JUMP_RATIO * before.offset.max(after.offset).max(REST_PX / NOMINAL_DT)
            {
                changes.push(Change::Scrolled);
            }
            if change.opacity > FLOOR_OPACITY
                && now.opacity
                    > JUMP_RATIO
                        * before
                            .opacity
                            .max(after.opacity)
                            .max(REST_OPACITY / NOMINAL_DT)
            {
                changes.push(Change::Faded);
            }

            if changes.is_empty() {
                if change.any_above_rest() {
                    moved_continuously[id] = true;
                }
            } else if shown(prev) || shown(cur) {
                found.push((id, discontinuity(c, i, changes, prev, cur)));
            }
        }
    }

    let mut report = ContinuityReport {
        frames: n,
        truncated,
        ..ContinuityReport::default()
    };
    for (id, d) in found {
        let others_moved = moved_continuously
            .iter()
            .enumerate()
            .any(|(other, &moved)| moved && other != id);
        if others_moved {
            report.beside_motion.push(d);
        } else {
            report.instant.push(d);
        }
    }
    for list in [&mut report.beside_motion, &mut report.instant] {
        list.sort_by(|a, b| a.frame.cmp(&b.frame).then_with(|| a.name.cmp(&b.name)));
    }
    report
}

/// The parent's sample on the frame before `i`, found through its track.
fn parent_at_prev<'a>(
    tracks: &[Track<'a>],
    frame_ids: &[HashMap<&str, usize>],
    parent: &PaintedRegion,
    i: usize,
) -> Option<&'a PaintedRegion> {
    let id = *frame_ids[i].get(parent.identity.as_ref())?;
    tracks[id].samples[i - 1]
}

/// The sample on frame `i` of the track a frame-`i - 1` region belongs to.
fn parent_now<'a>(
    tracks: &[Track<'a>],
    frame_ids: &[HashMap<&str, usize>],
    parent: &PaintedRegion,
    i: usize,
) -> Option<&'a PaintedRegion> {
    let id = *frame_ids[i - 1].get(parent.identity.as_ref())?;
    tracks[id].samples[i]
}

fn visible(region: &PaintedRegion) -> bool {
    region
        .visible
        .is_some_and(|v| v.width > 0.0 && v.height > 0.0)
}

/// How much a placement changed between two frames, per channel.
#[derive(Debug, Clone, Copy, Default)]
struct PlacementChange {
    /// Largest movement of any edge of the box.
    edges: f32,
    /// Largest change in width or height.
    size: f32,
    /// Change in content scale, relative to the earlier scale.
    scale: f32,
    /// Largest change in content offset.
    offset: f32,
    opacity: f32,
}

impl PlacementChange {
    fn per_second(self, dt: f32) -> Self {
        Self {
            edges: self.edges / dt,
            size: self.size / dt,
            scale: self.scale / dt,
            offset: self.offset / dt,
            opacity: self.opacity / dt,
        }
    }

    fn any_above_rest(&self) -> bool {
        self.edges > REST_PX
            || self.offset > REST_PX
            || self.scale > REST_SCALE
            || self.opacity > REST_OPACITY
    }
}

fn placement_change(a: &Local, b: &Local) -> PlacementChange {
    let edges = |r: &Rect| [r.x, r.y, r.right(), r.bottom()];
    let edge_delta = edges(&a.rect)
        .iter()
        .zip(edges(&b.rect))
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f32::max);
    PlacementChange {
        edges: edge_delta,
        size: (a.rect.width - b.rect.width)
            .abs()
            .max((a.rect.height - b.rect.height).abs()),
        scale: (a.content_scale - b.content_scale).abs() / a.content_scale.abs().max(f32::EPSILON),
        offset: (a.content_offset[0] - b.content_offset[0])
            .abs()
            .max((a.content_offset[1] - b.content_offset[1]).abs()),
        opacity: (a.opacity - b.opacity).abs(),
    }
}

/// The track's per-second change arriving at frame `i`; zero where either
/// frame is missing, carried, or out of range.
fn speeds_at(track: &Track<'_>, i: usize, dt: &impl Fn(usize) -> f32) -> PlacementChange {
    if i == 0 || i >= track.samples.len() {
        return PlacementChange::default();
    }
    match (track.samples[i - 1], track.samples[i]) {
        (Some(p), Some(c)) => placement_change(&p.local, &c.local).per_second(dt(i)),
        _ => PlacementChange::default(),
    }
}

fn discontinuity(
    region: &PaintedRegion,
    frame: usize,
    changes: Vec<Change>,
    before: Option<&PaintedRegion>,
    after: Option<&PaintedRegion>,
) -> Discontinuity {
    let rect = |r: Option<&PaintedRegion>| {
        r.filter(|r| r.opacity > INVISIBLE)
            .map(|r| [r.rect.x, r.rect.y, r.rect.width, r.rect.height])
    };
    Discontinuity {
        name: region.name.clone(),
        key: region.identity.to_string(),
        frame,
        changes,
        before: rect(before),
        after: rect(after),
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::*;
    use crate::layout::Carrier;

    const DT: f32 = 1.0 / 60.0;

    fn region(key: &str, parent: Option<&str>, rect: Rect) -> PaintedRegion {
        PaintedRegion {
            key: Cow::Owned(key.to_owned()),
            identity: Cow::Owned(key.to_owned()),
            declared: !key.starts_with("__"),
            parent: parent.map(|p| Cow::Owned(p.to_owned())),
            continues: None,
            role: "View",
            name: key.to_owned(),
            rect,
            visible: Some(rect),
            opacity: 1.0,
            local: Local {
                rect,
                content_offset: [0.0, 0.0],
                content_scale: 1.0,
                opacity: 1.0,
            },
            carrier: None,
        }
    }

    fn at_x(key: &str, x: f32) -> PaintedRegion {
        region(key, None, Rect::new(x, 0.0, 100.0, 100.0))
    }

    /// Positions of a critically damped spring with `response` seconds,
    /// from 0 to `distance`, one per 60 Hz frame until it settles.
    fn spring(distance: f32, response: f32) -> Vec<f32> {
        let omega = std::f32::consts::TAU / response;
        (0..60)
            .map(|f| {
                let t = f as f32 * DT;
                distance * (1.0 - (1.0 + omega * t) * (-omega * t).exp())
            })
            .collect()
    }

    fn record(frames: Vec<Vec<PaintedRegion>>) -> ContinuityReport {
        let mut recorder = ContinuityRecorder::new();
        for regions in frames {
            recorder.push(DT, regions);
        }
        recorder.finish()
    }

    #[test]
    fn a_spring_is_continuous_at_the_default_and_a_stiff_response() {
        for response in [0.3, 0.15] {
            let frames = spring(400.0, response)
                .into_iter()
                .map(|x| vec![at_x("panel", x)])
                .collect();
            let report = record(frames);
            assert!(report.is_continuous(), "response {response}: {report}");
        }
    }

    #[test]
    fn a_jump_from_rest_is_a_move() {
        let xs = [0.0, 0.0, 400.0, 400.0, 400.0];
        let report = record(xs.iter().map(|&x| vec![at_x("panel", x)]).collect());
        assert_eq!(report.instant.len(), 1, "{report}");
        let d = &report.instant[0];
        assert_eq!((d.frame, d.changes.as_slice()), (2, &[Change::Moved][..]));
    }

    #[test]
    fn a_dropped_frame_mid_spring_is_not_a_jump() {
        let xs = spring(400.0, 0.3);
        let mut recorder = ContinuityRecorder::new();
        for (f, &x) in xs.iter().enumerate() {
            // Frames 4 and 5 were never presented; frame 6 arrives three
            // frames after frame 3.
            match f {
                4 | 5 => continue,
                6 => recorder.push(3.0 * DT, vec![at_x("panel", x)]),
                _ => recorder.push(DT, vec![at_x("panel", x)]),
            }
        }
        let report = recorder.finish();
        assert!(report.is_continuous(), "{report}");
    }

    #[test]
    fn a_jump_on_the_first_frame_after_idling_is_a_jump() {
        let mut recorder = ContinuityRecorder::new();
        recorder.push(DT, vec![at_x("panel", 0.0)]);
        recorder.push(10.0, vec![at_x("panel", 400.0)]);
        recorder.push(DT, vec![at_x("panel", 400.0)]);
        let report = recorder.finish();
        assert_eq!(report.instant.len(), 1, "{report}");
        assert_eq!(report.instant[0].changes, vec![Change::Moved]);
    }

    #[test]
    fn a_jump_beside_a_spring_is_beside_motion() {
        let xs = spring(300.0, 0.3);
        let frames = xs
            .iter()
            .enumerate()
            .map(|(f, &x)| {
                let canvas = region(
                    "canvas",
                    None,
                    Rect::new(0.0, 0.0, if f >= 1 { 1200.0 } else { 848.0 }, 720.0),
                );
                vec![at_x("panel", x), canvas]
            })
            .collect();
        let report = record(frames);
        assert!(report.instant.is_empty(), "{report}");
        assert_eq!(report.beside_motion.len(), 1, "{report}");
        assert_eq!(report.beside_motion[0].name, "canvas");
        assert_eq!(report.beside_motion[0].changes, vec![Change::Resized]);
    }

    #[test]
    fn a_region_arriving_at_full_opacity_appeared() {
        let pill = || region("pill", None, Rect::new(1000.0, 16.0, 170.0, 40.0));
        let report = record(vec![vec![], vec![pill()], vec![pill()]]);
        assert_eq!(report.instant.len(), 1, "{report}");
        assert_eq!(report.instant[0].changes, vec![Change::Appeared]);
    }

    #[test]
    fn a_fade_in_is_continuous() {
        let frames = (0..20)
            .map(|f| {
                let mut r = at_x("toast", 0.0);
                r.opacity = (f as f32 / 12.0).min(1.0);
                r.local.opacity = r.opacity;
                vec![r]
            })
            .collect();
        let report = record(frames);
        assert!(report.is_continuous(), "{report}");
    }

    #[test]
    fn carried_regions_are_trusted_through_the_hand_over() {
        let morph = |x: f32| {
            let mut r = at_x("detail", x);
            r.continues = Some(Cow::Borrowed("tile"));
            r.carrier = Some(Carrier::SharedMorph);
            r
        };
        let frames = vec![
            vec![at_x("tile", 0.0)],
            vec![morph(40.0)],
            vec![morph(200.0)],
            vec![morph(400.0)],
            vec![at_x("detail", 400.0)],
        ];
        let report = record(frames);
        assert!(report.is_continuous(), "{report}");
    }

    #[test]
    fn an_exit_carried_by_a_ghost_is_not_a_disappearance() {
        let mut ghost = at_x("row", 0.0);
        ghost.carrier = Some(Carrier::ExitGhost);
        let report = record(vec![vec![at_x("row", 0.0)], vec![ghost.clone()], vec![]]);
        assert!(report.is_continuous(), "{report}");
    }

    #[test]
    fn a_child_carried_by_its_jumping_parent_is_not_reported() {
        let frame = |x: f32| {
            let parent = at_x("panel", x);
            let child_rect = Rect::new(x + 10.0, 10.0, 20.0, 20.0);
            let mut child = region("button", Some("panel"), child_rect);
            child.local.rect = Rect::new(10.0, 10.0, 20.0, 20.0);
            vec![parent, child]
        };
        let report = record(vec![frame(0.0), frame(0.0), frame(300.0), frame(300.0)]);
        let names: Vec<&str> = report.instant.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["panel"], "{report}");
    }

    #[test]
    fn a_child_that_also_jumps_inside_its_parent_is_reported() {
        let frame = |x: f32, inset: f32| {
            let parent = at_x("panel", x);
            let mut child = region(
                "button",
                Some("panel"),
                Rect::new(x + inset, 10.0, 20.0, 20.0),
            );
            child.local.rect = Rect::new(inset, 10.0, 20.0, 20.0);
            vec![parent, child]
        };
        let report = record(vec![
            frame(0.0, 10.0),
            frame(0.0, 10.0),
            frame(300.0, 80.0),
            frame(300.0, 80.0),
        ]);
        let mut names: Vec<&str> = report.instant.iter().map(|d| d.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["button", "panel"], "{report}");
    }

    #[test]
    fn children_of_an_appearing_region_are_covered_by_its_line() {
        let parent = region("pill", None, Rect::new(0.0, 0.0, 100.0, 40.0));
        let child = region("label", Some("pill"), Rect::new(8.0, 8.0, 60.0, 20.0));
        let report = record(vec![
            vec![],
            vec![parent.clone(), child.clone()],
            vec![parent, child],
        ]);
        let names: Vec<&str> = report.instant.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["pill"], "{report}");
    }

    #[test]
    fn a_zoom_jump_is_the_zooming_views_own() {
        let frame = |scale: f32| {
            let mut wrapper = at_x("scene", 0.0);
            wrapper.local.content_scale = scale;
            vec![wrapper]
        };
        let report = record(vec![frame(0.62), frame(0.62), frame(0.88), frame(0.88)]);
        assert_eq!(report.instant.len(), 1, "{report}");
        assert_eq!(report.instant[0].changes, vec![Change::Rescaled]);
    }

    #[test]
    fn a_region_scrolled_into_view_from_behind_a_clip_did_not_appear() {
        let frame = |y: f32| {
            let mut row = region("row", None, Rect::new(0.0, y, 100.0, 40.0));
            row.visible =
                Rect::new(0.0, y, 100.0, 40.0).intersection(&Rect::new(0.0, 0.0, 100.0, 300.0));
            vec![row]
        };
        let ys: Vec<f32> = spring(-60.0, 0.3).iter().map(|dy| 310.0 + dy).collect();
        let report = record(ys.into_iter().map(frame).collect());
        assert!(report.is_continuous(), "{report}");
    }

    #[test]
    fn a_different_role_under_the_same_identity_is_a_different_view() {
        let divider = || {
            let mut r = region("__1", None, Rect::new(636.0, 0.0, 4.0, 720.0));
            r.role = "Slider";
            r
        };
        let pill = || region("__1", None, Rect::new(981.0, 8.0, 111.0, 30.0));
        let report = record(vec![vec![divider()], vec![pill()], vec![pill()]]);
        let changes: Vec<&[Change]> = report
            .instant
            .iter()
            .map(|d| d.changes.as_slice())
            .collect();
        assert_eq!(
            changes,
            [&[Change::Disappeared][..], &[Change::Appeared][..]],
            "{report}"
        );
    }

    #[test]
    fn a_container_re_wrapped_in_place_is_the_same_region() {
        let root = |role: &'static str| {
            let mut r = region("__", None, Rect::new(0.0, 0.0, 1100.0, 720.0));
            r.role = role;
            r
        };
        let report = record(vec![
            vec![root("Group")],
            vec![root("View")],
            vec![root("View")],
        ]);
        assert!(report.is_continuous(), "{report}");
    }

    #[test]
    fn a_child_under_a_different_parent_is_a_different_view() {
        let frame = |parent_role: &'static str, parent_rect: Rect, child_rect: Rect| {
            let mut parent = region("__1", None, parent_rect);
            parent.role = parent_role;
            let child = region("__1/0", Some("__1"), child_rect);
            vec![parent, child]
        };
        let divider = || {
            frame(
                "Slider",
                Rect::new(636.0, 0.0, 4.0, 720.0),
                Rect::new(637.0, 348.0, 2.0, 24.0),
            )
        };
        let pill = || {
            frame(
                "View",
                Rect::new(981.0, 8.0, 111.0, 30.0),
                Rect::new(985.0, 15.0, 77.0, 16.0),
            )
        };
        let report = record(vec![divider(), pill(), pill()]);
        let mut lines: Vec<(&str, &[Change])> = report
            .instant
            .iter()
            .map(|d| (d.name.as_str(), d.changes.as_slice()))
            .collect();
        lines.sort_unstable_by_key(|(name, changes)| (*name, format!("{changes:?}")));
        assert_eq!(
            lines,
            [
                ("__1", &[Change::Appeared][..]),
                ("__1", &[Change::Disappeared][..]),
            ],
            "the grip is not the label it shares a path with: {report}"
        );
    }

    #[test]
    fn a_declared_key_is_the_same_view_under_a_new_parent() {
        let frame = |parent: &str, width: f32| {
            vec![
                region(parent, None, Rect::new(0.0, 0.0, 1100.0, 720.0)),
                region("canvas", Some(parent), Rect::new(0.0, 0.0, width, 720.0)),
            ]
        };
        let report = record(vec![
            frame("__0", 636.0),
            frame("__", 1100.0),
            frame("__", 1100.0),
        ]);
        let canvas: Vec<&[Change]> = report
            .instant
            .iter()
            .filter(|d| d.name == "canvas")
            .map(|d| d.changes.as_slice())
            .collect();
        assert_eq!(canvas, [&[Change::Resized][..]], "{report}");
    }

    #[test]
    fn an_exit_ghost_joins_its_view_by_engine_key() {
        let mut live = at_x("__0/0/1", 0.0);
        live.identity = Cow::Borrowed("list/1");
        let mut ghost = at_x("__0/0/1", 0.0);
        ghost.carrier = Some(Carrier::ExitGhost);
        let report = record(vec![vec![live], vec![ghost], vec![]]);
        assert!(report.is_continuous(), "{report}");
    }

    #[test]
    fn a_recording_past_the_cap_says_so() {
        let mut recorder = ContinuityRecorder::new();
        for _ in 0..MAX_FRAMES + 3 {
            recorder.push(DT, vec![at_x("panel", 0.0)]);
        }
        let report = recorder.finish();
        assert_eq!(report.frames, MAX_FRAMES);
        assert!(report.truncated);
    }
}
