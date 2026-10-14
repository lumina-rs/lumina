//! Rich Text Editor Web Demo
//!
//! Demonstrates Lumina's text editing capabilities in the browser:
//! - GPU-accelerated text rendering
//! - Hit-testing for cursor positioning
//! - Selection visualization
//! - Keyboard navigation
//!
//! # Building
//!
//! ```bash
//! cd examples/rich_text_web
//! trunk serve
//! ```

#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use lumina::{request_animation_frame, LuminaApp};

/// Text area dimensions and styling
const TEXT_AREA_X: f32 = 40.0;
const TEXT_AREA_Y: f32 = 120.0;
const TEXT_AREA_WIDTH: f32 = 720.0;
const TEXT_AREA_HEIGHT: f32 = 400.0;
const TEXT_AREA_PADDING: f32 = 20.0;

/// Colors
mod colors {
    pub const BG: (f64, f64, f64) = (0.06, 0.06, 0.10);
    pub const TEXT_AREA_BG: (f32, f32, f32, f32) = (0.12, 0.12, 0.16, 1.0);
    pub const TEXT_AREA_BORDER: (f32, f32, f32, f32) = (0.25, 0.25, 0.30, 1.0);
    pub const TEXT: (f32, f32, f32, f32) = (0.9, 0.9, 0.95, 1.0);
    pub const SELECTION: (f32, f32, f32, f32) = (0.3, 0.5, 0.8, 0.4);
    pub const CURSOR: (f32, f32, f32) = (0.4, 0.8, 1.0);
}

/// Sample text content
const SAMPLE_TEXT: &str = "Welcome to Lumina's Rich Text Editor Demo!\n\n\
This example demonstrates native-quality text editing in the browser:\n\n\
- Click anywhere to position the cursor\n\
- Drag to select text\n\
- Double-click to select a word\n\
- Use arrow keys to navigate\n\n\
The text is rendered using GPU-accelerated shaders with cosmic-text \
for professional typography. Hit-testing is precise and works at any scale.\n\n\
Try resizing the window - the text reflows automatically while \
maintaining crisp rendering at any DPI.";

/// Editor state
struct EditorState {
    /// Current cursor position (byte index)
    cursor: usize,
    /// Selection anchor (byte index), None if no selection
    selection_anchor: Option<usize>,
    /// Whether we're currently dragging
    is_dragging: bool,
    /// Text buffer ID for hit-testing
    text_buffer_id: Option<u32>,
    /// Blink timer for cursor
    blink_time: f32,
}

impl EditorState {
    fn new() -> Self {
        Self {
            cursor: 0,
            selection_anchor: None,
            is_dragging: false,
            text_buffer_id: None,
            blink_time: 0.0,
        }
    }

    #[allow(dead_code)]
    fn has_selection(&self) -> bool {
        self.selection_anchor.is_some()
    }

    fn selection_range(&self) -> Option<(usize, usize)> {
        self.selection_anchor.map(|anchor| {
            let start = anchor.min(self.cursor);
            let end = anchor.max(self.cursor);
            (start, end)
        })
    }

    fn clear_selection(&mut self) {
        self.selection_anchor = None;
    }

    fn start_selection(&mut self) {
        if self.selection_anchor.is_none() {
            self.selection_anchor = Some(self.cursor);
        }
    }

    fn move_cursor(&mut self, new_pos: usize, extend_selection: bool) {
        if extend_selection {
            self.start_selection();
        } else {
            self.clear_selection();
        }
        self.cursor = new_pos;
        self.blink_time = 0.0; // Reset blink on cursor move
    }
}

/// Application state
struct AppState {
    app: LuminaApp,
    editor: EditorState,
    text: String,
    mouse_x: f32,
    mouse_y: f32,
}

impl AppState {
    fn new(app: LuminaApp) -> Self {
        Self {
            app,
            editor: EditorState::new(),
            text: SAMPLE_TEXT.to_string(),
            mouse_x: 0.0,
            mouse_y: 0.0,
        }
    }

    fn update(&mut self, dt: f32) {
        self.editor.blink_time += dt;
    }

    fn ensure_text_buffer(&mut self) -> Result<u32, JsValue> {
        if let Some(id) = self.editor.text_buffer_id {
            Ok(id)
        } else {
            let id = self.app.create_text_buffer(
                &self.text,
                16.0,
                24.0,
                TEXT_AREA_WIDTH - TEXT_AREA_PADDING * 2.0,
            )?;
            self.editor.text_buffer_id = Some(id);
            Ok(id)
        }
    }

