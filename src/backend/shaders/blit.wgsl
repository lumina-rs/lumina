// Blit / Copy Shader
//
// Used for:
// - Copying textures between render targets
// - Final compositing of blurred background with scene
// - Downsampling/upsampling between different resolution targets

struct BlitUniforms {
    // Tint color multiplied with texture sample
    tint: vec4<f32>,
    // Source UV rect: (x, y, width, height) - for sampling a sub-region
    source_rect: vec4<f32>,
    // Clip rect in pixels: (x, y, width, height). For SDF corner masking.
    // Set to (0, 0, 0, 0) to disable masking.
    clip_rect: vec4<f32>,
    // Corner radii in pixels: [top-left, top-right, bottom-right, bottom-left]
    corner_radii: vec4<f32>,
    // Destination rect in pixels: (x, y, width, height).
    // Set width <= 0 for fullscreen mode (uses 3-vertex triangle).
    // Set width > 0 for positioned mode (uses 6-vertex quad).
    dest_rect: vec4<f32>,
    // Viewport size in pixels for NDC conversion in positioned mode.
    viewport_size: vec2<f32>,
    // Output-alpha multiplier, independent of `tint`. Used to composite a source
    // at a given opacity: `tint.a` is the rgb tint-mix intensity (frosted-glass
    // backdrops), while `opacity` scales the final alpha so src-over blending
    // dims the source toward the destination. 1.0 = fully opaque (no change).
    opacity: f32,
    // 1.0 when the source holds premultiplied alpha (an RTT rendered over a
    // transparent clear): fs_copy un-premultiplies after sampling so the
    // straight-alpha tint/blend math composites true colors.
    source_premultiplied: f32,
}

@group(0) @binding(0)
var<uniform> uniforms: BlitUniforms;

@group(1) @binding(0)
var source_texture: texture_2d<f32>;

@group(1) @binding(1)
var source_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// Vertex shader supporting both fullscreen triangle and positioned quad modes.
// Mode is determined by dest_rect.z (width): <= 0 = fullscreen, > 0 = positioned.
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;

    // Check if positioned mode (dest_rect has non-zero width)
    let is_positioned = uniforms.dest_rect.z > 0.0;

    if is_positioned {
        // Positioned quad mode: 6 vertices (2 triangles)
        // Vertex order: 0-1-2, 3-4-5 forming a quad
        //   0---1
        //   | / |
        //   2---4 (vertex 3 = 1, vertex 5 = 2)
        let quad_uvs = array<vec2<f32>, 6>(
            vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
            vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0)
        );
        let uv = quad_uvs[vertex_index];

        // Convert dest_rect (pixel coords) to NDC
        let px = uniforms.dest_rect.x + uv.x * uniforms.dest_rect.z;
        let py = uniforms.dest_rect.y + uv.y * uniforms.dest_rect.w;
        let ndc_x = (px / uniforms.viewport_size.x) * 2.0 - 1.0;
        let ndc_y = 1.0 - (py / uniforms.viewport_size.y) * 2.0;

        out.position = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
        // Sample full source texture, transformed by source_rect
        out.uv = uniforms.source_rect.xy + uv * uniforms.source_rect.zw;
    } else {
        // Fullscreen triangle mode: 3 vertices covering entire screen
        let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
        let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;

        out.position = vec4<f32>(x, y, 0.0, 1.0);

        // UV coordinates with source rect transformation
        let base_uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
        out.uv = uniforms.source_rect.xy + base_uv * uniforms.source_rect.zw;
    }

    return out;
}

// Signed distance to one unbounded rounded-corner region (copied from
// sdf.wgsl — see that file for the derivation). corner_sign is the corner's
// outward direction (top-left = (-1, -1)).
fn sd_rounded_corner(p: vec2<f32>, b: vec2<f32>, corner_sign: vec2<f32>, r: f32) -> f32 {
    let q = corner_sign * p - b + vec2<f32>(r);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r;
}

