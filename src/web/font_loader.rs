//! On-demand font fetching for the web.
//!
//! [`WebFontFallback`] is the browser I/O shim around the platform-neutral
//! [`FallbackEngine`]: the engine decides *what* to fetch (family CSS
//! manifests, then font slices) and when to retry, and this module performs
//! the `fetch()` calls. The renderer drives it at two points in every frame:
//!
//! 1. **Frame start** — [`apply_arrived`](WebFontFallback::apply_arrived)
//!    feeds completed fetches to the engine, loading font bytes into the
//!    compositor before the frame measures text, so its layout and glyphs
//!    render with the new coverage, and starts the retries that have come
//!    due.
//! 2. **Frame end** — [`request_missing`](WebFontFallback::request_missing)
//!    turns the codepoints that just shaped to `.notdef` into fetches.
//!
//! Completed fetches fire a redraw hook, and so does a timer armed for the
//! engine's next retry, so an idle page still paints a font that arrives
//! and still retries one that failed.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_time::Instant;

use crate::compositor::Compositor;
use crate::text::{FallbackEngine, FetchFailure, FetchPlan, FontSliceManifest};

/// A completed network fetch, queued for the next frame.
enum Arrival {
    /// A family CSS manifest.
    Css {
        family: &'static str,
        css: Result<String, FetchFailure>,
    },
    /// Font slice bytes.
    Font {
        url: String,
        bytes: Result<Vec<u8>, FetchFailure>,
    },
}

/// Shared with in-flight fetch futures and the retry timer.
struct LoaderState {
    arrived: Vec<Arrival>,
    /// Wakes the event loop so arrivals get drained by the next frame.
    redraw: Option<Box<dyn Fn()>>,
    /// The retry the armed timer wakes the loop for, while one is armed.
    wake_at: Option<Instant>,
}

/// Browser font-fallback provider: engine bookkeeping plus `fetch()`.
pub struct WebFontFallback {
    engine: FallbackEngine,
    state: Rc<RefCell<LoaderState>>,
}

impl WebFontFallback {
    /// A provider over an explicit slice manifest (self-hosted fonts).
    pub fn with_manifest(manifest: FontSliceManifest, locale: impl Into<String>) -> Self {
        Self::from_engine(FallbackEngine::with_manifest(manifest, locale))
    }

    /// A provider over the default script→family table, materializing its
    /// manifest at runtime from Google Fonts css2 responses.
    pub fn google_fonts(locale: impl Into<String>) -> Self {
        Self::from_engine(FallbackEngine::with_default_families(locale))
    }

    fn from_engine(engine: FallbackEngine) -> Self {
        Self {
            engine,
            state: Rc::new(RefCell::new(LoaderState {
                arrived: Vec::new(),
                redraw: None,
                wake_at: None,
            })),
        }
    }

