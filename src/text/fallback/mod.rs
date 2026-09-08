//! On-demand font fallback: mapping missing codepoints to fetchable font
//! slices.
//!
//! When shaping reports codepoints no loaded font covers
//! ([`TextRenderer::take_missing_coverage`]), a [`FallbackResolver`] decides
//! which [`FontSlice`]s to fetch. The resolver is pure bookkeeping — it
//! performs no I/O — so the same logic serves any provider: the web loader
//! fetches over HTTP, a future desktop provider could read local files.
//!
//! Each slice moves through a request lifecycle (idle → in flight → loaded
//! or failed) owned by the resolver, so callers can poll
//! [`resolve`](FallbackResolver::resolve) every frame without duplicating
//! requests or retrying permanently failed fetches forever.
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

pub use engine::{CssFetch, FallbackEngine, FetchPlan, FontFetch};

/// Fetch attempts per resource (slice or family CSS) before it is
/// permanently skipped.
const MAX_FETCH_ATTEMPTS: u8 = 3;

/// One fetchable font subset, mirroring a CSS `@font-face` rule with
/// `unicode-range`.
#[derive(Debug, Clone)]
pub struct FontSlice {
    /// Family the slice belongs to (e.g. `"Noto Sans JP"`). Informational —
    /// the loaded font's own naming tables drive fontdb registration.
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

/// Request lifecycle of one slice, tracked parallel to the manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FetchState {
    /// Never requested.
    Idle,
    /// A fetch is in flight; `attempts` counts this one.
    InFlight { attempts: u8 },
    /// Fetched and loaded — its codepoints are covered (or will be once the
    /// caller finishes loading the bytes).
    Loaded,
    /// The last fetch failed. Retryable until `attempts` reaches
    /// [`MAX_FETCH_ATTEMPTS`].
    Failed { attempts: u8 },
}

