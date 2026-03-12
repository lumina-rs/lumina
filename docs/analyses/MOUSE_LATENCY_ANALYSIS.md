# Mouse Latency Analysis

*Last updated: December 2025*

This document analyzes Lumina's mouse handling and late-latch implementation, examining how close we are to the theoretical minimum latency and what can be improved with safe Rust code.

## Project Constraints

Lumina enforces `#![deny(unsafe_code)]` in the public API (`src/lib.rs:21`). All latency improvements must be implementable without unsafe blocks.

## Current Architecture

Lumina's late-latch system uses three mechanisms:

1. **Lock-free atomics** (`src/backend/cursors.rs`): `CursorPosition` with `Acquire`/`Release` ordering
2. **Just-in-time sampling**: Cursor read immediately before `queue.write_buffer()` and submit
3. **Mailbox presentation**: `PresentMode::Mailbox` when available

**Current best-case latency: ~2-8ms** (Mailbox, 1000Hz mouse, 60Hz display)

---

## Solutions Sorted by Implementability

### Tier 1: Already Implemented (Safe)

These are already in Lumina and use only safe Rust.

| Solution | Platforms | Latency Saved | Code Location |
|----------|-----------|---------------|---------------|
| Atomic cursor state | All | ~14ms vs naive | `src/backend/cursors.rs` |
| Late uniform update | All | ~1-2ms | `compositor.update_late_uniforms()` |
| Mailbox present mode | Linux, Windows, some macOS | ~8-16ms vs FIFO | `src/backend/renderer.rs` |
| Frame latency = 2 | All | Prevents queue buildup | All examples |
| ControlFlow::Poll | All | ~1ms vs Wait | `late_latch_demo.rs` |

---

### Tier 2: Implementable Now with Safe Code

These can be added without any unsafe blocks.

#### 1. Combined Atomic Cursor (Prevent Torn Reads)

**Platforms:** All
**Potential Gain:** Prevents rare x/y desync (~0.1ms edge case)
**Complexity:** Low

Current implementation uses separate `AtomicU32` for x and y, which can theoretically read x from one update and y from another. Fix by packing both into `AtomicU64`:

```rust
pub struct CursorPosition {
    // Pack x (upper 32 bits) and y (lower 32 bits) into single atomic
    xy: AtomicU64,
    pressure: AtomicU32,
    sequence: AtomicU64,
}

impl CursorPosition {
    #[inline]
    pub fn update(&self, x: f32, y: f32) {
        let packed = ((x.to_bits() as u64) << 32) | (y.to_bits() as u64);
        self.xy.store(packed, Ordering::Release);
        self.sequence.fetch_add(1, Ordering::Release);
    }

    #[inline]
    pub fn read(&self) -> (f32, f32) {
        let packed = self.xy.load(Ordering::Acquire);
        let x = f32::from_bits((packed >> 32) as u32);
        let y = f32::from_bits(packed as u32);
        (x, y)
    }
}
```

**Status:** Ready to implement. Pure safe Rust.

---

#### 2. Extend evdev Input to Windowed Mode

**Platforms:** Linux only
**Potential Gain:** 0.5-1ms (bypasses winit event loop)
**Complexity:** Medium

The `evdev` crate is pure safe Rust. Currently only used in DRM mode. Could run a dedicated input polling thread in windowed mode:

```rust
// New: src/platform/input/threaded.rs
use std::sync::Arc;
use std::thread;

pub struct ThreadedInput {
    cursor: Arc<CursorPosition>,
    handle: Option<thread::JoinHandle<()>>,
}

impl ThreadedInput {
    pub fn spawn(cursor: Arc<CursorPosition>) -> Result<Self, InputError> {
        let cursor_clone = cursor.clone();
        let handle = thread::spawn(move || {
            let mut processor = InputProcessor::new().unwrap();
            loop {
                for event in processor.poll() {
                    if let InputEvent::PointerMotion { x, y, .. } = event {
                        cursor_clone.update(x as f32, y as f32);
                    }
                }
                // Poll at 1000Hz
                thread::sleep(Duration::from_micros(1000));
            }
        });
        Ok(Self { cursor, handle: Some(handle) })
    }
}
```

**Status:** Infrastructure exists in `src/platform/input/evdev.rs`. Needs thread wrapper.

**Caveats:**
- Requires `input` group membership
- Conflicts with compositor's pointer if both read same device
- Best suited for kiosk/gaming scenarios

---

#### 3. Input Thread Priority Elevation

**Platforms:** All (effectiveness varies)
**Potential Gain:** 0.1-0.5ms (reduces scheduling jitter)
**Complexity:** Low

Use the `thread-priority` crate (safe Rust) to elevate the input polling thread:

```rust
use thread_priority::{ThreadPriority, set_current_thread_priority};

fn input_thread() {
    // Elevate priority (best-effort, may require permissions)
    let _ = set_current_thread_priority(ThreadPriority::Max);

    loop {
        // Poll input...
    }
}
```

**Status:** Add `thread-priority` dependency. Safe API.

**Platform notes:**
- Linux: Requires `CAP_SYS_NICE` or running as root for real-time priority
- Windows: Works without elevation for `THREAD_PRIORITY_HIGHEST`
- macOS: Limited effect due to QoS system

---

#### 4. Acquire Surface Texture Later

**Platforms:** All
**Potential Gain:** 0-1ms (reduces time holding drawable)
**Complexity:** Low

Currently some examples acquire the surface texture early in the frame. Restructure to acquire as late as possible:

```rust
// Before (surface acquired early):
fn render(&mut self) {
    let output = self.surface.get_current_texture().unwrap();  // Early
    let cursor = self.engine.cursor().read();
    // ... build scene ...
    // ... encode commands ...
    gpu.queue.submit(...);
}

// After (surface acquired late):
fn render(&mut self) {
    let cursor = self.engine.cursor().read();
    // ... build scene ...

    // Acquire surface just before we need it
    let output = self.surface.get_current_texture().unwrap();  // Late
    // ... encode commands ...
    gpu.queue.submit(...);
}
```

**Status:** Review and update examples. No API changes needed.

---

#### 5. Spin-Wait Frame Pacing (Without Presentation Feedback)

**Platforms:** All
**Potential Gain:** Highly variable, potentially negative
**Complexity:** Low but risky

Without `VK_EXT_present_timing`, we can estimate vsync timing based on frame history:

```rust
pub struct FramePacer {
    last_present: Instant,
    frame_duration: Duration,  // e.g., 16.67ms for 60Hz
    render_time_avg: Duration, // Rolling average of render time
}

impl FramePacer {
    pub fn wait_for_optimal_start(&self) {
        let target = self.last_present + self.frame_duration
                   - self.render_time_avg
                   - Duration::from_millis(1);  // Safety margin

        while Instant::now() < target {
            std::hint::spin_loop();
        }
    }
}
```

**Status:** Implementable but **not recommended** without presentation feedback. Can cause stuttering if estimates are wrong.

---

#### 6. Reduce Cursor Trail History

**Platforms:** All
**Potential Gain:** 0.1-0.2ms (reduces per-frame work)
**Complexity:** Trivial

In `late_latch_demo.rs`, `TRAIL_LENGTH = 20`. Reducing this reduces CPU work between cursor read and GPU submit:

```rust
const TRAIL_LENGTH: usize = 10;  // Was 20
```

**Status:** Trivial change, minimal impact.

---

### Tier 3: Requires External Changes (Not Implementable in Lumina Alone)

These require upstream support or platform-specific unsafe code.

| Solution | Blocker | Platforms | Potential Gain |
|----------|---------|-----------|----------------|
| VK_EXT_present_timing | wgpu doesn't expose it | Linux, Windows | 5-10ms |
| VK_AMD_anti_lag | Mesa build flag, not code | Linux/AMD only | 5-15ms |
| Scanline racing | Needs presentation timestamps | Linux, Windows | 6-14ms |
| CAMetalLayer drawable count | wgpu doesn't expose Metal layer | macOS | 10-15ms |
| Per-draw cursor sampling | Requires shader + mapped buffer complexity | All | 1-2ms |
| Wayland direct scanout | Compositor handles automatically | Linux | Up to 16ms |

---

### Tier 4: Documentation-Only (User Action Required)

These aren't code changes but help users achieve lower latency.

#### A. Document High-Polling-Rate Mouse Benefits

**Platforms:** All
**User Action:** Use 1000Hz mouse instead of 125Hz

```markdown
## Recommended Hardware for Low Latency

- **Mouse:** 1000Hz+ polling rate (reduces input latency by ~7ms vs 125Hz)
- **Display:** 144Hz+ reduces frame time from 16.6ms to 6.9ms
- **Linux:** Use Wayland with Sway/Hyprland for tearing control
```

#### B. Document VK_AMD_anti_lag for Linux/AMD Users

**Platforms:** Linux with AMD GPU
**User Action:** Use distro with Mesa 25.3+ built with anti-lag layer

```markdown
## AMD Anti-Lag (Linux)

AMD GPUs on Mesa 25.3+ can enable automatic latency reduction:

1. Use a distro that builds Mesa with `-Dlayers=anti-lag` (e.g., CachyOS)
2. Or build Mesa from source with the flag enabled
3. No Lumina code changes required - works transparently
```

#### C. Document Present Mode Selection

**Platforms:** All
**User Action:** Understand tradeoffs

```markdown
## Present Mode Latency

| Mode | Latency | Tearing | Best For |
|------|---------|---------|----------|
| Immediate | Lowest | Yes | Competitive gaming |
| Mailbox | Low | No | Gaming, creative apps |
| Fifo | High | No | Video playback, battery |
```

---

## Summary: Safe Implementation Roadmap

| Priority | Solution | Platforms | Gain | Effort |
|----------|----------|-----------|------|--------|
| 1 | Combined AtomicU64 cursor | All | Edge case fix | 1 hour |
| 2 | Acquire surface late | All | 0-1ms | 2 hours |
| 3 | Document AMD anti-lag | Linux/AMD | 5-15ms | 30 min |
| 4 | Document present modes | All | User education | 30 min |
| 5 | evdev windowed thread | Linux | 0.5-1ms | 4 hours |
| 6 | Input thread priority | All | 0.1-0.5ms | 1 hour |

**Total safe-code improvements possible: ~1-3ms**

The remaining latency (~5-15ms) requires either:
- wgpu exposing `VK_EXT_present_timing`
- Platform-specific unsafe code
- External tooling (RTSS, Special K)

---

## Platform Impact Summary

| Platform | Safe Improvements Available | Current Best | Theoretical Best |
|----------|---------------------------|--------------|------------------|
| Linux/Vulkan | AtomicU64, evdev thread, priority, late acquire | ~3-8ms | ~2-3ms |
| Linux/AMD | Above + anti-lag (user config) | ~3-8ms | ~2-3ms |
| Windows | AtomicU64, priority, late acquire | ~4-10ms | ~3-5ms |
| macOS | AtomicU64, late acquire (minimal effect) | ~25-35ms | ~20-25ms |

---

## References

- [wgpu releases](https://github.com/gfx-rs/wgpu/releases) - Current: 28.0.0
- [Mesa VK_AMD_anti_lag](https://www.phoronix.com/news/Mesa-Vulkan-AMD-Anti-Lag)
- [thread-priority crate](https://crates.io/crates/thread-priority)
- [evdev crate](https://crates.io/crates/evdev)
