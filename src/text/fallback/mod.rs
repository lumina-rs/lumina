//! On-demand font fallback: mapping missing codepoints to fetchable font
//! slices.
//!
//! When shaping reports codepoints no loaded font covers
//! ([`TextRenderer::take_missing_coverage`]), a [`FallbackResolver`] decides
//! which [`FontSlice`]s to fetch. The resolver is pure bookkeeping — it
//! performs no I/O — so the same logic serves any provider: the web loader
//! fetches over HTTP, a future desktop provider could read local files.
//!
//! Each slice moves through a request lifecycle (idle → in flight → loaded,
//! waiting to retry, or refused) owned by the resolver, so callers can
//! report missing codepoints every frame without duplicating requests. A
//! fetch that fails for want of a network is retried after a backoff in
//! time, for as long as it keeps failing ([`FetchFailure::Transient`]); one
//! the server refuses is never repeated ([`FetchFailure::Refused`]).
//!
//! Three layers build on each other, all pure and natively testable:
//!
//! - [`FallbackResolver`] — codepoints → slices from a known manifest.
//! - `css`/`families` — the zero-config source: a script→family table and
//!   a parser for Google Fonts css2 responses, which are `@font-face`
//!   blocks in exactly the slice schema.
//! - [`FallbackEngine`] — the orchestration state machine (pending chars,
//!   family CSS lifecycle, slice fetch lifecycle). Platform loaders like
//!   `web::WebFontFallback` are thin I/O shims around it.
//!
//! [`TextRenderer::take_missing_coverage`]: super::TextRenderer::take_missing_coverage

mod css;
mod engine;
mod families;

use std::collections::BTreeSet;
use std::ops::RangeInclusive;
use std::time::Duration;

use web_time::Instant;

pub use engine::{CssFetch, FallbackEngine, FetchPlan, FontFetch};

/// Wait before the first retry of a resource (slice or family CSS) whose
/// fetch failed transiently. Each further consecutive failure doubles it.
const FIRST_RETRY_DELAY: Duration = Duration::from_secs(1);

/// Longest wait between retries of a resource that keeps failing
/// transiently: how long glyphs can stay missing after the network returns.
const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);

/// The wait after `failures` consecutive transient failures:
/// [`FIRST_RETRY_DELAY`] doubled per failure after the first, capped at
/// [`MAX_RETRY_DELAY`].
fn retry_delay(failures: u32) -> Duration {
    2u32.checked_pow(failures.saturating_sub(1))
        .and_then(|factor| FIRST_RETRY_DELAY.checked_mul(factor))
        .map_or(MAX_RETRY_DELAY, |delay| delay.min(MAX_RETRY_DELAY))
}

/// Why a font fetch failed, which decides whether it is tried again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FetchFailure {
    /// The fetch may succeed later: no connection, a dropped response, or a
    /// server too busy or broken to answer now (HTTP 408, 425, 429, 5xx).
    /// Retried after a backoff, for as long as it keeps failing.
    Transient,
    /// The same request will get the same answer: the server refused it
    /// (any other HTTP error, such as 404), or answered with something that
    /// is not a usable font or font manifest. Never fetched again.
    Refused,
}

impl FetchFailure {
    /// The failure an HTTP error status means.
    pub fn from_http_status(status: u16) -> Self {
        match status {
            408 | 425 | 429 | 500..=599 => Self::Transient,
            _ => Self::Refused,
        }
    }
}

/// One fetchable font subset, mirroring a CSS `@font-face` rule with
/// `unicode-range`.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct FontSlice {
    /// Family the slice belongs to (e.g. `"Noto Sans JP"`). Informational —
    /// the loaded font's own naming tables drive font-collection registration.
    pub family: String,
    /// BCP-47 language tags this slice is preferred for (e.g. `["ja"]`).
    /// Empty means any locale. This is how Han-unification family choice is
    /// resolved: a codepoint covered by both `"Noto Sans SC"` (`["zh"]`) and
    /// `"Noto Sans JP"` (`["ja"]`) fetches the slice matching the user's
    /// locale.
    pub locales: Vec<String>,
    /// Covered codepoint ranges, inclusive — the slice's `unicode-range`.
    pub ranges: Vec<RangeInclusive<u32>>,
    /// Where to fetch the slice: a URL to TTF/OTF bytes.
    pub url: String,
}

impl FontSlice {
    /// Whether this slice covers the codepoint.
    fn covers(&self, ch: char) -> bool {
        let cp = u32::from(ch);
        self.ranges.iter().any(|r| r.contains(&cp))
    }