    fn hit_test(&mut self, x: f32, y: f32) -> Option<usize> {
        // Check if inside text area
        let local_x = x - TEXT_AREA_X - TEXT_AREA_PADDING;
        let local_y = y - TEXT_AREA_Y - TEXT_AREA_PADDING;

        if local_x < 0.0 || local_y < 0.0 {
            return None;
        }

        let buffer_id = self.ensure_text_buffer().ok()?;
        let index = self.app.text_hit_test(buffer_id, local_x, local_y);
        if index >= 0 {
            Some(index as usize)
        } else {
            // Clicked past end of text
            Some(self.text.len())
        }
    }

    fn handle_mouse_down(&mut self, x: f32, y: f32, shift: bool) {
        if let Some(index) = self.hit_test(x, y) {
            if shift {
                self.editor.start_selection();
                self.editor.cursor = index;
            } else {
                self.editor.clear_selection();
                self.editor.cursor = index;
                self.editor.selection_anchor = Some(index);
            }
            self.editor.is_dragging = true;
            self.editor.blink_time = 0.0;
        }
    }

    fn handle_mouse_move(&mut self, x: f32, y: f32) {
        self.mouse_x = x;
        self.mouse_y = y;

        if self.editor.is_dragging {
            if let Some(index) = self.hit_test(x, y) {
                self.editor.cursor = index;
                self.editor.blink_time = 0.0;
            }
        }
    }

    fn handle_mouse_up(&mut self) {
        self.editor.is_dragging = false;
        // Clear selection if it's zero-length
        if let Some(anchor) = self.editor.selection_anchor {
            if anchor == self.editor.cursor {
                self.editor.selection_anchor = None;
            }
        }
    }

    fn handle_key(&mut self, key: &str, shift: bool) {
        match key {
            "ArrowLeft" => {
                if self.editor.cursor > 0 {
                    // Move to previous grapheme cluster
                    let new_pos = self.prev_grapheme(self.editor.cursor);
                    self.editor.move_cursor(new_pos, shift);
                }
            }
            "ArrowRight" => {
                if self.editor.cursor < self.text.len() {
                    // Move to next grapheme cluster
                    let new_pos = self.next_grapheme(self.editor.cursor);
                    self.editor.move_cursor(new_pos, shift);
                }
            }
            "Home" => {
                // Move to start of line
                let line_start = self.find_line_start(self.editor.cursor);
                self.editor.move_cursor(line_start, shift);
            }
            "End" => {
                // Move to end of line
                let line_end = self.find_line_end(self.editor.cursor);
                self.editor.move_cursor(line_end, shift);
            }
            _ => {}
        }
    }

    fn prev_grapheme(&self, pos: usize) -> usize {
        // Simple UTF-8 aware backward movement
        let bytes = self.text.as_bytes();
        let mut new_pos = pos.saturating_sub(1);
        while new_pos > 0 && (bytes[new_pos] & 0xC0) == 0x80 {
            new_pos -= 1;
        }
        new_pos
    }

    fn next_grapheme(&self, pos: usize) -> usize {
        // Simple UTF-8 aware forward movement
        let bytes = self.text.as_bytes();
        let mut new_pos = pos + 1;
        while new_pos < bytes.len() && (bytes[new_pos] & 0xC0) == 0x80 {
            new_pos += 1;
        }
        new_pos.min(self.text.len())
    }

    fn find_line_start(&self, pos: usize) -> usize {
        self.text[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0)
    }

    fn find_line_end(&self, pos: usize) -> usize {
        self.text[pos..]
            .find('\n')
            .map(|i| pos + i)
            .unwrap_or(self.text.len())
    }

