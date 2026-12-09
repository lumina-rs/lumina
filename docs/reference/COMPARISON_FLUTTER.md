# Lumina vs. Flutter: Architectural Comparison

This document provides a technical comparison between **Lumina** and **Google Flutter**. While both frameworks share a fundamental philosophy—bypassing native OS widgets in favor of drawing their own UI—they diverge significantly in implementation, language choice, and rendering technology.

## 1. The Core Philosophy: The "Canvas" Model

Both frameworks reject the traditional "Native Wrapper" approach (used by React Native or Electron). Instead, they behave like **game engines**.

| Feature | Flutter | Lumina |
| :--- | :--- | :--- |
| **Widget Strategy** | **Emulated.** Recreates iOS/Android widgets (Cupertino/Material) inside the engine. | **Emulated.** Recreates native-feeling controls entirely in software. |
| **OS Interaction** | Requests a single "Canvas" (Surface) from the OS and draws every pixel manually. | Requests a single "Canvas" (via `winit`/`wgpu`) and draws every pixel manually. |
| **Consistency** | Pixel-perfect identical rendering across all platforms. | Pixel-perfect identical rendering across all platforms. |

## 2. Language & Runtime

This is the most significant differentiator. It determines application size, startup speed, and performance characteristics.

### Flutter (Dart)
*   **Runtime Required:** Even when compiled Ahead-of-Time (AOT), Flutter apps must bundle the **Dart Runtime**.
*   **Memory Management:** Uses **Garbage Collection (GC)**. The runtime must periodically pause execution to reclaim memory. This can lead to non-deterministic "jank" (dropped frames) during heavy animations if the GC runs at the wrong moment.
*   **Binary Size:** Higher floor due to the bundled runtime and graphics engine (Skia/Impeller).

### Lumina (Rust)
*   **Zero Runtime:** Compiles to raw machine code. No VM, no interpreter.
*   **Memory Management:** **Manual/Compile-time.** Rust's borrow checker ensures memory safety without a Garbage Collector. Performance is deterministic—there are no GC pauses to cause jank.
*   **Binary Size:** Extremely minimal. Unused features are stripped at compile time. Ideal for WASM and Embedded contexts.

## 3. Rendering Technology

### Flutter (Rasterization)
*   **Engine:** Uses Skia (legacy) or Impeller (modern).
*   **Method:** Rasterization. Shapes are converted into pixels at the current screen resolution.
*   **Physics:** Typically coupled to the display refresh rate (e.g., physics updates happen 60 or 120 times per second).

### Lumina (SDF + Decoupled Physics)
*   **Engine:** Custom `wgpu`-based compositor.
*   **Method:** **Signed Distance Fields (SDF).** Instead of drawing pixels, Lumina sends mathematical formulas of shapes to the GPU.
    *   **Result:** Infinite resolution. You can zoom in indefinitely without pixelation. Shadows, borders, and corners are calculated mathematically per pixel.
*   **Physics:** **Decoupled 240Hz Loop.** Lumina runs UI logic/physics at a fixed 240Hz, regardless of the monitor's refresh rate. It interpolates the state for the render pass. This ensures consistent physics behavior on everything from a 60Hz laptop to a 144Hz gaming monitor.

## 4. Visual Aesthetics & Refractive Glass

### Flutter
*   **Standard:** Supports standard rounded corners (circular arcs) and Gaussian blurs.
*   **Advanced:** Achieving "Squircle" (superellipse) corners or true light refraction requires third-party packages or writing custom shaders (GLSL) manually.

### Lumina
*   **Standard:** Built-in support for next-generation UI aesthetics.
    *   **Squircles:** The `corner_smoothing` property is native to the renderer.
    *   **Refraction:** Native support for Index of Refraction (IOR) and displacement maps for true "glass" physics.
    *   **Lighting:** Specular highlights and surface lighting are baked into the default shader pipeline.

## 5. Web (WASM) & Embedded Implications

### Web Assembly (WASM)
*   **Flutter:** Heavy. Requires downloading the Dart runtime and CanvasKit (~2MB+). Initial load times can be slow.
*   **Lumina:** Lightweight. Compiles directly to WASM with no runtime overhead. Potential for sub-500KB applications that load instantly.

### Embedded Systems
*   **Flutter:** Requires a system capable of running the Dart VM (e.g., Linux with decent RAM). Difficult to run on microcontrollers.
*   **Lumina:** Can run on low-power, constrained hardware where a full language runtime would be prohibitive.

## Summary

**Flutter** is the "Safe Bet." It prioritizes developer velocity with a high-level language (Dart) and a massive ecosystem of existing plugins. It is mobile-first.

**Lumina** is the "Formula 1 Car." It trades the ease of a Garbage Collected language for the raw performance, determinism, and minimal footprint of Rust. It leverages modern GPU techniques (SDFs) natively to achieve visual fidelity that requires custom engineering in other frameworks. It is Desktop/Linux-first.
