# Hot Reloading Architecture: The "Action-Driven" Approach

**Status:** Draft / Proposal
**Context:** Bringing Flutter-like rapid iteration to Lumina's Rust architecture.

## Executive Summary

Traditional C++/Rust hot reloading relies on dynamic libraries (DLLs) sharing mutable memory with a host executable. This is notoriously fragile: changing a struct definition in the DLL causes memory corruption when the Host (which uses the old definition) tries to access it.

We propose a **Functional, Action-Driven Architecture**. Instead of sharing mutable state, we separate the application into **Host** (Persistent) and **Guest** (Ephemeral). The Guest is a pure function that takes a read-only snapshot of State and returns a View. User interactions emit data-driven **Actions** (enums) rather than executing closures, ensuring the boundary remains safe.

## Architecture Overview

### 1. The Separation of Concerns

| Component | Type | Lifecycle | Responsibility |
|-----------|------|-----------|----------------|
| **Host** | Executable (`.exe`) | Permanent | • Owns `winit::Window`, `wgpu::Device`, `EventLoop`<br>• Owns the **Application State** (Data)<br>• Handles filesystem watching & DLL reloading<br>• Processes **Actions** to mutate state |
| **Guest** | Dynamic Lib (`.dylib`) | Ephemeral | • Defines the UI layout (`fn view(...)`)<br>• Defines the Logic (`fn update(...)`)<br>• **Stateless**: Contains no persistent data |
| **Protocol** | Shared Crate | Permanent | • Defines `struct AppState`<br>• Defines `enum Action`<br>• Defines the ABI surface |

### 2. The Data Flow

1.  **Render Loop (Host):**
    *   Host detects a frame is needed.
    *   Host calls Guest: `guest.view(&state) -> View<Action>`.
    *   Guest constructs the UI tree. Event handlers in the tree are **not** closures that capture state. Instead, they are generic handlers that emit `Action` enums.
    *   *Example:* `button("Save").on_click(Action::SaveFile)`
    *   Host renders the `View`.

2.  **Interaction Loop (Host):**
    *   User clicks "Save".
    *   Lumina's event system dispatches the `Action::SaveFile` value.
    *   Host calls Guest: `guest.update(&mut state, Action::SaveFile)`.
    *   Guest modifies the state (e.g., `state.is_saving = true`).
    *   *Note:* Since `update` is in the Guest, you **can** hot-reload business logic, provided `AppState` layout hasn't changed.

## Technical Implementation

### Phase 1: The "Protocol" Crate

This crate is a dependency of both Host and Guest. It must change rarely, as changing it requires recompiling both.

```rust
// crate: my_app_protocol

#[derive(Clone, Serialize, Deserialize)] // Serde ensures safety across ABI
pub struct AppState {
    pub counter: i32,
    pub user_text: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum Action {
    Increment,
    UpdateText(String),
}

// The Interface the DLL must export
pub trait GameApi {
    fn view(&self, state: &AppState) -> View<Action>;
    fn update(&self, state: &mut AppState, action: Action);
}
```

### Phase 2: The Guest (DLL)

This is where the user writes their code. It compiles fast and reloads instantly.

```rust
// crate: my_app_logic (cdylib)

use my_app_protocol::{AppState, Action};

#[no_mangle]
pub extern "C" fn view(state: &AppState) -> View<Action> {
    vstack((
        label(&format!("Count: {}", state.counter)),
        button("Increment").on_click(Action::Increment),
    ))
}

#[no_mangle]
pub extern "C" fn update(state: &mut AppState, action: Action) {
    match action {
        Action::Increment => state.counter += 1,
        Action::UpdateText(s) => state.user_text = s,
    }
}
```

### Phase 3: The Host (Runner)

The Host uses `libloading` to swap the implementation pointer safely.

```rust
// crate: my_app_runner (bin)

struct HotReloadHost {
    lib: Library,
    state: AppState,
}

impl HotReloadHost {
    fn on_file_change(&mut self) {
        // 1. Wait for compilation lock
        // 2. Unload old lib (CRITICAL: Drops all Views first)
        // 3. Load new lib
        // 4. Resolve symbols `view` and `update`
    }

    fn frame(&mut self) {
        let view_fn = self.lib.get(b"view");
        let view_tree = view_fn(&self.state);
        renderer.render(view_tree);
    }
}
```

## Critical Architectural Shifts

### 1. The Closure Problem (Major API Change)
Current Lumina code uses closures extensively:
```rust
// Current Lumina (Closure-based)
button("Click").on_click(|_| { println!("Hi"); EventResult::Consume })
```

This is **fatal** for hot reloading. Closures compile to anonymous structs containing captured environment. If the code lives in the DLL, the closure's vtable lives in the DLL. When the DLL unloads, the Host crashes if it tries to call (or drop) that closure.

**The Solution: Generic Views**
We must refactor `View` to be generic over the message type, similar to Iced or Elm.

```rust
// New Definition
pub struct View<Message> {
    // ... styles, children ...
    handlers: EventHandlers<Message>,
}

pub struct EventHandlers<Message> {
    pub on_click: Option<Message>, // Just data! Safe to pass across boundary.
}
```

**Backward Compatibility Strategy:**
To avoid breaking the entire ecosystem, we can use a type alias for the default case:
```rust
// For standard users (no hot reload):
pub type Callback = Box<dyn Fn(&PointerEvent) -> EventResult>;
pub type View = View<Callback>; 

// For hot reload users:
type HotView = View<Action>;
```
*Note: This requires `View` implementation to handle `Message` being either a closure or data. This might require a trait `EventHandler<T>`.*

### 2. State Safety: Serialization vs. ABI
**The Risk:** If you change `struct AppState` in the Guest (add a field) but don't recompile the Host, the memory layouts diverge. The Guest reads garbage data from the Host's pointer.

**The Solution: Hybrid Serialization**
We recommend a hybrid approach to balance safety and performance.

*   **Dev Mode (Hot Reloading):**
    *   Host serializes `AppState` to JSON/Bincode.
    *   Guest receives `&[u8]`, deserializes to its own version of `AppState`.
    *   Guest returns `View` serialization (or `View` constructed from ABI-stable types).
    *   **Result:** 100% Crash Proof. If structs don't match, Serde errors gracefully.
    
*   **Release Mode (Static Linking):**
    *   Host and Guest are compiled together into one binary.
    *   Direct function calls. Zero overhead. `#[repr(C)]` not needed.

## Roadmap

1.  **Refactor `View` (Core):** 
    *   Make `View` generic: `pub struct View<Msg = DefaultHandler>`.
    *   Update `EventHandlers` to store `Msg`.
    *   Update `ViewTree` to dispatch `Msg` to a global handler.
    *   *Impact:* High. Touches almost every file in `lumina-ui`.

2.  **Create `lumina-hot` Crate:** 
    *   A scaffold/runner that handles the file watching and `libloading` boilerplate.
    *   Implements the "Hybrid Serialization" bridge.

3.  **Proof of Concept:** 
    *   A simple counter app that splits into `host/` and `logic/` folders.
    *   Verify that `lumina` can support both paradigms without degradation.