    /// Whether this slice is preferred for the user locale: either
    /// locale-neutral, or one of its tags is a BCP-47 prefix of the user
    /// locale (`"ja"` matches `"ja-JP"`; `"zh-TW"` does not match
    /// `"zh-CN"`).
    fn preferred_for(&self, user_locale: &str) -> bool {
        self.locales.is_empty()
            || self
                .locales
                .iter()
                .any(|tag| locale_has_prefix(user_locale, tag))
    }
}

/// True when `tag` is a whole-subtag prefix of `locale`, ASCII
/// case-insensitively: `"ja"` prefixes `"ja-JP"` but not `"jav"`.
fn locale_has_prefix(locale: &str, tag: &str) -> bool {
    if locale.len() < tag.len() {
        return false;
    }
    let (head, rest) = locale.split_at(tag.len());
    head.eq_ignore_ascii_case(tag) && (rest.is_empty() || rest.starts_with('-'))
}

/// An ordered set of [`FontSlice`]s. Order matters: when several equally
/// preferred slices cover a codepoint, the first wins.
#[derive(Debug, Clone, Default)]
pub struct FontSliceManifest {
    slices: Vec<FontSlice>,
}

impl FontSliceManifest {
    /// Creates a manifest from slices, keeping their order.
    pub fn new(slices: Vec<FontSlice>) -> Self {
        Self { slices }
    }

    /// The slices, in resolution-priority order.
    pub fn slices(&self) -> &[FontSlice] {
        &self.slices
    }
}

/// Request lifecycle of one fetchable resource: a slice, tracked parallel
/// to the manifest, or a family's CSS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FetchState {
    /// Never requested.
    Idle,
    /// A fetch is in flight, after `failures` consecutive transient
    /// failures.
    InFlight { failures: u32 },
    /// Fetched and loaded — its codepoints are covered (or will be once the
    /// caller finishes loading the bytes).
    Loaded,
    /// The last `failures` fetches failed transiently; the next may start
    /// at `retry_at`.
    Waiting { failures: u32, retry_at: Instant },
    /// The server refused the resource or served something unusable.
    Refused,
}

impl FetchState {
    /// Whether a fetch should start at `now`: never requested, or its retry
    /// has come due.
    fn startable(self, now: Instant) -> bool {
        match self {
            Self::Idle => true,
            Self::Waiting { retry_at, .. } => retry_at <= now,
            Self::InFlight { .. } | Self::Loaded | Self::Refused => false,
        }
    }

    /// When a resource waiting out a transient failure may be fetched again.
    fn retry_at(self) -> Option<Instant> {
        match self {
            Self::Waiting { retry_at, .. } => Some(retry_at),
            _ => None,
        }
    }

    /// The state of a fetch starting now, carrying the failures before it.
    fn start(self) -> Self {
        let failures = match self {
            Self::Waiting { failures, .. } => failures,
            _ => 0,
        };
        Self::InFlight { failures }
    }

    /// The state an in-flight fetch's outcome at `now` leaves. Any other
    /// state ignores the outcome: it answers no request this state made.
    fn finish(self, outcome: Result<(), FetchFailure>, now: Instant) -> Self {
        let Self::InFlight { failures } = self else {
            return self;
        };
        match outcome {
            Ok(()) => Self::Loaded,
            Err(FetchFailure::Refused) => Self::Refused,
            Err(FetchFailure::Transient) => {
                let failures = failures.saturating_add(1);
                let delay = retry_delay(failures);
                Self::Waiting {
                    failures,
                    retry_at: now.checked_add(delay).unwrap_or(now),
                }
            }
        }
    }
}

/// Decides which font slices to fetch for missing codepoints, and remembers
/// what has been requested, loaded, is waiting to retry, or was refused.
///
/// Drive it with the per-frame loop:
///
/// ```ignore
/// let now = Instant::now();
/// let missing = text_renderer.take_missing_coverage();
/// for slice in resolver.resolve(&missing, now) {
///     loader.fetch(slice);                       // async, platform-specific
/// }
/// for slice in resolver.poll(now) {              // retries that came due
///     loader.fetch(slice);
/// }
/// // ... when a fetch completes:
/// resolver.complete(&url, outcome, Instant::now());
/// // ... and wake the loop by `resolver.next_retry()` while one waits.
/// ```
#[derive(Debug)]
pub struct FallbackResolver {
    manifest: FontSliceManifest,
    /// Parallel to `manifest.slices`.
    states: Vec<FetchState>,
    /// User locale driving preferred-slice choice (e.g. Han unification).
    locale: String,
    /// Codepoints no manifest slice covers — remembered so they are decided
    /// once and never re-scanned.
    unresolvable: BTreeSet<char>,
}

