# Request: ViewTree Event Dispatch from Winit

## Problem

Every lumina application must manually convert winit events to lumina events and dispatch them to ViewTree. This is ~100 lines of boilerplate per app.

**Note:** Scale factor and resize handling is already automatic via `Renderer::handle_window_event()` and `Renderer::from_arc_window()`.

## Current State (required boilerplate)

```rust
fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
    // Renderer handles scale factor, resize, cursor position automatically
    if let Some(renderer) = &mut self.renderer {
        renderer.handle_window_event(&event);
    }

    // BUT: ViewTree event dispatch is manual
    match event {
        WindowEvent::ModifiersChanged(modifiers) => {
            self.modifiers = modifiers.state();
        }

        WindowEvent::CursorMoved { position, .. } => {
            if let Some(renderer) = &self.renderer {
                self.mouse_pos = renderer.to_logical(position.x as f32, position.y as f32);
            }
            // Manual: convert to lumina event and dispatch
            if let Some(tree) = &mut self.view_tree {
                let pointer_event = lumina::PointerEvent {
                    x: self.mouse_pos.0,
                    y: self.mouse_pos.1,
                    button: 0,
                    click_count: 0,
                    pointer_type: lumina::PointerType::Mouse,
                    modifiers: lumina::Modifiers {
                        shift: self.modifiers.shift_key(),
                        ctrl: self.modifiers.control_key(),
                        alt: self.modifiers.alt_key(),
                        meta: self.modifiers.super_key(),
                    },
                };
                tree.handle_pointer_event(pointer_event, lumina::PointerEventKind::Move);
            }
        }

        WindowEvent::MouseInput { state, button, .. } => {
            // Manual: convert button, state, build event, dispatch
            if let Some(tree) = &mut self.view_tree {
                let kind = if state == ElementState::Pressed {
                    lumina::PointerEventKind::Down
                } else {
                    lumina::PointerEventKind::Up
                };
                let pointer_event = lumina::PointerEvent { /* ... */ };
                tree.handle_pointer_event(pointer_event, kind);
            }
        }

        WindowEvent::MouseWheel { delta, .. } => {
            // Manual: convert delta format, build event, dispatch
            let (delta_x, delta_y) = match delta {
                MouseScrollDelta::LineDelta(x, y) => (x * 40.0, y * 40.0),
                MouseScrollDelta::PixelDelta(pos) => (pos.x as f32, pos.y as f32),
            };
            if let Some(tree) = &mut self.view_tree {
                let scroll_event = lumina::ScrollEvent { /* ... */ };
                tree.handle_scroll_event(scroll_event);
            }
        }

        WindowEvent::KeyboardInput { event, .. } => {
            // Manual: convert keycode (50+ line match), build event, dispatch
            if let Some(tree) = &mut self.view_tree {
                if let Some(key) = keycode_to_lumina_key(event.physical_key) {
                    let key_event = lumina::KeyEvent::Down { key, modifiers: /* ... */ };
                    tree.handle_key_event(key_event);
                }
            }
        }

        // ... etc
    }
}

// Plus this 50-line helper function in every app:
fn keycode_to_lumina_key(physical_key: PhysicalKey) -> Option<lumina::Key> {
    match physical_key {
        PhysicalKey::Code(code) => match code {
            KeyCode::ArrowUp => Some(lumina::Key::Up),
            KeyCode::ArrowDown => Some(lumina::Key::Down),
            // ... 40 more cases
        },
        _ => None,
    }
}
```

## Desired State

```rust
fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
    // Renderer handles its concerns (resize, scale factor, cursor for late-latching)
    if let Some(renderer) = &mut self.renderer {
        renderer.handle_window_event(&event);
    }

    // ViewTree handles its concerns (input dispatch, interaction state)
    if let Some(tree) = &mut self.view_tree {
        if let Some(output) = tree.handle_window_event(&event) {
            // Cursor changes surface automatically
            if let Some(cursor) = output.cursor {
                window.set_cursor(cursor.to_winit());
            }
        }
    }
}
```

## Proposed Solution

Add `ViewTree::handle_window_event()` that mirrors `Renderer::handle_window_event()`:

```rust
impl ViewTree {
    /// Handles winit window events, converting and dispatching to the appropriate handlers.
    ///
    /// Returns `Some(PlatformOutput)` if the event was handled, `None` otherwise.
    /// The `PlatformOutput` contains cursor changes and other platform feedback.
    #[cfg(feature = "winit")]
    pub fn handle_window_event(&mut self, event: &winit::event::WindowEvent) -> Option<PlatformOutput> {
        match event {
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.set_scale_factor(*scale_factor as f32);
                Some(PlatformOutput::default())
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.update_modifiers(modifiers.state());
                Some(PlatformOutput::default())
            }
            WindowEvent::CursorMoved { position, .. } => {
                let event = self.build_pointer_event_at(position);
                self.handle_pointer_event(event, PointerEventKind::Move);
                Some(self.platform_output())
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let (event, kind) = self.build_mouse_input(state, button);
                self.handle_pointer_event(event, kind);
                Some(self.platform_output())
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let event = self.build_scroll_event(delta);
                self.handle_scroll_event(event);
                Some(PlatformOutput::default())
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let Some(key_event) = self.build_key_event(event) {
                    self.handle_key_event(key_event);
                    Some(PlatformOutput::default())
                } else {
                    None
                }
            }
            WindowEvent::Ime(ime) => {
                let ime_event = ImeEvent::from_winit(ime);
                self.handle_ime_event(ime_event);
                Some(PlatformOutput::default())
            }
            _ => None,
        }
    }
}
```

## Design Decisions

### Scale Factor: Store in ViewTree

ViewTree stores scale_factor internally, updated via `set_scale_factor()` or automatically when `handle_window_event` sees `ScaleFactorChanged`.

**Rationale:** Mirrors how Renderer handles it. The duplication (one `f32` in both Renderer and ViewTree) is minimal, and the API stays clean with a single-argument `handle_window_event(&event)`.

**Alternatives considered:**
- Pass scale_factor as second argument — uglier API, extra arg every call
- Accept pre-converted logical coordinates — defeats the purpose of reducing boilerplate

### Click Count: Use Existing Infrastructure

ViewTree already has `pointer_down_time: Instant` (line 62). Add:
- `last_click_position: (f32, f32)` — for "moved too far" detection
- `click_count: u8` — current click count in sequence

Double-click detection logic:
- Same button as previous click
- Within 500ms of previous click
- Within 5px of previous click position
- Reset count if any condition fails

### Return Value: `Option<PlatformOutput>`

Returns `Option<PlatformOutput>` instead of `bool`:
- `None` = event not handled (unknown event type)
- `Some(PlatformOutput)` = event handled, with cursor/IME feedback

**Rationale:** The goal is reducing boilerplate. If cursor changes require a separate query, apps still need manual work. Returning `PlatformOutput` makes cursor handling automatic.

### Modifier Tracking

ViewTree tracks current modifiers internally:

```rust
pub struct ViewTree {
    // ... existing fields
    modifiers: Modifiers,
    scale_factor: f32,
    cursor_position: (f32, f32),  // Logical coordinates
    last_click_position: (f32, f32),
    click_count: u8,
}
```

### WASM Support

Works on both desktop and WASM. On WASM:
- All events except IME are handled normally
- IME events are not dispatched (use `WebIme` bridge instead for browser CompositionEvents)
- The `WindowEvent::Ime` branch is `#[cfg(not(target_arch = "wasm32"))]`

## Files Modified

- `src/layout/view_tree.rs` — Added fields, `handle_window_event()`, and helper methods
- `src/api/shortcuts.rs` — Added `Key::from_winit()` for keycode conversion
- `src/api/platform_output.rs` — `CursorStyle::to_winit()` already existed

## Success Criteria

1. Event dispatch is one line per app: `tree.handle_window_event(&event)`
2. No keycode conversion boilerplate in user code
3. No manual modifier tracking in user code
4. No manual scale factor tracking in user code
5. Cursor changes surface via `PlatformOutput`
6. Pattern matches `Renderer::handle_window_event()` for consistency
7. Works on both desktop and WASM (IME via WebIme on WASM)