    fn render(&mut self) {
        let w = self.app.logical_width();
        let h = self.app.logical_height();

        self.app.begin_frame();

        // Background
        self.app.draw_rect(0.0, 0.0, w, h, 0.08, 0.08, 0.12, 1.0);

        // Title
        self.render_title(w);

        // Text area background
        self.app.draw_styled_rect(
            TEXT_AREA_X,
            TEXT_AREA_Y,
            TEXT_AREA_WIDTH,
            TEXT_AREA_HEIGHT,
            colors::TEXT_AREA_BG.0,
            colors::TEXT_AREA_BG.1,
            colors::TEXT_AREA_BG.2,
            colors::TEXT_AREA_BG.3,
            12.0, // corner radius
            1.0,  // border width
            colors::TEXT_AREA_BORDER.0,
            colors::TEXT_AREA_BORDER.1,
            colors::TEXT_AREA_BORDER.2,
            colors::TEXT_AREA_BORDER.3,
            0.0,
            0.0,
            0.0, // no shadow
        );

        // Render selection rectangles
        if let Some((start, end)) = self.editor.selection_range() {
            if let Some(buffer_id) = self.editor.text_buffer_id {
                if let Some(rects) =
                    self.app
                        .text_selection_rects(buffer_id, start as u32, end as u32)
                {
                    for i in (0..rects.len()).step_by(4) {
                        let x = rects[i];
                        let y = rects[i + 1];
                        let rect_w = rects[i + 2];
                        let rect_h = rects[i + 3];
                        self.app.draw_rect(
                            TEXT_AREA_X + TEXT_AREA_PADDING + x,
                            TEXT_AREA_Y + TEXT_AREA_PADDING + y,
                            rect_w,
                            rect_h,
                            colors::SELECTION.0,
                            colors::SELECTION.1,
                            colors::SELECTION.2,
                            colors::SELECTION.3,
                        );
                    }
                }
            }
        }

        // Render cursor (blinking)
        let cursor_visible = (self.editor.blink_time * 2.0) as i32 % 2 == 0;
        if cursor_visible {
            if let Some(buffer_id) = self.editor.text_buffer_id {
                if let Some(pos) = self
                    .app
                    .text_cursor_position(buffer_id, self.editor.cursor as u32)
                {
                    let x = pos[0];
                    let y = pos[1];
                    let cursor_height = pos[2];
                    self.app.draw_rect(
                        TEXT_AREA_X + TEXT_AREA_PADDING + x,
                        TEXT_AREA_Y + TEXT_AREA_PADDING + y,
                        2.0,
                        cursor_height,
                        colors::CURSOR.0,
                        colors::CURSOR.1,
                        colors::CURSOR.2,
                        1.0,
                    );
                }
            }
        }

        // Render text
        if let Some(buffer_id) = self.editor.text_buffer_id {
            let _ = self.app.draw_text(
                buffer_id,
                TEXT_AREA_X + TEXT_AREA_PADDING,
                TEXT_AREA_Y + TEXT_AREA_PADDING,
                colors::TEXT.0,
                colors::TEXT.1,
                colors::TEXT.2,
                colors::TEXT.3,
            );
        }

        // Render status bar
        self.render_status(h);

        // Present frame
        let (bg_r, bg_g, bg_b) = colors::BG;
        let _ = self.app.end_frame(bg_r, bg_g, bg_b);
    }

    fn render_title(&mut self, w: f32) {
        // Title background gradient
        self.app
            .draw_rect(0.0, 0.0, w, 100.0, 0.10, 0.10, 0.14, 0.8);

        // Title text (using styled rect as placeholder - actual text via HTML overlay)
    }

    fn render_status(&mut self, h: f32) {
        // Status bar background
        self.app
            .draw_rect(0.0, h - 40.0, 800.0, 40.0, 0.08, 0.08, 0.10, 1.0);

        // Cursor position indicator (decorative line)
        let progress = self.editor.cursor as f32 / self.text.len().max(1) as f32;
        self.app
            .draw_rect(0.0, h - 2.0, 800.0 * progress, 2.0, 0.3, 0.5, 0.8, 0.6);
    }
}

/// Resize the canvas to match window size
fn resize_canvas(canvas: &web_sys::HtmlCanvasElement) {
    let window = match web_sys::window() {
        Some(w) => w,
        None => return,
    };

    let width = window
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(800.0) as u32;
    let height = window
        .inner_height()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(600.0) as u32;
    let dpr = window.device_pixel_ratio();

    canvas.set_width((width as f64 * dpr) as u32);
    canvas.set_height((height as f64 * dpr) as u32);
}

