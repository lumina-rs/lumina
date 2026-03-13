//! GPU compute tests for SDF functions.
//!
//! These tests evaluate the real WGSL `sd_arc` function on the GPU and compare
//! results against the Rust reference in `math::sdf`. This catches two things:
//!
//! 1. **Drift** — if someone edits the WGSL but forgets to update the Rust reference
//! 2. **Platform bugs** — shader compiler differences between Vulkan/Metal/WebGPU
//!
//! The Rust reference + its unit tests catch algorithm bugs (boundary correctness,
//! continuity, inside/outside). This GPU test ensures the shipped shader matches.

use lumina::math::sdf as reference;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

/// Arc parameters for a single test case.
/// All individual f32 fields — no vec2/vec3 in storage buffers (WGSL alignment differs).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ArcTestCase {
    point_x: f32,
    point_y: f32,
    start_angle: f32,
    sweep_angle: f32,
    inner_r: f32,
    outer_r: f32,
    _pad: [f32; 2],
}

/// Result from the compute shader (4 bytes, no padding needed).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SdfResult {
    value: f32,
}

fn point_on_arc(angle: f32, radius: f32) -> [f32; 2] {
    [angle.sin() * radius, -angle.cos() * radius]
}

/// Build a list of test cases that exercise all the interesting arc configurations.
fn build_test_cases() -> Vec<ArcTestCase> {
    let mut cases = Vec::new();

    let mut add = |p: [f32; 2], start: f32, sweep: f32, inner: f32, outer: f32| {
        cases.push(ArcTestCase {
            point_x: p[0],
            point_y: p[1],
            start_angle: start,
            sweep_angle: sweep,
            inner_r: inner,
            outer_r: outer,
            _pad: [0.0; 2],
        });
    };

    // Boundary points
    add(point_on_arc(FRAC_PI_4, 50.0), 0.0, FRAC_PI_2, 0.0, 50.0); // outer radius
    add(point_on_arc(FRAC_PI_4, 37.5), 0.0, FRAC_PI_2, 37.5, 50.0); // inner radius
    add(point_on_arc(0.0, 25.0), 0.0, FRAC_PI_2, 0.0, 50.0); // cap start
    add(point_on_arc(FRAC_PI_2, 25.0), 0.0, FRAC_PI_2, 0.0, 50.0); // cap end

    // Inside points
    add(point_on_arc(FRAC_PI_4, 25.0), 0.0, FRAC_PI_2, 0.0, 50.0); // center of pie
    add(point_on_arc(FRAC_PI_2, 43.75), 0.0, 3.0 * FRAC_PI_2, 37.5, 50.0); // inside 270° ring
    add(point_on_arc(100.0_f32.to_radians(), 40.0), 0.0, 270.0_f32.to_radians(), 30.0, 50.0);

    // Outside points
    add(point_on_arc(135.0_f32.to_radians(), 25.0), 0.0, FRAC_PI_2, 0.0, 50.0); // past sweep
    add(point_on_arc(315.0_f32.to_radians(), 25.0), 0.0, FRAC_PI_2, 0.0, 50.0); // before start
    add(point_on_arc(FRAC_PI_4, 80.0), 0.0, FRAC_PI_2, 0.0, 50.0); // beyond outer
    add(point_on_arc(FRAC_PI_4, 10.0), 0.0, FRAC_PI_2, 37.5, 50.0); // in hole
    add([0.0, 0.0], 0.0, FRAC_PI_2, 37.5, 50.0); // origin

    // Angular boundaries at various sweep sizes
    for sweep_deg in [30.0_f32, 90.0, 180.0, 270.0, 350.0] {
        let sweep = sweep_deg.to_radians();
        let inner = if sweep_deg > 150.0 { 37.5 } else { 0.0 };
        let mid_r = (inner + 50.0) / 2.0;
        // Just inside end boundary
        add(point_on_arc(sweep - 2.0_f32.to_radians(), mid_r), 0.0, sweep, inner, 50.0);
        // Just outside end boundary
        add(point_on_arc(sweep + 5.0_f32.to_radians(), mid_r), 0.0, sweep, inner, 50.0);
    }

    // Full circle
    add([0.0, 0.0], 0.0, TAU, 37.5, 50.0);
    add([0.0, -43.75], 0.0, TAU, 37.5, 50.0);

    // Non-zero start
    add(point_on_arc(135.0_f32.to_radians(), 25.0), FRAC_PI_2, FRAC_PI_2, 0.0, 50.0);
    add(point_on_arc(45.0_f32.to_radians(), 25.0), FRAC_PI_2, FRAC_PI_2, 0.0, 50.0);

    cases
}

