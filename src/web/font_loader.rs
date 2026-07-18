//! On-demand font fetching for the web.
//!
//! [`WebFontFallback`] is the browser I/O shim around the platform-neutral
//! [`FallbackEngine`]: the engine decides *what* to fetch (family CSS
//! manifests, then font slices) and this module performs the `fetch()`
//! calls. The renderer drives it at two points in every frame:
//!
//! 1. **Frame start** — [`apply_arrived`](WebFontFallback::apply_arrived)
//!    feeds completed fetches to the engine, loading font bytes into the
//!    compositor so text renders with the new coverage in the same frame.
//! 2. **Frame end** — [`request_missing`](WebFontFallback::request_missing)
//!    turns the codepoints that just shaped to `.notdef` into fetches.
//!
//! Completed fetches fire a redraw hook, so a font arriving while the app
//! is idle still gets painted.

use std::cell::RefCell;
use std::rc::Rc;

use crate::compositor::Compositor;
use crate::text::{FallbackEngine, FetchPlan, FontSliceManifest};

/// A completed network fetch, queued for the next frame.
enum Arrival {
    /// A family CSS manifest; `None` on network failure.
    Css {
        family: &'static str,
        css: Option<String>,
    },
    /// Font slice bytes; `None` on network failure.
    Font { url: String, bytes: Option<Vec<u8>> },
}

/// Shared with in-flight fetch futures.
struct LoaderState {
    arrived: Vec<Arrival>,
    /// Wakes the event loop so arrivals get drained by the next frame.
    redraw: Option<Box<dyn Fn()>>,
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
            })),
        }
    }

    /// Sets the hook that wakes the event loop when a fetch completes —
    /// the renderer installs `window.request_redraw()` here.
    pub fn set_redraw_hook<F: Fn() + 'static>(&self, hook: F) {
        self.state.borrow_mut().redraw = Some(Box::new(hook));
    }

    /// Drains completed fetches into the engine: font bytes are loaded into
    /// the compositor (running the invalidation cascade), CSS manifests are
    /// parsed and may immediately plan slice fetches, which are started.
    ///
    /// Returns `true` when at least one font was loaded — this frame will
    /// reshape with the new coverage.
    pub fn apply_arrived(&mut self, compositor: &mut Compositor) -> bool {
        let arrived: Vec<_> = self.state.borrow_mut().arrived.drain(..).collect();
        let mut any_loaded = false;
        for arrival in arrived {
            match arrival {
                Arrival::Css { family, css } => {
                    let plan = self.engine.css_arrived(family, css.as_deref());
                    self.execute(plan);
                }
                Arrival::Font { url, bytes } => {
                    let loaded = match bytes {
                        Some(bytes) => compositor
                            .load_font(&bytes)
                            .inspect_err(|error| {
                                tracing::warn!(%url, %error, "fetched font could not be loaded");
                            })
                            .unwrap_or(false),
                        None => false,
                    };
                    self.engine.font_arrived(&url, loaded);
                    any_loaded |= loaded;
                }
            }
        }
        any_loaded
    }

    /// Reports codepoints that shaped to `.notdef` and starts whatever the
    /// engine plans (family CSS and/or slice fetches).
    pub fn request_missing(&mut self, missing: &[char]) {
        let plan = self.engine.report_missing(missing);
        self.execute(plan);
    }

    fn execute(&self, plan: FetchPlan) {
        for css in plan.css {
            tracing::info!(family = css.family, "fetching fallback family manifest");
            let state = Rc::clone(&self.state);
            wasm_bindgen_futures::spawn_local(async move {
                let text = match fetch_bytes(&css.url).await {
                    Ok(bytes) => match String::from_utf8(bytes) {
                        Ok(text) => Some(text),
                        Err(_) => {
                            tracing::warn!(family = css.family, "css2 response was not UTF-8");
                            None
                        }
                    },
                    Err(error) => {
                        tracing::warn!(family = css.family, %error, "css2 fetch failed");
                        None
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
                let bytes = fetch_bytes(&font.url)
                    .await
                    .inspect_err(
                        |error| tracing::warn!(url = %font.url, %error, "font slice fetch failed"),
                    )
                    .ok();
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

/// Fetches raw bytes from a URL via the browser's `fetch()`.
async fn fetch_bytes(url: &str) -> Result<Vec<u8>, &'static str> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    let window = web_sys::window().ok_or("no window")?;
    let response = JsFuture::from(window.fetch_with_str(url))
        .await
        .map_err(|_| "network error")?;
    let response: web_sys::Response = response.dyn_into().map_err(|_| "not a Response")?;
    if !response.ok() {
        return Err("http error status");
    }
    let buffer = JsFuture::from(response.array_buffer().map_err(|_| "no body")?)
        .await
        .map_err(|_| "body read failed")?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec())
}
