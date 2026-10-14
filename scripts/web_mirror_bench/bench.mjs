// What mirroring a text field into the web IME driver's hidden element costs
// Chrome's main thread per keystroke, as a function of how much text is
// mirrored: the edit call itself, then the style, layout, paint and
// accessibility work it causes, attributed from a DevTools trace.
//
//     node scripts/web_mirror_bench/bench.mjs [--a11y] [options]
//
// --a11y               launch Chrome with --force-renderer-accessibility, so
//                      the renderer keeps a full accessibility tree as it does
//                      while a screen reader runs; without it, none is kept
// --sizes=[1,4,...]    mirrored sizes in KiB (default 1 to 1024)
// --elements=[...]     input | textarea-1px | textarea-field | textarea-nowrap
// --ops=[...]          noop | replace | splice | caret (see harness.js)
// --samples=N          edits per configuration (default 12; 6 from 256 KiB)
// --gap=MS             pause after each edit (default 250)
// --timeout=MS         per configuration (default 120000)
// --pilot              per configuration, also print the costliest trace
//                      events and one edit's timeline
//
// Needs Node 22 or later (built-in WebSocket) and Chrome or Chromium: the
// `CHROME` variable names the binary, `chromium` by default. Each
// configuration runs on a fresh page; a renderer crash or a timeout is
// recorded and skips that element's larger sizes. Output goes to
// target/web_mirror_bench/: results-<mode>.json, and chrome-<mode>.log, whose
// stderr holds the failed CHECK when a renderer dies.
//
// The summary is per keystroke, above the idle baseline (the noop op): run
// once with --a11y and once without. Rerun an outlier before trusting it:
// another build on the machine slows a whole configuration several times.

import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, existsSync, rmSync, writeFileSync, openSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as sleep } from 'node:timers/promises';

const argv = process.argv.slice(2);
const a11y = argv.includes('--a11y');
const pilot = argv.includes('--pilot');
const flag = (name, fallback) => {
  const hit = argv.find((a) => a.startsWith(`--${name}=`));
  return hit ? hit.slice(name.length + 3) : fallback;
};

const KiB = 1024;
const SIZES = JSON.parse(flag('sizes', '[1,4,16,64,256,1024]')).map((k) => k * KiB);
const ELEMENTS = JSON.parse(flag('elements', '["input","textarea-1px","textarea-field","textarea-nowrap"]'));
const OPS = JSON.parse(flag('ops', '["noop","replace","splice","caret"]'));
const SAMPLES = Number(flag('samples', '12'));
const GAP_MS = Number(flag('gap', '250'));
const CONFIG_TIMEOUT_MS = Number(flag('timeout', '120000'));
const CATEGORIES = 'toplevel,blink,blink.user_timing,devtools.timeline,accessibility';
const MODE = a11y ? 'a11y' : 'plain';

const out = fileURLToPath(new URL('../../target/web_mirror_bench/', import.meta.url));
mkdirSync(out, { recursive: true });
const userDir = mkdtempSync(join(out, 'profile-'));
const chromeArgs = [
  '--headless',
  '--no-sandbox',
  '--disable-dev-shm-usage',
  '--no-first-run',
  '--no-default-browser-check',
  '--remote-debugging-port=0',
  `--user-data-dir=${userDir}`,
];
if (a11y) chromeArgs.push('--force-renderer-accessibility');
chromeArgs.push('about:blank');
const chrome = spawn(process.env.CHROME ?? 'chromium', chromeArgs, {
  stdio: ['ignore', 'ignore', openSync(join(out, `chrome-${MODE}.log`), 'w')],
});

const portFile = join(userDir, 'DevToolsActivePort');
for (let i = 0; i < 100 && !existsSync(portFile); i++) await sleep(100);
if (!existsSync(portFile)) throw new Error(`Chrome did not start; see ${join(out, `chrome-${MODE}.log`)}`);
const [port, browserPath] = readFileSync(portFile, 'utf8').trim().split('\n');
const ws = new WebSocket(`ws://127.0.0.1:${port}${browserPath}`);
await new Promise((resolve, reject) => {
  ws.onopen = resolve;
  ws.onerror = reject;
});

