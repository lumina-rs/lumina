# Security Policy

## Reporting a Vulnerability

Report privately through [GitHub Security Advisories](https://github.com/lumina-rs/lumina/security/advisories/new) — the **Report a vulnerability** button on the Security tab. Please don't open a public issue for a security problem.

Include what you'd want if you were fixing it: what happens, the smallest input or sequence that triggers it, and what you think the impact is. A proof of concept helps and is never required.

This is a small project, so expect a person rather than a process: an acknowledgement within a few days, and an honest answer about severity and timing rather than a promised SLA. If a report turns out to be a plain bug, it moves to the public tracker with credit.

## What Counts

Lumina is rendering infrastructure that runs inside other people's applications, including in the browser, so a defect here reaches every downstream consumer. Treat as a vulnerability anything where untrusted content changes what the process does rather than what it draws:

- **Anything reachable from decoded content.** The engine parses image data through the `image` crate and, with the `svg` feature, SVG through `resvg`. A malformed asset that panics, over-allocates, or reads out of bounds counts.
- **Anything reachable from untrusted text.** Glyph data, shaping input and text content all arrive from outside.
- **Unbounded resource growth from ordinary content** — GPU or host memory that a document can drive without limit, rather than through an explicit configuration mistake.
- **A panic on a library path.** Downstream applications cannot catch these usefully; a panic in a compositor is a denial of service in someone else's process.
- **WASM/WebGPU escapes** — anything where the browser backend does something the native one wouldn't, or vice versa, in a way that crosses a trust boundary.

Reports that don't count: a crash from an API contract your own code violated, a shader or backend limit hit through configuration you control, and performance that is merely bad.

## Supported Versions

Pre-1.0 and unreleased. Fixes land on `main`; there are no maintained release branches to backport to.

## Dependency Auditing

The supply chain is checked in CI and you can run the same locally:

```bash
cargo deny check    # advisories, licenses, bans, sources
cargo audit         # RustSec CVE database
```
