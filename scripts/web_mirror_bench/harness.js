// Page side of bench.mjs. Each run builds one hidden element styled as the web
// IME driver styles its <input> (`style_input` in src/web/ime/mod.rs), fills
// it with `size` bytes of prose, focuses it, and makes one kind of edit per
// sample, each after a user-timing mark the trace attributes work to.
//
// Elements:
//   input            the driver's element today: an <input>, 1 px wide
//   textarea-1px     a <textarea> with the same styling, so every word wraps
//                    onto a line of its own
//   textarea-field   a <textarea> 640 px wide, the width of a typical field
//   textarea-nowrap  a 1 px <textarea> with wrap="off": lines are hard lines
//
// Ops:
//   noop     no edit: the idle baseline
//   replace  the driver's path today: the whole text crosses from wasm as
//            UTF-8 (wasm-bindgen decodes it with a TextDecoder), replaces the
//            value, and the selection is set
//   splice   setRangeText inserts the one character, then the selection is set
//   caret    the selection moves one character; the text is unchanged
(() => {
  const WORDS = [
    'the', 'field', 'mirror', 'caret', 'reader', 'café', 'naïve', 'über', 'window', 'text',
    'line', 'paragraph', 'keyboard', 'compositor', 'glyph', 'selection', '—', 'and', 'of', 'a',
  ];
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const frame = () => new Promise((r) => requestAnimationFrame(() => r()));

  // Deterministic prose of at least `size` UTF-8 bytes. Multiline text breaks
  // lines near 70 characters and paragraphs every six lines.
  function prose(size, multiline) {
    let seed = 0x9e3779b9;
    const next = () => {
      seed ^= seed << 13;
      seed ^= seed >>> 17;
      seed ^= seed << 5;
      return (seed >>> 0) % WORDS.length;
    };
    const parts = [];
    let bytes = 0;
    let lineLength = 0;
    let lines = 0;
    while (bytes < size) {
      const word = WORDS[next()];
      let sep = ' ';
      if (multiline && lineLength + word.length > 70) {
        lines += 1;
        sep = lines % 6 === 0 ? '\n\n' : '\n';
        lineLength = 0;
      }
      const piece = (parts.length ? sep : '') + word;
      parts.push(piece);
      bytes += encoder.encode(piece).length;
      lineLength += word.length + 1;
    }
    return parts.join('');
  }

  function build(kind) {
    const el = document.createElement(kind === 'input' ? 'input' : 'textarea');
    const style = {
      position: 'fixed',
      left: '0px',
      top: '0px',
      width: kind === 'textarea-field' ? '640px' : '1px',
      height: '1px',
      opacity: '0',
      'pointer-events': 'none',
      border: 'none',
      outline: 'none',
      padding: '0',
      margin: '0',
      background: 'transparent',
      color: 'transparent',
      'font-size': '16px',
    };
    for (const [k, v] of Object.entries(style)) el.style.setProperty(k, v);
    if (kind === 'textarea-nowrap') el.setAttribute('wrap', 'off');
    el.setAttribute('autocomplete', 'off');
    el.setAttribute('spellcheck', 'false');
    return el;
  }

  window.bench = {
    async run({ id, element, size, op, samples, gapMs }) {
      const el = build(element);
      document.body.appendChild(el);
      const text = prose(size, element !== 'input');
      el.value = text;
      el.focus();

      // The caret starts mid-text. Every character is in the BMP, so a UTF-16
      // index never splits a pair; `b` is the same position in UTF-8 bytes, as
      // the driver's Rust side holds it.
      let c = Math.floor(text.length / 2);
      let b = encoder.encode(text.slice(0, c)).length;
      el.setSelectionRange(c, c);
      const encoded = encoder.encode(text);
      const bytes = new Uint8Array(encoded.length + samples + 1);
      bytes.set(encoded);
      let len = encoded.length;

      // Let the fill's layout and accessibility work finish before measuring.
      await frame();
      await frame();
      await sleep(Math.max(gapMs, 300));

      const sync = [];
      for (let i = 0; i < samples; i++) {
        performance.mark(`b|${id}|${i}`);
        const t0 = performance.now();
        switch (op) {
          case 'noop':
            break;
          case 'replace':
            bytes.copyWithin(b + 1, b, len);
            bytes[b] = 0x61;
            len += 1;
            el.value = decoder.decode(bytes.subarray(0, len));
            b += 1;
            c += 1;
            el.setSelectionRange(c, c);
            break;
          case 'splice':
            el.setRangeText('a', c, c, 'end');
            c += 1;
            el.setSelectionRange(c, c);
            break;
          case 'caret':
            c += 1;
            el.setSelectionRange(c, c);
            break;
          default:
            throw new Error(`unknown op ${op}`);
        }
        sync.push(performance.now() - t0);
        await sleep(gapMs);
      }
      return sync;
    },
  };
})();