/// Entry point for the WASM module
#[wasm_bindgen(start)]
pub async fn main() -> Result<(), JsValue> {
    console_error_panic_hook::set_once();

    web_sys::console::log_1(&"Lumina Rich Text Editor starting...".into());

    let window = web_sys::window().ok_or("No window")?;
    let document = window.document().ok_or("No document")?;

    let canvas = document
        .get_element_by_id("lumina-canvas")
        .ok_or("Canvas not found")?
        .dyn_into::<web_sys::HtmlCanvasElement>()?;

    resize_canvas(&canvas);

    let dpr = window.device_pixel_ratio();
    let width = canvas.width() as f64 / dpr;
    let height = canvas.height() as f64 / dpr;

    // Initialize Lumina
    let app = LuminaApp::create("lumina-canvas").await?;
    web_sys::console::log_1(
        &format!("Lumina initialized: {}x{} @ {:.1}x DPR", width, height, dpr).into(),
    );

    // Create application state
    let state = Rc::new(RefCell::new(AppState::new(app)));

    // Initialize text buffer
    {
        let mut s = state.borrow_mut();
        s.ensure_text_buffer()?;
    }

    // Set up event handlers
    setup_event_handlers(&canvas, &state)?;

    // Set up resize handler
    {
        let canvas_clone = canvas.clone();
        let state_clone = state.clone();
        let resize_closure = Closure::<dyn Fn()>::new(move || {
            resize_canvas(&canvas_clone);
            if let Ok(mut state) = state_clone.try_borrow_mut() {
                if let Err(error) = state.app.handle_resize() {
                    web_sys::console::error_1(&error);
                }
            }
        });
        js_sys::Reflect::set(&window, &"luminaResize".into(), resize_closure.as_ref())?;
        resize_closure.forget();
    }

    // Animation loop
    let state_clone = state.clone();
    let f: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> = Rc::new(RefCell::new(None));
    let g = f.clone();

    let mut last_time: Option<f64> = None;

    *g.borrow_mut() = Some(Closure::new(move |timestamp: f64| {
        let dt = match last_time {
            Some(last) => ((timestamp - last) / 1000.0) as f32,
            None => 0.0,
        };
        last_time = Some(timestamp);

        let mut state = state_clone.borrow_mut();
        state.update(dt);
        state.render();

        let _ = request_animation_frame(f.borrow().as_ref().unwrap().as_ref().unchecked_ref());
    }));

    request_animation_frame(g.borrow().as_ref().unwrap().as_ref().unchecked_ref())?;
    std::mem::forget(g);

    Ok(())
}

fn setup_event_handlers(
    canvas: &web_sys::HtmlCanvasElement,
    state: &Rc<RefCell<AppState>>,
) -> Result<(), JsValue> {
    let window = web_sys::window().ok_or("No window")?;

    // Mouse down
    {
        let state_clone = state.clone();
        let closure = Closure::<dyn FnMut(_)>::new(move |event: web_sys::MouseEvent| {
            let x = event.offset_x() as f32;
            let y = event.offset_y() as f32;
            let shift = event.shift_key();
            if let Ok(mut state) = state_clone.try_borrow_mut() {
                state.handle_mouse_down(x, y, shift);
            }
        });
        canvas.add_event_listener_with_callback("mousedown", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }

    // Mouse move
    {
        let state_clone = state.clone();
        let closure = Closure::<dyn FnMut(_)>::new(move |event: web_sys::MouseEvent| {
            let x = event.offset_x() as f32;
            let y = event.offset_y() as f32;
            if let Ok(mut state) = state_clone.try_borrow_mut() {
                state.handle_mouse_move(x, y);
            }
        });
        canvas.add_event_listener_with_callback("mousemove", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }

    // Mouse up
    {
        let state_clone = state.clone();
        let closure = Closure::<dyn FnMut(_)>::new(move |_event: web_sys::MouseEvent| {
            if let Ok(mut state) = state_clone.try_borrow_mut() {
                state.handle_mouse_up();
            }
        });
        canvas.add_event_listener_with_callback("mouseup", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }

    // Keyboard
    {
        let state_clone = state.clone();
        let closure = Closure::<dyn FnMut(_)>::new(move |event: web_sys::KeyboardEvent| {
            let key = event.key();
            let shift = event.shift_key();

            // Prevent default for arrow keys to avoid scrolling
            if matches!(
                key.as_str(),
                "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Home" | "End"
            ) {
                event.prevent_default();
            }

            if let Ok(mut state) = state_clone.try_borrow_mut() {
                state.handle_key(&key, shift);
            }
        });
        window.add_event_listener_with_callback("keydown", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }

    Ok(())
}
