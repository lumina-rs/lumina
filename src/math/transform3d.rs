//! 3D planar transform math, projective homographies, and 3D painter's sorting.
//!
//! Shared pure-math layer for `TransformStyle::Preserve3d`, projected text, and
//! projected backdrop blur. Mirrors `sdf.wgsl::quad_plane` and
//! `common.wgsl::project_plane_3d_clip` so CPU bounds, backface culling,
//! painter's order, and GPU shaders agree to machine precision.

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Quat, Vec3};

use crate::api::PerspectiveCamera;

/// Floor for projective `w = 1 - z/d` matching `MIN_PERSPECTIVE_W` in
/// `common.wgsl` and `sdf.wgsl`. Caps magnification at 20× and prevents
/// inversion or NaN as vertices approach or cross the camera plane.
pub(crate) const MIN_PERSPECTIVE_W: f32 = 0.05;

/// GPU-ready 3D planar transform + perspective camera (64 bytes, 4 × `vec4<f32>`).
///
/// Maps a 2D point `(lx, ly)` on a planar surface (in target pixels) to 3D
/// world space via `P = p0 + lx * ux + ly * uy`, then projects through
/// `camera = [distance, vanishing_x, vanishing_y, enabled]`.
///
/// Mirrors `struct PlaneTransform3D` in `src/backend/shaders/common.wgsl`.
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct PlaneTransform3D {
    /// World 3D basis vector per +1 local X pixel: `[ux.x, ux.y, ux.z, 0.0]`.
    pub ux: [f32; 4],
    /// World 3D basis vector per +1 local Y pixel: `[uy.x, uy.y, uy.z, 0.0]`.
    pub uy: [f32; 4],
    /// World 3D position of local `(0, 0)`: `[p0.x, p0.y, p0.z, 0.0]`.
    pub p0: [f32; 4],
    /// `[perspective_distance, vanishing_x, vanishing_y, enabled]`.
    /// `enabled == 0.0` disables 3D projection (exact 2D passthrough).
    pub camera: [f32; 4],
}

impl Default for PlaneTransform3D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl PlaneTransform3D {
    /// Disabled 3D transform (2D passthrough).
    pub const IDENTITY: Self = Self {
        ux: [1.0, 0.0, 0.0, 0.0],
        uy: [0.0, 1.0, 0.0, 0.0],
        p0: [0.0, 0.0, 0.0, 0.0],
        camera: [0.0, 0.0, 0.0, 0.0],
    };

