//! The fallback orchestration state machine.
//!
//! [`FallbackEngine`] owns everything about font fallback except I/O: which
//! codepoints are waiting, which family CSS manifests are being fetched,
//! and which slices are in flight. Platform loaders feed it three events —
//! missing codepoints, CSS arrivals, font arrivals — and execute the
//! [`FetchPlan`] it returns. Keeping this pure means the entire two-stage
//! flow (family CSS → slice bytes) is tested natively; the wasm shim only
//! performs `fetch()`.
//!
//! Codepoint lifecycle: a reported codepoint sits in `pending` while its
//! family's CSS is idle, in flight, or waiting out a transient failure.
//! Once the family is *settled* — CSS parsed into slices, refused, or no
//! family covers the codepoint at all — the codepoint is handed to the
//! [`FallbackResolver`] exactly once, which owns its fate from then on
//! (slice fetch states, or the unresolvable set). Re-reports of a
//! handed-over codepoint are safely re-absorbed by the resolver's dedup.
//!
//! Time enters only as the `now` each call is given, so retries are tested
//! natively by passing instants. [`poll`](FallbackEngine::poll) starts the
//! retries that have come due; [`next_retry`](FallbackEngine::next_retry)
//! says when the caller must wake to poll again.

use std::collections::{BTreeSet, HashSet};

use web_time::Instant;

use super::css::{css2_url, parse_css2_slices};
use super::families::{DEFAULT_FAMILIES, FallbackFamily, family_for};
use super::{FallbackResolver, FetchFailure, FetchState, FontSlice, FontSliceManifest};

/// A family CSS manifest to fetch (expect UTF-8 CSS text).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CssFetch {
    /// Family the CSS describes — echo it back in
    /// [`FallbackEngine::css_arrived`].
    pub family: &'static str,
    /// The css2 request URL.
    pub url: String,
}

/// A font slice to fetch (expect font bytes; TTF/OTF/WOFF2 — `load_font`
/// is format-transparent).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FontFetch {
    /// Family the slice belongs to, for logging.
    pub family: String,
    /// The slice URL — echo it back in [`FallbackEngine::font_arrived`].
    pub url: String,
}

impl FontFetch {
    fn of(slice: &FontSlice) -> Self {
        Self {
            family: slice.family.clone(),
            url: slice.url.clone(),
        }
    }
}

/// What the caller should fetch right now. Both lists are deduplicated and
/// already marked in-flight; executing a plan twice would double-fetch.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FetchPlan {
    /// Family CSS manifests to fetch.
    pub css: Vec<CssFetch>,
    /// Font slices to fetch.
    pub fonts: Vec<FontFetch>,
}

impl FetchPlan {
    /// True when there is nothing to fetch.
    pub fn is_empty(&self) -> bool {
        self.css.is_empty() && self.fonts.is_empty()
    }
}

/// Pure state machine driving on-demand font fallback.
#[derive(Debug)]
pub struct FallbackEngine {
    resolver: FallbackResolver,
    /// Families the engine may consult for coverage; empty in explicit-
    /// manifest mode.
    families: &'static [FallbackFamily],
    /// Parallel to `families`.
    family_states: Vec<FetchState>,
    /// Codepoints waiting for their family's CSS before they can be handed
    /// to the resolver.
    pending: BTreeSet<char>,
    locale: String,
}

impl FallbackEngine {
    /// An engine over an explicit, complete manifest — no CSS stage; every
    /// reported codepoint goes straight to the resolver.
    pub fn with_manifest(manifest: FontSliceManifest, locale: impl Into<String>) -> Self {
        Self::new(manifest, &[], locale)
    }

    /// An engine over the default script→family table, materializing its
    /// manifest at runtime from Google Fonts css2 responses.
    pub fn with_default_families(locale: impl Into<String>) -> Self {
        Self::new(FontSliceManifest::default(), DEFAULT_FAMILIES, locale)
    }

    fn new(
        manifest: FontSliceManifest,
        families: &'static [FallbackFamily],
        locale: impl Into<String>,
    ) -> Self {
        let locale = locale.into();
        Self {
            resolver: FallbackResolver::new(manifest, locale.clone()),
            families,
            family_states: vec![FetchState::Idle; families.len()],
            pending: BTreeSet::new(),
            locale,
        }
    }

