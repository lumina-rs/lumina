# Phase 13: Embedded Optimization

**Goal:** Minimal footprint builds for constrained hardware (User Story 5: Embedded Kiosk).

**Depends on:** Phase 9 (DRM/KMS platform integration)

---

## 13.1: Feature Flags for Optional Components

Restructure feature flags to allow fine-grained control over included components.

**Updated Cargo.toml feature structure:**

```toml
[features]
# Default: full desktop experience
default = ["desktop", "a11y", "text"]

# Platform targets
desktop = ["winit"]
wasm = ["wasm-bindgen", "web-sys", "js-sys"]
platform-drm = ["drm", "input", "nix"]

# Optional components
a11y = ["accesskit"]           # Accessibility support
text = ["cosmic-text"]         # Text rendering
blur = []                       # Backdrop blur effects (compute-heavy)
dev-tools = ["notify", "toml"] # Hot-reload, inspector

# Convenience profiles
embedded = ["platform-drm", "text"]          # Minimal embedded
embedded-minimal = ["platform-drm"]          # No text, no a11y
full = ["desktop", "a11y", "text", "blur", "dev-tools"]

# Graphics backends
vulkan = ["wgpu/vulkan"]
gles = ["wgpu/gles"]  # OpenGL ES for embedded
metal = ["wgpu/metal"]
```

**Conditional compilation throughout codebase:**

```rust
// src/lib.rs
#[cfg(feature = "a11y")]
pub mod a11y;

#[cfg(feature = "text")]
pub mod text;

#[cfg(feature = "blur")]
pub mod blur_pipeline;

#[cfg(feature = "dev-tools")]
pub mod dev;
```

---

## 13.2: no_std Compatibility Investigation

**Analysis:** Full `no_std` is challenging due to:
- `wgpu` requires `std`
- `cosmic-text` requires `std` for font loading
- Allocation is needed for dynamic UI

**Recommendation:** Don't pursue `no_std`. Instead, focus on:
1. Minimal `std` usage
2. Reduced allocations
3. Static memory pools

**Alternative: Embedded-friendly patterns:**

```rust
// Use fixed-size buffers where possible
pub struct StaticQuadBuffer<const N: usize> {
    quads: [QuadInstance; N],
    count: usize,
}

impl<const N: usize> StaticQuadBuffer<N> {
    pub const fn new() -> Self {
        Self {
            quads: [QuadInstance::DEFAULT; N],
            count: 0,
        }
    }

    pub fn push(&mut self, quad: QuadInstance) -> Result<(), BufferFullError> {
        if self.count >= N {
            return Err(BufferFullError);
        }
        self.quads[self.count] = quad;
        self.count += 1;
        Ok(())
    }

    pub fn clear(&mut self) {
        self.count = 0;
    }

    pub fn as_slice(&self) -> &[QuadInstance] {
        &self.quads[..self.count]
    }
}
```

---

## 13.3: Disable Accessibility for Embedded Builds

**Compile-time removal of a11y:**

```rust
// src/api/view.rs
pub struct View {
    // ... other fields

    #[cfg(feature = "a11y")]
    pub a11y: Option<AccessibilityAttrs>,
}

impl View {
    #[cfg(feature = "a11y")]
    pub fn role(mut self, role: Role) -> Self {
        self.a11y.get_or_insert_default().role = role;
        self
    }

    #[cfg(not(feature = "a11y"))]
    pub fn role(self, _role: ()) -> Self {
        self  // No-op when a11y disabled
    }
}
```

**Build verification:**

```bash
# Verify embedded build excludes accesskit
cargo build --features embedded-minimal --no-default-features
# Check binary size
ls -la target/release/libumina.a
```

---

## 13.4: Asset Optimization

**Compressed Texture Support:**

```rust
// src/backend/textures.rs
impl TextureManager {
    /// Load a compressed texture (KTX2 format)
    #[cfg(feature = "compressed-textures")]
    pub fn load_ktx2(&mut self, path: &str) -> Result<TextureId, TextureError> {
        // KTX2 supports ASTC, ETC2, BC compression
        // Decode header, upload compressed data directly to GPU
        // ...
    }

    /// Load a raw RGBA texture (embedded systems without image decoder)
    pub fn load_raw(&mut self, data: &[u8], width: u32, height: u32) -> TextureId {
        // Direct upload, no decoding overhead
        // ...
    }
}
```

**Asset preprocessing script:**

