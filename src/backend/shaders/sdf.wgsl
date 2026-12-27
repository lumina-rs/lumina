// Lumina SDF Shader - 3D-Ready Edition
// Renders styled UI elements with:
// - Rounded rectangles via Signed Distance Fields
// - 3D transforms (quaternion rotation, scale, perspective camera)
// - Material system for shared visual properties
// - Per-frame uniform buffer for efficient updates

// ============================================================================
// Structures
// ============================================================================

struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
}

// Material properties shared across multiple quads.
// Matches Rust QuadMaterial struct layout exactly (including padding).
// All effects are orthogonal - any combination is valid.
//
// LAYOUT NOTE: Uses explicit f32 fields instead of vec2/vec3 because:
// - vec3<f32> has 16-byte alignment in WGSL but [f32; 3] has 4-byte in Rust
// - vec2<f32> has 8-byte alignment in WGSL but [f32; 2] has 4-byte in Rust
// Using only f32 and vec4 ensures identical memory layout in both languages.
struct QuadMaterial {
    // Border (zero widths = disabled)
    // border_widths = [top, right, bottom, left] in logical px.
    border_widths: vec4<f32>,
    border_gradient_id: u32,  // 0 = flat edge colours, >0 = index into `gradients`
    _pad0a: u32, _pad0b: u32, _pad0c: u32,
    border_color_top: vec4<f32>,
    border_color_right: vec4<f32>,
    border_color_bottom: vec4<f32>,
    border_color_left: vec4<f32>,

    // Shadows (zero count = disabled): [shadow_offset, shadow_offset+count)
    // is this material's slice of the `shadows` storage buffer (binding 4).
    shadow_offset: u32,
    shadow_count: u32,
    _pad1a: u32, _pad1b: u32,

    // Caustic shadows (refractive glass): outer shadows tint from the backdrop
    // scene behind the shape, as if light focused through the glass.
    shadow_mode: u32,             // 0 = solid, 1 = caustic
    shadow_saturation_boost: f32, // 1.0 = neutral
    shadow_brightness_boost: f32, // 0.0 = neutral
    _pad_shadow_mode: f32,

    // Gradient (zero alpha on both colors = disabled, or use gradient_id for advanced)
    gradient_start: vec4<f32>,
    gradient_end: vec4<f32>,
    gradient_angle: f32,
    gradient_id: u32,  // 0 = use simple gradient above, >0 = index into gradient buffer
    gradient_type: f32, // 0.0 = linear, 1.0 = conic
    _pad3b: f32,

    // Style transforms
    skew_x: f32,
    skew_y: f32,
    distortion: f32,
    _pad4: f32,

    // Texture (texture_id 0 = disabled)
    texture_id: u32,
    texture_is_template: u32,
    image_fit: u32,   // ImageFit::material_code: 0 fill, 1 cover, 2 contain, 3 scale-down
    texture_is_render_target: u32, // 1 = premultiplied texels in the frame's encoding
    texture_blend: f32,
    texture_scale_x: f32,
    texture_scale_y: f32,
    _pad6: f32,

    // Backdrop blur (full config embedded)
    backdrop_blur_enabled: u32,
    backdrop_blur_radius: f32,
    backdrop_vibrancy: f32,
    backdrop_brightness: f32,
    backdrop_noise: f32,
    _pad7a: f32, _pad7b: f32, _pad7c: f32,
    backdrop_tint: vec4<f32>,

    // === Optical Material Effects ===

    // Specular highlights
    specular_intensity: f32,  // 0.0 = disabled
    specular_power: f32,      // sharpness (1-64)
    light_position_x: f32,    // normalized 0-1
    light_position_y: f32,    // normalized 0-1

    // Surface effects (animated procedural overlays)
    surface_effect_intensity: f32,  // 0.0 = disabled
    surface_effect_chromatic: f32,  // chromatic aberration (1.0-2.0)
    surface_effect: u32,            // 0=static, 1=shimmer, 2=pulse, 3=ripple
    surface_effect_speed: f32,      // animation speed multiplier

    // Bevel: directional light-driven edge shading (NOT a CSS inset shadow)
    bevel_intensity: f32,     // 0.0 = disabled
    bevel_spread: f32,        // pixels from edge
    fresnel_intensity: f32, _pad_bevel_b: f32,
    bevel_color: vec4<f32>,   // shadow-side colour

    // Dynamic lighting
    lighting_mode: u32,       // 0=static, 1=cursor, 2=animated
    lighting_strength: f32,   // how much mode affects highlights
    _pad_lighting_a: f32, _pad_lighting_b: f32,

    // Corner smoothing for squircle geometry (refractive glass)
    corner_smoothing: f32,    // 0.0=standard, 0.6=squircle, 1.0=superellipse
    _pad_corner_a: f32, _pad_corner_b: f32, _pad_corner_c: f32,

    // UV Displacement (refractive lens effect)
    displacement_shape: u32,          // 0=none, 1=convex_lens
    displacement_strength: f32,       // center magnification (0.0-1.0)
    displacement_ior: f32,            // index of refraction (1.0-3.0)
    displacement_edge_strength: f32,  // edge refraction (0.0 = use center)
    displacement_edge_band: vec4<f32>, // EdgeBand: x = width, y = pull (logical px)
    // Glass fill & tint (glass material presets)
    backdrop_glass_fill_color: vec4<f32>,  // blended over blur before processing
    backdrop_effect: vec4<f32>,            // x = effect strength (flags bit 6)

    // Interaction ripple (Material Design ink splash)
    ripple_count: u32,                     // 0-3, 0 = disabled
    _pad_ripple_count_a: f32, _pad_ripple_count_b: f32, _pad_ripple_count_c: f32,
    ripple_color: vec4<f32>,               // shared ripple overlay color
    ripple_0: vec4<f32>,                   // [origin_x, origin_y, progress, opacity]
    ripple_1: vec4<f32>,                   // [origin_x, origin_y, progress, opacity]
    ripple_2: vec4<f32>,                   // [origin_x, origin_y, progress, opacity]

    // Reveal highlight (Windows Fluent cursor-tracking light)
    reveal: vec4<f32>,                     // [position_x, position_y, opacity, radius]
    reveal_color: vec4<f32>,               // reveal overlay color

    // Blur dispatch (CPU-only on the Rust side; mirrored here purely so
    // this struct's byte layout matches `QuadMaterial` — the shader never
    // reads these fields).
    backdrop_algorithm: u32,               // 0 = Kawase, 1 = Gaussian, 2 = DualFilter
    backdrop_capture_scale: f32,           // 0.0 sentinel = use library default
    backdrop_flags: u32,                   // bit0 noise_stable, bit1 blue_noise, bit2 reduced_transparency, bit3 adaptive
    backdrop_layer: u32,                   // backdrop stacking layer
    backdrop_solid_fallback: vec4<f32>,    // reduced-transparency fallback color
    adaptive_sample_radius: f32,           // adaptive vibrancy params (valid when bit3 set)
    adaptive_vibrancy_boost: f32,
    adaptive_border_blend: f32,
    adaptive_temporal_blend: f32,
    adaptive_blend_mode: u32,              // VibrancyBlendMode as u32
    _pad_backdrop_ext_a: f32, _pad_backdrop_ext_b: f32, _pad_backdrop_ext_c: f32,
    backdrop_ramp: vec4<f32>,              // progressive-blur ramp params (flags bit4/bit5)
    backdrop_rim: vec4<f32>,               // colour-stage rim: x = width (logical px), y = brightness
    backdrop_rim_fill_color: vec4<f32>,    // rim fill, in place of glass fill inside the band
    backdrop_sample: vec4<f32>,            // magnifier sampling: [offset_x, offset_y, sample_scale, 0]
    texture_uv_rect: vec4<f32>,            // atlas sub-rect [u0, v0, u_span, v_span]; [0,0,1,1] = full texture
}

// Per-instance style data stored in GPU storage buffer (Phase 15: style-indexed instancing).
// Matches Rust InstanceStyle struct layout exactly (160 bytes).
// Uses individual f32 fields (not vec2/vec3) to avoid WGSL/Rust alignment mismatches.
struct InstanceStyle {
    // Color [r, g, b, a] (16 bytes)
    color_r: f32,
    color_g: f32,
    color_b: f32,
    color_a: f32,
    // Corner radii [tl, tr, br, bl] (16 bytes)
    radius_tl: f32,
    radius_tr: f32,
    radius_br: f32,
    radius_bl: f32,
    // Material references (16 bytes)
    material_id: u32,
    flags: u32,
    texture_layer: u32,
    polygon_id: u32,
    // Transform origin + exposure (16 bytes)
    // origin x/y are normalized (0-1); origin z is a length in px — the
    // rotation pivot's lift off the quad plane (CSS transform-origin z).
    transform_origin_x: f32,
    transform_origin_y: f32,
    transform_origin_z: f32,
    exposure: f32,
    // Compositing (16 bytes) — opacity of everything the instance paints,
    // applied to the fragment's final alpha.
    opacity: f32,
    _pad_compositing_a: f32,
    _pad_compositing_b: f32,
    _pad_compositing_c: f32,
    // Perspective camera (16 bytes) — distance 0.0 = no perspective.
    // vanishing_x/y are in the same px space as quad positions.
    perspective_distance: f32,
    vanishing_x: f32,
    vanishing_y: f32,
    _pad_perspective: f32,
    // Outline band (32 bytes) — painted only when flags bit 11 is set.
    // Lengths are in the instance's px space, like radii.
    outline_r: f32,
    outline_g: f32,
    outline_b: f32,
    outline_a: f32,
    outline_width: f32,
    outline_offset: f32,
    _pad_outline_a: f32,
    _pad_outline_b: f32,
    // Analytical rounded-rect clip (32 bytes, physical pixels).
    // Zero width or height disables rounded clipping.
    rounded_clip_x: f32,
    rounded_clip_y: f32,
    rounded_clip_w: f32,
    rounded_clip_h: f32,
    rounded_clip_tl: f32,
    rounded_clip_tr: f32,
    rounded_clip_br: f32,
    rounded_clip_bl: f32,
}

struct InstanceInput {
    // Geometry (3D-ready) - CompactInstance layout (68 bytes)
    @location(2) quad_pos: vec3<f32>,         // [x, y, z]
    @location(3) quad_size: vec2<f32>,        // [width, height]

    // 3D Transform
    @location(4) rotation: vec4<f32>,         // quaternion [x, y, z, w]
    @location(5) scale: vec3<f32>,            // [sx, sy, sz]

    // Style reference (index into styles storage buffer)
    @location(6) @interpolate(flat) style_id: u32,

    // Fragment-shader clipping [x, y, width, height] in physical pixels
    @location(7) clip_rect: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) radii: vec4<f32>,
    @location(4) uv: vec2<f32>,
    @location(5) @interpolate(flat) material_id: u32,
    @location(6) @interpolate(flat) texture_layer: u32,
    // Shape geometry: [shape_type, polygon_id, vertex_count] packed into one
    // flat vec3<u32> so VertexOutput stays within iOS Metal's 15-variable limit
    // (locations 0..=13).
    @location(7) @interpolate(flat) shape_geometry: vec3<u32>,
    // HDR exposure (x) and per-instance opacity (y) — both flat per-instance.
    @location(8) @interpolate(flat) exposure_opacity: vec2<f32>,
    // Fragment-shader clipping rect [x, y, width, height] in physical pixels
    @location(9) @interpolate(flat) clip_rect: vec4<f32>,
    // Outline band: colour, and [width, offset, outline_only flag, unused].
    // Lengths are in the instance's px space, like radii and local_pos.
    @location(10) @interpolate(flat) outline_color: vec4<f32>,
    @location(11) @interpolate(flat) outline_params: vec4<f32>,
    // Compositing controls:
    //   x: Index into the InstanceStyle storage buffer for analytical rounded
    //      clip (0xFFFFFFFFu when unused).
    //   y: BlendMode flag code (QuadInstance::flags bits 24..=31).
    @location(12) @interpolate(flat) compositing: vec2<u32>,
    // Cursor position projected onto the quad's normalized [0, 1]^2 surface
    // (clamped radially onto the boundary when outside), used by LIGHTING_CURSOR.
    @location(13) @interpolate(flat) cursor_local: vec2<f32>,
}

// Per-frame uniforms - viewport, time, cursor, and debug data
// 48 bytes total, bound as group 2 in a buffer of each pass's own
struct FrameUniforms {
    viewport_size: vec2<f32>,   // Viewport dimensions in pixels
    time: f32,                   // Time in seconds for animated effects
    cursor_x: f32,               // Cursor X position in logical pixels
    cursor_y: f32,               // Cursor Y position in logical pixels
    cursor_pressure: f32,        // Cursor pressure (0.0-1.0) for stylus/touch
    viewport_offset: vec2<f32>,  // Viewport offset for RTT rendering (world-space origin)
    debug_mode: u32,             // 0=none, 1=z_heatmap, 2=layer, 3=material, 4=wireframe
    blend_space: u32,            // 1 = raw (non-sRGB) target: encode output; 0 = sRGB view
    scale: f32,                  // Display scale factor (logical px -> physical px)
    flags: u32,                  // Bit 0 = FRAME_FLAG_CURSOR_ACTIVE
}

const FRAME_FLAG_CURSOR_ACTIVE: u32 = 1u;

@group(2) @binding(0)
var<uniform> frame: FrameUniforms;

// Backdrop scene capture (part of the per-frame data group).
// - In backdrop render plans, holds the Scene texture for caustic shadow tinting.
// - In shader-composited CSS blend passes (`fs_main_blend`), holds a snapshot
//   of the render target pixels drawn before the blended quad.
// - Otherwise a 1x1 transparent dummy is bound; caustic shadows weight their
//   tint by sampled alpha, so the dummy degrades them to their solid color.
// Sampled with textureSampleLevel / textureLoad (no derivatives), so it is
// safe in non-uniform control flow — WebGPU included.
@group(2) @binding(1)
var scene_capture: texture_2d<f32>;
@group(2) @binding(2)
var scene_capture_sampler: sampler;

// Texture bindings for material system (Group 0)
// Note: Use texture_array_bind_group_layout() for TextureArray support.
// When using arrays, bind texture_2d_array instead of texture_2d.
@group(0) @binding(0)
var texture_atlas: texture_2d<f32>;
@group(0) @binding(1)
var texture_sampler: sampler;

// ============================================================================
// Materials & Gradients (Bind Group 1)
// ============================================================================

// Materials storage buffer - indexed by material_id from InstanceInput
@group(1) @binding(0)
var<storage, read> materials: array<QuadMaterial>;

// One gradient (64 bytes, matches Rust GradientRecord): its parameters and
// the run of `gradient_stops` that holds its stops.
struct GradientRecord {
    params0: vec4<f32>,   // linear [angle, period_px, phase_px, 0]; radial [center, radius]; conic [center, start_angle, 0]
    params1: vec4<f32>,   // radial [focal, period_px, phase_px]; conic [0, 0, period_px, phase_px]
    gradient_type: u32,
    tile_mode: u32,
    color_space: u32,
    first_stop: u32,
    stop_count: u32,
    _pad0: u32, _pad1: u32, _pad2: u32,
}

// One color stop (32 bytes, matches Rust GradientStop).
struct GradientStop {
    color: vec4<f32>,
    position: f32,
    easing: f32,      // exponent on the local t of the span ending here
    _pad0: f32, _pad1: f32,
}

// Gradient storage buffer - indexed by gradient_id from QuadMaterial
@group(1) @binding(1)
var<storage, read> gradients: array<GradientRecord>;

// Every gradient's stops; a record reads stop_count of them from first_stop.
@group(1) @binding(5)
var<storage, read> gradient_stops: array<GradientStop>;

// ============================================================================
// Polygon Data (Bind Group 1, Binding 2)
// ============================================================================

// Polygon record storage buffer (PolygonRecord lives in common.wgsl) - indexed by polygon_id
@group(1) @binding(2)
var<storage, read> polygons: array<PolygonRecord>;

// Flat vertex/radius table ([x, y, radius, 0]) indexed by (first_vertex, vertex_count)
@group(1) @binding(6)
var<storage, read> polygon_vertices: array<vec4<f32>>;

// Instance styles storage buffer - indexed by style_id from CompactInstance
// Phase 15: style-indexed instancing (deduplicated appearance data)
@group(1) @binding(3)
var<storage, read> styles: array<InstanceStyle>;

// One CSS box-shadow. 48 bytes; matches Rust ShadowInstance exactly (only
// f32/u32/vec4, color vec4 at the 16-aligned offset 16).
struct ShadowInstance {
    offset_x: f32,
    offset_y: f32,
    sigma: f32,           // Gaussian σ = CSS blur / 2
    spread: f32,          // grows (outer) / shrinks (inset) the box before blur
    color: vec4<f32>,
    inset: u32,           // 1 = inset, 0 = outer
    _pad0: u32, _pad1: u32, _pad2: u32,
}

// A shadow's lengths converted from logical to device pixels. Materials are
// shared across instances and hold logical lengths, while the fragment
// works in the instance's device-pixel space.
fn device_shadow(s: ShadowInstance, scale: f32) -> ShadowInstance {
    var d = s;
    d.offset_x = s.offset_x * scale;
    d.offset_y = s.offset_y * scale;
    d.sigma = s.sigma * scale;
    d.spread = s.spread * scale;
    return d;
}

// Shadow storage buffer - indexed by the (shadow_offset, shadow_count) range
// on QuadMaterial. Read in both the vertex (quad expansion) and fragment stages.
@group(1) @binding(4)
var<storage, read> shadows: array<ShadowInstance>;

// Gradient type constants (matches Rust GradientType enum)
const GRADIENT_LINEAR: u32 = 0u;
const GRADIENT_RADIAL: u32 = 1u;
const GRADIENT_CONIC: u32 = 2u;

// Tile mode constants (matches Rust GradientTile enum)
const TILE_CLAMP: u32 = 0u;
const TILE_REPEAT: u32 = 1u;
const TILE_MIRROR: u32 = 2u;

// Color space constants (matches Rust ColorSpace enum — append-only, never reorder)
const COLORSPACE_LINEAR_SRGB: u32 = 0u;
const COLORSPACE_OKLAB: u32 = 1u;
const COLORSPACE_SRGB: u32 = 2u;

