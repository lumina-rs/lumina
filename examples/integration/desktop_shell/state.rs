//! Pure window-manager state, layout geometry, occlusion pruning, and
//! closed-form spring physics for the `desktop_shell` showcase.
//!
//! Keeps every state transition and animation curve free of GPU/windowing
//! dependencies so the exact same module drives both the native `AppLoop`
//! binary and any future WebGPU host, and runs deterministically under
//! `cargo test --examples`.

use std::time::Duration;

use glam::Vec2;
use lumina::math::{Spring, Spring1D};
use lumina::{ColorScheme, GlassVariant, Transition};

/// Height of the top menu bar in logical pixels.
pub const MENU_BAR_HEIGHT: f32 = 32.0;
/// Vertical reservation at the bottom of the viewport for the floating dock.
pub const DOCK_RESERVE: f32 = 84.0;
/// Outer margin around tiled/maximized windows and snap targets.
pub const WORK_AREA_MARGIN: f32 = 12.0;
/// Gap between side-by-side tiled windows.
pub const TILE_GAP: f32 = 12.0;
/// Minimum allowed window width in logical pixels.
pub const MIN_WINDOW_WIDTH: f32 = 320.0;
/// Minimum allowed window height in logical pixels.
pub const MIN_WINDOW_HEIGHT: f32 = 220.0;
/// Screen-edge threshold in logical pixels that activates a snap zone during drag.
pub const SNAP_EDGE_THRESHOLD: f32 = 22.0;
/// Titlebar height shared by all windows.
pub const TITLEBAR_HEIGHT: f32 = 38.0;
/// Maximum number of entries retained in the Activity log stream.
pub const MAX_ACTIVITY_ENTRIES: usize = 250;

/// Granular dirty bitmask so `main.rs` can patch only the subtrees that
/// actually changed (`ViewTree::patch_subtree`) or apply pure GPU-path
/// `NodeTransform` updates without rebuilding the 250-row Activity list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirtyMask(u32);

impl DirtyMask {
    /// No structural or visual changes pending.
    pub const NONE: Self = Self(0);
    /// Full tree rebuild required (theme/scheme/glass/wallpaper preset, viewport resize, z-order change).
    pub const FULL: Self = Self(1 << 0);
    /// Only the periodic wallpaper band (`wp-periodic`) changed (`phase_px` drift).
    pub const WALLPAPER_PERIODIC: Self = Self(1 << 1);
    /// Top menu bar (`desktop-menubar`) changed.
    pub const MENUBAR: Self = Self(1 << 2);
    /// Floating dock hover tooltip (`dock-tooltip-slot`) changed.
    pub const DOCK_TOOLTIP: Self = Self(1 << 3);
    /// Under-the-Hood Compositor HUD (`compositor-hud-slot`) changed.
    pub const HUD: Self = Self(1 << 4);
    /// Snap-zone ghost preview (`snap-preview-slot`) changed.
    pub const SNAP_PREVIEW: Self = Self(1 << 5);
    /// MRU Window Switcher HUD (`switcher-hud-slot`) changed.
    pub const SWITCHER: Self = Self(1 << 6);
    /// Window background shadow/border (`{key}-bg`) changed.
    pub const WIN_CHROME_LIVE_GPU: Self = Self(1 << 7);
    /// Window background shadow/border (`{key}-bg`) changed.
    pub const WIN_CHROME_ACTIVITY: Self = Self(1 << 8);
    /// Window background shadow/border (`{key}-bg`) changed.
    pub const WIN_CHROME_INSPECTOR: Self = Self(1 << 9);
    /// Window rect or body content changed (`{key}`).
    pub const WIN_FULL_LIVE_GPU: Self = Self(1 << 10);
    /// Window rect or body content changed (`{key}`).
    pub const WIN_FULL_ACTIVITY: Self = Self(1 << 11);
    /// Window rect or body content changed (`{key}`).
    pub const WIN_FULL_INSPECTOR: Self = Self(1 << 12);
    /// Dock tile hover lift/scale `NodeTransform` changed (zero rebuild, zero layout).
    pub const DOCK_TRANSFORMS: Self = Self(1 << 13);
    /// Window/overlay scale or opacity `NodeTransform` changed (zero rebuild, zero layout).
    pub const WIN_TRANSFORMS: Self = Self(1 << 14);

    /// Returns the window-chrome dirty bit for `id`.
    pub const fn win_chrome(id: WindowId) -> Self {
        match id {
            WindowId::LiveGpu => Self::WIN_CHROME_LIVE_GPU,
            WindowId::Activity => Self::WIN_CHROME_ACTIVITY,
            WindowId::Inspector => Self::WIN_CHROME_INSPECTOR,
        }
    }

    /// Returns the full-window dirty bit for `id`.
    pub const fn win_full(id: WindowId) -> Self {
        match id {
            WindowId::LiveGpu => Self::WIN_FULL_LIVE_GPU,
            WindowId::Activity => Self::WIN_FULL_ACTIVITY,
            WindowId::Inspector => Self::WIN_FULL_INSPECTOR,
        }
    }

    /// Returns `true` when no bits are set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` when all bits in `other` are set in `self`.
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Sets all bits in `other`.
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Returns the current mask and resets `self` to [`Self::NONE`].
    pub fn take(&mut self) -> Self {
        let out = *self;
        self.0 = 0;
        out
    }

    /// Returns `true` when any bit requiring a tree rebuild or `patch_subtree` is set.
    pub const fn needs_tree_patch(self) -> bool {
        const PATCH_BITS: u32 = !(DirtyMask::DOCK_TRANSFORMS.0 | DirtyMask::WIN_TRANSFORMS.0);
        (self.0 & PATCH_BITS) != 0
    }
}

/// Stable `View::key` for each of the 4 dock tiles (`0..4`).
pub const DOCK_TILE_KEYS: [&str; 4] = [
    "dock-live-gpu",
    "dock-activity",
    "dock-inspector",
    "dock-switcher",
];

/// Identifier for each of the three windows in the desktop shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowId {
    /// Live procedural GPU viewport backed by `View::foreign_texture`.
    LiveGpu,
    /// Dense scrollable event and subsystem stream backed by `cache_scroll_content`.
    Activity,
    /// Translucent Liquid Glass appearance and physics inspector.
    Inspector,
}

impl WindowId {
    /// All windows in fixed slot order.
    pub const ALL: [Self; 3] = [Self::LiveGpu, Self::Activity, Self::Inspector];

    /// Array slot index (`0..3`).
    pub const fn index(self) -> usize {
        match self {
            Self::LiveGpu => 0,
            Self::Activity => 1,
            Self::Inspector => 2,
        }
    }

    /// Stable `View::key` for the window root, used by `NodeTransform` dragging.
    pub const fn view_key(self) -> &'static str {
        match self {
            Self::LiveGpu => "win-live-gpu",
            Self::Activity => "win-activity",
            Self::Inspector => "win-inspector",
        }
    }

    /// Stable `View::key` for the window's background/shadow/border leaf view.
    pub const fn bg_key(self) -> &'static str {
        match self {
            Self::LiveGpu => "win-live-gpu-bg",
            Self::Activity => "win-activity-bg",
            Self::Inspector => "win-inspector-bg",
        }
    }

    /// Short display title shown in the titlebar, menu bar, and switcher.
    pub const fn title(self) -> &'static str {
        match self {
            Self::LiveGpu => "Live GPU",
            Self::Activity => "Activity",
            Self::Inspector => "Inspector",
        }
    }

    /// Concise subtitle describing what compositor seam the window exercises.
    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::LiveGpu => "ForeignTextureId · Zero-copy shared device",
            Self::Activity => "cache_scroll_content · 250 rows",
            Self::Inspector => "Measured glass · Live shell controls",
        }
    }
}

/// Logical-pixel window rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowRect {
    /// Left coordinate in logical pixels.
    pub x: f32,
    /// Top coordinate in logical pixels.
    pub y: f32,
    /// Width in logical pixels.
    pub width: f32,
    /// Height in logical pixels.
    pub height: f32,
}

impl WindowRect {
    /// Constructs a new window rectangle.
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Right edge (`x + width`).
    pub fn right(self) -> f32 {
        self.x + self.width
    }

    /// Bottom edge (`y + height`).
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    /// Returns `true` when `self` completely covers `other` (used for opaque
    /// full-occlusion pruning of maximized windows).
    pub fn covers(self, other: Self) -> bool {
        const EPS: f32 = 0.5;
        self.x <= other.x + EPS
            && self.y <= other.y + EPS
            && self.right() >= other.right() - EPS
            && self.bottom() >= other.bottom() - EPS
    }

