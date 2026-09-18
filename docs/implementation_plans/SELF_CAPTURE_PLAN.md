# Self-capture beyond `AppLoop`

**Status:** not started. Investigated 2026-09-17 against lumina `6402278a` / lumina-ui `fb10cb8`;
every line and file reference below was read, not assumed.

`LUMINA_CAPTURE_PNG=<path>` makes an app write the frame presented `LUMINA_CAPTURE_AFTER_MS` (default
1000) after startup and exit. It works only for `AppLoop` examples, because the whole mechanism lives
inside `src/app_loop.rs` and is private to it. Every lumina-ui app — which is every widget example,
the gallery, the image viewer — runs on lumina-ui's own `AppBuilder` runner instead, so capturing one
means an OS screenshot, which on Wayland means the whole screen and on a headless box means nothing.

Nothing new has to be invented: lumina-ui's runner already has all four hook points the capture
needs, and already drives the same two renderer calls for devtools screenshots. What is missing is
that the capture is not shareable.

Read first: `src/app_loop.rs` (the four touch points listed below), `src/backend/renderer.rs`
`request_screenshot`/`take_screenshot` (`:1057`, `:1070`), and lumina-ui `src/app.rs` around the
render site (`:2078`) and `next_external_deadline` (`:2256`).

## Order

1. Move the capture out of `AppLoop` into a module of its own. A refactor: identical behaviour,
   identical tests, no new callers.
2. Wire it into lumina-ui's runner.
3. The test that catches the failure mode nobody would notice.

Step 1 has value on its own — it is where the error type and the naming get decided — and step 2 is
small once it exists.

## What the capture does today

Four touch points in `src/app_loop.rs`:

| | |
|---|---|
| `:335` | `CaptureRequest::from_env()` at startup, parking the request until there is a renderer |
| `:559` | arm the deadline **once the renderer and window exist** — `deadline = now + request.after` |
| `:490`–`:499` | hand that deadline to the pacer as `external_deadline` so an idle loop wakes for it |
| `:645` | `renderer.request_screenshot()` *before* rendering, so this very frame is the one copied out |
| `:699` | after `present()`: `take_screenshot()` → `to_png()` → write → exit |

Two decisions inside it are worth not re-making by hand, which is the argument against duplicating
any of this: the PNG is written through a `.png.partial` sibling and renamed, so a reader polling for
the path never sees half an image; and a malformed `LUMINA_CAPTURE_AFTER_MS` is an error rather than
a silent fallback to the default, because the caller asked for a specific frame.

## 1. A module of its own

`CaptureRequest` (`:133`) and `CaptureState` (`:177`) are private to `app_loop`; only the two env-var
constants (`:125`, `:127`) are public. Extract both into a native-only `src/capture.rs`, exposing one
type with three operations — parse from the environment, report its deadline, and poll a renderer —
and make `AppLoop` its first caller rather than its owner.

**Not into `app_loop`, and not re-exported from it.** lumina-ui's runner is not an `AppLoop`, and
reaching into `lumina::app_loop::` for a frame capture would be placing the type where there happens
to be room rather than where it belongs. The env-var constants move with it; `app_loop`'s docs point
at the new home.

**The error type is the one real decision.** `AppLoopError::Capture(String)` (`:119`) is how a failed
capture is reported today, and an extracted module cannot depend on `AppLoopError`. The new module
carries its own error and `AppLoopError::Capture` wraps it — a `#[from]`, keeping `AppLoop`'s public
error surface unchanged. Do not let the new module return `String`s to avoid the question.

The shape that makes step 2 possible:

```rust
// Poll takes the renderer as an argument. It must NOT be a method on the
// runner, or `self.capture` and `self.renderer.as_mut()` collide — see below.
fn poll(&mut self, renderer: &mut Renderer<'_>, now: Instant) -> Poll
```

where `Poll` distinguishes *nothing to do* / *requested, render this frame* / *written, exit now* /
*failed, exit with this error*. The four existing `CaptureRequest::parse` and `write` tests
(`:750`–`:778`) move with the code and must pass unchanged — that is what makes this a refactor.

## 2. lumina-ui's runner

Four edits in lumina-ui `src/app.rs`, each next to something that already does the same job:

- **Arm in `finish_init`** (`:1258`), not at construction. Some paths initialise the GPU
  asynchronously, and arming early would let a slow init eat the delay — the same reason `AppLoop`
  arms at `:559` rather than at `:335`.
- **Offer the deadline** in `next_external_deadline` (`:2256`), which is already an array of
  `Option<Instant>` fed to `earliest_wake`: cursor blink, tooltip delay, widget timer, intervals.
  One more element.
- **Request before the frame**, immediately above `renderer.frame(clear_color, time)` (`:2078`).
- **Take, write and exit after it**, after the `match result` block and beside the devtools tick
  (`:2155`) — which is the proof this position works, since it is where the MCP server's window
  screenshots are already collected.

`event_loop.exit()` is in scope at the render site (`window_event` takes `&ActiveEventLoop`,
`:1523`) and is already used twice in this file (`:1446`, `:1594`).

**The borrow detail that will bite in the first five minutes.** The runner holds `renderer` as
`self.renderer.as_mut()` across the render block. Disjoint field borrows are fine — `self.capture`
stays reachable, exactly as `AppLoop::draw` reads `self.capture` at `:641` while holding
`self.renderer.as_mut()` from `:635` — but only if the capture is polled as
`poll(&mut self.capture, renderer, now)` and never as a `&mut self` method on the runner, which
would re-borrow the whole struct.

## 3. Tests

The failure mode worth a test is the one that makes the feature look flaky rather than absent: **a
static app sleeps through its own deadline.** lumina-ui's runner sets `ControlFlow::Wait` when
nothing animates, so an app with no animation never reaches the moment the capture would fire. A test
that asserts the armed capture's deadline reaches `next_external_deadline` catches it; nothing else
will, because a demo with any animation in it hides the bug completely.

Worth knowing while writing it: `request_screenshot` calls `window.request_redraw()` itself
(`renderer.rs:1059`), so once the deadline *is* reached the frame is guaranteed to be drawn. Only
getting to the deadline needs the pacer. Do not let that detail talk you out of the deadline — it
solves the second half of the problem, not the first.

The rest is covered by the moved tests plus one end-to-end run:
`LUMINA_CAPTURE_PNG=/tmp/x.png cargo run --release --example widgets_demo --features example-scenes`
must write a PNG of the gallery and exit. Look at it.

## Deliberately out of scope

- **An `AppBuilder::capture_to(path, after)` API.** Env-only is the whole value: it captures any
  existing example without editing it. A builder method would be a second way to say the same thing,
  and nothing needs it yet. What would change the answer is an app that must capture something other
  than "the frame N ms after launch" — a particular state, or several frames — and that is a
  different feature, not a parameter on this one.
- **wasm.** The capture is native-only, as `app_loop` is (`lib.rs:35`). The browser has its own
  screenshot story.
- **`scripts/capture_example.sh`.** Its OS-screenshot fallback exists for hand-rolled loops and can
  narrow once this lands, but for a lumina-ui example `LUMINA_CAPTURE_PNG=… cargo run --example …`
  is already the whole recipe. Revisit the script after, if it still earns its keep.
- **Devtools and the MCP server.** They take a different route to the same renderer call and are
  unaffected. One thing to know rather than fix: `screenshot_pending` is a bool and
  `screenshot_result` a single slot (`renderer.rs:1057`–`:1071`), so if a devtools client and a
  capture both want a frame, the first taker gets it. They are never realistically both live.