// QuadInstance::FLAG_OUTLINE_ONLY: the instance paints only its outline band.
const OUTLINE_ONLY_FLAG: u32 = 0x800u;
// QuadInstance::FLAG_BACKFACE_HIDDEN: cull when rotated away from the viewer.
const BACKFACE_HIDDEN_FLAG: u32 = 0x1000u;
// QuadInstance::FLAG_WORLD_Z_TRANSLATE: transform_origin_z holds a world Z offset
// rather than a pre-rotation pivot lift.
const WORLD_Z_TRANSLATE_FLAG: u32 = 0x2000u;

// BlendMode flag codes (QuadInstance::flags bits 24..=31; matches Rust BlendMode::flag_code).
const BLEND_NORMAL: u32 = 0u;
const BLEND_ADDITIVE: u32 = 1u;
const BLEND_MULTIPLY: u32 = 2u;
const BLEND_SCREEN: u32 = 3u;
const BLEND_DARKEN: u32 = 4u;
const BLEND_LIGHTEN: u32 = 5u;
const BLEND_COLOR_DODGE: u32 = 6u;
const BLEND_COLOR_BURN: u32 = 7u;
const BLEND_HARD_LIGHT: u32 = 8u;
const BLEND_OVERLAY: u32 = 9u;
const BLEND_SOFT_LIGHT: u32 = 10u;
const BLEND_DIFFERENCE: u32 = 11u;
const BLEND_EXCLUSION: u32 = 12u;
const BLEND_HUE: u32 = 13u;
const BLEND_SATURATION: u32 = 14u;
const BLEND_COLOR: u32 = 15u;
const BLEND_LUMINOSITY: u32 = 16u;

// Shape type constants (matches Rust Shape enum / QuadInstance flags bits 0-7)
const SHAPE_ROUNDED_RECT: u32 = 0u;
const SHAPE_ELLIPSE: u32 = 1u;
const SHAPE_POLYGON: u32 = 2u;
const SHAPE_LINE: u32 = 3u;
const SHAPE_ARC: u32 = 4u;
const SHAPE_POLYLINE: u32 = 5u;
const SHAPE_PATH: u32 = 6u;

// Line cap style constants (matches Rust CapStyle enum)
const CAP_ROUND: i32 = 0;
const CAP_SQUARE: i32 = 1;
const CAP_FLAT: i32 = 2;

// Pi constants
const PI: f32 = 3.14159265359;
const TAU: f32 = 6.28318530718;

// MIN_PERSPECTIVE_W is defined in common.wgsl.

// ============================================================================
// Vertex Shader
// ============================================================================

// Convert quaternion to 3x3 rotation matrix
fn quat_to_mat3(q: vec4<f32>) -> mat3x3<f32> {
    let x = q.x;
    let y = q.y;
    let z = q.z;
    let w = q.w;

    return mat3x3<f32>(
        vec3<f32>(1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + w * z), 2.0 * (x * z - w * y)),
        vec3<f32>(2.0 * (x * y - w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + w * x)),
        vec3<f32>(2.0 * (x * z + w * y), 2.0 * (y * z - w * x), 1.0 - 2.0 * (x * x + y * y))
    );
}

// How far the drawn geometry reaches past the shape on screen, in device px.
// The rasterizer shades a pixel only when its centre lies inside the geometry,
// and the coverage estimator gives a pixel whose centre sits up to
// (sqrt(2)(N - 1) + 1) / 2N ~ 0.64 px outside an edge some coverage
// (N = COVERAGE_CELLS: the farthest cell centre across a 45-degree edge, plus
// that cell's filter), so one pixel holds every pixel the shape touches. It is
// measured in world px, which are the target's own px, or larger where a
// bucket-rounded target draws the frame stretched.
const AA_MARGIN_PX: f32 = 1.0;

// The quad's plane as the projection sees it. A point p of the plane, relative
// to the pivot and before scale, lands at X.xy / X.z in world px, where
// X = plane * vec3(p, 1) and X.z is the projective w (1 without a camera): the
// projection vs_main applies per vertex, less its clamp on w.
fn quad_plane(
    scale: vec2<f32>,
    rotation: mat3x3<f32>,
    origin_world: vec2<f32>,
    origin_z: f32,
    pivot_z: f32,
    perspective_distance: f32,
    vanishing_point: vec2<f32>,
) -> mat3x3<f32> {
    let ax = rotation[0] * scale.x;
    let ay = rotation[1] * scale.y;
    let a0 = rotation[2] * -pivot_z;
    if perspective_distance <= 0.0 {
        return mat3x3<f32>(
            vec3<f32>(ax.xy, 0.0),
            vec3<f32>(ay.xy, 0.0),
            vec3<f32>(origin_world + a0.xy, 1.0),
        );
    }
    // w = 1 - z_view / d, with z_view = ax.z p.x + ay.z p.y + a0.z + origin_z,
    // and the screen point V + (P - V) / w is (P + V (w - 1)) / w.
    let k = -1.0 / perspective_distance;
    let w = vec3<f32>(ax.z * k, ay.z * k, 1.0 + (a0.z + origin_z) * k);
    return mat3x3<f32>(
        vec3<f32>(ax.xy + vanishing_point * w.x, w.x),
        vec3<f32>(ay.xy + vanishing_point * w.y, w.y),
        vec3<f32>(origin_world + a0.xy + vanishing_point * (w.z - 1.0), w.z),
    );
}

// Corner `i` of the unit quad, walking (0,0), (1,0), (1,1), (0,1).
fn quad_corner(i: u32) -> vec2<f32> {
    return vec2<f32>(f32(((i + 1u) / 2u) % 2u), f32(i / 2u));
}

// Which of those corners a unit-quad vertex is.
fn quad_corner_index(position: vec2<f32>) -> u32 {
    return select(
        select(0u, 1u, position.x > 0.5),
        select(3u, 2u, position.x > 0.5),
        position.y > 0.5,
    );
}

// How far corner `corner` of the rect `rect_min`..`rect_min + rect_size` (in the
// plane's local units) moves so the drawn quad reaches AA_MARGIN_PX past every
// edge on screen: both projected edges at the corner pushed out along their
// normals, and the point where they meet mapped back through the plane. Mapping
// back keeps every fragment's local position where the unmoved quad put it, so
// the margin adds pixels without moving any.
//
// Zero where the projection gives no inverse worth trusting: a corner whose w
// vs_main clamps (the clamp is not part of the plane, so moving any vertex would
// change the mapping across the quad), a quad seen edge-on, or a corner so sharp
// that its pushed point is ill-conditioned. Every vertex of the quad decides
// from the same four corners, so they agree.
fn aa_margin_offset(
    plane: mat3x3<f32>,
    rect_min: vec2<f32>,
    rect_size: vec2<f32>,
    corner: u32,
) -> vec2<f32> {
    var screen: array<vec2<f32>, 4>;
    var ok = true;
    for (var i = 0u; i < 4u; i = i + 1u) {
        let x = plane * vec3<f32>(rect_min + quad_corner(i) * rect_size, 1.0);
        ok = ok && x.z >= MIN_PERSPECTIVE_W;
        screen[i] = x.xy / x.z;
    }

    // Twice the projected area: its sign is the winding, which says which side
    // of each edge is outside.
    var area2 = 0.0;
    for (var i = 0u; i < 4u; i = i + 1u) {
        let a = screen[i];
        let b = screen[(i + 1u) % 4u];
        area2 = area2 + a.x * b.y - a.y * b.x;
    }
    ok = ok && abs(area2) > 1e-3;
    let winding = sign(area2);

    // The rows of the inverse are cross products of the other two columns.
    let inverse = transpose(mat3x3<f32>(
        cross(plane[1], plane[2]),
        cross(plane[2], plane[0]),
        cross(plane[0], plane[1]),
    )) * (1.0 / determinant(plane));

    var offset = vec2<f32>(0.0);
    for (var i = 0u; i < 4u; i = i + 1u) {
        let at = screen[i];
        let incoming = at - screen[(i + 3u) % 4u];
        let outgoing = screen[(i + 1u) % 4u] - at;
        ok = ok && length(incoming) > 1e-3 && length(outgoing) > 1e-3;
        let n_in = winding * normalize(vec2<f32>(incoming.y, -incoming.x));
        let n_out = winding * normalize(vec2<f32>(outgoing.y, -outgoing.x));
        // 1 - cos of the corner's angle. The pushed point is the one AA_MARGIN_PX
        // out along both normals, 1 / sin(angle / 2) px from the corner: past
        // 45 px (under 2.6 degrees, only under steep perspective) it is skipped.
        let bend = 1.0 + dot(n_in, n_out);
        ok = ok && bend > 1e-3;
        let pushed = at + (n_in + n_out) * (AA_MARGIN_PX / bend);
        // inverse * (S, 1) is (p, 1) / w: the pushed point in the plane, scaled
        // by the reciprocal of its w, which must clear the clamp too.
        let h = inverse * vec3<f32>(pushed, 1.0);
        ok = ok && h.z > 0.0 && h.z * MIN_PERSPECTIVE_W <= 1.0;
        let moved = h.xy / h.z - (rect_min + quad_corner(i) * rect_size);
        offset = select(offset, moved, i == corner);
    }
    return select(vec2<f32>(0.0), offset, ok);
}

// Projects a window-space physical cursor position onto the quad's normalized
// [0, 1]^2 surface through `plane` (exact inverse of rotation, scale, and
// perspective). Inside the quad this tracks the pointer 1:1; outside, it
// clamps radially from the quad center onto the [0, 1]^2 perimeter so the
// highlight and bevel stay anchored on the edge facing the cursor.
fn project_cursor_to_quad(
    plane: mat3x3<f32>,
    origin_2d: vec2<f32>,
    quad_size: vec2<f32>,
    cursor_phys: vec2<f32>,
) -> vec2<f32> {
    let det = determinant(plane);
    if abs(det) <= 1e-6 {
        return vec2<f32>(0.5);
    }
    let inv = transpose(mat3x3<f32>(
        cross(plane[1], plane[2]),
        cross(plane[2], plane[0]),
        cross(plane[0], plane[1]),
    )) * (1.0 / det);
    let h = inv * vec3<f32>(cursor_phys, 1.0);
    if h.z <= 1e-6 {
        return vec2<f32>(0.5);
    }
    let local_from_top_left = h.xy / h.z + origin_2d * quad_size;
    let raw_local = local_from_top_left / max(quad_size, vec2<f32>(1e-5));
    let d = raw_local - vec2<f32>(0.5);
    let max_abs = max(abs(d.x), abs(d.y));
    return vec2<f32>(0.5) + d / max(max_abs * 2.0, 1.0);
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;

    // Borrow style and material by storage pointer rather than copying
    // 160B / 672B structs onto the shader stack.
    let style = &styles[instance.style_id];

    // Look up material for shadow expansion
    let material_id = (*style).material_id;
    let mat = &materials[material_id];

    // Calculate shadow expansion: the quad must grow to contain the farthest
    // outer shadow. For each outer shadow the reach is |offset| + 3σ + spread;
    // inset shadows live inside the shape and never expand the quad.
    var shadow_expand = 0.0;
    let mat_shadow_count = (*mat).shadow_count;
    if mat_shadow_count > 0u {
        let mat_shadow_offset = (*mat).shadow_offset;
        for (var i = 0u; i < mat_shadow_count; i = i + 1u) {
            let s = device_shadow(shadows[mat_shadow_offset + i], frame.scale);
            if (s.inset == 0u) {
                let reach = length(vec2<f32>(s.offset_x, s.offset_y))
                    + 3.0 * s.sigma + max(s.spread, 0.0);
                shadow_expand = max(shadow_expand, reach);
            }
        }
    }
    // An outline clone paints a band outside the shape instead of a shadow:
    // grow by its reach the same way. The extra pixel covers the width
    // quantisation (which can round up by half a device pixel) and the
    // coverage estimator's footprint across the band's outer edge.
    let flags = (*style).flags;
    let outline_only = (flags & OUTLINE_ONLY_FLAG) != 0u;
    let outline_expand = select(
        0.0,
        (*style).outline_offset + (*style).outline_width + 1.0,
        outline_only,
    );
    let expand = max(shadow_expand, outline_expand);
    let expanded_size = instance.quad_size + vec2<f32>(expand * 2.0);
    let expanded_pos = instance.quad_pos.xy - vec2<f32>(expand);

    // The pivot is a point on the quad's own rect (transform_origin is
    // normalized over quad_size, default center). The shadow expansion only
    // grows the geometry around that rect and must not move the pivot.
    let origin_2d = vec2<f32>((*style).transform_origin_x, (*style).transform_origin_y);
    let origin_world = instance.quad_pos.xy + origin_2d * instance.quad_size;
    let origin_z = (*style).transform_origin_z;
    let is_world_z = (flags & WORLD_Z_TRANSLATE_FLAG) != 0u;
    let pivot_z = select(origin_z, 0.0, is_world_z);
    let rot_matrix = quat_to_mat3(instance.rotation);

    // The anti-aliasing margin, on top of the shadow and outline growth.
    let perspective_distance = (*style).perspective_distance;
    let vanishing = vec2<f32>((*style).vanishing_x, (*style).vanishing_y);
    let plane = quad_plane(
        instance.scale.xy,
        rot_matrix,
        origin_world,
        origin_z,
        pivot_z,
        perspective_distance,
        vanishing,
    );
    let aa_offset = aa_margin_offset(
        plane,
        expanded_pos - origin_world,
        expanded_size,
        quad_corner_index(vertex.position),
    );

    // Untransformed vertex on the expanded quad, relative to the pivot
    let local_vertex = expanded_pos + vertex.position * expanded_size - origin_world + aa_offset;

    // Apply scale
    let scaled_vertex = local_vertex * instance.scale.xy;

    // Apply rotation via quaternion. Vertices start on the quad plane
    // (z = 0); a non-zero transform_origin_z lifts the rotation pivot off
    // that plane (unless WORLD_Z_TRANSLATE_FLAG indicates it is already a
    // post-rotation world Z translation).
    let rotated_3d = rot_matrix * vec3<f32>(scaled_vertex, -pivot_z);
    let rotated_vertex = rotated_3d.xy;
    // Signed height above the quad plane; positive is toward the viewer
    // (rotate_x(+θ) sends the top edge to negative z = receding, matching
    // CSS rotateX). Consumed by the perspective divide below; dropped when
    // no camera is declared (orthographic projection).
    let z_view = rotated_3d.z + origin_z;

    let world_pos = origin_world + rotated_vertex;

    // Convert to NDC; z position is used for depth ordering
    let ndc = pixel_to_ndc(world_pos - frame.viewport_offset, frame.viewport_size);
    var clip = vec4<f32>(ndc, instance.quad_pos.z, 1.0);

    // Perspective: emit the true projective w instead of dividing here, so
    // the rasterizer interpolates local_pos/uv perspective-correctly and
    // the fragment SDF math stays exact under the projection. The screen
    // point we want is V + (P - V)/w (V = vanishing point, both in NDC);
    // after the hardware divide by w that is exactly (P + V·(w-1))/w.
    // Depth is premultiplied by w so it survives the divide unchanged.
    // The world→NDC map is affine and the divide commutes with affine
    // maps, so this is valid for any render target (RTT layers included).
    if (perspective_distance > 0.0) {
        let w = max(1.0 - z_view / perspective_distance, MIN_PERSPECTIVE_W);
        let v = pixel_to_ndc(
            vanishing - frame.viewport_offset,
            frame.viewport_size,
        );
        clip = vec4<f32>(clip.xy + v * (w - 1.0), clip.z * w, w);
    }
    if (flags & BACKFACE_HIDDEN_FLAG) != 0u {
        let ax = rot_matrix[0] * instance.scale.x;
        let ay = rot_matrix[1] * instance.scale.y;
        let normal = cross(ax, ay);
        let plane_pt = vec3<f32>(origin_world, origin_z) + rot_matrix[2] * -pivot_z;
        let front = select(
            normal.z > 0.0,
            dot(normal, vec3<f32>(vanishing, perspective_distance) - plane_pt) > 0.0,
            perspective_distance > 0.0,
        );
        if !front {
            clip = vec4<f32>(0.0, 0.0, 2.0, 1.0);
        }
    }
    out.clip_position = clip;

    // Pre-transform position centered on the quad (the fragment SDF works in
    // -size/2..size/2); the expanded rect shares the quad's center, so the
    // shadow and anti-aliasing margins fall outside that range and the pivot
    // plays no part.
    out.local_pos = (vertex.position - 0.5) * expanded_size + aa_offset;
    // Pass original size for SDF shape calculation (shadow is outside this)
    out.size = instance.quad_size;
    out.color = vec4<f32>((*style).color_r, (*style).color_g, (*style).color_b, (*style).color_a);
    out.radii = vec4<f32>((*style).radius_tl, (*style).radius_tr, (*style).radius_br, (*style).radius_bl);
    out.uv = vertex.uv;
    out.material_id = material_id;
    out.texture_layer = (*style).texture_layer;

    // Extract shape rendering data from style flags
    // flags layout: bits 0-7 = shape_type, bits 16-23 = vertex_count
    out.shape_geometry = vec3<u32>(
        flags & 0xFFu,
        (*style).polygon_id,
        (flags >> 16u) & 0xFFu,
    );

    out.exposure_opacity = vec2<f32>((*style).exposure, (*style).opacity);
    let has_rounded_clip = (*style).rounded_clip_w > 0.0 && (*style).rounded_clip_h > 0.0;
    out.compositing = vec2<u32>(
        select(0xFFFFFFFFu, instance.style_id, has_rounded_clip),
        (flags >> 24u) & 0xFFu,
    );
    out.clip_rect = instance.clip_rect;

    out.outline_color = vec4<f32>((*style).outline_r, (*style).outline_g, (*style).outline_b, (*style).outline_a);
    out.outline_params = vec4<f32>(
        (*style).outline_width,
        (*style).outline_offset,
        select(0.0, 1.0, outline_only),
        0.0,
    );
    if (*mat).lighting_mode == LIGHTING_CURSOR && (frame.flags & FRAME_FLAG_CURSOR_ACTIVE) != 0u {
        let cursor_phys = vec2<f32>(frame.cursor_x, frame.cursor_y) * frame.scale;
        out.cursor_local = project_cursor_to_quad(plane, origin_2d, instance.quad_size, cursor_phys);
    } else {
        out.cursor_local = vec2<f32>(0.5);
    }

    return out;
}