    /// Clamps size to `[MIN_WINDOW_*, work_area]` and keeps the titlebar reachable.
    pub fn clamped_to(self, viewport: (f32, f32)) -> Self {
        let work = work_area(viewport);
        let max_w = work.width.max(MIN_WINDOW_WIDTH);
        let max_h = work.height.max(MIN_WINDOW_HEIGHT);
        let width = self.width.clamp(MIN_WINDOW_WIDTH.min(max_w), max_w);
        let height = self.height.clamp(MIN_WINDOW_HEIGHT.min(max_h), max_h);

        // Keep at least 120 px of titlebar horizontally reachable and never let
        // the titlebar slide under the menu bar or off the bottom of the screen.
        let min_x = work.x - (width - 120.0).max(0.0);
        let max_x = work.right() - 120.0_f32.min(width);
        let min_y = work.y;
        let max_y = (work.bottom() - TITLEBAR_HEIGHT).max(work.y);

        Self {
            x: self.x.clamp(min_x, max_x.max(min_x)),
            y: self.y.clamp(min_y, max_y),
            width,
            height,
        }
    }
}

/// Usable desktop area between the menu bar and the floating dock.
pub fn work_area(viewport: (f32, f32)) -> WindowRect {
    let vw = viewport.0.max(640.0);
    let vh = viewport.1.max(480.0);
    WindowRect::new(
        WORK_AREA_MARGIN,
        MENU_BAR_HEIGHT + WORK_AREA_MARGIN,
        (vw - WORK_AREA_MARGIN * 2.0).max(MIN_WINDOW_WIDTH),
        (vh - MENU_BAR_HEIGHT - DOCK_RESERVE - WORK_AREA_MARGIN).max(MIN_WINDOW_HEIGHT),
    )
}

/// Active resize border/corner handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeEdge {
    /// North (top edge).
    N,
    /// South (bottom edge).
    S,
    /// East (right edge).
    E,
    /// West (left edge).
    W,
    /// North-east corner.
    NE,
    /// North-west corner.
    NW,
    /// South-east corner.
    SE,
    /// South-west corner.
    SW,
}

/// Applies a pointer delta `(dx, dy)` to `start` along `edge`, anchoring the
/// opposite edge and respecting minimum size and work-area top/bottom bounds.
pub fn apply_resize(
    start: WindowRect,
    edge: ResizeEdge,
    dx: f32,
    dy: f32,
    viewport: (f32, f32),
) -> WindowRect {
    let work = work_area(viewport);
    let mut left = start.x;
    let mut top = start.y;
    let mut right = start.right();
    let mut bottom = start.bottom();

    match edge {
        ResizeEdge::W | ResizeEdge::NW | ResizeEdge::SW => {
            left = (start.x + dx).min(right - MIN_WINDOW_WIDTH);
        }
        ResizeEdge::E | ResizeEdge::NE | ResizeEdge::SE => {
            right = (start.right() + dx).max(left + MIN_WINDOW_WIDTH);
        }
        ResizeEdge::N | ResizeEdge::S => {}
    }

    match edge {
        ResizeEdge::N | ResizeEdge::NW | ResizeEdge::NE => {
            top = (start.y + dy).clamp(work.y, bottom - MIN_WINDOW_HEIGHT);
        }
        ResizeEdge::S | ResizeEdge::SW | ResizeEdge::SE => {
            bottom = (start.bottom() + dy).max(top + MIN_WINDOW_HEIGHT);
        }
        ResizeEdge::E | ResizeEdge::W => {}
    }

    WindowRect::new(left, top, right - left, bottom - top)
}

/// Edge snap target triggered while dragging a window near screen borders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapZone {
    /// Left half of the work area.
    LeftHalf,
    /// Right half of the work area.
    RightHalf,
    /// Full work area (maximized).
    Maximize,
}

impl SnapZone {
    /// Human-readable label shown inside the snap ghost preview.
    pub const fn label(self) -> &'static str {
        match self {
            Self::LeftHalf => "Snap Left Half",
            Self::RightHalf => "Snap Right Half",
            Self::Maximize => "Maximize Window",
        }
    }
}

/// Detects whether a pointer position during a titlebar drag enters a snap zone.
pub fn detect_snap_zone(cursor_x: f32, cursor_y: f32, viewport: (f32, f32)) -> Option<SnapZone> {
    if cursor_x <= SNAP_EDGE_THRESHOLD {
        Some(SnapZone::LeftHalf)
    } else if cursor_x >= viewport.0 - SNAP_EDGE_THRESHOLD {
        Some(SnapZone::RightHalf)
    } else if cursor_y <= MENU_BAR_HEIGHT + SNAP_EDGE_THRESHOLD {
        Some(SnapZone::Maximize)
    } else {
        None
    }
}

/// Target window rect for a given [`SnapZone`].
pub fn snap_rect(zone: SnapZone, viewport: (f32, f32)) -> WindowRect {
    let work = work_area(viewport);
    let half_w = ((work.width - TILE_GAP) * 0.5).max(MIN_WINDOW_WIDTH);
    match zone {
        SnapZone::LeftHalf => WindowRect::new(work.x, work.y, half_w, work.height),
        SnapZone::RightHalf => {
            WindowRect::new(work.x + half_w + TILE_GAP, work.y, half_w, work.height)
        }
        SnapZone::Maximize => work,
    }
}

/// Color-scheme preference controlled from the Inspector or `T`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemeOverride {
    /// Follow the OS `SystemPreferences::color_scheme`.
    System,
    /// Force Light mode.
    Light,
    /// Force Dark mode.
    Dark,
}

impl SchemeOverride {
    /// Cycles `System -> Light -> Dark -> System`.
    pub const fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    /// Short label for buttons and logs.
    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

/// Material preset for glass chrome and the Inspector window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassPreset {
    /// Measured regular Liquid Glass (`GlassVariant::Regular`).
    Regular,
    /// Higher-clarity refractive glass (`GlassVariant::Clear`).
    Clear,
    /// Subtle frosted glass (`Material::glass_subtle`).
    Subtle,
    /// Solid opaque fallback (reduced-transparency preview).
    Solid,
}

impl GlassPreset {
    /// All presets in Inspector display order.
    pub const ALL: [Self; 4] = [Self::Regular, Self::Clear, Self::Subtle, Self::Solid];

    /// Short label for segmented controls.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Regular => "Regular",
            Self::Clear => "Clear",
            Self::Subtle => "Subtle",
            Self::Solid => "Solid",
        }
    }

    /// Corresponding [`GlassVariant`] when translucent.
    pub const fn glass_variant(self) -> Option<GlassVariant> {
        match self {
            Self::Regular => Some(GlassVariant::Regular),
            Self::Clear => Some(GlassVariant::Clear),
            Self::Subtle | Self::Solid => None,
        }
    }
}

/// Procedural wallpaper recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WallpaperPreset {
    /// Deep slate-indigo twilight / alabaster morning with conic architectural bands.
    Solstice,
    /// Cool oceanic slate / crisp silver with periodic linear bands.
    Meridian,
    /// Warm terracotta-amber twilight / parchment dusk built to flatter Clear glass.
    DuskStudio,
}

impl WallpaperPreset {
    /// All wallpaper presets in Inspector display order.
    pub const ALL: [Self; 3] = [Self::Solstice, Self::Meridian, Self::DuskStudio];

    /// Short display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Solstice => "Solstice",
            Self::Meridian => "Meridian",
            Self::DuskStudio => "Dusk",
        }
    }
}

/// Spring feel preset selectable from the Inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpringFeel {
    /// Tight, responsive desktop physics (slight settle, zero wobble).
    Crisp,
    /// Expressive spring with noticeable elastic bounce.
    Bouncy,
    /// Immediate/reduced-motion transitions.
    ReducedMotion,
}

impl SpringFeel {
    /// All presets in Inspector display order.
    pub const ALL: [Self; 3] = [Self::Crisp, Self::Bouncy, Self::ReducedMotion];

    /// Short display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Crisp => "Crisp",
            Self::Bouncy => "Bouncy",
            Self::ReducedMotion => "Reduced",
        }
    }
}

/// Accent category for rows in the Activity stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryAccent {
    /// Compositor / frame event.
    Compositor,
    /// Window manager / focus event.
    Window,
    /// GPU / texture event.
    Gpu,
    /// Theme / preference event.
    Theme,
}

/// One row in the Activity window's scrollable event stream.
#[derive(Debug, Clone)]
pub struct ActivityEntry {
    /// Stable `View::key` pre-formatted once at creation.
    pub row_key: String,
    /// Pre-formatted `"{tag:<5}  {message}"` display line.
    pub display_line: String,
    /// Byte length of the colored subsystem tag prefix inside `display_line`.
    pub tag_len: usize,
    /// Right-aligned metric or detail string.
    pub detail: String,
    /// Semantic color category.
    pub accent: EntryAccent,
}

impl ActivityEntry {
    fn new(
        seq: u64,
        tag: &'static str,
        message: String,
        detail: String,
        accent: EntryAccent,
    ) -> Self {
        let display_line = format!("{tag:<5}  {message}");
        let tag_len = tag.len().min(display_line.len());
        Self {
            row_key: format!("act-{seq}"),
            display_line,
            tag_len,
            detail,
            accent,
        }
    }
}

