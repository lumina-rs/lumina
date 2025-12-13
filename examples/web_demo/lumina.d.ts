/**
 * Lumina WASM TypeScript Type Definitions
 *
 * These types describe the JavaScript API exposed by Lumina when compiled to WASM.
 * Use these for TypeScript projects integrating with Lumina.
 *
 * NOTE: For production use, prefer auto-generated types from wasm-pack:
 *   wasm-pack build --target web
 *
 * This generates accurate .d.ts files directly from the #[wasm_bindgen] annotations.
 * This manual file serves as documentation and a reference for the API shape.
 *
 * @packageDocumentation
 */

declare module "lumina-wasm" {
  /**
   * Initialize the WASM module.
   * Must be called before using any Lumina types.
   *
   * @example
   * ```typescript
   * import init, { LuminaApp } from 'lumina-wasm';
   *
   * async function main() {
   *   await init();
   *   const app = await LuminaApp.create('my-canvas');
   * }
   * ```
   */
  export default function init(): Promise<void>;

  /**
   * Main Lumina application instance.
   *
   * Create one instance per canvas element. Handles GPU initialization,
   * rendering, and state management.
   *
   * @example
   * ```typescript
   * const app = await LuminaApp.create('canvas-id');
   * app.render_clear(0.1, 0.1, 0.2);
   * console.log(`FPS: ${app.fps()}`);
   * ```
   */
  export class LuminaApp {
    /**
     * Create a new Lumina app attached to a canvas element.
     *
     * @param canvasId - The DOM ID of the canvas element
     * @throws If canvas not found or GPU initialization fails
     */
    static create(canvasId: string): Promise<LuminaApp>;

    /**
     * Register a number signal with the app.
     * @param name - Signal identifier
     * @param signal - The NumberSignal instance
     */
    register_number_signal(name: string, signal: NumberSignal): void;

    /**
     * Get the value of a registered number signal.
     * @param name - Signal identifier
     * @returns The signal value, or undefined if not found
     */
    get_number_signal(name: string): number | undefined;

    /**
     * Register a string signal with the app.
     * @param name - Signal identifier
     * @param signal - The StringSignal instance
     */
    register_string_signal(name: string, signal: StringSignal): void;

    /**
     * Get the value of a registered string signal.
     * @param name - Signal identifier
     * @returns The signal value, or undefined if not found
     */
    get_string_signal(name: string): string | undefined;

    /**
     * Register a boolean signal with the app.
     * @param name - Signal identifier
     * @param signal - The BoolSignal instance
     */
    register_bool_signal(name: string, signal: BoolSignal): void;

    /**
     * Get the value of a registered boolean signal.
     * @param name - Signal identifier
     * @returns The signal value, or undefined if not found
     */
    get_bool_signal(name: string): boolean | undefined;

    /**
     * Handle canvas resize.
     * Call when the canvas size changes.
     */
    handle_resize(): void;

    /**
     * Resize the canvas to the specified logical size.
     * @param logicalWidth - Width in CSS pixels
     * @param logicalHeight - Height in CSS pixels
     */
    resize_to_logical(logicalWidth: number, logicalHeight: number): void;

    /** Get the current frames per second. */
    fps(): number;

    /** Get the device pixel ratio. */
    device_pixel_ratio(): number;

    /** Get canvas width in physical pixels. */
    width(): number;

    /** Get canvas height in physical pixels. */
    height(): number;

    /** Get canvas width in logical (CSS) pixels. */
    logical_width(): number;

    /** Get canvas height in logical (CSS) pixels. */
    logical_height(): number;

    /** Update FPS calculation. Call once per frame. */
    update_fps(): void;

    /**
     * Render a frame with a clear color.
     *
     * @param r - Red component (0.0-1.0)
     * @param g - Green component (0.0-1.0)
     * @param b - Blue component (0.0-1.0)
     */
    render_clear(r: number, g: number, b: number): void;

    /**
     * Render a colored rectangle.
     *
     * @param x - X position in logical pixels
     * @param y - Y position in logical pixels
     * @param width - Width in logical pixels
     * @param height - Height in logical pixels
     * @param r - Red fill (0.0-1.0)
     * @param g - Green fill (0.0-1.0)
     * @param b - Blue fill (0.0-1.0)
     * @param a - Alpha fill (0.0-1.0)
     * @param bgR - Background red (0.0-1.0)
     * @param bgG - Background green (0.0-1.0)
     * @param bgB - Background blue (0.0-1.0)
     */
    render_rect(
      x: number,
      y: number,
      width: number,
      height: number,
      r: number,
      g: number,
      b: number,
      a: number,
      bgR: number,
      bgG: number,
      bgB: number
    ): void;

