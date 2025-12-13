# RISC-V Support Plan

This document tracks the path to first-class RISC-V support in Lumina. It serves as a handoff for future contributors interested in bringing Lumina to RISC-V hardware.

## Current Status: Theoretically Compatible, Untested

Lumina is pure Rust with no architecture-specific code. In principle, it should cross-compile to RISC-V today. The practical blocker is GPU driver availability on RISC-V hardware.

| Component | RISC-V Ready | Notes |
|-----------|--------------|-------|
| Lumina core | Yes | Pure Rust, no arch-specific code |
| wgpu | Yes | Needs working Vulkan/GL driver |
| cosmic-text | Yes | Pure Rust |
| taffy | Yes | Pure Rust |
| glam | Yes | Scalar fallback when no SIMD |
| AccessKit | Untested | Should work on Linux |
| GPU drivers | Ecosystem gap | See hardware section |

## Why RISC-V Matters

RISC-V represents a shift toward open hardware that aligns with Lumina's values:
- **Open ISA** — No licensing fees, community-driven evolution
- **Growing ecosystem** — Increasing SBC availability, datacenter adoption
- **Linux-first** — Most RISC-V boards run Linux, our primary target
- **Long-term bet** — May become dominant in embedded/edge computing

Supporting RISC-V positions Lumina for hardware that doesn't exist yet but likely will within 3-5 years.

## Hardware Landscape (2025)

### Tier 1: Most Promising Near-Term

| Board | GPU | Driver Status | Est. Lumina Support |
|-------|-----|---------------|---------------------|
| **StarFive VisionFive 2** | IMG BXE-4-32 | Mesa WIP, Vulkan planned | 2025-2026 |
| **Milk-V Pioneer** | PCIe slot | Use discrete AMD/Intel | Works today (untested) |

### Tier 2: Potential Future Targets

| Board | GPU | Driver Status | Notes |
|-------|-----|---------------|-------|
| LicheePi 4A | IMG B-Series | Proprietary, limited | Wait for open drivers |
| Milk-V Mars | IMG GPU | Early | Watch progress |
| BeagleV-Ahead | DSP, no GPU | N/A | Software rendering only |
| Sipeed LicheePi | Varies | Varies | Evaluate per-model |

### Tier 3: No GPU (Software Rendering Only)

| Board | Notes |
|-------|-------|
| SiFive HiFive Unmatched | PCIe available, could add GPU |
| Milk-V Duo | Tiny, no GPU, not a target |
| Most dev boards | CPU evaluation focus |

## Technical Considerations

### SIMD / Vector Extensions

RISC-V Vector Extension (RVV) is still maturing:
- **RVV 1.0** ratified in 2021, hardware adoption ongoing
- **glam** falls back to scalar math automatically
- **Performance impact**: UI rendering is not heavily SIMD-bound; acceptable

When RVV becomes common, glam and other dependencies will add support. No action needed from Lumina.

### Memory Model

RISC-V has a relaxed memory model (RVWMO). Rust's atomics and wgpu handle this correctly. No special consideration needed.

### Endianness

RISC-V is little-endian (like x86, ARM). No byte-swapping issues expected.

## Validation Plan

### Phase 1: Cross-Compilation Verification
**Goal**: Confirm Lumina compiles for RISC-V
**Effort**: Low
**Prerequisites**: None

```bash
# Add target
rustup target add riscv64gc-unknown-linux-gnu

# Attempt build
cargo build --target riscv64gc-unknown-linux-gnu --no-default-features

# Build with features incrementally
cargo build --target riscv64gc-unknown-linux-gnu --features "desktop-minimal"
```

**Expected issues**:
- Linker configuration (need RISC-V cross-linker)
- Possible C dependency issues in transitive deps

**Action items**:
- [ ] Set up cross-compilation toolchain
- [ ] Document any build fixes needed
- [ ] Add to `.cargo/config.toml` if linker config required

### Phase 2: Software Rendering Test
**Goal**: Run Lumina on RISC-V with llvmpipe
**Effort**: Medium
**Prerequisites**: Phase 1, access to RISC-V hardware

```bash
# On RISC-V device with Mesa installed
export LIBGL_ALWAYS_SOFTWARE=1
cargo run --example hello_glass
```

**Expected outcome**: Functional but slow (5-15 fps)

**Action items**:
- [ ] Acquire VisionFive 2 or similar for testing
- [ ] Document llvmpipe performance baseline
- [ ] Verify all examples run correctly

### Phase 3: Native GPU Testing
**Goal**: Run Lumina with hardware acceleration
**Effort**: Medium-High
**Prerequisites**: Phase 2, mature GPU drivers

**Target hardware**: VisionFive 2 with upstream Mesa

**Action items**:
- [ ] Monitor Mesa IMG driver progress
- [ ] Test Vulkan backend when available
- [ ] Benchmark and document performance
- [ ] Add to CI if practical

### Phase 4: CI Integration
**Goal**: Prevent RISC-V regressions
**Effort**: Medium
**Prerequisites**: Phase 1 complete

**Options**:
1. **Cross-compilation only** — Verify it builds (cheap)
2. **QEMU user-mode** — Run tests without hardware (slow but thorough)
3. **Hosted runners** — If RISC-V CI runners become available