let nextId = 1;
const pending = new Map();
const events = [];
ws.onmessage = (message) => {
  const msg = JSON.parse(message.data);
  if (msg.id && pending.has(msg.id)) {
    const { resolve, reject } = pending.get(msg.id);
    pending.delete(msg.id);
    if (msg.error) reject(new Error(JSON.stringify(msg.error)));
    else resolve(msg.result);
  } else {
    events.push(msg);
  }
};
const send = (method, params = {}, sessionId) => {
  const id = nextId++;
  ws.send(JSON.stringify({ id, method, params, sessionId }));
  return new Promise((resolve, reject) => pending.set(id, { resolve, reject }));
};
// Resolves with the first event matching `pred`, or null once `stop()` is
// true, so a waiter that lost a race never consumes a later event.
const waitEvent = async (pred, stop = () => false) => {
  for (;;) {
    const i = events.findIndex(pred);
    if (i >= 0) return events.splice(i, 1)[0];
    if (stop()) return null;
    await sleep(20);
  }
};

await send('Target.setDiscoverTargets', { discover: true });
const harness = readFileSync(new URL('./harness.js', import.meta.url), 'utf8');
let sessionId = null;
let targetId = null;
const evaluate = async (expression) => {
  const { result, exceptionDetails } = await send(
    'Runtime.evaluate',
    { expression, awaitPromise: true, returnByValue: true },
    sessionId,
  );
  if (exceptionDetails) throw new Error(JSON.stringify(exceptionDetails));
  return result.value;
};

// A fresh page per configuration, holding a loaded document as a running app
// does: Chrome batches accessibility differently while a document is loading,
// and one page running dozens of configurations has crashed its renderer.
async function openPage() {
  if (targetId) await send('Target.closeTarget', { targetId }).catch(() => {});
  ({ targetId } = await send('Target.createTarget', { url: 'about:blank' }));
  ({ sessionId } = await send('Target.attachToTarget', { targetId, flatten: true }));
  await send('Page.enable', {}, sessionId);
  await send('Page.navigate', { url: 'data:text/html,<!doctype html><title>bench</title><body></body>' }, sessionId);
  await waitEvent((e) => e.method === 'Page.loadEventFired' && e.sessionId === sessionId);
  await evaluate(harness);
}

async function readTrace() {
  const { params } = await waitEvent((e) => e.method === 'Tracing.tracingComplete');
  let text = '';
  for (;;) {
    const chunk = await send('IO.read', { handle: params.stream, size: 1 << 22 });
    text += chunk.base64Encoded ? Buffer.from(chunk.data, 'base64').toString('utf8') : chunk.data;
    if (chunk.eof) break;
  }
  await send('IO.close', { handle: params.stream });
  const parsed = JSON.parse(text);
  return Array.isArray(parsed) ? parsed : parsed.traceEvents;
}

// One configuration on a fresh page. A renderer crash or a run past the
// timeout is an outcome, not a hang: the trace is still drained so the next
// configuration can start tracing.
async function traceConfig(config) {
  await openPage();
  await send('Tracing.start', { categories: CATEGORIES, transferMode: 'ReturnAsStream' });
  let settled = false;
  const never = new Promise(() => {});
  const outcome = await Promise.race(
    [
      evaluate(`bench.run(${JSON.stringify(config)})`).then(
        (sync) => ({ sync }),
        (error) => ({ failed: `page error: ${error.message.slice(0, 200)}` }),
      ),
      waitEvent((e) => e.method === 'Target.targetCrashed' && e.params.targetId === targetId, () => settled).then(
        (e) => e && { failed: `renderer crashed (${e.params.status}, code ${e.params.errorCode})` },
      ),
      sleep(CONFIG_TIMEOUT_MS).then(() => !settled && { failed: `no result within ${CONFIG_TIMEOUT_MS / 1000} s` }),
    ].map((p) => p.then((v) => v || never)),
  ).finally(() => {
    settled = true;
  });
  await send('Tracing.end');
  return { ...outcome, trace: await readTrace() };
}

const isAx = (e) => e.cat?.includes('accessibility');