// ============================================================================
// Fragment Shader Utilities
// ============================================================================

// ============================================================================
// Image fit (ImageFit::material_code)
// ============================================================================

const IMAGE_FIT_FILL: u32 = 0u;
const IMAGE_FIT_COVER: u32 = 1u;
const IMAGE_FIT_CONTAIN: u32 = 2u;
const IMAGE_FIT_SCALE_DOWN: u32 = 3u;

// Maps quad-relative UV (0..1 across the quad) to texture UV for a fit mode,
// from the quad's size and the texture's dimensions. The image is centered;
// `k` is the span of texture UV the quad covers per axis, so k < 1 crops
// (cover) and k > 1 leaves bars (contain). Scale-down is contain that never
// magnifies: its span is at least the quad's size in texels.
fn image_fit_scale(quad_size: vec2<f32>, tex_size: vec2<f32>, fit: u32) -> vec2<f32> {
    let quad = max(quad_size, vec2<f32>(1e-3));
    let tex = max(tex_size, vec2<f32>(1e-3));
    // Quad aspect relative to texture aspect: r > 1 means the quad is the
    // wider of the two.
    let r = (quad.x / quad.y) / (tex.x / tex.y);
    let aspect = vec2<f32>(r, 1.0);
    if fit == IMAGE_FIT_COVER {
        return aspect / max(r, 1.0);
    } else if fit == IMAGE_FIT_CONTAIN {
        return aspect / min(r, 1.0);
    } else if fit == IMAGE_FIT_SCALE_DOWN {
        return max(aspect / min(r, 1.0), quad / tex);
    }
    return vec2<f32>(1.0, 1.0);
}

// 1 where a fitted UV lands on the texture, 0 in the bars outside it.
fn image_fit_coverage(fit_uv: vec2<f32>) -> f32 {
    let inside = step(vec2<f32>(0.0), fit_uv) * step(fit_uv, vec2<f32>(1.0));
    return inside.x * inside.y;
}

// CSS border-radius overlap rule (mirror of math::normalize_corner_radii):
// when any edge's two adjacent radii sum past its length, all four radii
// scale by the single factor min(edge / sum). Identity for legal radii.
// The CPU lowering (Quad::to_instance, clip regions) already normalizes
// Style-derived radii; this is the backstop for QuadInstances built
// directly against the GPU API.
fn normalize_corner_radii(radii: vec4<f32>, size: vec2<f32>) -> vec4<f32> {
    let r = max(radii, vec4<f32>(0.0));
    // Adjacent sums per edge: top (tl+tr), bottom (bl+br), left (tl+bl),
    // right (tr+br), against the edge each pair shares.
    let sums = vec4<f32>(r.x + r.y, r.w + r.z, r.x + r.w, r.y + r.z);
    let edges = vec4<f32>(size.x, size.x, size.y, size.y);
    let factors = min(vec4<f32>(1.0), edges / max(sums, vec4<f32>(1e-6)));
    let factor = min(min(factors.x, factors.y), min(factors.z, factors.w));
    return r * factor;
}

// Signed distance function for a 2D box (line square caps, and the rect that
// cuts lines and polygons)
// p: point relative to box center
// b: half-size of box
fn sd_box_2d(p: vec2<f32>, b: vec2<f32>) -> f32 {
    let d = abs(p) - b;
    return length(max(d, vec2<f32>(0.0))) + min(max(d.x, d.y), 0.0);
}

// --- Gaussian-blurred coverage (box-shadow math) ---------------------------
// Mirrored in math/sdf.rs (unit-tested there against a brute-force 2-D
// convolution). WGSL has no erf builtin, so we use the A&S 7.1.26 polynomial.

// Error function, Abramowitz & Stegun 7.1.26 (max abs error ≤ 1.5e-7).
fn erf(x: f32) -> f32 {
    let s = sign(x);
    let ax = abs(x);
    let t = 1.0 / (1.0 + 0.3275911 * ax);
    // Horner form of (a1·t + a2·t² + a3·t³ + a4·t⁴ + a5·t⁵).
    let poly = ((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t
        - 0.284496736) * t + 0.254829592) * t;
    return s * (1.0 - poly * exp(-ax * ax));
}

fn erfc(x: f32) -> f32 {
    return 1.0 - erf(x);
}

// Coverage in [0,1] of a Gaussian-blurred half-plane at signed distance `d`
// (negative inside). General fallback for non-rounded-rect shapes.
fn gaussian_coverage(d: f32, sigma: f32) -> f32 {
    if (sigma <= 0.0) {
        return select(0.0, 1.0, d <= 0.0);
    }
    return 0.5 * erfc(d / (sigma * 1.4142136));
}

// 1-D Gaussian pdf at x.
fn gaussian_pdf(x: f32, sigma: f32) -> f32 {
    let g = exp(-(x * x) / (2.0 * sigma * sigma));
    return g / (2.5066283 * sigma); // sqrt(2π) ≈ 2.5066283
}

// Distance from the box's vertical centreline to one side's boundary at row
// `y` (positive down). By convexity the row's end on a given side is governed
// by exactly one feature, selected by `y` alone: the top arc above its
// side-edge tangent (C_top.y = r_top − hy), the straight side edge between
// the two tangents, the bottom arc below (C_bot.y = hy − r_bot). CSS
// normalization (r_top + r_bot ≤ 2·hy) keeps the tangents ordered, so the
// selection is total and stays exact for over-half arcs that cross the
// horizontal midline. In the edge band the extent is written hx − r + √(r²)
// rather than plainly hx so uniform radii reproduce the pre-per-corner
// closed form bit-for-bit (the math::sdf mirror pins this).
fn rounded_box_row_extent(y: f32, half_size: vec2<f32>, r_top: f32, r_bottom: f32) -> f32 {
    let top_tangent = r_top - half_size.y;
    let bottom_tangent = half_size.y - r_bottom;
    var r = select(r_bottom, r_top, y < 0.0);
    var delta = 0.0;
    if (y <= top_tangent) {
        r = r_top;
        delta = y - top_tangent;
    } else if (y >= bottom_tangent) {
        r = r_bottom;
        delta = y - bottom_tangent;
    }
    return half_size.x - r + sqrt(max(r * r - delta * delta, 0.0));
}

// Exact erf coverage of one horizontal slice of the rounded box at vertical
// offset `y`, blurred in x by `sigma` (Evan Wallace, generalized to
// per-corner radii). The slice is the interval [−left, right]; each side's
// extent comes from its own two corners, so it need not be symmetric.
fn rounded_box_shadow_x(x: f32, y: f32, sigma: f32, radii: vec4<f32>, half_size: vec2<f32>) -> f32 {
    let left = rounded_box_row_extent(y, half_size, radii.x, radii.w);
    let right = rounded_box_row_extent(y, half_size, radii.y, radii.z);
    let inv = 0.70710678 / sigma; // √0.5 / σ
    let lo = 0.5 + 0.5 * erf((x - right) * inv);
    let hi = 0.5 + 0.5 * erf((x + left) * inv);
    return hi - lo;
}

// Coverage in [0,1] of a Gaussian-blurred rounded rect with per-corner radii
// [tl, tr, br, bl] (CSS-normalized; over-half arcs allowed) at `point`
// relative to the box centre. Exact erf per row, 4-sample midpoint
// integration in y across the ±3σ band.
fn rounded_box_shadow(half_size: vec2<f32>, point: vec2<f32>, sigma: f32, radii: vec4<f32>) -> f32 {
    if (sigma <= 0.0) {
        return select(0.0, 1.0, sd_rounded_box(point, half_size, radii) <= 0.0);
    }
    let low = point.y - half_size.y;
    let high = point.y + half_size.y;
    let start = clamp(-3.0 * sigma, low, high);
    let end = clamp(3.0 * sigma, low, high);
    let step = (end - start) / 4.0;
    if (step <= 0.0) {
        return 0.0;
    }
    var value = 0.0;
    var y = start + step * 0.5;
    for (var i = 0; i < 4; i = i + 1) {
        value = value
            + rounded_box_shadow_x(point.x, point.y - y, sigma, radii, half_size)
            * gaussian_pdf(y, sigma) * step;
        y = y + step;
    }
    return value;
}

// CSS box-shadow spread applied to one corner radius (css-backgrounds-3
// shadow shape): grow (outer) or shrink (inset) by `growth`, but a radius
// smaller than a positive growth grows by the cubic-eased amount so a
// nearly-sharp corner stays nearly sharp. Shrinking collapses to the plain
// zero clamp (the cubic followed by the clamp is algebraically the clamp).
fn spread_corner_radius(r: f32, growth: f32) -> f32 {
    if (growth > 0.0 && r < growth) {
        let t = r / growth - 1.0;
        return r + growth * (1.0 + t * t * t);
    }
    return max(r + growth, 0.0);
}

fn spread_corner_radii(radii: vec4<f32>, growth: f32) -> vec4<f32> {
    return vec4<f32>(
        spread_corner_radius(radii.x, growth),
        spread_corner_radius(radii.y, growth),
        spread_corner_radius(radii.z, growth),
        spread_corner_radius(radii.w, growth)
    );
}

// Signed distance to a line segment (used for line shapes)
// p: point to test
// a: line start point
// b: line end point
// Returns distance to the line segment (positive = outside)
fn sd_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
    return length(pa - ba * h);
}

// Signed distance for a thick arc (annular sector).
// p: point relative to element center
// start_angle: start angle in radians, clockwise from top (12 o'clock)
// sweep_angle: sweep angle in radians (0 to TAU)
// inner_r: inner radius in pixels
// outer_r: outer radius in pixels
//
// Based on Inigo Quilez's arc SDF. The arc is an annular sector:
// radially between inner_r and outer_r, angularly between
// start_angle and start_angle + sweep_angle.
fn sd_arc(
    p: vec2<f32>,
    start_angle: f32,
    sweep_angle: f32,
    inner_r: f32,
    outer_r: f32,
    round_caps: bool,
) -> f32 {
    let PI = 3.14159265359;
    let TAU = 6.28318530718;

    // Handle full circle: just compute annular ring distance
    if sweep_angle >= TAU - 0.001 {
        let dist_from_center = length(p);
        let mid_r = (inner_r + outer_r) * 0.5;
        let half_thickness = (outer_r - inner_r) * 0.5;
        return abs(dist_from_center - mid_r) - half_thickness;
    }

    if sweep_angle <= 0.0001 {
        return 1e10;
    }

    // Convert from "clockwise from top" to standard math angle.
    // "Clockwise from top" means: top=0, right=PI/2, bottom=PI, left=3PI/2
    // Standard math: right=0, counter-clockwise positive
    // Conversion: math_angle = PI/2 - clockwise_from_top
    // But since we're rotating the point, we rotate by -start_angle
    // in the clockwise-from-top system.

    // Compute the mid-angle of the arc (in clockwise-from-top space)
    let mid_angle = start_angle + sweep_angle * 0.5;
    let half_sweep = sweep_angle * 0.5;

    // Rotate point so the arc is symmetric about the Y+ axis (top)
    // In our system, "clockwise from top" rotation:
    // To rotate a point by angle θ clockwise-from-top,
    // we use: x' = x*cos(θ) + y*sin(θ), y' = -x*sin(θ) + y*cos(θ)
    // But we want to rotate the point so the mid-angle aligns with "up" (negative Y)
    let ca = cos(mid_angle);
    let sa = sin(mid_angle);
    // Rotate point so arc center aligns with -Y axis (top)
    // In screen coords: x goes right, y goes down
    // "clockwise from top" angle θ: direction = (sin(θ), -cos(θ))
    // We want to rotate the coordinate system so the mid-angle direction
    // maps to (0, -1). This is a rotation by -mid_angle in screen space.
    var q = vec2<f32>(
         p.x * ca + p.y * sa,
        -p.x * sa + p.y * ca
    );
    // Now the arc's center direction is along -Y (top).
    // Mirror to work in upper half (arc is symmetric about -Y)
    q.x = abs(q.x);

    // Now q.x >= 0 and the arc spans half_sweep on each side of the -Y axis.
    // The arc endpoint direction (in rotated space) is at angle half_sweep from -Y.
    let sc = sin(half_sweep);
    let cc = cos(half_sweep);
    // Direction vector pointing to the arc endpoint (from center)
    let arc_dir = vec2<f32>(sc, -cc);

    let dist_from_center = length(q);
    let mid_r = (inner_r + outer_r) * 0.5;
    let half_thickness = (outer_r - inner_r) * 0.5;

    // Check if point is within the angular span of the arc
    // Point's angle from -Y axis: atan2(q.x, -q.y)
    // Arc spans from 0 to half_sweep from -Y axis (since we mirrored)
    // Point is within arc if its angle <= half_sweep
    // Equivalently: q projected onto perpendicular of arc_dir is on the inside

    // Angular boundary test: adapted from IQ's arc SDF.
    // For arc centered on -Y with boundary at half_sweep:
    //   outside iff cc * q.x + sc * q.y > 0
    // This is cross(arc_dir, q) mapped from IQ's +Y-centered coordinate system.
    // Verified: at q = arc_dir * R, cross_val = cc*sc*R + sc*(-cc)*R = 0 (boundary).
    let cross_val = q.x * cc + q.y * sc;

    if round_caps {
        if cross_val < 0.0 {
            return abs(dist_from_center - mid_r) - half_thickness;
        } else {
            return length(q - arc_dir * mid_r) - half_thickness;
        }
    }

    if cross_val <= 0.0 {
        // Within angular span: distance is the MAX of radial and angular constraints.
        // The arc is the intersection of the annular ring and the angular wedge;
        // cross_val is the signed distance to the angular boundary (negative = inside).
        // Without the max, the SDF jumps from negative (radial) to 0 (cap) at the
        // angular boundary, causing visible hairline artifacts at arc endpoints.
        let radial_dist = abs(dist_from_center - mid_r) - half_thickness;
        return max(radial_dist, cross_val);
    } else {
        // Outside angular span: distance to the nearest arc endpoint
        // The endpoint (in rotated, mirrored space) is at arc_dir * radius
        // for both inner and outer radii
        let p_outer = arc_dir * outer_r;
        let p_inner = arc_dir * inner_r;
        let d_outer = length(q - p_outer);
        let d_inner = length(q - p_inner);
        // Distance to the endpoint edge (a line segment from inner to outer at the cap)
        // Project onto the cap line segment
        let cap_dir = p_outer - p_inner;
        let cap_len_sq = dot(cap_dir, cap_dir);
        var d_cap = 1e10;
        if cap_len_sq > 0.001 {
            let t = clamp(dot(q - p_inner, cap_dir) / cap_len_sq, 0.0, 1.0);
            d_cap = length(q - (p_inner + cap_dir * t));
        }
        return d_cap;
    }
}

// Signed distance for a line with configurable cap style
// p: point relative to element center
// start, end: line endpoints in element-local coords
// half_width: half the line thickness
// cap_style: 0=Round, 1=Square, 2=Flat
fn sd_line(
    p: vec2<f32>,
    start: vec2<f32>,
    end: vec2<f32>,
    half_width: f32,
    cap_style: i32,
) -> f32 {
    let pa = p - start;
    let ba = end - start;
    let ba_len_sq = dot(ba, ba);

    // Handle degenerate line (start == end)
    if ba_len_sq < 0.0001 {
        return length(pa) - half_width;
    }

    let h = dot(pa, ba) / ba_len_sq;

    switch cap_style {
        case 0: { // Round caps (capsule)
            let h_clamped = clamp(h, 0.0, 1.0);
            return length(pa - ba * h_clamped) - half_width;
        }
        case 1: { // Square caps (extends by half_width)
            let line_len = sqrt(ba_len_sq);
            let extend = half_width / line_len;
            let h_clamped = clamp(h, -extend, 1.0 + extend);

            // Distance perpendicular to line
            let closest = start + ba * h_clamped;
            let perp_dist = length(p - closest);

            // Distance along line (for box shape)
            let along = (h - 0.5) * line_len;
            let half_total_len = line_len * 0.5 + half_width;

            return sd_box_2d(vec2<f32>(along, perp_dist - half_width), vec2<f32>(half_total_len, 0.0));
        }
        case 2: { // Flat caps (ends exactly at points)
            if h < 0.0 || h > 1.0 {
                return 1e10;  // Outside line, effectively invisible
            }
            return length(pa - ba * h) - half_width;
        }
        default: { // Default to round
            let h_clamped = clamp(h, 0.0, 1.0);
            return length(pa - ba * h_clamped) - half_width;
        }
    }
}

// Apply dash pattern to determine if a point is in a dash or gap
// Returns true if in dash (visible), false if in gap
fn apply_dash_pattern(
    line_pos: f32,     // Position along line in pixels
    dash: f32,         // Dash length in pixels
    gap: f32,          // Gap length in pixels
    offset: f32,       // Animation offset
) -> bool {
    // Solid line if no pattern
    if dash <= 0.0 || gap <= 0.0 {
        return true;
    }
    let pattern_length = dash + gap;
    let pos_in_pattern = fract((line_pos + offset) / pattern_length) * pattern_length;
    return pos_in_pattern < dash;
}

// General simple polygon SDF reading directly from `polygon_vertices`.
fn sd_polygon_general_buf(
    p: vec2<f32>,
    first: u32,
    n: u32,
    size: vec2<f32>,
    half_size: vec2<f32>,
) -> f32 {
    if n < 3u {
        return 1e10;
    }

    let v0 = polygon_vertices[first].xy * size - half_size;
    var d = dot(p - v0, p - v0);
    var s = 1.0;

    var vj = polygon_vertices[first + n - 1u].xy * size - half_size;
    for (var i = 0u; i < n; i++) {
        let vi = polygon_vertices[first + i].xy * size - half_size;
        let e = vj - vi;
        let w = p - vi;

        let ee = dot(e, e);
        let t = select(0.0, clamp(dot(w, e) / ee, 0.0, 1.0), ee > 1e-12);
        let b = w - e * t;
        d = min(d, dot(b, b));

        let c = vec3<bool>(
            (p.y >= vi.y),
            (p.y < vj.y),
            (e.x * w.y > e.y * w.x)
        );
        if all(c) || all(!c) {
            s = -s;
        }

        vj = vi;
    }

    return s * sqrt(d);
}