impl FallbackResolver {
    /// Creates a resolver over a manifest for a user locale (BCP-47).
    pub fn new(manifest: FontSliceManifest, locale: impl Into<String>) -> Self {
        let states = vec![FetchState::Idle; manifest.slices.len()];
        Self {
            manifest,
            states,
            locale: locale.into(),
            unresolvable: BTreeSet::new(),
        }
    }

    /// The slices that should be fetched at `now` to cover `missing`,
    /// marked in flight. Each returned slice is unique.
    ///
    /// Per codepoint, the first locale-preferred covering slice wins
    /// (manifest order breaks ties); if none is locale-preferred, the first
    /// covering slice of any locale. A slice in flight, loaded, or waiting
    /// out a transient failure starts nothing (its retry is
    /// [`poll`](Self::poll)'s), and a refused slice is never fetched again:
    /// a codepoint whose slice was refused resolves to nothing. Codepoints
    /// no slice covers at all are remembered and never re-examined.
    pub fn resolve(&mut self, missing: &[char], now: Instant) -> Vec<&FontSlice> {
        let mut to_fetch: Vec<usize> = Vec::new();

        for &ch in missing {
            if self.unresolvable.contains(&ch) {
                continue;
            }
            let Some(index) = self.slice_for(ch) else {
                self.unresolvable.insert(ch);
                continue;
            };
            if self.states[index].startable(now) {
                self.states[index] = self.states[index].start();
                to_fetch.push(index);
            }
        }

        self.slices_at(to_fetch)
    }

    /// The slices whose retry has come due by `now`, marked in flight. A
    /// failed slice is retried here without its codepoints being reported
    /// again: shaped text is cached, and a cache hit reports nothing.
    pub fn poll(&mut self, now: Instant) -> Vec<&FontSlice> {
        let mut due = Vec::new();
        for (index, state) in self.states.iter_mut().enumerate() {
            if state.retry_at().is_some_and(|at| at <= now) {
                *state = state.start();
                due.push(index);
            }
        }
        self.slices_at(due)
    }

    /// When the earliest slice waiting out a transient failure is due, or
    /// `None` when none is waiting.
    pub fn next_retry(&self) -> Option<Instant> {
        self.states
            .iter()
            .filter_map(|state| state.retry_at())
            .min()
    }

    fn slices_at(&self, indices: Vec<usize>) -> Vec<&FontSlice> {
        indices
            .into_iter()
            .map(|i| &self.manifest.slices[i])
            .collect()
    }

    /// Appends slices to the manifest, idle and fetchable.
    ///
    /// This is how runtime manifest sources grow the resolver: the engine
    /// parses a family's css2 response into slices and extends here. Newly
    /// visible coverage is picked up by the next [`resolve`](Self::resolve)
    /// call; already-unresolvable codepoints stay unresolvable (the engine
    /// only hands a codepoint to the resolver after its family source is
    /// settled, so extension never races a premature verdict).
    pub fn extend_manifest(&mut self, slices: Vec<FontSlice>) {
        self.states
            .extend(std::iter::repeat_n(FetchState::Idle, slices.len()));
        self.manifest.slices.extend(slices);
    }

    /// Records the outcome, at `now`, of a fetch started by
    /// [`resolve`](Self::resolve) or [`poll`](Self::poll), identified by
    /// the slice URL: `Ok` when the bytes were fetched and loaded. A
    /// transient failure waits out its backoff from `now`. Unknown URLs and
    /// slices not in flight are ignored.
    pub fn complete(&mut self, url: &str, outcome: Result<(), FetchFailure>, now: Instant) {
        let Some(index) = self.manifest.slices.iter().position(|s| s.url == url) else {
            return;
        };
        self.states[index] = self.states[index].finish(outcome, now);
    }

