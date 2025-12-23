//! Rich Text Editor Demo
//!
//! Showcases Lumina's native-quality text editing features:
//! - Hit-testing: Click to position cursor
//! - Selection: Drag to select, double-click for word, triple-click for line
//! - Cursor navigation: Arrow keys, Cmd+Left/Right for word, Home/End for line
//! - Rich text: Bold, italic, colored spans
//! - Middle truncation: File paths with "…" in the middle
//!
//! Controls:
//!   Mouse:
//!     Click         - Position cursor
//!     Double-click  - Select word
//!     Triple-click  - Select line
//!     Drag          - Select range
//!
//!   Keyboard:
//!     Left/Right    - Move cursor by character
//!     Cmd+Left/Right- Move cursor by word
//!     Home/End      - Move to line start/end
//!     Shift+Arrow   - Extend selection
//!
//!   General:
//!     Tab           - Cycle through text samples
//!     Q/Escape      - Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::api::AlignItems;
use lumina::backend::Renderer;
use lumina::layout::ViewTree;
use lumina::text::{
    expand_selection, next_grapheme, next_word, prev_grapheme, prev_word,
    SelectionGranularity, TextCursor, TextSelection,
};
use lumina::{Color, Quad, RichText, SpanStyle, TextSpan, View};

use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 1000;
const WINDOW_HEIGHT: u32 = 700;

// Text area dimensions
const TEXT_AREA_X: f32 = 60.0;
const TEXT_AREA_Y: f32 = 180.0;
const TEXT_AREA_WIDTH: f32 = 880.0;
const TEXT_AREA_HEIGHT: f32 = 300.0;

// ============================================================================
// Sample Text Content
// ============================================================================

#[derive(Clone)]
enum TextSample {
    Plain(&'static str),
    Rich(RichText),
    FilePath(&'static str),
}

fn get_samples() -> Vec<(&'static str, TextSample)> {
    vec![
        (
            "Plain Text - Click to position cursor, drag to select",
            TextSample::Plain(
                "The quick brown fox jumps over the lazy dog. This sentence contains every letter \
                 of the alphabet and is commonly used for typography testing.\n\n\
                 Double-click to select a word. Triple-click to select the entire line. \
                 Use arrow keys to navigate, or Cmd+Arrow for word-by-word movement."
            ),
        ),
        (
            "Rich Text - Mixed styles with bold, italic, and colors",
            TextSample::Rich(
                RichText::new()
                    .text("Welcome to ")
                    .bold("Lumina")
                    .text("! This is a ")
                    .italic("rich text")
                    .text(" demo with ")
                    .colored("colored", Color::new(0.4, 0.7, 1.0, 1.0))
                    .text(" spans.\n\n")
                    .text("You can combine ")
                    .push(TextSpan::new("bold and italic").style(
                        SpanStyle::new().bold().italic()
                    ))
                    .text(" together, or use ")
                    .push(TextSpan::new("custom colors").style(
                        SpanStyle::new().color(Color::new(1.0, 0.5, 0.3, 1.0))
                    ))
                    .text(" for emphasis.\n\n")
                    .text("The text cursor and selection work across all styled spans.")
            ),
        ),
        (
            "File Paths - Middle truncation preserves start and end",
            TextSample::FilePath(
                "/Users/developer/Projects/lumina-ui-framework/src/components/text/rich_text_editor.rs"
            ),
        ),
        (
            "Code Sample - Syntax-highlighted code",
            TextSample::Rich(
                RichText::new()
                    .colored("fn ", Color::new(0.8, 0.5, 0.8, 1.0))
                    .colored("main", Color::new(0.4, 0.7, 1.0, 1.0))
                    .text("() {\n    ")
                    .colored("let ", Color::new(0.8, 0.5, 0.8, 1.0))
                    .text("message = ")
                    .colored("\"Hello, World!\"", Color::new(0.6, 0.9, 0.6, 1.0))
                    .text(";\n    ")
                    .colored("println!", Color::new(0.4, 0.7, 1.0, 1.0))
                    .text("(")
                    .colored("\"{message}\"", Color::new(0.6, 0.9, 0.6, 1.0))
                    .text(");\n}")
            ),
        ),
    ]
}

// ============================================================================
// Editor State
// ============================================================================

struct EditorState {
    /// Current sample index
    sample_index: usize,
    /// The plain text content for hit-testing
    plain_text: String,
    /// Current selection (anchor and active cursor position)
    selection: TextSelection,
    /// Whether we're currently dragging to select
    is_dragging: bool,
    /// Click count for double/triple click detection
    click_count: u32,
    /// Last click time for multi-click detection
    last_click_time: Instant,
    /// Last click position for multi-click detection
    last_click_pos: (f32, f32),
    /// Keyboard modifiers state
    modifiers: ModifiersState,
}

impl EditorState {
    fn new() -> Self {
        let samples = get_samples();
        let plain_text = match &samples[0].1 {
            TextSample::Plain(s) => s.to_string(),
            TextSample::Rich(r) => r.plain_text(),
            TextSample::FilePath(s) => s.to_string(),
        };

        Self {
            sample_index: 0,
            plain_text,
            selection: TextSelection::cursor(0),
            is_dragging: false,
            click_count: 0,
            last_click_time: Instant::now(),
            last_click_pos: (0.0, 0.0),
            modifiers: ModifiersState::empty(),
        }
    }

    fn current_sample(&self) -> TextSample {
        get_samples()[self.sample_index].1.clone()
    }

    fn current_title(&self) -> &'static str {
        get_samples()[self.sample_index].0
    }

    fn next_sample(&mut self) {
        let samples = get_samples();
        self.sample_index = (self.sample_index + 1) % samples.len();
        self.plain_text = match &samples[self.sample_index].1 {
            TextSample::Plain(s) => s.to_string(),
            TextSample::Rich(r) => r.plain_text(),
            TextSample::FilePath(s) => s.to_string(),
        };
        self.selection = TextSelection::cursor(0);
    }

    fn handle_click(&mut self, x: f32, y: f32, cursor: Option<TextCursor>) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_click_time).as_millis();
        let distance = ((x - self.last_click_pos.0).powi(2) + (y - self.last_click_pos.1).powi(2)).sqrt();