/// Active pointer gesture on a window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ActiveDrag {
    /// Zero-relayout titlebar move (`NodeTransform` offset updated per move).
    Move {
        /// Window being moved.
        id: WindowId,
        /// Pointer coordinates at drag start.
        start_cursor: [f32; 2],
        /// Current accumulated drag offset `[dx, dy]`.
        delta: [f32; 2],
        /// Logical rect when the drag began.
        origin_rect: WindowRect,
    },
    /// Live edge/corner resize.
    Resize {
        /// Window being resized.
        id: WindowId,
        /// Which edge or corner handle was grabbed.
        edge: ResizeEdge,
        /// Pointer coordinates at drag start.
        start_cursor: [f32; 2],
        /// Logical rect when the resize began.
        start_rect: WindowRect,
    },
}

/// Outcome of a pointer-move update during an active drag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DragUpdate {
    /// No active drag.
    None,
    /// Pure `NodeTransform` offset update (no Taffy relayout required unless
    /// `snap_changed` is `true` to show/hide the snap preview overlay).
    MoveTransform {
        /// Window being dragged.
        id: WindowId,
        /// Offset to apply via `ViewTree::set_node_transform_by_key`.
        offset: [f32; 2],
        /// `true` when the snap preview zone entered, changed, or exited.
        snap_changed: bool,
    },
    /// Window dimensions changed during resize (requires tree reconciliation).
    Resized,
}

/// Closed-form spring tracks animating one window's visual state.
#[derive(Debug, Clone)]
pub struct WindowSprings {
    /// Animated top-left position `(x, y)`.
    pub pos: Spring,
    /// Animated size `(width, height)`.
    pub size: Spring,
    /// Scale factor (`1.0` open, `0.86` minimized/closed).
    pub scale: Spring1D,
    /// Opacity (`1.0` visible, `0.0` minimized/closed).
    pub opacity: Spring1D,
    /// Focus weight (`1.0` active window, `0.0` background) for smooth shadows.
    pub focus: Spring1D,
}

impl WindowSprings {
    fn new_at(rect: WindowRect, focused: bool, transition: Transition) -> Self {
        Self {
            pos: Spring::new(Vec2::new(rect.x, rect.y)).configure(transition),
            size: Spring::new(Vec2::new(rect.width, rect.height)).configure(transition),
            scale: Spring1D::new(1.0).configure(transition),
            opacity: Spring1D::new(1.0).configure(transition),
            focus: Spring1D::new(if focused { 1.0 } else { 0.0 }).configure(transition),
        }
    }

    fn set_transition(&mut self, transition: Transition) {
        self.pos.transition = transition;
        self.size.transition = transition;
        self.scale.transition = transition;
        self.opacity.transition = transition;
        self.focus.transition = transition;
    }

    fn snap_rect(&mut self, rect: WindowRect) {
        self.pos.current = Vec2::new(rect.x, rect.y);
        self.pos.target = Vec2::new(rect.x, rect.y);
        self.pos.velocity = Vec2::ZERO;
        self.size.current = Vec2::new(rect.width, rect.height);
        self.size.target = Vec2::new(rect.width, rect.height);
        self.size.velocity = Vec2::ZERO;
    }

    fn target_rect(&mut self, rect: WindowRect) {
        self.pos.set_target(Vec2::new(rect.x, rect.y));
        self.size.set_target(Vec2::new(rect.width, rect.height));
    }

    /// Current animated window rect.
    pub fn current_rect(&self) -> WindowRect {
        let p = self.pos.position();
        let s = self.size.position();
        WindowRect::new(
            p.x,
            p.y,
            s.x.max(MIN_WINDOW_WIDTH * 0.5),
            s.y.max(MIN_WINDOW_HEIGHT * 0.5),
        )
    }

    /// Advances all five closed-form spring tracks by `dt` seconds.
    pub fn update(&mut self, dt: f32) -> bool {
        let a = self.pos.update(dt);
        let b = self.size.update(dt);
        let c = self.scale.update(dt);
        let d = self.opacity.update(dt);
        let e = self.focus.update(dt);
        a || b || c || d || e
    }

    /// Returns `true` if any track is still in flight.
    pub fn is_animating(&self) -> bool {
        self.pos.is_animating()
            || self.size.is_animating()
            || self.scale.is_animating()
            || self.opacity.is_animating()
            || self.focus.is_animating()
    }
}

/// Complete state for one desktop window.
#[derive(Debug, Clone)]
pub struct WindowState {
    /// Window identity.
    pub id: WindowId,
    /// Non-maximized geometry restored on unmaximize.
    pub restored_rect: WindowRect,
    /// Whether the window is currently maximized to the work area.
    pub maximized: bool,
    /// Whether the window is minimized into the dock.
    pub minimized: bool,
    /// Whether the window was closed (re-openable from the dock).
    pub closed: bool,
    /// Closed-form spring animation tracks.
    pub springs: WindowSprings,
}

impl WindowState {
    /// Target logical rect taking maximized state into account.
    pub fn target_rect(&self, viewport: (f32, f32)) -> WindowRect {
        if self.maximized {
            work_area(viewport)
        } else {
            self.restored_rect.clamped_to(viewport)
        }
    }

    /// Whether the window is open (neither minimized nor closed).
    pub fn is_open(&self) -> bool {
        !self.minimized && !self.closed
    }

    /// Whether the window should be rendered (open, or still animating out).
    pub fn should_render(&self) -> bool {
        self.is_open() || self.springs.opacity.position() > 0.01
    }

    /// Whether the window is opaque enough to fully occlude windows behind it
    /// when maximized. Inspector is translucent glass, so it never occludes.
    pub fn is_opaque_occluder(&self) -> bool {
        self.id != WindowId::Inspector && self.is_open() && !self.springs.is_animating()
    }
}

/// Full pure state of the desktop shell showcase.
#[derive(Debug, Clone)]
pub struct DesktopState {
    /// Current viewport dimensions `(width, height)` in logical pixels.
    pub viewport: (f32, f32),
    /// Window states indexed by `WindowId::index()`.
    pub windows: [WindowState; 3],
    /// Most-recently-used focus order (`mru[0]` is topmost/focused).
    pub mru: Vec<WindowId>,
    /// Hover lift springs for the 4 dock items (`LiveGpu`, `Activity`, `Inspector`, `Switcher`).
    pub dock_hover: [Spring1D; 4],
    /// Currently hovered dock item index (for tooltip display).
    pub hovered_dock: Option<usize>,
    /// Whether the `Tab` / `Alt+Tab` MRU window switcher is open.
    pub switcher_open: bool,
    /// Highlighted index into `mru` while the switcher is open.
    pub switcher_index: usize,
    /// Switcher entrance/exit opacity & scale spring.
    pub switcher_spring: Spring1D,
    /// Currently highlighted edge snap zone during a titlebar move.
    pub snap_preview: Option<SnapZone>,
    /// Snap ghost preview opacity spring.
    pub snap_preview_spring: Spring1D,
    /// Whether the Under-the-Hood Compositor HUD (`O`) is visible.
    pub hud_open: bool,
    /// Last reported damage stats `(damaged_percent, rect_count)` for HUD display.
    pub last_damage_percent: f32,
    /// Last reported damage rect count.
    pub last_damage_rects: usize,
    /// Smoothed frame duration in ms for HUD display.
    pub smoothed_frame_ms: f32,
    /// Active debug overlay mode label (populated when `debug-overlay` is enabled).
    #[cfg(feature = "debug-overlay")]
    pub debug_overlay_label: &'static str,
    /// User override for color scheme.
    pub scheme_override: SchemeOverride,
    /// OS-reported color scheme.
    pub system_scheme: ColorScheme,
    /// OS-reported reduced transparency preference.
    pub system_reduced_transparency: bool,
    /// OS-reported reduced motion preference.
    pub system_reduced_motion: bool,
    /// Selected glass material preset.
    pub glass_preset: GlassPreset,
    /// Selected wallpaper recipe.
    pub wallpaper: WallpaperPreset,
    /// Whether wallpaper `phase_px` slowly drifts over time.
    pub ambient_drift: bool,
    /// Selected spring feel preset.
    pub spring_feel: SpringFeel,
    /// Whether the Live GPU foreign-texture shader is playing.
    pub live_canvas_playing: bool,
    /// Scrollable Activity stream entries (newest at index 0).
    pub activity_log: Vec<ActivityEntry>,
    /// Monotonic counter for new Activity entries.
    next_seq: u64,
    /// Active pointer move/resize gesture, if any.
    pub active_drag: Option<ActiveDrag>,
    /// Granular dirty bitmask consumed by `main.rs` on each frame.
    pub dirty: DirtyMask,
}

