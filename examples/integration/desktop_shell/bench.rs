//! Deterministic headless benchmark harness for `desktop_shell` (`--bench`).
//!
//! Drives the exact same `DesktopShellApp` code path through
//! `Renderer::new_headless` at 1280×800 @ 2× (2560×1600 physical pixels)
//! across all 8 interactive desktop workloads, printing p50/p95 CPU frame time,
//! rebuild/layout share, GPU timing (under `--features profiler`),
//! `DamageStats` (`area_fraction`, blur cache hits/misses), and
//! `SceneCacheStats` fragment writes.

use lumina::{ColorScheme, Renderer, RendererConfig};
use web_time::Instant;

use crate::DesktopShellApp;
use crate::state::{ResizeEdge, WindowId};

const BENCH_W: u32 = 2560;
const BENCH_H: u32 = 1600;
const BENCH_SCALE: f32 = 2.0;
const WARMUP_FRAMES: usize = 10;
const MEASURED_FRAMES: usize = 60;
const DT: f32 = 1.0 / 60.0;

struct WorkloadStats {
    name: &'static str,
    cpu_p50_ms: f64,
    cpu_p95_ms: f64,
    rebuild_p50_ms: f64,
    gpu_p50_ms: f64,
    avg_damage_pct: f64,
    full_redraws: usize,
    blur_hits: u64,
    blur_misses: u64,
    scene_writes: u64,
    rebuilds: usize,
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = (((sorted.len() - 1) as f64) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn run_workload<F>(
    name: &'static str,
    mut setup: impl FnMut(&mut DesktopShellApp, &mut Renderer),
    mut step_frame: F,
) -> Result<WorkloadStats, String>
where
    F: FnMut(&mut DesktopShellApp, &mut Renderer, usize),
{
    let mut renderer = pollster::block_on(Renderer::new_headless(
        BENCH_W,
        BENCH_H,
        BENCH_SCALE,
        RendererConfig::default(),
    ))
    .map_err(|e| format!("new_headless failed: {e}"))?;

    let mut app = DesktopShellApp::new_with_scheme(ColorScheme::Dark);
    app.init_with_renderer(&mut renderer)
        .map_err(|e| format!("init_with_renderer failed: {e}"))?;

    setup(&mut app, &mut renderer);

    let mut time = 0.0_f64;
    for i in 0..WARMUP_FRAMES {
        step_frame(&mut app, &mut renderer, i);
        let _ = app
            .step_and_render(&mut renderer, DT, time)
            .map_err(|e| format!("{name} warmup render failed: {e}"))?;
        time += DT as f64;
    }
    let _ = renderer.device().poll(wgpu::PollType::wait_indefinitely());

    let writes_before = app
        .tree
        .as_ref()
        .map(|t| t.scene_cache_stats().total_writes)
        .unwrap_or(0);

    let mut cpu_ms = Vec::with_capacity(MEASURED_FRAMES);
    let mut rebuild_ms = Vec::with_capacity(MEASURED_FRAMES);
    let mut gpu_ms = Vec::with_capacity(MEASURED_FRAMES);
    let mut sum_damage_pct = 0.0_f64;
    let mut full_redraws = 0usize;
    let mut blur_hits = 0u64;
    let mut blur_misses = 0u64;
    let mut rebuilds = 0usize;

    for i in 0..MEASURED_FRAMES {
        let t0 = Instant::now();
        app.reset_frame_counters();
        step_frame(&mut app, &mut renderer, WARMUP_FRAMES + i);
        let frame_info = app
            .step_and_render(&mut renderer, DT, time)
            .map_err(|e| format!("{name} render failed: {e}"))?;
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        time += DT as f64;

        cpu_ms.push(elapsed_ms);
        rebuild_ms.push(frame_info.rebuild_ms);
        if frame_info.did_rebuild {
            rebuilds += 1;
        }

        let stats = renderer.compositor().damage_stats();
        sum_damage_pct += (stats.area_fraction as f64) * 100.0;
        if stats.full_redraw {
            full_redraws += 1;
        }
        blur_hits += u64::from(stats.blur_cache_hits);
        blur_misses += u64::from(stats.blur_cache_misses);

        #[cfg(feature = "profiler")]
        {
            if let Some(last) = renderer.compositor().profiler().latest()
                && let Some(ref gpu) = last.gpu_timing
            {
                gpu_ms.push(gpu.gpu_total_us / 1000.0);
            }
        }
    }

    let _ = renderer.device().poll(wgpu::PollType::wait_indefinitely());

    let writes_after = app
        .tree
        .as_ref()
        .map(|t| t.scene_cache_stats().total_writes)
        .unwrap_or(0);

    cpu_ms.sort_by(f64::total_cmp);
    rebuild_ms.sort_by(f64::total_cmp);
    gpu_ms.sort_by(f64::total_cmp);

    #[cfg(feature = "profiler")]
    if let Some(summary) = renderer.compositor().profiler().summary() {
        let mut phases: Vec<(&'static str, f64)> = summary
            .cpu_phases
            .iter()
            .map(|(k, v)| (*k, v.avg / 1000.0))
            .filter(|(_, ms)| *ms >= 0.02)
            .collect();
        phases.sort_by(|a, b| b.1.total_cmp(&a.1));
        if !phases.is_empty() {
            let top: Vec<String> = phases
                .into_iter()
                .take(4)
                .map(|(k, ms)| format!("{k}={ms:.2}ms"))
                .collect();
            eprintln!("  [{name}] phases(p50): {}", top.join(", "));
        }
    }

    #[cfg(feature = "profiler")]
    if let Some(last) = renderer.compositor().profiler().latest()
        && let Some(ref gpu) = last.gpu_timing
    {
        let mut by_label: std::collections::HashMap<String, (f64, usize)> =
            std::collections::HashMap::new();
        for p in &gpu.passes {
            let entry = by_label.entry(p.label.clone()).or_insert((0.0, 0));
            entry.0 += p.gpu_us / 1000.0;
            entry.1 += 1;
        }
        let mut sorted: Vec<_> = by_label.into_iter().collect();
        sorted.sort_by(|a, b| b.1.0.total_cmp(&a.1.0));
        let top: Vec<String> = sorted
            .into_iter()
            .take(5)
            .map(|(k, (ms, n))| format!("{k}({n})={ms:.2}ms"))
            .collect();
        eprintln!("  [{name}] gpu_passes: {}", top.join(", "));
    }

    Ok(WorkloadStats {
        name,
        cpu_p50_ms: percentile(&cpu_ms, 0.50),
        cpu_p95_ms: percentile(&cpu_ms, 0.95),
        rebuild_p50_ms: percentile(&rebuild_ms, 0.50),
        gpu_p50_ms: if gpu_ms.is_empty() {
            0.0
        } else {
            percentile(&gpu_ms, 0.50)
        },
        avg_damage_pct: sum_damage_pct / MEASURED_FRAMES as f64,
        full_redraws,
        blur_hits,
        blur_misses,
        scene_writes: writes_after.saturating_sub(writes_before),
        rebuilds,
    })
}

/// Runs all 8 workloads and prints a compact benchmark table.
pub fn run_all() -> Result<(), String> {
    println!(
        "desktop_shell headless benchmark ({BENCH_W}x{BENCH_H} @{BENCH_SCALE}x, {MEASURED_FRAMES} frames/workload)"
    );
    println!(
        "{:<22} {:>8} {:>8} {:>9} {:>8} {:>7} {:>5} {:>10} {:>8} {:>7}",
        "WORKLOAD",
        "CPU p50",
        "CPU p95",
        "Reb+Lay",
        "GPU p50",
        "Dmg %",
        "Full",
        "Blur H/M",
        "SCWrite",
        "Reb#"
    );
    println!("{}", "-".repeat(102));

    let results = [
        // W1: Static windows with Live GPU shader playing.
        run_workload("W1_live_gpu_rest", |_app, _r| {}, |_app, _r, _| {})?,
        // W2: Dock icon hover spring oscillating (Live GPU paused so signal is pure dock hover).
        run_workload(
            "W2_dock_hover",
            |app, _r| {
                app.state.live_canvas_playing = false;
            },
            |app, _r, i| {
                if i % 12 == 0 {
                    let next = if (i / 12) % 2 == 0 { Some(0) } else { None };
                    app.state.set_dock_hover(next);
                }
            },
        )?,
        // W3: Focus switching between Activity & Inspector (shadow + rim elevation spring).
        run_workload(
            "W3_focus_switch",
            |app, _r| {
                app.state.live_canvas_playing = false;
            },
            |app, _r, i| {
                if i % 20 == 0 {
                    let id = if (i / 20) % 2 == 0 {
                        WindowId::Activity
                    } else {
                        WindowId::Inspector
                    };
                    app.state.focus(id);
                }
            },
        )?,
        // W4: Zero-relayout titlebar drag of translucent Inspector across Live GPU & Activity.
        run_workload(
            "W4_titlebar_drag",
            |app, _r| {
                app.state.live_canvas_playing = false;
                app.state.begin_move(WindowId::Inspector, [560.0, 400.0]);
            },
            |app, r, i| {
                let angle = i as f32 * 0.14;
                let cx = 560.0 + angle.cos() * 75.0;
                let cy = 400.0 + angle.sin() * 45.0;
                app.apply_drag_move(r, [cx, cy]);
            },
        )?,
        // W5: All 3 windows spring-animating between Tiled and Editorial Triad.
        run_workload(
            "W5_tile_springs",
            |app, _r| {
                app.state.live_canvas_playing = false;
            },
            |app, _r, i| {
                if i % 30 == 0 {
                    if (i / 30) % 2 == 0 {
                        app.state.tile_windows();
                    } else {
                        app.state.reset_layout();
                    }
                }
            },
        )?,
        // W6: Smooth scrolling down the 250-row Activity stream (`cache_scroll_content`).
        run_workload(
            "W6_activity_scroll",
            |app, _r| {
                app.state.live_canvas_playing = false;
            },
            |app, _r, i| {
                if let Some(tree) = &mut app.tree {
                    let y = -(((i % 40) as f32) * 18.0);
                    tree.set_scroll_offset_by_key("activity-scroll", 0.0, y);
                }
            },
        )?,
        // W7: Ambient wallpaper `phase_px` drift with Live GPU paused.
        run_workload(
            "W7_ambient_drift",
            |app, _r| {
                app.state.live_canvas_playing = false;
                app.state.ambient_drift = true;
            },
            |_app, _r, _| {},
        )?,
        // W8: Live window edge resize on Activity.
        run_workload(
            "W8_window_resize",
            |app, _r| {
                app.state.live_canvas_playing = false;
                let r = app.state.window(WindowId::Activity).restored_rect;
                app.state
                    .begin_resize(WindowId::Activity, ResizeEdge::W, [r.x, r.y + 100.0]);
            },
            |app, r, i| {
                let base_x = 738.0;
                let dx = (i as f32 * 0.16).sin() * 60.0;
                app.apply_drag_move(r, [base_x + dx, 200.0]);
            },
        )?,
    ];

    for r in &results {
        println!(
            "{:<22} {:>7.2}ms {:>7.2}ms {:>8.2}ms {:>7.2}ms {:>6.1}% {:>5} {:>4}/{:<5} {:>8} {:>7}",
            r.name,
            r.cpu_p50_ms,
            r.cpu_p95_ms,
            r.rebuild_p50_ms,
            r.gpu_p50_ms,
            r.avg_damage_pct,
            r.full_redraws,
            r.blur_hits,
            r.blur_misses,
            r.scene_writes,
            r.rebuilds,
        );
    }
    Ok(())
}

/// Renders a deterministic 2× Retina snapshot of the default editorial triad
/// in `scheme` to `path` (`--snap-dark <path>` / `--snap-light <path>`).
pub fn render_snapshot(scheme: ColorScheme, path: &str) -> Result<(), String> {
    let mut renderer = pollster::block_on(Renderer::new_headless(
        BENCH_W,
        BENCH_H,
        BENCH_SCALE,
        RendererConfig::default(),
    ))
    .map_err(|e| format!("new_headless failed: {e}"))?;

    let mut app = DesktopShellApp::new_with_scheme(scheme);
    app.init_with_renderer(&mut renderer)
        .map_err(|e| format!("init_with_renderer failed: {e}"))?;
    app.state.set_scheme_override(match scheme {
        ColorScheme::Dark => crate::state::SchemeOverride::Dark,
        ColorScheme::Light => crate::state::SchemeOverride::Light,
    });

    let mut time = 0.0_f64;
    for _ in 0..20 {
        let _ = app
            .step_and_render(&mut renderer, DT, time)
            .map_err(|e| format!("warmup render failed: {e}"))?;
        time += DT as f64;
    }

    renderer.request_screenshot();
    let _ = app
        .step_and_render(&mut renderer, DT, time)
        .map_err(|e| format!("snapshot render failed: {e}"))?;
    let shot = renderer
        .take_screenshot()
        .ok_or_else(|| "take_screenshot returned None".to_string())?
        .map_err(|e| format!("take_screenshot failed: {e}"))?;
    let png = shot.to_png().map_err(|e| format!("to_png failed: {e}"))?;
    std::fs::write(path, png).map_err(|e| format!("write {path} failed: {e}"))?;
    Ok(())
}