// Signed distance function for rounded rectangle
// p: point relative to rectangle center
// b: half-size of rectangle (width/2, height/2)
// r: corner radii [top-left, top-right, bottom-right, bottom-left]
//
// Mirror of `sd_rounded_box` in sdf.wgsl — see that file for the full
// explanation of the over-half general path.
fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    let max_radius = max(max(r.x, r.y), max(r.z, r.w));
    if max_radius <= min(b.x, b.y) {
        // Select corner radius based on quadrant
        var radii = r;
        if p.x > 0.0 {
            radii = vec4<f32>(radii.y, radii.x, radii.w, radii.z); // swap left/right
        }
        if p.y > 0.0 {
            radii = vec4<f32>(radii.w, radii.z, radii.y, radii.x); // swap top/bottom
        }
        let radius = radii.x;

        let q = abs(p) - b + vec2<f32>(radius);
        return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - radius;
    }

    // Over-half radii: intersection of the four rounded-corner regions.
    let d_tl = sd_rounded_corner(p, b, vec2<f32>(-1.0, -1.0), r.x);
    let d_tr = sd_rounded_corner(p, b, vec2<f32>(1.0, -1.0), r.y);
    let d_br = sd_rounded_corner(p, b, vec2<f32>(1.0, 1.0), r.z);
    let d_bl = sd_rounded_corner(p, b, vec2<f32>(-1.0, 1.0), r.w);
    return max(max(d_tl, d_tr), max(d_br, d_bl));
}

// Coverage of the clip shape at this fragment.
//
// `p` is in device pixels, so one pixel is one unit of distance: the prelude's
// cell offsets apply directly and no derivatives are involved, unlike the
// shape-space path in sdf.wgsl. Same estimator either way, so a rounded clip
// lands on the same edge as a border drawn around it.
fn clip_coverage(p: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>) -> f32 {
    let dist = sd_rounded_box(p, half_size, radii);
    if !coverage_needs_grid(dist, 1.0) {
        return coverage_single(dist, 1.0);
    }

    var covered = 0.0;
    for (var i = 0; i < COVERAGE_CELL_COUNT; i = i + 1) {
        let d = sd_rounded_box(p + coverage_cell_offset(i), half_size, radii);
        covered = covered + coverage_cell_area(d, 1.0);
    }
    return covered / f32(COVERAGE_CELL_COUNT);
}

// Calculate alpha for SDF-based masking with anti-aliasing
fn sdf_mask_alpha(frag_pos: vec2<f32>) -> f32 {
    // Check if masking is enabled (clip_rect has non-zero size)
    let clip_size = uniforms.clip_rect.zw;
    if clip_size.x <= 0.0 || clip_size.y <= 0.0 {
        return 1.0; // No masking
    }

    // Check if any corner radius is non-zero
    let max_radius = max(max(uniforms.corner_radii.x, uniforms.corner_radii.y),
                         max(uniforms.corner_radii.z, uniforms.corner_radii.w));
    if max_radius <= 0.0 {
        return 1.0; // No rounded corners, scissor rect handles clipping
    }

    // Calculate position relative to clip rect center
    let clip_center = uniforms.clip_rect.xy + clip_size * 0.5;
    let p = frag_pos - clip_center;

    return clip_coverage(p, clip_size * 0.5, uniforms.corner_radii);
}

// Simple copy with tint.
// tint.a controls rgb tint-mix intensity (mix between raw and tinted), not alpha.
// Output alpha = source alpha * SDF corner mask * `opacity`, so transparent
// regions in RTT textures (e.g. scroll containers) composite correctly and an
// `opacity` < 1.0 dims the source toward the destination under src-over blending.
@fragment
fn fs_copy(in: VertexOutput) -> @location(0) vec4<f32> {
    // Apply SDF mask for rounded corners
    let mask_alpha = sdf_mask_alpha(in.position.xy);
    if mask_alpha <= 0.0 {
        discard;
    }

    var color = textureSample(source_texture, source_sampler, in.uv);
    // Un-premultiply RTT sources so translucent flattened content keeps its
    // true color through the straight-alpha blend below (branchless: the mix
    // is identity when source_premultiplied is 0.0).
    let straight = color.rgb / max(color.a, 1e-4);
    color = vec4(mix(color.rgb, straight, uniforms.source_premultiplied), color.a);
    let raw = color.rgb;
    color = vec4(color.rgb * uniforms.tint.rgb, color.a);
    let final_rgb = mix(raw, color.rgb, uniforms.tint.a);
    return vec4<f32>(final_rgb, color.a * mask_alpha * uniforms.opacity);
}

