# Community Integration Analysis

This document specifies how to analyze Lumina modules for potential extraction into external crates. It serves as instructions for performing the analysis, not the analysis results themselves.

## Purpose

Identify self-contained parts of Lumina that could be extracted into separate crates, enabling:
- Focused maintenance and versioning
- Broader community adoption of individual components
- Eventual community ownership (following the `fontdf` model)

## Analysis Scope

### Target Audience
- Lumina maintainers making extraction decisions
- Future AI sessions evaluating module candidates

### Crate Ownership Model
Crates should be:
- Initially maintained by Lumina team
- Designed for eventual community ownership transfer
- Following the `fontdf` crate model (currently at `../fontdf`)

### What Qualifies as "Potential Users"
A module is a candidate for extraction if it has users beyond Lumina itself:
1. **User Story Alignment**: Serves one of the user stories in `docs/user_stories.md` independently
2. **Ecosystem Demand**: Other Rust crates/projects could benefit (research crates.io, GitHub)
3. **Standalone Value**: Provides value without requiring the full Lumina compositor

---

## Analysis Checklist

For each candidate module, complete the following sections:

### 1. Module Identification

```
Module Path: src/<module>/
Primary Files: [list main .rs files]
Total Lines of Code: [run: find src/<module> -name "*.rs" | xargs wc -l]
```

### 2. Dependency Analysis

#### Internal Dependencies (uses other Lumina modules)
```
[run: grep -r "use crate::" src/<module>/ | grep -v "use crate::<module>" | sort -u]
```

Rate coupling:
- **None**: No internal dependencies (ideal for extraction)
- **Light**: Only uses types from `api/` (Color, Rect, etc.)
- **Moderate**: Uses backend or other significant modules
- **Heavy**: Deeply integrated, extraction would require major refactoring

#### External Dependencies (third-party crates)
```
[list crates this module requires from Cargo.toml]
```

Evaluate:
- Are dependencies lightweight?
- Are they already widely used in the Rust ecosystem?
- Would extraction reduce Lumina's dependency count?

### 3. API Surface Audit (Phase 7 Compliance)

Check against Phase 7 standards from `docs/PHASE_7_API_ERGONOMICS.md`:

| Criterion | Status | Notes |
|-----------|--------|-------|
| All public types re-exported from crate root | ☐ | |
| All fallible operations return `Result` | ☐ | |
| Builder patterns where appropriate | ☐ | |
| Naming follows conventions | ☐ | |
| No silent failures | ☐ | |
| Documentation complete | ☐ | |
| Examples compile and run | ☐ | |

### 4. Potential Users Research

#### From Lumina User Stories
Reference `docs/user_stories.md` and identify which stories this module serves:

| User Story | Relevance | Could Use Standalone? |
|------------|-----------|----------------------|
| 1. Web WASM Developer | | |
| 2. Indie Desktop Tool | | |
| 3. OS Compositor | | |
| 4. Game UI Integrator | | |
| 5. Embedded Kiosk | | |

#### Ecosystem Research
Search for potential users:
- crates.io: Search for crates solving similar problems
- GitHub: Search for Rust projects that might benefit
- Are there feature requests in other projects for this functionality?

Document findings:
```
Crate/Project: [name]
Stars/Downloads: [metrics]
How they'd benefit: [explanation]
Link: [url]
```

### 5. Extraction Feasibility

#### Breaking Changes Required
- Would extraction require API changes?
- Would it break existing Lumina examples?
- Migration complexity (1-5 scale, 1=trivial)

#### Maintenance Burden
- Estimated ongoing maintenance (Low/Medium/High)
- Testing requirements
- Documentation requirements
- CI/CD setup needed

#### Feature Flag Alternative
Could this be adequately served by a feature flag instead of extraction?
- If yes, what's the flag name and behavior?
- If no, why is extraction preferred?

### 6. Recommendation

**Recommendation**: [EXTRACT / FEATURE_FLAG / KEEP_INTERNAL / NEEDS_REFACTORING]

**Rationale**: [2-3 sentences]

**Priority**: [HIGH / MEDIUM / LOW / NOT_RECOMMENDED]

**Prerequisites**: [any refactoring or Phase 7 fixes needed first]

---

## Reference: Good Integration Design

The `PlatformBackend` trait (`src/backend/platform_trait.rs`) demonstrates good community integration:

1. **Trait-based extension**: External crates implement a trait, not fork the code
2. **Feature-gated**: `platform-trait` feature keeps it optional
3. **Zero-copy performance**: Trait provides direct GPU access, no penalty vs internal code
4. **Minimal surface**: Only exposes what external implementers need
5. **Self-contained types**: `PlatformEvent`, `PlatformKey`, etc. don't depend on Lumina internals

When extracting modules, prefer this pattern:
- Define traits for extension points
- Keep extracted crate's API minimal
- Ensure performance parity with integrated code

---

## Candidate Modules to Analyze

When performing the analysis, evaluate these modules in priority order:

### High Priority (likely candidates)
1. **`src/math/`** - Pure algorithms (spring physics, easing, blur weights)
2. **`src/memory/`** - Object pool, frame allocator, static buffers
3. **`src/text/sdf_*.rs`** - SDF text generation (pairs with fontdf)

### Medium Priority (worth evaluating)
4. **`src/layout/`** - Taffy integration, ViewTree (heavy coupling likely)
5. **`src/a11y/`** - AccessKit/ARIA bridges
6. **`src/platform/desktop/`** - File dialogs, clipboard, tray, menus

### Lower Priority (likely keep internal)
7. **`src/backend/`** - Core GPU code, deeply integrated
8. **`src/compositor/`** - Multi-pass rendering, Lumina-specific
9. **`src/api/`** - Public types, defines Lumina's identity

---

## Running the Analysis

To perform the analysis:

1. Read this document completely
2. Read `docs/user_stories.md` for user story context
3. Read `docs/PHASE_7_API_ERGONOMICS.md` for API standards
4. For each candidate module:
   a. Complete the checklist above
   b. Run the shell commands to gather metrics
   c. Research ecosystem demand (web search for Rust crates/projects)
   d. Make a recommendation
5. Compile results into a summary table
6. Present findings with prioritized action items

### Output Format

After analysis, create or update `docs/COMMUNITY_INTEGRATION_RESULTS.md` with:

```markdown
# Community Integration Analysis Results

**Analysis Date**: YYYY-MM-DD
**Analyzer**: [human/AI session]

## Summary Table

| Module | LOC | Coupling | Phase 7 | Ecosystem Demand | Recommendation | Priority |
|--------|-----|----------|---------|------------------|----------------|----------|
| math/ | | | | | | |
| memory/ | | | | | | |
| ... | | | | | | |

## Detailed Findings

### [Module Name]
[Complete checklist results]

## Action Items

1. [Prioritized list of next steps]
```

---

## Maintenance

This specification should be updated when:
- Phase 7 criteria change
- New modules are added to Lumina
- User stories are updated
- The `fontdf` ownership model evolves