// Polygon SDF with optional per-vertex corner rounding, reading from `polygon_vertices`.
fn sd_polygon_rounded_buf(
    p: vec2<f32>,
    first: u32,
    n: u32,
    has_radii: bool,
    size: vec2<f32>,
    half_size: vec2<f32>,
) -> f32 {
    var base_dist = sd_polygon_general_buf(p, first, n, size, half_size);
    if !has_radii || n < 3u {
        return base_dist;
    }

    let scale = min(size.x, size.y);
    for (var i = 0u; i < n; i++) {
        let curr = polygon_vertices[first + i];
        let r_curr = curr.z * scale;
        if r_curr <= 0.0 {
            continue;
        }
        let prev_idx = select(i - 1u, n - 1u, i == 0u);
        let next_idx = select(i + 1u, 0u, i + 1u == n);
        let prev = polygon_vertices[first + prev_idx];
        let next = polygon_vertices[first + next_idx];
        let arc_dist = polygon_corner_arc_dist(
            p,
            prev.xy * size - half_size,
            curr.xy * size - half_size,
            next.xy * size - half_size,
            prev.z * scale,
            r_curr,
            next.z * scale,
        );
        base_dist = max(base_dist, arc_dist);
    }

    return base_dist;
}

// Open polyline SDF reading normalized centerline points from `polygon_vertices`.
fn sd_polyline_buf(
    p: vec2<f32>,
    first: u32,
    n: u32,
    half_width: f32,
    join: u32,
    miter_limit: f32,
    size: vec2<f32>,
    half_size: vec2<f32>,
) -> f32 {
    if n < 2u || half_width <= 0.0 {
        return 1e10;
    }

    var d = 1e10;
    var has_prev = false;
    var prev_t = vec2<f32>(1.0, 0.0);
    var prev_len = 0.0;
    var a = polygon_vertices[first].xy * size - half_size;

    for (var i = 0u; i + 1u < n; i++) {
        let b = polygon_vertices[first + i + 1u].xy * size - half_size;
        let ab = b - a;
        let len = length(ab);
        if len >= 1e-6 {
            let t = ab / len;
            d = min(d, sd_polyline_segment(p, a, b, half_width));
            if has_prev {
                d = min(d, sd_polyline_join(p, a, prev_t, prev_len, t, len, half_width, join, miter_limit));
            }
            prev_t = t;
            prev_len = len;
            has_prev = true;
        }
        a = b;
    }

    return d;
}

// Filled vector path SDF reading lowered line/quadratic segments from `polygon_vertices`.
fn sd_vector_path_fill_buf(
    p: vec2<f32>,
    first: u32,
    seg_count: u32,
    even_odd: bool,
    size: vec2<f32>,
    half_size: vec2<f32>,
) -> f32 {
    if seg_count == 0u {
        return 1e10;
    }

    var best_d2 = 1e20;
    var winding = 0;

    for (var i = 0u; i < seg_count; i++) {
        let base = first + i * 2u;
        let v0 = polygon_vertices[base];
        let v1 = polygon_vertices[base + 1u];
        let a = v0.xy * size - half_size;
        let b = v0.zw * size - half_size;
        let c = v1.xy * size - half_size;
        let seg_flags = u32(v1.z);

        winding = winding + quad_bezier_winding(p, a, b, c);

        let is_quad = (seg_flags & SEG_FLAG_QUAD) != 0u;
        let min_pt = select(min(a, c), min(min(a, b), c), is_quad);
        let max_pt = select(max(a, c), max(max(a, b), c), is_quad);

        if dist_sq_aabb(p, min_pt, max_pt) < best_d2 {
            let d2 = select(
                sd_segment_dist_t(p, a, c).x,
                sd_quad_bezier_dist_t(p, a, b, c).x,
                is_quad,
            );
            best_d2 = min(best_d2, d2);
        }
    }

    let inside = select(winding != 0, (winding & 1) != 0, even_odd);
    let dist = sqrt(best_d2);
    return select(dist, -dist, inside);
}

// Stroked vector path SDF reading lowered line/quadratic segments from `polygon_vertices`.
fn sd_vector_path_stroke_buf(
    p: vec2<f32>,
    first: u32,
    seg_count: u32,
    half_width: f32,
    cap: u32,
    join: u32,
    miter_limit: f32,
    dash: f32,
    gap: f32,
    offset: f32,
    size: vec2<f32>,
    half_size: vec2<f32>,
) -> f32 {
    if seg_count == 0u || half_width <= 0.0 {
        return 1e10;
    }

    let is_dashed = dash > 0.0 && gap > 0.0;
    var d = 1e10;
    var cum_len = 0.0;
    var prev_t_end = vec2<f32>(1.0, 0.0);
    var prev_len = 0.0;
    var first_t_start = vec2<f32>(1.0, 0.0);
    var first_len = 0.0;

    for (var i = 0u; i < seg_count; i++) {
        let base = first + i * 2u;
        let v0 = polygon_vertices[base];
        let v1 = polygon_vertices[base + 1u];
        let a = v0.xy * size - half_size;
        let b = v0.zw * size - half_size;
        let c = v1.xy * size - half_size;
        let seg_flags = u32(v1.z);

        let is_quad = (seg_flags & SEG_FLAG_QUAD) != 0u;
        let is_start = (seg_flags & SEG_FLAG_CONTOUR_START) != 0u;
        let is_end = (seg_flags & SEG_FLAG_CONTOUR_END) != 0u;
        let is_closed = (seg_flags & SEG_FLAG_CONTOUR_CLOSED) != 0u;

        if is_start {
            cum_len = 0.0;
        }

        let tangents = path_segment_tangents(a, b, c, is_quad);
        let t_start = tangents.xy;
        let t_end = tangents.zw;
        var seg_len = length(c - a);
        if is_quad {
            if is_dashed {
                seg_len = quad_bezier_arc_length(a, b, c, 1.0);
            } else {
                seg_len = length(b - a) + length(c - b);
            }
        }

        if is_start {
            first_t_start = t_start;
            first_len = seg_len;
        }

        let min_pt = select(min(a, c), min(min(a, b), c), is_quad);
        let max_pt = select(max(a, c), max(max(a, b), c), is_quad);
        let bound_margin = max(d, 0.0) + half_width * max(miter_limit, 1.0);
        if dist_sq_aabb(p, min_pt, max_pt) <= bound_margin * bound_margin {
            if is_dashed {
                let dt = select(
                    sd_segment_dist_t(p, a, c),
                    sd_quad_bezier_dist_t(p, a, b, c),
                    is_quad,
                );
                let r = sqrt(dt.x);
                let s_local = select(dt.y * seg_len, quad_bezier_arc_length(a, b, c, dt.y), is_quad);
                d = min(d, sd_dash_stroke(r, cum_len + s_local, half_width, dash, gap, offset, cap));
            } else {
                let flat_start = (is_start && !is_closed && cap != 0u)
                    || (!is_start && join != 1u)
                    || (is_start && is_closed && join != 1u);
                let flat_end = (is_end && !is_closed && cap != 0u)
                    || (!is_end && join != 1u)
                    || (is_end && is_closed && join != 1u);

                var d_seg = 1e10;
                if is_quad {
                    let dt = sd_quad_bezier_dist_t(p, a, b, c);
                    d_seg = sqrt(dt.x) - half_width;
                    if flat_start {
                        d_seg = apply_quad_flat_end(p, a, -t_start, half_width, d_seg, dt.y <= 1e-5, dt.y < 0.5);
                    }
                    if flat_end {
                        d_seg = apply_quad_flat_end(p, c, t_end, half_width, d_seg, dt.y >= 1.0 - 1e-5, dt.y > 0.5);
                    }
                } else {
                    d_seg = sd_line_capped(p, a, c, half_width, flat_start, flat_end);
                }
                d = min(d, d_seg);

                if cap == 1u && is_start && !is_closed {
                    d = min(d, sd_polyline_segment(p, a - t_start * half_width, a, half_width));
                }
                if cap == 1u && is_end && !is_closed {
                    d = min(d, sd_polyline_segment(p, c, c + t_end * half_width, half_width));
                }

                if !is_start && join != 1u {
                    d = min(d, sd_polyline_join(p, a, prev_t_end, prev_len, t_start, seg_len, half_width, join, miter_limit));
                }
                if is_end && is_closed && join != 1u {
                    d = min(d, sd_polyline_join(p, c, t_end, seg_len, first_t_start, first_len, half_width, join, miter_limit));
                }
            }
        }

        if is_dashed {
            cum_len = cum_len + seg_len;
        }
        prev_t_end = t_end;
        prev_len = seg_len;
    }

    return d;
}

fn sd_vector_path_buf(
    p: vec2<f32>,
    rec: PolygonRecord,
    scale: f32,
    size: vec2<f32>,
    half_size: vec2<f32>,
) -> f32 {
    let is_stroke = (rec.flags & 1u) != 0u;
    if !is_stroke {
        let even_odd = (rec.flags & 2u) != 0u;
        return sd_vector_path_fill_buf(p, rec.first_vertex, rec.vertex_count, even_odd, size, half_size);
    }
    let cap = (rec.flags >> 1u) & 3u;
    let join = (rec.flags >> 3u) & 3u;
    let half_width = rec.params0.x * scale * 0.5;
    let miter_limit = rec.params0.y;
    let dash = rec.params0.z * scale;
    let gap = rec.params0.w * scale;
    let offset = rec.scalar * scale;
    return sd_vector_path_stroke_buf(
        p,
        rec.first_vertex,
        rec.vertex_count,
        half_width,
        cap,
        join,
        miter_limit,
        dash,
        gap,
        offset,
        size,
        half_size,
    );
}

// ============================================================================
// Shape SDF Dispatch
// ============================================================================

// Calculate SDF for any shape type.
//
// A line's stroke and caps, and a polygon's or polyline's points, can reach
// past the quad. The quad's rect bounds what the element draws, as an SVG
// viewport clips what overflows it, so those are cut by the rect here: the cut
// is an edge like any other, anti-aliased where it lands, and nothing past it
// is drawn.
fn calculate_shape_sdf(
    p: vec2<f32>,
    half_size: vec2<f32>,
    rect_radii: vec4<f32>,
    shape_type: u32,
    polygon_id: u32,
    _vertex_count: u32,
    corner_smoothing: f32,
) -> f32 {
    let size = half_size * 2.0;

    switch shape_type {
        case 0u: { // RoundedRect - use smooth version if corner_smoothing > 0
            return sd_rounded_box_smooth(p, half_size, rect_radii, corner_smoothing);
        }
        case 1u: { // Ellipse (optimized)
            return sd_ellipse(p, half_size);
        }
        case 3u: { // Line
            let rec = polygons[polygon_id];
            let start = rec.params0.xy * size - half_size;
            let end = rec.params0.zw * size - half_size;
            let cap_style = i32(rec.params1.x);
            let half_width = rec.scalar * 0.5;

            var d = sd_line(p, start, end, half_width, cap_style);

            // Apply dash pattern if present
            let dash = rec.params1.y;
            let gap = rec.params1.z;
            if dash > 0.0 && gap > 0.0 {
                let ba = end - start;
                let pa = p - start;
                let h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
                let line_pos = h * length(ba);
                let offset = rec.params1.w;

                if !apply_dash_pattern(line_pos, dash, gap, offset) {
                    d = 1e10;  // In gap, make invisible
                }
            }

            return max(d, sd_box_2d(p, half_size));
        }
        case 2u: { // Polygon
            let rec = polygons[polygon_id];
            let d = sd_polygon_rounded_buf(
                p,
                rec.first_vertex,
                rec.vertex_count,
                (rec.flags & 1u) != 0u,
                size,
                half_size,
            );
            return max(d, sd_box_2d(p, half_size));
        }
        case 4u: { // Arc
            let rec = polygons[polygon_id];
            let start_angle = rec.params0.x;
            let sweep_angle = rec.params0.y;
            let inner_frac = rec.params0.z;
            let outer_frac = rec.params0.w;
            let round_caps = rec.params1.x > 0.5;
            let half_min = min(half_size.x, half_size.y);
            let inner_r = inner_frac * half_min;
            let outer_r = outer_frac * half_min;
            return sd_arc(p, start_angle, sweep_angle, inner_r, outer_r, round_caps);
        }
        case 5u: { // Polyline
            let rec = polygons[polygon_id];
            let half_width = rec.params0.x * frame.scale * 0.5;
            let d = sd_polyline_buf(
                p,
                rec.first_vertex,
                rec.vertex_count,
                half_width,
                rec.flags,
                rec.params0.y,
                size,
                half_size,
            );
            return max(d, sd_box_2d(p, half_size));
        }
        case 6u: { // Vector Path
            let rec = polygons[polygon_id];
            let d = sd_vector_path_buf(p, rec, frame.scale, size, half_size);
            return max(d, sd_box_2d(p, half_size));
        }
        default: {
            return sd_rounded_box_smooth(p, half_size, rect_radii, corner_smoothing);
        }
    }
}

// ============================================================================
// Shape Coverage
// ============================================================================

// Everything `shape_coverage` needs to ask what fraction of one pixel a shape
// covers at a fragment: the shape itself, where the fragment sits in the shape's
// space, and how far one device pixel spans there.
//
// `px_dx`/`px_dy` must be derived from derivatives *and consumed* in uniform
// control flow. A derivative whose only reader sits past an early return is
// evaluated by the backend at that reader, in a 2x2 quad whose returned lanes
// are dead — which is why `shade_quad` builds this before its interior elision.
struct ShapeProbe {
    // Fragment position in the space the SDF is evaluated in.
    p: vec2<f32>,
    half_size: vec2<f32>,
    radii: vec4<f32>,
    // Local-space span of one device pixel along the screen x and y axes.
    px_dx: vec2<f32>,
    px_dy: vec2<f32>,
    // The SDF at `p`, and the isotropic (L2) distance step per device pixel.
    dist: f32,
    px: f32,
    shape_type: u32,
    polygon_id: u32,
    vertex_count: u32,
    corner_smoothing: f32,
}

// The shortest and longest distances one device pixel spans in the shape's
// space, given the space's derivatives along the screen axes: the singular values
// of the screen-to-shape map. Both are 1 for an untransformed quad and 1/s for
// one scaled by s; foreshortening stretches the longest alone.
fn pixel_spans(px_dx: vec2<f32>, px_dy: vec2<f32>) -> vec2<f32> {
    let det = abs(determinant(mat2x2<f32>(px_dx, px_dy)));
    let sum = dot(px_dx, px_dx) + dot(px_dy, px_dy);
    // The longest comes from the two without cancellation, and the shortest is
    // the determinant over it.
    let longest = sqrt(0.5 * (sum + sqrt(max(sum * sum - 4.0 * det * det, 0.0))));
    return vec2<f32>(det / longest, longest);
}

// The isotropic (L2) distance step per device pixel, which every coverage
// estimate divides by. It is the SDF's gradient differenced across the 2x2 quad,
// right only where the SDF is planar there. Across a sharp corner, both sides of
// a thin shape or the end of a sweep, the differences add parts of two gradients
// and overstate the step: a pixel-aligned 1x1 quad read 0.87 covered, and a shape
// touching an edge of its quad reached into the pixel past it. Across a medial
// axis or convex corner they cancel, and a step below `spans.x` makes the edge
// vary by 2x2 block parity when an offscreen layer starts on an odd device pixel.
// For any unit-gradient Euclidean SDF, the true step lies in [spans.x, spans.y],
// so clamping to [spans.x, spans.y] makes isotropic transforms exact and
// block-parity independent while preserving direction-dependent AA under
// anisotropic or perspective transforms.
fn coverage_footprint(dist_dx: f32, dist_dy: f32, px_dx: vec2<f32>, px_dy: vec2<f32>) -> f32 {
    let spans = pixel_spans(px_dx, px_dy);
    return clamp(length(vec2<f32>(dist_dx, dist_dy)), spans.x, spans.y);
}

// Fraction of this pixel covered by the shape shrunk inward by `inset` — the
// silhouette at `inset = 0`, the fill inside a stroke at `inset = border_width`.
// The estimator itself lives in the prelude; this walks the cells with the
// shape SDF, in the shape's own space rather than device pixels.
fn shape_coverage(probe: ShapeProbe, inset: f32) -> f32 {
    let edge = probe.dist + inset;
    if !coverage_needs_grid(edge, probe.px) {
        return coverage_single(edge, probe.px);
    }

    // Along straight segments of an axis-aligned rounded/sharp rect (outside
    // corner arcs and vertices by the grid footprint), the distance field is
    // strictly linear so single-sample coverage is exact.
    if probe.shape_type == SHAPE_ROUNDED_RECT
        && probe.corner_smoothing <= 0.0
        && probe.px_dx.y == 0.0
        && probe.px_dy.x == 0.0
    {
        let max_r = max(max(probe.radii.x, probe.radii.y), max(probe.radii.z, probe.radii.w));
        let corner_guard = max_r + 2.0 * probe.px;
        if abs(probe.p.x) < probe.half_size.x - corner_guard
            || abs(probe.p.y) < probe.half_size.y - corner_guard
        {
            return coverage_single(edge, probe.px);
        }
    }

    var covered = 0.0;
    for (var i = 0; i < COVERAGE_CELL_COUNT; i = i + 1) {
        let off = coverage_cell_offset(i);
        let sp = probe.p + off.x * probe.px_dx + off.y * probe.px_dy;
        let d = calculate_shape_sdf(
            sp, probe.half_size, probe.radii, probe.shape_type,
            probe.polygon_id, probe.vertex_count, probe.corner_smoothing
        );
        covered = covered + coverage_cell_area(d + inset, probe.px);
    }
    return covered / f32(COVERAGE_CELL_COUNT);
}

// Signed distance to one unbounded rounded-corner region with possibly
// elliptical inner radii (rx, ry), following CSS Backgrounds & Borders §5.3:
// if either inner radius is zero, the inner corner is sharp.
fn sd_elliptical_corner(
    p_inner: vec2<f32>,
    inner_half: vec2<f32>,
    corner_sign: vec2<f32>,
    rx: f32,
    ry: f32,
) -> f32 {
    let e = corner_sign * p_inner - inner_half;
    if rx <= 0.0 || ry <= 0.0 {
        return min(max(e.x, e.y), 0.0) + length(max(e, vec2<f32>(0.0)));
    }
    let q = e + vec2<f32>(rx, ry);
    if q.x <= 0.0 || q.y <= 0.0 {
        return max(e.x, e.y);
    }
    if abs(rx - ry) < 1e-4 {
        return length(q) - rx;
    }
    // Gradient-normalized implicit ellipse SDF: exact zero level set and unit
    // gradient on the boundary; clamping against max(e.x, e.y) removes
    // deep-interior underestimate near the ellipse center.
    let inv_r = vec2<f32>(1.0 / rx, 1.0 / ry);
    let qr = q * inv_r;
    let k0 = length(qr);
    let k1 = length(qr * inv_r);
    let d_ell = select(-min(rx, ry), k0 * (k0 - 1.0) / k1, k1 > 1e-6);
    return max(max(e.x, e.y), d_ell);
}