    /// The best covering slice for a codepoint: first locale-preferred by
    /// manifest order, else first covering.
    fn slice_for(&self, ch: char) -> Option<usize> {
        let mut any_covering = None;
        for (i, slice) in self.manifest.slices.iter().enumerate() {
            if !slice.covers(ch) {
                continue;
            }
            if slice.preferred_for(&self.locale) {
                return Some(i);
            }
            any_covering.get_or_insert(i);
        }
        any_covering
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice(
        family: &str,
        locales: &[&str],
        ranges: &[RangeInclusive<u32>],
        url: &str,
    ) -> FontSlice {
        FontSlice {
            family: family.to_string(),
            locales: locales.iter().map(|s| s.to_string()).collect(),
            ranges: ranges.to_vec(),
            url: url.to_string(),
        }
    }

    const HAN: RangeInclusive<u32> = 0x4E00..=0x9FFF;
    const KANA: RangeInclusive<u32> = 0x3040..=0x30FF;
    const ARABIC: RangeInclusive<u32> = 0x0600..=0x06FF;

    /// SC/JP variants covering the same Han range, plus a locale-neutral
    /// Arabic slice — the shapes that exercise every resolution rule.
    fn cjk_manifest() -> FontSliceManifest {
        FontSliceManifest::new(vec![
            slice("Noto Sans SC", &["zh"], &[HAN], "sc.0.ttf"),
            slice("Noto Sans JP", &["ja"], &[HAN, KANA], "jp.0.ttf"),
            slice("Noto Sans Arabic", &[], &[ARABIC], "arabic.ttf"),
        ])
    }

    fn picked(slices: &[&FontSlice]) -> Vec<String> {
        slices.iter().map(|s| s.url.clone()).collect()
    }

    #[test]
    fn resolves_locale_matching_slice_for_unified_han() {
        let now = Instant::now();
        let mut zh = FallbackResolver::new(cjk_manifest(), "zh-CN");
        assert_eq!(picked(&zh.resolve(&['你'], now)), ["sc.0.ttf"]);

        let mut ja = FallbackResolver::new(cjk_manifest(), "ja-JP");
        assert_eq!(
            picked(&ja.resolve(&['你'], now)),
            ["jp.0.ttf"],
            "same codepoint, Japanese locale → JP slice"
        );
    }

    #[test]
    fn unmatched_locale_falls_back_to_manifest_order() {
        // A Latin-locale user typing CJK: no locale signal, first covering
        // slice in manifest order wins.
        let mut resolver = FallbackResolver::new(cjk_manifest(), "en-US");
        assert_eq!(
            picked(&resolver.resolve(&['你'], Instant::now())),
            ["sc.0.ttf"]
        );
    }

    #[test]
    fn locale_neutral_slice_matches_any_locale() {
        let mut resolver = FallbackResolver::new(cjk_manifest(), "en-US");
        assert_eq!(
            picked(&resolver.resolve(&['ع'], Instant::now())),
            ["arabic.ttf"]
        );
    }

    #[test]
    fn one_fetch_per_slice_for_many_codepoints() {
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        let picked = resolver.resolve(&['你', '好', 'あ'], Instant::now());
        assert_eq!(
            picked.len(),
            1,
            "all three codepoints live in the one JP slice"
        );
    }

    #[test]
    fn in_flight_slice_is_not_rerequested() {
        let now = Instant::now();
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        assert_eq!(resolver.resolve(&['你'], now).len(), 1);
        assert!(
            resolver.resolve(&['你'], now).is_empty(),
            "second resolve while the fetch is in flight must start nothing"
        );
    }

    #[test]
    fn loaded_slice_is_never_refetched() {
        let now = Instant::now();
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        assert_eq!(resolver.resolve(&['你'], now).len(), 1);
        resolver.complete("jp.0.ttf", Ok(()), now);
        assert!(resolver.resolve(&['你'], now).is_empty());
        assert_eq!(resolver.next_retry(), None);
    }

    #[test]
    fn transient_failure_waits_its_backoff_then_retries() {
        let now = Instant::now();
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        assert_eq!(resolver.resolve(&['你'], now).len(), 1);
        resolver.complete("jp.0.ttf", Err(FetchFailure::Transient), now);
        let due = now + FIRST_RETRY_DELAY;
        assert_eq!(resolver.next_retry(), Some(due));

        let early = due - Duration::from_millis(1);
        assert!(
            resolver.resolve(&['你'], early).is_empty(),
            "a re-report before the retry is due starts nothing"
        );
        assert!(resolver.poll(early).is_empty());

        assert_eq!(
            picked(&resolver.poll(due)),
            ["jp.0.ttf"],
            "the retry starts when due, with no re-report"
        );
        assert!(
            resolver.poll(due).is_empty(),
            "a retry in flight is not started twice"
        );
        assert_eq!(resolver.next_retry(), None);
    }

    #[test]
    fn transient_failures_back_off_to_the_ceiling_and_never_give_up() {
        let mut now = Instant::now();
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        assert_eq!(resolver.resolve(&['你'], now).len(), 1);
        let mut waits = Vec::new();
        for _ in 0..10 {
            resolver.complete("jp.0.ttf", Err(FetchFailure::Transient), now);
            let due = resolver
                .next_retry()
                .expect("a transient failure is always retried");
            waits.push((due - now).as_secs());
            now = due;
            assert_eq!(resolver.poll(now).len(), 1);
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30, 30, 30, 30]);
    }