impl DesktopState {
    /// Creates the default editorial triad layout for `viewport`.
    pub fn new(viewport: (f32, f32), system_scheme: ColorScheme) -> Self {
        let rects = default_triad_rects(viewport);
        let transition = transition_for(SpringFeel::Crisp, false);

        let windows = [
            WindowState {
                id: WindowId::LiveGpu,
                restored_rect: rects[0],
                maximized: false,
                minimized: false,
                closed: false,
                springs: WindowSprings::new_at(rects[0], false, transition),
            },
            WindowState {
                id: WindowId::Activity,
                restored_rect: rects[1],
                maximized: false,
                minimized: false,
                closed: false,
                springs: WindowSprings::new_at(rects[1], false, transition),
            },
            WindowState {
                id: WindowId::Inspector,
                restored_rect: rects[2],
                maximized: false,
                minimized: false,
                closed: false,
                springs: WindowSprings::new_at(rects[2], true, transition),
            },
        ];

        let dock_t = dock_transition_for(SpringFeel::Crisp, false);
        let (activity_log, next_seq) = seed_activity_log();

        Self {
            viewport,
            windows,
            // Inspector starts focused so frame 1 showcases glass overlapping
            // both the Live GPU viewport and the scrollable Activity stream.
            mru: vec![WindowId::Inspector, WindowId::Activity, WindowId::LiveGpu],
            dock_hover: [
                Spring1D::new(0.0).configure(dock_t),
                Spring1D::new(0.0).configure(dock_t),
                Spring1D::new(0.0).configure(dock_t),
                Spring1D::new(0.0).configure(dock_t),
            ],
            hovered_dock: None,
            switcher_open: false,
            switcher_index: 0,
            switcher_spring: Spring1D::new(0.0).configure(dock_t),
            snap_preview: None,
            snap_preview_spring: Spring1D::new(0.0).configure(dock_t),
            hud_open: false,
            last_damage_percent: 0.0,
            last_damage_rects: 0,
            smoothed_frame_ms: 0.0,
            #[cfg(feature = "debug-overlay")]
            debug_overlay_label: "None",
            scheme_override: SchemeOverride::System,
            system_scheme,
            system_reduced_transparency: false,
            system_reduced_motion: false,
            glass_preset: GlassPreset::Regular,
            wallpaper: WallpaperPreset::Solstice,
            ambient_drift: false,
            spring_feel: SpringFeel::Crisp,
            live_canvas_playing: true,
            activity_log,
            next_seq,
            active_drag: None,
            dirty: DirtyMask::FULL,
        }
    }

    /// Resolved color scheme after applying user override.
    pub fn effective_scheme(&self) -> ColorScheme {
        match self.scheme_override {
            SchemeOverride::System => self.system_scheme,
            SchemeOverride::Light => ColorScheme::Light,
            SchemeOverride::Dark => ColorScheme::Dark,
        }
    }

    /// Resolved reduced-transparency setting.
    pub fn effective_reduced_transparency(&self) -> bool {
        self.system_reduced_transparency || self.glass_preset == GlassPreset::Solid
    }

    /// Current spring transition for window geometry and focus.
    pub fn window_transition(&self) -> Transition {
        transition_for(self.spring_feel, self.system_reduced_motion)
    }

    /// Current spring transition for dock hover and overlays.
    pub fn dock_transition(&self) -> Transition {
        dock_transition_for(self.spring_feel, self.system_reduced_motion)
    }

    /// Applies updated OS system preferences (`ColorScheme`, reduced motion,
    /// reduced transparency). Returns `true` if any effective value changed.
    pub fn sync_system_preferences(
        &mut self,
        scheme: ColorScheme,
        reduced_transparency: bool,
        reduced_motion: bool,
    ) -> bool {
        let changed = self.system_scheme != scheme
            || self.system_reduced_transparency != reduced_transparency
            || self.system_reduced_motion != reduced_motion;
        if !changed {
            return false;
        }
        self.system_scheme = scheme;
        self.system_reduced_transparency = reduced_transparency;
        self.system_reduced_motion = reduced_motion;
        self.apply_spring_transitions();
        self.mark(DirtyMask::FULL);
        true
    }

    /// Updates viewport dimensions and reclamps windows smoothly.
    pub fn resize_viewport(&mut self, width: f32, height: f32) {
        if (self.viewport.0 - width).abs() < 0.5 && (self.viewport.1 - height).abs() < 0.5 {
            return;
        }
        self.viewport = (width.max(640.0), height.max(480.0));
        let vp = self.viewport;
        for win in &mut self.windows {
            win.restored_rect = win.restored_rect.clamped_to(vp);
            let target = win.target_rect(vp);
            win.springs.snap_rect(target);
        }
        self.mark(DirtyMask::FULL);
    }

    /// Immutable reference to a window's state.
    pub fn window(&self, id: WindowId) -> &WindowState {
        &self.windows[id.index()]
    }

    /// Mutable reference to a window's state.
    pub fn window_mut(&mut self, id: WindowId) -> &mut WindowState {
        &mut self.windows[id.index()]
    }

    /// Currently focused open window, if any.
    pub fn focused_window(&self) -> Option<WindowId> {
        self.mru
            .iter()
            .copied()
            .find(|&id| self.window(id).is_open())
    }

