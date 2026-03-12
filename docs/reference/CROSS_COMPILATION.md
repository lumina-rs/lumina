# Cross-Compilation for Embedded Targets

This guide covers cross-compiling Lumina for embedded ARM devices like Raspberry Pi, industrial panels, and kiosk systems.

## Prerequisites

### Raspberry Pi 4 (aarch64)

```bash
# Install Rust target
rustup target add aarch64-unknown-linux-gnu

# Install cross-compilation toolchain (Ubuntu/Debian)
sudo apt install gcc-aarch64-linux-gnu

# Or use cross (easier, recommended)
cargo install cross
```

### Raspberry Pi 3/Zero (armv7)

```bash
# Install Rust target
rustup target add armv7-unknown-linux-gnueabihf

# Install cross-compilation toolchain (Ubuntu/Debian)
sudo apt install gcc-arm-linux-gnueabihf
```

## Build Commands

### Using cross (Recommended)

[cross](https://github.com/cross-rs/cross) handles toolchain setup automatically using Docker:

```bash
# Raspberry Pi 4 / ARM64
cross build --target aarch64-unknown-linux-gnu --features embedded --release

# Raspberry Pi 3 / ARM32
cross build --target armv7-unknown-linux-gnueabihf --features embedded --release

# Minimal build (no text rendering)
cross build --target aarch64-unknown-linux-gnu --features embedded-minimal --release
```

### Using cargo directly

Create `.cargo/config.toml` in your project:

```toml
[target.aarch64-unknown-linux-gnu]
linker = "aarch64-linux-gnu-gcc"

[target.armv7-unknown-linux-gnueabihf]
linker = "arm-linux-gnueabihf-gcc"
```

Then build:

```bash
cargo build --target aarch64-unknown-linux-gnu --features embedded --release
```

## Stripping Binary

Reduce binary size by stripping debug symbols:

```bash
# ARM64
aarch64-linux-gnu-strip target/aarch64-unknown-linux-gnu/release/your_app

# ARM32
arm-linux-gnueabihf-strip target/armv7-unknown-linux-gnueabihf/release/your_app
```

## Deployment

```bash
# Copy to device
scp target/aarch64-unknown-linux-gnu/release/your_app pi@raspberrypi:~/

# On device: ensure user is in video group for DRM access
ssh pi@raspberrypi "sudo usermod -a -G video $USER"

# Run (from TTY, not SSH with X forwarding)
ssh pi@raspberrypi "sudo ./your_app"
```

## Memory Optimization

### Reducing Binary Size

Add to your `Cargo.toml`:

```toml
[profile.release]
opt-level = "z"      # Optimize for size
lto = true           # Link-time optimization
codegen-units = 1    # Better optimization
strip = true         # Strip symbols
panic = "abort"      # Smaller panic handling
```

Or use the pre-configured embedded profile:

```bash
cargo build --target aarch64-unknown-linux-gnu --features embedded --profile embedded
```

### Expected Sizes

| Configuration | Approximate Size |
|--------------|------------------|
| Full desktop | ~15 MB |
| Embedded (with text) | ~8 MB |
| Embedded minimal | ~5 MB |
| After strip | -30% |
| With UPX compression | -50% |

### UPX Compression (Optional)

For extremely constrained systems:

```bash
# Install UPX
sudo apt install upx

# Compress binary (irreversible)
upx --best target/aarch64-unknown-linux-gnu/release/your_app
```

## GPU Driver Requirements

### Raspberry Pi 4

```bash
# Ensure V3D driver is enabled
sudo raspi-config
# -> Advanced -> GL Driver -> GL (Fake KMS)

# For Vulkan (optional, experimental)
sudo apt install mesa-vulkan-drivers
```

### Raspberry Pi 5

The Pi 5 has better GPU support out of the box:

```bash
# Vulkan should work with mesa
sudo apt install mesa-vulkan-drivers
```

### Generic ARM Mali

Mali GPU support varies by SoC manufacturer. Generally:

```bash
# Install Mali userspace driver (varies by vendor)
# Check your SoC documentation for specific instructions
```

## Performance Tuning

### GPU Memory

Edit `/boot/config.txt` (Raspberry Pi):

```ini
# Increase GPU memory for compositing
gpu_mem=256
```

### CPU Governor

Set performance governor for consistent frame times:

```bash
# Temporary (until reboot)
echo performance | sudo tee /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor

# Permanent: add to /etc/rc.local or systemd service
```

### Disable Compositor (if using X11)

If running under X11, disable the desktop compositor:

```bash
# LXDE
pcmanfm --desktop-off

# Or run from a bare TTY with DRM/KMS
```

## Feature Combinations

| Use Case | Features | Notes |
|----------|----------|-------|
| Kiosk with text | `embedded` | DRM/KMS + text rendering |
| Icon-only display | `embedded-minimal` | Smallest binary, no text |
| Kiosk with touch | `embedded` | Includes evdev touch support |
| Full-featured | `embedded,blur,dev-tools` | For development/debugging |

## Troubleshooting

### "Permission denied" on /dev/dri/*

```bash
# Add user to video group
sudo usermod -a -G video $USER
# Log out and back in
```

### "No DRM devices found"

```bash
# Check if DRM is available
ls -la /dev/dri/

# Ensure kernel modules are loaded
lsmod | grep drm
```

### Black screen on boot

The DRM backend requires a TTY (not X11). Either:
1. Disable X11/Wayland and run from console
2. Use `chvt` to switch to a free TTY before running

```bash
sudo chvt 2  # Switch to TTY2
./your_app
```

### Slow performance

1. Check GPU memory allocation (`gpu_mem` in config.txt)
2. Ensure CPU governor is set to `performance`
3. Verify you're using the correct graphics backend (Vulkan/GLES)
4. Profile with `WGPU_TRACE=trace.txt` environment variable

## Example: Minimal Kiosk Application

```rust
use lumina::{View, Style, Color, StaticQuadBuffer, QuadInstance};

fn main() {
    // Use static buffer for predictable memory
    let mut quads: StaticQuadBuffer<100> = StaticQuadBuffer::new();

    // Build UI
    quads.push(
        QuadInstance::DEFAULT
            .at(100.0, 100.0)
            .size(200.0, 100.0)
            .color(0.2, 0.5, 0.8, 1.0)
            .corner_radius(8.0)
    ).unwrap();

    // Render loop...
}
```

## See Also

- [BUILDROOT_INTEGRATION.md](./BUILDROOT_INTEGRATION.md) - Buildroot/Yocto packaging
- [Phase 13 Documentation](./PHASE_13_EMBEDDED.md) - Full embedded optimization details
