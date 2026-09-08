# docs/

Every document lives in a folder that says what kind of document it is. The
root holds only this index — when adding a doc, file it at creation:

| Folder | What lives here | Examples |
|---|---|---|
| `reference/` | Evergreen descriptions of **shipped** systems and standing conventions — written in present tense, amended as the system evolves | `FONT_FALLBACK.md`, `SVG_IMAGE_AT_SIZE.md`, `API_DESIGN_STANDARDS.md` |
| `implementation_plans/` | Designs and plans for work **not yet done** (or still in progress) | `RTL_SUPPORT.md`, `TIDEPOOL_DEMO_PLAN.md` |
| `completed/` | Plans whose work has fully landed — moved here verbatim from `implementation_plans/` as a record of what was decided and why | `SCROLL_CONTENT_LAYER_CACHE_PLAN.md`, `HDR_BLOOM_PLAN.md` |
| `investigations/` | Diagnosis write-ups for specific bugs or suspect subsystems — kept after resolution for the narrative | `SCROLL_RTT_CACHE_BUGS.md`, `STENCIL_BLUR_VARIANTS.md` |
| `analyses/` | Point-in-time studies and audits — dated, not maintained | `HEALTH_ANALYSIS_2026-07-20.md`, `SECURITY_AUDIT.md` |
| `compositor_comparisons/` | Competitor / peer framework capability comparisons | |

Lifecycle rules:

- A plan starts in `implementation_plans/` and moves to `completed/` when the
  work has merged — move, don't rewrite; the plan is a historical record.
- If a completed feature deserves living documentation, that is a **new** doc
  in `reference/` describing the system as built, not the old plan.
- Investigations and analyses don't move; mark resolved investigations with a
  status note at the top pointing at whatever superseded them.