    /**
     * Render a styled rectangle with rounded corners, border, and shadow.
     *
     * @param x - X position in logical pixels
     * @param y - Y position in logical pixels
     * @param width - Width in logical pixels
     * @param height - Height in logical pixels
     * @param r - Red fill (0.0-1.0)
     * @param g - Green fill (0.0-1.0)
     * @param b - Blue fill (0.0-1.0)
     * @param a - Alpha fill (0.0-1.0)
     * @param radius - Corner radius in logical pixels
     * @param borderWidth - Border width in logical pixels
     * @param borderR - Border red (0.0-1.0)
     * @param borderG - Border green (0.0-1.0)
     * @param borderB - Border blue (0.0-1.0)
     * @param borderA - Border alpha (0.0-1.0)
     * @param shadowBlur - Shadow blur radius
     * @param shadowOffsetX - Shadow X offset
     * @param shadowOffsetY - Shadow Y offset
     * @param bgR - Background red (0.0-1.0)
     * @param bgG - Background green (0.0-1.0)
     * @param bgB - Background blue (0.0-1.0)
     */
    render_styled_rect(
      x: number,
      y: number,
      width: number,
      height: number,
      r: number,
      g: number,
      b: number,
      a: number,
      radius: number,
      borderWidth: number,
      borderR: number,
      borderG: number,
      borderB: number,
      borderA: number,
      shadowBlur: number,
      shadowOffsetX: number,
      shadowOffsetY: number,
      bgR: number,
      bgG: number,
      bgB: number
    ): void;

    /**
     * Advance animation time.
     * @param deltaSeconds - Time since last frame in seconds
     */
    advance_time(deltaSeconds: number): void;

    /**
     * Get the current animation time in seconds.
     */
    time(): number;

    // ========================================================================
    // Batch Rendering API
    // ========================================================================

    /**
     * Begin a new frame for batch rendering.
     *
     * Clears the pending quad buffer. Call this at the start of each frame,
     * then use `draw_rect()` and `draw_styled_rect()` to queue shapes,
     * and finally call `end_frame()` to render everything at once.
     *
     * @example
     * ```typescript
     * function render() {
     *     app.begin_frame();
     *     app.draw_rect(10, 10, 100, 50, 1.0, 0.0, 0.0, 1.0);
     *     app.draw_rect(120, 10, 100, 50, 0.0, 1.0, 0.0, 1.0);
     *     app.end_frame(0.1, 0.1, 0.2);
     * }
     * ```
     */
    begin_frame(): void;

    /**
     * Queue a colored rectangle for batch rendering.
     *
     * The rectangle won't be drawn until `end_frame()` is called.
     * All coordinates are in logical (CSS) pixels.
     *
     * @param x - X position in logical pixels
     * @param y - Y position in logical pixels
     * @param width - Width in logical pixels
     * @param height - Height in logical pixels
     * @param r - Red fill (0.0-1.0)
     * @param g - Green fill (0.0-1.0)
     * @param b - Blue fill (0.0-1.0)
     * @param a - Alpha fill (0.0-1.0)
     */
    draw_rect(
      x: number,
      y: number,
      width: number,
      height: number,
      r: number,
      g: number,
      b: number,
      a: number
    ): void;

    /**
     * Queue a styled rectangle for batch rendering.
     *
     * The rectangle won't be drawn until `end_frame()` is called.
     * All coordinates are in logical (CSS) pixels.
     *
     * @param x - X position in logical pixels
     * @param y - Y position in logical pixels
     * @param width - Width in logical pixels
     * @param height - Height in logical pixels
     * @param r - Red fill (0.0-1.0)
     * @param g - Green fill (0.0-1.0)
     * @param b - Blue fill (0.0-1.0)
     * @param a - Alpha fill (0.0-1.0)
     * @param radius - Corner radius in logical pixels
     * @param borderWidth - Border width in logical pixels
     * @param borderR - Border red (0.0-1.0)
     * @param borderG - Border green (0.0-1.0)
     * @param borderB - Border blue (0.0-1.0)
     * @param borderA - Border alpha (0.0-1.0)
     * @param shadowBlur - Shadow blur radius
     * @param shadowOffsetX - Shadow X offset
     * @param shadowOffsetY - Shadow Y offset
     */
    draw_styled_rect(
      x: number,
      y: number,
      width: number,
      height: number,
      r: number,
      g: number,
      b: number,
      a: number,
      radius: number,
      borderWidth: number,
      borderR: number,
      borderG: number,
      borderB: number,
      borderA: number,
      shadowBlur: number,
      shadowOffsetX: number,
      shadowOffsetY: number
    ): void;

    /**
     * End frame and render all queued shapes.
     *
     * Renders all shapes queued with `draw_rect()` and `draw_styled_rect()`
     * since the last `begin_frame()` call.
     *
     * @param bgR - Background red (0.0-1.0)
     * @param bgG - Background green (0.0-1.0)
     * @param bgB - Background blue (0.0-1.0)
     */
    end_frame(bgR: number, bgG: number, bgB: number): void;
  }