    /// Whether this plane carries an active 3D transform.
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.camera[3] > 0.5
    }

    /// Builds a `PlaneTransform3D` from a 3D affine matrix mapping local
    /// `(lx, ly, 0, 1)` to world space and an optional perspective camera.
    pub fn from_mat4(mat: Mat4, camera: Option<PerspectiveCamera>) -> Self {
        let ux = mat.x_axis;
        let uy = mat.y_axis;
        let p0 = mat.w_axis;
        let (dist, vx, vy) = match camera {
            Some(c) => (c.distance, c.vanishing_point[0], c.vanishing_point[1]),
            None => (0.0, 0.0, 0.0),
        };
        Self {
            ux: [ux.x, ux.y, ux.z, 0.0],
            uy: [uy.x, uy.y, uy.z, 0.0],
            p0: [p0.x, p0.y, p0.z, 0.0],
            camera: [dist, vx, vy, 1.0],
        }
    }

    /// Builds a `PlaneTransform3D` for a text run whose glyphs are laid out
    /// around `flat_origin` in 2D space, mapping them onto the 3D plane of
    /// `mat` anchored at `local_text_origin`.
    ///
    /// A glyph vertex at `pixel_pos = flat_origin + glyph_offset` maps to:
    /// `mat * (local_text_origin + glyph_offset, 0, 1)
    ///  = (mat * (local_text_origin, 0, 1) - flat_origin.x * ux - flat_origin.y * uy)
    ///    + pixel_pos.x * ux + pixel_pos.y * uy`.
    pub fn for_text_origin(
        mat: Mat4,
        local_text_origin: [f32; 2],
        flat_origin: [f32; 2],
        camera: Option<PerspectiveCamera>,
    ) -> Self {
        let ux = mat.x_axis.truncate();
        let uy = mat.y_axis.truncate();
        let text_world_origin =
            mat.transform_point3(Vec3::new(local_text_origin[0], local_text_origin[1], 0.0));
        let p0 = text_world_origin - ux * flat_origin[0] - uy * flat_origin[1];
        let (dist, vx, vy) = match camera {
            Some(c) => (c.distance, c.vanishing_point[0], c.vanishing_point[1]),
            None => (0.0, 0.0, 0.0),
        };
        Self {
            ux: [ux.x, ux.y, ux.z, 0.0],
            uy: [uy.x, uy.y, uy.z, 0.0],
            p0: [p0.x, p0.y, p0.z, 0.0],
            camera: [dist, vx, vy, 1.0],
        }
    }

    /// Extracts a `PlaneTransform3D` from a `QuadInstance` when it carries a
    /// non-planar 3D transform (3D X/Y rotation, perspective camera, or world
    /// Z translation). Returns `None` for pure 2D quads.
    pub fn from_quad_instance(q: &crate::backend::buffers::QuadInstance) -> Option<Self> {
        let has_3d_rot = q.rotation[0].abs() > 1e-6 || q.rotation[1].abs() > 1e-6;
        let has_persp = q.perspective_distance > 0.0;
        let has_world_z = q.has_world_z_translate();
        if !has_3d_rot && !has_persp && !has_world_z {
            return None;
        }
        let rot = quat_to_mat3(q.rotation);
        let origin_world = Vec3::new(
            q.position[0] + q.transform_origin[0] * q.size[0],
            q.position[1] + q.transform_origin[1] * q.size[1],
            q.transform_origin[2],
        );
        let pivot_z = if has_world_z {
            0.0
        } else {
            q.transform_origin[2]
        };
        let ux = rot.x_axis * q.scale[0];
        let uy = rot.y_axis * q.scale[1];
        let local_tl = Vec3::new(
            -q.transform_origin[0] * q.size[0] * q.scale[0],
            -q.transform_origin[1] * q.size[1] * q.scale[1],
            -pivot_z,
        );
        let p0 = origin_world + rot * local_tl;
        Some(Self {
            ux: [ux.x, ux.y, ux.z, 0.0],
            uy: [uy.x, uy.y, uy.z, 0.0],
            p0: [p0.x, p0.y, p0.z, 0.0],
            camera: [
                q.perspective_distance,
                q.vanishing_point[0],
                q.vanishing_point[1],
                1.0,
            ],
        })
    }

    /// Scales positional/camera lengths from logical pixels to physical pixels
    /// while leaving dimensionless basis vectors `ux` and `uy` unchanged.
    #[inline]
    pub fn scaled(&self, scale: f32) -> Self {
        if !self.is_active() {
            return *self;
        }
        Self {
            ux: self.ux,
            uy: self.uy,
            p0: [
                self.p0[0] * scale,
                self.p0[1] * scale,
                self.p0[2] * scale,
                0.0,
            ],
            camera: [
                self.camera[0] * scale,
                self.camera[1] * scale,
                self.camera[2] * scale,
                self.camera[3],
            ],
        }
    }

    /// Shifts the screen-space origin by `(dx, dy)` (e.g. for an RTT whose
    /// `(0, 0)` sits at `(-dx, -dy)` in window space) when local coordinates
    /// `(lx, ly)` stay fixed.
    #[inline]
    pub fn shifted_xy(&self, dx: f32, dy: f32) -> Self {
        if !self.is_active() {
            return *self;
        }
        Self {
            ux: self.ux,
            uy: self.uy,
            p0: [self.p0[0] + dx, self.p0[1] + dy, self.p0[2], 0.0],
            camera: [
                self.camera[0],
                self.camera[1] + dx,
                self.camera[2] + dy,
                self.camera[3],
            ],
        }
    }

    /// Shifts both a text run's flat input origin `(lx, ly)` AND its 3D output
    /// XY / camera vanishing point by `(dx, dy)`.
    ///
    /// Use when moving a `PositionedText` / `QueuedText` whose glyph vertices
    /// are generated at `pixel_pos' = pixel_pos + (dx, dy)` and must map to
    /// `world' = world + (dx, dy, 0)`.
    #[inline]
    pub fn shifted_text_origin(&self, dx: f32, dy: f32) -> Self {
        if !self.is_active() {
            return *self;
        }
        Self {
            ux: self.ux,
            uy: self.uy,
            p0: [
                self.p0[0] + dx - dx * self.ux[0] - dy * self.uy[0],
                self.p0[1] + dy - dx * self.ux[1] - dy * self.uy[1],
                self.p0[2] - dx * self.ux[2] - dy * self.uy[2],
                0.0,
            ],
            camera: [
                self.camera[0],
                self.camera[1] + dx,
                self.camera[2] + dy,
                self.camera[3],
            ],
        }
    }

    /// Transforms a text run's 3D plane under a `LayerTransform` that moved
    /// the text origin from `old_origin` to `new_origin` with per-axis `scale`
    /// around `anchor`, plus `offset` (where glyph quads scale by `scale[1]`).
    pub fn transformed_text_plane(
        &self,
        old_origin: [f32; 2],
        new_origin: [f32; 2],
        anchor: [f32; 2],
        scale: [f32; 2],
        offset: [f32; 2],
    ) -> Self {
        if !self.is_active() {
            return *self;
        }
        let s_glyph = if scale[1].abs() > 1e-6 { scale[1] } else { 1.0 };
        let ratio_x = scale[0] / s_glyph;
        let ux = [self.ux[0] * ratio_x, self.ux[1], self.ux[2], 0.0];
        let uy = [self.uy[0] * ratio_x, self.uy[1], self.uy[2], 0.0];
        let w = self.world_point(old_origin[0], old_origin[1]);
        let new_world_origin = [
            anchor[0] + (w.x - anchor[0]) * scale[0] + offset[0],
            anchor[1] + (w.y - anchor[1]) * scale[1] + offset[1],
            w.z * s_glyph,
        ];
        let p0 = [
            new_world_origin[0] - new_origin[0] * ux[0] - new_origin[1] * uy[0],
            new_world_origin[1] - new_origin[0] * ux[1] - new_origin[1] * uy[1],
            new_world_origin[2] - new_origin[0] * ux[2] - new_origin[1] * uy[2],
            0.0,
        ];
        Self {
            ux,
            uy,
            p0,
            camera: [
                self.camera[0] * s_glyph,
                anchor[0] + (self.camera[1] - anchor[0]) * scale[0] + offset[0],
                anchor[1] + (self.camera[2] - anchor[1]) * scale[1] + offset[1],
                self.camera[3],
            ],
        }
    }

    /// Evaluates the 3D world position of local `(lx, ly)`.
    #[inline]
    pub fn world_point(&self, lx: f32, ly: f32) -> Vec3 {
        Vec3::new(
            self.p0[0] + lx * self.ux[0] + ly * self.uy[0],
            self.p0[1] + lx * self.ux[1] + ly * self.uy[1],
            self.p0[2] + lx * self.ux[2] + ly * self.uy[2],
        )
    }

    /// Projects local `(lx, ly)` to `(screen_xy, z_view, w)` using the exact
    /// same rational map and `MIN_PERSPECTIVE_W` floor as the vertex shaders.
    #[inline]
    pub fn project_point(&self, lx: f32, ly: f32) -> ([f32; 2], f32, f32) {
        let p = self.world_point(lx, ly);
        let d = self.camera[0];
        if d > 0.0 {
            let w = (1.0 - p.z / d).max(MIN_PERSPECTIVE_W);
            let vx = self.camera[1];
            let vy = self.camera[2];
            ([vx + (p.x - vx) / w, vy + (p.y - vy) / w], p.z, w)
        } else {
            ([p.x, p.y], p.z, 1.0)
        }
    }

    /// Computes the axis-aligned screen bounding box `[x, y, w, h]` of local
    /// rectangle `[rx, ry, rw, rh]` projected through this 3D plane.
    pub fn projected_rect_aabb(&self, rx: f32, ry: f32, rw: f32, rh: f32) -> [f32; 4] {
        let corners = [(rx, ry), (rx + rw, ry), (rx + rw, ry + rh), (rx, ry + rh)];
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for (cx, cy) in corners {
            let ([sx, sy], _, _) = self.project_point(cx, cy);
            min_x = min_x.min(sx);
            min_y = min_y.min(sy);
            max_x = max_x.max(sx);
            max_y = max_y.max(sy);
        }
        [
            min_x,
            min_y,
            (max_x - min_x).max(0.0),
            (max_y - min_y).max(0.0),
        ]
    }

    /// Exact analytical backface test: returns `true` when the plane's front
    /// face (normal `ux × uy`, pointing toward `+z` at identity) faces away
    /// from the viewer (or is edge-on).
    ///
    /// Under perspective (`camera[0] > 0`), tests `dot(N, E - P0) <= 0` where
    /// `E = (vx, vy, d)` is the camera eye — matching CSS `backface-visibility:
    /// hidden` including off-center perspective rays. Under orthographic
    /// projection, reduces to `N.z <= 0`.
    #[inline]
    pub fn is_back_facing(&self) -> bool {
        let ux = Vec3::new(self.ux[0], self.ux[1], self.ux[2]);
        let uy = Vec3::new(self.uy[0], self.uy[1], self.uy[2]);
        let normal = ux.cross(uy);
        let d = self.camera[0];
        if d > 0.0 {
            let eye = Vec3::new(self.camera[1], self.camera[2], d);
            let p0 = Vec3::new(self.p0[0], self.p0[1], self.p0[2]);
            normal.dot(eye - p0) <= 0.0
        } else {
            normal.z <= 0.0
        }
    }

    /// Hashes all fields bit-exact for cache keys and deduplication.
    pub fn hash_bits<H: std::hash::Hasher>(&self, state: &mut H) {
        use std::hash::Hash;
        for v in self
            .ux
            .iter()
            .chain(&self.uy)
            .chain(&self.p0)
            .chain(&self.camera)
        {
            v.to_bits().hash(state);
        }
    }

    /// Builds the 3×3 projective homography `H` mapping a quad's centered local
    /// coordinates `(p.x, p.y, 1)` (relative to local `(center_x, center_y)`)
    /// to homogeneous screen coordinates `(X*w, Y*w, w)`.
    pub fn centered_homography(&self, center_x: f32, center_y: f32) -> Mat3 {
        let ux = Vec3::new(self.ux[0], self.ux[1], self.ux[2]);
        let uy = Vec3::new(self.uy[0], self.uy[1], self.uy[2]);
        let c = self.world_point(center_x, center_y);
        let d = self.camera[0];
        if d > 0.0 {
            let vx = self.camera[1];
            let vy = self.camera[2];
            let k = -1.0 / d;
            let wx = ux.z * k;
            let wy = uy.z * k;
            let w0 = 1.0 + c.z * k;
            Mat3::from_cols(
                Vec3::new(ux.x + vx * wx, ux.y + vy * wx, wx),
                Vec3::new(uy.x + vx * wy, uy.y + vy * wy, wy),
                Vec3::new(c.x + vx * (w0 - 1.0), c.y + vy * (w0 - 1.0), w0),
            )
        } else {
            Mat3::from_cols(
                Vec3::new(ux.x, ux.y, 0.0),
                Vec3::new(uy.x, uy.y, 0.0),
                Vec3::new(c.x, c.y, 1.0),
            )
        }
    }
}

