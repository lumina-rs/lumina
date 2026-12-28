//! Browser readers for the user's display preferences: media queries for
//! colour scheme, motion, transparency and contrast, and the root element's
//! computed `font-size` relative to the browser's `16px` default for
//! `text_scale`. Browsers do not expose a side-effect-free OS accent colour
//! API, so `accent_color` reads as `None`.

use std::cell::Cell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

use crate::api::{
    ColorScheme, ContrastPreference, MotionPreference, SystemPreferences, TransparencyPreference,
};

const DARK: &str = "(prefers-color-scheme: dark)";
const REDUCED_MOTION: &str = "(prefers-reduced-motion: reduce)";
const REDUCED_TRANSPARENCY: &str = "(prefers-reduced-transparency: reduce)";
const MORE_CONTRAST: &str = "(prefers-contrast: more)";
const LESS_CONTRAST: &str = "(prefers-contrast: less)";

/// Standard browser default root font size in CSS pixels.
const BROWSER_DEFAULT_ROOT_FONT_PX: f32 = 16.0;

/// Every query a reader asks: a change to any of them may change a reading.
const QUERIES: [&str; 5] = [
    DARK,
    REDUCED_MOTION,
    REDUCED_TRANSPARENCY,
    MORE_CONTRAST,
    LESS_CONTRAST,
];

pub(crate) fn detect() -> SystemPreferences {
    SystemPreferences::new()
        .with_color_scheme(color_scheme())
        .with_motion(motion())
        .with_transparency(transparency())
        .with_contrast(contrast())
        .with_text_scale(text_scale())
}

fn text_scale() -> f32 {
    let Some(window) = web_sys::window() else {
        return 1.0;
    };
    let Some(root) = window.document().and_then(|doc| doc.document_element()) else {
        return 1.0;
    };
    let Some(style) = window.get_computed_style(&root).ok().flatten() else {
        return 1.0;
    };
    let Ok(font_size) = style.get_property_value("font-size") else {
        return 1.0;
    };
    parse_css_font_size_scale(&font_size)
}

fn parse_css_font_size_scale(css_value: &str) -> f32 {
    let Some(px) = css_value
        .trim()
        .strip_suffix("px")
        .and_then(|n| n.trim().parse::<f32>().ok())
    else {
        return 1.0;
    };
    crate::api::sanitize_text_scale(px / BROWSER_DEFAULT_ROOT_FONT_PX)
}

fn color_scheme() -> ColorScheme {
    if matches(DARK) {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    }
}

fn motion() -> MotionPreference {
    if matches(REDUCED_MOTION) {
        MotionPreference::Reduce
    } else {
        MotionPreference::NoPreference
    }
}

/// A browser that does not know `prefers-reduced-transparency` matches it
/// never, which reads as no preference.
fn transparency() -> TransparencyPreference {
    if matches(REDUCED_TRANSPARENCY) {
        TransparencyPreference::Reduce
    } else {
        TransparencyPreference::NoPreference
    }
}

/// `prefers-contrast: custom` (a forced palette the browser cannot place as
/// more or less) reads as no preference.
fn contrast() -> ContrastPreference {
    if matches(MORE_CONTRAST) {
        ContrastPreference::More
    } else if matches(LESS_CONTRAST) {
        ContrastPreference::Less
    } else {
        ContrastPreference::NoPreference
    }
}

/// Whether the page's window matches `query`; `false` without a window or
/// where the browser does not know the query.
fn matches(query: &str) -> bool {
    web_sys::window()
        .and_then(|window| window.match_media(query).ok().flatten())
        .is_some_and(|list| list.matches())
}

/// Listens to every query the readers ask (plus `window` `resize` for root
/// font-size / zoom updates), notes when one changes, and calls `wake` so a
/// page that is not drawing draws again and reads the change. Dropping it
/// removes its listeners.
pub(crate) struct PreferenceWatcher {
    window: web_sys::Window,
    lists: Vec<web_sys::MediaQueryList>,
    on_change: Closure<dyn FnMut()>,
    changed: Rc<Cell<bool>>,
}

impl PreferenceWatcher {
    /// `None` without a window to ask.
    pub(crate) fn new(wake: impl Fn() + 'static) -> Option<Self> {
        let window = web_sys::window()?;
        let changed = Rc::new(Cell::new(false));
        let noted = Rc::clone(&changed);
        let on_change = Closure::<dyn FnMut()>::new(move || {
            noted.set(true);
            wake();
        });
        let lists: Vec<_> = QUERIES
            .iter()
            .filter_map(|query| window.match_media(query).ok().flatten())
            .collect();
        for list in &lists {
            if let Err(error) =
                list.add_event_listener_with_callback("change", on_change.as_ref().unchecked_ref())
            {
                tracing::warn!(query = %list.media(), ?error, "a preference change will go unnoticed");
            }
        }
        if let Err(error) =
            window.add_event_listener_with_callback("resize", on_change.as_ref().unchecked_ref())
        {
            tracing::warn!(
                ?error,
                "a browser text-scale resize change will go unnoticed"
            );
        }
        Some(Self {
            window,
            lists,
            on_change,
            changed,
        })
    }

    /// Whether a query changed since the last call.
    pub(crate) fn take_change(&self) -> bool {
        self.changed.replace(false)
    }
}