    /// Sets the hook that wakes the event loop when a fetch completes or a
    /// retry comes due — the renderer installs `window.request_redraw()`
    /// here.
    pub fn set_redraw_hook<F: Fn() + 'static>(&self, hook: F) {
        self.state.borrow_mut().redraw = Some(Box::new(hook));
    }

    /// Drains completed fetches into the engine: font bytes are loaded into
    /// the compositor (running the invalidation cascade), CSS manifests are
    /// parsed and may immediately plan slice fetches, which are started.
    /// Then starts every retry that has come due, and arms the timer for
    /// the next.
    ///
    /// Returns `true` when at least one font was loaded — this frame will
    /// reshape with the new coverage.
    pub fn apply_arrived(&mut self, compositor: &mut Compositor) -> bool {
        let now = Instant::now();
        let arrived: Vec<_> = self.state.borrow_mut().arrived.drain(..).collect();
        let mut any_loaded = false;
        for arrival in arrived {
            match arrival {
                Arrival::Css { family, css } => {
                    let css = css.as_deref().map_err(|&failure| failure);
                    let plan = self.engine.css_arrived(family, css, now);
                    self.execute(plan);
                }
                Arrival::Font { url, bytes } => {
                    let outcome = bytes.and_then(|bytes| load_slice(compositor, &url, &bytes));
                    any_loaded |= outcome.is_ok();
                    self.engine.font_arrived(&url, outcome, now);
                }
            }
        }
        let plan = self.engine.poll(now);
        self.execute(plan);
        self.arm_retry_wake(now);
        any_loaded
    }

    /// Reports codepoints that shaped to `.notdef` and starts whatever the
    /// engine plans (family CSS and/or slice fetches).
    pub fn request_missing(&mut self, missing: &[char]) {
        let plan = self.engine.report_missing(missing, Instant::now());
        self.execute(plan);
    }

    fn execute(&self, plan: FetchPlan) {
        for css in plan.css {
            tracing::info!(family = css.family, "fetching fallback family manifest");
            let state = Rc::clone(&self.state);
            wasm_bindgen_futures::spawn_local(async move {
                let text = match fetch_bytes(&css.url).await {
                    Ok(bytes) => String::from_utf8(bytes).map_err(|_| {
                        tracing::warn!(family = css.family, "css2 response was not UTF-8");
                        FetchFailure::Refused
                    }),
                    Err(error) => {
                        tracing::warn!(family = css.family, %error, "css2 fetch failed");
                        Err(error.failure())
                    }
                };
                push_arrival(
                    &state,
                    Arrival::Css {
                        family: css.family,
                        css: text,
                    },
                );
            });
        }
        for font in plan.fonts {
            tracing::info!(family = %font.family, url = %font.url, "fetching fallback font slice");
            let state = Rc::clone(&self.state);
            wasm_bindgen_futures::spawn_local(async move {
                let bytes = fetch_bytes(&font.url).await.map_err(|error| {
                    tracing::warn!(url = %font.url, %error, "font slice fetch failed");
                    error.failure()
                });
                push_arrival(
                    &state,
                    Arrival::Font {
                        url: font.url,
                        bytes,
                    },
                );
            });
        }
    }

    /// Arms a timer that wakes the event loop when the engine's earliest
    /// retry comes due, so a page with nothing else to draw still retries.
    /// A timer already armed for that moment or earlier covers it.
    fn arm_retry_wake(&self, now: Instant) {
        let Some(at) = self.engine.next_retry() else {
            return;
        };
        if self.state.borrow().wake_at.is_some_and(|armed| armed <= at) {
            return;
        }
        let Some(window) = web_sys::window() else {
            return;
        };
        let state = Rc::clone(&self.state);
        let fire = Closure::once_into_js(move || {
            let mut state = state.borrow_mut();
            if state.wake_at == Some(at) {
                state.wake_at = None;
            }
            if let Some(redraw) = &state.redraw {
                redraw();
            }
        });
        // Rounded up: a timer that fires before the retry is due finds
        // nothing to start.
        let delay_ms = at.saturating_duration_since(now).as_micros().div_ceil(1000);
        let armed = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            fire.unchecked_ref(),
            i32::try_from(delay_ms).unwrap_or(i32::MAX),
        );
        if armed.is_ok() {
            self.state.borrow_mut().wake_at = Some(at);
        }
    }
}

/// Loads fetched slice bytes into the compositor. Bytes it cannot load are
/// refused: fetching them again would get the same bytes.
fn load_slice(compositor: &mut Compositor, url: &str, bytes: &[u8]) -> Result<(), FetchFailure> {
    match compositor.load_font(bytes) {
        Ok(true) => Ok(()),
        Ok(false) => {
            tracing::warn!(%url, "fetched font is malformed or in an unsupported format");
            Err(FetchFailure::Refused)
        }
        Err(error) => {
            tracing::warn!(%url, %error, "fetched font could not be loaded");
            Err(FetchFailure::Refused)
        }
    }
}

/// Queues an arrival and fires the redraw hook (failures must reach the
/// engine too, so the hook fires either way).
fn push_arrival(state: &Rc<RefCell<LoaderState>>, arrival: Arrival) {
    let mut state = state.borrow_mut();
    state.arrived.push(arrival);
    if let Some(redraw) = &state.redraw {
        redraw();
    }
}