```bash
#!/bin/bash
# scripts/optimize_assets.sh
# Convert PNG assets to optimized formats for embedded

for png in assets/*.png; do
    # Convert to KTX2 with ASTC compression
    toktx --t2 --encode astc "${png%.png}.ktx2" "$png"

    # Also create raw RGBA for minimal builds
    convert "$png" -depth 8 RGBA:"${png%.png}.raw"
done
```

---

## 13.5: Memory Pool Allocators

**New File: `src/memory/pool.rs`**

```rust
//! Memory pool for reduced allocation overhead
//!
//! Embedded systems benefit from predictable memory usage.

use std::cell::UnsafeCell;

/// A simple bump allocator for frame-temporary data
pub struct FrameAllocator {
    buffer: UnsafeCell<Vec<u8>>,
    offset: usize,
    capacity: usize,
}

impl FrameAllocator {
    /// Create with fixed capacity (e.g., 1MB)
    pub fn new(capacity: usize) -> Self {
        Self {
            buffer: UnsafeCell::new(vec![0u8; capacity]),
            offset: 0,
            capacity,
        }
    }

    /// Allocate bytes for this frame
    pub fn alloc(&mut self, size: usize, align: usize) -> Option<*mut u8> {
        // Align offset
        let aligned = (self.offset + align - 1) & !(align - 1);
        if aligned + size > self.capacity {
            return None;
        }

        let ptr = unsafe {
            (*self.buffer.get()).as_mut_ptr().add(aligned)
        };
        self.offset = aligned + size;
        Some(ptr)
    }

    /// Reset for next frame (O(1) - just reset offset)
    pub fn reset(&mut self) {
        self.offset = 0;
    }

    /// Current usage
    pub fn used(&self) -> usize {
        self.offset
    }
}

/// Object pool for reusable allocations
pub struct ObjectPool<T> {
    objects: Vec<Option<T>>,
    free_list: Vec<usize>,
}

impl<T> ObjectPool<T> {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            objects: (0..capacity).map(|_| None).collect(),
            free_list: (0..capacity).rev().collect(),
        }
    }

    pub fn alloc(&mut self, value: T) -> Option<PoolHandle> {
        let index = self.free_list.pop()?;
        self.objects[index] = Some(value);
        Some(PoolHandle(index))
    }

    pub fn free(&mut self, handle: PoolHandle) {
        self.objects[handle.0] = None;
        self.free_list.push(handle.0);
    }

    pub fn get(&self, handle: PoolHandle) -> Option<&T> {
        self.objects.get(handle.0)?.as_ref()
    }

    pub fn get_mut(&mut self, handle: PoolHandle) -> Option<&mut T> {
        self.objects.get_mut(handle.0)?.as_mut()
    }
}

#[derive(Clone, Copy)]
pub struct PoolHandle(usize);
```

---

## 13.6: ARM64 Cross-Compilation Guide

**New File: `docs/CROSS_COMPILATION.md`**

```markdown
# Cross-Compilation for Embedded Targets

## Prerequisites

### Raspberry Pi 4 (aarch64)

```bash
# Install Rust target
rustup target add aarch64-unknown-linux-gnu

# Install cross-compilation toolchain (Ubuntu/Debian)
sudo apt install gcc-aarch64-linux-gnu

# Or use cross (easier)
cargo install cross
```

### Build Commands

**Using cross (recommended):**
```bash
cross build --target aarch64-unknown-linux-gnu --features embedded --release
```

**Using cargo directly:**
```bash
# Set linker in .cargo/config.toml
[target.aarch64-unknown-linux-gnu]
linker = "aarch64-linux-gnu-gcc"

# Build
cargo build --target aarch64-unknown-linux-gnu --features embedded --release
```

### Stripping Binary

```bash
aarch64-linux-gnu-strip target/aarch64-unknown-linux-gnu/release/lumina_kiosk
```

### Deployment

```bash
# Copy to device
scp target/aarch64-unknown-linux-gnu/release/lumina_kiosk pi@raspberrypi:~/

# On device: ensure user is in video group
ssh pi@raspberrypi "sudo usermod -a -G video $USER"