impl Drop for PreferenceWatcher {
    fn drop(&mut self) {
        let _ = self
            .window
            .remove_event_listener_with_callback("resize", self.on_change.as_ref().unchecked_ref());
        for list in &self.lists {
            let _ = list.remove_event_listener_with_callback(
                "change",
                self.on_change.as_ref().unchecked_ref(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen::JsValue;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    /// Replaces `window.matchMedia` for the readers' queries with lists the
    /// test controls, each an `EventTarget` with a settable `matches`; every
    /// other query reaches the browser's own. Restored on drop.
    struct StubbedQueries {
        original: JsValue,
        lists: js_sys::Object,
    }

    impl StubbedQueries {
        fn install() -> Self {
            let window = web_sys::window().unwrap();
            let original = js_sys::Reflect::get(&window, &"matchMedia".into()).unwrap();
            let lists = js_sys::Object::new();
            for query in QUERIES {
                let list = web_sys::EventTarget::new().unwrap();
                js_sys::Reflect::set(&list, &"matches".into(), &false.into()).unwrap();
                js_sys::Reflect::set(&list, &"media".into(), &query.into()).unwrap();
                js_sys::Reflect::set(&lists, &query.into(), &list).unwrap();
            }
            let stub = js_sys::Function::new_with_args(
                "lists, original",
                "return (query) => lists[query] ?? original.call(window, query);",
            )
            .call2(&JsValue::NULL, &lists, &original)
            .unwrap();
            js_sys::Reflect::set(&window, &"matchMedia".into(), &stub).unwrap();
            Self { original, lists }
        }

        fn list(&self, query: &str) -> web_sys::EventTarget {
            js_sys::Reflect::get(&self.lists, &query.into())
                .unwrap()
                .unchecked_into()
        }

        fn set(&self, query: &str, matches: bool) {
            js_sys::Reflect::set(&self.list(query), &"matches".into(), &matches.into()).unwrap();
        }

        fn change(&self, query: &str) {
            let event = web_sys::Event::new("change").unwrap();
            self.list(query).dispatch_event(&event).unwrap();
        }
    }

    impl Drop for StubbedQueries {
        fn drop(&mut self) {
            let window = web_sys::window().unwrap();
            js_sys::Reflect::set(&window, &"matchMedia".into(), &self.original).unwrap();
        }
    }

    #[wasm_bindgen_test]
    fn each_query_reads_its_own_axis() {
        let queries = StubbedQueries::install();
        assert_eq!(
            crate::SystemPreferences::detect(),
            crate::SystemPreferences::default()
        );

        queries.set(DARK, true);
        assert_eq!(color_scheme(), ColorScheme::Dark);
        queries.set(REDUCED_MOTION, true);
        assert_eq!(motion(), MotionPreference::Reduce);
        queries.set(REDUCED_TRANSPARENCY, true);
        assert_eq!(transparency(), TransparencyPreference::Reduce);
        queries.set(LESS_CONTRAST, true);
        assert_eq!(contrast(), ContrastPreference::Less);
        queries.set(MORE_CONTRAST, true);
        queries.set(LESS_CONTRAST, false);
        assert_eq!(contrast(), ContrastPreference::More);
    }

    #[wasm_bindgen_test]
    fn a_change_to_any_query_is_noted_once_and_wakes_the_page() {
        let queries = StubbedQueries::install();
        let wakes = Rc::new(Cell::new(0));
        let counted = Rc::clone(&wakes);
        let watcher = PreferenceWatcher::new(move || counted.set(counted.get() + 1)).unwrap();
        assert!(!watcher.take_change());

        for (i, query) in QUERIES.iter().enumerate() {
            queries.change(query);
            assert_eq!(wakes.get(), i + 1, "{query} wakes the page");
            assert!(watcher.take_change(), "{query} is noted");
            assert!(!watcher.take_change(), "{query} is noted once");
        }
    }

    #[wasm_bindgen_test]
    fn css_font_size_parses_to_sanitized_scale() {
        assert_eq!(parse_css_font_size_scale("16px"), 1.0);
        assert_eq!(parse_css_font_size_scale("24px"), 1.5);
        assert_eq!(parse_css_font_size_scale("12px"), 0.75);
        assert_eq!(parse_css_font_size_scale("4px"), crate::api::MIN_TEXT_SCALE);
        assert_eq!(
            parse_css_font_size_scale("96px"),
            crate::api::MAX_TEXT_SCALE
        );
        assert_eq!(parse_css_font_size_scale("0px"), 1.0);
        assert_eq!(parse_css_font_size_scale("medium"), 1.0);
    }

    /// A dropped watcher takes its listeners with it. One left behind would
    /// call a dropped closure, which throws on every later change.
    #[wasm_bindgen_test]
    fn a_dropped_watcher_leaves_no_listener_behind() {
        let queries = StubbedQueries::install();
        let wakes = Rc::new(Cell::new(0));
        let counted = Rc::clone(&wakes);
        drop(PreferenceWatcher::new(move || counted.set(counted.get() + 1)).unwrap());

        let window = web_sys::window().unwrap();
        let errors = Rc::new(Cell::new(0));
        let reported = Rc::clone(&errors);
        let on_error = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
            event.prevent_default();
            reported.set(reported.get() + 1);
        });
        window
            .add_event_listener_with_callback("error", on_error.as_ref().unchecked_ref())
            .unwrap();
        for query in QUERIES {
            queries.change(query);
        }
        window
            .remove_event_listener_with_callback("error", on_error.as_ref().unchecked_ref())
            .unwrap();

        assert_eq!(wakes.get(), 0);
        assert_eq!(
            errors.get(),
            0,
            "a change reached a dropped watcher's listener"
        );
    }
}
