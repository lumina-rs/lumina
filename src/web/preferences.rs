//! Browser readers for the user's display preferences: each axis is a CSS
//! media query.

use crate::api::{ColorScheme, MotionPreference};

pub(crate) fn color_scheme() -> ColorScheme {
    if matches("(prefers-color-scheme: dark)") {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    }
}

pub(crate) fn motion() -> MotionPreference {
    if matches("(prefers-reduced-motion: reduce)") {
        MotionPreference::Reduce
    } else {
        MotionPreference::NoPreference
    }
}

/// Whether the page's window matches `query`; `false` without a window or
/// where the browser does not know the query.
fn matches(query: &str) -> bool {
    web_sys::window()
        .and_then(|window| window.match_media(query).ok().flatten())
        .is_some_and(|list| list.matches())
}
