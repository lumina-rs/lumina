//! Android platform integration (soft-keyboard IME driver and window insets).
//!
//! The IME translator state machine lives in [`ime`] and is compiled on host
//! tests as well as Android so every `InputEvent` → `ImeEvent` / `KeyEvent`
//! mapping is verified on the host. The live JNI session wrapper (`AndroidIme`)
//! and `WindowInsets` reader are compiled only when `target_os = "android"`.

pub(crate) mod ime;