        // Detect multi-click (within 500ms and 5 pixels)
        if elapsed < 500 && distance < 5.0 {
            self.click_count = (self.click_count % 3) + 1;
        } else {
            self.click_count = 1;
        }

        self.last_click_time = now;
        self.last_click_pos = (x, y);

        let index = cursor.map(|c| c.index).unwrap_or(0);

        match self.click_count {
            1 => {
                // Single click - position cursor
                if self.modifiers.shift_key() {
                    // Shift+click extends selection
                    self.selection.active = index;
                } else {
                    self.selection = TextSelection::cursor(index);
                }
                self.is_dragging = true;
            }
            2 => {
                // Double click - select word
                let (start, end) = expand_selection(&self.plain_text, index, SelectionGranularity::Word);
                self.selection = TextSelection::new(start, end);
            }
            3 => {
                // Triple click - select line
                let (start, end) = expand_selection(&self.plain_text, index, SelectionGranularity::Line);
                self.selection = TextSelection::new(start, end);
            }
            _ => {}
        }
    }

    fn handle_drag(&mut self, cursor: Option<TextCursor>) {
        if self.is_dragging {
            let index = cursor.map(|c| c.index).unwrap_or(self.selection.active);
            self.selection.active = index;
        }
    }

    fn handle_release(&mut self) {
        self.is_dragging = false;
    }

    fn move_cursor(&mut self, direction: CursorMove, extend_selection: bool) {
        let new_pos = match direction {
            CursorMove::Left => prev_grapheme(&self.plain_text, self.selection.active),
            CursorMove::Right => next_grapheme(&self.plain_text, self.selection.active),
            CursorMove::WordLeft => prev_word(&self.plain_text, self.selection.active),
            CursorMove::WordRight => next_word(&self.plain_text, self.selection.active),
            CursorMove::LineStart => {
                let (start, _) = expand_selection(&self.plain_text, self.selection.active, SelectionGranularity::Line);
                start
            }
            CursorMove::LineEnd => {
                let (_, end) = expand_selection(&self.plain_text, self.selection.active, SelectionGranularity::Line);
                end
            }
        };

        if extend_selection {
            self.selection.active = new_pos;
        } else {
            self.selection = TextSelection::cursor(new_pos);
        }
    }
}

#[derive(Clone, Copy)]
enum CursorMove {
    Left,
    Right,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
}

// ============================================================================
// UI Building
// ============================================================================

