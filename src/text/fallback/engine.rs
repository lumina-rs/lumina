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
//! family's CSS is idle or in flight. Once the family is *settled* — CSS
//! parsed into slices, permanently failed, or no family covers the
//! codepoint at all — the codepoint is handed to the [`FallbackResolver`]
//! exactly once, which owns its fate from then on (slice fetch states, or
//! the unresolvable set). Re-reports of a handed-over codepoint are safely
//! re-absorbed by the resolver's dedup.

use std::collections::{BTreeSet, HashSet};

use super::css::{css2_url, parse_css2_slices};
use super::families::{DEFAULT_FAMILIES, FallbackFamily, family_for};
use super::{FallbackResolver, FetchState, FontSliceManifest, MAX_FETCH_ATTEMPTS};

/// A family CSS manifest to fetch (expect UTF-8 CSS text).
#[derive(Debug, Clone, PartialEq, Eq)]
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
pub struct FontFetch {
    /// Family the slice belongs to, for logging.
    pub family: String,
    /// The slice URL — echo it back in [`FallbackEngine::font_arrived`].
    pub url: String,
}

/// What the caller should fetch right now. Both lists are deduplicated and
/// already marked in-flight; executing a plan twice would double-fetch.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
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

    /// Feeds codepoints that shaped to `.notdef`; returns what to fetch.
    pub fn report_missing(&mut self, chars: &[char]) -> FetchPlan {
        self.pending.extend(chars.iter().copied());
        self.process()
    }

    /// Records a family CSS fetch outcome. `css` is `None` on network
    /// failure; a response that parses to zero slices also counts as a
    /// failure (retried up to the cap). Unknown family names are ignored.
    pub fn css_arrived(&mut self, family: &str, css: Option<&str>) -> FetchPlan {
        let Some(index) = self.families.iter().position(|f| f.name == family) else {
            return FetchPlan::default();
        };
        let FetchState::InFlight { attempts } = self.family_states[index] else {
            return FetchPlan::default();
        };

        let slices = css.map(|css| {
            let family = &self.families[index];
            let locales: Vec<String> = family.locales.iter().map(|s| s.to_string()).collect();
            parse_css2_slices(css, family.name, &locales)
        });

        match slices {
            Some(slices) if !slices.is_empty() => {
                self.resolver.extend_manifest(slices);
                self.family_states[index] = FetchState::Loaded;
            }
            _ => {
                self.family_states[index] = FetchState::Failed { attempts };
            }
        }
        self.process()
    }

    /// Records a slice fetch outcome: `loaded` is whether the bytes were
    /// fetched *and* accepted by `load_font`.
    pub fn font_arrived(&mut self, url: &str, loaded: bool) {
        self.resolver.complete(url, loaded);
    }

    /// Advances every pending codepoint as far as current state allows.
    fn process(&mut self) -> FetchPlan {
        let mut plan = FetchPlan::default();
        let mut settled: Vec<char> = Vec::new();
        let mut families_to_start: Vec<usize> = Vec::new();

        for &ch in &self.pending {
            match family_for(self.families, ch, &self.locale) {
                // No family owns the block — the resolver gives the verdict
                // (a manifest slice, or unresolvable).
                None => settled.push(ch),
                Some(index) => match self.family_states[index] {
                    FetchState::Loaded => settled.push(ch),
                    FetchState::Failed { attempts } if attempts >= MAX_FETCH_ATTEMPTS => {
                        settled.push(ch);
                    }
                    FetchState::Idle | FetchState::Failed { .. } => {
                        families_to_start.push(index);
                    }
                    FetchState::InFlight { .. } => {}
                },
            }
        }

        let mut started: HashSet<usize> = HashSet::new();
        for index in families_to_start {
            if !started.insert(index) {
                continue;
            }
            let attempts = match self.family_states[index] {
                FetchState::Failed { attempts } => attempts + 1,
                _ => 1,
            };
            self.family_states[index] = FetchState::InFlight { attempts };
            let family = &self.families[index];
            plan.css.push(CssFetch {
                family: family.name,
                url: css2_url(family.name),
            });
        }

        for ch in &settled {
            self.pending.remove(ch);
        }
        for slice in self.resolver.resolve(&settled) {
            plan.fonts.push(FontFetch {
                family: slice.family.clone(),
                url: slice.url.clone(),
            });
        }

        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::fallback::FontSlice;

    fn sc_css(url: &str) -> String {
        format!("@font-face {{ src: url({url}) format('woff2'); unicode-range: U+4E00-9FFF; }}")
    }

    #[test]
    fn two_stage_flow_css_then_slice() {
        let mut engine = FallbackEngine::with_default_families("en-US");

        // Stage 1: missing Han codepoint → fetch the SC family CSS.
        let plan = engine.report_missing(&['你']);
        assert_eq!(plan.css.len(), 1);
        assert_eq!(plan.css[0].family, "Noto Sans SC");
        assert_eq!(
            plan.css[0].url,
            "https://fonts.googleapis.com/css2?family=Noto+Sans+SC&display=swap"
        );
        assert!(plan.fonts.is_empty(), "no slices known yet");

        // Re-report while CSS is in flight: nothing new.
        assert!(engine.report_missing(&['你']).is_empty());

        // Stage 2: CSS arrives → the covering slice is fetched.
        let plan = engine.css_arrived("Noto Sans SC", Some(&sc_css("https://g/sc.0.woff2")));
        assert!(plan.css.is_empty());
        assert_eq!(plan.fonts.len(), 1);
        assert_eq!(plan.fonts[0].url, "https://g/sc.0.woff2");

        // Font arrives and loads: the codepoint is done — silence.
        engine.font_arrived("https://g/sc.0.woff2", true);
        assert!(engine.report_missing(&['你']).is_empty());
    }

    #[test]
    fn locale_routes_han_to_the_right_family() {
        let mut engine = FallbackEngine::with_default_families("ja-JP");
        let plan = engine.report_missing(&['你']);
        assert_eq!(plan.css[0].family, "Noto Sans JP");
    }

    #[test]
    fn mixed_scripts_fetch_multiple_families_at_once() {
        // A zh-CN user typing Han + kana: Han → SC, kana → JP (kana blocks
        // exist only under JP), in one plan.
        let mut engine = FallbackEngine::with_default_families("zh-CN");
        let plan = engine.report_missing(&['你', 'あ']);
        let mut families: Vec<_> = plan.css.iter().map(|c| c.family).collect();
        families.sort_unstable();
        assert_eq!(families, ["Noto Sans JP", "Noto Sans SC"]);
    }

    #[test]
    fn css_failure_retries_then_exhausts() {
        let mut engine = FallbackEngine::with_default_families("en-US");
        assert_eq!(engine.report_missing(&['你']).css.len(), 1);

        // Failures 1 and 2 auto-retry in the returned plan.
        assert_eq!(engine.css_arrived("Noto Sans SC", None).css.len(), 1);
        assert_eq!(engine.css_arrived("Noto Sans SC", None).css.len(), 1);
        // Third failure exhausts the family; the codepoint drops through to
        // the (empty) resolver and resolves to nothing.
        let plan = engine.css_arrived("Noto Sans SC", None);
        assert!(plan.is_empty());
        // And stays silent — no fetch storm.
        assert!(engine.report_missing(&['你']).is_empty());
    }

    #[test]
    fn empty_css_counts_as_failure() {
        let mut engine = FallbackEngine::with_default_families("en-US");
        let _ = engine.report_missing(&['你']);
        let plan = engine.css_arrived("Noto Sans SC", Some("/* no faces */"));
        assert_eq!(plan.css.len(), 1, "unusable CSS retries like a failure");
    }

    #[test]
    fn unknown_or_idle_family_css_is_ignored() {
        let mut engine = FallbackEngine::with_default_families("en-US");
        assert!(engine.css_arrived("Nonsense", Some("x")).is_empty());
        // Never requested → ignored even though the family exists.
        assert!(
            engine
                .css_arrived("Noto Sans SC", Some(&sc_css("https://g/a.woff2")))
                .is_empty()
        );
    }

    #[test]
    fn slice_load_failure_is_retried_on_rereport() {
        let mut engine = FallbackEngine::with_default_families("en-US");
        let _ = engine.report_missing(&['你']);
        let plan = engine.css_arrived("Noto Sans SC", Some(&sc_css("https://g/sc.0.woff2")));
        assert_eq!(plan.fonts.len(), 1);

        engine.font_arrived("https://g/sc.0.woff2", false);
        // The codepoint was handed to the resolver; a re-report retries the
        // failed slice through the resolver's own cap.
        let plan = engine.report_missing(&['你']);
        assert_eq!(plan.fonts.len(), 1);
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
        let plan = engine.report_missing(&['你']);
        assert!(plan.css.is_empty());
        assert_eq!(plan.fonts.len(), 1);
        assert_eq!(plan.fonts[0].url, "https://self.hosted/han.woff2");
    }

    #[test]
    fn uncovered_codepoint_resolves_to_nothing_quietly() {
        let mut engine = FallbackEngine::with_default_families("en-US");
        assert!(engine.report_missing(&['\u{E000}']).is_empty());
        assert!(engine.report_missing(&['\u{E000}']).is_empty());
    }

    #[test]
    fn one_css_fetch_covers_many_codepoints() {
        let mut engine = FallbackEngine::with_default_families("en-US");
        let plan = engine.report_missing(&['你', '好', '世', '界']);
        assert_eq!(plan.css.len(), 1, "four Han codepoints, one SC CSS fetch");
    }
}