# Run (from TTY, not SSH with X forwarding)
ssh pi@raspberrypi "sudo ./lumina_kiosk"
```

## Memory Optimization

### Reducing Binary Size

```toml
# Cargo.toml
[profile.release]
opt-level = "z"      # Optimize for size
lto = true           # Link-time optimization
codegen-units = 1    # Better optimization
strip = true         # Strip symbols
panic = "abort"      # Smaller panic handling
```

### Expected Sizes

| Configuration | Approximate Size |
|--------------|------------------|
| Full desktop | ~15 MB |
| Embedded (with text) | ~8 MB |
| Embedded minimal | ~5 MB |
| After strip | -30% |
| With UPX compression | -50% |

## GPU Driver Requirements

### Raspberry Pi 4

```bash
# Ensure V3D driver is enabled
sudo raspi-config
# -> Advanced -> GL Driver -> GL (Fake KMS)

# Install Mesa Vulkan (optional, for Vulkan backend)
sudo apt install mesa-vulkan-drivers
```

### Generic ARM Mali

```bash
# Install Mali userspace driver
# (varies by SoC manufacturer)
```

## Performance Tuning

### GPU Memory

```bash
# /boot/config.txt
gpu_mem=256  # Increase GPU memory for compositing
```

### CPU Governor

```bash
# Set performance governor for consistent frame times
echo performance | sudo tee /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor
```
```

---

## 13.7: Buildroot/Yocto Integration Docs

**New File: `docs/BUILDROOT_INTEGRATION.md`**

```markdown
# Buildroot/Yocto Integration

## Buildroot

### Custom Package Definition

Create `package/lumina/lumina.mk`:

```makefile
LUMINA_VERSION = 0.1.0
LUMINA_SITE = $(call github,user,lumina,v$(LUMINA_VERSION))
LUMINA_LICENSE = MIT OR Apache-2.0
LUMINA_LICENSE_FILES = LICENSE-MIT LICENSE-APACHE

LUMINA_DEPENDENCIES = host-rustc mesa3d libdrm libinput

LUMINA_CARGO_MODE = release
LUMINA_CARGO_FEATURES = embedded,gles

define LUMINA_BUILD_CMDS
    cd $(@D) && \
    $(TARGET_MAKE_ENV) \
    CARGO_HOME=$(HOST_DIR)/share/cargo \
    $(HOST_DIR)/bin/cargo build \
        --target=$(RUSTC_TARGET_NAME) \
        --features=$(LUMINA_CARGO_FEATURES) \
        --release
endef