    /// Paint-order list from back-most (`z = 20`) to front-most (`z = 40`).
    pub fn paint_order(&self) -> impl Iterator<Item = (WindowId, f32)> + '_ {
        self.mru
            .iter()
            .rev()
            .copied()
            .enumerate()
            .map(|(idx, id)| (id, 20.0 + idx as f32 * 10.0))
    }

    /// Returns `true` when `id` is completely covered by a higher-z opaque
    /// window (typically a maximized Live GPU or Activity window), allowing
    /// the shell to prune its subtree cleanly.
    pub fn is_fully_occluded(&self, id: WindowId) -> bool {
        let target_win = self.window(id);
        if !target_win.is_open() || target_win.springs.is_animating() {
            return false;
        }
        // During an active move/resize, never hide siblings so drag reveals stay instant.
        if self.active_drag.is_some() {
            return false;
        }
        let target_rect = target_win.springs.current_rect();
        for &higher_id in &self.mru {
            if higher_id == id {
                break;
            }
            let higher = self.window(higher_id);
            if higher.is_opaque_occluder() && higher.springs.current_rect().covers(target_rect) {
                return true;
            }
        }
        false
    }

    /// Number of currently open windows pruned by full occlusion.
    pub fn occluded_count(&self) -> usize {
        WindowId::ALL
            .into_iter()
            .filter(|&id| self.is_fully_occluded(id))
            .count()
    }

    /// Whether `id` is currently changing size (active edge resize drag or
    /// size spring in motion). Used to keep `Activity` on a fast inline
    /// virtualized path during interactive sizing and re-enable
    /// `cache_scroll_content(true)` across all 250 rows once settled.
    pub fn is_window_sizing(&self, id: WindowId) -> bool {
        matches!(
            self.active_drag,
            Some(ActiveDrag::Resize { id: drag_id, .. }) if drag_id == id
        ) || self.window(id).springs.size.is_animating()
    }

    /// Whether the Live GPU foreign texture is actually visible on screen.
    pub fn is_live_gpu_visible(&self) -> bool {
        self.window(WindowId::LiveGpu).should_render() && !self.is_fully_occluded(WindowId::LiveGpu)
    }

    /// Brings `id` to the front of MRU order, restoring it if minimized/closed.
    pub fn focus(&mut self, id: WindowId) {
        let was_hidden = !self.window(id).is_open();
        let already_top = self.focused_window() == Some(id);
        self.promote_mru(id);
        let vp = self.viewport;
        {
            let win = self.window_mut(id);
            win.minimized = false;
            win.closed = false;
            let target = win.target_rect(vp);
            win.springs.target_rect(target);
            win.springs.scale.set_target(1.0);
            win.springs.opacity.set_target(1.0);
        }
        self.update_focus_springs();
        if was_hidden {
            self.push_log(
                "WM",
                format!("Restored {}", id.title()),
                "spring 1.0×".to_string(),
                EntryAccent::Window,
            );
            self.mark(DirtyMask::FULL);
        } else if !already_top {
            self.push_log(
                "WM",
                format!("Focused {}", id.title()),
                "z-order promoted".to_string(),
                EntryAccent::Window,
            );
            self.mark(DirtyMask::FULL);
        }
    }

    /// Minimizes `id` toward its dock slot, or restores it if already minimized.
    pub fn toggle_minimize(&mut self, id: WindowId) {
        if self.window(id).minimized || self.window(id).closed {
            self.focus(id);
            return;
        }
        let dock_anchor = self.dock_anchor_for(id);
        {
            let win = self.window_mut(id);
            win.minimized = true;
            win.springs.pos.set_target(dock_anchor);
            win.springs.scale.set_target(0.84);
            win.springs.opacity.set_target(0.0);
        }
        self.update_focus_springs();
        self.push_log(
            "WM",
            format!("Minimized {}", id.title()),
            "parked in dock".to_string(),
            EntryAccent::Window,
        );
        self.bump();
    }

    /// Closes/hides `id` (re-openable anytime from the dock).
    pub fn close_window(&mut self, id: WindowId) {
        if self.window(id).closed {
            return;
        }
        {
            let win = self.window_mut(id);
            win.closed = true;
            win.minimized = false;
            win.springs.scale.set_target(0.9);
            win.springs.opacity.set_target(0.0);
        }
        self.update_focus_springs();
        self.push_log(
            "WM",
            format!("Closed {}", id.title()),
            "reopen from dock".to_string(),
            EntryAccent::Window,
        );
        self.bump();
    }

    /// Toggles maximize/restore for `id` with spring rect interpolation.
    pub fn toggle_maximize(&mut self, id: WindowId) {
        self.promote_mru(id);
        let vp = self.viewport;
        let now_max = {
            let win = self.window_mut(id);
            win.minimized = false;
            win.closed = false;
            win.maximized = !win.maximized;
            let target = win.target_rect(vp);
            win.springs.target_rect(target);
            win.springs.scale.set_target(1.0);
            win.springs.opacity.set_target(1.0);
            win.maximized
        };
        self.update_focus_springs();
        self.push_log(
            "WM",
            if now_max {
                format!("Maximized {}", id.title())
            } else {
                format!("Restored {} bounds", id.title())
            },
            if now_max { "work area" } else { "floating" }.to_string(),
            EntryAccent::Window,
        );
        self.bump();
    }

    /// Dock tile click behavior: restore if hidden, focus if background,
    /// minimize if already active front window.
    pub fn dock_activate(&mut self, id: WindowId) {
        if !self.window(id).is_open() {
            self.focus(id);
        } else if self.focused_window() == Some(id) {
            self.toggle_minimize(id);
        } else {
            self.focus(id);
        }
    }

    /// Sets which dock tile (`0..4`) the pointer is hovering over.
    pub fn set_dock_hover(&mut self, hovered: Option<usize>) {
        if self.hovered_dock == hovered {
            return;
        }
        self.hovered_dock = hovered;
        for (idx, spring) in self.dock_hover.iter_mut().enumerate() {
            spring.set_target(if hovered == Some(idx) { 1.0 } else { 0.0 });
        }
        self.mark(DirtyMask::DOCK_TOOLTIP);
        self.mark(DirtyMask::DOCK_TRANSFORMS);
    }

    /// Starts a zero-relayout titlebar move gesture (`NodeTransform`).
    pub fn begin_move(&mut self, id: WindowId, cursor: [f32; 2]) {
        self.focus(id);
        let vp = self.viewport;
        let mut was_maximized = false;
        let origin_rect = {
            let win = self.window_mut(id);
            if win.maximized {
                was_maximized = true;
                // Unmaximize around the pointer horizontally so dragging out of
                // maximize feels immediate and anchored under the cursor.
                win.maximized = false;
                let restored_w = win.restored_rect.width;
                let new_x = (cursor[0] - restored_w * 0.5)
                    .clamp(WORK_AREA_MARGIN, (vp.0 - restored_w).max(WORK_AREA_MARGIN));
                win.restored_rect.x = new_x;
                win.restored_rect.y = (cursor[1] - TITLEBAR_HEIGHT * 0.5).max(work_area(vp).y);
                let clamped = win.restored_rect.clamped_to(vp);
                win.restored_rect = clamped;
                win.springs.snap_rect(clamped);
                clamped
            } else {
                let current = win.springs.current_rect();
                win.restored_rect = current;
                win.springs.snap_rect(current);
                current
            }
        };
        self.active_drag = Some(ActiveDrag::Move {
            id,
            start_cursor: cursor,
            delta: [0.0, 0.0],
            origin_rect,
        });
        self.snap_preview = None;
        self.snap_preview_spring.set_target(0.0);
        if was_maximized {
            self.mark(DirtyMask::FULL);
        }
    }

    /// Starts a live 8-way edge/corner resize gesture.
    pub fn begin_resize(&mut self, id: WindowId, edge: ResizeEdge, cursor: [f32; 2]) {
        self.focus(id);
        let start_rect = {
            let win = self.window_mut(id);
            if win.maximized {
                return;
            }
            let current = win.springs.current_rect();
            win.restored_rect = current;
            win.springs.snap_rect(current);
            current
        };
        self.active_drag = Some(ActiveDrag::Resize {
            id,
            edge,
            start_cursor: cursor,
            start_rect,
        });
    }

    /// Advances an active move or resize gesture with a new pointer position.
    pub fn update_drag(&mut self, cursor: [f32; 2]) -> DragUpdate {
        let Some(drag) = self.active_drag else {
            return DragUpdate::None;
        };
        match drag {
            ActiveDrag::Move {
                id,
                start_cursor,
                origin_rect,
                ..
            } => {
                let dx = cursor[0] - start_cursor[0];
                let min_dy = work_area(self.viewport).y - origin_rect.y;
                let dy = (cursor[1] - start_cursor[1]).max(min_dy);
                self.active_drag = Some(ActiveDrag::Move {
                    id,
                    start_cursor,
                    delta: [dx, dy],
                    origin_rect,
                });
                let next_snap = detect_snap_zone(cursor[0], cursor[1], self.viewport);
                let snap_changed = next_snap != self.snap_preview;
                if snap_changed {
                    self.snap_preview = next_snap;
                    self.snap_preview_spring.set_target(if next_snap.is_some() {
                        1.0
                    } else {
                        0.0
                    });
                    self.mark(DirtyMask::SNAP_PREVIEW);
                    self.mark(DirtyMask::WIN_TRANSFORMS);
                }
                DragUpdate::MoveTransform {
                    id,
                    offset: [dx, dy],
                    snap_changed,
                }
            }
            ActiveDrag::Resize {
                id,
                edge,
                start_cursor,
                start_rect,
            } => {
                let dx = cursor[0] - start_cursor[0];
                let dy = cursor[1] - start_cursor[1];
                let next = apply_resize(start_rect, edge, dx, dy, self.viewport);
                let win = self.window_mut(id);
                win.restored_rect = next;
                win.springs.snap_rect(next);
                self.mark(DirtyMask::win_full(id));
                DragUpdate::Resized
            }
        }
    }

    /// Commits the active move/resize gesture and returns the moved window id
    /// if a `NodeTransform` needs to be cleared back to identity.
    pub fn end_drag(&mut self) -> Option<WindowId> {
        let drag = self.active_drag.take()?;
        let vp = self.viewport;
        match drag {
            ActiveDrag::Move {
                id,
                delta,
                origin_rect,
                ..
            } => {
                let snap = self.snap_preview.take();
                self.snap_preview_spring.set_target(0.0);
                let moved_rect = WindowRect::new(
                    origin_rect.x + delta[0],
                    origin_rect.y + delta[1],
                    origin_rect.width,
                    origin_rect.height,
                )
                .clamped_to(vp);

                if let Some(zone) = snap {
                    let target = snap_rect(zone, vp);
                    {
                        let win = self.window_mut(id);
                        // Start the spring from where the user dropped the window
                        // so the snap glides smoothly from the drop point.
                        win.springs.snap_rect(moved_rect);
                        if zone == SnapZone::Maximize {
                            win.maximized = true;
                        } else {
                            win.maximized = false;
                            win.restored_rect = target;
                        }
                        win.springs.target_rect(target);
                    }
                    self.push_log(
                        "WM",
                        format!("{} → {}", id.title(), zone.label()),
                        format!("{:.0}×{:.0}", target.width, target.height),
                        EntryAccent::Window,
                    );
                    self.mark(DirtyMask::FULL);
                } else {
                    {
                        let win = self.window_mut(id);
                        win.restored_rect = moved_rect;
                        win.springs.snap_rect(moved_rect);
                    }
                    if delta[0].hypot(delta[1]) > 4.0 {
                        self.push_log(
                            "WM",
                            format!("Moved {}", id.title()),
                            format!("({:.0}, {:.0})", moved_rect.x, moved_rect.y),
                            EntryAccent::Window,
                        );
                        self.mark(DirtyMask::WIN_FULL_ACTIVITY);
                    }
                    self.mark(DirtyMask::win_full(id));
                    self.mark(DirtyMask::SNAP_PREVIEW);
                }
                Some(id)
            }
            ActiveDrag::Resize { id, .. } => {
                let rect = self.window(id).restored_rect;
                self.push_log(
                    "WM",
                    format!("Resized {}", id.title()),
                    format!("{:.0}×{:.0}", rect.width, rect.height),
                    EntryAccent::Window,
                );
                self.mark(DirtyMask::win_full(id));
                self.mark(DirtyMask::WIN_FULL_ACTIVITY);
                None
            }
        }
    }

    /// Arranges all three windows in a clean diagonal cascade.
    pub fn cascade_windows(&mut self) {
        let work = work_area(self.viewport);
        let w = (work.width * 0.44).clamp(MIN_WINDOW_WIDTH, 520.0);
        let h = (work.height * 0.56).clamp(MIN_WINDOW_HEIGHT, 440.0);
        let step_x = 56.0;
        let step_y = 44.0;
        let base_x = work.x + 48.0;
        let base_y = work.y + 24.0;
        let vp = self.viewport;

        for (i, id) in WindowId::ALL.into_iter().enumerate() {
            let rect =
                WindowRect::new(base_x + i as f32 * step_x, base_y + i as f32 * step_y, w, h)
                    .clamped_to(vp);
            let win = self.window_mut(id);
            win.minimized = false;
            win.closed = false;
            win.maximized = false;
            win.restored_rect = rect;
            win.springs.target_rect(rect);
            win.springs.scale.set_target(1.0);
            win.springs.opacity.set_target(1.0);
        }
        self.mru = vec![WindowId::Inspector, WindowId::Activity, WindowId::LiveGpu];
        self.update_focus_springs();
        self.push_log(
            "WM",
            "Cascaded all windows".to_string(),
            "3 windows".to_string(),
            EntryAccent::Window,
        );
        self.bump();
    }

    /// Tiles the three windows cleanly across the work area (Live GPU top-left,
    /// Inspector bottom-left, Activity full right column).
    pub fn tile_windows(&mut self) {
        let work = work_area(self.viewport);
        let left_w = ((work.width - TILE_GAP) * 0.52).max(MIN_WINDOW_WIDTH);
        let right_w = (work.width - left_w - TILE_GAP).max(MIN_WINDOW_WIDTH);
        let top_h = ((work.height - TILE_GAP) * 0.48).max(MIN_WINDOW_HEIGHT);
        let bot_h = (work.height - top_h - TILE_GAP).max(MIN_WINDOW_HEIGHT);
        let vp = self.viewport;

        let targets = [
            (
                WindowId::LiveGpu,
                WindowRect::new(work.x, work.y, left_w, top_h),
            ),
            (
                WindowId::Inspector,
                WindowRect::new(work.x, work.y + top_h + TILE_GAP, left_w, bot_h),
            ),
            (
                WindowId::Activity,
                WindowRect::new(work.x + left_w + TILE_GAP, work.y, right_w, work.height),
            ),
        ];

        for (id, rect) in targets {
            let clamped = rect.clamped_to(vp);
            let win = self.window_mut(id);
            win.minimized = false;
            win.closed = false;
            win.maximized = false;
            win.restored_rect = clamped;
            win.springs.target_rect(clamped);
            win.springs.scale.set_target(1.0);
            win.springs.opacity.set_target(1.0);
        }
        self.update_focus_springs();
        self.push_log(
            "WM",
            "Tiled workspace grid".to_string(),
            "2+1 split".to_string(),
            EntryAccent::Window,
        );
        self.bump();
    }

    /// Resets all windows to the default editorial triad.
    pub fn reset_layout(&mut self) {
        let vp = self.viewport;
        let rects = default_triad_rects(vp);
        for (id, rect) in WindowId::ALL.into_iter().zip(rects) {
            let win = self.window_mut(id);
            win.minimized = false;
            win.closed = false;
            win.maximized = false;
            win.restored_rect = rect;
            win.springs.target_rect(rect);
            win.springs.scale.set_target(1.0);
            win.springs.opacity.set_target(1.0);
        }
        self.mru = vec![WindowId::Inspector, WindowId::Activity, WindowId::LiveGpu];
        self.update_focus_springs();
        self.push_log(
            "WM",
            "Reset workspace layout".to_string(),
            "editorial triad".to_string(),
            EntryAccent::Window,
        );
        self.bump();
    }

    /// Opens the MRU switcher (selecting the previous window) or advances the
    /// selection if already open.
    pub fn open_or_cycle_switcher(&mut self) {
        if !self.switcher_open {
            self.switcher_open = true;
            self.switcher_index = if self.mru.len() > 1 { 1 } else { 0 };
            self.switcher_spring.set_target(1.0);
        } else if !self.mru.is_empty() {
            self.switcher_index = (self.switcher_index + 1) % self.mru.len();
        }
        self.mark(DirtyMask::SWITCHER);
        self.mark(DirtyMask::WIN_TRANSFORMS);
    }

    /// Commits the highlighted MRU window and closes the switcher HUD.
    pub fn commit_switcher(&mut self) {
        if !self.switcher_open {
            return;
        }
        let picked = self.mru.get(self.switcher_index).copied();
        self.switcher_open = false;
        self.switcher_spring.set_target(0.0);
        self.mark(DirtyMask::SWITCHER);
        self.mark(DirtyMask::WIN_TRANSFORMS);
        if let Some(id) = picked {
            self.focus(id);
        }
    }

    /// Dismisses the switcher HUD without changing focus.
    pub fn dismiss_switcher(&mut self) {
        if !self.switcher_open {
            return;
        }
        self.switcher_open = false;
        self.switcher_spring.set_target(0.0);
        self.mark(DirtyMask::SWITCHER);
        self.mark(DirtyMask::WIN_TRANSFORMS);
    }

    /// Toggles the Under-the-Hood Compositor HUD (`O`).
    pub fn toggle_hud(&mut self) {
        self.hud_open = !self.hud_open;
        self.push_log(
            "COMP",
            if self.hud_open {
                "Opened compositor HUD".to_string()
            } else {
                "Hidden compositor HUD".to_string()
            },
            "damage + pacing".to_string(),
            EntryAccent::Compositor,
        );
        self.mark(DirtyMask::HUD);
        self.mark(DirtyMask::MENUBAR);
        self.mark(DirtyMask::WIN_FULL_ACTIVITY);
    }

    /// Sets the color scheme override.
    pub fn set_scheme_override(&mut self, next: SchemeOverride) {
        if self.scheme_override == next {
            return;
        }
        self.scheme_override = next;
        self.push_log(
            "STYLE",
            format!("Color scheme → {}", next.label()),
            format!("{:?}", self.effective_scheme()),
            EntryAccent::Theme,
        );
        self.mark(DirtyMask::FULL);
    }

    /// Cycles color scheme override (`T`).
    pub fn cycle_scheme(&mut self) {
        let next = self.scheme_override.next();
        self.set_scheme_override(next);
    }

    /// Sets the glass material preset.
    pub fn set_glass_preset(&mut self, preset: GlassPreset) {
        if self.glass_preset == preset {
            return;
        }
        self.glass_preset = preset;
        self.push_log(
            "STYLE",
            format!("Glass material → {}", preset.label()),
            "measured fit".to_string(),
            EntryAccent::Theme,
        );
        self.mark(DirtyMask::FULL);
    }

    /// Sets the procedural wallpaper preset.
    pub fn set_wallpaper(&mut self, preset: WallpaperPreset) {
        if self.wallpaper == preset {
            return;
        }
        self.wallpaper = preset;
        self.push_log(
            "STYLE",
            format!("Wallpaper → {}", preset.label()),
            "Gradient::period_px".to_string(),
            EntryAccent::Theme,
        );
        self.mark(DirtyMask::FULL);
    }

    /// Toggles ambient wallpaper drift.
    pub fn toggle_ambient_drift(&mut self) {
        self.ambient_drift = !self.ambient_drift;
        self.push_log(
            "COMP",
            format!(
                "Ambient drift {}",
                if self.ambient_drift { "on" } else { "off" }
            ),
            if self.ambient_drift {
                "phase_px active"
            } else {
                "idle zero-redraw"
            }
            .to_string(),
            EntryAccent::Compositor,
        );
        self.mark(DirtyMask::WIN_FULL_INSPECTOR);
        self.mark(DirtyMask::WIN_FULL_ACTIVITY);
        self.mark(DirtyMask::MENUBAR);
    }

    /// Sets the spring feel preset and updates every spring track's transition.
    pub fn set_spring_feel(&mut self, feel: SpringFeel) {
        if self.spring_feel == feel {
            return;
        }
        self.spring_feel = feel;
        self.apply_spring_transitions();
        self.push_log(
            "WM",
            format!("Spring physics → {}", feel.label()),
            "closed-form exact".to_string(),
            EntryAccent::Window,
        );
        self.mark(DirtyMask::WIN_FULL_INSPECTOR);
        self.mark(DirtyMask::WIN_FULL_ACTIVITY);
    }

    /// Toggles Play/Pause on the Live GPU foreign texture.
    pub fn toggle_live_canvas(&mut self) {
        self.live_canvas_playing = !self.live_canvas_playing;
        self.push_log(
            "GPU",
            if self.live_canvas_playing {
                "Resumed Live GPU canvas".to_string()
            } else {
                "Paused Live GPU canvas".to_string()
            },
            if self.live_canvas_playing {
                "60–120 Hz"
            } else {
                "idle sleep"
            }
            .to_string(),
            EntryAccent::Gpu,
        );
        self.mark(DirtyMask::WIN_FULL_LIVE_GPU);
        self.mark(DirtyMask::WIN_FULL_INSPECTOR);
        self.mark(DirtyMask::WIN_FULL_ACTIVITY);
        self.mark(DirtyMask::MENUBAR);
    }

    /// Records the latest compositor damage stats for the HUD readout.
    pub fn record_telemetry(&mut self, damaged_percent: f32, damage_rects: usize, dt_sec: f32) {
        self.last_damage_percent = damaged_percent;
        self.last_damage_rects = damage_rects;
        if dt_sec > 0.0 && dt_sec < 0.25 {
            let ms = dt_sec * 1000.0;
            self.smoothed_frame_ms = if self.smoothed_frame_ms == 0.0 {
                ms
            } else {
                self.smoothed_frame_ms * 0.85 + ms * 0.15
            };
        }
        if self.hud_open {
            self.mark(DirtyMask::HUD);
        }
    }

    /// Steps every spring track by `dt` seconds and marks only the exact
    /// minimal [`DirtyMask`] bits affected by springs still in flight.
    pub fn step(&mut self, dt: f32) -> bool {
        if dt <= 0.0 || !dt.is_finite() {
            return false;
        }
        let mut moved = false;
        let mut new_dirty = DirtyMask::NONE;

        for win in &mut self.windows {
            let geom_anim = win.springs.pos.is_animating() || win.springs.size.is_animating();
            let xform_anim = win.springs.scale.is_animating() || win.springs.opacity.is_animating();
            let focus_anim = win.springs.focus.is_animating();

            if !(geom_anim || xform_anim || focus_anim) {
                continue;
            }
            let was_rendering = win.should_render();
            win.springs.update(dt);
            moved = true;

            let now_rendering = win.should_render();
            if was_rendering != now_rendering {
                new_dirty.insert(DirtyMask::FULL);
            } else {
                if geom_anim {
                    new_dirty.insert(DirtyMask::win_full(win.id));
                }
                if xform_anim {
                    new_dirty.insert(DirtyMask::WIN_TRANSFORMS);
                }
                if focus_anim && !geom_anim {
                    new_dirty.insert(DirtyMask::win_chrome(win.id));
                }
            }
        }

        let mut dock_moved = false;
        for s in &mut self.dock_hover {
            if s.is_animating() {
                s.update(dt);
                dock_moved = true;
            }
        }
        if dock_moved {
            moved = true;
            new_dirty.insert(DirtyMask::DOCK_TRANSFORMS);
        }

        if self.switcher_spring.is_animating() {
            let was_vis = self.switcher_open || self.switcher_spring.position() > 0.02;
            self.switcher_spring.update(dt);
            let now_vis = self.switcher_open || self.switcher_spring.position() > 0.02;
            moved = true;
            new_dirty.insert(DirtyMask::WIN_TRANSFORMS);
            if was_vis != now_vis {
                new_dirty.insert(DirtyMask::SWITCHER);
            }
        }
        if self.snap_preview_spring.is_animating() {
            self.snap_preview_spring.update(dt);
            moved = true;
            new_dirty.insert(DirtyMask::WIN_TRANSFORMS);
        }

        if !new_dirty.is_empty() {
            self.dirty.insert(new_dirty);
        }
        moved
    }

    /// Returns `true` if any spring track is still in motion.
    pub fn has_active_springs(&self) -> bool {
        self.windows.iter().any(|w| w.springs.is_animating())
            || self.dock_hover.iter().any(Spring1D::is_animating)
            || self.switcher_spring.is_animating()
            || self.snap_preview_spring.is_animating()
    }

    /// Whether `App::is_animating` should request continuous paced frames.
    /// Drops to `false` (0 CPU / 0 GPU wakeups) when all springs are settled,
    /// ambient drift is off, and Live GPU is either paused or not visible.
    pub fn needs_animation(&self) -> bool {
        self.has_active_springs()
            || (self.live_canvas_playing && self.is_live_gpu_visible())
            || self.ambient_drift
    }

    fn promote_mru(&mut self, id: WindowId) {
        self.mru.retain(|&w| w != id);
        self.mru.insert(0, id);
    }

    fn update_focus_springs(&mut self) {
        let focused = self.focused_window();
        for win in &mut self.windows {
            let target = if focused == Some(win.id) { 1.0 } else { 0.0 };
            win.springs.focus.set_target(target);
        }
    }

    fn apply_spring_transitions(&mut self) {
        let wt = self.window_transition();
        let dt = self.dock_transition();
        for win in &mut self.windows {
            win.springs.set_transition(wt);
        }
        for s in &mut self.dock_hover {
            s.transition = dt;
        }
        self.switcher_spring.transition = dt;
        self.snap_preview_spring.transition = dt;
    }

    fn dock_anchor_for(&self, id: WindowId) -> Vec2 {
        let center_x = self.viewport.0 * 0.5;
        let offset = (id.index() as f32 - 1.5) * 62.0;
        let win = self.window(id);
        Vec2::new(
            center_x + offset - win.restored_rect.width * 0.5,
            self.viewport.1 - DOCK_RESERVE * 0.6,
        )
    }

    fn push_log(
        &mut self,
        tag: &'static str,
        message: String,
        detail: String,
        accent: EntryAccent,
    ) {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        self.activity_log
            .insert(0, ActivityEntry::new(seq, tag, message, detail, accent));
        if self.activity_log.len() > MAX_ACTIVITY_ENTRIES {
            self.activity_log.truncate(MAX_ACTIVITY_ENTRIES);
        }
    }

    /// Marks `mask` dirty for the next frame's surgical update pass.
    pub fn mark(&mut self, mask: DirtyMask) {
        self.dirty.insert(mask);
    }

    fn bump(&mut self) {
        self.dirty.insert(DirtyMask::FULL);
    }
}