// The renderer main thread's work for each edit: everything that ends between
// its mark and the next one. By end time, because the edit runs in a timer
// task that starts just before its mark, and on one thread no task can still
// be running when the next mark is made.
function attribute(trace, config) {
  const marks = trace
    .filter((e) => e.cat?.includes('blink.user_timing') && e.name?.startsWith(`b|${config.id}|`))
    .sort((a, b) => a.ts - b.ts);
  if (marks.length === 0) throw new Error(`no marks for configuration ${config.id}`);
  const { pid, tid } = marks[0];
  const timed = trace.filter((e) => e.ph === 'X' && typeof e.dur === 'number');
  const main = timed.filter((e) => e.pid === pid && e.tid === tid);
  // The browser process turns the renderer's update into the tree a screen
  // reader queries. It blocks no frame, but a reader hears nothing before it.
  const browserAx = timed.filter((e) => e.pid !== pid && e.name === 'RenderFrameHostImpl::HandleAXEvents');
  return marks.map((mark, i) => {
    const from = mark.ts;
    const to = marks[i + 1]?.ts ?? from + GAP_MS * 1000;
    const inside = main.filter((e) => e.ts + e.dur >= from && e.ts + e.dur < to);
    const sum = (events) => events.reduce((s, e) => s + e.dur, 0) / 1000;
    const outermostAx = inside.filter(
      (e) => isAx(e) && !inside.some((p) => p !== e && isAx(p) && p.ts <= e.ts && p.ts + p.dur >= e.ts + e.dur),
    );
    const byName = {};
    for (const e of inside) byName[e.name] = (byName[e.name] ?? 0) + e.dur / 1000;
    return {
      from,
      to,
      busy: sum(inside.filter((e) => e.name === 'ThreadControllerImpl::RunTask')),
      layout: sum(inside.filter((e) => e.name === 'Layout' || e.name === 'UpdateLayoutTree')),
      paint: sum(inside.filter((e) => e.name === 'Paint' || e.name === 'PrePaint' || e.name === 'Layerize')),
      ax: sum(outermostAx),
      // Chrome also runs empty passes that send nothing; an update reached
      // the browser only if one was sent.
      sent: inside.some((e) => e.name === 'RenderAccessibilityImpl::SendPendingAccessibilityEvents'),
      axBrowser: sum(browserAx.filter((e) => e.ts >= from && e.ts < to)),
      byName,
    };
  });
}

const mean = (xs) => xs.reduce((a, b) => a + b, 0) / xs.length;
const quantile = (xs, q) => {
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.min(s.length - 1, Math.floor(q * s.length))];
};
const ms = (x) => x.toFixed(2).padStart(8);
const label = (element, kib, op) => `${element.padEnd(16)} ${String(kib).padStart(5)} KiB ${op.padEnd(8)}`;

function printPilot(trace, measured, warmup) {
  const totals = {};
  for (const m of measured) for (const [k, v] of Object.entries(m.byName)) totals[k] = (totals[k] ?? 0) + v / measured.length;
  for (const [name, t] of Object.entries(totals).sort((a, b) => b[1] - a[1]).slice(0, 30)) {
    console.log(`    ${t.toFixed(3).padStart(9)} ms  ${name}`);
  }
  const { from, to } = measured[0];
  const renderer = trace.find((e) => e.ts === from && e.cat?.includes('blink.user_timing'));
  console.log(`    timeline of edit ${warmup}: top-level tasks over 0.2 ms, and every accessibility event`);
  const shown = trace.filter(
    (e) =>
      e.ph === 'X' &&
      e.ts >= from &&
      e.ts < to &&
      (isAx(e) || (e.pid === renderer?.pid && e.tid === renderer?.tid && e.name === 'ThreadControllerImpl::RunTask' && e.dur > 200)),
  );
  for (const e of shown.sort((a, b) => a.ts - b.ts)) {
    const where = e.pid === renderer?.pid ? 'renderer' : 'browser ';
    console.log(`      +${((e.ts - from) / 1000).toFixed(1).padStart(7)} ms ${ms(e.dur / 1000)} ms  ${where}  ${e.name}`);
  }
}

