//! Runtime style cache with hot-reload support.
//!
//! The [`StyleCache`] provides efficient access to compiled styles from theme files.
//! It caches the conversion from [`StyleDef`](super::StyleDef) to [`Style`](crate::api::Style),
//! and supports invalidation when themes are reloaded.
//!
//! # Example
//!
//! ```ignore
//! use lumina::tools::{HotReloader, StyleCache};
//!
//! let mut reloader = HotReloader::new("assets/themes")?;
//! let mut cache = StyleCache::new();
//!
//! // In your render loop
//! if reloader.poll().is_some() {
//!     cache.invalidate();
//! }
//!
//! // Get styles efficiently (cached after first access)
//! if let Some(style) = cache.get("dark", "card", reloader.themes()) {
//!     // Apply style to quad
//! }
//! ```

use std::collections::HashMap;

use crate::api::Style;

use super::style_format::ThemeFile;

/// Cache key for looking up styles.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    theme: String,
    style: String,
}

/// Cache of compiled styles, invalidated on theme reload.
///
/// The cache stores [`Style`] instances converted from theme definitions.
/// When themes are hot-reloaded, call [`invalidate()`](StyleCache::invalidate)
/// to clear the cache and force re-conversion.
pub struct StyleCache {
    /// Cached compiled styles
    styles: HashMap<CacheKey, Style>,
    /// Cache version, incremented on invalidation
    version: u64,
}

impl StyleCache {
    /// Creates a new empty style cache.
    pub fn new() -> Self {
        Self {
            styles: HashMap::new(),
            version: 0,
        }
    }

    /// Gets a style from the cache, computing and caching it if not present.
    ///
    /// # Arguments
    ///
    /// * `theme_name` - Name of the theme (filename without `.toml`)
    /// * `style_name` - Name of the style within the theme
    /// * `themes` - Map of loaded themes from [`HotReloader::themes()`](super::HotReloader::themes)
    ///
    /// # Returns
    ///
    /// The compiled [`Style`], or `None` if the theme or style doesn't exist.
    ///
    /// # Example
    ///
    /// ```ignore
    /// if let Some(style) = cache.get("dark", "card", reloader.themes()) {
    ///     // Use style
    /// }
    /// ```
    pub fn get(
        &mut self,
        theme_name: &str,
        style_name: &str,
        themes: &HashMap<String, ThemeFile>,
    ) -> Option<Style> {
        let key = CacheKey {
            theme: theme_name.to_string(),
            style: style_name.to_string(),
        };

        // Check cache first
        if let Some(style) = self.styles.get(&key) {
            return Some(style.clone());
        }

        // Compute and cache
        let theme = themes.get(theme_name)?;
        let style = theme.get_style(style_name)?;

        self.styles.insert(key, style.clone());
        Some(style)
    }

    /// Gets a style from a single theme file.
    ///
    /// This is a convenience method when you have direct access to a theme
    /// rather than the themes map.
    ///
    /// # Example
    ///
    /// ```ignore
    /// if let Some(theme) = reloader.get_theme("dark") {
    ///     if let Some(style) = cache.get_from_theme("dark", "button", theme) {
    ///         // Use style
    ///     }
    /// }
    /// ```
    pub fn get_from_theme(
        &mut self,
        theme_name: &str,
        style_name: &str,
        theme: &ThemeFile,
    ) -> Option<Style> {
        let key = CacheKey {
            theme: theme_name.to_string(),
            style: style_name.to_string(),
        };

        // Check cache first
        if let Some(style) = self.styles.get(&key) {
            return Some(style.clone());
        }

        // Compute and cache
        let style = theme.get_style(style_name)?;
        self.styles.insert(key, style.clone());
        Some(style)
    }

    /// Checks if a style is cached.
    pub fn contains(&self, theme_name: &str, style_name: &str) -> bool {
        let key = CacheKey {
            theme: theme_name.to_string(),
            style: style_name.to_string(),
        };
        self.styles.contains_key(&key)
    }

    /// Invalidates the entire cache.
    ///
    /// Call this after themes are hot-reloaded to force re-conversion of styles.
    ///
    /// # Example
    ///
    /// ```ignore
    /// if reloader.poll().is_some() {
    ///     cache.invalidate();
    ///     println!("Styles will be recomputed on next access");
    /// }
    /// ```
    pub fn invalidate(&mut self) {
        self.styles.clear();
        self.version = self.version.wrapping_add(1);
        tracing::debug!(version = self.version, "Style cache invalidated");
    }

    /// Invalidates only styles from a specific theme.
    ///
    /// Use this for more targeted invalidation when you know which themes changed.
    pub fn invalidate_theme(&mut self, theme_name: &str) {
        self.styles.retain(|key, _| key.theme != theme_name);
        self.version = self.version.wrapping_add(1);
    }

    /// Returns the current cache version.
    ///
    /// The version is incremented each time the cache is invalidated.
    /// You can use this to detect when styles may have changed.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Returns the number of cached styles.
    pub fn len(&self) -> usize {
        self.styles.len()
    }