/// GPU-ready inverse homography + target-space projected AABB for
/// `material.wgsl` backdrop masking under 3D / perspective transforms (64 bytes).
///
/// Mirrors `struct MaterialPlane3D` in `src/backend/shaders/material.wgsl`.
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct MaterialPlane3D {
    /// Column 0 of `H^-1`: `[m00, m10, m20, 0.0]`.
    pub inv_col0: [f32; 4],
    /// Column 1 of `H^-1`: `[m01, m11, m21, 0.0]`.
    pub inv_col1: [f32; 4],
    /// Column 2 of `H^-1` + active flag: `[m02, m12, m22, enabled]`.
    /// `enabled == 1.0` activates 3D unprojection in `material.wgsl`.
    pub inv_col2: [f32; 4],
    /// Target-space physical AABB `[x, y, width, height]` matching the blur
    /// capture region (the domain of `composite_uv_rect`).
    pub aabb_rect: [f32; 4],
}

impl Default for MaterialPlane3D {
    fn default() -> Self {
        Self::INACTIVE
    }
}

impl MaterialPlane3D {
    /// Disabled 3D backdrop transform (2D `material.wgsl` path).
    pub const INACTIVE: Self = Self {
        inv_col0: [0.0; 4],
        inv_col1: [0.0; 4],
        inv_col2: [0.0; 4],
        aabb_rect: [0.0; 4],
    };