/// Extract the `sd_arc` function from sdf.wgsl source.
fn extract_sd_arc(wgsl_source: &str) -> String {
    // Find the function start
    let fn_start = wgsl_source
        .find("fn sd_arc(")
        .expect("sd_arc function not found in sdf.wgsl");

    // Find the matching closing brace by counting braces
    let from_fn = &wgsl_source[fn_start..];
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
    assert!(fn_end > 0, "Could not find end of sd_arc function");

    from_fn[..fn_end].to_string()
}

/// Build a compute shader that evaluates sd_arc at test points.
fn build_compute_shader(sd_arc_source: &str, num_cases: u32) -> String {
    // Use individual f32 fields only — never vec2/vec3 in storage buffers (WGSL alignment).
    format!(
        r#"
struct ArcTestCase {{
    point_x: f32,
    point_y: f32,
    start_angle: f32,
    sweep_angle: f32,
    inner_r: f32,
    outer_r: f32,
    _pad0: f32,
    _pad1: f32,
}};

@group(0) @binding(0)
var<storage, read> cases: array<ArcTestCase>;

@group(0) @binding(1)
var<storage, read_write> results: array<f32>;

{sd_arc_source}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {{
    let idx = gid.x;
    if idx >= {num_cases}u {{
        return;
    }}
    let c = cases[idx];
    results[idx] = sd_arc(vec2<f32>(c.point_x, c.point_y), c.start_angle, c.sweep_angle, c.inner_r, c.outer_r);
}}
"#
    )
}

#[test]
#[ignore = "requires GPU backend"]
fn gpu_sd_arc_matches_reference() {
    // 1. Build test cases and compute reference values
    let cases = build_test_cases();
    let reference_values: Vec<f32> = cases
        .iter()
        .map(|c| {
            reference::sd_arc(
                [c.point_x, c.point_y],
                c.start_angle,
                c.sweep_angle,
                c.inner_r,
                c.outer_r,
            )
        })
        .collect();

    // 2. Extract sd_arc from the real WGSL and build compute shader
    let sdf_wgsl = include_str!("../../src/backend/shaders/sdf.wgsl");
    let sd_arc_fn = extract_sd_arc(sdf_wgsl);
    let shader_source = build_compute_shader(&sd_arc_fn, cases.len() as u32);

    // 3. GPU setup
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        ..Default::default()
    }))
    .expect("No GPU adapter available");

    let (device, queue) = pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("SDF compute test"),
            ..Default::default()
        },
    ))
    .expect("Failed to create device");

    // 4. Create shader module
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("sd_arc compute test"),
        source: wgpu::ShaderSource::Wgsl(shader_source.into()),
    });

    // 5. Create buffers
    let cases_bytes = bytemuck::cast_slice::<ArcTestCase, u8>(&cases);
    let input_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test cases"),
        size: cases_bytes.len() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&input_buffer, 0, cases_bytes);

    let result_size = (cases.len() * std::mem::size_of::<f32>()) as u64;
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

    // 6. Create pipeline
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
        bind_group_layouts: &[&bind_group_layout],
        push_constant_ranges: &[],
    });

    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("sd_arc test"),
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

    // 7. Dispatch
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        let workgroups = (cases.len() as u32 + 63) / 64;
        pass.dispatch_workgroups(workgroups, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output_buffer, 0, &staging_buffer, 0, result_size);
    queue.submit(std::iter::once(encoder.finish()));

    // 8. Read back
    let buffer_slice = staging_buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    buffer_slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv()
        .expect("channel closed")
        .expect("buffer map failed");

    let data = buffer_slice.get_mapped_range();
    let gpu_results: &[f32] = bytemuck::cast_slice(&data);

    // 9. Compare GPU vs Rust reference
    let tolerance = 0.01; // Allow small float differences between CPU and GPU
    let mut mismatches = Vec::new();
    for (i, (&gpu, &expected)) in gpu_results.iter().zip(reference_values.iter()).enumerate() {
        let diff = (gpu - expected).abs();
        if diff > tolerance {
            mismatches.push(format!(
                "  case {i}: GPU={gpu:.4}, Rust={expected:.4}, diff={diff:.4}"
            ));
        }
    }

    drop(data);
    staging_buffer.unmap();

    assert!(
        mismatches.is_empty(),
        "GPU sd_arc diverges from Rust reference ({} of {} cases):\n{}",
        mismatches.len(),
        cases.len(),
        mismatches.join("\n")
    );
}