/// Editorial triad layout: Live GPU top-left, Activity right, Inspector
/// bottom-center intentionally overlapping both edges so Liquid Glass refracts
/// live GPU content and blurred text immediately on frame 1 while keeping
/// `Live GPU`'s foreign texture and `Inspector` cleanly disjoint from the
/// Menu Bar and Floating Dock backdrop-capture halos.
pub fn default_triad_rects(viewport: (f32, f32)) -> [WindowRect; 3] {
    let work = work_area(viewport);
    // Live GPU starts at `work.y + 34` (y = 78, so its foreign texture starts
    // at y = 116, cleanly below Menu Bar's 111.5px edge-band + blur halo).
    let live_w = (work.width * 0.38).clamp(MIN_WINDOW_WIDTH, 470.0);
    let live_h = (work.height * 0.50).clamp(MIN_WINDOW_HEIGHT, 330.0);
    let live = WindowRect::new(work.x + 48.0, work.y + 34.0, live_w, live_h).clamped_to(viewport);

    let act_w = (work.width * 0.39).clamp(MIN_WINDOW_WIDTH, 490.0);
    let act_h = (work.height * 0.83).clamp(MIN_WINDOW_HEIGHT, 556.0);
    let act_x = (work.right() - act_w - 40.0).max(work.x + 120.0);
    let act = WindowRect::new(act_x, work.y + 26.0, act_w, act_h).clamped_to(viewport);

    // Positioned to straddle BOTH the bottom-right of Live GPU AND the left
    // edge of Activity so frame 1 shows Liquid Glass refracting live GPU
    // shader pixels and blurred Activity text simultaneously, while ending
    // cleanly above the Floating Dock's upward backdrop-capture halo.
    let insp_w = (work.width * 0.32).clamp(MIN_WINDOW_WIDTH, 396.0);
    let insp_h = (work.height * 0.54).clamp(MIN_WINDOW_HEIGHT, 360.0);
    let insp_x = (act.x - insp_w + 80.0)
        .max(live.x + live.width * 0.48)
        .min(work.right() - insp_w - 20.0);
    let insp_y = (work.bottom() - insp_h - 110.0).max(work.y + 180.0);
    let insp = WindowRect::new(insp_x, insp_y, insp_w, insp_h).clamped_to(viewport);

    [live, act, insp]
}