    /// Returns true if the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.styles.is_empty()
    }

    /// Clears the cache without incrementing the version.
    ///
    /// This is useful for memory management without triggering
    /// change detection logic.
    pub fn clear(&mut self) {
        self.styles.clear();
    }

    /// Pre-warms the cache by loading all styles from all themes.
    ///
    /// This can be useful to ensure consistent frame times by avoiding
    /// cache misses during rendering.
    pub fn warm(&mut self, themes: &HashMap<String, ThemeFile>) {
        for (theme_name, theme) in themes {
            for style_name in theme.style_names() {
                if let Some(style) = theme.get_style(style_name) {
                    let key = CacheKey {
                        theme: theme_name.clone(),
                        style: style_name.to_string(),
                    };
                    self.styles.insert(key, style);
                }
            }
        }
    }
}

impl Default for StyleCache {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_themes() -> HashMap<String, ThemeFile> {
        let mut themes = HashMap::new();

        let toml = r##"
            [colors]
            primary = "#ff0000"

            [styles.card]
            corner_radius = 12.0

            [styles.button]
            corner_radius = 8.0
        "##;

        themes.insert("dark".to_string(), ThemeFile::from_toml(toml).unwrap());

        let light_toml = r##"
            [colors]
            primary = "#0000ff"

            [styles.card]
            corner_radius = 16.0
        "##;

        themes.insert(
            "light".to_string(),
            ThemeFile::from_toml(light_toml).unwrap(),
        );

        themes
    }

    #[test]
    fn test_style_cache_new() {
        let cache = StyleCache::new();
        assert!(cache.is_empty());
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.version(), 0);
    }

    #[test]
    fn test_style_cache_default() {
        let cache = StyleCache::default();
        assert!(cache.is_empty());
    }

    #[test]
    fn test_style_cache_get_caches_style() {
        let themes = create_test_themes();
        let mut cache = StyleCache::new();

        // First access - computes and caches
        let style = cache.get("dark", "card", &themes);
        assert!(style.is_some());
        assert_eq!(cache.len(), 1);

        // Second access - returns from cache
        let style2 = cache.get("dark", "card", &themes);
        assert!(style2.is_some());
        assert_eq!(cache.len(), 1); // Still 1, not recomputed
    }

    #[test]
    fn test_style_cache_get_nonexistent_theme() {
        let themes = create_test_themes();
        let mut cache = StyleCache::new();

        let style = cache.get("nonexistent", "card", &themes);
        assert!(style.is_none());
        assert!(cache.is_empty());
    }

    #[test]
    fn test_style_cache_get_nonexistent_style() {
        let themes = create_test_themes();
        let mut cache = StyleCache::new();

        let style = cache.get("dark", "nonexistent", &themes);
        assert!(style.is_none());
    }

    #[test]
    fn test_style_cache_get_from_theme() {
        let themes = create_test_themes();
        let theme = themes.get("dark").unwrap();
        let mut cache = StyleCache::new();

        let style = cache.get_from_theme("dark", "card", theme);
        assert!(style.is_some());
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn test_style_cache_contains() {
        let themes = create_test_themes();
        let mut cache = StyleCache::new();

        assert!(!cache.contains("dark", "card"));

        cache.get("dark", "card", &themes);

        assert!(cache.contains("dark", "card"));
        assert!(!cache.contains("dark", "button"));
    }

    #[test]
    fn test_style_cache_invalidate() {
        let themes = create_test_themes();
        let mut cache = StyleCache::new();

        cache.get("dark", "card", &themes);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.version(), 0);

        cache.invalidate();

        assert!(cache.is_empty());
        assert_eq!(cache.version(), 1);
    }

    #[test]
    fn test_style_cache_invalidate_theme() {
        let themes = create_test_themes();
        let mut cache = StyleCache::new();

        cache.get("dark", "card", &themes);
        cache.get("light", "card", &themes);
        assert_eq!(cache.len(), 2);

        cache.invalidate_theme("dark");

        assert_eq!(cache.len(), 1);
        assert!(!cache.contains("dark", "card"));
        assert!(cache.contains("light", "card"));
    }

    #[test]
    fn test_style_cache_version_increments() {
        let mut cache = StyleCache::new();
        assert_eq!(cache.version(), 0);

        cache.invalidate();
        assert_eq!(cache.version(), 1);

        cache.invalidate();
        assert_eq!(cache.version(), 2);

        cache.invalidate_theme("any");
        assert_eq!(cache.version(), 3);
    }

    #[test]
    fn test_style_cache_clear_no_version_change() {
        let themes = create_test_themes();
        let mut cache = StyleCache::new();

        cache.get("dark", "card", &themes);
        cache.clear();

        assert!(cache.is_empty());
        assert_eq!(cache.version(), 0); // Version unchanged
    }

    #[test]
    fn test_style_cache_warm() {
        let themes = create_test_themes();
        let mut cache = StyleCache::new();

        cache.warm(&themes);

        // Should have all styles from all themes cached
        // dark: card, button (2)
        // light: card (1)
        assert_eq!(cache.len(), 3);
        assert!(cache.contains("dark", "card"));
        assert!(cache.contains("dark", "button"));
        assert!(cache.contains("light", "card"));
    }

    #[test]
    fn test_style_cache_style_values() {
        let themes = create_test_themes();
        let mut cache = StyleCache::new();

        let dark_card = cache.get("dark", "card", &themes).unwrap();
        let light_card = cache.get("light", "card", &themes).unwrap();

        // Verify the styles have correct values from their themes
        assert_eq!(dark_card.corner_radii, [12.0; 4]);
        assert_eq!(light_card.corner_radii, [16.0; 4]);
    }
}