/// Why a `fetch()` produced no body.
#[derive(Debug)]
enum FetchError {
    /// The page has no `window` to fetch through.
    NoWindow,
    /// The request never completed: offline, DNS, CORS, or a dropped
    /// connection.
    Network,
    /// `fetch()` resolved to something other than a `Response`.
    NotAResponse,
    /// The server answered with this non-2xx status.
    Status(u16),
    /// The response body could not be read to its end.
    Body,
}

impl FetchError {
    /// Whether fetching again could succeed.
    fn failure(&self) -> FetchFailure {
        match *self {
            Self::Network | Self::Body => FetchFailure::Transient,
            Self::Status(status) => FetchFailure::from_http_status(status),
            Self::NoWindow | Self::NotAResponse => FetchFailure::Refused,
        }
    }
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoWindow => f.write_str("no window"),
            Self::Network => f.write_str("network error"),
            Self::NotAResponse => f.write_str("not a Response"),
            Self::Status(status) => write!(f, "HTTP {status}"),
            Self::Body => f.write_str("body read failed"),
        }
    }
}

/// Fetches raw bytes from a URL via the browser's `fetch()`.
async fn fetch_bytes(url: &str) -> Result<Vec<u8>, FetchError> {
    use wasm_bindgen_futures::JsFuture;

    let window = web_sys::window().ok_or(FetchError::NoWindow)?;
    let response = JsFuture::from(window.fetch_with_str(url))
        .await
        .map_err(|_| FetchError::Network)?;
    let response: web_sys::Response = response.dyn_into().map_err(|_| FetchError::NotAResponse)?;
    if !response.ok() {
        return Err(FetchError::Status(response.status()));
    }
    let body = response.array_buffer().map_err(|_| FetchError::Body)?;
    let buffer = JsFuture::from(body).await.map_err(|_| FetchError::Body)?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn fetch_error_failure_classification_and_display() {
        assert_eq!(FetchError::Network.failure(), FetchFailure::Transient);
        assert_eq!(FetchError::Body.failure(), FetchFailure::Transient);
        assert_eq!(FetchError::NoWindow.failure(), FetchFailure::Refused);
        assert_eq!(FetchError::NotAResponse.failure(), FetchFailure::Refused);
        assert_eq!(
            FetchError::Status(503).failure(),
            FetchFailure::from_http_status(503)
        );
        assert_eq!(
            FetchError::Status(404).failure(),
            FetchFailure::from_http_status(404)
        );

        assert_eq!(FetchError::NoWindow.to_string(), "no window");
        assert_eq!(FetchError::Network.to_string(), "network error");
        assert_eq!(FetchError::NotAResponse.to_string(), "not a Response");
        assert_eq!(FetchError::Status(429).to_string(), "HTTP 429");
        assert_eq!(FetchError::Body.to_string(), "body read failed");
    }

    #[wasm_bindgen_test]
    fn push_arrival_queues_item_and_invokes_redraw_hook() {
        let fallback = WebFontFallback::google_fonts("en-US");
        let wakes = Rc::new(Cell::new(0u32));
        let counted = Rc::clone(&wakes);
        fallback.set_redraw_hook(move || counted.set(counted.get() + 1));

        push_arrival(
            &fallback.state,
            Arrival::Font {
                url: "https://example.invalid/slice.woff2".to_string(),
                bytes: Err(FetchFailure::Transient),
            },
        );

        assert_eq!(wakes.get(), 1);
        assert_eq!(fallback.state.borrow().arrived.len(), 1);
    }

    #[wasm_bindgen_test]
    fn apply_arrived_drains_failed_and_malformed_arrivals_without_loading() {
        let mut comp = Compositor::create_empty(200, 100, 1.0);
        let mut fallback = WebFontFallback::google_fonts("en-US");

        // Malformed font bytes and failed CSS arrival should drain cleanly and return false.
        push_arrival(
            &fallback.state,
            Arrival::Font {
                url: "https://example.invalid/bad.woff2".to_string(),
                bytes: Ok(vec![0, 1, 2, 3]),
            },
        );
        push_arrival(
            &fallback.state,
            Arrival::Css {
                family: "Noto Sans",
                css: Err(FetchFailure::Refused),
            },
        );

        let loaded = fallback.apply_arrived(&mut comp);
        assert!(!loaded);
        assert!(fallback.state.borrow().arrived.is_empty());
    }
}
