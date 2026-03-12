# Handover Specification: Agent-First UI Foundation

**Purpose:** Enable AI agents to construct ephemeral UI elements on demand for humans, positioning Lumina + lumina-ui as the native alternative to web frameworks for agent-generated interfaces.

**Status:** Specification only. Implementation not started.

---

## Table of Contents

1. [Vision & Strategic Context](#vision--strategic-context)
2. [Technical Requirements](#technical-requirements)
3. [LuminaML Schema Specification](#luminaml-schema-specification)
4. [Runtime Interpreter](#runtime-interpreter)
5. [Action System](#action-system)
6. [Implementation Assessment](#implementation-assessment)
7. [Implementation Plan](#implementation-plan)

---

## Vision & Strategic Context

### The Problem

When people imagine "ephemeral UI" where AI agents create interfaces on demand, they default to web technologies—React, Vue, HTML/CSS. This carries enormous overhead:

- **Browser runtime** (~50MB+ memory baseline)
- **DOM parsing and layout** (CSS cascade complexity)
- **JavaScript execution** (JIT compilation, garbage collection)

For a simple "show the user three buttons" interaction, this is absurd.

### The Opportunity

Lumina can be the **native runtime for agent-generated UI**:

| Web Stack | Lumina Stack |
|-----------|--------------|
| Browser → DOM → CSS → Layout → Paint | Schema → Interpreter → GPU |
| ~100ms first paint | ~16ms first paint |
| 50MB+ memory | <10MB memory |
| Accessibility requires ARIA attributes | Accessibility built-in via AccessKit |
| Platform-specific quirks | Consistent rendering everywhere |

### Why Lumina Is Positioned For This

1. **Declarative API** - `View` and `Style` already work like a retained-mode scene graph
2. **Builder Pattern** - The API is designed for fluent composition, making interpretation straightforward
3. **Cross-platform** - Same code runs on Linux, Windows, macOS, Web (WASM)
4. **Accessibility by default** - AccessKit integration means generated UI is screen-reader accessible automatically
5. **Predictable rendering** - SDF-based rendering produces identical output given identical input

---

## Technical Requirements

### Core Capabilities

| Capability | Priority | Description |
|------------|----------|-------------|
| JSON Schema | P0 | Parse UI descriptions from JSON matching `View`/`Style` structs |
| Runtime interpretation | P0 | Render UI without Rust compilation using `View` builders |
| Action dispatch | P0 | Connect UI events to agent-defined actions |
| Interactive Styles | P1 | Support hover/focus/pressed states via `InteractiveStyles` |
| Validation | P1 | Schema validation with detailed errors |
| Focus Management | P1 | Support `tab_index` and `focus_group` |
| Text Layout | P1 | Support complex text properties (shadows, outlines) |

### Performance Targets

| Metric | Target | Rationale |
|--------|--------|-----------|
| Schema parse time | <1ms for 100 nodes | Agents may regenerate frequently |
| First render | <16ms | Single frame at 60fps |
| Update render | <8ms | Smooth transitions |
| Memory per node | <1KB | Support thousands of ephemeral elements |

---

## LuminaML Schema Specification

This schema mirrors the internal Rust `View`, `Style`, and `TextContent` structs.

### Root Document

```json
{
  "$schema": "https://lumina.dev/schemas/luminaml/v1.json",
  "version": "1.0",
  "root": { /* ViewNode */ },
  "theme": { /* optional ThemeOverrides */ },
  "actions": { /* optional ActionDefinitions */ }
}
```

### ViewNode

```json
{
  "type": "container" | "text" | "button" | "image" | "input" | "list" | "grid",
  "id": "optional-stable-id",
  "style": { /* StyleProperties */ },
  "children": [ /* ViewNode[] */ ],
  
  // Text Content (optional)
  "text": {
    "content": "Hello World",
    "fontSize": 16.0,
    "lineHeight": 20.0,
    "color": "#000000",
    "align": "left" | "center" | "right",
    "valign": "top" | "center" | "bottom",
    "overflow": "visible" | "ellipsis" | "clip",
    "maxLines": 3,
    "shadow": { "color": "#000000", "offset": [2, 2], "blur": 4.0 },
    "outline": { "color": "#FFFFFF", "width": 1.0 }
  },

  // Custom Component Properties
  "props": {
    "src": "image.png",
    "placeholder": "Enter text...",
    "value": "Current value",
    "variant": "primary"
  },

  // Focus Navigation
  "tabIndex": 0,
  "focusGroup": "toolbar/main",
  "focusable": true,

  // Event Handlers
  "on": {
    "click": { "action": "submit", "data": { "id": "btn_1" } },
    "doubleClick": { "action": "reset" },
    "hover": { "action": "tooltip", "data": { "text": "Help" } },
    "focus": { "action": "focus_gained" },
    "blur": { "action": "focus_lost" },
    "change": { "action": "input_change" }
  },

  // Interactive Styles
  "interactive": {
    "hover": { "background": "#555555", "scale": [1.1, 1.1] },
    "focused": { "outline": { "width": 2.0, "color": "#0000FF" } },
    "pressed": { "background": "#333333" },
    "disabled": { "opacity": 0.5 },
    "transition": { "duration": 0.2, "ease": "easeInOut" }
  },

  // Accessibility
  "a11y": {
    "label": "Submit form",
    "role": "button",
    "disabled": false,
    "hidden": false
  }
}
```

### StyleProperties

Maps directly to `src/api/style/style.rs`.

```json
{
  // Layout
  "width": 100 | "50%" | "auto",
  "height": 100 | "50%" | "auto",
  "minWidth": 50,
  "maxWidth": 500,
  "minHeight": 50,
  "maxHeight": 500,
  
  "flexDirection": "row" | "column",
  "justifyContent": "start" | "center" | "end" | "space-between" | "space-around" | "space-evenly",
  "alignItems": "start" | "center" | "end" | "stretch",
  "flexGrow": 1.0,
  "flexShrink": 1.0,
  "gap": 8.0,
  
  "padding": [10, 20, 10, 20], // top, right, bottom, left
  "margin": [0, 0, 10, 0],

  // Position
  "position": "relative" | "absolute",
  "inset": { "top": 0, "right": 0, "bottom": 0, "left": 0 },
  "zIndex": 10,

  // Visual
  "background": "#ffffff" | "rgba(255,255,255,0.5)",
  "cornerRadii": [8, 8, 8, 8],
  
  "border": { "width": 1.0, "color": "#cccccc" },
  "outline": { "width": 2.0, "color": "#0000ff", "offset": 2.0 },
  
  "shadow": { "softness": 4.0, "color": "rgba(0,0,0,0.2)", "offset": [0, 4] },
  "opacity": 1.0,
  
  // Advanced Visuals
  "backdropBlur": 10.0,
  "distortion": 0.0, // SDF wobble
  
  // Gradients
  "gradient": {
    "start": "#ff0000",
    "end": "#0000ff",
    "angle": 45.0
  },

  // Transforms
  "skewX": 0.1,
  "rotation": 0.0, // radians
  "transformOrigin": [0.5, 0.5],
  "translation": [0, -2],
  "scale3d": [1.0, 1.0, 1.0],

  // Shape
  "shape": "roundedRect" | "ellipse" | "triangle_down",
  
  // Cursor
  "cursor": "default" | "pointer" | "text" | "notAllowed"
}
```

---

## Runtime Interpreter

### Implementation Strategy

The interpreter should use `serde_json` to parse the schema and strictly map it to `View` builder methods.

```rust
// src/interpreter/builder.rs

pub fn build_view(node: &LuminaMLNode) -> View {
    let mut view = View::new();

    // 1. Apply Style
    view = view.style(map_style(&node.style));

    // 2. Apply Text Content
    if let Some(text) = &node.text {
        view = view.text(&text.content)
                   .font_size(text.font_size)
                   .text_color(parse_color(&text.color));
        // ... apply other text props
    }

    // 3. Apply Event Handlers
    // We attach generic handlers that dispatch actions
    if let Some(handlers) = &node.on {
        if let Some(click) = &handlers.click {
            let action = click.action.clone();
            let data = click.data.clone();
            view = view.on_click(move |_| {
                dispatch_action(&action, &data);
                EventResult::Consume
            });
        }
        // ... map other handlers
    }

    // 4. Apply Interactive Styles
    if let Some(interactive) = &node.interactive {
        if let Some(hover) = &interactive.hover {
            view = view.hover_style(map_style_override(hover));
        }
        // ... map focus/pressed/disabled
    }

    // 5. Apply Focus Properties
    if let Some(idx) = node.tab_index {
        view = view.tab_index(idx);
    }
    if let Some(group) = &node.focus_group {
        view = view.focus_group(group);
    }

    // 6. Recurse Children
    for child in &node.children {
        view = view.child(build_view(child));
    }

    view
}
```

---

## Action System

### Design Philosophy

Actions are **semantic intents**. The agent provides a string identifier (`"submit"`) and a JSON payload. The host application provides the callback.

### Integration

```rust
// Host Application
let interpreter = LuminaInterpreter::new();

// Register global handler
interpreter.on_action(|action, data| {
    match action {
        "submit" => handle_submit(data),
        "navigate" => router.push(data["path"]),
        _ => log::warn!("Unknown action: {}", action),
    }
});

// Render generic closure in View
// The closure captures the channel/callback to the interpreter
```

---

## Implementation Assessment

### Level of Effort
**Estimate: 3 Weeks (1 Developer)**

1.  **Schema Definition (3 days):** Defining `serde` structs that match `LuminaML` spec and map to internal types.
2.  **Style & Property Mapping (5 days):** Implementing the translation layer between JSON and `Style`/`View` builders. There are ~50 properties to map.
3.  **Action System & Events (3 days):** wiring up the generic event handlers and the callback system.
4.  **Interactive Styles (2 days):** Mapping the state-based overrides.
5.  **Testing & Validation (5 days):** Unit tests for parsing, integration tests for rendering, error handling for malformed JSON.

### Module Complexity
**Rating: High**

*   **Strict Typing:** Rust's strong typing requires careful handling of JSON (which is loosely typed). `serde` helps, but the mapping logic (`json value -> enum variant`) is verbose.
*   **Event Closures:** We cannot serialize the `View` directly because it contains closures. The interpreter must act as a factory that *generates* these closures based on data.
*   **API Surface Area:** The `Style` struct is large. Maintaining parity between the JSON schema and the Rust struct requires discipline or code generation.

### API Gaps

*   **Data Binding:** Currently, `View` doesn't support "data binding" (e.g., `text: "{user.name}"`). The interpreter handles static generation. Dynamic updates require re-parsing/diffing.
*   **Text Input State:** `TextInput` widgets in `lumina-ui` manage their own state. The interpreter needs a way to extract this state for `submit` actions.

---

## Implementation Plan



1.  **Core Schema & Builder**

    *   Define `LuminaML` structs in `src/interpreter/schema.rs`.

    *   Implement `LuminaInterpreter::parse(json) -> View`.

    *   Map basic layout and visual style properties.



2.  **Advanced Styling**

    *   Map `InteractiveStyles` (hover, focus).

    *   Map `TextContent` complex properties (shadows, outlines).

    *   Map gradients and materials.



3.  **Interaction**

    *   Implement `Action` dispatch system.

    *   Wire up `on_click`, `on_change`, `on_submit`.

    *   Implement `tab_index` and `focus_group` mapping.



4.  **Documentation**

    *   Generate JSON Schema file for validation.

    *   Write "Agent Guide" for LLM prompting.
