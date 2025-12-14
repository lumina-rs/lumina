# Handover: Event Handling System for lumina::View

## Context

**lumina-ui** needs to build interactive widgets (buttons, checkboxes, text inputs) that work with lumina's existing architecture. After an initial implementation attempt that created competing abstractions, we've identified the correct approach: **extend lumina's View with event handling** rather than building a parallel system in lumina-ui.

This document describes the work needed in the **lumina crate** to enable interactive UI.

## Current Architecture

### View (src/api/view.rs)

`View` is a **data struct** (not a trait) representing UI elements:

```rust
pub struct View {
    pub(crate) id: ViewId,
    pub(crate) style: Style,
    pub(crate) children: Vec<View>,
    pub(crate) a11y: AccessibilityAttrs,
}
```

Views are built using a builder pattern:
```rust
View::new()
    .background(Color::RED)
    .child(other_view)
    .label("Button")
```

### ViewTree (src/layout/mod.rs)

`ViewTree` manages the View hierarchy and layout:
- Synchronizes View hierarchy with Taffy layout engine
- Computes layout given available space
- Generates `QuadInstance` for rendering
- **Already has hit testing**: `node_at(x, y) -> Option<ViewId>`

### Reactive State (src/api/state.rs)

Lumina has a reactive system with:
- `Signal<T>` - reactive values that notify on change
- `Effect` - side effects that re-run when dependencies change
- `Computed<T>` - derived values
- `batch()` - groups updates to reduce effect runs

## What Needs to Be Built

### 1. Event Callback Storage in View

Add fields to store event handlers:

```rust
pub struct View {
    pub(crate) id: ViewId,
    pub(crate) style: Style,
    pub(crate) children: Vec<View>,
    pub(crate) a11y: AccessibilityAttrs,

    // NEW: Event handlers
    pub(crate) on_click: Option<Box<dyn Fn() + 'static>>,
    pub(crate) on_mouse_enter: Option<Box<dyn Fn() + 'static>>,
    pub(crate) on_mouse_leave: Option<Box<dyn Fn() + 'static>>,
    pub(crate) on_focus: Option<Box<dyn Fn() + 'static>>,
    pub(crate) on_blur: Option<Box<dyn Fn() + 'static>>,
    // For value changes (sliders, checkboxes, text inputs)
    pub(crate) on_change: Option<Box<dyn Fn() + 'static>>,
}
```

Add builder methods:

```rust
impl View {
    pub fn on_click<F: Fn() + 'static>(mut self, handler: F) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    pub fn on_mouse_enter<F: Fn() + 'static>(mut self, handler: F) -> Self {
        self.on_mouse_enter = Some(Box::new(handler));
        self
    }

    // ... etc
}
```

### 2. Event Types

Create an event module (suggest `src/api/events.rs` or `src/events.rs`):

```rust
/// Pointer/mouse events
pub enum PointerEvent {
    Down { x: f32, y: f32, button: u8 },
    Up { x: f32, y: f32, button: u8 },
    Move { x: f32, y: f32 },
}

/// Keyboard events
pub enum KeyEvent {
    Down { key: Key, modifiers: Modifiers },
    Up { key: Key, modifiers: Modifiers },
    Char(char),
}

/// Focus events
pub enum FocusEvent {
    Gained,
    Lost,
}
```

### 3. Event Dispatch in ViewTree

Extend `ViewTree` to handle events:

```rust
impl ViewTree {
    /// Handle a pointer event, dispatching to appropriate views.
    /// Returns true if the event was consumed.
    pub fn handle_pointer_event(&mut self, event: PointerEvent) -> bool {
        match event {
            PointerEvent::Down { x, y, button } => {
                if let Some(view_id) = self.node_at(x, y) {
                    if let Some(view) = self.find_view_mut(view_id) {
                        if let Some(ref handler) = view.on_click {
                            handler();
                            return true;
                        }
                    }
                }
                false
            }
            PointerEvent::Move { x, y } => {
                // Track hover state, fire on_mouse_enter/on_mouse_leave
                self.update_hover(x, y)
            }
            // ...
        }
    }

    /// Handle a keyboard event.
    pub fn handle_key_event(&mut self, event: KeyEvent) -> bool {
        // Dispatch to focused view
        // ...
    }
}
```

### 4. Hover State Tracking

ViewTree needs to track which view is currently hovered:

```rust
pub struct ViewTree {
    root: View,
    layout: Layout,
    view_to_node: HashMap<ViewId, NodeId>,
    root_node: Option<NodeId>,

    // NEW: Interaction state
    hovered_view: Option<ViewId>,
    focused_view: Option<ViewId>,
}
```