// Signed distance to the inner padding box inside per-edge border widths
// `bw = [top, right, bottom, left]` on a rounded rectangle.
fn sd_inner_border_box(
    p: vec2<f32>,
    half_size: vec2<f32>,
    radii: vec4<f32>,
    bw: vec4<f32>,
    corner_smoothing: f32,
) -> f32 {
    let inner_center = vec2<f32>((bw.w - bw.y) * 0.5, (bw.x - bw.z) * 0.5);
    let inner_half = vec2<f32>(
        half_size.x - (bw.w + bw.y) * 0.5,
        half_size.y - (bw.x + bw.z) * 0.5,
    );
    let p_in = p - inner_center;

    let rx_tl = max(radii.x - bw.w, 0.0);
    let ry_tl = max(radii.x - bw.x, 0.0);
    let rx_tr = max(radii.y - bw.y, 0.0);
    let ry_tr = max(radii.y - bw.x, 0.0);
    let rx_br = max(radii.z - bw.y, 0.0);
    let ry_br = max(radii.z - bw.z, 0.0);
    let rx_bl = max(radii.w - bw.w, 0.0);
    let ry_bl = max(radii.w - bw.z, 0.0);

    let max_in_r = max(max(rx_tl, rx_tr), max(rx_br, rx_bl));
    if corner_smoothing > 0.001
        && max_in_r <= min(inner_half.x, inner_half.y)
        && abs(rx_tl - ry_tl) < 1e-4
        && abs(rx_tr - ry_tr) < 1e-4
        && abs(rx_br - ry_br) < 1e-4
        && abs(rx_bl - ry_bl) < 1e-4
    {
        return sd_rounded_box_smooth(
            p_in,
            inner_half,
            vec4<f32>(rx_tl, rx_tr, rx_br, rx_bl),
            corner_smoothing,
        );
    }

    let d_tl = sd_elliptical_corner(p_in, inner_half, vec2<f32>(-1.0, -1.0), rx_tl, ry_tl);
    let d_tr = sd_elliptical_corner(p_in, inner_half, vec2<f32>(1.0, -1.0), rx_tr, ry_tr);
    let d_br = sd_elliptical_corner(p_in, inner_half, vec2<f32>(1.0, 1.0), rx_br, ry_br);
    let d_bl = sd_elliptical_corner(p_in, inner_half, vec2<f32>(-1.0, 1.0), rx_bl, ry_bl);
    return max(max(d_tl, d_tr), max(d_br, d_bl));
}

// Fraction of this pixel covered by the padding box inside per-edge borders.
fn inner_border_coverage(probe: ShapeProbe, bw: vec4<f32>, inner_px: f32) -> f32 {
    if (bw.w + bw.y) >= 2.0 * probe.half_size.x || (bw.x + bw.z) >= 2.0 * probe.half_size.y {
        return 0.0;
    }
    let d0 = sd_inner_border_box(
        probe.p, probe.half_size, probe.radii, bw, probe.corner_smoothing
    );
    if !coverage_needs_grid(d0, inner_px) {
        return coverage_single(d0, inner_px);
    }
    var covered = 0.0;
    for (var i = 0; i < COVERAGE_CELL_COUNT; i = i + 1) {
        let off = coverage_cell_offset(i);
        let sp = probe.p + off.x * probe.px_dx + off.y * probe.px_dy;
        let d = sd_inner_border_box(
            sp, probe.half_size, probe.radii, bw, probe.corner_smoothing
        );
        covered = covered + coverage_cell_area(d, inner_px);
    }
    return covered / f32(COVERAGE_CELL_COUNT);
}

// Edge colour at `p` inside a per-edge border annulus (CSS Backgrounds &
// Borders §5.5): adjacent edges join along the line from the outer corner to
// the inner padding-box corner, antialiased over `px`.
fn per_edge_border_color(
    p: vec2<f32>,
    half_size: vec2<f32>,
    bw: vec4<f32>,
    ct: vec4<f32>,
    cr: vec4<f32>,
    cb: vec4<f32>,
    cl: vec4<f32>,
    px: f32,
) -> vec4<f32> {
    let d_t = p.y + half_size.y;
    let d_r = half_size.x - p.x;
    let d_b = half_size.y - p.y;
    let d_l = p.x + half_size.x;

    var w_v: f32 = 0.0;
    var d_v: f32 = 0.0;
    var c_v: vec4<f32> = vec4<f32>(0.0);
    if bw.x > 0.0 && bw.z > 0.0 {
        let seam_y = (d_t * bw.z - d_b * bw.x) / (bw.x + bw.z);
        let mix_b = clamp(0.5 + seam_y / px, 0.0, 1.0);
        let ct_pm = vec4<f32>(ct.rgb * ct.a, ct.a);
        let cb_pm = vec4<f32>(cb.rgb * cb.a, cb.a);
        let mv = mix(ct_pm, cb_pm, mix_b);
        c_v = vec4<f32>(mv.rgb / max(mv.a, 1e-6), mv.a);
        if seam_y <= 0.0 {
            w_v = bw.x;
            d_v = d_t;
        } else {
            w_v = bw.z;
            d_v = d_b;
        }
    } else if bw.x > 0.0 {
        w_v = bw.x;
        d_v = d_t;
        c_v = ct;
    } else if bw.z > 0.0 {
        w_v = bw.z;
        d_v = d_b;
        c_v = cb;
    }

    var w_h: f32 = 0.0;
    var d_h: f32 = 0.0;
    var c_h: vec4<f32> = vec4<f32>(0.0);
    if bw.w > 0.0 && bw.y > 0.0 {
        let seam_x = (d_l * bw.y - d_r * bw.w) / (bw.w + bw.y);
        let mix_r = clamp(0.5 + seam_x / px, 0.0, 1.0);
        let cl_pm = vec4<f32>(cl.rgb * cl.a, cl.a);
        let cr_pm = vec4<f32>(cr.rgb * cr.a, cr.a);
        let mh = mix(cl_pm, cr_pm, mix_r);
        c_h = vec4<f32>(mh.rgb / max(mh.a, 1e-6), mh.a);
        if seam_x <= 0.0 {
            w_h = bw.w;
            d_h = d_l;
        } else {
            w_h = bw.y;
            d_h = d_r;
        }
    } else if bw.w > 0.0 {
        w_h = bw.w;
        d_h = d_l;
        c_h = cl;
    } else if bw.y > 0.0 {
        w_h = bw.y;
        d_h = d_r;
        c_h = cr;
    }

    if w_v <= 0.0 {
        return c_h;
    }
    if w_h <= 0.0 {
        return c_v;
    }

    let miter_dist = (w_h * d_v - w_v * d_h) / length(vec2<f32>(w_h, w_v));
    let mix_h = clamp(0.5 + miter_dist / px, 0.0, 1.0);
    let cv_pm = vec4<f32>(c_v.rgb * c_v.a, c_v.a);
    let ch_pm = vec4<f32>(c_h.rgb * c_h.a, c_h.a);
    let mixed = mix(cv_pm, ch_pm, mix_h);
    return vec4<f32>(mixed.rgb / max(mixed.a, 1e-6), mixed.a);
}

// ============================================================================
// Gradient Utilities
// ============================================================================

// Compute linear gradient interpolation factor using the CSS gradient line
// measured in physical pixels: passes through the box center at t = 0.5 and
// spans from the starting corner (t = 0) to the opposite corner (t = 1).
fn compute_gradient_t(local_pos: vec2<f32>, size: vec2<f32>, angle: f32) -> f32 {
    return clamp(gradient_compute_linear_t(local_pos, size, angle), 0.0, 1.0);
}

// Compute t in [0, 1) for a conic gradient measured in physical pixels.
// Rotating `delta` into the start ray's frame keeps the 0/1 cut at perp == 0
// without subtraction cancellation; exact ties on the ray resolve to t = 0 so
// barycentric 1-ULP noise cannot flip diagonal seam pixels back and forth.
fn gradient_compute_conic_t(
    local_pos: vec2<f32>,
    size: vec2<f32>,
    center: vec2<f32>,
    start_angle: f32,
) -> f32 {
    let delta = local_pos - (center - vec2<f32>(0.5)) * size;
    let dir = vec2<f32>(cos(start_angle), sin(start_angle));
    let along = dot(delta, dir);
    let raw_perp = delta.y * dir.x - delta.x * dir.y;
    let perp = select(raw_perp, 0.0, along > 0.0 && abs(raw_perp) < 1e-4);
    let angle = atan2(perp, along);
    return select(angle / TAU, angle / TAU + 1.0, angle < 0.0);
}

fn compute_conic_gradient_t(local_pos: vec2<f32>, size: vec2<f32>, start_angle: f32) -> f32 {
    // Simple conic sweeps clockwise from 12 o'clock (-y) at angle 0, matching
    // Style::promoted_simple_gradient and Shape::arc.
    return gradient_compute_conic_t(
        local_pos,
        size,
        vec2<f32>(0.5, 0.5),
        start_angle - 1.57079632679,
    );
}

// Blend source over destination (standard Porter-Duff)
fn blend_over(dst: vec4<f32>, src: vec4<f32>) -> vec4<f32> {
    let out_a = src.a + dst.a * (1.0 - src.a);
    if out_a < 0.001 {
        return vec4<f32>(0.0);
    }
    let out_rgb = (src.rgb * src.a + dst.rgb * dst.a * (1.0 - src.a)) / out_a;
    return vec4<f32>(out_rgb, out_a);
}

// ============================================================================
// Advanced Gradient Functions
// ============================================================================

// Oklab color space conversion for perceptually uniform gradients
// Reference: https://bottosson.github.io/posts/oklab/

fn linear_srgb_to_oklab(c: vec3<f32>) -> vec3<f32> {
    let l = 0.4122214708 * c.r + 0.5363325363 * c.g + 0.0514459929 * c.b;
    let m = 0.2119034982 * c.r + 0.6806995451 * c.g + 0.1073969566 * c.b;
    let s = 0.0883024619 * c.r + 0.2817188376 * c.g + 0.6299787005 * c.b;

    let l_ = pow(max(l, 0.0), 1.0 / 3.0);
    let m_ = pow(max(m, 0.0), 1.0 / 3.0);
    let s_ = pow(max(s, 0.0), 1.0 / 3.0);

    return vec3<f32>(
        0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
        1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
        0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_
    );
}

fn oklab_to_linear_srgb(c: vec3<f32>) -> vec3<f32> {
    let l_ = c.x + 0.3963377774 * c.y + 0.2158037573 * c.z;
    let m_ = c.x - 0.1055613458 * c.y - 0.0638541728 * c.z;
    let s_ = c.x - 0.0894841775 * c.y - 1.2914855480 * c.z;

    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;

    return vec3<f32>(
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s
    );
}

// CSS gradient line in physical pixels: direction (cos, sin) through the box
// center (t = 0.5) with length |W*cos| + |H*sin| so opposite corners sit at
// t = 0 and t = 1 at every angle.
fn gradient_compute_linear_t(local_pos: vec2<f32>, size: vec2<f32>, angle: f32) -> f32 {
    let direction = vec2<f32>(cos(angle), sin(angle));
    let line_len = max(abs(size.x * direction.x) + abs(size.y * direction.y), 0.0001);
    return dot(local_pos, direction) / line_len + 0.5;
}

// Compute t for radial gradient from center and focal point.
// In normalized circle space (p = (uv - center) / radius, f = (focal - center) / radius),
// circles C(t) have center (1 - t) * f and radius t (t = 0 at focal, t = 1 on unit circle).
// Clamping ||f|| <= 0.999 matches SVG 1.1 / Skia so `a = 1 - ||f||^2 > 0` never degenerates.
fn gradient_compute_radial_t(
    local_uv: vec2<f32>,
    center: vec2<f32>,
    radius: vec2<f32>,
    focal: vec2<f32>,
) -> f32 {
    let normalized_uv = local_uv + vec2<f32>(0.5);
    let safe_radius = max(radius, vec2<f32>(0.001));
    let p = (normalized_uv - center) / safe_radius;
    var f = (focal - center) / safe_radius;
    let f_len_sq = dot(f, f);
    if f_len_sq < 1e-10 {
        return length(p);
    }
    if f_len_sq > 0.998001 {
        f = f * (0.999 * inverseSqrt(f_len_sq));
    }
    let a = 1.0 - dot(f, f);
    let d = p - f;
    let df = dot(d, f);
    let disc = max(df * df + a * dot(d, d), 0.0);
    return (df + sqrt(disc)) / a;
}

// Apply tile mode to t value
fn gradient_apply_tile_mode(t: f32, mode: u32) -> f32 {
    if mode == TILE_CLAMP {
        return clamp(t, 0.0, 1.0);
    } else if mode == TILE_REPEAT {
        return fract(t);
    } else { // TILE_MIRROR
        // SVG `reflect`: forward over even periods, backward over odd ones, a
        // triangle wave of period 2 that is symmetric about 0 for negative t.
        return abs(t - 2.0 * round(t * 0.5));
    }
}

// Sample gradient at t value with all options
fn gradient_sample(grad: GradientRecord, raw_t: f32) -> vec4<f32> {
    let stop_count = grad.stop_count;
    let first = grad.first_stop;

    if stop_count == 0u {
        return vec4<f32>(0.0);
    }

    if stop_count == 1u {
        return gradient_stops[first].color;
    }

    // For REPEAT/MIRROR: scale t based on stop range so the pattern tiles correctly.
    // This matches CSS repeating-linear-gradient behavior where the pattern defined
    // by stops repeats to fill the space.
    var t = raw_t;
    if grad.tile_mode != TILE_CLAMP {
        // Find the last stop position (the pattern length)
        let last_stop = gradient_stops[first + stop_count - 1u].position;
        if last_stop > 0.001 && last_stop < 0.999 {
            // Scale t so pattern_length becomes 1.0, apply tile mode, scale back
            let scaled_t = raw_t / last_stop;
            let tiled_t = gradient_apply_tile_mode(scaled_t, grad.tile_mode);
            t = tiled_t * last_stop;
        } else {
            t = gradient_apply_tile_mode(raw_t, grad.tile_mode);
        }
    }

    var lower_idx = 0u;
    var upper_idx = 1u;

    for (var i = 0u; i < stop_count - 1u; i = i + 1u) {
        if t >= gradient_stops[first + i].position {
            lower_idx = i;
            upper_idx = i + 1u;
        }
    }

    let lower = gradient_stops[first + lower_idx];
    let upper = gradient_stops[first + upper_idx];
    let lower_color = lower.color;
    let upper_color = upper.color;

    var local_t = 0.0;
    let range = upper.position - lower.position;
    if range > 0.0001 {
        local_t = clamp((t - lower.position) / range, 0.0, 1.0);
    }

    local_t = pow(local_t, upper.easing);

    // Alpha always mixes linearly — it is coverage, never gamma-encoded.
    var result: vec4<f32>;

    if grad.color_space == COLORSPACE_OKLAB {
        let lower_lab = linear_srgb_to_oklab(lower_color.rgb);
        let upper_lab = linear_srgb_to_oklab(upper_color.rgb);
        let mixed_lab = mix(lower_lab, upper_lab, local_t);
        let rgb = oklab_to_linear_srgb(mixed_lab);
        let alpha = mix(lower_color.a, upper_color.a, local_t);
        // Leave unclamped so wide-gamut Display P3 and HDR targets preserve
        // out-of-sRGB Oklab stops; 8-bit UNORM/sRGB targets clamp on store.
        result = vec4<f32>(rgb, alpha);
    } else if grad.color_space == COLORSPACE_SRGB {
        // Gamma-encoded interpolation (browser-default CSS gradients)
        let lower_enc = linear_to_srgb(max(lower_color.rgb, vec3<f32>(0.0)));
        let upper_enc = linear_to_srgb(max(upper_color.rgb, vec3<f32>(0.0)));
        let mixed_enc = mix(lower_enc, upper_enc, local_t);
        let alpha = mix(lower_color.a, upper_color.a, local_t);
        result = vec4<f32>(srgb_to_linear(mixed_enc), alpha);
    } else {
        result = mix(lower_color, upper_color, local_t);
    }

    return result;
}

// Evaluate gradient at a point
fn gradient_evaluate(grad: GradientRecord, local_pos: vec2<f32>, size: vec2<f32>) -> vec4<f32> {
    if grad.stop_count == 0u {
        return vec4<f32>(0.0);
    }

    let local_uv = local_pos / size;

    var t: f32;

    if grad.gradient_type == GRADIENT_LINEAR {
        let angle = grad.params0.x;
        let period_px = grad.params0.y;
        if period_px > 0.0 {
            // Pixel-period tiling: the stops span `period_px` logical px
            // along the gradient line measured from its starting corner
            // (-line_len/2), so the pattern keeps its size on any box and
            // starts at 0 for every angle (including 180°/270°).
            let dir = vec2<f32>(cos(angle), sin(angle));
            let line_len = abs(size.x * dir.x) + abs(size.y * dir.y);
            let t_px = dot(local_pos, dir) + line_len * 0.5;
            let phase_px = grad.params0.z;
            t = (t_px - phase_px * frame.scale) / (period_px * frame.scale);
        } else {
            t = gradient_compute_linear_t(local_pos, size, angle);
        }
    } else if grad.gradient_type == GRADIENT_RADIAL {
        let center = grad.params0.xy;
        let radius = grad.params0.zw;
        let focal = grad.params1.xy;
        let period_px = grad.params1.z;
        if period_px > 0.0 {
            let phase_px = grad.params1.w;
            let focal_offset = focal - center;
            var dist_px: f32;
            if dot(focal_offset, focal_offset) < 1e-10 {
                // Centered radial period: true isotropic physical-pixel circles
                // regardless of the box's aspect ratio.
                let center_pos = (center - vec2<f32>(0.5)) * size;
                dist_px = length(local_pos - center_pos);
            } else {
                let t_norm = gradient_compute_radial_t(local_uv, center, radius, focal);
                let ref_r_px = 0.5 * (radius.x * size.x + radius.y * size.y);
                dist_px = t_norm * ref_r_px;
            }
            t = (dist_px - phase_px * frame.scale) / (period_px * frame.scale);
        } else {
            t = gradient_compute_radial_t(local_uv, center, radius, focal);
        }
    } else { // GRADIENT_CONIC
        let center = grad.params0.xy;
        let start_angle = grad.params0.z;
        let base_t = gradient_compute_conic_t(local_pos, size, center, start_angle);
        let period_px = grad.params1.z;
        if period_px > 0.0 {
            let phase_px = grad.params1.w;
            // Arc length along the inscribed circle (r = min(w, h) / 2) keeps
            // contours straight rays from center at a DPI-invariant rim width.
            let rim_circumference_px = 3.14159265359 * min(size.x, size.y);
            t = (base_t * rim_circumference_px - phase_px * frame.scale) / (period_px * frame.scale);
        } else {
            t = base_t;
        }
    }

    return gradient_sample(grad, t);
}

