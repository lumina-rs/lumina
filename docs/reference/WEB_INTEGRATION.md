# Lumina Web Integration Guide

This guide covers integrating Lumina into web applications using popular JavaScript frameworks.

## Table of Contents

- [Getting Started](#getting-started)
- [Building for Web](#building-for-web)
- [TypeScript Support](#typescript-support)
- [React Integration](#react-integration)
- [Vue Integration](#vue-integration)
- [Svelte Integration](#svelte-integration)
- [Vanilla JavaScript](#vanilla-javascript)
- [Accessibility](#accessibility)
- [Performance Tips](#performance-tips)
- [Troubleshooting](#troubleshooting)

## Getting Started

### Prerequisites

- [Rust](https://rustup.rs/) with the `wasm32-unknown-unknown` target
- [wasm-pack](https://rustwasm.github.io/wasm-pack/installer/) for building WASM packages
- [Node.js](https://nodejs.org/) 18+ for npm package management

### Install wasm-pack

```bash
cargo install wasm-pack
```

### Add WASM target

```bash
rustup target add wasm32-unknown-unknown
```

## Building for Web

### Option 1: Using wasm-pack (Recommended)

Build a npm-ready package with auto-generated TypeScript definitions:

```bash
# Build for web (ES modules)
wasm-pack build --target web --out-dir pkg

# Build for bundlers (webpack, vite, etc.)
wasm-pack build --target bundler --out-dir pkg

# Build optimized release
wasm-pack build --target web --release --out-dir pkg
```

The output `pkg/` directory contains:
- `lumina_bg.wasm` - The WASM binary
- `lumina.js` - JavaScript glue code
- `lumina.d.ts` - TypeScript definitions (auto-generated)
- `package.json` - npm package manifest

### Option 2: Using Trunk (Development)

For rapid development with hot-reloading:

```bash
# Install trunk
cargo install trunk

# Serve with hot-reload
cd examples/web_demo
trunk serve

# Build for production
trunk build --release
```

## TypeScript Support

### Auto-Generated Types

When building with wasm-pack, TypeScript definitions are generated automatically from your `#[wasm_bindgen]` annotations:

```bash
wasm-pack build --target web
```

Import with full type safety:

```typescript
import init, { LuminaApp, NumberSignal } from './pkg/lumina';

async function main() {
  await init();
  const app = await LuminaApp.create('canvas');  // Fully typed!
}
```

### Manual Type Reference

For documentation purposes, see `examples/web_demo/lumina.d.ts` for the complete API type definitions.

## React Integration

### Basic Setup

```tsx
import { useEffect, useRef, useCallback } from 'react';
import init, { LuminaApp } from 'lumina-wasm';

interface LuminaCanvasProps {
  width?: number;
  height?: number;
  onReady?: (app: LuminaApp) => void;
}

export function LuminaCanvas({ width = 800, height = 600, onReady }: LuminaCanvasProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const appRef = useRef<LuminaApp | null>(null);
  const frameIdRef = useRef<number>(0);

  useEffect(() => {
    let mounted = true;

    async function setup() {
      await init();

      if (!mounted || !canvasRef.current) return;

      // Set canvas size with device pixel ratio
      const dpr = window.devicePixelRatio || 1;
      canvasRef.current.width = width * dpr;
      canvasRef.current.height = height * dpr;

      const app = await LuminaApp.create('lumina-canvas');
      appRef.current = app;

      if (onReady) {
        onReady(app);
      }

      // Start render loop
      function render() {
        if (!mounted || !appRef.current) return;

        appRef.current.render_clear(0.1, 0.1, 0.2);
        appRef.current.update_fps();

        frameIdRef.current = requestAnimationFrame(render);
      }

      render();
    }

    setup();

    return () => {
      mounted = false;
      if (frameIdRef.current) {
        cancelAnimationFrame(frameIdRef.current);
      }
    };
  }, [width, height, onReady]);

  return (
    <canvas
      ref={canvasRef}
      id="lumina-canvas"
      style={{ width, height }}
    />
  );
}
```

### With React State

```tsx
import { useState, useCallback } from 'react';
import { LuminaCanvas } from './LuminaCanvas';
import type { LuminaApp, NumberSignal } from 'lumina-wasm';

export function InteractiveDemo() {
  const [app, setApp] = useState<LuminaApp | null>(null);
  const [counter, setCounter] = useState(0);

  const handleReady = useCallback((luminaApp: LuminaApp) => {
    setApp(luminaApp);
  }, []);

  const handleIncrement = () => {
    setCounter(c => c + 1);
    // Update Lumina signal if using reactive state
  };

  return (
    <div>
      <LuminaCanvas onReady={handleReady} />
      <button onClick={handleIncrement}>
        Count: {counter}
      </button>
      {app && <p>FPS: {app.fps().toFixed(1)}</p>}
    </div>
  );
}
```

### Using Signals with React

```tsx
import { useEffect, useRef } from 'react';
import init, { LuminaApp, NumberSignal } from 'lumina-wasm';

export function SignalDemo({ value }: { value: number }) {
  const appRef = useRef<LuminaApp | null>(null);
  const signalRef = useRef<NumberSignal | null>(null);

  useEffect(() => {
    async function setup() {
      await init();

      const app = await LuminaApp.create('signal-canvas');
      const signal = new NumberSignal(value);

      app.register_number_signal('myValue', signal);

      appRef.current = app;
      signalRef.current = signal;
    }

    setup();
  }, []);

  // Update signal when React prop changes
  useEffect(() => {
    if (signalRef.current) {
      signalRef.current.set(value);
    }
  }, [value]);

  return <canvas id="signal-canvas" width={400} height={300} />;
}
```

## Vue Integration

### Composition API

```vue
<script setup lang="ts">
import { ref, onMounted, onUnmounted, watch } from 'vue';
import init, { LuminaApp, NumberSignal } from 'lumina-wasm';

const props = defineProps<{
  width?: number;
  height?: number;
}>();

const canvasRef = ref<HTMLCanvasElement | null>(null);
const app = ref<LuminaApp | null>(null);
const fps = ref(0);

let animationId = 0;
let signal: NumberSignal | null = null;

onMounted(async () => {
  await init();

  if (!canvasRef.value) return;

  const dpr = window.devicePixelRatio || 1;
  canvasRef.value.width = (props.width || 800) * dpr;
  canvasRef.value.height = (props.height || 600) * dpr;

  app.value = await LuminaApp.create('lumina-canvas');
  signal = new NumberSignal(0);
  app.value.register_number_signal('counter', signal);

  function render() {
    if (!app.value) return;

    app.value.render_clear(0.1, 0.1, 0.2);
    app.value.update_fps();
    fps.value = app.value.fps();

    animationId = requestAnimationFrame(render);
  }

  render();
});

onUnmounted(() => {
  if (animationId) {
    cancelAnimationFrame(animationId);
  }
});

// Expose for template
defineExpose({ fps });
</script>

<template>
  <div class="lumina-container">
    <canvas
      ref="canvasRef"
      id="lumina-canvas"
      :style="{ width: `${width || 800}px`, height: `${height || 600}px` }"
    />
    <div class="fps-counter">FPS: {{ fps.toFixed(1) }}</div>
  </div>
</template>

<style scoped>
.lumina-container {
  position: relative;
}

.fps-counter {
  position: absolute;
  top: 10px;
  right: 10px;
  color: white;
  font-family: monospace;
}
</style>
```

### Options API

```vue
<script lang="ts">
import { defineComponent } from 'vue';
import init, { LuminaApp } from 'lumina-wasm';

export default defineComponent({
  name: 'LuminaCanvas',

  props: {
    width: { type: Number, default: 800 },
    height: { type: Number, default: 600 },
  },

  data() {
    return {
      app: null as LuminaApp | null,
      animationId: 0,
    };
  },

  async mounted() {
    await init();

    const canvas = this.$refs.canvas as HTMLCanvasElement;
    const dpr = window.devicePixelRatio || 1;
    canvas.width = this.width * dpr;
    canvas.height = this.height * dpr;

    this.app = await LuminaApp.create('lumina-canvas');
    this.startRenderLoop();
  },

  beforeUnmount() {
    if (this.animationId) {
      cancelAnimationFrame(this.animationId);
    }
  },

  methods: {
    startRenderLoop() {
      const render = () => {
        if (!this.app) return;

        this.app.render_clear(0.1, 0.1, 0.2);
        this.app.update_fps();

        this.animationId = requestAnimationFrame(render);
      };

      render();
    },
  },
});
</script>

<template>
  <canvas
    ref="canvas"
    id="lumina-canvas"
    :style="{ width: `${width}px`, height: `${height}px` }"
  />
</template>
```

## Svelte Integration

### Svelte 5 (Runes)

```svelte
<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import init, { LuminaApp, NumberSignal } from 'lumina-wasm';

  interface Props {
    width?: number;
    height?: number;
  }

  let { width = 800, height = 600 }: Props = $props();

  let canvas: HTMLCanvasElement;
  let app: LuminaApp | null = $state(null);
  let fps = $state(0);
  let animationId = 0;

  onMount(async () => {
    await init();

    const dpr = window.devicePixelRatio || 1;
    canvas.width = width * dpr;
    canvas.height = height * dpr;

    app = await LuminaApp.create('lumina-canvas');

    function render() {
      if (!app) return;

      app.render_clear(0.1, 0.1, 0.2);
      app.update_fps();
      fps = app.fps();

      animationId = requestAnimationFrame(render);
    }

    render();
  });

  onDestroy(() => {
    if (animationId) {
      cancelAnimationFrame(animationId);
    }
  });
</script>

<div class="lumina-container">
  <canvas
    bind:this={canvas}
    id="lumina-canvas"
    style:width="{width}px"
    style:height="{height}px"
  />
  <div class="fps">FPS: {fps.toFixed(1)}</div>
</div>

<style>
  .lumina-container {
    position: relative;
  }

  .fps {
    position: absolute;
    top: 10px;
    right: 10px;
    color: white;
    font-family: monospace;
  }
</style>
```

### Svelte 4 (Stores)

```svelte
<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import { writable } from 'svelte/store';
  import init, { LuminaApp } from 'lumina-wasm';

  export let width = 800;
  export let height = 600;

  let canvas: HTMLCanvasElement;
  let app: LuminaApp | null = null;
  const fps = writable(0);
  let animationId = 0;

  onMount(async () => {
    await init();

    const dpr = window.devicePixelRatio || 1;
    canvas.width = width * dpr;
    canvas.height = height * dpr;

    app = await LuminaApp.create('lumina-canvas');

    function render() {
      if (!app) return;

      app.render_clear(0.1, 0.1, 0.2);
      app.update_fps();
      fps.set(app.fps());

      animationId = requestAnimationFrame(render);
    }

    render();
  });

  onDestroy(() => {
    if (animationId) {
      cancelAnimationFrame(animationId);
    }
  });
</script>

<div class="lumina-container">
  <canvas
    bind:this={canvas}
    id="lumina-canvas"
    style="width: {width}px; height: {height}px"
  />
  <div class="fps">FPS: {$fps.toFixed(1)}</div>
</div>
```

## Vanilla JavaScript

For projects without a framework:

```html
<!DOCTYPE html>
<html>
<head>
  <title>Lumina Demo</title>
  <style>
    body { margin: 0; background: #1a1a2e; }
    #lumina-canvas { width: 100vw; height: 100vh; }
  </style>
</head>
<body>
  <canvas id="lumina-canvas"></canvas>

  <script type="module">
    import init, { LuminaApp, NumberSignal } from './pkg/lumina.js';

    async function main() {
      // Initialize WASM
      await init();

      // Set canvas size
      const canvas = document.getElementById('lumina-canvas');
      const dpr = window.devicePixelRatio || 1;
      canvas.width = window.innerWidth * dpr;
      canvas.height = window.innerHeight * dpr;

      // Create app
      const app = await LuminaApp.create('lumina-canvas');

      // Create a signal
      const counter = new NumberSignal(0);
      app.register_number_signal('counter', counter);

      // Animation loop
      let lastTime = 0;
      function render(timestamp) {
        const dt = lastTime ? (timestamp - lastTime) / 1000 : 0;
        lastTime = timestamp;

        app.advance_time(dt);

        // Render animated content
        const time = app.time();
        const x = 100 + Math.sin(time) * 50;

        app.render_styled_rect(
          x, 100, 200, 100,
          0.2, 0.6, 1.0, 1.0,  // blue fill
          12,                   // corner radius
          2, 1, 1, 1, 0.5,     // white border
          20, 4, 8,            // shadow
          0.1, 0.1, 0.2        // background
        );

        app.update_fps();
        requestAnimationFrame(render);
      }

      requestAnimationFrame(render);

      // Handle resize
      window.addEventListener('resize', () => {
        canvas.width = window.innerWidth * dpr;
        canvas.height = window.innerHeight * dpr;
        app.handle_resize();
      });
    }

    main().catch(console.error);
  </script>
</body>
</html>
```

## Accessibility

An app published to the browser presents the same accessibility tree the desktop build does.
The `Renderer` creates a `WebAccessibilityBridge` for its canvas when the window is set and, every
frame after layout, publishes each reachable view as a DOM element laid over it — roles and state
as ARIA attributes, text as content, `aria-labelledby` for captions, the focused view's element
holding DOM focus. A screen reader's activation, focus move or edit on those elements comes back
as the same `AccessibilityAction` desktop performs. Nothing is required of the app beyond what the
desktop build needs: roles, labels and captions on its views
(see `docs/reference/ACCESSIBILITY_ROLES.md`).

The canvas itself is marked `aria-hidden` and taken out of the tab order by the bridge; leave both
attributes alone in the page. An app that drives the `Compositor` directly creates its own bridge
with `WebAccessibilityBridge::create_with_container` and calls `update` after its own layout.

The bridge's browser tests run in headless Chrome: `./scripts/test_web.sh a11y::web`.

## Performance Tips

### Canvas Sizing

Always account for device pixel ratio:

```typescript
const dpr = window.devicePixelRatio || 1;
canvas.width = logicalWidth * dpr;
canvas.height = logicalHeight * dpr;
canvas.style.width = `${logicalWidth}px`;
canvas.style.height = `${logicalHeight}px`;
```

### Minimize State Updates

Batch signal updates when possible:

```typescript
// Instead of many individual updates
signal1.set(value1);
signal2.set(value2);
signal3.set(value3);

// Consider grouping related state
const state = { value1, value2, value3 };
stateSignal.set(JSON.stringify(state));
```

### Resize Handling

Debounce resize events:

```typescript
let resizeTimeout: number;

window.addEventListener('resize', () => {
  clearTimeout(resizeTimeout);
  resizeTimeout = setTimeout(() => {
    canvas.width = window.innerWidth * dpr;
    canvas.height = window.innerHeight * dpr;
    app.handle_resize();
  }, 100);
});
```

### WebGPU vs WebGL2

Lumina automatically falls back to WebGL2 if WebGPU isn't available. For maximum compatibility, ensure both paths work during testing.

## Troubleshooting

### "Canvas not found"

Ensure the canvas element exists before creating the LuminaApp:

```typescript
// Wait for DOM
document.addEventListener('DOMContentLoaded', async () => {
  await init();
  const app = await LuminaApp.create('my-canvas');
});
```

### "No suitable graphics adapter"

The user's browser may not support WebGPU or WebGL2. Check compatibility:

```typescript
const hasWebGPU = 'gpu' in navigator;
const hasWebGL2 = !!document.createElement('canvas').getContext('webgl2');

if (!hasWebGPU && !hasWebGL2) {
  showFallbackMessage();
}
```

### CORS Issues

When loading WASM locally, use a development server:

```bash
# With Python
python -m http.server 8080

# With Node.js
npx serve

# With Trunk (recommended for Lumina)
trunk serve
```

### Memory Leaks

Clean up properly when unmounting:

```typescript
// Store animation frame ID
let animationId: number;

// In cleanup
cancelAnimationFrame(animationId);

// If using signals, they'll be cleaned up with the app
// No manual cleanup needed for LuminaApp
```

### TypeScript Errors

If auto-generated types aren't recognized, ensure your `tsconfig.json` includes:

```json
{
  "compilerOptions": {
    "moduleResolution": "bundler",
    "types": ["./pkg/lumina"]
  }
}
```

---

## Resources

- [Lumina GitHub Repository](https://github.com/lumina-rs/lumina)
- [wasm-pack Documentation](https://rustwasm.github.io/docs/wasm-pack/)
- [Trunk Documentation](https://trunkrs.dev/)
- [WebGPU Specification](https://www.w3.org/TR/webgpu/)