fn build_ui(state: &EditorState, w: f32, _h: f32) -> View {
    View::new()
        .with_style(|s| {
            s.width(w)
                .column()
                .align(AlignItems::Center)
                .padding(40.0)
                .gap(20.0)
        })
        // Header
        .child(
            View::new()
                .with_style(|s| s.column().align(AlignItems::Center).gap(8.0))
                .child(
                    View::new()
                        .text("Rich Text Editor Demo")
                        .font_size(28.0)
                        .text_color(Color::WHITE),
                )
                .child(
                    View::new()
                        .text("Native-quality text editing with hit-testing, selection, and rich text")
                        .font_size(14.0)
                        .text_color(Color::new(0.7, 0.7, 0.8, 1.0)),
                ),
        )
        // Sample title
        .child(
            View::new()
                .text(state.current_title())
                .font_size(16.0)
                .text_color(Color::new(0.5, 0.8, 1.0, 1.0)),
        )
        // Instructions
        .child(
            View::new()
                .text("Press TAB to cycle samples | Click/drag to select | Double-click for word | Triple-click for line")
                .font_size(12.0)
                .text_color(Color::new(0.5, 0.5, 0.6, 1.0)),
        )
}

fn build_text_area_background() -> Quad {
    Quad::new()
        .at(TEXT_AREA_X - 20.0, TEXT_AREA_Y - 20.0)
        .size(TEXT_AREA_WIDTH + 40.0, TEXT_AREA_HEIGHT + 40.0)
        .color(Color::new(0.12, 0.12, 0.16, 1.0))
        .corner_radius(12.0)
        .border(1.0, Color::new(0.25, 0.25, 0.3, 1.0))
}

fn build_selection_quads(selection_rects: &[(f32, f32, f32, f32)]) -> Vec<Quad> {
    selection_rects
        .iter()
        .map(|(x, y, w, h)| {
            Quad::new()
                .at(TEXT_AREA_X + x, TEXT_AREA_Y + y)
                .size(*w, *h)
                .color(Color::new(0.3, 0.5, 0.8, 0.4))
        })
        .collect()
}

fn build_cursor_quad(cursor_pos: Option<(f32, f32, f32)>, time: f32) -> Option<Quad> {
    cursor_pos.map(|(x, y, height)| {
        // Blinking cursor (visible for 0.5s, hidden for 0.5s)
        let alpha = if (time * 2.0) as i32 % 2 == 0 { 1.0 } else { 0.0 };
        Quad::new()
            .at(TEXT_AREA_X + x, TEXT_AREA_Y + y)
            .size(2.0, height)
            .color(Color::new(0.4, 0.8, 1.0, alpha))
    })
}

fn build_file_path_display(path: &str, truncated: &str, w: f32) -> View {
    View::new()
        .with_style(|s| {
            s.width(w - 160.0)
                .column()
                .gap(20.0)
                .padding(20.0)
        })
        .child(
            View::new()
                .with_style(|s| s.column().gap(8.0))
                .child(
                    View::new()
                        .text("Original path:")
                        .font_size(12.0)
                        .text_color(Color::new(0.5, 0.5, 0.6, 1.0)),
                )
                .child(
                    View::new()
                        .text(path)
                        .font_size(14.0)
                        .text_color(Color::new(0.8, 0.8, 0.9, 1.0)),
                ),
        )
        .child(
            View::new()
                .with_style(|s| s.column().gap(8.0))
                .child(
                    View::new()
                        .text("Middle-truncated (fits in 400px):")
                        .font_size(12.0)
                        .text_color(Color::new(0.5, 0.5, 0.6, 1.0)),
                )
                .child(
                    View::new()
                        .text(truncated)
                        .font_size(14.0)
                        .text_color(Color::new(0.6, 0.9, 0.6, 1.0)),
                ),
        )
}

fn build_stats_view(state: &EditorState) -> View {
    let selection_info = if state.selection.is_cursor() {
        format!("Cursor at byte {}", state.selection.active)
    } else {
        format!(
            "Selected bytes {}..{} ({} chars)",
            state.selection.start(),
            state.selection.end(),
            state.selection.len()
        )
    };

    View::new()
        .with_style(|s| {
            s.row()
                .gap(40.0)
                .margin_top(20.0)
        })
        .child(
            View::new()
                .text(&selection_info)
                .font_size(12.0)
                .text_color(Color::new(0.5, 0.5, 0.6, 1.0)),
        )
        .child(
            View::new()
                .text(&format!("Text length: {} bytes", state.plain_text.len()))
                .font_size(12.0)
                .text_color(Color::new(0.5, 0.5, 0.6, 1.0)),
        )
}

