//! `UITraitCollection` and `UIAccessibility` system preferences reader.
//!
//! Reads the user's interface style, accessibility display settings, Dynamic
//! Type text scale (`UIContentSizeCategory`), and resolved window/system
//! `tintColor`. On non-iOS targets, [`read_preferences`] returns
//! [`IosPreferences::default`].

use raw_window_handle::HasWindowHandle;

/// Apple HIG baseline Dynamic Type Body point size (`UIContentSizeCategoryLarge`).
const DYNAMIC_TYPE_BASE_BODY_PT: f32 = 17.0;

/// Active iOS user interface colour scheme.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum IosColorScheme {
    /// Light appearance (`UIUserInterfaceStyle::Light` or unspecified).
    #[default]
    Light,
    /// Dark appearance (`UIUserInterfaceStyle::Dark`).
    Dark,
}

/// Snapshot of iOS appearance, accessibility, Dynamic Type, and accent settings.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct IosPreferences {
    /// Active iOS interface style (`Light` or `Dark`).
    pub color_scheme: IosColorScheme,
    /// `true` when `UITraitCollection.userInterfaceStyle == Dark`.
    pub dark_mode: bool,
    /// `true` when `UIAccessibilityIsReduceMotionEnabled()` is set.
    pub reduce_motion: bool,
    /// `true` when `UIAccessibilityIsReduceTransparencyEnabled()` is set.
    pub reduce_transparency: bool,
    /// `true` when `UIAccessibilityDarkerSystemColorsEnabled()` or
    /// `UITraitCollection.accessibilityContrast == High` is set.
    pub increase_contrast: bool,
    /// Dynamic Type text scale factor relative to `Large` (`17 pt = 1.0`).
    pub text_scale: f32,
    /// Resolved window or system `tintColor` as sRGB `[r, g, b, a]` clamped to `[0.0, 1.0]`.
    pub tint_color: Option<[f32; 4]>,
}

impl Default for IosPreferences {
    fn default() -> Self {
        Self {
            color_scheme: IosColorScheme::Light,
            dark_mode: false,
            reduce_motion: false,
            reduce_transparency: false,
            increase_contrast: false,
            text_scale: 1.0,
            tint_color: None,
        }
    }
}

/// Maps an iOS `UIContentSizeCategory` identifier to Apple's HIG Dynamic Type
/// body text scale factor relative to `Large` (`17 pt = 1.0`).
///
/// Accepts both UIKit's runtime raw string values (e.g.
/// `"UICTContentSizeCategoryXS"`, `"UICTContentSizeCategoryAccessibilityXL"`)
/// and canonical symbol/short names (e.g. `"UIContentSizeCategoryExtraSmall"`,
/// `"ExtraSmall"`, `"AccessibilityExtraLarge"`). Unknown or unspecified
/// categories return `1.0`.
pub fn dynamic_type_scale_for_category(name: &str) -> f32 {
    let trimmed = name.trim();
    let normalized = trimmed
        .strip_prefix("UICTContentSizeCategory")
        .or_else(|| trimmed.strip_prefix("UIContentSizeCategory"))
        .unwrap_or(trimmed);

    let body_pt = match normalized {
        "XS" | "ExtraSmall" => 14.0,
        "S" | "Small" => 15.0,
        "M" | "Medium" => 16.0,
        "L" | "Large" => return 1.0,
        "XL" | "ExtraLarge" => 19.0,
        "XXL" | "ExtraExtraLarge" => 21.0,
        "XXXL" | "ExtraExtraExtraLarge" => 23.0,
        "AccessibilityM" | "AccessibilityMedium" => 28.0,
        "AccessibilityL" | "AccessibilityLarge" => 33.0,
        "AccessibilityXL" | "AccessibilityExtraLarge" => 40.0,
        "AccessibilityXXL" | "AccessibilityExtraExtraLarge" => 47.0,
        "AccessibilityXXXL" | "AccessibilityExtraExtraExtraLarge" => 53.0,
        _ => return 1.0,
    };
    body_pt / DYNAMIC_TYPE_BASE_BODY_PT
}