// Alpha blend composite: source over destination
// Used when compositing UI elements over blurred background
@fragment
fn fs_composite(in: VertexOutput) -> @location(0) vec4<f32> {
    // Apply SDF mask for rounded corners
    let mask_alpha = sdf_mask_alpha(in.position.xy);
    if mask_alpha <= 0.0 {
        discard;
    }

    var color = textureSample(source_texture, source_sampler, in.uv);
    let raw = color.rgb;
    color = vec4(color.rgb * uniforms.tint.rgb, color.a);
    let final_rgb = mix(raw, color.rgb, uniforms.tint.a);
    return vec4<f32>(final_rgb, color.a * mask_alpha * uniforms.opacity);
}

// Premultiplied-alpha composite of a layer-filter RTT.
//
// The layer-filter pipeline renders a subtree to a transparent RTT and blurs it,
// producing PREMULTIPLIED data — colour already scaled by coverage (see the filter
// plan §5.8). Compositing it back uses premultiplied "over"
// (PREMULTIPLIED_ALPHA_BLENDING on the pipeline), and any coverage scaling — the
// layer opacity and the inherited ancestor clip — must multiply ALL FOUR channels,
// not just alpha. Scaling alpha alone would unpremultiply the pixel and bleed a
// colour fringe; scaling rgb and a together keeps `rgb = colour · alpha` intact.
//
// `tint.a` carries the layer opacity. `sdf_mask_alpha` is the inherited ancestor
// rounded clip (returns 1.0 when there is no rounded clip — a sharp rectangular
// ancestor clip is the render-pass scissor, set by the caller). This is where
// "filter first, ancestor clip second" falls out: the clip masks the blurred
// result, not the pre-filter content.
@fragment
fn fs_premult_composite(in: VertexOutput) -> @location(0) vec4<f32> {
    let src = textureSample(source_texture, source_sampler, in.uv);
    let coverage = uniforms.tint.a * sdf_mask_alpha(in.position.xy);
    // Scale all four premultiplied channels by the coverage scalar.
    return src * coverage;
}

// =============================================================================
// Alpha mask texture (Bind Group 2)
// =============================================================================
// Separate bind group for the alpha mask texture, used by fs_masked_blit.
// The mask is an R8 texture rendered by the SDF pipeline's fs_mask_write.

@group(2) @binding(0)
var mask_texture: texture_2d<f32>;

@group(2) @binding(1)
var mask_sampler: sampler;

// Composites children texture (source) modulated by alpha mask texture.
// source_texture (group 1) = children rendered to offscreen RTT target
// mask_texture (group 2) = SDF shape rendered as soft alpha to R8 texture
//
// The mask UV is derived from the fragment's screen position and the dest_rect,
// mapping the positioned quad back to the mask texture's UV space.
@fragment
fn fs_masked_blit(in: VertexOutput) -> @location(0) vec4<f32> {
    // Sample source (children content) — same as fs_copy
    // Sample unconditionally for WebGPU uniform control flow
    var source_color = textureSample(source_texture, source_sampler, in.uv);

    // Un-premultiply RTT sources — same as fs_copy. The source RTT renders
    // over a transparent clear, so its antialiased fringes hold premultiplied
    // color; the straight-alpha blend below would weight them by alpha a
    // second time, darkening every partial-coverage pixel toward black.
    let straight = source_color.rgb / max(source_color.a, 1e-4);
    source_color = vec4(
        mix(source_color.rgb, straight, uniforms.source_premultiplied),
        source_color.a,
    );

    // Sample mask texture using the same UV as source
    // Both textures cover the same logical region (the masked container's bounds)
    let mask_val = textureSample(mask_texture, mask_sampler, in.uv).r;

    // Apply SDF corner masking from blit uniforms (for rounded container bounds)
    let corner_alpha = sdf_mask_alpha(in.position.xy);

    // Combine: content alpha * mask alpha * corner alpha * opacity
    let final_alpha = source_color.a * mask_val * corner_alpha * uniforms.opacity;

    // Apply tint (same logic as fs_copy)
    let tinted = source_color.rgb * uniforms.tint.rgb;
    let final_rgb = mix(source_color.rgb, tinted, uniforms.tint.a);

    return vec4<f32>(final_rgb, final_alpha);
}

// Writes `uniforms.tint` verbatim (`BlendState::REPLACE`) within the active
// hardware scissor rect to clear partial damage regions on persistent targets.
@fragment
fn fs_solid_clear() -> @location(0) vec4<f32> {
    return uniforms.tint;
}