// ============================================================================
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    state: EditorState,
    start_time: Instant,
    cursor_pos: (f32, f32),
    /// Cached truncated path for file path sample
    truncated_path: String,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            state: EditorState::new(),
            start_time: Instant::now(),
            cursor_pos: (0.0, 0.0),
            truncated_path: String::new(),
        }
    }

    fn render(&mut self) {
        let time = self.start_time.elapsed().as_secs_f32();

        let (w, h) = if let Some(renderer) = &self.renderer {
            renderer.size()
        } else {
            return;
        };

        // Build base UI with ViewTree
        let ui = build_ui(&self.state, w, h);
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");

        let renderer = self.renderer.as_mut().unwrap();

        // Layout
        let text_renderer = renderer
            .compositor_mut()
            .text_renderer_mut()
            .expect("compositor should have text support");
        tree.compute_layout_with_text(w, h, text_renderer)
            .expect("layout computation failed");

        // Generate quads and text from ViewTree
        let ui_quads = tree.generate_quads();
        let positioned_text = tree.generate_positioned_text();

        // Queue positioned text
        renderer.compositor_mut().queue_positioned_text(&positioned_text);

        // Build background
        let mut all_quads = vec![
            // Main background gradient
            Quad::new()
                .at(0.0, 0.0)
                .size(w, h)
                .gradient(
                    Color::new(0.06, 0.06, 0.1, 1.0),
                    Color::new(0.1, 0.08, 0.12, 1.0),
                )
                .gradient_angle_degrees(135.0),
        ];

        // Add UI quads
        all_quads.extend(ui_quads);

        // Text area background
        all_quads.push(build_text_area_background());

        // Now handle sample-specific rendering
        let text_renderer = renderer
            .compositor_mut()
            .text_renderer_mut()
            .expect("compositor should have text support");

        match self.state.current_sample() {
            TextSample::Plain(_) | TextSample::Rich(_) => {
                // Create buffer for the text - MUST match the displayed text's max_width
                let buffer = text_renderer.create_buffer_with_width(
                    &self.state.plain_text,
                    16.0,
                    24.0,
                    TEXT_AREA_WIDTH,
                );

                // Get selection rectangles
                if self.state.selection.is_selection() {
                    let rects = text_renderer.get_selection_rects(
                        &buffer,
                        self.state.selection.start(),
                        self.state.selection.end(),
                    );
                    all_quads.extend(build_selection_quads(&rects));
                }

                // Get cursor position
                let cursor_pos = text_renderer.get_cursor_pos(&buffer, self.state.selection.active);
                if let Some(cursor_quad) = build_cursor_quad(cursor_pos, time) {
                    all_quads.push(cursor_quad);
                }

                // Queue the text
                renderer.compositor_mut().text(&self.state.plain_text)
                    .at(TEXT_AREA_X, TEXT_AREA_Y)
                    .size(16.0)
                    .line_height(24.0)
                    .max_width(TEXT_AREA_WIDTH)
                    .color(Color::new(0.9, 0.9, 0.95, 1.0))
                    .queue();
            }
            TextSample::FilePath(path) => {
                // Create buffer to get truncated version
                let text_renderer = renderer
                    .compositor_mut()
                    .text_renderer_mut()
                    .expect("text renderer");

                let (_, truncated) = text_renderer.create_buffer_with_middle_truncation(
                    path,
                    14.0,
                    20.0,
                    400.0, // Max width for truncation
                );
                self.truncated_path = truncated.clone();

                // Build file path display UI
                let path_ui = build_file_path_display(path, &truncated, w);
                let mut path_tree = ViewTree::new(path_ui).expect("failed to create path view tree");

                let text_renderer = renderer
                    .compositor_mut()
                    .text_renderer_mut()
                    .expect("text renderer");
                path_tree.compute_layout_with_text(TEXT_AREA_WIDTH, TEXT_AREA_HEIGHT, text_renderer)
                    .expect("path layout failed");

                let path_quads = path_tree.generate_quads();
                let path_text = path_tree.generate_positioned_text();

                // Offset the path quads to text area position
                for quad in path_quads {
                    let (x, y) = (quad.position[0], quad.position[1]);
                    all_quads.push(quad.at(TEXT_AREA_X + x, TEXT_AREA_Y + y));
                }

                renderer.compositor_mut().queue_positioned_text_offset(
                    &path_text,
                    TEXT_AREA_X,
                    TEXT_AREA_Y,
                );
            }
        }

        // Build and render stats
        let stats_ui = build_stats_view(&self.state);
        let mut stats_tree = ViewTree::new(stats_ui).expect("failed to create stats view tree");

        let text_renderer = renderer
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        stats_tree.compute_layout_with_text(w, 100.0, text_renderer)
            .expect("stats layout failed");

        let stats_quads = stats_tree.generate_quads();
        let stats_text = stats_tree.generate_positioned_text();

        // Offset stats to bottom of text area
        for quad in stats_quads {
            let (x, y) = (quad.position[0], quad.position[1]);
            all_quads.push(quad.at(TEXT_AREA_X + x, TEXT_AREA_Y + TEXT_AREA_HEIGHT + y));
        }

        renderer.compositor_mut().queue_positioned_text_offset(
            &stats_text,
            TEXT_AREA_X,
            TEXT_AREA_Y + TEXT_AREA_HEIGHT,
        );

        // Render frame
        let frame = match renderer.frame(
            wgpu::Color {
                r: 0.06,
                g: 0.06,
                b: 0.1,
                a: 1.0,
            },
            time,
        ) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("Frame error: {:?}", e);
                return;
            }
        };

        if let Err(e) = frame.quads(&all_quads).present() {
            eprintln!("Present error: {:?}", e);
        }
    }

    fn handle_mouse_at(&mut self, x: f32, y: f32) -> Option<TextCursor> {
        // Check if inside text area
        if x < TEXT_AREA_X || x > TEXT_AREA_X + TEXT_AREA_WIDTH
            || y < TEXT_AREA_Y || y > TEXT_AREA_Y + TEXT_AREA_HEIGHT
        {
            return None;
        }

        let local_x = x - TEXT_AREA_X;
        let local_y = y - TEXT_AREA_Y;

        // Hit test using text renderer - buffer MUST match displayed text's max_width
        if let Some(renderer) = &mut self.renderer {
            let text_renderer = renderer
                .compositor_mut()
                .text_renderer_mut()
                .expect("text renderer");

            let buffer = text_renderer.create_buffer_with_width(
                &self.state.plain_text,
                16.0,
                24.0,
                TEXT_AREA_WIDTH,
            );
            text_renderer.hit_test(&buffer, local_x, local_y)
        } else {
            None
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina - Rich Text Editor Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();

        let renderer =
            pollster::block_on(Renderer::from_arc_window(window.clone(), size.width, size.height))
                .expect("Failed to create renderer");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();

        println!("\n==========================================");
        println!("   Lumina Rich Text Editor Demo");
        println!("==========================================\n");
        println!("Features demonstrated:");
        println!("  - Hit-testing (click to position cursor)");
        println!("  - Selection (drag, double-click word, triple-click line)");
        println!("  - Keyboard navigation (arrows, Cmd+arrows, Home/End)");
        println!("  - Rich text with styled spans");
        println!("  - Middle truncation for file paths\n");
        println!("Press TAB to cycle through samples");
        println!("Press Q or Escape to quit\n");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.state.modifiers = modifiers.state();
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(renderer) = &self.renderer {
                    let scale = renderer.scale_factor();
                    self.cursor_pos = (position.x as f32 / scale, position.y as f32 / scale);

                    // Handle drag selection
                    if self.state.is_dragging {
                        let cursor = self.handle_mouse_at(self.cursor_pos.0, self.cursor_pos.1);
                        self.state.handle_drag(cursor);
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                match (state, button) {
                    (ElementState::Pressed, MouseButton::Left) => {
                        let cursor = self.handle_mouse_at(self.cursor_pos.0, self.cursor_pos.1);
                        self.state.handle_click(self.cursor_pos.0, self.cursor_pos.1, cursor);
                    }
                    (ElementState::Released, MouseButton::Left) => {
                        self.state.handle_release();
                    }
                    _ => {}
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                let shift = self.state.modifiers.shift_key();
                let cmd = self.state.modifiers.super_key() || self.state.modifiers.control_key();

                match event.physical_key {
                    PhysicalKey::Code(KeyCode::KeyQ) | PhysicalKey::Code(KeyCode::Escape) => {
                        event_loop.exit();
                    }
                    PhysicalKey::Code(KeyCode::Tab) => {
                        self.state.next_sample();
                        println!("Sample: {}", self.state.current_title());
                    }
                    PhysicalKey::Code(KeyCode::ArrowLeft) => {
                        if cmd {
                            self.state.move_cursor(CursorMove::WordLeft, shift);
                        } else {
                            self.state.move_cursor(CursorMove::Left, shift);
                        }
                    }
                    PhysicalKey::Code(KeyCode::ArrowRight) => {
                        if cmd {
                            self.state.move_cursor(CursorMove::WordRight, shift);
                        } else {
                            self.state.move_cursor(CursorMove::Right, shift);
                        }
                    }
                    PhysicalKey::Code(KeyCode::Home) => {
                        self.state.move_cursor(CursorMove::LineStart, shift);
                    }
                    PhysicalKey::Code(KeyCode::End) => {
                        self.state.move_cursor(CursorMove::LineEnd, shift);
                    }
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => {
                self.render();
            }
            _ => {}
        }

        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    env_logger::init();

    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("Event loop error: {e}");
    }
}