```yaml
# Example CI job (cross-compile only)
risc-v-build:
  runs-on: ubuntu-latest
  steps:
    - uses: actions/checkout@v4
    - name: Install RISC-V toolchain
      run: |
        sudo apt-get install gcc-riscv64-linux-gnu
        rustup target add riscv64gc-unknown-linux-gnu
    - name: Build for RISC-V
      run: cargo build --target riscv64gc-unknown-linux-gnu
```

**Action items**:
- [ ] Add cross-compile CI job after Phase 1
- [ ] Evaluate QEMU testing feasibility
- [ ] Monitor GitHub Actions for RISC-V runner availability

## Driver Progress Tracking

### Imagination Technologies (IMG) GPUs

IMG is the most common GPU vendor in RISC-V SBCs. Track these resources:

- **Mesa driver**: `src/gallium/drivers/powervr/` (in progress)
- **Upstream status**: https://gitlab.freedesktop.org/mesa/mesa
- **Kernel driver**: `drivers/gpu/drm/imagination/`
- **Mailing list**: dri-devel@lists.freedesktop.org

**Key milestones to watch**:
- [ ] OpenGL ES 3.0 support in Mesa
- [ ] Vulkan 1.0 support
- [ ] Upstream kernel driver merge

### Other GPU Vendors

| Vendor | Likelihood on RISC-V | Driver Status |
|--------|---------------------|---------------|
| AMD (via PCIe) | Works today | Mature AMDGPU |
| Intel (via PCIe) | Works today | Mature i915 |
| ARM Mali | Unlikely | Panfrost exists |
| Qualcomm Adreno | Possible future | Freedreno exists |

## Community Engagement

### Who to Watch

- **StarFive** — VisionFive vendor, active in driver development
- **Collabora** — Mesa contractor, often works on new GPU drivers
- **Imagination** — GPU vendor, has shown open-source interest
- **RISC-V International** — Standards body, graphics working group

### How to Contribute Back

When Lumina runs on RISC-V:
1. Document the setup process
2. Report any bugs to upstream (Mesa, wgpu, Rust)
3. Share benchmark results with the community
4. Consider submitting to RISC-V ecosystem showcases

## Resource Requirements

### Hardware Budget

| Item | Est. Cost | Priority |
|------|-----------|----------|
| VisionFive 2 (8GB) | $80 | High — most promising target |
| Milk-V Pioneer | $300+ | Medium — PCIe GPU fallback |
| MicroSD cards, PSU, etc. | $50 | Required |

**Total initial investment**: ~$150-200 for primary testing

### Time Estimate

| Phase | Effort | Dependencies |
|-------|--------|--------------|
| Phase 1: Cross-compile | 2-4 hours | Toolchain setup |
| Phase 2: Software render | 1-2 days | Hardware access |
| Phase 3: GPU testing | Blocked | Driver availability |
| Phase 4: CI integration | 4-8 hours | Phase 1 complete |

## Success Criteria

RISC-V is considered "supported" when:

- [ ] Cross-compilation works without patches
- [ ] All tests pass under QEMU or real hardware
- [ ] At least one board runs at 60fps with GPU acceleration
- [ ] CI prevents regressions
- [ ] Documentation covers setup end-to-end

## Open Questions

1. **Which board to prioritize?** VisionFive 2 seems most promising, but evaluate when starting.

2. **Software rendering acceptable?** For some embedded kiosks, 30fps software rendering might be fine. Document as fallback.

3. **Upstream contributions?** If we find wgpu/Mesa issues on RISC-V, contribute fixes upstream rather than carrying patches.

4. **no_std RISC-V?** Out of scope. Bare-metal RISC-V is a different problem than Linux RISC-V.

## Timeline Speculation

| Timeframe | Expected Progress |
|-----------|-------------------|
| **2025 H1** | Cross-compilation verified, software rendering tested |
| **2025 H2** | IMG Mesa driver reaches usable state |
| **2026** | First 60fps GPU-accelerated demo on VisionFive 2 |
| **2027+** | RISC-V as routine CI target |

These are rough estimates. GPU driver progress is the primary variable.

## Handoff Checklist

When someone picks this up:

1. [ ] Read this document
2. [ ] Check current state of Mesa IMG driver
3. [ ] Acquire VisionFive 2 or equivalent
4. [ ] Run Phase 1 (cross-compilation)
5. [ ] Update this document with findings
6. [ ] Join relevant mailing lists / Discord for driver news

## References

- [RISC-V Rust Platform Support](https://doc.rust-lang.org/rustc/platform-support.html)
- [Mesa 3D Graphics Library](https://mesa3d.org/)
- [StarFive VisionFive 2 Wiki](https://doc-en.rvspace.org/VisionFive2/)
- [wgpu RISC-V Discussion](https://github.com/gfx-rs/wgpu/issues) (search for RISC-V)
- [Imagination GPU Mesa Driver](https://gitlab.freedesktop.org/mesa/mesa/-/tree/main/src/gallium/drivers/powervr)

---

*Last updated: 2025-01-13*
*Status: Planning / Pre-implementation*
