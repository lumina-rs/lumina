//! Native Android Storage Access Framework (`ACTION_OPEN_DOCUMENT`) and Photo
//! Picker (`MediaStore.ACTION_PICK_IMAGES`) bridge for `NativeActivity`.
//!
//! Uses a tiny embedded-DEX headless `android.app.Fragment` loaded via
//! `InMemoryDexClassLoader` and `jni 0.22`'s safe `bind_java_type!` bindings
//! (zero Gradle, zero `AndroidManifest.xml` changes, zero new `unsafe` sites).

use std::path::PathBuf;

/// Default MIME type matching any openable document (`"*/*"`).
pub const DEFAULT_DOCUMENT_MIME: &str = "*/*";

/// Maximum size in bytes copied from a single picked `content://` URI (128 MiB).
pub const MAX_PICKER_FILE_BYTES: u64 = 128 * 1024 * 1024;

/// Configuration for `present_document_picker`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DocumentPickerConfig {
    /// Allowed MIME types (such as `"*/*"`, `"image/*"`, `"application/pdf"`,
    /// `"text/plain"`) or common Apple UTIs (which [`normalize_mime_types`]
    /// automatically maps to standard MIME types). Defaults to `["*/*"]`.
    pub content_types: Vec<String>,
    /// Whether the user may select multiple documents in one session.
    pub allows_multiple: bool,
}

impl Default for DocumentPickerConfig {
    fn default() -> Self {
        Self {
            content_types: vec![DEFAULT_DOCUMENT_MIME.to_string()],
            allows_multiple: false,
        }
    }
}

impl DocumentPickerConfig {
    /// Creates a default document picker configuration (`["*/*"]`, single selection).
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a [`DocumentPickerConfig`] by mutating [`Self::default`] inside `f`.
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut config = Self::default();
        f(&mut config);
        config
    }

    /// Returns a modified copy of `self` after running `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Replaces the allowed MIME / UTI content types.
    #[must_use]
    pub fn with_content_types<I, S>(mut self, types: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.content_types = types.into_iter().map(Into::into).collect();
        self
    }

    /// Sets whether multiple documents can be selected at once.
    #[must_use]
    pub fn with_allows_multiple(mut self, allows_multiple: bool) -> Self {
        self.allows_multiple = allows_multiple;
        self
    }
}

/// Outcome delivered by `present_document_picker`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PickerResult {
    /// One or more local cached file paths copied from selected `content://` URIs.
    Selected(Vec<PathBuf>),
    /// The user dismissed or cancelled the picker.
    Cancelled,
    /// The picker is unavailable on this platform or could not be presented.
    Unavailable,
}

/// Outcome delivered by `present_photo_picker`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PhotoPickerResult {
    /// Selected photo copied into a local file path inside the app's cache directory.
    SelectedPath(PathBuf),
    /// The user dismissed or cancelled the picker.
    Cancelled,
    /// The photo picker is unavailable on this platform or could not be presented.
    Unavailable,
}

/// Maps common Apple UTIs to standard MIME types and passes valid MIME types
/// through unchanged, deduplicating while preserving order and falling back to
/// `["*/*"]` when empty.
pub fn normalize_mime_types(types: &[String]) -> Vec<String> {
    let mut normalized = Vec::with_capacity(types.len().max(1));
    for raw in types {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mapped = map_uti_or_mime(trimmed);
        if !normalized.iter().any(|existing| existing == mapped) {
            normalized.push(mapped.to_string());
        }
    }
    if normalized.is_empty() {
        normalized.push(DEFAULT_DOCUMENT_MIME.to_string());
    }
    normalized
}