/// Decides which font slices to fetch for missing codepoints, and remembers
/// what has been requested, loaded, or given up on.
///
/// Drive it with the per-frame loop:
///
/// ```ignore
/// let missing = text_renderer.take_missing_coverage();
/// for slice in resolver.resolve(&missing) {
///     loader.fetch(slice);                       // async, platform-specific
/// }
/// // ... when a fetch completes:
/// resolver.complete(&url, renderer.load_font_data(bytes));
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

    /// The slices that should be fetched now to cover `missing`, marked in
    /// flight. Each returned slice is unique.
    ///
    /// Per codepoint, the first locale-preferred covering slice wins
    /// (manifest order breaks ties); if none is locale-preferred, the first
    /// covering slice of any locale. Slices already in flight or loaded are
    /// never returned again, and a slice that has failed
    /// [`MAX_FETCH_ATTEMPTS`] times is permanently skipped — a codepoint
    /// whose only covering slices are exhausted resolves to nothing.
    /// Codepoints no slice covers at all are remembered and never
    /// re-examined.
    pub fn resolve(&mut self, missing: &[char]) -> Vec<&FontSlice> {
        let mut to_fetch: Vec<usize> = Vec::new();

        for &ch in missing {
            if self.unresolvable.contains(&ch) {
                continue;
            }
            let Some(index) = self.slice_for(ch) else {
                self.unresolvable.insert(ch);
                continue;
            };
            match self.states[index] {
                FetchState::Idle => {
                    self.states[index] = FetchState::InFlight { attempts: 1 };
                    to_fetch.push(index);
                }
                FetchState::Failed { attempts } if attempts < MAX_FETCH_ATTEMPTS => {
                    self.states[index] = FetchState::InFlight {
                        attempts: attempts + 1,
                    };
                    to_fetch.push(index);
                }
                // In flight, loaded, or failed past the cap: nothing to start.
                _ => {}
            }
        }

        to_fetch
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

    /// Records the outcome of a fetch started by [`resolve`](Self::resolve),
    /// identified by the slice URL. Unknown URLs and slices not in flight
    /// are ignored.
    pub fn complete(&mut self, url: &str, success: bool) {
        let Some(index) = self.manifest.slices.iter().position(|s| s.url == url) else {
            return;
        };
        if let FetchState::InFlight { attempts } = self.states[index] {
            self.states[index] = if success {
                FetchState::Loaded
            } else {
                FetchState::Failed { attempts }
            };
        }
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

    #[test]
    fn resolves_locale_matching_slice_for_unified_han() {
        let mut zh = FallbackResolver::new(cjk_manifest(), "zh-CN");
        let picked: Vec<_> = zh.resolve(&['你']).iter().map(|s| s.url.clone()).collect();
        assert_eq!(picked, ["sc.0.ttf"]);

        let mut ja = FallbackResolver::new(cjk_manifest(), "ja-JP");
        let picked: Vec<_> = ja.resolve(&['你']).iter().map(|s| s.url.clone()).collect();
        assert_eq!(
            picked,
            ["jp.0.ttf"],
            "same codepoint, Japanese locale → JP slice"
        );
    }

    #[test]
    fn unmatched_locale_falls_back_to_manifest_order() {
        // A Latin-locale user typing CJK: no locale signal, first covering
        // slice in manifest order wins.
        let mut resolver = FallbackResolver::new(cjk_manifest(), "en-US");
        let picked: Vec<_> = resolver
            .resolve(&['你'])
            .iter()
            .map(|s| s.url.clone())
            .collect();
        assert_eq!(picked, ["sc.0.ttf"]);
    }

    #[test]
    fn locale_neutral_slice_matches_any_locale() {
        let mut resolver = FallbackResolver::new(cjk_manifest(), "en-US");
        let picked: Vec<_> = resolver
            .resolve(&['ع'])
            .iter()
            .map(|s| s.url.clone())
            .collect();
        assert_eq!(picked, ["arabic.ttf"]);
    }

    #[test]
    fn one_fetch_per_slice_for_many_codepoints() {
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        let picked = resolver.resolve(&['你', '好', 'あ']);
        assert_eq!(
            picked.len(),
            1,
            "all three codepoints live in the one JP slice"
        );
    }

    #[test]
    fn in_flight_slice_is_not_rerequested() {
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        assert_eq!(resolver.resolve(&['你']).len(), 1);
        assert!(
            resolver.resolve(&['你']).is_empty(),
            "second resolve while the fetch is in flight must start nothing"
        );
    }

    #[test]
    fn loaded_slice_is_never_refetched() {
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        assert_eq!(resolver.resolve(&['你']).len(), 1);
        resolver.complete("jp.0.ttf", true);
        assert!(resolver.resolve(&['你']).is_empty());
    }

    #[test]
    fn failed_slice_retries_up_to_cap_then_stops() {
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        for attempt in 1..=MAX_FETCH_ATTEMPTS {
            assert_eq!(
                resolver.resolve(&['你']).len(),
                1,
                "attempt {attempt} should be allowed"
            );
            resolver.complete("jp.0.ttf", false);
        }
        assert!(
            resolver.resolve(&['你']).is_empty(),
            "after {MAX_FETCH_ATTEMPTS} failures the slice is permanently skipped"
        );
    }

    #[test]
    fn failed_slice_can_succeed_on_retry() {
        let mut resolver = FallbackResolver::new(cjk_manifest(), "ja-JP");
        assert_eq!(resolver.resolve(&['你']).len(), 1);
        resolver.complete("jp.0.ttf", false);
        assert_eq!(
            resolver.resolve(&['你']).len(),
            1,
            "retry after one failure"
        );
        resolver.complete("jp.0.ttf", true);
        assert!(resolver.resolve(&['你']).is_empty());
    }

    #[test]
    fn uncovered_codepoint_is_remembered_as_unresolvable() {
        let mut resolver = FallbackResolver::new(cjk_manifest(), "en-US");
        // Private-use codepoint: no slice can ever cover it.
        assert!(resolver.resolve(&['\u{E000}']).is_empty());
        assert!(resolver.unresolvable.contains(&'\u{E000}'));
        assert!(resolver.resolve(&['\u{E000}']).is_empty());
    }

    #[test]
    fn complete_ignores_unknown_urls_and_idle_slices() {
        let mut resolver = FallbackResolver::new(cjk_manifest(), "en-US");
        resolver.complete("nonsense.ttf", true);
        // Completing a slice that was never requested must not mark it loaded.
        resolver.complete("sc.0.ttf", true);
        assert_eq!(
            resolver.resolve(&['你']).len(),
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
        let picked = resolver.resolve(&['あ']);
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].url, "jp.0.ttf");
    }
}