### 5. Integration with Signals

The event system should work seamlessly with Signals:

```rust
// User code in lumina-ui
let checked = Signal::new(false);

View::new()
    .on_click({
        let checked = checked.clone();
        move || checked.update(|v| *v = !*v)
    })
```

## Design Considerations

### Clone Issue

`View` currently derives `Clone`, but `Box<dyn Fn()>` is not `Clone`. Options:

1. **Remove Clone from View** - Breaking change but cleanest
2. **Use Rc<dyn Fn()>** - Allows Clone, adds reference counting overhead
3. **Use handler IDs** - Store handlers in a separate registry, View stores IDs

Recommend option 2 (`Rc<dyn Fn()>`) for simplicity, or option 1 if Clone isn't heavily used.

### Event Bubbling

Consider whether events should bubble up to parent views. SwiftUI doesn't bubble; the Web does. Recommend **no bubbling** initially for simplicity - the deepest view at a point handles the event.

### Focus Management

Need a focus system for keyboard navigation:
- Tab/Shift+Tab moves focus
- Focused view receives key events
- Focus ring visibility (show after Tab, hide after mouse click)

ViewTree should expose:
```rust
pub fn focus(&mut self, view_id: ViewId);
pub fn focus_next(&mut self);
pub fn focus_previous(&mut self);
pub fn focused(&self) -> Option<ViewId>;
```

### Accessibility Integration

Events should integrate with accessibility:
- `on_click` should also be triggered by Enter/Space on focused element
- Screen readers need to know what's clickable (already have `Role`)

## Key Files to Modify

| File | Changes |
|------|---------|
| `src/api/view.rs` | Add event handler fields, builder methods |
| `src/api/mod.rs` | Export new event types |
| `src/layout/mod.rs` | Add event dispatch to ViewTree, hover/focus tracking |
| `src/lib.rs` | Export new types |
| NEW: `src/api/events.rs` | Event type definitions |

## Acceptance Criteria

1. **Click handling works**
   ```rust
   let clicked = Signal::new(false);
   View::new()
       .on_click(move || clicked.set(true))
   ```

2. **Hover tracking works**
   ```rust
   View::new()
       .on_mouse_enter(|| println!("entered"))
       .on_mouse_leave(|| println!("left"))
   ```

3. **Focus management works**
   - Tab moves focus to next focusable view
   - Shift+Tab moves backward
   - Enter/Space triggers on_click on focused view

4. **Events integrate with Signals**
   - Handlers can capture and modify Signals
   - Effect reruns when Signal changes

5. **Existing tests pass** - No regressions

6. **ViewTree.node_at() still works** - Hit testing unchanged

## Pitfalls to Avoid

1. **Don't create a parallel View type** - Extend the existing one
2. **Don't duplicate ViewTree** - Extend it with event handling
3. **Don't reimplement hit testing** - Use existing `node_at()`
4. **Don't create custom state management** - Use Signals
5. **Don't break the builder pattern** - Keep it ergonomic

## After This Work

Once events are working in lumina, lumina-ui can:

1. Create widget functions that return `View` with handlers:
   ```rust
   pub fn button(label: &str, on_click: impl Fn() + 'static) -> View {
       View::new()
           .role(Role::Button)
           .label(label)
           .style(button_style())
           .on_click(on_click)
   }
   ```

2. Create stateful widgets bound to Signals:
   ```rust
   pub fn checkbox(checked: &Signal<bool>, label: &str) -> View {
       let checked = checked.clone();
       View::new()
           .role(Role::Checkbox)
           .label(label)
           .on_click(move || checked.update(|v| *v = !*v))
   }
   ```

## Questions for Implementation

1. Should we support event capture phase (like DOM)?
   - Recommend: No, keep simple

2. Should handlers receive event details (position, modifiers)?
   - Recommend: Yes, at least for pointer events
   - Consider: `on_click(|x, y| ...)` vs `on_click(|event: ClickEvent| ...)`

3. How to handle event ordering when multiple overlapping views exist?
   - Recommend: Deepest (smallest area) wins, consistent with current `node_at()`

4. Should there be a preventDefault equivalent?
   - Recommend: Return bool from handlers (true = consumed)

## Resources

- Current View implementation: `src/api/view.rs`
- ViewTree with hit testing: `src/layout/mod.rs`
- Signal/Effect system: `src/api/state.rs`
- Accessibility roles: `src/a11y/mod.rs`