fn map_uti_or_mime(input: &str) -> &str {
    if input.contains('/') {
        return input;
    }
    match input {
        "public.item" | "public.content" | "public.data" => "*/*",
        "public.image" => "image/*",
        "public.png" => "image/png",
        "public.jpeg" => "image/jpeg",
        "org.webmproject.webp" => "image/webp",
        "com.compuserve.gif" => "image/gif",
        "public.svg-image" => "image/svg+xml",
        "public.plain-text" | "public.utf8-plain-text" | "public.text" => "text/plain",
        "public.html" => "text/html",
        "public.json" => "application/json",
        "public.xml" => "application/xml",
        "public.comma-separated-values-text" => "text/csv",
        "com.adobe.pdf" => "application/pdf",
        "public.audio" => "audio/*",
        "public.movie" | "public.video" => "video/*",
        "public.zip-archive" => "application/zip",
        _ => DEFAULT_DOCUMENT_MIME,
    }
}

/// Parses newline-delimited local paths delivered by `PickerFragment`.
#[cfg(any(target_os = "android", test))]
pub(crate) fn parse_selected_paths(joined: &str) -> Vec<PathBuf> {
    joined
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// Presents Android's Storage Access Framework document picker
/// (`Intent.ACTION_OPEN_DOCUMENT`).
///
/// Selected `content://` URIs are copied on a background thread into the app's
/// cache directory (`lumina_picker/`) before invoking `on_complete` with local
/// [`PathBuf`]s. Returns `true` when launch was dispatched to the UI thread,
/// or `false` if JNI dispatch failed (in which case `on_complete` is called
/// immediately with [`PickerResult::Unavailable`]).
#[cfg(target_os = "android")]
pub fn present_document_picker(
    app: &android_activity::AndroidApp,
    config: &DocumentPickerConfig,
    on_complete: impl FnOnce(PickerResult) + Send + 'static,
) -> bool {
    android_impl::launch_document_picker(app, config, Box::new(on_complete))
}

/// Presents Android's native photo picker (`MediaStore.ACTION_PICK_IMAGES` on
/// API 33+, falling back to `Intent.ACTION_OPEN_DOCUMENT` with `"image/*"` on
/// API 26–32).
///
/// Returns `true` when launch was dispatched to the UI thread, or `false` if
/// JNI dispatch failed (in which case `on_complete` is called immediately with
/// [`PhotoPickerResult::Unavailable`]).
#[cfg(target_os = "android")]
pub fn present_photo_picker(
    app: &android_activity::AndroidApp,
    on_complete: impl FnOnce(PhotoPickerResult) + Send + 'static,
) -> bool {
    android_impl::launch_photo_picker(app, Box::new(on_complete))
}

#[cfg(target_os = "android")]
mod android_impl {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::{Mutex, OnceLock};

    use android_activity::AndroidApp;
    use jni::objects::{JClass, JClassLoader, JObject, JString, JValue};
    use jni::refs::LoaderContext;
    use jni::sys::jlong;
    use jni::{Env, jni_sig, jni_str};

    use super::{
        DocumentPickerConfig, PhotoPickerResult, PickerResult, normalize_mime_types,
        parse_selected_paths,
    };
    use crate::android_impl::with_activity;

    static DEX_BYTES: &[u8] = include_bytes!(env!("LUMINA_ANDROID_PLATFORM_DEX"));
    static SHIM_LOADED: OnceLock<()> = OnceLock::new();
    static NEXT_TOKEN: AtomicI64 = AtomicI64::new(1);

    enum PendingPicker {
        Document(Box<dyn FnOnce(PickerResult) + Send + 'static>),
        Photo(Box<dyn FnOnce(PhotoPickerResult) + Send + 'static>),
    }

    static PENDING: Mutex<BTreeMap<i64, PendingPicker>> = Mutex::new(BTreeMap::new());

    // `jni 0.22`'s `bind_java_type!` expands to `AtomicBool::fetch_update`,
    // deprecated in Rust 1.100.
    #[allow(deprecated)]
    mod bindings {
        use jni::bind_java_type;
        use jni::errors::LogErrorAndDefault;

        bind_java_type! {
            pub(crate) PickerFragment => org.lumina.android.PickerFragment,
            native_methods_export = false,
            native_methods_error_policy = LogErrorAndDefault,
            methods {
                static fn launch(
                    activity: JObject,
                    token: jlong,
                    is_photo: bool,
                    mime_types_joined: JString,
                    allow_multiple: bool,
                ),
            },
            native_methods {
                static fn native_on_selected {
                    sig = (token: jlong, paths_joined: JString),
                    fn = super::native_on_selected,
                },
                static fn native_on_cancelled {
                    sig = (token: jlong),
                    fn = super::native_on_cancelled,
                },
                static fn native_on_unavailable {
                    sig = (token: jlong),
                    fn = super::native_on_unavailable,
                },
            },
        }
    }

    use bindings::{PickerFragment, PickerFragmentAPI};

    fn take_pending(token: jlong) -> Option<PendingPicker> {
        PENDING.lock().ok()?.remove(&token)
    }

    fn native_on_selected<'local>(
        env: &mut Env<'local>,
        _class: JClass<'local>,
        token: jlong,
        paths_joined: JString<'local>,
    ) -> Result<(), jni::errors::Error> {
        let joined = paths_joined.try_to_string(env).unwrap_or_default();
        let paths = parse_selected_paths(&joined);
        if let Some(pending) = take_pending(token) {
            match pending {
                PendingPicker::Document(cb) => {
                    if paths.is_empty() {
                        cb(PickerResult::Cancelled);
                    } else {
                        cb(PickerResult::Selected(paths));
                    }
                }
                PendingPicker::Photo(cb) => {
                    if let Some(first) = paths.into_iter().next() {
                        cb(PhotoPickerResult::SelectedPath(first));
                    } else {
                        cb(PhotoPickerResult::Cancelled);
                    }
                }
            }
        }
        Ok(())
    }

    fn native_on_cancelled<'local>(
        _env: &mut Env<'local>,
        _class: JClass<'local>,
        token: jlong,
    ) -> Result<(), jni::errors::Error> {
        if let Some(pending) = take_pending(token) {
            match pending {
                PendingPicker::Document(cb) => cb(PickerResult::Cancelled),
                PendingPicker::Photo(cb) => cb(PhotoPickerResult::Cancelled),
            }
        }
        Ok(())
    }

    fn native_on_unavailable<'local>(
        _env: &mut Env<'local>,
        _class: JClass<'local>,
        token: jlong,
    ) -> Result<(), jni::errors::Error> {
        if let Some(pending) = take_pending(token) {
            match pending {
                PendingPicker::Document(cb) => cb(PickerResult::Unavailable),
                PendingPicker::Photo(cb) => cb(PhotoPickerResult::Unavailable),
            }
        }
        Ok(())
    }

    fn ensure_loaded(env: &mut Env, activity: &JObject<'_>) -> Result<(), jni::errors::Error> {
        if SHIM_LOADED.get().is_some() {
            return Ok(());
        }
        let dex_array = env.byte_array_from_slice(DEX_BYTES)?;
        let dex_buffer = env
            .call_static_method(
                jni_str!("java/nio/ByteBuffer"),
                jni_str!("wrap"),
                jni_sig!("([B)Ljava/nio/ByteBuffer;"),
                &[JValue::Object(&dex_array)],
            )?
            .l()?;
        let parent_loader = env
            .call_method(
                activity,
                jni_str!("getClassLoader"),
                jni_sig!("()Ljava/lang/ClassLoader;"),
                &[],
            )?
            .l()?;
        let loader_obj = env.new_object(
            jni_str!("dalvik/system/InMemoryDexClassLoader"),
            jni_sig!("(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V"),
            &[JValue::Object(&dex_buffer), JValue::Object(&parent_loader)],
        )?;
        let loader = env.cast_local::<JClassLoader>(loader_obj)?;
        let ctx = LoaderContext::Loader(&loader);
        let _ = PickerFragmentAPI::get(env, &ctx)?;
        let _ = SHIM_LOADED.set(());
        Ok(())
    }

    fn launch_internal(
        app: &AndroidApp,
        is_photo: bool,
        mime_types_joined: &str,
        allow_multiple: bool,
        pending: PendingPicker,
    ) -> bool {
        let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut map) = PENDING.lock() {
            map.insert(token, pending);
        } else {
            return false;
        }

        let res = with_activity(app, false, |env, activity| {
            ensure_loaded(env, activity)?;
            let mimes = env.new_string(mime_types_joined)?;
            PickerFragment::launch(env, activity, token, is_photo, &mimes, allow_multiple)?;
            Ok(true)
        });

        match res {
            Ok(true) => true,
            Ok(false) => {
                deliver_unavailable(token);
                false
            }
            Err(err) => {
                tracing::warn!("failed to launch Android picker: {err}");
                deliver_unavailable(token);
                false
            }
        }
    }

    fn deliver_unavailable(token: i64) {
        if let Some(pending) = take_pending(token) {
            match pending {
                PendingPicker::Document(cb) => cb(PickerResult::Unavailable),
                PendingPicker::Photo(cb) => cb(PhotoPickerResult::Unavailable),
            }
        }
    }

    pub(super) fn launch_document_picker(
        app: &AndroidApp,
        config: &DocumentPickerConfig,
        cb: Box<dyn FnOnce(PickerResult) + Send + 'static>,
    ) -> bool {
        let mimes = normalize_mime_types(&config.content_types).join("\n");
        launch_internal(
            app,
            false,
            &mimes,
            config.allows_multiple,
            PendingPicker::Document(cb),
        )
    }

    pub(super) fn launch_photo_picker(
        app: &AndroidApp,
        cb: Box<dyn FnOnce(PhotoPickerResult) + Send + 'static>,
    ) -> bool {
        launch_internal(app, true, "image/*", false, PendingPicker::Photo(cb))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_picker_config_defaults_and_builders() {
        let def = DocumentPickerConfig::default();
        assert_eq!(def, DocumentPickerConfig::new());
        assert_eq!(def.content_types, vec!["*/*"]);
        assert!(!def.allows_multiple);

        let custom = DocumentPickerConfig::build(|c| {
            c.allows_multiple = true;
        })
        .with_content_types(["application/pdf", "image/*"]);
        assert_eq!(custom.content_types, vec!["application/pdf", "image/*"]);
        assert!(custom.allows_multiple);
    }

    #[test]
    fn normalize_mime_types_maps_utis_and_deduplicates() {
        assert_eq!(normalize_mime_types(&[]), vec!["*/*"]);
        assert_eq!(
            normalize_mime_types(&["  ".to_string(), String::new()]),
            vec!["*/*"]
        );
        assert_eq!(
            normalize_mime_types(&[
                "public.image".to_string(),
                "com.adobe.pdf".to_string(),
                "image/*".to_string(),
                "text/plain".to_string(),
                "public.plain-text".to_string(),
            ]),
            vec!["image/*", "application/pdf", "text/plain"]
        );
        assert_eq!(
            normalize_mime_types(&["public.item".to_string()]),
            vec!["*/*"]
        );
        assert_eq!(
            normalize_mime_types(&["public.json".to_string(), "public.png".to_string()]),
            vec!["application/json", "image/png"]
        );
    }

    #[test]
    fn parse_selected_paths_filters_empty_lines() {
        let parsed = parse_selected_paths(" /tmp/a.txt \n\n/tmp/b.png\n");
        assert_eq!(
            parsed,
            vec![PathBuf::from("/tmp/a.txt"), PathBuf::from("/tmp/b.png")]
        );
        assert!(parse_selected_paths("  \n  ").is_empty());
    }
}