  /**
   * A reactive number signal.
   *
   * @example
   * ```typescript
   * const counter = new NumberSignal(0);
   * counter.set(42);
   * console.log(counter.get()); // 42
   * ```
   */
  export class NumberSignal {
    /**
     * Create a new number signal with an initial value.
     * @param initial - Initial value
     */
    constructor(initial: number);

    /** Get the current value. */
    get(): number;

    /** Set a new value. */
    set(value: number): void;
  }

  /**
   * A reactive string signal.
   *
   * @example
   * ```typescript
   * const name = new StringSignal('');
   * name.set('Lumina');
   * console.log(name.get()); // 'Lumina'
   * ```
   */
  export class StringSignal {
    /**
     * Create a new string signal with an initial value.
     * @param initial - Initial value
     */
    constructor(initial: string);

    /** Get the current value. */
    get(): string;

    /** Set a new value. */
    set(value: string): void;
  }

  /**
   * A reactive boolean signal.
   *
   * @example
   * ```typescript
   * const visible = new BoolSignal(false);
   * visible.toggle();
   * console.log(visible.get()); // true
   * ```
   */
  export class BoolSignal {
    /**
     * Create a new boolean signal with an initial value.
     * @param initial - Initial value
     */
    constructor(initial: boolean);

    /** Get the current value. */
    get(): boolean;

    /** Set a new value. */
    set(value: boolean): void;

    /** Toggle the value. */
    toggle(): void;
  }

  /**
   * Request an animation frame callback.
   *
   * @param callback - Function to call on next frame
   * @returns Frame request ID for cancellation
   */
  export function request_animation_frame(callback: FrameRequestCallback): number;

  /**
   * Cancel a pending animation frame request.
   *
   * @param id - Frame request ID from request_animation_frame
   */
  export function cancel_animation_frame(id: number): void;

  /**
   * Get the current high-resolution timestamp in milliseconds.
   * Uses performance.now() internally.
   */
  export function now(): number;

  /**
   * Web accessibility bridge for screen reader support.
   *
   * Creates visually-hidden DOM elements with ARIA attributes
   * that mirror Lumina's accessibility tree.
   */
  export class WebAccessibilityBridge {
    /**
     * Create a bridge attached to an existing container element.
     * @param container - DOM element to hold accessibility nodes
     */
    constructor(container: Element);

    /**
     * Create a bridge with a new container element.
     * @param containerId - ID to assign to the new container
     */
    static create_with_container(containerId: string): WebAccessibilityBridge;

    /**
     * Sync accessibility state to the DOM.
     * @param nodes - Array of accessibility attribute objects
     */
    sync(nodes: AccessibilityAttrs[]): void;

    /** Clear all accessibility nodes. */
    clear(): void;

    /** Get the number of active accessibility nodes. */
    node_count(): number;
  }

  /**
   * Accessibility attributes for a UI element.
   */
  export interface AccessibilityAttrs {
    /** Semantic role (e.g., 'button', 'slider', 'checkbox') */
    role?: Role;
    /** Human-readable label */
    label?: string;
    /** Extended description */
    description?: string;
    /** Whether the element is disabled */
    disabled?: boolean;
    /** Whether the element is hidden from accessibility */
    hidden?: boolean;
    /** Live region behavior */
    live?: Live;
    /** Current value (for sliders, inputs) */
    value?: string;
    /** Minimum value */
    valueMin?: number;
    /** Maximum value */
    valueMax?: number;
    /** Expanded state (for accordions, menus) */
    expanded?: boolean;
    /** Selected state (for tabs, list items) */
    selected?: boolean;
    /** Checked state (for checkboxes) */
    checked?: boolean;
    /** Required field */
    required?: boolean;
    /** Keyboard shortcut */
    keyboardShortcut?: string;
  }

  /**
   * Semantic role for accessibility.
   */
  export type Role =
    | "GenericContainer"
    | "Button"
    | "Label"
    | "TextField"
    | "Checkbox"
    | "RadioButton"
    | "List"
    | "ListItem"
    | "Image"
    | "Link"
    | { Heading: { level: number } }
    | "StaticText"
    | "Group"
    | "Main"
    | "Navigation"
    | "Search"
    | "Slider"
    | "ProgressBar"
    | "Tab"
    | "TabPanel"
    | "Menu"
    | "MenuItem"
    | "Dialog"
    | "Alert"
    | "Toolbar"
    | "Tree"
    | "TreeItem";

  /**
   * Live region announcement behavior.
   */
  export type Live = "Off" | "Polite" | "Assertive";
}