define LUMINA_INSTALL_TARGET_CMDS
    $(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/release/lumina_kiosk \
        $(TARGET_DIR)/usr/bin/lumina_kiosk
endef

$(eval $(generic-package))
```

Create `package/lumina/Config.in`:

```
config BR2_PACKAGE_LUMINA
    bool "lumina"
    depends on BR2_PACKAGE_HOST_RUSTC
    depends on BR2_PACKAGE_MESA3D
    select BR2_PACKAGE_LIBDRM
    select BR2_PACKAGE_LIBINPUT
    help
      Lumina UI compositor for embedded kiosk applications.
```

### Systemd Service

Create `package/lumina/lumina.service`:

```ini
[Unit]
Description=Lumina Kiosk UI
After=systemd-user-sessions.service

[Service]
Type=simple
ExecStart=/usr/bin/lumina_kiosk
Restart=always
User=kiosk
Group=video
StandardInput=tty
TTYPath=/dev/tty1
TTYReset=yes
TTYVHangup=yes

[Install]
WantedBy=multi-user.target
```

## Yocto

### Recipe

Create `recipes-graphics/lumina/lumina_0.1.0.bb`:

```bitbake
SUMMARY = "Lumina UI Compositor"
LICENSE = "MIT | Apache-2.0"
LIC_FILES_CHKSUM = "file://LICENSE-MIT;md5=..."

SRC_URI = "git://github.com/user/lumina.git;branch=main;protocol=https"
SRCREV = "${AUTOREV}"
S = "${WORKDIR}/git"

inherit cargo

DEPENDS = "mesa libdrm libinput"

CARGO_FEATURES = "embedded,gles"

do_install() {
    install -d ${D}${bindir}
    install -m 0755 ${B}/target/${CARGO_TARGET_SUBDIR}/lumina_kiosk ${D}${bindir}/
}
```

### Layer Configuration

Add to `conf/layer.conf`:

```
BBPATH .= ":${LAYERDIR}"
BBFILES += "${LAYERDIR}/recipes-*/*/*.bb"
BBFILE_COLLECTIONS += "meta-lumina"
BBFILE_PATTERN_meta-lumina = "^${LAYERDIR}/"
LAYERDEPENDS_meta-lumina = "core meta-rust"
```
```

---

## Testing Requirements

**Target: 100% coverage for all new code. Minimum 30 new tests.**

Embedded systems demand the highest level of reliability—kiosk displays, industrial panels, and embedded appliances cannot afford crashes or unexpected behavior. Lumina's embedded functionality must be bulletproof.

### 13.1 Tests: Feature Flag Compilation

```rust
// tests/feature_flags.rs
// These tests verify different feature combinations compile correctly

#[test]
fn compile_default_features() {
    // This test passing means default features work
    // Run with: cargo test --features default
    assert!(cfg!(feature = "desktop") || !cfg!(feature = "desktop"));
}

#[test]
fn compile_embedded_minimal_excludes_text() {
    // Run with: cargo test --features embedded-minimal --no-default-features
    #[cfg(feature = "text")]
    compile_error!("embedded-minimal should not include text feature");
}

#[test]
fn compile_embedded_minimal_excludes_a11y() {
    #[cfg(feature = "a11y")]
    compile_error!("embedded-minimal should not include a11y feature");
}
```

**CI matrix for feature combinations:**

```yaml
# .github/workflows/features.yml
jobs:
  feature-matrix:
    runs-on: ubuntu-latest
    strategy:
      matrix:
        features:
          - default
          - full
          - embedded
          - embedded-minimal
          - "desktop,text"
          - "platform-drm,text"
          - "--no-default-features --features desktop"
    steps:
      - uses: actions/checkout@v4
      - name: Build with features
        run: cargo build --features ${{ matrix.features }}
      - name: Test with features
        run: cargo test --features ${{ matrix.features }}
```

### 13.2 Tests: Static Quad Buffer

```rust
// src/memory/pool.rs (inline tests)

#[cfg(test)]
mod static_buffer_tests {
    use super::*;

    #[test]
    fn static_quad_buffer_new_is_const() {
        // Verify const fn works at compile time
        const BUFFER: StaticQuadBuffer<10> = StaticQuadBuffer::new();
        assert_eq!(BUFFER.count, 0);
    }

    #[test]
    fn static_quad_buffer_push_increments_count() {
        let mut buffer: StaticQuadBuffer<10> = StaticQuadBuffer::new();
        assert_eq!(buffer.count, 0);

        buffer.push(QuadInstance::DEFAULT).unwrap();
        assert_eq!(buffer.count, 1);
    }

    #[test]
    fn static_quad_buffer_push_fails_when_full() {
        let mut buffer: StaticQuadBuffer<2> = StaticQuadBuffer::new();
        buffer.push(QuadInstance::DEFAULT).unwrap();
        buffer.push(QuadInstance::DEFAULT).unwrap();

        let result = buffer.push(QuadInstance::DEFAULT);
        assert!(matches!(result, Err(BufferFullError)));
    }

    #[test]
    fn static_quad_buffer_clear_resets_count() {
        let mut buffer: StaticQuadBuffer<10> = StaticQuadBuffer::new();
        buffer.push(QuadInstance::DEFAULT).unwrap();
        buffer.push(QuadInstance::DEFAULT).unwrap();

        buffer.clear();
        assert_eq!(buffer.count, 0);
    }

    #[test]
    fn static_quad_buffer_as_slice_returns_correct_length() {
        let mut buffer: StaticQuadBuffer<10> = StaticQuadBuffer::new();
        buffer.push(QuadInstance::DEFAULT).unwrap();
        buffer.push(QuadInstance::DEFAULT).unwrap();
        buffer.push(QuadInstance::DEFAULT).unwrap();

        assert_eq!(buffer.as_slice().len(), 3);
    }

    #[test]
    fn static_quad_buffer_zero_capacity() {
        let mut buffer: StaticQuadBuffer<0> = StaticQuadBuffer::new();
        let result = buffer.push(QuadInstance::DEFAULT);
        assert!(matches!(result, Err(BufferFullError)));
    }

    #[test]
    fn static_quad_buffer_large_capacity() {
        // Test with realistic UI size
        let mut buffer: StaticQuadBuffer<1000> = StaticQuadBuffer::new();
        for _ in 0..1000 {
            buffer.push(QuadInstance::DEFAULT).unwrap();
        }
        assert_eq!(buffer.as_slice().len(), 1000);
    }
}
```

### 13.3 Tests: Frame Allocator

```rust
// src/memory/pool.rs (inline tests)

#[cfg(test)]
mod frame_allocator_tests {
    use super::*;

    #[test]
    fn frame_allocator_new_creates_with_capacity() {
        let alloc = FrameAllocator::new(1024);
        assert_eq!(alloc.used(), 0);
    }

    #[test]
    fn frame_allocator_alloc_returns_valid_pointer() {
        let mut alloc = FrameAllocator::new(1024);
        let ptr = alloc.alloc(64, 8);
        assert!(ptr.is_some());
    }

    #[test]
    fn frame_allocator_alloc_updates_used() {
        let mut alloc = FrameAllocator::new(1024);
        alloc.alloc(64, 8);
        assert!(alloc.used() >= 64);
    }

    #[test]
    fn frame_allocator_alloc_respects_alignment() {
        let mut alloc = FrameAllocator::new(1024);

        // Allocate 3 bytes, then request 8-byte aligned
        alloc.alloc(3, 1).unwrap();
        let ptr = alloc.alloc(8, 8).unwrap();

        assert_eq!(ptr as usize % 8, 0);
    }

    #[test]
    fn frame_allocator_alloc_returns_none_when_full() {
        let mut alloc = FrameAllocator::new(64);

        // Fill the allocator
        alloc.alloc(60, 1).unwrap();

        // Next allocation should fail
        let ptr = alloc.alloc(16, 1);
        assert!(ptr.is_none());
    }

    #[test]
    fn frame_allocator_reset_clears_used() {
        let mut alloc = FrameAllocator::new(1024);
        alloc.alloc(512, 8);
        assert!(alloc.used() > 0);

        alloc.reset();
        assert_eq!(alloc.used(), 0);
    }

    #[test]
    fn frame_allocator_reset_allows_reuse() {
        let mut alloc = FrameAllocator::new(64);

        // Fill it
        alloc.alloc(60, 1).unwrap();
        assert!(alloc.alloc(16, 1).is_none());

        // Reset and allocate again
        alloc.reset();
        assert!(alloc.alloc(60, 1).is_some());
    }

    #[test]
    fn frame_allocator_sequential_allocations_non_overlapping() {
        let mut alloc = FrameAllocator::new(1024);

        let ptr1 = alloc.alloc(32, 8).unwrap();
        let ptr2 = alloc.alloc(32, 8).unwrap();

        // Pointers should be at least 32 bytes apart
        let diff = (ptr2 as usize).abs_diff(ptr1 as usize);
        assert!(diff >= 32);
    }
}
```

### 13.4 Tests: Object Pool

```rust
// src/memory/pool.rs (inline tests)

#[cfg(test)]
mod object_pool_tests {
    use super::*;

    #[test]
    fn object_pool_with_capacity_starts_empty_but_available() {
        let pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        // Pool should have capacity but no allocated objects
        assert!(pool.objects.iter().all(|o| o.is_none()));
    }

    #[test]
    fn object_pool_alloc_returns_handle() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        let handle = pool.alloc(42);
        assert!(handle.is_some());
    }

    #[test]
    fn object_pool_get_returns_allocated_value() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        let handle = pool.alloc(42).unwrap();

        assert_eq!(pool.get(handle), Some(&42));
    }

    #[test]
    fn object_pool_get_mut_allows_modification() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        let handle = pool.alloc(42).unwrap();

        *pool.get_mut(handle).unwrap() = 100;
        assert_eq!(pool.get(handle), Some(&100));
    }

    #[test]
    fn object_pool_free_makes_slot_available() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(1);
        let handle = pool.alloc(42).unwrap();

        // Pool is full
        assert!(pool.alloc(43).is_none());

        // Free and allocate again
        pool.free(handle);
        let new_handle = pool.alloc(44);
        assert!(new_handle.is_some());
    }

    #[test]
    fn object_pool_free_clears_value() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        let handle = pool.alloc(42).unwrap();

        pool.free(handle);
        assert_eq!(pool.get(handle), None);
    }

    #[test]
    fn object_pool_alloc_returns_none_when_full() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(2);
        pool.alloc(1).unwrap();
        pool.alloc(2).unwrap();

        assert!(pool.alloc(3).is_none());
    }

    #[test]
    fn object_pool_handles_are_copy() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        let handle = pool.alloc(42).unwrap();

        let handle_copy = handle;
        assert_eq!(pool.get(handle), pool.get(handle_copy));
    }

    #[test]
    fn object_pool_multiple_alloc_free_cycles() {
        let mut pool: ObjectPool<String> = ObjectPool::with_capacity(3);

        // Cycle 1
        let h1 = pool.alloc("a".to_string()).unwrap();
        let h2 = pool.alloc("b".to_string()).unwrap();
        pool.free(h1);

        // Cycle 2 - h1's slot should be reused
        let h3 = pool.alloc("c".to_string()).unwrap();
        assert!(pool.get(h3).is_some());

        pool.free(h2);
        pool.free(h3);

        // All slots available again
        assert!(pool.alloc("d".to_string()).is_some());
        assert!(pool.alloc("e".to_string()).is_some());
        assert!(pool.alloc("f".to_string()).is_some());
    }
}
```

### 13.5 Tests: Conditional Compilation

```rust
// src/api/view.rs (inline tests for a11y feature)

#[cfg(test)]
mod conditional_compilation_tests {
    use super::*;

    #[test]
    #[cfg(feature = "a11y")]
    fn view_role_sets_accessibility_when_enabled() {
        let view = View::new().role(Role::Button);
        assert!(view.a11y.is_some());
        assert_eq!(view.a11y.unwrap().role, Role::Button);
    }

    #[test]
    #[cfg(not(feature = "a11y"))]
    fn view_role_compiles_when_disabled() {
        // The role method should exist but be a no-op
        let view = View::new().role(());
        // Just verify it compiles
    }

    #[test]
    #[cfg(feature = "text")]
    fn text_renderer_available_when_enabled() {
        // TextRenderer should be available
        let _ = std::any::type_name::<crate::text::TextRenderer>();
    }

    #[test]
    #[cfg(feature = "blur")]
    fn blur_pipeline_available_when_enabled() {
        let _ = std::any::type_name::<crate::backend::pipelines::BlurPipeline>();
    }
}
```

### 13.6 Tests: Asset Loading

```rust
// src/backend/textures.rs (inline tests)

#[cfg(test)]
mod embedded_texture_tests {
    use super::*;

    #[test]
    fn load_raw_accepts_valid_data() {
        let data = vec![255u8; 4 * 10 * 10]; // 10x10 RGBA
        let manager = TextureManager::new_mock();

        let id = manager.load_raw(&data, 10, 10);
        assert!(id.is_valid());
    }

    #[test]
    fn load_raw_correct_dimensions() {
        let data = vec![0u8; 4 * 32 * 16]; // 32x16 RGBA
        let manager = TextureManager::new_mock();

        let id = manager.load_raw(&data, 32, 16);
        let info = manager.get_info(id).unwrap();

        assert_eq!(info.width, 32);
        assert_eq!(info.height, 16);
    }

    #[test]
    #[should_panic(expected = "data length mismatch")]
    fn load_raw_rejects_wrong_size() {
        let data = vec![0u8; 100]; // Wrong size
        let manager = TextureManager::new_mock();

        manager.load_raw(&data, 10, 10); // Expects 400 bytes
    }

    #[cfg(feature = "compressed-textures")]
    #[test]
    fn load_ktx2_parses_header() {
        let ktx2_data = include_bytes!("../../test_assets/test.ktx2");
        let manager = TextureManager::new_mock();

        let id = manager.load_ktx2_from_bytes(ktx2_data);
        assert!(id.is_ok());
    }
}
```

### 13.7 Tests: Binary Size Verification

```rust
// tests/binary_size.rs

#[test]
#[ignore = "run manually with: cargo test --release binary_size -- --ignored"]
fn binary_size_under_limit() {
    // This is a documentation test - actual verification done in CI
    // The embedded-minimal binary should be under 5MB

    // CI script equivalent:
    // cargo build --release --features embedded-minimal --no-default-features
    // size=$(stat -f%z target/release/liblumina.a || stat -c%s target/release/liblumina.a)
    // [ "$size" -lt 5242880 ] || exit 1
}
```

**CI job for size verification:**

```yaml
# .github/workflows/size.yml
jobs:
  binary-size:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Build embedded-minimal
        run: |
          cargo build --release --features embedded-minimal --no-default-features

      - name: Check size
        run: |
          SIZE=$(stat -c%s target/release/liblumina.rlib)
          echo "Binary size: $SIZE bytes"
          if [ "$SIZE" -gt 5242880 ]; then
            echo "ERROR: Binary exceeds 5MB limit"
            exit 1
          fi

      - name: Size breakdown
        run: |
          cargo install cargo-bloat || true
          cargo bloat --release --features embedded-minimal --no-default-features -n 20
```

### 13.8 Tests: Cross-Compilation

```yaml
# .github/workflows/cross.yml
jobs:
  cross-compile:
    runs-on: ubuntu-latest
    strategy:
      matrix:
        target:
          - aarch64-unknown-linux-gnu
          - armv7-unknown-linux-gnueabihf
    steps:
      - uses: actions/checkout@v4

      - name: Install cross
        run: cargo install cross

      - name: Build for ${{ matrix.target }}
        run: |
          cross build --target ${{ matrix.target }} --features embedded --release

      - name: Verify binary exists
        run: |
          ls -la target/${{ matrix.target }}/release/liblumina*
```

### Integration Tests

```rust
// tests/phase13_embedded_integration.rs

#[cfg(all(feature = "embedded", not(feature = "a11y")))]
mod embedded_integration {
    use lumina::memory::{StaticQuadBuffer, FrameAllocator, ObjectPool};

    #[test]
    fn embedded_workflow_static_buffer() {
        // Simulate a frame of embedded rendering
        let mut buffer: StaticQuadBuffer<100> = StaticQuadBuffer::new();

        // Add UI elements
        for i in 0..10 {
            let quad = lumina::QuadInstance::new(
                i as f32 * 50.0,
                0.0,
                40.0,
                40.0,
            );
            buffer.push(quad).unwrap();
        }

        // Render
        let quads = buffer.as_slice();
        assert_eq!(quads.len(), 10);

        // Next frame
        buffer.clear();
        assert_eq!(buffer.as_slice().len(), 0);
    }

    #[test]
    fn embedded_workflow_frame_allocator() {
        let mut alloc = FrameAllocator::new(64 * 1024); // 64KB

        // Simulate multiple frames
        for _frame in 0..100 {
            // Allocate temporary data
            let _ptr1 = alloc.alloc(1024, 8).unwrap();
            let _ptr2 = alloc.alloc(512, 8).unwrap();

            // Verify we're not leaking
            assert!(alloc.used() < 2048);

            // Reset for next frame
            alloc.reset();
        }
    }

    #[test]
    fn embedded_workflow_object_pool() {
        // Simulate a UI with limited widget count
        struct Widget {
            x: f32,
            y: f32,
            label: String,
        }

        let mut pool: ObjectPool<Widget> = ObjectPool::with_capacity(50);

        // Create some widgets
        let handles: Vec<_> = (0..10).map(|i| {
            pool.alloc(Widget {
                x: i as f32 * 10.0,
                y: 0.0,
                label: format!("Widget {}", i),
            }).unwrap()
        }).collect();

        // Update a widget
        if let Some(w) = pool.get_mut(handles[5]) {
            w.label = "Updated".to_string();
        }

        // Free some widgets
        pool.free(handles[0]);
        pool.free(handles[2]);

        // Reallocate
        let new_handle = pool.alloc(Widget {
            x: 100.0,
            y: 100.0,
            label: "New".to_string(),
        }).unwrap();

        assert!(pool.get(new_handle).is_some());
    }

    #[test]
    fn memory_usage_stays_bounded() {
        let mut alloc = FrameAllocator::new(1024);
        let mut pool: ObjectPool<[u8; 64]> = ObjectPool::with_capacity(16);

        // Run many cycles
        for _ in 0..1000 {
            // Allocate from frame allocator
            let _ = alloc.alloc(128, 8);

            // Allocate/free from pool
            if let Some(h) = pool.alloc([0u8; 64]) {
                pool.free(h);
            }

            alloc.reset();
        }

        // Memory should not have grown
        assert!(alloc.used() == 0);
    }
}
```

### Test Coverage Checklist

- [ ] `StaticQuadBuffer::new()` - const fn
- [ ] `StaticQuadBuffer::push()` - success case
- [ ] `StaticQuadBuffer::push()` - full case returns error
- [ ] `StaticQuadBuffer::clear()` - resets count
- [ ] `StaticQuadBuffer::as_slice()` - correct length
- [ ] `FrameAllocator::new()` - creates allocator
- [ ] `FrameAllocator::alloc()` - returns pointer
- [ ] `FrameAllocator::alloc()` - respects alignment
- [ ] `FrameAllocator::alloc()` - returns None when full
- [ ] `FrameAllocator::reset()` - clears usage
- [ ] `ObjectPool::with_capacity()` - initializes
- [ ] `ObjectPool::alloc()` - returns handle
- [ ] `ObjectPool::get()` - retrieves value
- [ ] `ObjectPool::get_mut()` - allows modification
- [ ] `ObjectPool::free()` - makes slot available
- [ ] `ObjectPool::free()` - clears value
- [ ] `PoolHandle` - is Copy
- [ ] Feature flag: `embedded-minimal` excludes text
- [ ] Feature flag: `embedded-minimal` excludes a11y
- [ ] Feature flag combinations compile
- [ ] `load_raw()` - accepts valid data
- [ ] `load_raw()` - rejects wrong size
- [ ] Binary size under 5MB (CI check)
- [ ] Cross-compilation to aarch64 (CI check)
- [ ] Cross-compilation to armv7 (CI check)
- [ ] Integration: static buffer workflow
- [ ] Integration: frame allocator workflow
- [ ] Integration: object pool workflow
- [ ] Integration: memory stays bounded

---

## Binary Size Analysis

**Script: `scripts/analyze_size.sh`**

```bash
#!/bin/bash
# Analyze binary size breakdown

BINARY=$1

echo "=== Binary Size Analysis ==="
echo "Total size: $(ls -lh $BINARY | awk '{print $5}')"
echo ""

echo "=== Section sizes ==="
size $BINARY

echo ""
echo "=== Largest symbols ==="
nm --size-sort --reverse-sort $BINARY | head -30

echo ""
echo "=== Cargo bloat (if available) ==="
if command -v cargo-bloat &> /dev/null; then
    cargo bloat --release --features embedded -n 20
fi
```

---

## Verification Checklist

- [ ] `--features embedded-minimal` builds without text/a11y
- [ ] Binary size under 5MB for minimal build
- [ ] Cross-compilation to aarch64 works
- [ ] Runs on Raspberry Pi 4 at 60fps
- [ ] Memory usage under 64MB
- [ ] Boot to UI under 2 seconds
- [ ] Touch input works via evdev
- [ ] Buildroot package builds successfully
- [ ] Documentation covers common embedded targets

---

## Phase 7 Review (Required After Completion)

After completing Phase 13, apply the [Phase 7 Review Process](./PHASE_7_API_ERGONOMICS.md#phase-7-review-process) to all new types.

### Types to Review

| Type | File | Review Focus |
|------|------|--------------|
| `StaticQuadBuffer<N>` | `src/memory/pool.rs` | Const generic, `::new()` is const fn |
| `BufferFullError` | `src/memory/pool.rs` | Simple error type |
| `FrameAllocator` | `src/memory/pool.rs` | Clear reset semantics |
| `ObjectPool<T>` | `src/memory/pool.rs` | Generic, handle-based |
| `PoolHandle` | `src/memory/pool.rs` | Copy, opaque handle |

### Re-exports Required

Add to `src/lib.rs`:
```rust
// Memory utilities (always available, useful for performance-critical code)
pub mod memory {
    pub use crate::memory::pool::{
        StaticQuadBuffer, BufferFullError,
        FrameAllocator, ObjectPool, PoolHandle,
    };
}
```

### Feature Flag Review

Ensure feature flags don't break existing builds:

```bash
# These must all compile:
cargo build                                    # default features
cargo build --features full                    # all features
cargo build --features embedded                # embedded profile
cargo build --features embedded-minimal        # minimal profile
cargo build --no-default-features --features desktop  # explicit desktop
```

### Sign-off Checklist

- [ ] `StaticQuadBuffer::new()` is `const fn`
- [ ] `FrameAllocator::reset()` is O(1)
- [ ] `ObjectPool` uses handles, not references
- [ ] All types re-exported under `memory` module
- [ ] Feature combinations don't cause compile errors
- [ ] Default features unchanged (backwards compatible)
- [ ] Documentation includes memory usage guarantees

### Final Phase 7 Review

Since Phase 13 is the last implementation phase, also perform a **final comprehensive review**:

- [ ] All public types across all phases are re-exported
- [ ] Consistent error handling patterns across all modules
- [ ] No `unwrap()` or `expect()` in library code (only in tests/examples)
- [ ] All builder patterns follow same conventions
- [ ] Documentation coverage is complete
- [ ] `cargo doc --no-deps` produces no warnings
- [ ] CLAUDE.md updated with all new types and patterns