const rows = [];
const started = Date.now();
const failedElements = new Map();
let id = 0;
for (const element of ELEMENTS) {
  for (const size of SIZES) {
    // An <input> holds one line; a mebibyte on one line is no field anyone has.
    if (element === 'input' && size > 256 * KiB) continue;
    for (const op of OPS) {
      const kib = size / KiB;
      if (failedElements.has(element)) {
        rows.push({ element, kib, op, failed: `skipped after ${failedElements.get(element)}` });
        continue;
      }
      const big = size >= 256 * KiB;
      const warmup = big ? 2 : 3;
      const config = { id: id++, element, size, op, samples: (big ? 6 : SAMPLES) + warmup, gapMs: GAP_MS };
      const { sync, trace, failed } = await traceConfig(config);
      const clock = `[${((Date.now() - started) / 1000).toFixed(0).padStart(5)} s]`;
      if (failed) {
        console.log(`${clock} ${label(element, kib, op)} FAILED: ${failed}`);
        rows.push({ element, kib, op, failed });
        failedElements.set(element, `${kib} KiB ${op}: ${failed}`);
        continue;
      }
      const measured = attribute(trace, config).slice(warmup);
      const col = (k) => measured.map((m) => m[k]);
      // Means, not medians: Chrome sends an accessibility update only once the
      // browser has acknowledged the previous one, so past some size the
      // per-edit cost is bimodal and a median lands on edits that carried none.
      const row = {
        element,
        kib,
        op,
        sync: mean(sync.slice(warmup)),
        busy: mean(col('busy')),
        busyP90: quantile(col('busy'), 0.9),
        busyMax: Math.max(...col('busy')),
        layout: mean(col('layout')),
        paint: mean(col('paint')),
        ax: mean(col('ax')),
        axReach: measured.filter((m) => m.sent).length / measured.length,
        axBrowser: mean(col('axBrowser')),
      };
      rows.push(row);
      console.log(
        `${clock} ${label(element, kib, op)} sync ${ms(row.sync)}  busy ${ms(row.busy)} p90 ${ms(row.busyP90)}` +
          ` max ${ms(row.busyMax)}  layout ${ms(row.layout)}  paint ${ms(row.paint)}  ax ${ms(row.ax)}` +
          ` on ${(row.axReach * 100).toFixed(0).padStart(3)}%  browser ax ${ms(row.axBrowser)}`,
      );
      if (pilot) printPilot(trace, measured, warmup);
    }
  }
}

writeFileSync(join(out, `results-${MODE}.json`), JSON.stringify(rows, null, 2));

// Per keystroke above idle: an edit is the mean of replace and splice where
// both ran (they cost the same; the cost is Chrome's, not the string's), and a
// caret move is the caret op. `reach` is the share of edits that produced an
// accessibility update.
const at = (element, kib, op) => rows.find((r) => r.element === element && r.kib === kib && r.op === op && !r.failed);
console.log(`\nper keystroke above idle, ${MODE}, ms:   edit   p90   reach   browser ax   caret`);
for (const element of ELEMENTS) {
  for (const kib of SIZES.map((s) => s / KiB)) {
    const idle = at(element, kib, 'noop');
    const edits = ['replace', 'splice'].map((op) => at(element, kib, op)).filter(Boolean);
    if (!idle || edits.length === 0) continue;
    const caret = at(element, kib, 'caret');
    console.log(
      `  ${element.padEnd(16)} ${String(kib).padStart(5)} KiB ${ms(mean(edits.map((r) => r.busy)) - idle.busy)}` +
        ` ${ms(Math.max(...edits.map((r) => r.busyP90)) - idle.busy)} ${(mean(edits.map((r) => r.axReach)) * 100).toFixed(0).padStart(5)}%` +
        ` ${ms(mean(edits.map((r) => r.axBrowser)))}   ${caret ? ms(caret.busy - idle.busy) : '       -'}`,
    );
  }
}

await send('Browser.close').catch(() => {});
chrome.kill();
rmSync(userDir, { recursive: true, force: true });
// The timers of lost races would otherwise hold the process open until they fire.
process.exit(0);