    /// Builds a `MaterialPlane3D` in target physical pixel coordinates.
    ///
    /// - `plane_logical`: the quad's 3D plane in logical pixels, with local
    ///   `(0, 0)` at the quad's top-left corner and local `(size[0], size[1])`
    ///   at its bottom-right corner.
    /// - `quad_size_logical`: `[width, height]` in logical pixels.
    /// - `scale`: display scale factor (physical px / logical px).
    /// - `rtt_origin_physical`: screen physical position of the target's `(0, 0)`.
    /// - `aabb_target_physical`: target-space physical AABB `[x, y, w, h]` of
    ///   the captured blur region.
    pub fn from_plane(
        plane_logical: &PlaneTransform3D,
        quad_size_logical: [f32; 2],
        scale: f32,
        rtt_origin_physical: [f32; 2],
        aabb_target_physical: [f32; 4],
    ) -> Self {
        let phys = plane_logical
            .scaled(scale)
            .shifted_xy(-rtt_origin_physical[0], -rtt_origin_physical[1]);
        let hw = quad_size_logical[0] * scale * 0.5;
        let hh = quad_size_logical[1] * scale * 0.5;
        let h = phys.centered_homography(hw, hh);
        let det = h.determinant();
        if det.abs() <= 1e-8 || !det.is_finite() {
            // Edge-on / degenerate plane: h.z = -1 discards every fragment cleanly.
            return Self {
                inv_col0: [0.0, 0.0, 0.0, 0.0],
                inv_col1: [0.0, 0.0, 0.0, 0.0],
                inv_col2: [0.0, 0.0, -1.0, 1.0],
                aabb_rect: aabb_target_physical,
            };
        }
        let inv = h.inverse();
        Self {
            inv_col0: [inv.x_axis.x, inv.x_axis.y, inv.x_axis.z, 0.0],
            inv_col1: [inv.y_axis.x, inv.y_axis.y, inv.y_axis.z, 0.0],
            inv_col2: [inv.z_axis.x, inv.z_axis.y, inv.z_axis.z, 1.0],
            aabb_rect: aabb_target_physical,
        }
    }
}

/// Converts a quaternion `[x, y, z, w]` to a column-major 3×3 rotation matrix,
/// matching `sdf.wgsl::quat_to_mat3` exactly.
#[inline]
pub(crate) fn quat_to_mat3(q: [f32; 4]) -> Mat3 {
    let [x, y, z, w] = q;
    Mat3::from_cols(
        Vec3::new(
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + w * z),
            2.0 * (x * z - w * y),
        ),
        Vec3::new(
            2.0 * (x * y - w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + w * x),
        ),
        Vec3::new(
            2.0 * (x * z + w * y),
            2.0 * (y * z - w * x),
            1.0 - 2.0 * (x * x + y * y),
        ),
    )
}

/// Builds a node's local 3D affine transform matrix in its parent's coordinate
/// space: `T(pos + translate + origin) * R * S(scale) * T(-origin)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_node_local_mat4(
    pos: [f32; 2],
    translate: [f32; 3],
    origin_px: [f32; 3],
    rot_quat: [f32; 4],
    scale: [f32; 3],
) -> Mat4 {
    let t_to_world = Mat4::from_translation(Vec3::new(
        pos[0] + translate[0] + origin_px[0],
        pos[1] + translate[1] + origin_px[1],
        translate[2] + origin_px[2],
    ));
    let r = Mat4::from_mat3(quat_to_mat3(rot_quat));
    let s = Mat4::from_scale(Vec3::new(scale[0], scale[1], scale[2]));
    let t_from_origin =
        Mat4::from_translation(Vec3::new(-origin_px[0], -origin_px[1], -origin_px[2]));
    t_to_world * r * s * t_from_origin
}

/// Projects a local 3D transform onto the `z = 0` plane, matching CSS
/// `transform-style: flat` flattening of a child's 3D transform into its
/// parent's plane.
#[inline]
pub(crate) fn flatten_mat4_2d(m: Mat4) -> Mat4 {
    Mat4::from_cols(
        glam::Vec4::new(m.x_axis.x, m.x_axis.y, 0.0, 0.0),
        glam::Vec4::new(m.y_axis.x, m.y_axis.y, 0.0, 0.0),
        glam::Vec4::new(0.0, 0.0, 1.0, 0.0),
        glam::Vec4::new(m.w_axis.x, m.w_axis.y, 0.0, 1.0),
    )
}

/// Decomposed 3D quad parameters ready to pack into `Quad` / `QuadInstance`
/// (with `transform_origin = [0.5, 0.5]` and `FLAG_WORLD_Z_TRANSLATE`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DecomposedQuad3D {
    /// Quad top-left `[x, y]` such that `position_xy + size * 0.5 == center_xy`.
    pub position_xy: [f32; 2],
    /// World-space Z coordinate of the quad's center in logical pixels.
    pub world_z: f32,
    /// World-space rotation quaternion `[x, y, z, w]`.
    pub rotation: [f32; 4],
    /// Local XY scale factors `[sx, sy]`.
    pub scale_xy: [f32; 2],
}

/// Decomposes a 3D affine matrix `mat` (mapping local `[0..width, 0..height, 0]`
/// to world space) into the centered `(position_xy, world_z, rotation, scale_xy)`
/// form consumed by `sdf.wgsl` with `FLAG_WORLD_Z_TRANSLATE`.
pub(crate) fn decompose_plane_for_quad(mat: Mat4, width: f32, height: f32) -> DecomposedQuad3D {
    let center = mat.transform_point3(Vec3::new(width * 0.5, height * 0.5, 0.0));
    let ux = mat.x_axis.truncate();
    let uy = mat.y_axis.truncate();
    let mut sx = ux.length();
    let sy = uy.length();

    let quat = if sx > 1e-6 && sy > 1e-6 {
        let mut ex = ux / sx;
        let ey_raw = uy / sy;
        // Preserve orientation for mirrored transforms (negative scale_x).
        let mut ez = ex.cross(ey_raw);
        if ez.length_squared() > 1e-10 {
            if mat.determinant() < 0.0 {
                sx = -sx;
                ex = -ex;
                ez = -ez;
            }
            ez = ez.normalize();
            let ey = ez.cross(ex);
            Quat::from_mat3(&Mat3::from_cols(ex, ey, ez)).normalize()
        } else {
            Quat::IDENTITY
        }
    } else {
        Quat::IDENTITY
    };

    DecomposedQuad3D {
        position_xy: [center.x - width * 0.5, center.y - height * 0.5],
        world_z: center.z,
        rotation: quat.to_array(),
        scale_xy: [sx, sy],
    }
}

