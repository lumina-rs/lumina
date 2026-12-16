//! GPU compute tests for shader helper functions.
//!
//! These tests evaluate the real WGSL functions (SDFs from `sdf.wgsl`,
//! material composition helpers from `material.wgsl`) on the GPU and compare
//! results against the Rust references in `math::sdf` and `math::material`.
//! This catches two things:
//!
//! 1. **Drift** — if someone edits the WGSL but forgets to update the Rust reference
//! 2. **Platform bugs** — shader compiler differences between Vulkan/Metal/WebGPU
//!
//! The Rust references + their unit tests catch algorithm bugs (boundary
//! correctness, continuity, zero preservation, range clamping). These GPU
//! tests ensure the shipped shaders match.

use lumina::math::material as material_reference;
use lumina::math::sdf as reference;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

// ============================================================================
// Shared GPU infrastructure
// ============================================================================

/// Get a GPU device and queue for compute tests.
fn gpu_device() -> (wgpu::Device, wgpu::Queue) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        ..Default::default()
    }))
    .expect("No GPU adapter available");

    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("SDF compute test"),
        ..Default::default()
    }))
    .expect("Failed to create device")
}

/// Run a compute shader with f32 input cases and f32 output results.
/// Returns the GPU-computed results.
fn run_compute<T: bytemuck::Pod>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    shader_source: &str,
    cases: &[T],
    num_results: usize,
) -> Vec<f32> {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("sdf compute test"),
        source: wgpu::ShaderSource::Wgsl(shader_source.into()),
    });

    let cases_bytes = bytemuck::cast_slice::<T, u8>(cases);
    let input_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test cases"),
        size: cases_bytes.len() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&input_buffer, 0, cases_bytes);

    let result_size = (num_results * std::mem::size_of::<f32>()) as u64;
    let output_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("sdf results"),
        size: result_size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });

    let staging_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("staging"),
        size: result_size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("sdf compute"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });

    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("sdf compute"),
        bind_group_layouts: &[Some(&bind_group_layout)],
        immediate_size: 0,
    });

    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("sdf test"),
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });

    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sdf compute"),
        layout: &bind_group_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: input_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output_buffer.as_entire_binding(),
            },
        ],
    });

    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        let workgroups = (num_results as u32).div_ceil(64);
        pass.dispatch_workgroups(workgroups, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output_buffer, 0, &staging_buffer, 0, result_size);
    queue.submit(std::iter::once(encoder.finish()));

    let buffer_slice = staging_buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    buffer_slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv()
        .expect("channel closed")
        .expect("buffer map failed");

    let data = buffer_slice
        .get_mapped_range()
        .expect("mapped range unavailable");
    let results: Vec<f32> = bytemuck::cast_slice::<u8, f32>(&data).to_vec();
    drop(data);
    staging_buffer.unmap();

    results
}

/// Extract a named function from WGSL source (falling back to the shared
/// prelude `common.wgsl`) by brace-matching.
fn extract_fn(wgsl_source: &str, fn_name: &str) -> String {
    let needle = format!("fn {fn_name}(");
    let (source, fn_start) = if let Some(pos) = wgsl_source.find(&needle) {
        (wgsl_source, pos)
    } else {
        let prelude = lumina::backend::shaders::PRELUDE;
        let pos = prelude
            .find(&needle)
            .unwrap_or_else(|| panic!("{fn_name} not found in shader or common.wgsl"));
        (prelude, pos)
    };

    let from_fn = &source[fn_start..];
    let mut depth = 0;
    let mut fn_end = 0;
    for (i, ch) in from_fn.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    fn_end = i + 1;
                    break;
                }
            }
            _ => {}
        }
    }
    assert!(fn_end > 0, "Could not find end of {fn_name}");
    from_fn[..fn_end].to_string()
}