    /// Feeds codepoints that shaped to `.notdef`; returns what to fetch at
    /// `now`.
    pub fn report_missing(&mut self, chars: &[char], now: Instant) -> FetchPlan {
        self.pending.extend(chars.iter().copied());
        self.process(now)
    }

    /// Records a family CSS fetch outcome at `now`. A response that parses
    /// to zero slices is the server's answer, so it is refused like a 404;
    /// a transient failure is retried by [`poll`](Self::poll) once its
    /// backoff passes. Unknown family names and families not in flight are
    /// ignored.
    pub fn css_arrived(
        &mut self,
        family: &str,
        css: Result<&str, FetchFailure>,
        now: Instant,
    ) -> FetchPlan {
        let Some(index) = self.families.iter().position(|f| f.name == family) else {
            return FetchPlan::default();
        };
        if !matches!(self.family_states[index], FetchState::InFlight { .. }) {
            return FetchPlan::default();
        }

        let outcome = css.and_then(|css| {
            let family = &self.families[index];
            let locales: Vec<String> = family.locales.iter().map(|s| s.to_string()).collect();
            let slices = parse_css2_slices(css, family.name, &locales);
            if slices.is_empty() {
                return Err(FetchFailure::Refused);
            }
            self.resolver.extend_manifest(slices);
            Ok(())
        });
        self.family_states[index] = self.family_states[index].finish(outcome, now);
        self.process(now)
    }

    /// Records a slice fetch outcome at `now`: `Ok` when the bytes were
    /// fetched *and* accepted by `load_font`.
    pub fn font_arrived(&mut self, url: &str, outcome: Result<(), FetchFailure>, now: Instant) {
        self.resolver.complete(url, outcome, now);
    }

    /// Starts every fetch whose retry has come due by `now`: the CSS of
    /// families whose codepoints still wait on it, and slices.
    pub fn poll(&mut self, now: Instant) -> FetchPlan {
        let mut plan = self.process(now);
        plan.fonts
            .extend(self.resolver.poll(now).into_iter().map(FontFetch::of));
        plan
    }

    /// When the earliest family CSS or slice waiting out a transient failure
    /// is due, or `None` when nothing waits. The caller polls no later.
    pub fn next_retry(&self) -> Option<Instant> {
        let families = self.family_states.iter().filter_map(|s| s.retry_at());
        families.chain(self.resolver.next_retry()).min()
    }