/// Folds a single quad's `(position, size, transform_origin, rotation, scale, translate_z)`
/// into the centered `FLAG_WORLD_Z_TRANSLATE` representation so `translate_z`
/// and `transform_origin_z` compose cleanly without changing `QuadInstance`'s layout.
pub(crate) fn fold_quad_translate_z(
    position: [f32; 2],
    size: [f32; 2],
    transform_origin: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
    translate_z: f32,
) -> ([f32; 2], f32) {
    let ox_px = transform_origin[0] * size[0];
    let oy_px = transform_origin[1] * size[1];
    let oz = transform_origin[2];
    let px = (transform_origin[0] - 0.5) * size[0];
    let py = (transform_origin[1] - 0.5) * size[1];
    let rot = quat_to_mat3(rotation);
    let offset = rot * Vec3::new(-px * scale[0], -py * scale[1], -oz);
    let center_x = position[0] + ox_px + offset.x;
    let center_y = position[1] + oy_px + offset.y;
    let center_z = oz + translate_z + offset.z;
    (
        [center_x - size[0] * 0.5, center_y - size[1] * 0.5],
        center_z,
    )
}

/// Geometry descriptor for one depth-sortable 3D plane (atom) inside a
/// `TransformStyle::Preserve3d` 3D rendering context.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Atom3D {
    /// Four corners of the atom's plane in 3D world space.
    pub corners_3d: [Vec3; 4],
    /// Centroid in 3D world space.
    pub center_3d: Vec3,
    /// Viewer-facing unit normal of the plane (oriented toward the camera eye
    /// or `+z` so `dot(normal, p - center_3d) > 0` means `p` is in front of
    /// this plane).
    pub front_normal: Vec3,
    /// Projected 2D screen AABB `[min_x, min_y, max_x, max_y]`.
    pub screen_aabb: [f32; 4],
    /// Original tree traversal index (deterministic tie-breaker).
    pub dom_order: usize,
}

impl Atom3D {
    /// Builds an `Atom3D` from a node's 3D world transform, local size, and
    /// optional perspective camera.
    pub fn from_plane(plane: &PlaneTransform3D, width: f32, height: f32, dom_order: usize) -> Self {
        let local_corners = [(0.0, 0.0), (width, 0.0), (width, height), (0.0, height)];
        let mut corners_3d = [Vec3::ZERO; 4];
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for (i, &(lx, ly)) in local_corners.iter().enumerate() {
            corners_3d[i] = plane.world_point(lx, ly);
            let ([sx, sy], _, _) = plane.project_point(lx, ly);
            min_x = min_x.min(sx);
            min_y = min_y.min(sy);
            max_x = max_x.max(sx);
            max_y = max_y.max(sy);
        }
        let center_3d = plane.world_point(width * 0.5, height * 0.5);
        let ux = Vec3::new(plane.ux[0], plane.ux[1], plane.ux[2]);
        let uy = Vec3::new(plane.uy[0], plane.uy[1], plane.uy[2]);
        let raw_normal = ux.cross(uy);
        let mut front_normal = if raw_normal.length_squared() > 1e-10 {
            raw_normal.normalize()
        } else {
            Vec3::Z
        };
        // Orient normal toward the viewer so positive signed distance always
        // means "closer to the viewer than this plane".
        let facing_dot = if plane.camera[0] > 0.0 {
            let eye = Vec3::new(plane.camera[1], plane.camera[2], plane.camera[0]);
            front_normal.dot(eye - center_3d)
        } else {
            front_normal.z
        };
        if facing_dot < 0.0 {
            front_normal = -front_normal;
        }
        Self {
            corners_3d,
            center_3d,
            front_normal,
            screen_aabb: [min_x, min_y, max_x, max_y],
            dom_order,
        }
    }
}

/// Pairwise Newell plane-side order between two overlapping 3D atoms.
/// Returns `Some(true)` if `a` must paint strictly BEFORE `b` (`a` behind `b`),
/// `Some(false)` if `b` must paint strictly BEFORE `a`, or `None` if coplanar
/// or mutually straddling.
fn newell_order(a: &Atom3D, b: &Atom3D) -> Option<bool> {
    const EPS: f32 = 1e-3;

    // Test all 4 corners of B against A's plane.
    let mut b_min_on_a = f32::INFINITY;
    let mut b_max_on_a = f32::NEG_INFINITY;
    for &p in &b.corners_3d {
        let d = a.front_normal.dot(p - a.center_3d);
        b_min_on_a = b_min_on_a.min(d);
        b_max_on_a = b_max_on_a.max(d);
    }
    if b_min_on_a >= -EPS && b_max_on_a > EPS {
        return Some(true); // B lies entirely on the viewer side of A -> A before B
    }
    if b_max_on_a <= EPS && b_min_on_a < -EPS {
        return Some(false); // B lies entirely on the far side of A -> B before A
    }

    // Test all 4 corners of A against B's plane.
    let mut a_min_on_b = f32::INFINITY;
    let mut a_max_on_b = f32::NEG_INFINITY;
    for &p in &a.corners_3d {
        let d = b.front_normal.dot(p - b.center_3d);
        a_min_on_b = a_min_on_b.min(d);
        a_max_on_b = a_max_on_b.max(d);
    }
    if a_max_on_b <= EPS && a_min_on_b < -EPS {
        return Some(true); // A lies entirely on the far side of B -> A before B
    }
    if a_min_on_b >= -EPS && a_max_on_b > EPS {
        return Some(false); // A lies entirely on the viewer side of B -> B before A
    }

    // Coplanar planes (all corners of both atoms lie on the shared plane):
    // neither is in front of the other in 3D, so preserve DOM painting order.
    // Without this edge, a coplanar child on the receding half of a tilted
    // `preserve-3d` surface has a more negative centroid Z than its parent and
    // would wrongly sort behind its parent.
    if b_min_on_a >= -EPS && b_max_on_a <= EPS && a_min_on_b >= -EPS && a_max_on_b <= EPS {
        return Some(a.dom_order < b.dom_order);
    }

    None
}