    #[test]
    fn retry_delay_doubles_from_the_first_delay_to_its_ceiling() {
        assert_eq!(retry_delay(1), FIRST_RETRY_DELAY);
        assert_eq!(retry_delay(2), FIRST_RETRY_DELAY * 2);
        assert_eq!(retry_delay(5), FIRST_RETRY_DELAY * 16);
        assert_eq!(retry_delay(6), MAX_RETRY_DELAY, "32 s is past the ceiling");
        assert_eq!(
            retry_delay(u32::MAX),
            MAX_RETRY_DELAY,
            "no overflow however long the outage"
        );
    }

    #[test]
    fn refused_slice_is_never_fetched_again() {
        let now = Instant::now();
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        assert_eq!(resolver.resolve(&['你'], now).len(), 1);
        resolver.complete("jp.0.ttf", Err(FetchFailure::Refused), now);
        assert_eq!(resolver.next_retry(), None);

        let much_later = now + MAX_RETRY_DELAY * 10;
        assert!(resolver.poll(much_later).is_empty());
        assert!(resolver.resolve(&['你'], much_later).is_empty());
    }

    #[test]
    fn failed_slice_can_succeed_on_retry() {
        let now = Instant::now();
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        assert_eq!(resolver.resolve(&['你'], now).len(), 1);
        resolver.complete("jp.0.ttf", Err(FetchFailure::Transient), now);
        let due = now + FIRST_RETRY_DELAY;
        assert_eq!(resolver.poll(due).len(), 1, "retry after one failure");
        resolver.complete("jp.0.ttf", Ok(()), due);
        assert!(resolver.resolve(&['你'], due).is_empty());
        assert_eq!(resolver.next_retry(), None);
    }

    #[test]
    fn http_status_tells_a_refusal_from_a_passing_failure() {
        for status in [408, 425, 429, 500, 502, 503, 504] {
            assert_eq!(
                FetchFailure::from_http_status(status),
                FetchFailure::Transient,
                "HTTP {status}"
            );
        }
        for status in [400, 401, 403, 404, 410, 451] {
            assert_eq!(
                FetchFailure::from_http_status(status),
                FetchFailure::Refused,
                "HTTP {status}"
            );
        }
    }

    #[test]
    fn uncovered_codepoint_is_remembered_as_unresolvable() {
        let now = Instant::now();
        let mut resolver = FallbackResolver::new(cjk_manifest(), "en-US");
        // Private-use codepoint: no slice can ever cover it.
        assert!(resolver.resolve(&['\u{E000}'], now).is_empty());
        assert!(resolver.unresolvable.contains(&'\u{E000}'));
        assert!(resolver.resolve(&['\u{E000}'], now).is_empty());
    }

    #[test]
    fn complete_ignores_unknown_urls_and_idle_slices() {
        let now = Instant::now();
        let mut resolver = FallbackResolver::new(cjk_manifest(), "en-US");
        resolver.complete("nonsense.ttf", Ok(()), now);
        // Completing a slice that was never requested must not mark it loaded.
        resolver.complete("sc.0.ttf", Ok(()), now);
        assert_eq!(
            resolver.resolve(&['你'], now).len(),
            1,
            "an idle slice spuriously completed must still be fetchable"
        );
    }

    #[test]
    fn locale_prefix_matching_is_subtag_aware() {
        assert!(locale_has_prefix("ja-JP", "ja"));
        assert!(locale_has_prefix("ja", "ja"));
        assert!(locale_has_prefix("ZH-cn", "zh"));
        assert!(locale_has_prefix("zh-Hant-TW", "zh-Hant"));
        assert!(!locale_has_prefix("jav", "ja"), "subtag boundary must hold");
        assert!(!locale_has_prefix("zh-CN", "zh-TW"));
        assert!(!locale_has_prefix("ja", "ja-JP"), "tag longer than locale");
    }

    #[test]
    fn multi_range_slice_covers_all_its_ranges() {
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        // Kana (0x3042) and Han (0x4F60) both live in the JP slice's ranges.
        assert_eq!(
            picked(&resolver.resolve(&['あ'], Instant::now())),
            ["jp.0.ttf"]
        );
    }
}