    /// Advances every pending codepoint as far as the state at `now` allows.
    fn process(&mut self, now: Instant) -> FetchPlan {
        let mut plan = FetchPlan::default();
        let mut settled: Vec<char> = Vec::new();
        let mut families_to_start: Vec<usize> = Vec::new();

        for &ch in &self.pending {
            match family_for(self.families, ch, &self.locale) {
                // No family owns the block — the resolver gives the verdict
                // (a manifest slice, or unresolvable).
                None => settled.push(ch),
                Some(index) => match self.family_states[index] {
                    FetchState::Loaded | FetchState::Refused => settled.push(ch),
                    state if state.startable(now) => families_to_start.push(index),
                    // In flight, or waiting out a transient failure.
                    _ => {}
                },
            }
        }

        let mut started: HashSet<usize> = HashSet::new();
        for index in families_to_start {
            if !started.insert(index) {
                continue;
            }
            self.family_states[index] = self.family_states[index].start();
            let family = &self.families[index];
            plan.css.push(CssFetch {
                family: family.name,
                url: css2_url(family.name),
            });
        }

        for ch in &settled {
            self.pending.remove(ch);
        }
        plan.fonts.extend(
            self.resolver
                .resolve(&settled, now)
                .into_iter()
                .map(FontFetch::of),
        );

        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::fallback::{FIRST_RETRY_DELAY, MAX_RETRY_DELAY};
    use std::time::Duration;

    fn sc_css(url: &str) -> String {
        format!("@font-face {{ src: url({url}) format('woff2'); unicode-range: U+4E00-9FFF; }}")
    }

    fn hebrew_css(url: &str) -> String {
        format!("@font-face {{ src: url({url}) format('woff2'); unicode-range: U+0590-05FF; }}")
    }

    #[test]
    fn two_stage_flow_css_then_slice() {
        let now = Instant::now();
        let mut engine = FallbackEngine::with_default_families("en-US");

        // Stage 1: missing Han codepoint → fetch the SC family CSS.
        let plan = engine.report_missing(&['你'], now);
        assert_eq!(plan.css.len(), 1);
        assert_eq!(plan.css[0].family, "Noto Sans SC");
        assert_eq!(
            plan.css[0].url,
            "https://fonts.googleapis.com/css2?family=Noto+Sans+SC&display=swap"
        );
        assert!(plan.fonts.is_empty(), "no slices known yet");

        // Re-report while CSS is in flight: nothing new.
        assert!(engine.report_missing(&['你'], now).is_empty());

        // Stage 2: CSS arrives → the covering slice is fetched.
        let css = sc_css("https://g/sc.0.woff2");
        let plan = engine.css_arrived("Noto Sans SC", Ok(&css), now);
        assert!(plan.css.is_empty());
        assert_eq!(plan.fonts.len(), 1);
        assert_eq!(plan.fonts[0].url, "https://g/sc.0.woff2");

        // Font arrives and loads: the codepoint is done — silence.
        engine.font_arrived("https://g/sc.0.woff2", Ok(()), now);
        assert!(engine.report_missing(&['你'], now).is_empty());
        assert_eq!(engine.next_retry(), None);
    }

    #[test]
    fn locale_routes_han_to_the_right_family() {
        let mut engine = FallbackEngine::with_default_families("ja-JP");
        let plan = engine.report_missing(&['你'], Instant::now());
        assert_eq!(plan.css[0].family, "Noto Sans JP");
    }

    #[test]
    fn mixed_scripts_fetch_multiple_families_at_once() {
        // A zh-CN user typing Han + kana: Han → SC, kana → JP (kana blocks
        // exist only under JP), in one plan.
        let mut engine = FallbackEngine::with_default_families("zh-CN");
        let plan = engine.report_missing(&['你', 'あ'], Instant::now());
        let mut families: Vec<_> = plan.css.iter().map(|c| c.family).collect();
        families.sort_unstable();
        assert_eq!(families, ["Noto Sans JP", "Noto Sans SC"]);
    }

    #[test]
    fn css_network_failure_is_retried_when_due_without_a_rereport() {
        let now = Instant::now();
        let mut engine = FallbackEngine::with_default_families("en-US");
        assert_eq!(engine.report_missing(&['你'], now).css.len(), 1);

        assert!(
            engine
                .css_arrived("Noto Sans SC", Err(FetchFailure::Transient), now)
                .is_empty(),
            "a failure is not retried inside its own callback"
        );
        let due = now + FIRST_RETRY_DELAY;
        assert_eq!(engine.next_retry(), Some(due));
        assert!(
            engine.report_missing(&['你'], now).is_empty(),
            "a re-report while the family waits starts nothing"
        );
        assert!(engine.poll(due - Duration::from_millis(1)).is_empty());

        let plan = engine.poll(due);
        assert_eq!(plan.css.len(), 1);
        assert_eq!(plan.css[0].family, "Noto Sans SC");
    }

    #[test]
    fn css_outage_is_retried_at_the_ceiling_for_as_long_as_it_lasts() {
        let mut now = Instant::now();
        let mut engine = FallbackEngine::with_default_families("en-US");
        let _ = engine.report_missing(&['你'], now);
        for _ in 0..20 {
            let _ = engine.css_arrived("Noto Sans SC", Err(FetchFailure::Transient), now);
            now = engine
                .next_retry()
                .expect("an outage never exhausts a family");
            assert_eq!(engine.poll(now).css.len(), 1);
        }
        let _ = engine.css_arrived("Noto Sans SC", Err(FetchFailure::Transient), now);
        assert_eq!(engine.next_retry(), Some(now + MAX_RETRY_DELAY));

        // The network returns: the next retry lands, and the slice follows.
        now += MAX_RETRY_DELAY;
        assert_eq!(engine.poll(now).css.len(), 1);
        let css = sc_css("https://g/sc.0.woff2");
        let plan = engine.css_arrived("Noto Sans SC", Ok(&css), now);
        assert_eq!(plan.fonts.len(), 1);
    }

    #[test]
    fn refused_css_settles_its_codepoints_for_good() {
        let now = Instant::now();
        let mut engine = FallbackEngine::with_default_families("en-US");
        let _ = engine.report_missing(&['你'], now);
        // The family drops through to the (empty) resolver and resolves to
        // nothing.
        assert!(
            engine
                .css_arrived("Noto Sans SC", Err(FetchFailure::Refused), now)
                .is_empty()
        );
        assert_eq!(engine.next_retry(), None);
        let much_later = now + MAX_RETRY_DELAY * 10;
        assert!(engine.poll(much_later).is_empty());
        assert!(
            engine.report_missing(&['你'], much_later).is_empty(),
            "no fetch storm"
        );
    }

    #[test]
    fn css_without_faces_is_refused() {
        let now = Instant::now();
        let mut engine = FallbackEngine::with_default_families("en-US");
        let _ = engine.report_missing(&['你'], now);
        let plan = engine.css_arrived("Noto Sans SC", Ok("/* no faces */"), now);
        assert!(plan.is_empty(), "the same request would get the same CSS");
        assert_eq!(engine.next_retry(), None);
    }

    #[test]
    fn unknown_or_idle_family_css_is_ignored() {
        let now = Instant::now();
        let mut engine = FallbackEngine::with_default_families("en-US");
        assert!(engine.css_arrived("Nonsense", Ok("x"), now).is_empty());
        // Never requested → ignored even though the family exists.
        let css = sc_css("https://g/a.woff2");
        assert!(engine.css_arrived("Noto Sans SC", Ok(&css), now).is_empty());
    }

    #[test]
    fn failed_slice_is_retried_when_due_without_a_rereport() {
        let now = Instant::now();
        let mut engine = FallbackEngine::with_default_families("en-US");
        let _ = engine.report_missing(&['你'], now);
        let css = sc_css("https://g/sc.0.woff2");
        let plan = engine.css_arrived("Noto Sans SC", Ok(&css), now);
        assert_eq!(plan.fonts.len(), 1);

        engine.font_arrived("https://g/sc.0.woff2", Err(FetchFailure::Transient), now);
        let plan = engine.poll(now + FIRST_RETRY_DELAY);
        assert!(plan.css.is_empty());
        assert_eq!(plan.fonts.len(), 1);
        assert_eq!(plan.fonts[0].url, "https://g/sc.0.woff2");
    }

    #[test]
    fn next_retry_is_the_earliest_across_families_and_slices() {
        let now = Instant::now();
        let mut engine = FallbackEngine::with_default_families("en-US");
        assert_eq!(engine.report_missing(&['你', 'א'], now).css.len(), 2);

        let css = hebrew_css("https://g/he.0.woff2");
        let plan = engine.css_arrived("Noto Sans Hebrew", Ok(&css), now);
        assert_eq!(plan.fonts.len(), 1);
        engine.font_arrived("https://g/he.0.woff2", Err(FetchFailure::Transient), now);

        let later = now + Duration::from_millis(500);
        let _ = engine.css_arrived("Noto Sans SC", Err(FetchFailure::Transient), later);
        assert_eq!(
            engine.next_retry(),
            Some(now + FIRST_RETRY_DELAY),
            "the slice, which failed first, is due first"
        );

        let plan = engine.poll(now + FIRST_RETRY_DELAY);
        assert_eq!((plan.css.len(), plan.fonts.len()), (0, 1));
        assert_eq!(engine.next_retry(), Some(later + FIRST_RETRY_DELAY));
    }

    const HAN: std::ops::RangeInclusive<u32> = 0x4E00..=0x9FFF;

    #[test]
    fn manifest_mode_skips_the_css_stage() {
        let manifest = FontSliceManifest::new(vec![FontSlice {
            family: "Custom".to_string(),
            locales: vec![],
            ranges: vec![HAN],
            url: "https://self.hosted/han.woff2".to_string(),
        }]);
        let mut engine = FallbackEngine::with_manifest(manifest, "en-US");
        let plan = engine.report_missing(&['你'], Instant::now());
        assert!(plan.css.is_empty());
        assert_eq!(plan.fonts.len(), 1);
        assert_eq!(plan.fonts[0].url, "https://self.hosted/han.woff2");
    }

    #[test]
    fn uncovered_codepoint_resolves_to_nothing_quietly() {
        let now = Instant::now();
        let mut engine = FallbackEngine::with_default_families("en-US");
        assert!(engine.report_missing(&['\u{E000}'], now).is_empty());
        assert!(engine.report_missing(&['\u{E000}'], now).is_empty());
    }

    #[test]
    fn one_css_fetch_covers_many_codepoints() {
        let mut engine = FallbackEngine::with_default_families("en-US");
        let plan = engine.report_missing(&['你', '好', '世', '界'], Instant::now());
        assert_eq!(plan.css.len(), 1, "four Han codepoints, one SC CSS fetch");
    }
}