fn transition_for(feel: SpringFeel, system_reduced_motion: bool) -> Transition {
    if system_reduced_motion {
        return Transition::INSTANT;
    }
    match feel {
        SpringFeel::Crisp => Transition::spring(Duration::from_millis(280), 0.08),
        SpringFeel::Bouncy => Transition::spring(Duration::from_millis(380), 0.32),
        SpringFeel::ReducedMotion => Transition::INSTANT,
    }
}

fn dock_transition_for(feel: SpringFeel, system_reduced_motion: bool) -> Transition {
    if system_reduced_motion {
        return Transition::INSTANT;
    }
    match feel {
        SpringFeel::Crisp => Transition::spring(Duration::from_millis(190), 0.14),
        SpringFeel::Bouncy => Transition::spring(Duration::from_millis(260), 0.36),
        SpringFeel::ReducedMotion => Transition::INSTANT,
    }
}

fn seed_activity_log() -> (Vec<ActivityEntry>, u64) {
    const TEMPLATES: [(&str, &str, &str, EntryAccent); 12] = [
        (
            "COMP",
            "SceneCache hit · subtree skipped",
            "0.05 ms",
            EntryAccent::Compositor,
        ),
        (
            "GPU",
            "ForeignTextureId bound zero-copy",
            "0 copies",
            EntryAccent::Gpu,
        ),
        (
            "COMP",
            "DualFilter backdrop pool ready",
            "4 / 8 slots",
            EntryAccent::Compositor,
        ),
        (
            "STYLE",
            "Measured glass fit (Regular)",
            "sRGB blur",
            EntryAccent::Theme,
        ),
        (
            "WM",
            "Scroll RTT cached for Activity",
            "250 rows",
            EntryAccent::Window,
        ),
        (
            "GPU",
            "SDF quad batch submitted",
            "1 draw call",
            EntryAccent::Gpu,
        ),
        (
            "COMP",
            "Z-band text under glass active",
            "3 bands",
            EntryAccent::Compositor,
        ),
        (
            "STYLE",
            "System preferences synced",
            "live",
            EntryAccent::Theme,
        ),
        (
            "WM",
            "NodeTransform titlebar drag",
            "0 relayout",
            EntryAccent::Window,
        ),
        (
            "GPU",
            "Glyph atlas subpixel-snapped",
            "Inter 4.0",
            EntryAccent::Gpu,
        ),
        (
            "COMP",
            "DamageTracker scissor armed",
            "dirty rects",
            EntryAccent::Compositor,
        ),
        (
            "WM",
            "Exact closed-form springs",
            "20–240 Hz",
            EntryAccent::Window,
        ),
    ];

    let total: u64 = MAX_ACTIVITY_ENTRIES as u64;
    let mut entries = Vec::with_capacity(total as usize);
    for i in 0..total {
        let seq = total - i;
        let (tag, msg, detail, accent) = TEMPLATES[(i as usize) % TEMPLATES.len()];
        let detail = if i < 12 {
            detail.to_string()
        } else {
            format!("#{seq:04} · {detail}")
        };
        entries.push(ActivityEntry::new(
            seq,
            tag,
            msg.to_string(),
            detail,
            accent,
        ));
    }
    (entries, total + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mru_focus_and_minimize_fallback() {
        let mut s = DesktopState::new((1280.0, 800.0), ColorScheme::Dark);
        assert_eq!(s.focused_window(), Some(WindowId::Inspector));

        s.focus(WindowId::LiveGpu);
        assert_eq!(s.focused_window(), Some(WindowId::LiveGpu));
        assert_eq!(s.mru[0], WindowId::LiveGpu);

        // Minimizing the active window falls focus back to the next open MRU window.
        s.toggle_minimize(WindowId::LiveGpu);
        assert!(s.window(WindowId::LiveGpu).minimized);
        assert_eq!(s.focused_window(), Some(WindowId::Inspector));

        // Activating its dock tile restores and re-focuses it.
        s.dock_activate(WindowId::LiveGpu);
        assert!(!s.window(WindowId::LiveGpu).minimized);
        assert_eq!(s.focused_window(), Some(WindowId::LiveGpu));
    }

    #[test]
    fn resize_anchors_opposite_edge_and_enforces_minimums() {
        let vp = (1280.0, 800.0);
        let start = WindowRect::new(200.0, 120.0, 400.0, 300.0);

        // Pulling NW way past SE must clamp width/height without drifting SE.
        let shrunk = apply_resize(start, ResizeEdge::NW, 500.0, 500.0, vp);
        assert_eq!(shrunk.width, MIN_WINDOW_WIDTH);
        assert_eq!(shrunk.height, MIN_WINDOW_HEIGHT);
        assert!((shrunk.right() - start.right()).abs() < 1e-4);
        assert!((shrunk.bottom() - start.bottom()).abs() < 1e-4);

        // Pulling N above the menu bar stops cleanly at work_area().y.
        let top_clamped = apply_resize(start, ResizeEdge::N, 0.0, -500.0, vp);
        assert_eq!(top_clamped.y, work_area(vp).y);
        assert!((top_clamped.bottom() - start.bottom()).abs() < 1e-4);
    }

    #[test]
    fn snap_zones_detect_and_tile_cleanly() {
        let vp = (1280.0, 800.0);
        assert_eq!(detect_snap_zone(10.0, 400.0, vp), Some(SnapZone::LeftHalf));
        assert_eq!(
            detect_snap_zone(1270.0, 400.0, vp),
            Some(SnapZone::RightHalf)
        );
        assert_eq!(detect_snap_zone(640.0, 40.0, vp), Some(SnapZone::Maximize));
        assert_eq!(detect_snap_zone(640.0, 400.0, vp), None);

        let left = snap_rect(SnapZone::LeftHalf, vp);
        let right = snap_rect(SnapZone::RightHalf, vp);
        assert!((right.x - left.right() - TILE_GAP).abs() < 1e-3);
        assert_eq!(left.height, work_area(vp).height);
    }

    #[test]
    fn maximized_opaque_window_occludes_siblings_but_glass_inspector_does_not() {
        let mut s = DesktopState::new((1280.0, 800.0), ColorScheme::Dark);
        // Settled floating triad has zero fully occluded windows.
        assert_eq!(s.occluded_count(), 0);

        // Maximizing opaque Activity (and settling springs) occludes both behind it.
        s.set_spring_feel(SpringFeel::ReducedMotion);
        s.toggle_maximize(WindowId::Activity);
        s.step(1.0 / 60.0);
        assert!(s.is_fully_occluded(WindowId::Inspector));
        assert!(s.is_fully_occluded(WindowId::LiveGpu));
        assert_eq!(s.occluded_count(), 2);

        // Maximizing translucent Inspector does NOT mark behind windows occluded.
        s.toggle_maximize(WindowId::Inspector);
        s.step(1.0 / 60.0);
        assert!(!s.is_fully_occluded(WindowId::Activity));
    }

    #[test]
    fn closed_form_springs_match_across_framerates() {
        let rates = [20_u32, 30, 60, 120, 240];
        let mut snapshots: Vec<(WindowRect, f32)> = Vec::new();

        for fps in rates {
            let mut s = DesktopState::new((1280.0, 800.0), ColorScheme::Dark);
            s.set_spring_feel(SpringFeel::Bouncy);
            s.toggle_maximize(WindowId::Activity);

            // Advance exactly 0.20 s (exact integer frames at 20/30/60/120/240 fps:
            // 4, 6, 12, 24, 48 steps) so every rate samples the exact same instant.
            let dt = 1.0 / fps as f32;
            let steps = (fps / 5) as usize;
            for _ in 0..steps {
                s.step(dt);
            }
            let win = s.window(WindowId::Activity);
            snapshots.push((win.springs.current_rect(), win.springs.focus.position()));
        }

        let (ref_rect, ref_focus) = snapshots[0];
        for (i, &(rect, focus)) in snapshots.iter().enumerate().skip(1) {
            assert!(
                (rect.x - ref_rect.x).abs() < 0.05
                    && (rect.y - ref_rect.y).abs() < 0.05
                    && (rect.width - ref_rect.width).abs() < 0.05
                    && (rect.height - ref_rect.height).abs() < 0.05,
                "fps {} diverged from 20 fps: {:?} vs {:?}",
                rates[i],
                rect,
                ref_rect
            );
            assert!(
                (focus - ref_focus).abs() < 1e-3,
                "focus spring at fps {} diverged: {} vs {}",
                rates[i],
                focus,
                ref_focus
            );
        }
    }

    #[test]
    fn idle_suppression_stops_animation_when_settled_and_paused() {
        let mut s = DesktopState::new((1280.0, 800.0), ColorScheme::Dark);
        assert!(s.needs_animation()); // Live GPU canvas playing

        s.toggle_live_canvas();
        assert!(!s.needs_animation()); // Springs at rest, drift off, canvas paused

        // Focusing another window wakes springs, which settle cleanly to idle.
        s.focus(WindowId::Activity);
        assert!(s.needs_animation());
        for _ in 0..180 {
            s.step(1.0 / 60.0);
        }
        assert!(!s.has_active_springs());
        assert!(!s.needs_animation());
    }

    #[test]
    fn move_drag_uses_node_transform_and_commits_on_release() {
        let mut s = DesktopState::new((1280.0, 800.0), ColorScheme::Dark);
        let origin = s.window(WindowId::Inspector).restored_rect;

        s.begin_move(WindowId::Inspector, [500.0, 400.0]);
        let upd = s.update_drag([560.0, 440.0]);
        assert_eq!(
            upd,
            DragUpdate::MoveTransform {
                id: WindowId::Inspector,
                offset: [60.0, 40.0],
                snap_changed: false,
            }
        );
        // Layout rect stays untouched during drag (zero-relayout guarantee).
        assert_eq!(s.window(WindowId::Inspector).restored_rect, origin);

        assert_eq!(s.end_drag(), Some(WindowId::Inspector));
        let committed = s.window(WindowId::Inspector).restored_rect;
        assert!((committed.x - (origin.x + 60.0)).abs() < 1e-3);
        assert!((committed.y - (origin.y + 40.0)).abs() < 1e-3);
    }
}
