//! On-demand font fetching for the web.
//!
//! [`WebFontFallback`] is the browser provider for the font-fallback
//! pipeline: it pairs the platform-neutral [`FallbackResolver`] (which
//! slices to fetch, dedup, retry caps) with `fetch()`-based downloading.
//! The renderer drives it at two points in every frame:
//!
//! 1. **Frame start** — [`apply_arrived`](WebFontFallback::apply_arrived)
//!    loads any fetched bytes into the compositor, so text renders with the
//!    new coverage in the same frame.
//! 2. **Frame end** — [`request_missing`](WebFontFallback::request_missing)
//!    turns the codepoints that just shaped to `.notdef` into fetches.
//!
//! Completed fetches fire a redraw hook, so a font arriving while the app
//! is idle still gets painted.

use std::cell::RefCell;
use std::rc::Rc;

use crate::compositor::Compositor;
use crate::text::{FallbackResolver, FontSlice, FontSliceManifest};

/// Shared with in-flight fetch futures.
struct LoaderState {
    /// Completed fetches: `(url, bytes)`, `None` bytes on network failure.
    arrived: Vec<(String, Option<Vec<u8>>)>,
    /// Wakes the event loop so arrivals get drained by the next frame.
    redraw: Option<Box<dyn Fn()>>,
}

/// Browser font-fallback provider: resolver bookkeeping plus `fetch()`.
pub struct WebFontFallback {
    resolver: FallbackResolver,
    state: Rc<RefCell<LoaderState>>,
}

impl WebFontFallback {
    /// Creates a provider over a slice manifest for a user locale (BCP-47,
    /// normally the text renderer's own locale).
    pub fn new(manifest: FontSliceManifest, locale: impl Into<String>) -> Self {
        Self {
            resolver: FallbackResolver::new(manifest, locale),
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

    /// Loads every fetched font into the compositor and records outcomes.
    ///
    /// Returns `true` when at least one font was loaded — the caller's
    /// signal that shaped state was invalidated and this frame will reshape.
    /// Fetches that failed on the network, or whose bytes fontdb rejected,
    /// are recorded as failures so the resolver can retry up to its cap.
    pub fn apply_arrived(&mut self, compositor: &mut Compositor) -> bool {
        let arrived: Vec<_> = self.state.borrow_mut().arrived.drain(..).collect();
        let mut any_loaded = false;
        for (url, bytes) in arrived {
            let loaded = match bytes {
                Some(bytes) => compositor
                    .load_font(&bytes)
                    .inspect_err(
                        |error| tracing::warn!(%url, %error, "fetched font could not be loaded"),
                    )
                    .unwrap_or(false),
                None => false,
            };
            self.resolver.complete(&url, loaded);
            any_loaded |= loaded;
        }
        any_loaded
    }

    /// Starts fetches for the slices covering `missing` codepoints,
    /// respecting the resolver's dedup and retry caps.
    pub fn request_missing(&mut self, missing: &[char]) {
        for slice in self.resolver.resolve(missing) {
            tracing::info!(
                family = %slice.family,
                url = %slice.url,
                "fetching fallback font slice"
            );
            spawn_fetch(slice, Rc::clone(&self.state));
        }
    }
}

/// Fetches a slice's bytes in the background; queues the outcome and fires
/// the redraw hook either way (failures must reach the resolver too).
fn spawn_fetch(slice: &FontSlice, state: Rc<RefCell<LoaderState>>) {
    let url = slice.url.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let bytes = fetch_bytes(&url)
            .await
            .inspect_err(|error| tracing::warn!(%url, %error, "font slice fetch failed"))
            .ok();
        let mut state = state.borrow_mut();
        state.arrived.push((url, bytes));
        if let Some(redraw) = &state.redraw {
            redraw();
        }
    });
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