// ============================================================================
// Optical Material Effects
// ============================================================================

// Lighting mode constants (matches Rust LightingMode enum)
const LIGHTING_STATIC: u32 = 0u;
const LIGHTING_CURSOR: u32 = 1u;
const LIGHTING_ANIMATED: u32 = 2u;

// Calculate surface normal from SDF gradient
// Uses central differences to approximate the gradient at the sample point
// Fresnel-Schlick approximation for rim lighting
fn fresnel_schlick(cos_theta: f32, f0: f32) -> f32 {
    return f0 + (1.0 - f0) * pow(1.0 - cos_theta, 5.0);
}

// Calculate specular highlight: positional Gaussian + Fresnel rim.
//
// The highlight is a soft Gaussian centered on the light position.
// Fresnel-Schlick adds edge brightening using SDF distance for edge
// proximity and position-based direction for light alignment — both are
// continuous everywhere, avoiding the Voronoi-boundary artifacts that
// SDF gradient direction produces on rectangles.
fn calculate_specular(
    light_pos: vec2<f32>,
    frag_pos: vec2<f32>,
    size: vec2<f32>,
    sdf_dist: f32,
    intensity: f32,
    power: f32,
    fresnel_weight_override: f32
) -> f32 {
    // Normalize fragment position to [0, 1]
    let norm_pos = (frag_pos / size) + vec2<f32>(0.5);

    // Soft Gaussian highlight centered on light position
    let to_light = light_pos - norm_pos;
    let dist_sq = dot(to_light, to_light);
    let sigma = 0.4 / sqrt(max(power, 1.0));
    let highlight = exp(-dist_sq / (2.0 * sigma * sigma));

    // Fresnel: edges of the shape reflect more light (glass-like).
    // Use the SDF distance for true edge proximity: dist=0 at edge,
    // negative in interior. Multiply by edge_proximity so the f0 base
    // reflectance (0.04) doesn't bleed into the flat interior — on a 2D
    // surface, only glancing-angle edges should reflect, not the normal-
    // incidence interior. Without this, the ~1% interior contribution
    // causes visible 8-bit quantization banding along directional_weight
    // iso-lines.
    let edge_band = min(size.x, size.y) * 0.15;
    let edge_proximity = 1.0 - smoothstep(0.0, edge_band, abs(sdf_dist));
    let cos_theta = clamp(1.0 - edge_proximity, 0.0, 1.0);
    let fresnel = fresnel_schlick(cos_theta, 0.04) * edge_proximity;

    // Directional Fresnel: weight rim brightness by alignment with light.
    // Use position-based direction (smooth) instead of SDF gradient (faceted).
    // Same approach as inset's wall_dir — no Voronoi boundary artifacts.
    // Blend smoothly to a symmetric rim when the light sits near the center so
    // normalizing a zero offset never produces NaN or snaps as the cursor crosses it.
    let wall_dir = normalize(frag_pos + vec2<f32>(0.0001, 0.0001));
    let light_offset = light_pos - vec2<f32>(0.5);
    let light_dist = length(light_offset);
    let light_dir = light_offset / max(light_dist, 1e-5);
    let dir_strength = smoothstep(0.0, 0.05, light_dist);
    let directional_weight = mix(0.5, dot(wall_dir, light_dir) * 0.5 + 0.5, dir_strength);
    let weighted_fresnel = fresnel * mix(0.3, 1.0, directional_weight);

    // When fresnel_weight_override > 0, use it; otherwise default 0.3
    let f_weight = select(0.3, fresnel_weight_override, fresnel_weight_override > 0.0);
    let h_weight = 1.0 - f_weight;
    return (highlight * h_weight + weighted_fresnel * f_weight) * intensity;
}

// Get effective light position based on lighting mode
fn get_effective_light_position(
    base_light_pos: vec2<f32>,
    lighting_mode: u32,
    lighting_strength: f32,
    cursor_local: vec2<f32>,
) -> vec2<f32> {
    if lighting_mode == LIGHTING_STATIC {
        return base_light_pos;
    } else if lighting_mode == LIGHTING_CURSOR {
        if (frame.flags & FRAME_FLAG_CURSOR_ACTIVE) != 0u {
            return mix(base_light_pos, cursor_local, lighting_strength);
        }
        return base_light_pos;
    } else {
        // Animated mode: subtle circular motion
        let t = frame.time * 0.5;
        let offset = vec2<f32>(cos(t), sin(t)) * 0.1 * lighting_strength;
        return base_light_pos + offset;
    }
}

// Calculate the directional bevel: edge shading + inner glow for glass-like depth.
// (This is the light-driven fake-3D rim — NOT a CSS inset box-shadow.)
//
// Models the inner edge bevel of a glass pane:
// - Shadow-facing edges get a dark band (shadow_color)
// - Light-facing edges get a white inner glow
// - The effect is confined to a narrow band near the edge (the bevel),
//   NOT spread across the flat interior surface
//
// `wall_dir` is the direction from shape center to this fragment (normalized).
// Using position (not SDF gradient) gives smooth angular variation — the SDF
// gradient is piecewise-constant on rectangles and produces hard facets.
fn calculate_bevel(
    dist: f32,
    spread: f32,
    intensity: f32,
    shadow_color: vec4<f32>,
    wall_dir: vec2<f32>,
    light_dir: vec2<f32>
) -> vec4<f32> {
    // dist is negative inside the shape, 0 at boundary
    // depth = how far inside the edge this fragment is
    let depth = max(-dist, 0.0);

    // Narrow band near the edge: ramp in over the first third,
    // then fade out toward center. This confines the effect to
    // the edge bevel — the flat interior gets no shadow/glow.
    let peak = spread * 0.35;
    let edge_factor = smoothstep(0.0, peak, depth) * (1.0 - smoothstep(peak, spread, depth));

    // How much this wall faces toward / away from the light
    let ndotl = dot(wall_dir, light_dir);

    // Shadow side: edges facing away from light (ndotl < 0)
    let shadow_strength = max(-ndotl, 0.0);
    let shadow_alpha = edge_factor * shadow_strength * intensity * shadow_color.a;
    let shadow = vec4<f32>(shadow_color.rgb, shadow_alpha);

    // Glow side: edges facing toward light (ndotl > 0)
    // Tighter falloff (pow 2.0) and subtler (0.5x) to keep highlights crisp
    let glow_strength = pow(max(ndotl, 0.0), 2.0) * 0.5;
    let glow_alpha = edge_factor * glow_strength * intensity;
    let glow = vec4<f32>(1.0, 1.0, 1.0, glow_alpha);

    return blend_over(shadow, glow);
}

// Surface effect mode constants
const SURFACE_EFFECT_STATIC: u32 = 0u;
const SURFACE_EFFECT_SHIMMER: u32 = 1u;
const SURFACE_EFFECT_PULSE: u32 = 2u;
const SURFACE_EFFECT_RIPPLE: u32 = 3u;

// Compute a single interaction ripple's contribution at the given UV.
// ripple_data: [origin_x, origin_y, progress, opacity]
// Returns the ripple alpha at this pixel (0.0–1.0).
fn compute_ripple(uv: vec2<f32>, ripple_data: vec4<f32>) -> f32 {
    let origin = vec2<f32>(ripple_data.x, ripple_data.y);
    let progress = ripple_data.z;
    let opacity = ripple_data.w;

    // Maximum radius = distance from origin to farthest corner
    let d00 = distance(origin, vec2<f32>(0.0, 0.0));
    let d10 = distance(origin, vec2<f32>(1.0, 0.0));
    let d01 = distance(origin, vec2<f32>(0.0, 1.0));
    let d11 = distance(origin, vec2<f32>(1.0, 1.0));
    let max_radius = max(max(d00, d10), max(d01, d11));

    // Current radius based on progress (ease-out curve)
    let eased_progress = 1.0 - (1.0 - progress) * (1.0 - progress);
    let radius = eased_progress * max_radius;

    // Soft edge at the ripple boundary
    let dist = distance(uv, origin);
    let feather = 0.04;
    let edge = smoothstep(radius + feather, radius - feather, dist);

    return edge * opacity;
}

// Calculate surface effect color overlay
// Creates animated procedural patterns for visual interest
fn calculate_surface_effect(
    local_pos: vec2<f32>,
    size: vec2<f32>,
    mode: u32,
    speed: f32,
    intensity: f32,
    chromatic_amount: f32
) -> vec4<f32> {
    if intensity <= 0.0 {
        return vec4<f32>(0.0);
    }

    let time = frame.time * speed;
    let norm_pos = local_pos / size + vec2<f32>(0.5); // Normalize to [0, 1]

    // Chromatic aberration: higher values = more color separation
    let chromatic = (chromatic_amount - 1.0) * 0.5; // 0 at 1.0, 0.5 at 2.0

    // Base intensity scaled for visibility
    let base_alpha = intensity * 0.6;

    var overlay = vec4<f32>(0.0);

    if mode == SURFACE_EFFECT_STATIC {
        // Static: subtle constant refraction pattern - glass/ice look
        // Creates subtle color fringing at edges based on position
        let edge_dist = min(
            min(norm_pos.x, 1.0 - norm_pos.x),
            min(norm_pos.y, 1.0 - norm_pos.y)
        );
        let edge_factor = 1.0 - smoothstep(0.0, 0.15, edge_dist);
        let refract_color = vec3<f32>(
            1.0 + chromatic * 0.3,
            1.0,
            1.0 - chromatic * 0.3
        );
        overlay = vec4<f32>(refract_color, edge_factor * base_alpha * 0.5);
    } else if mode == SURFACE_EFFECT_SHIMMER {
        // Shimmer: iridescent color shift like oil on water
        let wave = sin(norm_pos.y * 15.0 + time * 2.0) * cos(norm_pos.x * 8.0 + time * 0.7);
        let wave_intensity = (wave * 0.5 + 0.5);
        let hue_shift = sin(time * 0.5 + norm_pos.y * 3.14) * 0.5 + 0.5;
        overlay = vec4<f32>(
            1.0 + hue_shift * chromatic * 0.5,
            1.0 - (1.0 - hue_shift) * chromatic * 0.3,
            1.0 - hue_shift * chromatic * 0.4,
            wave_intensity * base_alpha
        );
    } else if mode == SURFACE_EFFECT_PULSE {
        // Pulse: radial energy waves from center (force fields)
        let dist_from_center = length(norm_pos - vec2<f32>(0.5)) * 2.0;
        let pulse = sin(dist_from_center * 10.0 - time * 2.0) * 0.5 + 0.5;
        let glow = pulse * (1.0 - dist_from_center * 0.5);
        overlay = vec4<f32>(
            0.4 + chromatic * 0.4 + glow * 0.3,
            0.6 + chromatic * 0.2 + glow * 0.2,
            1.0,
            glow * base_alpha
        );
    } else {
        // SURFACE_EFFECT_RIPPLE: Concentric water ripples with caustics
        let dist_from_center = length(norm_pos - vec2<f32>(0.5)) * 2.0;
        let ripple = sin(dist_from_center * 15.0 - time * 1.5);
        let ripple_intensity = abs(ripple) * (1.0 - dist_from_center * 0.3);
        // Caustic-like color variation
        let caustic_color = vec3<f32>(
            0.85 + ripple * chromatic * 0.15,
            0.95 + ripple * 0.05,
            1.0
        );
        overlay = vec4<f32>(caustic_color, ripple_intensity * base_alpha);
    }

    return overlay;
}

// ============================================================================
// Fragment Shader
// ============================================================================
//
// Effect rendering order:
// 1. Outer box-shadows (if shadow_count > 0) - rendered behind shape
// 2. Base color with optional gradient overlay
// 3. Bevel edge light (if bevel_intensity > 0) - directional edge shading
// 4. Border (if border_width > 0) - rendered at shape edge
// 4b. Inset box-shadows (if any) - painted over the fill, clipped inside
// 5. Specular highlight (if specular_intensity > 0) - glossy surface
// 6. Displacement overlay (if displacement_strength > 0) - animated distortion

