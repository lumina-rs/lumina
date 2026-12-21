//! The hasher for per-frame and cache-key hashing.
//!
//! Style, material, gradient and scene-cache rows are hashed every frame to
//! find duplicates. `std`'s `DefaultHasher` is SipHash, keyed against
//! hash-flooding from untrusted input; none of these tables see untrusted
//! input — they are cleared per frame, bounded by the app's own quads, and
//! keyed by bytes the app produced — so the protection is paid for and never
//! used. FxHash is ~7x faster on 128-byte rows and deterministic, which the
//! scene cache's cross-frame keys need anyway.

use std::hash::BuildHasherDefault;

/// The crate's hasher for runtime tables and content fingerprints.
pub(crate) type FastHasher = rustc_hash::FxHasher;

/// A `HashMap` keyed through [`FastHasher`]. Construct with
/// `FastHashMap::default()` or `with_capacity_and_hasher(n, Default::default())`.
pub(crate) type FastHashMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<FastHasher>>;

/// A `HashSet` keyed through [`FastHasher`].
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
pub(crate) type FastHashSet<K> = std::collections::HashSet<K, BuildHasherDefault<FastHasher>>;