/// Assert GPU results match Rust reference within tolerance.
fn assert_gpu_matches(
    sdf_name: &str,
    gpu_results: &[f32],
    reference_values: &[f32],
    tolerance: f32,
) {
    let mut mismatches = Vec::new();
    for (i, (&gpu, &expected)) in gpu_results.iter().zip(reference_values.iter()).enumerate() {
        let diff = (gpu - expected).abs();
        if diff > tolerance {
            mismatches.push(format!(
                "  case {i}: GPU={gpu:.4}, Rust={expected:.4}, diff={diff:.4}"
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "GPU {sdf_name} diverges from Rust reference ({} of {} cases):\n{}",
        mismatches.len(),
        reference_values.len(),
        mismatches.join("\n")
    );
}

static SDF_WGSL: &str = include_str!("../../src/backend/shaders/sdf.wgsl");

// ============================================================================
// sd_arc
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ArcCase {
    point_x: f32,
    point_y: f32,
    start_angle: f32,
    sweep_angle: f32,
    inner_r: f32,
    outer_r: f32,
    round_caps: f32,
    _pad: f32,
}

fn point_on_arc(angle: f32, radius: f32) -> [f32; 2] {
    [angle.sin() * radius, -angle.cos() * radius]
}

fn build_arc_cases() -> (Vec<ArcCase>, Vec<f32>) {
    let mut cases = Vec::new();
    let mut add = |p: [f32; 2], start: f32, sweep: f32, inner: f32, outer: f32| {
        for round in [0.0_f32, 1.0_f32] {
            cases.push(ArcCase {
                point_x: p[0],
                point_y: p[1],
                start_angle: start,
                sweep_angle: sweep,
                inner_r: inner,
                outer_r: outer,
                round_caps: round,
                _pad: 0.0,
            });
        }
    };

    // Boundary, inside, outside, angular boundaries, full circle, non-zero start
    add(point_on_arc(FRAC_PI_4, 50.0), 0.0, FRAC_PI_2, 0.0, 50.0);
    add(point_on_arc(FRAC_PI_4, 37.5), 0.0, FRAC_PI_2, 37.5, 50.0);
    add(point_on_arc(0.0, 25.0), 0.0, FRAC_PI_2, 0.0, 50.0);
    add(point_on_arc(FRAC_PI_2, 25.0), 0.0, FRAC_PI_2, 0.0, 50.0);
    add(point_on_arc(FRAC_PI_4, 25.0), 0.0, FRAC_PI_2, 0.0, 50.0);
    add(
        point_on_arc(FRAC_PI_2, 43.75),
        0.0,
        3.0 * FRAC_PI_2,
        37.5,
        50.0,
    );
    add(
        point_on_arc(100.0_f32.to_radians(), 40.0),
        0.0,
        270.0_f32.to_radians(),
        30.0,
        50.0,
    );
    add(
        point_on_arc(135.0_f32.to_radians(), 25.0),
        0.0,
        FRAC_PI_2,
        0.0,
        50.0,
    );
    add(
        point_on_arc(315.0_f32.to_radians(), 25.0),
        0.0,
        FRAC_PI_2,
        0.0,
        50.0,
    );
    add(point_on_arc(FRAC_PI_4, 80.0), 0.0, FRAC_PI_2, 0.0, 50.0);
    add(point_on_arc(FRAC_PI_4, 10.0), 0.0, FRAC_PI_2, 37.5, 50.0);
    add([0.0, 0.0], 0.0, FRAC_PI_2, 37.5, 50.0);
    for sweep_deg in [30.0_f32, 90.0, 180.0, 270.0, 350.0] {
        let sweep = sweep_deg.to_radians();
        let inner = if sweep_deg > 150.0 { 37.5 } else { 0.0 };
        let mid_r = (inner + 50.0) / 2.0;
        add(
            point_on_arc(sweep - 2.0_f32.to_radians(), mid_r),
            0.0,
            sweep,
            inner,
            50.0,
        );
        add(
            point_on_arc(sweep + 5.0_f32.to_radians(), mid_r),
            0.0,
            sweep,
            inner,
            50.0,
        );
    }
    add([0.0, 0.0], 0.0, TAU, 37.5, 50.0);
    add([0.0, -43.75], 0.0, TAU, 37.5, 50.0);
    add(
        point_on_arc(135.0_f32.to_radians(), 25.0),
        FRAC_PI_2,
        FRAC_PI_2,
        0.0,
        50.0,
    );
    add(
        point_on_arc(45.0_f32.to_radians(), 25.0),
        FRAC_PI_2,
        FRAC_PI_2,
        0.0,
        50.0,
    );

    let refs: Vec<f32> = cases
        .iter()
        .map(|c| {
            reference::sd_arc_capped(
                [c.point_x, c.point_y],
                c.start_angle,
                c.sweep_angle,
                c.inner_r,
                c.outer_r,
                c.round_caps > 0.5,
            )
        })
        .collect();
    (cases, refs)
}

fn check_sd_arc(device: &wgpu::Device, queue: &wgpu::Queue) {
    let (cases, refs) = build_arc_cases();
    let fns = extract_fn(SDF_WGSL, "sd_arc");
    let shader = format!(
        r#"
struct ArcCase {{ point_x: f32, point_y: f32, start_angle: f32, sweep_angle: f32, inner_r: f32, outer_r: f32, round_caps: f32, _p1: f32, }};
@group(0) @binding(0) var<storage, read> cases: array<ArcCase>;
@group(0) @binding(1) var<storage, read_write> results: array<f32>;
{fns}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {{
    let i = gid.x;
    if i >= {n}u {{ return; }}
    let c = cases[i];
    results[i] = sd_arc(vec2<f32>(c.point_x, c.point_y), c.start_angle, c.sweep_angle, c.inner_r, c.outer_r, c.round_caps > 0.5);
}}"#,
        n = cases.len()
    );
    let gpu = run_compute(device, queue, &shader, &cases, cases.len());
    assert_gpu_matches("sd_arc", &gpu, &refs, 0.01);
}

// ============================================================================
// sd_rounded_box
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct RoundedBoxCase {
    px: f32,
    py: f32,
    bx: f32,
    by: f32,
    r0: f32,
    r1: f32,
    r2: f32,
    r3: f32,
}

fn build_rounded_box_cases() -> (Vec<RoundedBoxCase>, Vec<f32>) {
    let mut cases = Vec::new();
    let mut add = |p: [f32; 2], b: [f32; 2], r: [f32; 4]| {
        cases.push(RoundedBoxCase {
            px: p[0],
            py: p[1],
            bx: b[0],
            by: b[1],
            r0: r[0],
            r1: r[1],
            r2: r[2],
            r3: r[3],
        });
    };

    let b = [50.0, 30.0];
    let r_uniform = [10.0; 4];

    // Center (inside)
    add([0.0, 0.0], b, r_uniform);
    // Edge midpoints (boundary)
    add([50.0, 0.0], b, r_uniform); // right
    add([-50.0, 0.0], b, r_uniform); // left
    add([0.0, 30.0], b, r_uniform); // bottom
    add([0.0, -30.0], b, r_uniform); // top
    // Well outside
    add([80.0, 0.0], b, r_uniform);
    add([0.0, 60.0], b, r_uniform);
    // Zero radii (sharp box)
    add([0.0, 0.0], b, [0.0; 4]);
    add([50.0, 0.0], b, [0.0; 4]);
    add([50.0, 30.0], b, [0.0; 4]); // corner
    // Per-corner different radii
    add([0.0, 0.0], b, [5.0, 10.0, 15.0, 20.0]);
    add([45.0, 0.0], b, [5.0, 10.0, 15.0, 20.0]);
    // Square box
    add([0.0, 0.0], [40.0, 40.0], [20.0; 4]);
    add([40.0, 0.0], [40.0, 40.0], [20.0; 4]);

    // Over-half radii (CSS-normalized): the general max-of-corners path.
    // The gel shine band — top arcs cross the horizontal midline and meet
    // the bottom arcs tangentially on the fully-consumed side edges.
    let gel_b = [129.0, 13.85];
    let gel_r = [22.16, 22.16, 5.54, 5.54];
    add([0.0, 0.0], gel_b, gel_r); // center (interior, edge-governed)
    add([-129.0, -5.5], gel_b, gel_r); // on the left edge, tl arc territory
    add([-110.0, -16.0], gel_b, gel_r); // just outside the tl arc
    add([-108.0, 6.0], gel_b, gel_r); // inside, near the tl arc's lower reach
    // Opposite over-half corners: overlapping governing regions.
    let diag_b = [20.0, 15.0];
    let diag_r = [28.0, 0.0, 28.0, 0.0];
    add([0.5, -12.9], diag_b, diag_r); // near tl arc, past both centers
    add([-6.0, 11.25], diag_b, diag_r); // near br arc, past both centers
    add([0.0, 0.0], diag_b, diag_r); // center
    add([21.0, -14.0], diag_b, diag_r); // outside the sharp tr corner
    // Tall-narrow: arcs over half the width.
    add([0.0, -52.0], [10.0, 60.0], [18.0, 2.0, 2.0, 18.0]);
    add([9.0, -45.0], [10.0, 60.0], [18.0, 2.0, 2.0, 18.0]);

    let refs: Vec<f32> = cases
        .iter()
        .map(|c| reference::sd_rounded_box([c.px, c.py], [c.bx, c.by], [c.r0, c.r1, c.r2, c.r3]))
        .collect();
    (cases, refs)
}

fn check_sd_rounded_box(device: &wgpu::Device, queue: &wgpu::Queue) {
    let (cases, refs) = build_rounded_box_cases();
    // sd_rounded_box calls sd_rounded_corner on its over-half path
    let fn_corner = extract_fn(SDF_WGSL, "sd_rounded_corner");
    let fn_box = extract_fn(SDF_WGSL, "sd_rounded_box");
    let shader = format!(
        r#"
struct Case {{ px: f32, py: f32, bx: f32, by: f32, r0: f32, r1: f32, r2: f32, r3: f32, }};
@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> results: array<f32>;
{fn_corner}
{fn_box}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {{
    let i = gid.x;
    if i >= {n}u {{ return; }}
    let c = cases[i];
    results[i] = sd_rounded_box(vec2<f32>(c.px, c.py), vec2<f32>(c.bx, c.by), vec4<f32>(c.r0, c.r1, c.r2, c.r3));
}}"#,
        n = cases.len()
    );
    let gpu = run_compute(device, queue, &shader, &cases, cases.len());
    assert_gpu_matches("sd_rounded_box", &gpu, &refs, 0.01);
}

// ============================================================================
// sd_rounded_box_smooth
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SmoothBoxCase {
    px: f32,
    py: f32,
    bx: f32,
    by: f32,
    r0: f32,
    r1: f32,
    r2: f32,
    r3: f32,
    smoothing: f32,
    _pad: [f32; 3],
}

fn build_smooth_box_cases() -> (Vec<SmoothBoxCase>, Vec<f32>) {
    let mut cases = Vec::new();
    let mut add = |p: [f32; 2], b: [f32; 2], r: [f32; 4], s: f32| {
        cases.push(SmoothBoxCase {
            px: p[0],
            py: p[1],
            bx: b[0],
            by: b[1],
            r0: r[0],
            r1: r[1],
            r2: r[2],
            r3: r[3],
            smoothing: s,
            _pad: [0.0; 3],
        });
    };

    let b = [50.0, 30.0];
    let r = [10.0; 4];

    // smoothing=0 should match sd_rounded_box
    add([0.0, 0.0], b, r, 0.0);
    add([50.0, 0.0], b, r, 0.0);
    add([80.0, 0.0], b, r, 0.0);

    // smoothing=0.6 (squircle, pure superellipse path)
    add([0.0, 0.0], b, r, 0.6);
    add([50.0, 0.0], b, r, 0.6);
    add([80.0, 0.0], b, r, 0.6);
    add([0.0, 30.0], b, r, 0.6);

    // smoothing=1.0 (full superellipse)
    add([0.0, 0.0], b, r, 1.0);
    add([50.0, 0.0], b, r, 1.0);
    add([80.0, 0.0], b, r, 1.0);

    // smoothing=0.3 (blend path)
    add([0.0, 0.0], b, r, 0.3);
    add([50.0, 0.0], b, r, 0.3);

    let refs: Vec<f32> = cases
        .iter()
        .map(|c| {
            reference::sd_rounded_box_smooth(
                [c.px, c.py],
                [c.bx, c.by],
                [c.r0, c.r1, c.r2, c.r3],
                c.smoothing,
            )
        })
        .collect();
    (cases, refs)
}

fn check_sd_rounded_box_smooth(device: &wgpu::Device, queue: &wgpu::Queue) {
    let (cases, refs) = build_smooth_box_cases();
    // sd_rounded_box_smooth calls sd_rounded_box (which calls
    // sd_rounded_corner) and sdf_corner_cubic, so extract all four
    let fn_corner = extract_fn(SDF_WGSL, "sd_rounded_corner");
    let fn_rb = extract_fn(SDF_WGSL, "sd_rounded_box");
    let fn_cubic = extract_fn(SDF_WGSL, "sdf_corner_cubic");
    let fn_rbs = extract_fn(SDF_WGSL, "sd_rounded_box_smooth");
    let shader = format!(
        r#"
struct Case {{ px: f32, py: f32, bx: f32, by: f32, r0: f32, r1: f32, r2: f32, r3: f32, smoothing: f32, _p0: f32, _p1: f32, _p2: f32, }};
@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> results: array<f32>;
{fn_corner}
{fn_rb}
{fn_cubic}
{fn_rbs}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {{
    let i = gid.x;
    if i >= {n}u {{ return; }}
    let c = cases[i];
    results[i] = sd_rounded_box_smooth(vec2<f32>(c.px, c.py), vec2<f32>(c.bx, c.by), vec4<f32>(c.r0, c.r1, c.r2, c.r3), c.smoothing);
}}"#,
        n = cases.len()
    );
    let gpu = run_compute(device, queue, &shader, &cases, cases.len());
    assert_gpu_matches("sd_rounded_box_smooth", &gpu, &refs, 0.05);
}

// ============================================================================
// rounded_box_shadow (per-corner Gaussian-blurred coverage)
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ShadowCase {
    px: f32,
    py: f32,
    hx: f32,
    hy: f32,
    sigma: f32,
    r0: f32,
    r1: f32,
    r2: f32,
    r3: f32,
    _pad: [f32; 3],
}

fn build_shadow_cases() -> (Vec<ShadowCase>, Vec<f32>) {
    let mut cases = Vec::new();
    let mut add = |p: [f32; 2], hs: [f32; 2], sigma: f32, r: [f32; 4]| {
        cases.push(ShadowCase {
            px: p[0],
            py: p[1],
            hx: hs[0],
            hy: hs[1],
            sigma,
            r0: r[0],
            r1: r[1],
            r2: r[2],
            r3: r[3],
            _pad: [0.0; 3],
        });
    };

    // Uniform radii: interior, edge, corner band, exterior, across σ.
    let b = [50.0, 30.0];
    for &sigma in &[3.0_f32, 8.0, 16.0] {
        add([0.0, 0.0], b, sigma, [10.0; 4]);
        add([50.0, 0.0], b, sigma, [10.0; 4]);
        add([50.0, 30.0], b, sigma, [10.0; 4]);
        add([62.0, 38.0], b, sigma, [10.0; 4]);
        add([70.0, 0.0], b, sigma, [0.0; 4]);
    }
    // Per-corner radii: each corner probed with its own radius in play.
    let r_mixed = [5.0, 10.0, 15.0, 20.0];
    add([-50.0, -30.0], b, 5.0, r_mixed);
    add([50.0, -30.0], b, 5.0, r_mixed);
    add([50.0, 30.0], b, 5.0, r_mixed);
    add([-50.0, 30.0], b, 5.0, r_mixed);
    add([0.0, 0.0], b, 12.0, [5.0, 40.0, 5.0, 40.0]);
    add([48.0, -28.0], b, 4.0, [5.0, 40.0, 5.0, 40.0]);
    // Over-half arcs: the gel shine band and opposite over-half corners.
    let gel = [22.16, 22.16, 5.54, 5.54];
    add([-120.0, -10.0], [129.0, 13.85], 3.0, gel);
    add([-129.0, 0.0], [129.0, 13.85], 6.0, gel);
    let diag = [28.0, 0.0, 28.0, 0.0];
    add([-16.0, -13.0], [20.0, 15.0], 2.0, diag);
    add([19.0, -14.0], [20.0, 15.0], 4.0, diag);
    // σ = 0 collapses to the exact SDF sign (points away from the boundary,
    // so a 1-ulp CPU/GPU difference cannot flip the step).
    add([0.0, 0.0], b, 0.0, r_mixed);
    add([-16.0, -13.0], [20.0, 15.0], 0.0, diag);

    let refs: Vec<f32> = cases
        .iter()
        .map(|c| {
            reference::rounded_box_shadow(
                [c.hx, c.hy],
                [c.px, c.py],
                c.sigma,
                [c.r0, c.r1, c.r2, c.r3],
            )
        })
        .collect();
    (cases, refs)
}

fn check_rounded_box_shadow(device: &wgpu::Device, queue: &wgpu::Queue) {
    let (cases, refs) = build_shadow_cases();
    // rounded_box_shadow calls sd_rounded_box (σ=0 path; which calls
    // sd_rounded_corner), gaussian_pdf, and rounded_box_shadow_x (which calls
    // rounded_box_row_extent and erf) — extract all of them in dependency
    // order.
    let fn_corner = extract_fn(SDF_WGSL, "sd_rounded_corner");
    let fn_box = extract_fn(SDF_WGSL, "sd_rounded_box");
    let fn_erf = extract_fn(SDF_WGSL, "erf");
    let fn_pdf = extract_fn(SDF_WGSL, "gaussian_pdf");
    let fn_extent = extract_fn(SDF_WGSL, "rounded_box_row_extent");
    let fn_slice = extract_fn(SDF_WGSL, "rounded_box_shadow_x");
    let fn_shadow = extract_fn(SDF_WGSL, "rounded_box_shadow");
    let shader = format!(
        r#"
struct Case {{ px: f32, py: f32, hx: f32, hy: f32, sigma: f32, r0: f32, r1: f32, r2: f32, r3: f32, _p0: f32, _p1: f32, _p2: f32, }};
@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> results: array<f32>;
{fn_corner}
{fn_box}
{fn_erf}
{fn_pdf}
{fn_extent}
{fn_slice}
{fn_shadow}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {{
    let i = gid.x;
    if i >= {n}u {{ return; }}
    let c = cases[i];
    results[i] = rounded_box_shadow(
        vec2<f32>(c.hx, c.hy),
        vec2<f32>(c.px, c.py),
        c.sigma,
        vec4<f32>(c.r0, c.r1, c.r2, c.r3)
    );
}}"#,
        n = cases.len()
    );
    let gpu = run_compute(device, queue, &shader, &cases, cases.len());
    assert_gpu_matches("rounded_box_shadow", &gpu, &refs, 1e-3);
}

// ============================================================================
// spread_corner_radius (css-backgrounds-3 shadow-shape spread rule)
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SpreadCase {
    radius: f32,
    growth: f32,
    _pad: [f32; 2],
}

fn build_spread_cases() -> (Vec<SpreadCase>, Vec<f32>) {
    let mut cases = Vec::new();
    // Linear span, the r == growth seam, the eased span down to a sharp
    // corner, and shrinking through the zero clamp.
    for &(radius, growth) in &[
        (20.0_f32, 5.0_f32),
        (10.0, 10.0),
        (5.0, 10.0),
        (1.0, 16.0),
        (0.0, 10.0),
        (20.0, -5.0),
        (4.0, -10.0),
        (0.0, -3.0),
        (12.0, 0.0),
    ] {
        cases.push(SpreadCase {
            radius,
            growth,
            _pad: [0.0; 2],
        });
    }
    let refs: Vec<f32> = cases
        .iter()
        .map(|c| reference::spread_corner_radius(c.radius, c.growth))
        .collect();
    (cases, refs)
}

fn check_spread_corner_radius(device: &wgpu::Device, queue: &wgpu::Queue) {
    let (cases, refs) = build_spread_cases();
    let fns = extract_fn(SDF_WGSL, "spread_corner_radius");
    let shader = format!(
        r#"
struct Case {{ radius: f32, growth: f32, _p0: f32, _p1: f32, }};
@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> results: array<f32>;
{fns}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {{
    let i = gid.x;
    if i >= {n}u {{ return; }}
    let c = cases[i];
    results[i] = spread_corner_radius(c.radius, c.growth);
}}"#,
        n = cases.len()
    );
    let gpu = run_compute(device, queue, &shader, &cases, cases.len());
    assert_gpu_matches("spread_corner_radius", &gpu, &refs, 1e-4);
}

// ============================================================================
// sd_ellipse
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct EllipseCase {
    px: f32,
    py: f32,
    ax: f32,
    ay: f32,
}

fn build_ellipse_cases() -> (Vec<EllipseCase>, Vec<f32>) {
    let mut cases = Vec::new();
    let mut add = |p: [f32; 2], ab: [f32; 2]| {
        cases.push(EllipseCase {
            px: p[0],
            py: p[1],
            ax: ab[0],
            ay: ab[1],
        });
    };

    // Circle (equal axes)
    add([0.0, 0.0], [50.0, 50.0]); // center
    add([50.0, 0.0], [50.0, 50.0]); // boundary right
    add([0.0, 50.0], [50.0, 50.0]); // boundary bottom
    add([80.0, 0.0], [50.0, 50.0]); // outside
    add([25.0, 0.0], [50.0, 50.0]); // inside

    // Wide ellipse
    add([0.0, 0.0], [80.0, 30.0]); // center
    add([80.0, 0.0], [80.0, 30.0]); // major axis boundary
    add([0.0, 30.0], [80.0, 30.0]); // minor axis boundary
    add([100.0, 0.0], [80.0, 30.0]); // outside

    // Tall ellipse
    add([0.0, 0.0], [20.0, 60.0]);
    add([20.0, 0.0], [20.0, 60.0]);
    add([0.0, 60.0], [20.0, 60.0]);

    // Degenerate
    add([10.0, 0.0], [0.0, 50.0]);

    let refs: Vec<f32> = cases
        .iter()
        .map(|c| reference::sd_ellipse([c.px, c.py], [c.ax, c.ay]))
        .collect();
    (cases, refs)
}

fn check_sd_ellipse(device: &wgpu::Device, queue: &wgpu::Queue) {
    let (cases, refs) = build_ellipse_cases();
    let fns = extract_fn(SDF_WGSL, "sd_ellipse");
    let shader = format!(
        r#"
struct Case {{ px: f32, py: f32, ax: f32, ay: f32, }};
@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> results: array<f32>;
{fns}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {{
    let i = gid.x;
    if i >= {n}u {{ return; }}
    let c = cases[i];
    results[i] = sd_ellipse(vec2<f32>(c.px, c.py), vec2<f32>(c.ax, c.ay));
}}"#,
        n = cases.len()
    );
    let gpu = run_compute(device, queue, &shader, &cases, cases.len());
    assert_gpu_matches("sd_ellipse", &gpu, &refs, 0.01);
}

// ============================================================================
// sd_line (includes sd_box_2d dependency)
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LineCase {
    px: f32,
    py: f32,
    sx: f32,
    sy: f32,
    ex: f32,
    ey: f32,
    half_width: f32,
    cap_style: i32,
}

fn build_line_cases() -> (Vec<LineCase>, Vec<f32>) {
    let mut cases = Vec::new();
    let mut add = |p: [f32; 2], s: [f32; 2], e: [f32; 2], hw: f32, cap: i32| {
        cases.push(LineCase {
            px: p[0],
            py: p[1],
            sx: s[0],
            sy: s[1],
            ex: e[0],
            ey: e[1],
            half_width: hw,
            cap_style: cap,
        });
    };

    let s = [10.0, 50.0];
    let e = [90.0, 50.0];
    let hw = 5.0;

    // Round caps (0)
    add([50.0, 50.0], s, e, hw, 0); // on line center
    add([50.0, 55.0], s, e, hw, 0); // at boundary perpendicular
    add([50.0, 60.0], s, e, hw, 0); // outside perpendicular
    add([10.0, 45.0], s, e, hw, 0); // at boundary near start cap
    add([5.0, 50.0], s, e, hw, 0); // in round cap region
    add([3.0, 50.0], s, e, hw, 0); // outside start, but within round cap

    // Square caps (1)
    add([50.0, 50.0], s, e, hw, 1); // on line center
    add([50.0, 55.0], s, e, hw, 1); // at perpendicular boundary
    add([50.0, 60.0], s, e, hw, 1); // outside

    // Flat caps (2)
    add([50.0, 50.0], s, e, hw, 2); // on line center
    add([50.0, 55.0], s, e, hw, 2); // at boundary
    add([50.0, 60.0], s, e, hw, 2); // outside perpendicular
    add([5.0, 50.0], s, e, hw, 2); // before start: 1e10

    // Diagonal line
    add([50.0, 50.0], [0.0, 0.0], [100.0, 100.0], 10.0, 0);

    // Degenerate (zero length)
    add([5.0, 0.0], [0.0, 0.0], [0.0, 0.0], 5.0, 0); // at boundary
    add([0.0, 0.0], [0.0, 0.0], [0.0, 0.0], 5.0, 0); // center

    let refs: Vec<f32> = cases
        .iter()
        .map(|c| {
            reference::sd_line(
                [c.px, c.py],
                [c.sx, c.sy],
                [c.ex, c.ey],
                c.half_width,
                c.cap_style,
            )
        })
        .collect();
    (cases, refs)
}

fn check_sd_line(device: &wgpu::Device, queue: &wgpu::Queue) {
    let (cases, refs) = build_line_cases();
    // sd_line calls sd_box_2d for square caps, so extract both
    let fn_box = extract_fn(SDF_WGSL, "sd_box_2d");
    let fn_line = extract_fn(SDF_WGSL, "sd_line");
    let shader = format!(
        r#"
struct Case {{ px: f32, py: f32, sx: f32, sy: f32, ex: f32, ey: f32, half_width: f32, cap_style: i32, }};
@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> results: array<f32>;
{fn_box}
{fn_line}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {{
    let i = gid.x;
    if i >= {n}u {{ return; }}
    let c = cases[i];
    results[i] = sd_line(vec2<f32>(c.px, c.py), vec2<f32>(c.sx, c.sy), vec2<f32>(c.ex, c.ey), c.half_width, c.cap_style);
}}"#,
        n = cases.len()
    );
    let gpu = run_compute(device, queue, &shader, &cases, cases.len());
    // Use higher tolerance for flat cap cases (1e10 values)
    let tolerance = 0.1;
    assert_gpu_matches("sd_line", &gpu, &refs, tolerance);
}

// ============================================================================
// sd_polygon_general
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct PolygonCase {
    px: f32,
    py: f32,
    n: i32,
    _pad: f32,
    verts: [f32; 48], // 24 vertices * 2 components (flat)
}

fn make_polygon_case(p: [f32; 2], vertices: &[[f32; 2]], n: usize) -> PolygonCase {
    let mut verts = [0.0f32; 48];
    for (i, v) in vertices.iter().enumerate().take(24) {
        verts[i * 2] = v[0];
        verts[i * 2 + 1] = v[1];
    }
    PolygonCase {
        px: p[0],
        py: p[1],
        n: n as i32,
        _pad: 0.0,
        verts,
    }
}

fn build_polygon_cases() -> (Vec<PolygonCase>, Vec<f32>) {
    let triangle: Vec<[f32; 2]> = vec![[0.0, -50.0], [43.3, 25.0], [-43.3, 25.0]];
    let square: Vec<[f32; 2]> = vec![[-50.0, -50.0], [50.0, -50.0], [50.0, 50.0], [-50.0, 50.0]];
    let hexagon: Vec<[f32; 2]> = (0..6)
        .map(|i| {
            let angle = i as f32 * TAU / 6.0 - FRAC_PI_2;
            [50.0 * angle.cos(), 50.0 * angle.sin()]
        })
        .collect();

    let mut cases = Vec::new();

    // Triangle
    cases.push(make_polygon_case([0.0, 0.0], &triangle, 3)); // center inside
    cases.push(make_polygon_case([0.0, -50.0], &triangle, 3)); // vertex boundary
    let mx = (triangle[0][0] + triangle[1][0]) / 2.0;
    let my = (triangle[0][1] + triangle[1][1]) / 2.0;
    cases.push(make_polygon_case([mx, my], &triangle, 3)); // edge midpoint
    cases.push(make_polygon_case([100.0, 0.0], &triangle, 3)); // outside

    // Square
    cases.push(make_polygon_case([0.0, 0.0], &square, 4)); // center
    cases.push(make_polygon_case([50.0, 0.0], &square, 4)); // edge boundary
    cases.push(make_polygon_case([50.0, 50.0], &square, 4)); // corner
    cases.push(make_polygon_case([80.0, 0.0], &square, 4)); // outside
    cases.push(make_polygon_case([25.0, 25.0], &square, 4)); // inside

    // Hexagon
    cases.push(make_polygon_case([0.0, 0.0], &hexagon, 6)); // center
    cases.push(make_polygon_case(hexagon[0], &hexagon, 6)); // vertex
    cases.push(make_polygon_case([80.0, 0.0], &hexagon, 6)); // outside

    let refs: Vec<f32> = cases
        .iter()
        .map(|c| {
            let mut v = Vec::new();
            for i in 0..c.n as usize {
                v.push([c.verts[i * 2], c.verts[i * 2 + 1]]);
            }
            reference::sd_polygon_general([c.px, c.py], &v, c.n as usize)
        })
        .collect();
    (cases, refs)
}

fn check_sd_polygon_general(device: &wgpu::Device, queue: &wgpu::Queue) {
    let (cases, refs) = build_polygon_cases();
    let fns = extract_fn(SDF_WGSL, "sd_polygon_general");
    let shader = format!(
        r#"
struct PolygonCase {{ px: f32, py: f32, n: i32, _pad: f32, verts: array<f32, 48>, }};
@group(0) @binding(0) var<storage, read> cases: array<PolygonCase>;
@group(0) @binding(1) var<storage, read_write> results: array<f32>;
{fns}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {{
    let i = gid.x;
    if i >= {n}u {{ return; }}
    let c = cases[i];
    var v: array<vec2<f32>, 24>;
    for (var j = 0u; j < 24u; j++) {{
        v[j] = vec2<f32>(c.verts[j * 2u], c.verts[j * 2u + 1u]);
    }}
    results[i] = sd_polygon_general(vec2<f32>(c.px, c.py), v, c.n);
}}"#,
        n = cases.len()
    );
    let gpu = run_compute(device, queue, &shader, &cases, cases.len());
    assert_gpu_matches("sd_polygon_general", &gpu, &refs, 0.01);
}

// ============================================================================
// sd_polygon_rounded
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct PolygonRoundedCase {
    px: f32,
    py: f32,
    n: i32,
    _pad: f32,
    verts: [f32; 48],
    radii: [f32; 24],
}

fn make_polygon_rounded_case(
    p: [f32; 2],
    vertices: &[[f32; 2]],
    radii: &[f32],
    n: usize,
) -> PolygonRoundedCase {
    let mut verts = [0.0f32; 48];
    let mut r = [0.0f32; 24];
    for (i, v) in vertices.iter().enumerate().take(24) {
        verts[i * 2] = v[0];
        verts[i * 2 + 1] = v[1];
    }
    for (i, &rv) in radii.iter().enumerate().take(24) {
        r[i] = rv;
    }
    PolygonRoundedCase {
        px: p[0],
        py: p[1],
        n: n as i32,
        _pad: 0.0,
        verts,
        radii: r,
    }
}

fn build_polygon_rounded_cases() -> (Vec<PolygonRoundedCase>, Vec<f32>) {
    let square: Vec<[f32; 2]> = vec![[-50.0, -50.0], [50.0, -50.0], [50.0, 50.0], [-50.0, 50.0]];
    let triangle: Vec<[f32; 2]> = vec![[0.0, -50.0], [43.3, 25.0], [-43.3, 25.0]];
    // A 150 × 100 bottom callout with 8 px corners and a 10 × 12 pointer
    // whose tip is rounded by 4 px, centred on the pointer's tip at (0, 0).
    let pointer: Vec<[f32; 2]> = vec![
        [-75.0, -100.0],
        [75.0, -100.0],
        [75.0, -12.0],
        [5.0, -12.0],
        [0.0, 0.0],
        [-5.0, -12.0],
        [-75.0, -12.0],
    ];
    let pointer_radii = [8.0, 8.0, 8.0, 0.0, 4.0, 0.0, 8.0];

    let cases = vec![
        // Zero radii (should match sd_polygon_general)
        make_polygon_rounded_case([0.0, 0.0], &square, &[0.0; 4], 4),
        make_polygon_rounded_case([50.0, 0.0], &square, &[0.0; 4], 4),
        make_polygon_rounded_case([80.0, 0.0], &square, &[0.0; 4], 4),
        // With rounding
        make_polygon_rounded_case([0.0, 0.0], &square, &[10.0; 4], 4), // center
        make_polygon_rounded_case([50.0, 0.0], &square, &[10.0; 4], 4), // edge mid
        make_polygon_rounded_case([48.0, 48.0], &square, &[10.0; 4], 4), // near corner
        make_polygon_rounded_case([80.0, 0.0], &square, &[10.0; 4], 4), // outside
        // Triangle with rounding
        make_polygon_rounded_case([0.0, 0.0], &triangle, &[8.0; 3], 3),
        make_polygon_rounded_case([0.0, -50.0], &triangle, &[8.0; 3], 3), // vertex
        // A callout's pointer: a rounded tip between two sharp base vertices
        // takes the whole of each edge, not half, so its 4 px radius fits
        // where half an edge would clamp it to 2.7 px.
        make_polygon_rounded_case([0.0, -5.0], &pointer, &pointer_radii, 7), // past the arc
        make_polygon_rounded_case([0.0, -8.0], &pointer, &pointer_radii, 7), // inside it
        make_polygon_rounded_case([1.0, -6.5], &pointer, &pointer_radii, 7),
    ];

    let refs: Vec<f32> = cases
        .iter()
        .map(|c| {
            let mut v = Vec::new();
            let mut r = Vec::new();
            for i in 0..c.n as usize {
                v.push([c.verts[i * 2], c.verts[i * 2 + 1]]);
                r.push(c.radii[i]);
            }
            reference::sd_polygon_rounded([c.px, c.py], &v, &r, c.n as usize)
        })
        .collect();
    (cases, refs)
}

fn check_sd_polygon_rounded(device: &wgpu::Device, queue: &wgpu::Queue) {
    let (cases, refs) = build_polygon_rounded_cases();
    // sd_polygon_rounded calls sd_polygon_general, so extract both
    let fn_pg = extract_fn(SDF_WGSL, "sd_polygon_general");
    let fn_pr = extract_fn(SDF_WGSL, "sd_polygon_rounded");
    let shader = format!(
        r#"
struct Case {{ px: f32, py: f32, n: i32, _pad: f32, verts: array<f32, 48>, radii: array<f32, 24>, }};
@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> results: array<f32>;
{fn_pg}
{fn_pr}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {{
    let i = gid.x;
    if i >= {n}u {{ return; }}
    let c = cases[i];
    var v: array<vec2<f32>, 24>;
    for (var j = 0u; j < 24u; j++) {{
        v[j] = vec2<f32>(c.verts[j * 2u], c.verts[j * 2u + 1u]);
    }}
    var r: array<f32, 24>;
    for (var j = 0u; j < 24u; j++) {{
        r[j] = c.radii[j];
    }}
    results[i] = sd_polygon_rounded(vec2<f32>(c.px, c.py), v, r, c.n);
}}"#,
        n = cases.len()
    );
    let gpu = run_compute(device, queue, &shader, &cases, cases.len());
    assert_gpu_matches("sd_polygon_rounded", &gpu, &refs, 0.01);
}

// ============================================================================
// apply_brightness (material.wgsl)
// ============================================================================

static MATERIAL_WGSL: &str = include_str!("../../src/backend/shaders/material.wgsl");

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BrightnessCase {
    r: f32,
    g: f32,
    b: f32,
    brightness: f32,
}

fn build_brightness_cases() -> (Vec<BrightnessCase>, Vec<f32>) {
    let cases = vec![
        // Identity at neutral.
        BrightnessCase {
            r: 0.5,
            g: 0.5,
            b: 0.5,
            brightness: 0.0,
        },
        // Basic darken: 0.5x.
        BrightnessCase {
            r: 0.5,
            g: 0.5,
            b: 0.5,
            brightness: -0.5,
        },
        // Zero preservation — the property the multiplicative form exists for.
        BrightnessCase {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            brightness: -0.5,
        },
        BrightnessCase {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            brightness: -1.0,
        },
        // Mixed channels scale uniformly.
        BrightnessCase {
            r: 0.6,
            g: 0.4,
            b: 0.2,
            brightness: -0.3,
        },
        // Out-of-range below -1 must clamp to 0, not invert sign.
        BrightnessCase {
            r: 0.5,
            g: 0.5,
            b: 0.5,
            brightness: -2.0,
        },
        BrightnessCase {
            r: 1.0,
            g: 0.7,
            b: 0.3,
            brightness: -10.0,
        },
        // Positive: brighten by 1.5x and 2x.
        BrightnessCase {
            r: 0.4,
            g: 0.5,
            b: 0.6,
            brightness: 0.5,
        },
        BrightnessCase {
            r: 0.3,
            g: 0.3,
            b: 0.3,
            brightness: 1.0,
        },
        // Boundary: brightness exactly -1 → black.
        BrightnessCase {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            brightness: -1.0,
        },
    ];
    let refs: Vec<f32> = cases
        .iter()
        .flat_map(|c| {
            let out = material_reference::apply_brightness([c.r, c.g, c.b], c.brightness);
            [out[0], out[1], out[2]]
        })
        .collect();
    (cases, refs)
}

fn check_apply_brightness(device: &wgpu::Device, queue: &wgpu::Queue) {
    let (cases, refs) = build_brightness_cases();
    let fn_brightness = extract_fn(MATERIAL_WGSL, "apply_brightness");
    let shader = format!(
        r#"
struct Case {{ r: f32, g: f32, b: f32, brightness: f32 }};
@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> results: array<f32>;
{fn_brightness}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {{
    let i = gid.x;
    if i >= {n}u {{ return; }}
    let c = cases[i];
    let out = apply_brightness(vec3<f32>(c.r, c.g, c.b), c.brightness);
    results[i * 3u + 0u] = out.x;
    results[i * 3u + 1u] = out.y;
    results[i * 3u + 2u] = out.z;
}}"#,
        n = cases.len()
    );
    let gpu = run_compute(device, queue, &shader, &cases, cases.len() * 3);
    assert_gpu_matches("apply_brightness", &gpu, &refs, 1e-5);
}

/// Evaluates all ten WGSL SDF and material helper functions on one shared GPU
/// device/queue and verifies each against its Rust reference.
#[test]
#[ignore = "requires GPU backend"]
fn gpu_shader_helpers_match_rust_references() {
    let (device, queue) = gpu_device();
    check_sd_arc(&device, &queue);
    check_sd_rounded_box(&device, &queue);
    check_sd_rounded_box_smooth(&device, &queue);
    check_rounded_box_shadow(&device, &queue);
    check_spread_corner_radius(&device, &queue);
    check_sd_ellipse(&device, &queue);
    check_sd_line(&device, &queue);
    check_sd_polygon_general(&device, &queue);
    check_sd_polygon_rounded(&device, &queue);
    check_apply_brightness(&device, &queue);
}