/// Validates and clamps sRGB RGBA components extracted from `UIColor` to `[0.0, 1.0]`.
#[cfg_attr(not(any(target_os = "ios", test)), allow(dead_code))]
pub(crate) fn sanitize_rgba_components(r: f64, g: f64, b: f64, a: f64) -> Option<[f32; 4]> {
    if !(r.is_finite() && g.is_finite() && b.is_finite() && a.is_finite()) {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    Some([
        r.clamp(0.0, 1.0) as f32,
        g.clamp(0.0, 1.0) as f32,
        b.clamp(0.0, 1.0) as f32,
        a.clamp(0.0, 1.0) as f32,
    ])
}

/// Reads the current iOS display and accessibility preferences from UIKit.
///
/// When `window` is `Some`, its `UIWindow`'s `traitCollection` and `tintColor`
/// are consulted first, falling back to the active scene's key window and
/// `UITraitCollection::currentTraitCollection()` / `UIColor::tintColor()`.
///
/// Runs synchronously on the iOS main thread (inline when already on it). On
/// non-iOS targets this is a safe no-op returning [`IosPreferences::default`].
pub fn read_preferences<W: HasWindowHandle>(window: Option<&W>) -> IosPreferences {
    #[cfg(target_os = "ios")]
    {
        ios::read_preferences(window)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = window;
        IosPreferences::default()
    }
}

#[cfg(target_os = "ios")]
mod ios {
    use objc2_core_foundation::CGFloat;
    use objc2_ui_kit::{
        UIAccessibilityContrast, UIAccessibilityDarkerSystemColorsEnabled,
        UIAccessibilityIsReduceMotionEnabled, UIAccessibilityIsReduceTransparencyEnabled, UIColor,
        UITraitCollection, UITraitEnvironment, UIUserInterfaceStyle,
    };
    use raw_window_handle::HasWindowHandle;

    use super::{
        IosColorScheme, IosPreferences, dynamic_type_scale_for_category, sanitize_rgba_components,
    };
    use crate::ios_util::{
        extract_ui_view_ptr, find_active_window, run_on_main, try_shared_application,
    };

    pub(super) fn read_preferences<W: HasWindowHandle>(window: Option<&W>) -> IosPreferences {
        let view_ptr = window.and_then(extract_ui_view_ptr);
        run_on_main(move |mtm| {
            let ui_window = view_ptr
                .and_then(|ptr| {
                    // SAFETY: `window` remains borrowed for this synchronous main-thread call,
                    // and `RawWindowHandle::UiKit` guarantees `ui_view` points to a live `UIView`.
                    #[allow(unsafe_code)]
                    let view = unsafe { &*ptr.0 };
                    view.window()
                })
                .or_else(|| find_active_window(mtm));

            let trait_collection = ui_window
                .as_deref()
                .map(|w| w.traitCollection())
                .unwrap_or_else(|| {
                    // SAFETY: Reading the thread-local current trait collection on the main thread.
                    #[allow(unsafe_code)]
                    unsafe {
                        UITraitCollection::currentTraitCollection()
                    }
                });

            // SAFETY: `UITraitCollection` is immutable; reading its properties on the main thread
            // is safe.
            #[allow(unsafe_code)]
            let mut style = unsafe { trait_collection.userInterfaceStyle() };
            if style == UIUserInterfaceStyle::Unspecified {
                // SAFETY: Reading `currentTraitCollection` and its style on the main thread.
                #[allow(unsafe_code)]
                let current_style =
                    unsafe { UITraitCollection::currentTraitCollection().userInterfaceStyle() };
                if current_style != UIUserInterfaceStyle::Unspecified {
                    style = current_style;
                }
            }

            let dark_mode = style == UIUserInterfaceStyle::Dark;
            let color_scheme = if dark_mode {
                IosColorScheme::Dark
            } else {
                IosColorScheme::Light
            };

            let reduce_motion = UIAccessibilityIsReduceMotionEnabled();
            let reduce_transparency = UIAccessibilityIsReduceTransparencyEnabled();

            // SAFETY: Reading immutable `accessibilityContrast` on the main thread.
            #[allow(unsafe_code)]
            let high_contrast_trait = unsafe { trait_collection.accessibilityContrast() }
                == UIAccessibilityContrast::High;
            let increase_contrast =
                UIAccessibilityDarkerSystemColorsEnabled() || high_contrast_trait;

            let app_category = try_shared_application(mtm)
                .map(|app| app.preferredContentSizeCategory().to_string())
                .unwrap_or_default();
            let text_scale = if app_category.is_empty() || app_category.contains("Unspecified") {
                // SAFETY: Reading immutable `preferredContentSizeCategory` on the main thread.
                #[allow(unsafe_code)]
                let tc_category =
                    unsafe { trait_collection.preferredContentSizeCategory() }.to_string();
                dynamic_type_scale_for_category(&tc_category)
            } else {
                dynamic_type_scale_for_category(&app_category)
            };

            let base_tint = ui_window
                .as_deref()
                .and_then(|w| w.tintColor())
                .unwrap_or_else(UIColor::tintColor);
            let resolved_tint = base_tint.resolvedColorWithTraitCollection(&trait_collection);

            let mut r: CGFloat = 0.0;
            let mut g: CGFloat = 0.0;
            let mut b: CGFloat = 0.0;
            let mut a: CGFloat = 0.0;
            // SAFETY: All four pointers point to initialized stack-allocated `CGFloat` locals.
            #[allow(unsafe_code)]
            let got_rgba =
                unsafe { resolved_tint.getRed_green_blue_alpha(&mut r, &mut g, &mut b, &mut a) };
            let tint_color = if got_rgba {
                sanitize_rgba_components(r, g, b, a)
            } else {
                None
            };

            IosPreferences {
                color_scheme,
                dark_mode,
                reduce_motion,
                reduce_transparency,
                increase_contrast,
                text_scale,
                tint_color,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_preferences_match_standard_ios_baseline() {
        let prefs = IosPreferences::default();
        assert_eq!(prefs.color_scheme, IosColorScheme::Light);
        assert!(!prefs.dark_mode);
        assert!(!prefs.reduce_motion);
        assert!(!prefs.reduce_transparency);
        assert!(!prefs.increase_contrast);
        assert_eq!(prefs.text_scale, 1.0);
        assert_eq!(prefs.tint_color, None);
    }

    #[test]
    fn dynamic_type_table_matches_apple_hig_body_point_scales() {
        let cases: &[(&[&str], f32)] = &[
            (
                &[
                    "UICTContentSizeCategoryXS",
                    "UIContentSizeCategoryExtraSmall",
                    "ExtraSmall",
                ],
                14.0 / 17.0,
            ),
            (
                &[
                    "UICTContentSizeCategoryS",
                    "UIContentSizeCategorySmall",
                    "Small",
                ],
                15.0 / 17.0,
            ),
            (
                &[
                    "UICTContentSizeCategoryM",
                    "UIContentSizeCategoryMedium",
                    "Medium",
                ],
                16.0 / 17.0,
            ),
            (
                &[
                    "UICTContentSizeCategoryL",
                    "UIContentSizeCategoryLarge",
                    "Large",
                ],
                1.0,
            ),
            (
                &[
                    "UICTContentSizeCategoryXL",
                    "UIContentSizeCategoryExtraLarge",
                    "ExtraLarge",
                ],
                19.0 / 17.0,
            ),
            (
                &[
                    "UICTContentSizeCategoryXXL",
                    "UIContentSizeCategoryExtraExtraLarge",
                    "ExtraExtraLarge",
                ],
                21.0 / 17.0,
            ),
            (
                &[
                    "UICTContentSizeCategoryXXXL",
                    "UIContentSizeCategoryExtraExtraExtraLarge",
                    "ExtraExtraExtraLarge",
                ],
                23.0 / 17.0,
            ),
            (
                &[
                    "UICTContentSizeCategoryAccessibilityM",
                    "UIContentSizeCategoryAccessibilityMedium",
                    "AccessibilityMedium",
                ],
                28.0 / 17.0,
            ),
            (
                &[
                    "UICTContentSizeCategoryAccessibilityL",
                    "UIContentSizeCategoryAccessibilityLarge",
                    "AccessibilityLarge",
                ],
                33.0 / 17.0,
            ),
            (
                &[
                    "UICTContentSizeCategoryAccessibilityXL",
                    "UIContentSizeCategoryAccessibilityExtraLarge",
                    "AccessibilityExtraLarge",
                ],
                40.0 / 17.0,
            ),
            (
                &[
                    "UICTContentSizeCategoryAccessibilityXXL",
                    "UIContentSizeCategoryAccessibilityExtraExtraLarge",
                    "AccessibilityExtraExtraLarge",
                ],
                47.0 / 17.0,
            ),
            (
                &[
                    "UICTContentSizeCategoryAccessibilityXXXL",
                    "UIContentSizeCategoryAccessibilityExtraExtraExtraLarge",
                    "AccessibilityExtraExtraExtraLarge",
                ],
                53.0 / 17.0,
            ),
        ];

        for &(names, expected) in cases {
            for &name in names {
                let got = dynamic_type_scale_for_category(name);
                assert!(
                    (got - expected).abs() < 1e-6,
                    "category {name}: got {got}, expected {expected}"
                );
            }
        }
    }

    #[test]
    fn dynamic_type_unknown_and_unspecified_fall_back_to_unit_scale() {
        for name in [
            "",
            " ",
            "_UICTContentSizeCategoryUnspecified",
            "UIContentSizeCategoryUnspecified",
            "Unspecified",
            "FutureCategory",
        ] {
            assert_eq!(dynamic_type_scale_for_category(name), 1.0, "{name}");
        }
    }

    #[test]
    fn sanitize_rgba_clamps_extended_range_and_rejects_non_finite() {
        assert_eq!(
            sanitize_rgba_components(-0.1, 0.5, 1.25, 1.0),
            Some([0.0, 0.5, 1.0, 1.0])
        );
        assert_eq!(sanitize_rgba_components(f64::NAN, 0.0, 0.0, 1.0), None);
        assert_eq!(sanitize_rgba_components(0.0, f64::INFINITY, 0.0, 1.0), None);
        assert_eq!(
            sanitize_rgba_components(0.0, 0.0, 0.0, f64::NEG_INFINITY),
            None
        );
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn non_ios_read_preferences_returns_default() {
        struct DummyHandle;
        impl HasWindowHandle for DummyHandle {
            fn window_handle(
                &self,
            ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError>
            {
                Err(raw_window_handle::HandleError::Unavailable)
            }
        }
        assert_eq!(
            read_preferences(None::<&DummyHandle>),
            IosPreferences::default()
        );
        assert_eq!(
            read_preferences(Some(&DummyHandle)),
            IosPreferences::default()
        );
    }
}
