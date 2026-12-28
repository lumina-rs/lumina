//! iOS-specific platform glue (soft-keyboard / IME bridge).
//!
//! Pure state-machine translation in [`ime`] compiles on host targets under
//! `#[cfg(test)]` so every edit path is unit-tested without an iOS Simulator.
//! The live UIKit session driver is compiled only when `target_os = "ios"`.

pub(crate) mod ime;

/// Installs the iOS `UIScene` → `UIApplication` notification bridge required by
/// `winit 0.30` in `UIApplicationSceneManifest` apps (enforced on iOS 27+).
#[cfg(target_os = "ios")]
pub fn install_scene_lifecycle_bridge() {
    lumina_ios_platform::install_scene_lifecycle_bridge();
}