// The full quad shading path. Wrapped by fs_main, which gamma-encodes the
// result when the render target is a raw (non-sRGB) view — everything in
// here works in linear light either way.
fn shade_quad(in: VertexOutput) -> vec4<f32> {
    // Fragment-shader clipping — replaces hardware scissor rects.
    // clip_position.xy is in framebuffer coordinates (physical pixels of the
    // *render target*); adding viewport_offset maps it back to content space,
    // where instance clip rects live. For the main pass the offset is (0,0)
    // and this is a no-op; for content-space RTTs (scroll content layers) it
    // lets the same screen-space clip rects apply unchanged.
    // discard does not break uniform control flow (WGSL spec: invocation
    // becomes a helper but continues executing for derivative purposes).
    if outside_clip_rect(in.clip_position.xy + frame.viewport_offset, in.clip_rect) {
        discard;
    }

    // Borrow material via storage pointer instead of copying the 688-byte
    // QuadMaterial struct into thread-local registers on every pixel.
    let mat = &materials[in.material_id];

    // Derivatives of local_pos in uniform control flow; shared by both
    // textureSampleGrad (when textured) and the SDF coverage probe below.
    let local_dx = dpdx(in.local_pos);
    let local_dy = dpdy(in.local_pos);

    // Apply inverse skew transform to sample coordinates.
    // Default material (id == 0) has zero skew, no texture, and zero corner
    // smoothing, so skip storage loads entirely for plain solid quads.
    var skew_x = 0.0;
    var skew_y = 0.0;
    var skewed_pos = in.local_pos;
    var px_dx = local_dx;
    var px_dy = local_dy;
    if in.material_id != 0u {
        skew_x = (*mat).skew_x;
        skew_y = (*mat).skew_y;
        if skew_x != 0.0 || skew_y != 0.0 {
            skewed_pos = vec2<f32>(
                in.local_pos.x - skew_x * in.local_pos.y,
                in.local_pos.y - skew_y * in.local_pos.x
            );
            px_dx = vec2<f32>(
                local_dx.x - skew_x * local_dx.y,
                local_dx.y - skew_y * local_dx.x
            );
            px_dy = vec2<f32>(
                local_dy.x - skew_x * local_dy.y,
                local_dy.y - skew_y * local_dy.x
            );
        }
    }

    let half_size = in.size * 0.5;

    // CSS-normalize radii (used for RoundedRect shape)
    let radii = normalize_corner_radii(in.radii, in.size);

    // -------------------------------------------------------------------------
    // Texture sample — uses pre-computed local_dx/local_dy so textureDimensions
    // and textureSampleGrad only execute for textured quads while staying
    // WebGPU-uniform and preserving mipmap level selection.
    // -------------------------------------------------------------------------
    var tex_color = vec4<f32>(0.0);
    var tex_inside = 0.0;
    var texture_id = 0u;
    if in.material_id != 0u {
        texture_id = (*mat).texture_id;
    }
    if texture_id > 0u {
        let inv_size = 1.0 / max(in.size, vec2<f32>(1e-3));
        let quad_uv = in.local_pos * inv_size + 0.5;
        let full_tex_dims = vec2<f32>(textureDimensions(texture_atlas));
        let uv_rect = (*mat).texture_uv_rect;
        let is_subrect = uv_rect.z > 0.0 && uv_rect.w > 0.0
            && (uv_rect.x != 0.0 || uv_rect.y != 0.0 || uv_rect.z != 1.0 || uv_rect.w != 1.0);
        let effective_tex_dims = select(full_tex_dims, full_tex_dims * uv_rect.zw, is_subrect);
        let fit_k = image_fit_scale(
            in.size,
            effective_tex_dims,
            (*mat).image_fit
        );
        let fit_uv = 0.5 + (quad_uv - 0.5) * fit_k;
        let uv_scale = vec2<f32>((*mat).texture_scale_x, (*mat).texture_scale_y);
        let raw_uv = fit_uv * uv_scale;
        var tex_uv = raw_uv;
        var d_factor = inv_size * fit_k * uv_scale;
        if is_subrect {
            // Clamp inside the slot's texel centers to emulate ClampToEdge
            // without bleeding across adjacent atlas icons.
            let half_texel = vec2<f32>(0.5) / max(full_tex_dims, vec2<f32>(1.0));
            let uv_min = uv_rect.xy + min(half_texel, uv_rect.zw * 0.5);
            let uv_max = uv_rect.xy + uv_rect.zw - min(half_texel, uv_rect.zw * 0.5);
            tex_uv = clamp(uv_rect.xy + raw_uv * uv_rect.zw, uv_min, uv_max);
            d_factor = d_factor * uv_rect.zw;
        }
        let tex_texel = textureSampleGrad(
            texture_atlas,
            texture_sampler,
            tex_uv,
            local_dx * d_factor,
            local_dy * d_factor
        );
        if (*mat).texture_is_render_target != 0u {
            // One of Lumina's own render targets was drawn over a transparent clear,
            // so its texels are premultiplied, and in the space the frame blends in:
            // on a raw target that is gamma-encoded bytes, premultiplied before
            // encoding was undone. Divide alpha out in that space, then decode, to
            // get the straight linear colour every other texel arrives as.
            let target_straight = tex_texel.rgb / max(tex_texel.a, 1e-6);
            let target_linear = select(
                target_straight,
                srgb_to_linear(target_straight),
                frame.blend_space == 1u
            );
            tex_color = vec4<f32>(target_linear, tex_texel.a);
        } else {
            tex_color = tex_texel;
        }
        // Contain and scale-down leave bars beside the image where the fill
        // shows through, as CSS object-fit paints background-color there.
        tex_inside = image_fit_coverage(fit_uv);
    }

    // Main shape SDF - dispatches to appropriate SDF based on shape_type
    var corner_smoothing = 0.0;
    if in.material_id != 0u {
        corner_smoothing = (*mat).corner_smoothing;
    }
    let dist = calculate_shape_sdf(
        skewed_pos,
        half_size,
        radii,
        in.shape_geometry.x,
        in.shape_geometry.y,
        in.shape_geometry.z,
        corner_smoothing
    );

    // Isotropic (L2) footprint: the distance step per device pixel, whatever the
    // edge orientation.
    let spans = pixel_spans(px_dx, px_dy);
    let aa_iso = clamp(length(vec2<f32>(dpdx(dist), dpdy(dist))), spans.x, spans.y);

    let probe = ShapeProbe(
        skewed_pos,
        half_size,
        radii,
        px_dx,
        px_dy,
        dist,
        aa_iso,
        in.shape_geometry.x,
        in.shape_geometry.y,
        in.shape_geometry.z,
        corner_smoothing,
    );

    // Fast path for default material (id == 0): solid-colour shape with no
    // border, shadow, gradient, texture, or optical effects.
    if in.material_id == 0u && in.outline_params.z == 0.0 && frame.debug_mode == 0u {
        let cov = shape_coverage(probe, 0.0);
        let cov_a = in.color.a * cov;
        if cov_a < 0.001 {
            return vec4<f32>(0.0);
        }
        var rgb = in.color.rgb;
        if in.exposure_opacity.x != 0.0 {
            rgb = rgb * exp2(in.exposure_opacity.x);
        }
        return vec4<f32>(rgb, cov_a * in.exposure_opacity.y);
    }

    // -------------------------------------------------------------------------
    // Outline band. An outline clone paints the shape grown by
    // `offset + width` minus the shape grown by `offset`, and nothing else:
    // no fill, border, shadow, bevel or material effect, and no exposure
    // (the ring is UI chrome, not the element's content). Negative insets
    // grow, so the SDF makes the offset curve exact for every shape type,
    // transform and corner smoothing the element has. The width is quantised
    // to whole device pixels like the border's, so a 2 px ring is 2 device
    // pixels everywhere rather than a washed-out 1.5. This sits above the
    // interior elision, which would otherwise paint the fill colour inside.
    // -------------------------------------------------------------------------
    if in.outline_params.z != 0.0 {
        let raw_ow = in.outline_params.x;
        let ow = select(raw_ow, round(raw_ow), raw_ow >= 1.0);
        let offset = in.outline_params.y;
        let band = max(
            shape_coverage(probe, -(offset + ow)) - shape_coverage(probe, -offset),
            0.0,
        );
        return vec4<f32>(in.outline_color.rgb, in.outline_color.a * band * in.exposure_opacity.y);
    }

    // -------------------------------------------------------------------------
    // 2. Base color, texture, and gradient
    // -------------------------------------------------------------------------
    var fill_color = in.color;

    if texture_id > 0u {
        if (*mat).texture_is_template != 0u {
            fill_color = vec4<f32>(fill_color.rgb, fill_color.a * tex_color.a * tex_inside);
        } else {
            fill_color = mix(fill_color, tex_color, (*mat).texture_blend * tex_inside);
        }
    }

    let gradient_id = (*mat).gradient_id;
    if gradient_id > 0u {
        let grad = gradients[gradient_id];
        let gradient_color = gradient_evaluate(grad, in.local_pos, in.size);
        fill_color = blend_over(fill_color, gradient_color);
    } else if (*mat).gradient_start.a > 0.0 || (*mat).gradient_end.a > 0.0 {
        var grad_t: f32;
        if (*mat).gradient_type > 0.5 {
            grad_t = compute_conic_gradient_t(in.local_pos, in.size, (*mat).gradient_angle);
        } else {
            grad_t = compute_gradient_t(in.local_pos, in.size, (*mat).gradient_angle);
        }
        let gradient_color = mix((*mat).gradient_start, (*mat).gradient_end, grad_t);
        fill_color = blend_over(fill_color, gradient_color);
    }

    let dev_bw = max((*mat).border_widths, vec4<f32>(0.0)) * frame.scale;
    let bw = select(dev_bw, round(dev_bw), dev_bw >= vec4<f32>(1.0));
    let uniform_bw = (bw.x == bw.y) && (bw.y == bw.z) && (bw.z == bw.w);

    let shape_alpha = shape_coverage(probe, 0.0);
    var fill_cov: f32;
    if uniform_bw {
        if bw.x <= 0.0 {
            fill_cov = shape_alpha;
        } else {
            fill_cov = shape_coverage(probe, bw.x);
        }
    } else if in.shape_geometry.x == SHAPE_ROUNDED_RECT {
        fill_cov = min(inner_border_coverage(probe, bw, spans.y), shape_alpha);
    } else {
        let max_bw = max(max(bw.x, bw.y), max(bw.z, bw.w));
        fill_cov = shape_coverage(probe, max_bw);
    }

    // =====================================================================
    // Interior Fill Elision
    // =====================================================================
    let bevel_intensity = (*mat).bevel_intensity;
    let bevel_spread = (*mat).bevel_spread * frame.scale;
    let bevel_reach = bevel_spread * step(0.001, bevel_intensity);
    let shadow_count = (*mat).shadow_count;
    let specular_intensity = (*mat).specular_intensity;
    let fresnel_intensity = (*mat).fresnel_intensity;
    let lighting_mode = (*mat).lighting_mode;

    if fill_cov >= 1.0
        && dist < -bevel_reach
        && (*mat).ripple_count == 0u
        && (*mat).reveal.z <= 0.001
        && (*mat).surface_effect_intensity <= 0.0
        && specular_intensity <= 0.0
        && fresnel_intensity <= 0.0
        && lighting_mode == 0u
        && frame.debug_mode == 0u {
        var has_inset_shadow = false;
        if shadow_count > 0u {
            let shadow_offset = (*mat).shadow_offset;
            for (var k = 0u; k < shadow_count; k = k + 1u) {
                if shadows[shadow_offset + k].inset != 0u {
                    has_inset_shadow = true;
                    break;
                }
            }
        }
        if !has_inset_shadow {
            var elided = vec4<f32>(fill_color.rgb, fill_color.a);
            if in.exposure_opacity.x != 0.0 {
                elided = vec4<f32>(elided.rgb * exp2(in.exposure_opacity.x), elided.a);
            }
            return vec4<f32>(elided.rgb, elided.a * in.exposure_opacity.y);
        }
    }

    // -------------------------------------------------------------------------
    // 1. Outer box-shadows (rendered first, behind everything).
    // -------------------------------------------------------------------------
    var result = vec4<f32>(0.0);

    // Outer shadows are masked by `(1.0 - shape_alpha)`: skip caustic fetches
    // and Gaussian shadow evaluation completely on opaque interior pixels.
    if shape_alpha < 1.0 && shadow_count > 0u {
        let shadow_mode = (*mat).shadow_mode;
        let shadow_offset = (*mat).shadow_offset;
        var caustic_light = vec4<f32>(0.0);
        if (shadow_mode == 1u) {
            let scene_dims = vec2<f32>(textureDimensions(scene_capture));
            let base_px = in.clip_position.xy;
            let r = 6.0;
            var sum = textureSampleLevel(scene_capture, scene_capture_sampler, base_px / scene_dims, 0.0);
            sum += textureSampleLevel(scene_capture, scene_capture_sampler, (base_px + vec2<f32>(-r, 0.0)) / scene_dims, 0.0);
            sum += textureSampleLevel(scene_capture, scene_capture_sampler, (base_px + vec2<f32>(r, 0.0)) / scene_dims, 0.0);
            sum += textureSampleLevel(scene_capture, scene_capture_sampler, (base_px + vec2<f32>(0.0, -r)) / scene_dims, 0.0);
            sum += textureSampleLevel(scene_capture, scene_capture_sampler, (base_px + vec2<f32>(0.0, r)) / scene_dims, 0.0);
            caustic_light = sum / 5.0;
            if (frame.blend_space == 1u) {
                caustic_light = vec4<f32>(srgb_to_linear(caustic_light.rgb), caustic_light.a);
            }
        }

        for (var k = 0u; k < shadow_count; k = k + 1u) {
            let s = device_shadow(shadows[shadow_offset + (shadow_count - 1u - k)], frame.scale);
            if (s.inset != 0u) {
                continue;
            }
            var shadow_pos = in.local_pos - vec2<f32>(s.offset_x, s.offset_y);
            if (skew_x != 0.0 || skew_y != 0.0) {
                shadow_pos = vec2<f32>(
                    shadow_pos.x - skew_x * shadow_pos.y,
                    shadow_pos.y - skew_y * shadow_pos.x
                );
            }
            // Outer spread grows the silhouette before blurring.
            let hs = half_size + vec2<f32>(s.spread);
            var cov: f32;
            if (in.shape_geometry.x == SHAPE_ROUNDED_RECT) {
                cov = rounded_box_shadow(hs, shadow_pos, s.sigma, spread_corner_radii(radii, s.spread));
            } else {
                let sd = calculate_shape_sdf(
                    shadow_pos, hs, max(radii + vec4<f32>(s.spread), vec4<f32>(0.0)),
                    in.shape_geometry.x, in.shape_geometry.y, in.shape_geometry.z, corner_smoothing
                );
                cov = gaussian_coverage(sd, s.sigma);
            }
            var shadow_rgb = s.color.rgb;
            if (shadow_mode == 1u) {
                let luma = dot(caustic_light.rgb, vec3<f32>(0.299, 0.587, 0.114));
                let saturated = mix(vec3<f32>(luma), caustic_light.rgb, (*mat).shadow_saturation_boost);
                let caustic_rgb = saturated + vec3<f32>((*mat).shadow_brightness_boost);
                shadow_rgb = mix(s.color.rgb, caustic_rgb, caustic_light.a);
            }
            let src = vec4<f32>(shadow_rgb, s.color.a * cov * (1.0 - shape_alpha));
            result = blend_over(result, src);
        }
    }

    // -------------------------------------------------------------------------
    // 2b. Effective light position
    //     Computed once, used by both inset and specular.
    // -------------------------------------------------------------------------
    var effective_light_pos = vec2<f32>(0.5, 0.0);

    if bevel_intensity > 0.0 || specular_intensity > 0.0 || fresnel_intensity > 0.0 || lighting_mode != 0u {
        effective_light_pos = get_effective_light_position(
            vec2<f32>((*mat).light_position_x, (*mat).light_position_y),
            lighting_mode,
            (*mat).lighting_strength,
            in.cursor_local,
        );
    }

    // -------------------------------------------------------------------------
    // 3. Bevel effect (directional edge shading + inner glow)
    // -------------------------------------------------------------------------
    if bevel_intensity > 0.0 {
        let wall_dir = normalize(in.local_pos + vec2<f32>(0.001, 0.001));
        let norm_pos = (in.local_pos / in.size) + vec2<f32>(0.5);
        let to_light = effective_light_pos - norm_pos;
        let to_light_len = length(to_light);
        let light_dir = select(vec2<f32>(0.0), to_light / max(to_light_len, 1e-5), to_light_len > 1e-5);

        let bevel = calculate_bevel(
            dist,
            bevel_spread,
            bevel_intensity,
            (*mat).bevel_color,
            wall_dir,
            light_dir
        );
        fill_color = blend_over(fill_color, bevel);
    }

    // -------------------------------------------------------------------------
    // 4. Border
    // -------------------------------------------------------------------------
    let border_alpha = shape_alpha - fill_cov;
    var final_color: vec4<f32>;
    if border_alpha > 0.0 {
        let b_top = (*mat).border_color_top;
        let b_right = (*mat).border_color_right;
        let b_bottom = (*mat).border_color_bottom;
        let b_left = (*mat).border_color_left;
        var border_paint = b_top;
        let uniform_color = all(b_top == b_right)
            && all(b_right == b_bottom)
            && all(b_bottom == b_left);
        if !uniform_color {
            border_paint = per_edge_border_color(
                skewed_pos,
                half_size,
                bw,
                b_top,
                b_right,
                b_bottom,
                b_left,
                spans.y,
            );
        }
        let border_grad_id = (*mat).border_gradient_id;
        if border_grad_id > 0u {
            let border_grad = gradients[border_grad_id];
            border_paint = blend_over(
                border_paint,
                gradient_evaluate(border_grad, in.local_pos, in.size)
            );
        }
        let stroked = blend_over(fill_color, border_paint);
        let covered = vec4<f32>(stroked.rgb * stroked.a, stroked.a) * border_alpha
            + vec4<f32>(fill_color.rgb * fill_color.a, fill_color.a) * fill_cov;
        final_color = vec4<f32>(covered.rgb / max(covered.a, 0.0001), covered.a);
    } else {
        final_color = vec4<f32>(fill_color.rgb, fill_color.a * fill_cov);
    }

    // Composite final color over shadow
    result = blend_over(result, final_color);

    // -------------------------------------------------------------------------
    // 4b. Inset box-shadows
    // -------------------------------------------------------------------------
    if shadow_count > 0u && fill_cov > 0.0 {
        let shadow_offset = (*mat).shadow_offset;
        let pad_center = vec2<f32>((bw.w - bw.y) * 0.5, (bw.x - bw.z) * 0.5);
        let pad_half = max(
            vec2<f32>(half_size.x - (bw.w + bw.y) * 0.5, half_size.y - (bw.x + bw.z) * 0.5),
            vec2<f32>(0.0),
        );
        let pad_radii = vec4<f32>(
            max(radii.x - max(bw.w, bw.x), 0.0),
            max(radii.y - max(bw.y, bw.x), 0.0),
            max(radii.z - max(bw.y, bw.z), 0.0),
            max(radii.w - max(bw.w, bw.z), 0.0),
        );
        for (var k = 0u; k < shadow_count; k = k + 1u) {
            let s = device_shadow(shadows[shadow_offset + (shadow_count - 1u - k)], frame.scale);
            if (s.inset == 0u) {
                continue;
            }
            var shadow_pos = in.local_pos - pad_center - vec2<f32>(s.offset_x, s.offset_y);
            if (skew_x != 0.0 || skew_y != 0.0) {
                shadow_pos = vec2<f32>(
                    shadow_pos.x - skew_x * shadow_pos.y,
                    shadow_pos.y - skew_y * shadow_pos.x
                );
            }
            let hs = max(pad_half - vec2<f32>(s.spread), vec2<f32>(0.0));
            var inner_cov: f32;
            if (in.shape_geometry.x == SHAPE_ROUNDED_RECT) {
                inner_cov = rounded_box_shadow(hs, shadow_pos, s.sigma, spread_corner_radii(pad_radii, -s.spread));
            } else {
                let sd = calculate_shape_sdf(
                    shadow_pos, hs, max(pad_radii - vec4<f32>(s.spread), vec4<f32>(0.0)),
                    in.shape_geometry.x, in.shape_geometry.y, in.shape_geometry.z, corner_smoothing
                );
                inner_cov = gaussian_coverage(sd, s.sigma);
            }
            let src = vec4<f32>(s.color.rgb, s.color.a * (1.0 - inner_cov) * fill_cov);
            result = blend_over(result, src);
        }
    }

    // -------------------------------------------------------------------------
    // 5. Specular Highlight (top layer, rendered on shape surface)
    // -------------------------------------------------------------------------
    if specular_intensity > 0.0 || fresnel_intensity > 0.0 || lighting_mode != 0u {
        let effective_specular = select(specular_intensity, 0.3, specular_intensity == 0.0);
        let spec_power = (*mat).specular_power;
        let effective_power = select(spec_power, 16.0, spec_power == 0.0);

        let spec = calculate_specular(
            effective_light_pos,
            in.local_pos,
            in.size,
            dist,
            effective_specular,
            effective_power,
            fresnel_intensity
        );

        let spec_alpha = spec * shape_alpha;
        let spec_color = vec4<f32>(1.0, 1.0, 1.0, spec_alpha);
        result = blend_over(result, spec_color);
    }

    // -------------------------------------------------------------------------
    // 6. Surface Effect (animated procedural overlay)
    // -------------------------------------------------------------------------
    let surface_effect_intensity = (*mat).surface_effect_intensity;
    if surface_effect_intensity > 0.0 {
        let effect_overlay = calculate_surface_effect(
            skewed_pos,
            in.size,
            (*mat).surface_effect,
            (*mat).surface_effect_speed,
            surface_effect_intensity,
            (*mat).surface_effect_chromatic
        );

        let effect_masked = vec4<f32>(effect_overlay.rgb, effect_overlay.a * shape_alpha);
        result = blend_over(result, effect_masked);
    }

    // -------------------------------------------------------------------------
    // 7. Interaction Ripple (Material Design ink splash)
    // -------------------------------------------------------------------------
    let ripple_count = (*mat).ripple_count;
    if ripple_count > 0u {
        let ripple_uv = skewed_pos / in.size + vec2<f32>(0.5);

        var ripple_alpha = 0.0;
        if ripple_count >= 1u {
            ripple_alpha += compute_ripple(ripple_uv, (*mat).ripple_0);
        }
        if ripple_count >= 2u {
            ripple_alpha += compute_ripple(ripple_uv, (*mat).ripple_1);
        }
        if ripple_count >= 3u {
            ripple_alpha += compute_ripple(ripple_uv, (*mat).ripple_2);
        }

        ripple_alpha = clamp(ripple_alpha, 0.0, 1.0) * shape_alpha;
        let ripple_color = (*mat).ripple_color;
        let ripple_overlay = vec4<f32>(ripple_color.rgb, ripple_color.a * ripple_alpha);
        result = blend_over(result, ripple_overlay);
    }

    // -------------------------------------------------------------------------
    // 8. Reveal Highlight (Windows Fluent cursor-tracking light)
    // -------------------------------------------------------------------------
    let reveal = (*mat).reveal;
    if reveal.z > 0.001 {
        let reveal_uv = skewed_pos / in.size + vec2<f32>(0.5);
        let reveal_pos = vec2<f32>(reveal.x, reveal.y);
        let reveal_opacity = reveal.z;
        let reveal_radius = reveal.w;

        let reveal_dist = distance(reveal_uv, reveal_pos);
        let reveal_falloff = 1.0 - smoothstep(0.0, reveal_radius, reveal_dist);
        let reveal_a = reveal_falloff * reveal_opacity * shape_alpha;

        let reveal_color = (*mat).reveal_color;
        let reveal_overlay = vec4<f32>(reveal_color.rgb, reveal_color.a * reveal_a);
        result = blend_over(result, reveal_overlay);
    }

    // -------------------------------------------------------------------------
    // 9. Per-view exposure adjustment (HDR)
    // -------------------------------------------------------------------------
    // Applied as exp2(ev) multiply: 0.0 EV = ×1.0 (no-op), +1.0 EV = ×2.0,
    // -1.0 EV = ×0.5. Only touches RGB; alpha is unchanged.
    if in.exposure_opacity.x != 0.0 {
        result = vec4<f32>(result.rgb * exp2(in.exposure_opacity.x), result.a);
    }

    // -------------------------------------------------------------------------
    // 10. Instance opacity
    // -------------------------------------------------------------------------
    // Last, on the finished straight-alpha composite, so the fill, texture,
    // gradient, border and shadows fade as one surface (CSS `opacity` on a
    // single element). A colour-alpha fade cannot reach a raster image: the
    // texture sample replaces the fill, alpha included.
    result = vec4<f32>(result.rgb, result.a * in.exposure_opacity.y);

    // -------------------------------------------------------------------------
    // Debug overlay: replace output with diagnostic visualization
    // -------------------------------------------------------------------------
    if frame.debug_mode != 0u {
        // Normalized z from clip position (0=near, 1=far)
        let z_norm = in.clip_position.z;
        // Shape alpha for masking debug output to visible shapes
        let debug_alpha = smoothstep(aa_iso, -aa_iso, dist);

        if frame.debug_mode == 1u {
            // Z-index heatmap: blue(near) → cyan → green → yellow → red(far)
            let t = clamp(z_norm, 0.0, 1.0);
            let r = clamp(2.0 * t - 1.0, 0.0, 1.0);
            let g = 1.0 - abs(2.0 * t - 1.0);
            let b = clamp(1.0 - 2.0 * t, 0.0, 1.0);
            result = vec4<f32>(r, g, b, debug_alpha);
        } else if frame.debug_mode == 2u {
            // Render layer view: color by layer bits in flags
            // Bits 9-10 encode the layer (0=Background, 1=Foreground, 2=Overlay)
            let layer = (in.material_id >> 0u) & 3u; // Use material_id low bits as proxy
            // Use distinct colors per layer
            let layer_f = f32(layer % 3u);
            let lr = select(0.2, select(0.2, 1.0, (layer_f > 1.5)), (layer_f > 0.5));
            let lg = select(0.4, select(1.0, 0.4, (layer_f > 1.5)), (layer_f > 0.5));
            let lb = select(1.0, select(0.2, 0.2, (layer_f > 1.5)), (layer_f > 0.5));
            result = vec4<f32>(lr, lg, lb, debug_alpha);
        } else if frame.debug_mode == 3u {
            // Material ID view: unique color per material using golden ratio hash
            let hash = f32(in.material_id) * 0.618033988749;
            let hue = fract(hash) * 6.0;
            let sector = u32(hue);
            let frac_h = hue - f32(sector);
            // HSV to RGB with S=0.8, V=1.0
            var mr = 1.0; var mg = 1.0; var mb = 1.0;
            if sector == 0u { mr = 1.0; mg = frac_h * 0.8 + 0.2; mb = 0.2; }
            else if sector == 1u { mr = 1.0 - frac_h * 0.8; mg = 1.0; mb = 0.2; }
            else if sector == 2u { mr = 0.2; mg = 1.0; mb = frac_h * 0.8 + 0.2; }
            else if sector == 3u { mr = 0.2; mg = 1.0 - frac_h * 0.8; mb = 1.0; }
            else if sector == 4u { mr = frac_h * 0.8 + 0.2; mg = 0.2; mb = 1.0; }
            else { mr = 1.0; mg = 0.2; mb = 1.0 - frac_h * 0.8; }
            result = vec4<f32>(mr, mg, mb, debug_alpha);
        } else if frame.debug_mode == 4u {
            // Wireframe: bright edge at SDF boundary, fading outward
            let edge_dist = abs(dist);
            let wire = 1.0 - smoothstep(0.0, 2.0, edge_dist);
            let fill_dim = debug_alpha * 0.15;  // dim fill for context
            let brightness = max(wire, fill_dim);
            result = vec4<f32>(brightness, wire * 0.8, brightness, max(debug_alpha, wire));
        }
    }

    return result;
}

