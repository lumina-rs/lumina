//! Parser for Google Fonts css2 responses.
//!
//! `fonts.googleapis.com/css2?family=...` answers a browser user agent with
//! `@font-face` blocks that are exactly our slice schema: a `src: url(...)`
//! plus a `unicode-range:` list. This module turns that CSS text into
//! [`FontSlice`]s. It is not a CSS parser — it understands precisely the
//! line-oriented shape css2 emits, and ignores everything it doesn't
//! recognize (a block without a URL or range contributes nothing).

use std::ops::RangeInclusive;

use super::FontSlice;

/// Parses a css2 response into slices for `family`.
///
/// `family` and `locales` are taken from the requesting fallback family —
/// not from the CSS `font-family:` line — so Han-unification locale tags
/// survive the round trip (slices fetched for "Noto Sans JP" stay tagged
/// `ja` no matter how the CSS spells the family).
pub fn parse_css2_slices(css: &str, family: &str, locales: &[String]) -> Vec<FontSlice> {
    css.split("@font-face")
        .skip(1) // text before the first block
        .filter_map(|block| {
            // Blocks end at `}`; content after it belongs to the next split.
            let block = block.split('}').next()?;
            let url = extract_url(block)?;
            let ranges = extract_unicode_ranges(block)?;
            Some(FontSlice {
                family: family.to_string(),
                locales: locales.to_vec(),
                ranges,
                url,
            })
        })
        .collect()
}

/// The `url(...)` from a `src:` declaration.
fn extract_url(block: &str) -> Option<String> {
    let start = block.find("url(")? + "url(".len();
    let rest = &block[start..];
    let end = rest.find(')')?;
    let url = rest[..end].trim().trim_matches(['\'', '"']);
    (!url.is_empty()).then(|| url.to_string())
}

/// Every codepoint range from a `unicode-range:` declaration.
fn extract_unicode_ranges(block: &str) -> Option<Vec<RangeInclusive<u32>>> {
    let start = block.find("unicode-range:")? + "unicode-range:".len();
    let rest = &block[start..];
    let end = rest.find(';').unwrap_or(rest.len());
    let ranges: Vec<_> = rest[..end]
        .split(',')
        .filter_map(parse_unicode_range_token)
        .collect();
    (!ranges.is_empty()).then_some(ranges)
}

/// One `unicode-range` token: `U+4E00-9FFF`, `U+25EE8`, or wildcard `U+30??`
/// (each `?` spans a full hex digit, per CSS Fonts §4.5).
fn parse_unicode_range_token(token: &str) -> Option<RangeInclusive<u32>> {
    let token = token.trim();
    let hex = token
        .strip_prefix("U+")
        .or_else(|| token.strip_prefix("u+"))?;

    if let Some((lo, hi)) = hex.split_once('-') {
        let lo = u32::from_str_radix(lo, 16).ok()?;
        let hi = u32::from_str_radix(hi, 16).ok()?;
        (lo <= hi).then_some(lo..=hi)
    } else if hex.contains('?') {
        let lo = u32::from_str_radix(&hex.replace('?', "0"), 16).ok()?;
        let hi = u32::from_str_radix(&hex.replace('?', "F"), 16).ok()?;
        Some(lo..=hi)
    } else {
        let v = u32::from_str_radix(hex, 16).ok()?;
        Some(v..=v)
    }
}

/// The css2 request URL for a family, asking for the swap display policy —
/// tofu-then-swap is this pipeline's whole model.
pub fn css2_url(family: &str) -> String {
    format!(
        "https://fonts.googleapis.com/css2?family={}&display=swap",
        family.replace(' ', "+")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verbatim shape of a real css2 response (two blocks from
    /// Noto Sans JP, abbreviated ranges).
    const REAL_SHAPE: &str = r"/* [0] */
@font-face {
  font-family: 'Noto Sans JP';
  font-style: normal;
  font-weight: 400;
  font-display: swap;
  src: url(https://fonts.gstatic.com/s/notosansjp/v56/abc.0.woff2) format('woff2');
  unicode-range: U+25ee8, U+25f23, U+26ff6-26ff8, U+2f9f4;
}
/* [1] */
@font-face {
  font-family: 'Noto Sans JP';
  font-style: normal;
  font-weight: 400;
  font-display: swap;
  src: url(https://fonts.gstatic.com/s/notosansjp/v56/abc.1.woff2) format('woff2');
  unicode-range: U+1f235-1f23b, U+30??;
}
";

    #[test]
    fn parses_real_css2_shape() {
        let slices = parse_css2_slices(REAL_SHAPE, "Noto Sans JP", &["ja".to_string()]);
        assert_eq!(slices.len(), 2);
        assert_eq!(
            slices[0].url,
            "https://fonts.gstatic.com/s/notosansjp/v56/abc.0.woff2"
        );
        assert_eq!(
            slices[0].ranges,
            vec![
                0x25EE8..=0x25EE8,
                0x25F23..=0x25F23,
                0x26FF6..=0x26FF8,
                0x2F9F4..=0x2F9F4
            ]
        );
        assert_eq!(slices[0].family, "Noto Sans JP");
        assert_eq!(slices[0].locales, vec!["ja".to_string()]);
    }

    #[test]
    fn wildcard_token_expands_to_full_hex_span() {
        let slices = parse_css2_slices(REAL_SHAPE, "Noto Sans JP", &[]);
        assert_eq!(slices[1].ranges[1], 0x3000..=0x30FF);
    }

    #[test]
    fn quoted_urls_and_case_insensitive_prefix() {
        let css = "@font-face { src: url(\"https://x/y.woff2\"); unicode-range: u+41-5a; }";
        let slices = parse_css2_slices(css, "X", &[]);
        assert_eq!(slices.len(), 1);
        assert_eq!(slices[0].url, "https://x/y.woff2");
        assert_eq!(slices[0].ranges, vec![0x41..=0x5A]);
    }

    #[test]
    fn blocks_missing_url_or_range_are_skipped() {
        let css = "@font-face { font-family: 'A'; unicode-range: U+41; }\n\
                   @font-face { src: url(https://x/a.woff2); }\n\
                   @font-face { src: url(https://x/b.woff2); unicode-range: U+42; }";
        let slices = parse_css2_slices(css, "X", &[]);
        assert_eq!(slices.len(), 1);
        assert_eq!(slices[0].url, "https://x/b.woff2");
    }

    #[test]
    fn malformed_tokens_are_dropped_not_fatal() {
        let css = "@font-face { src: url(https://x/a.woff2); \
                   unicode-range: U+GGGG, U+50-40, U+41; }";
        let slices = parse_css2_slices(css, "X", &[]);
        assert_eq!(slices[0].ranges, vec![0x41..=0x41]);
    }

    #[test]
    fn empty_and_garbage_css_yield_nothing() {
        assert!(parse_css2_slices("", "X", &[]).is_empty());
        assert!(parse_css2_slices("body { color: red }", "X", &[]).is_empty());
    }

    #[test]
    fn css2_url_encodes_spaces() {
        assert_eq!(
            css2_url("Noto Sans JP"),
            "https://fonts.googleapis.com/css2?family=Noto+Sans+JP&display=swap"
        );
    }
}