#[inline]
fn aabbs_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[2] > b[0] && a[0] < b[2] && a[3] > b[1] && a[1] < b[3]
}

/// Threshold above which `sort_3d_atoms` uses `O(N log N)` centroid depth
/// sorting rather than `O(N²)` pairwise Newell plane tests.
const NEWELL_PAIRWISE_LIMIT: usize = 256;

/// Sorts 3D plane atoms into back-to-front painter's order, returning indices
/// into `atoms`.
///
/// For `N <= 256`, combines projected 2D AABB overlap pruning with exact Newell
/// plane-side tests and Kahn's topological sort (breaking ties and any cyclic
/// overlaps by smallest `center_3d.z`, then `dom_order`). This guarantees both
/// 3D cubes/decks AND off-center floating `translate_z` badges on tilted cards
/// paint in exact visual order.
pub(crate) fn sort_3d_atoms(atoms: &[Atom3D]) -> Vec<usize> {
    let n = atoms.len();
    if n <= 1 {
        return (0..n).collect();
    }

    let cmp_fallback = |&i: &usize, &j: &usize| -> std::cmp::Ordering {
        atoms[i]
            .center_3d
            .z
            .total_cmp(&atoms[j].center_3d.z)
            .then_with(|| atoms[i].dom_order.cmp(&atoms[j].dom_order))
    };

    if n > NEWELL_PAIRWISE_LIMIT {
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(cmp_fallback);
        return order;
    }

    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut in_degree: Vec<usize> = vec![0; n];

    for i in 0..n {
        for j in (i + 1)..n {
            if !aabbs_overlap(atoms[i].screen_aabb, atoms[j].screen_aabb) {
                continue;
            }
            if let Some(i_before_j) = newell_order(&atoms[i], &atoms[j]) {
                if i_before_j {
                    adj[i].push(j);
                    in_degree[j] += 1;
                } else {
                    adj[j].push(i);
                    in_degree[i] += 1;
                }
            }
        }
    }

    let mut result = Vec::with_capacity(n);
    let mut emitted = vec![false; n];

    for _ in 0..n {
        // Pick the unemitted node with in_degree == 0 and smallest (center_z, dom_order).
        let next = (0..n)
            .filter(|&i| !emitted[i] && in_degree[i] == 0)
            .min_by(|a, b| cmp_fallback(a, b))
            .or_else(|| {
                // Rare true 3D cyclic overlap: break cycle by farthest centroid.
                (0..n)
                    .filter(|&i| !emitted[i])
                    .min_by(|a, b| cmp_fallback(a, b))
            });
        let Some(u) = next else {
            break;
        };
        emitted[u] = true;
        result.push(u);
        for &v in &adj[u] {
            in_degree[v] = in_degree[v].saturating_sub(1);
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Rotation3D;

    #[test]
    fn gpu_structs_are_64_bytes() {
        assert_eq!(std::mem::size_of::<PlaneTransform3D>(), 64);
        assert_eq!(std::mem::size_of::<MaterialPlane3D>(), 64);
    }

    #[test]
    fn quat_to_mat3_matches_glam_and_rotate_x_sign() {
        let q = Rotation3D::rotate_x(60.0).to_quaternion();
        let m = quat_to_mat3(q);
        let g = Mat3::from_quat(Quat::from_array(q).normalize());
        for c in 0..3 {
            let diff = (m.col(c) - g.col(c)).length();
            assert!(diff < 1e-5, "col {c} mismatch: {diff}");
        }
        // Top edge (0, -1, 0) recedes to negative z under rotate_x(+60).
        let top = m * Vec3::new(0.0, -1.0, 0.0);
        assert!(top.z < -0.8, "expected receding top, got {top:?}");
    }

    #[test]
    fn decompose_plane_round_trips_nested_3d_transform() {
        let parent = build_node_local_mat4(
            [100.0, 50.0],
            [0.0, 0.0, 20.0],
            [100.0, 75.0, 0.0],
            Rotation3D::rotate_y(35.0).to_quaternion(),
            [1.0, 1.0, 1.0],
        );
        let child = build_node_local_mat4(
            [20.0, 30.0],
            [0.0, 0.0, 40.0],
            [40.0, 20.0, 10.0],
            Rotation3D::rotate_x(-25.0).to_quaternion(),
            [1.2, 0.8, 1.0],
        );
        let world = parent * child;
        let (w, h) = (80.0, 40.0);
        let dec = decompose_plane_for_quad(world, w, h);

        // Check all 4 corners match world * corner to within 1e-3 px.
        let rot = quat_to_mat3(dec.rotation);
        let center = Vec3::new(
            dec.position_xy[0] + w * 0.5,
            dec.position_xy[1] + h * 0.5,
            dec.world_z,
        );
        for &(lx, ly) in &[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)] {
            let expected = world.transform_point3(Vec3::new(lx, ly, 0.0));
            let local_from_center = Vec3::new(
                (lx - w * 0.5) * dec.scale_xy[0],
                (ly - h * 0.5) * dec.scale_xy[1],
                0.0,
            );
            let actual = center + rot * local_from_center;
            assert!(
                (actual - expected).length() < 1e-3,
                "corner ({lx}, {ly}): expected {expected:?}, got {actual:?}"
            );
        }
    }

    #[test]
    fn flatten_mat4_2d_eliminates_z_translation_and_z_tilt() {
        let m = build_node_local_mat4(
            [10.0, 20.0],
            [5.0, -3.0, 80.0],
            [50.0, 25.0, 15.0],
            Rotation3D::rotate_y(45.0).to_quaternion(),
            [1.0, 1.0, 1.0],
        );
        let flat = flatten_mat4_2d(m);
        for &(lx, ly) in &[(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)] {
            let p3 = m.transform_point3(Vec3::new(lx, ly, 0.0));
            let p2 = flat.transform_point3(Vec3::new(lx, ly, 0.0));
            assert!((p2.x - p3.x).abs() < 1e-4);
            assert!((p2.y - p3.y).abs() < 1e-4);
            assert_eq!(p2.z, 0.0);
        }
    }

    #[test]
    fn backface_detection_handles_flip_and_perspective() {
        let cam = Some(PerspectiveCamera::for_rect(
            800.0,
            [0.5, 0.5],
            0.0,
            0.0,
            400.0,
            300.0,
        ));
        let front_m = build_node_local_mat4(
            [100.0, 50.0],
            [0.0; 3],
            [100.0, 100.0, 0.0],
            Rotation3D::rotate_y(40.0).to_quaternion(),
            [1.0; 3],
        );
        let back_m = build_node_local_mat4(
            [100.0, 50.0],
            [0.0; 3],
            [100.0, 100.0, 0.0],
            Rotation3D::rotate_y(140.0).to_quaternion(),
            [1.0; 3],
        );
        assert!(!PlaneTransform3D::from_mat4(front_m, cam).is_back_facing());
        assert!(PlaneTransform3D::from_mat4(back_m, cam).is_back_facing());
    }

    #[test]
    fn material_plane_3d_inverse_homography_recovers_local_coords() {
        let cam = Some(PerspectiveCamera::for_rect(
            600.0,
            [0.5, 0.5],
            0.0,
            0.0,
            400.0,
            300.0,
        ));
        let m = build_node_local_mat4(
            [100.0, 75.0],
            [0.0, 0.0, 30.0],
            [100.0, 75.0, 0.0],
            Rotation3D::euler(20.0, 35.0, 0.0).to_quaternion(),
            [1.0; 3],
        );
        let plane = PlaneTransform3D::from_mat4(m, cam);
        let size = [200.0, 150.0];
        let aabb = plane.projected_rect_aabb(0.0, 0.0, size[0], size[1]);
        let mat_plane =
            MaterialPlane3D::from_plane(&plane, size, 2.0, [0.0, 0.0], aabb.map(|v| v * 2.0));
        assert_eq!(mat_plane.inv_col2[3], 1.0);

        let inv = Mat3::from_cols(
            Vec3::new(
                mat_plane.inv_col0[0],
                mat_plane.inv_col0[1],
                mat_plane.inv_col0[2],
            ),
            Vec3::new(
                mat_plane.inv_col1[0],
                mat_plane.inv_col1[1],
                mat_plane.inv_col1[2],
            ),
            Vec3::new(
                mat_plane.inv_col2[0],
                mat_plane.inv_col2[1],
                mat_plane.inv_col2[2],
            ),
        );
        // Project a known local point and unproject it back.
        let (lx, ly) = (40.0, 110.0);
        let ([sx, sy], _, _) = plane.project_point(lx, ly);
        let h = inv * Vec3::new(sx * 2.0, sy * 2.0, 1.0);
        let recovered_x = h.x / h.z;
        let recovered_y = h.y / h.z;
        let expected_x = (lx - size[0] * 0.5) * 2.0;
        let expected_y = (ly - size[1] * 0.5) * 2.0;
        assert!(
            (recovered_x - expected_x).abs() < 1e-2,
            "{recovered_x} vs {expected_x}"
        );
        assert!(
            (recovered_y - expected_y).abs() < 1e-2,
            "{recovered_y} vs {expected_y}"
        );
    }

    #[test]
    fn sort_3d_atoms_keeps_floating_badge_above_receding_edge_of_tilted_card() {
        let cam = Some(PerspectiveCamera::for_rect(
            800.0,
            [0.5, 0.5],
            0.0,
            0.0,
            600.0,
            400.0,
        ));
        // Card tilted 45 deg around Y: its right edge recedes into negative Z.
        let card_m = build_node_local_mat4(
            [100.0, 50.0],
            [0.0, 0.0, 0.0],
            [200.0, 150.0, 0.0],
            Rotation3D::rotate_y(45.0).to_quaternion(),
            [1.0; 3],
        );
        // Badge sits near the receding right edge (local x = 300), lifted +20px in Z.
        let badge_local = build_node_local_mat4(
            [300.0, 120.0],
            [0.0, 0.0, 20.0],
            [40.0, 20.0, 0.0],
            Rotation3D::None.to_quaternion(),
            [1.0; 3],
        );
        let badge_m = card_m * badge_local;

        let card_atom =
            Atom3D::from_plane(&PlaneTransform3D::from_mat4(card_m, cam), 400.0, 300.0, 0);
        let badge_atom =
            Atom3D::from_plane(&PlaneTransform3D::from_mat4(badge_m, cam), 80.0, 40.0, 1);

        // Sanity check: naive centroid Z would get this WRONG!
        assert!(badge_atom.center_3d.z < card_atom.center_3d.z);

        // Newell topological sort MUST put card (0) BEFORE badge (1)!
        let order = sort_3d_atoms(&[card_atom, badge_atom]);
        assert_eq!(
            order,
            vec![0, 1],
            "floating badge must paint after tilted card"
        );

        // Now flip the card 180° (looking at its back): badge is behind card!
        let flipped_card_m = build_node_local_mat4(
            [100.0, 50.0],
            [0.0, 0.0, 0.0],
            [200.0, 150.0, 0.0],
            Rotation3D::rotate_y(180.0).to_quaternion(),
            [1.0; 3],
        );
        let flipped_badge_m = flipped_card_m * badge_local;
        let f_card = Atom3D::from_plane(
            &PlaneTransform3D::from_mat4(flipped_card_m, cam),
            400.0,
            300.0,
            0,
        );
        let f_badge = Atom3D::from_plane(
            &PlaneTransform3D::from_mat4(flipped_badge_m, cam),
            80.0,
            40.0,
            1,
        );
        let flipped_order = sort_3d_atoms(&[f_card, f_badge]);
        assert_eq!(
            flipped_order,
            vec![1, 0],
            "flipped badge must paint behind card"
        );
    }

    #[test]
    fn sort_3d_atoms_swaps_front_and_back_planes_on_rotation() {
        let cam = Some(PerspectiveCamera::for_rect(
            800.0,
            [0.5, 0.5],
            0.0,
            0.0,
            400.0,
            300.0,
        ));
        let make_pair = |stage_yaw: f32| {
            let stage = build_node_local_mat4(
                [100.0, 50.0],
                [0.0; 3],
                [100.0, 100.0, 0.0],
                Rotation3D::rotate_y(stage_yaw).to_quaternion(),
                [1.0; 3],
            );
            let front_local = build_node_local_mat4(
                [0.0, 0.0],
                [0.0, 0.0, 50.0],
                [100.0, 100.0, 0.0],
                Rotation3D::None.to_quaternion(),
                [1.0; 3],
            );
            let back_local = build_node_local_mat4(
                [0.0, 0.0],
                [0.0, 0.0, -50.0],
                [100.0, 100.0, 0.0],
                Rotation3D::None.to_quaternion(),
                [1.0; 3],
            );
            let a0 = Atom3D::from_plane(
                &PlaneTransform3D::from_mat4(stage * front_local, cam),
                200.0,
                200.0,
                0,
            );
            let a1 = Atom3D::from_plane(
                &PlaneTransform3D::from_mat4(stage * back_local, cam),
                200.0,
                200.0,
                1,
            );
            sort_3d_atoms(&[a0, a1])
        };

        // At 0°: back (-50, idx 1) paints before front (+50, idx 0).
        assert_eq!(make_pair(0.0), vec![1, 0]);
        // At 180°: front (+50 -> -50, idx 0) paints before back (-50 -> +50, idx 1).
        assert_eq!(make_pair(180.0), vec![0, 1]);
    }

    #[test]
    fn sort_3d_atoms_keeps_coplanar_child_above_tilted_parent_on_receding_half() {
        // Parent card tilted with rotate_x(+25°): top half recedes (z < 0).
        // A coplanar child label sits in the upper (receding) strip of the card,
        // so its centroid Z is strictly more negative than the parent's center Z.
        // Because both lie on the same plane, DOM order must keep parent before child.
        let cam = Some(PerspectiveCamera::for_rect(
            900.0,
            [0.5, 0.5],
            0.0,
            0.0,
            400.0,
            300.0,
        ));
        let rot = Rotation3D::rotate_x(25.0).to_quaternion();
        let parent_mat = build_node_local_mat4(
            [40.0, 40.0],
            [0.0, 0.0, 0.0],
            [160.0, 100.0, 0.0],
            rot,
            [1.0, 1.0, 1.0],
        );
        let child_local = build_node_local_mat4(
            [20.0, 12.0],
            [0.0, 0.0, 0.0],
            [100.0, 12.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
        );
        let parent_plane = PlaneTransform3D::from_mat4(parent_mat, cam);
        let child_plane = PlaneTransform3D::from_mat4(parent_mat * child_local, cam);
        let parent = Atom3D::from_plane(&parent_plane, 320.0, 200.0, 0);
        let child = Atom3D::from_plane(&child_plane, 200.0, 24.0, 1);

        assert!(
            child.center_3d.z < parent.center_3d.z - 5.0,
            "child on upper tilted strip must have more negative centroid Z"
        );
        let order = sort_3d_atoms(&[parent, child]);
        assert_eq!(
            order,
            vec![0, 1],
            "coplanar child on receding half of tilted parent must paint after parent"
        );
    }

    #[test]
    fn sort_3d_atoms_above_newell_limit_uses_centroid_depth() {
        let count = NEWELL_PAIRWISE_LIMIT + 16;
        let cam = Some(PerspectiveCamera::for_rect(
            1000.0,
            [0.5, 0.5],
            0.0,
            0.0,
            400.0,
            300.0,
        ));
        let atoms: Vec<Atom3D> = (0..count)
            .map(|i| {
                // Reverse Z order: higher index is deeper (more negative Z).
                let z = -(i as f32);
                let m = build_node_local_mat4(
                    [50.0, 50.0],
                    [0.0, 0.0, z],
                    [50.0, 50.0, 0.0],
                    Rotation3D::None.to_quaternion(),
                    [1.0; 3],
                );
                Atom3D::from_plane(&PlaneTransform3D::from_mat4(m, cam), 100.0, 100.0, i)
            })
            .collect();
        let order = sort_3d_atoms(&atoms);
        let expected: Vec<usize> = (0..count).rev().collect();
        assert_eq!(order, expected);
    }

    #[test]
    fn plane_shifted_text_origin_preserves_world_mapping() {
        let cam = Some(PerspectiveCamera::for_rect(
            800.0,
            [0.5, 0.5],
            0.0,
            0.0,
            400.0,
            300.0,
        ));
        let m = build_node_local_mat4(
            [100.0, 80.0],
            [0.0, 0.0, 20.0],
            [100.0, 60.0, 0.0],
            Rotation3D::rotate_y(35.0).to_quaternion(),
            [1.0; 3],
        );
        let flat_origin = [116.0, 96.0];
        let plane = PlaneTransform3D::for_text_origin(m, [16.0, 16.0], flat_origin, cam);
        let dx = -40.0;
        let dy = -25.0;
        let shifted = plane.shifted_text_origin(dx, dy);

        let before = plane.world_point(flat_origin[0] + 24.0, flat_origin[1] + 10.0);
        let after = shifted.world_point(flat_origin[0] + dx + 24.0, flat_origin[1] + dy + 10.0);
        assert!((after.x - (before.x + dx)).abs() < 1e-4);
        assert!((after.y - (before.y + dy)).abs() < 1e-4);
        assert!((after.z - before.z).abs() < 1e-4);
    }
}