// =============================================================================
// Stencil write fragment shader
// =============================================================================
// Minimal fragment shader for stencil write passes. Computes the SDF and
// discards fragments outside the shape so the stencil is only written where
// the shape's pixels actually are. Color output is irrelevant (color writes
// should be disabled on the pipeline), but we return white for debugging.

@fragment
fn fs_stencil_write(in: VertexOutput) -> @location(0) vec4<f32> {
    let mat = &materials[in.material_id];

    let skew_x = (*mat).skew_x;
    let skew_y = (*mat).skew_y;
    var skewed_pos = in.local_pos;
    if skew_x != 0.0 || skew_y != 0.0 {
        skewed_pos = vec2<f32>(
            in.local_pos.x - skew_x * in.local_pos.y,
            in.local_pos.y - skew_y * in.local_pos.x
        );
    }

    let half_size = in.size * 0.5;
    let radii = normalize_corner_radii(in.radii, in.size);

    let dist = calculate_shape_sdf(
        skewed_pos,
        half_size,
        radii,
        in.shape_geometry.x,
        in.shape_geometry.y,
        in.shape_geometry.z,
        (*mat).corner_smoothing
    );

    // Discard fragments outside the shape (positive SDF = outside)
    if dist > 0.0 {
        discard;
    }

    return vec4<f32>(1.0, 1.0, 1.0, 1.0);
}

// =============================================================================
// Alpha mask write fragment shader
// =============================================================================
// Renders the mask shape to an R8 texture with gradual alpha falloff.
// Unlike fs_stencil_write (binary in/out), this outputs a smooth alpha value
// based on SDF distance, enabling feathered/gradient mask edges.
//
// The feather width (edge softness in pixels) is encoded in `in.color.a`
// by the compositor when constructing the synthetic mask quad.

@fragment
fn fs_mask_write(in: VertexOutput) -> @location(0) vec4<f32> {
    let mat = &materials[in.material_id];

    let skew_x = (*mat).skew_x;
    let skew_y = (*mat).skew_y;
    var skewed_pos = in.local_pos;
    if skew_x != 0.0 || skew_y != 0.0 {
        skewed_pos = vec2<f32>(
            in.local_pos.x - skew_x * in.local_pos.y,
            in.local_pos.y - skew_y * in.local_pos.x
        );
    }

    let half_size = in.size * 0.5;
    let radii = normalize_corner_radii(in.radii, in.size);
    let corner_smoothing = (*mat).corner_smoothing;

    let dist = calculate_shape_sdf(
        skewed_pos,
        half_size,
        radii,
        in.shape_geometry.x,
        in.shape_geometry.y,
        in.shape_geometry.z,
        corner_smoothing
    );

    let px_dx = dpdx(skewed_pos);
    let px_dy = dpdy(skewed_pos);
    let aa = max(fwidth(dist), 0.5 * pixel_spans(px_dx, px_dy).x);
    let probe = ShapeProbe(
        skewed_pos,
        half_size,
        radii,
        px_dx,
        px_dy,
        dist,
        coverage_footprint(dpdx(dist), dpdy(dist), px_dx, px_dy),
        in.shape_geometry.x,
        in.shape_geometry.y,
        in.shape_geometry.z,
        corner_smoothing,
    );
    let feathered = 1.0 - smoothstep(-max(in.color.a, aa), 0.0, dist);
    let alpha = select(shape_coverage(probe, 0.0), feathered, in.color.a > 0.0);

    return vec4<f32>(alpha, 0.0, 0.0, 1.0);
}

// Analytical coverage of an axis-aligned rounded-rect clip in device pixels.
// Shares the same 3x3 quadrature estimator as `blit.wgsl::clip_coverage` and
// `fs_mask_write` so rounded clips match surrounding borders to the subpixel.
fn rounded_clip_coverage(p: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>) -> f32 {
    let dist = sd_rounded_box(p, half_size, radii);
    if !coverage_needs_grid(dist, 1.0) {
        return coverage_single(dist, 1.0);
    }
    let max_r = max(max(radii.x, radii.y), max(radii.z, radii.w));
    let corner_guard = max_r + 2.0;
    if abs(p.x) < half_size.x - corner_guard || abs(p.y) < half_size.y - corner_guard {
        return coverage_single(dist, 1.0);
    }
    var covered = 0.0;
    for (var i = 0; i < COVERAGE_CELL_COUNT; i = i + 1) {
        let d = sd_rounded_box(p + coverage_cell_offset(i), half_size, radii);
        covered = covered + coverage_cell_area(d, 1.0);
    }
    return covered / f32(COVERAGE_CELL_COUNT);
}

// =============================================================================
// W3C Compositing & Blending Level 1 (separable + non-separable HSL)
// =============================================================================

fn blend_color_dodge_ch(b: f32, s: f32) -> f32 {
    if b == 0.0 {
        return 0.0;
    }
    if s == 1.0 {
        return 1.0;
    }
    return min(1.0, b / (1.0 - s));
}

fn blend_color_burn_ch(b: f32, s: f32) -> f32 {
    if b == 1.0 {
        return 1.0;
    }
    if s == 0.0 {
        return 0.0;
    }
    return 1.0 - min(1.0, (1.0 - b) / s);
}

fn blend_hard_light_ch(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        return b * (2.0 * s);
    }
    let s2 = 2.0 * s - 1.0;
    return b + s2 - b * s2;
}

fn blend_overlay_ch(b: f32, s: f32) -> f32 {
    if b <= 0.5 {
        return s * (2.0 * b);
    }
    let b2 = 2.0 * b - 1.0;
    return s + b2 - s * b2;
}

fn blend_soft_light_ch(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        return b - (1.0 - 2.0 * s) * b * (1.0 - b);
    }
    let d = select(sqrt(max(b, 0.0)), ((16.0 * b - 12.0) * b + 4.0) * b, b <= 0.25);
    return b + (2.0 * s - 1.0) * (d - b);
}

fn blend_lum(c: vec3<f32>) -> f32 {
    return 0.3 * c.r + 0.59 * c.g + 0.11 * c.b;
}

fn blend_sat(c: vec3<f32>) -> f32 {
    return max(c.r, max(c.g, c.b)) - min(c.r, min(c.g, c.b));
}

fn blend_clip_color(c: vec3<f32>) -> vec3<f32> {
    let l = blend_lum(c);
    let n = min(c.r, min(c.g, c.b));
    let x = max(c.r, max(c.g, c.b));
    var out = c;
    if n < 0.0 {
        out = vec3<f32>(l) + ((out - vec3<f32>(l)) * l) / max(l - n, 1e-7);
    }
    if x > 1.0 {
        out = vec3<f32>(l) + ((out - vec3<f32>(l)) * (1.0 - l)) / max(x - l, 1e-7);
    }
    return clamp(out, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn blend_set_lum(c: vec3<f32>, l: f32) -> vec3<f32> {
    let d = l - blend_lum(c);
    return blend_clip_color(c + vec3<f32>(d));
}

fn blend_set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    let mn = min(c.r, min(c.g, c.b));
    let mx = max(c.r, max(c.g, c.b));
    let delta = mx - mn;
    if delta > 0.0 {
        return ((c - vec3<f32>(mn)) * s) / delta;
    }
    return vec3<f32>(0.0);
}

fn apply_css_blend_mode(cb: vec3<f32>, cs: vec3<f32>, mode: u32) -> vec3<f32> {
    switch mode {
        case BLEND_MULTIPLY: {
            return cb * cs;
        }
        case BLEND_SCREEN: {
            return cb + cs - cb * cs;
        }
        case BLEND_DARKEN: {
            return min(cb, cs);
        }
        case BLEND_LIGHTEN: {
            return max(cb, cs);
        }
        case BLEND_COLOR_DODGE: {
            return vec3<f32>(
                blend_color_dodge_ch(cb.r, cs.r),
                blend_color_dodge_ch(cb.g, cs.g),
                blend_color_dodge_ch(cb.b, cs.b),
            );
        }
        case BLEND_COLOR_BURN: {
            return vec3<f32>(
                blend_color_burn_ch(cb.r, cs.r),
                blend_color_burn_ch(cb.g, cs.g),
                blend_color_burn_ch(cb.b, cs.b),
            );
        }
        case BLEND_HARD_LIGHT: {
            return vec3<f32>(
                blend_hard_light_ch(cb.r, cs.r),
                blend_hard_light_ch(cb.g, cs.g),
                blend_hard_light_ch(cb.b, cs.b),
            );
        }
        case BLEND_OVERLAY: {
            return vec3<f32>(
                blend_overlay_ch(cb.r, cs.r),
                blend_overlay_ch(cb.g, cs.g),
                blend_overlay_ch(cb.b, cs.b),
            );
        }
        case BLEND_SOFT_LIGHT: {
            return vec3<f32>(
                blend_soft_light_ch(cb.r, cs.r),
                blend_soft_light_ch(cb.g, cs.g),
                blend_soft_light_ch(cb.b, cs.b),
            );
        }
        case BLEND_DIFFERENCE: {
            return abs(cb - cs);
        }
        case BLEND_EXCLUSION: {
            return cb + cs - 2.0 * cb * cs;
        }
        case BLEND_HUE: {
            return blend_set_lum(blend_set_sat(cs, blend_sat(cb)), blend_lum(cb));
        }
        case BLEND_SATURATION: {
            return blend_set_lum(blend_set_sat(cb, blend_sat(cs)), blend_lum(cb));
        }
        case BLEND_COLOR: {
            return blend_set_lum(cs, blend_lum(cb));
        }
        case BLEND_LUMINOSITY: {
            return blend_set_lum(cb, blend_lum(cs));
        }
        default: {
            return cs;
        }
    }
}

// Evaluates quad shading, applies any analytical rounded clip, and encodes to
// sRGB on raw UNORM targets (BlendSpace::Srgb). Returns straight-alpha color
// in the target's active BlendSpace.
fn shade_and_clip(in: VertexOutput) -> vec4<f32> {
    var color = shade_quad(in);
    if in.compositing.x != 0xFFFFFFFFu {
        let style = &styles[in.compositing.x];
        let clip_size = vec2<f32>((*style).rounded_clip_w, (*style).rounded_clip_h);
        let clip_half = clip_size * 0.5;
        let clip_center = vec2<f32>((*style).rounded_clip_x, (*style).rounded_clip_y) + clip_half;
        let clip_p = (in.clip_position.xy + frame.viewport_offset) - clip_center;
        let clip_radii = normalize_corner_radii(
            vec4<f32>(
                (*style).rounded_clip_tl,
                (*style).rounded_clip_tr,
                (*style).rounded_clip_br,
                (*style).rounded_clip_bl,
            ),
            clip_size,
        );
        let clip_cov = rounded_clip_coverage(clip_p, clip_half, clip_radii);
        if clip_cov <= 0.0 {
            discard;
        }
        color.a = color.a * clip_cov;
    }
    // Gamma-encoded output for raw UNORM targets (BlendSpace::Srgb): the
    // hardware then blends the stored bytes, the way browsers composite
    // SDR. Alpha is coverage and never gamma-encoded.
    if frame.blend_space == 1u {
        color = vec4<f32>(linear_to_srgb(max(color.rgb, vec3<f32>(0.0))), color.a);
    }
    return color;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return shade_and_clip(in);
}

// Premultiplied straight-over fragment output for hardware `Multiply` and
// `Screen` pipelines: premultiplying RGB by alpha keeps SDF edges and
// fractional opacities exact under fixed-function hardware blending.
@fragment
fn fs_main_premultiplied(in: VertexOutput) -> @location(0) vec4<f32> {
    let color = shade_and_clip(in);
    let a = clamp(color.a, 0.0, 1.0);
    let rgb_pos = max(color.rgb, vec3<f32>(0.0));
    let rgb = select(rgb_pos, min(rgb_pos, vec3<f32>(1.0)), in.compositing.y == BLEND_SCREEN);
    return vec4<f32>(rgb * a, a);
}

// Shader-composited CSS blend mode entry point. Reads the exact destination
// pixel from `scene_capture` (a snapshot of the target taken before this pass)
// via `textureLoad` (no derivatives, WebGPU-uniformity safe), evaluates the
// W3C Compositing & Blending Level 1 formula, and writes the final
// premultiplied color with `BlendState::REPLACE`.
@fragment
fn fs_main_blend(in: VertexOutput) -> @location(0) vec4<f32> {
    let src = shade_and_clip(in);
    let a_s = clamp(src.a, 0.0, 1.0);
    if a_s <= 0.0 {
        discard;
    }
    let dims = vec2<i32>(textureDimensions(scene_capture));
    let max_coord = max(dims - vec2<i32>(1), vec2<i32>(0));
    let coord = clamp(vec2<i32>(in.clip_position.xy), vec2<i32>(0), max_coord);
    let backdrop = textureLoad(scene_capture, coord, 0);

    let a_b = clamp(backdrop.a, 0.0, 1.0);
    let c_b_straight = select(
        vec3<f32>(0.0),
        clamp(backdrop.rgb / max(a_b, EPSILON), vec3<f32>(0.0), vec3<f32>(1.0)),
        a_b > 0.0,
    );
    let c_s_clamped = clamp(src.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let blended = apply_css_blend_mode(c_b_straight, c_s_clamped, in.compositing.y);

    let c_s = max(src.rgb, vec3<f32>(0.0)) * a_s;
    let a_o = a_s + a_b * (1.0 - a_s);
    let c_o = (1.0 - a_b) * c_s + (1.0 - a_s) * backdrop.rgb + a_s * a_b * blended;
    return vec4<f32>(c_o, a_o);
}
