# Design Guide

How a screen built on raw lumina comes to look considered: the tokens the
engine resolves, what each one is for, and the one test that keeps the
defaults honest.

This is the engine half of the subject. Colour palettes, widget themes and
the named personalities (Frosted, Obsidian, Vista, …) belong to lumina-ui,
whose `docs/reference/DESIGN_GUIDE.md` covers them and defers here for the
mechanics. If you are writing a framework on lumina, this document is the
contract your theme fills in; if you are writing an app on raw lumina, it is
the whole vocabulary.

---

## Tokens, resolved at layout

A design is a bundle of scales, [`DesignTokens`]: a type ramp with its
weights, a spacing scale, a radius scale, a density, and a motion profile.
Views are written in steps on those scales (`TextTier::Body`, `Space::Lg`,
`Radius::Md`) and never in the pixels they resolve to. Resolution happens
once per layout, against the tokens the renderer holds:

```rust
renderer.set_design_tokens(tokens);   // applied at the next layout_view_tree
```

A tree driven without a renderer takes them directly with
`ViewTree::set_design_tokens`. Either way the view keeps its step, so a
change of tokens retunes every view on the next layout without a rebuild,
and a spring already in flight is retuned in place.

`DesignTokens::default()` is the neutral language: the neutral ramp, the
doubling spacing scale, the neutral radii, standard density, and a
critically damped 0.3 s spring. It is what a screen looks like with no
design installed, and it is meant to look considered, because it is what
the laziest possible call produces.

## Type is a ramp, not a size

Text asks for a role and receives size, weight, leading and tracking
together. The ramp has ten tiers:

| Tier | Use it for | Not for |
|------|-----------|---------|
| `Display` | One hero number or headline per screen | Anything that repeats |
| `Title` | The page title | Card titles (use `Subtitle`) |
| `Subtitle` | Dialog and sheet titles, the lead of a card | Section headings in running copy |
| `Heading` | Section headings | Body emphasis |
| `Subheading` | Emphasised body: row titles, group labels, the name above a description | A smaller heading |
| `Body` | Reading text; what bare text is | Text inside a control |
| `Control` | Text inside buttons, fields, tabs, menu items | Copy next to a control |
| `Callout` | Chrome one step under body: toolbars, table headers, chips | Descriptions (use `Caption`) |
| `Caption` | Secondary description, tooltips, status text, a page's lead sentence | Anything the user must read to proceed |
| `Footnote` | Badges, readouts, key hints; the legibility floor | Sentences |

```rust
View::new().text("Backup settings").text_tier(TextTier::Title)
View::new().text("Where this machine copies its data.")   // Body, said or not
```

- **Bare text is `Body`.** There is no untiered text; a view that says
  nothing reads at body size with body leading.
- **Weight comes from the role.** `Display` through `Heading` take the
  scale's heading weight, `Subheading` and `Footnote` its label weight,
  everything else its body weight. Setting a weight by hand on a tier fights
  the design that chose it.
- **Density steps, it does not scale.** `Density.text = Compact` moves
  `Heading` through `Caption` down one pixel and pins the rest, for tool
  palettes and dense tables. Do not shrink text by hand to make a panel
  read tighter.
- **Distance is a ramp, not a size.** A kiosk or a television keeps the
  neutral proportions at twice the size: `TypeRamp::neutral().scaled(2.0)`
  in the tokens, and not one label changed.

`font_size(px)` remains, as the override for the value the ramp has no tier
for. Called after a tier it keeps the tier and rescales its leading; called
alone it means one of exactly two things, and a comment should say which:

1. **Glyph geometry.** An icon drawn from the font sizes with the control
   around it, not with the ramp.
2. **A specimen.** Text whose size is the subject: the sample a scaling
   demo grows, the pangrams a lens distorts.

Everything else is a tier decision, and `tests/design_lint.rs` holds the
examples to it: any example calling `font_size(` must be listed in
`tests/font_size_allowlist.txt` with its reason, so each new one is a
review decision rather than a habit copied from the nearest demo.

## Spacing is rhythm

`Space` has six named steps, and on the neutral scale they double:

```
Xs: 2    Sm: 4    Md: 8    Lg: 16    Xl: 24    Xxl: 32
```

`gap` and `padding` take a step, never a number. There is deliberately no
conversion from `f32`: a measured value is spelled `Space::Px(3.0)`, which
is longer than the step it declines to use and greps as the exception it
is. Named steps follow `Density.scale`; `Px` never does.

**A container that says nothing about its gap gets `Md`.** Zero is a design
decision, and almost always the wrong one, so it is not the fallback.
Write the gap only where the layout departs from the ordinary: a step up
(`Space::Xl`) to separate the regions of a card, or `Space::Px(0.0)` where
elements must sit flush, such as tiled stripes or a header against the
content it labels.

**Padding has no default.** A gap is a relationship between siblings, which
exists at every depth, so a default composes. Padding is a container's
inset, and a default would compound at every level of a nested layout.

The ratio between nested levels is what reads as rhythm: `Lg` padding
around `Md` gaps feels proportioned, and the step up to `Xl` between groups
is what makes them groups.

## Corners share a vocabulary

`Radius` has `None`, `Sm`, `Md`, `Lg`, `Xl`, `Full` and the same `Px`
escape. A rectangle is a real shape, so `None` is the default. On the
neutral scale `Sm` (4) suits small elements, `Md` (6) controls, `Lg` (8)
cards, `Xl` (12) panels and sheets, and `Full` is the pill. One screen uses
one scale; a `Px(20.0)` button among `Md` fields has wandered in from a
different application.

## Motion is a spring

`MotionProfile` is a response time and a damping ratio, never a duration:
a spring interrupted mid-flight retargets from where it is rather than
restarting a clock. The tokens' profile is the ambient motion, and every
hover, press, focus, selection and value animation follows it unless a
view calls `View::transition` or a per-state variant. Do that only where a
view deliberately departs, such as a drag handle that must track the
pointer; never to restate the ambient spring.

Animate what the user causes, and everything it causes. A value that
changes on its own, with no action behind it, usually should not move, and
gratuitous motion reads as noise. Causation is transitive, though: when a
click collapses a panel, the content that widens into its room was caused
by the same click, and moves with it.

## A change moves as one thing

When a change the user causes alters the layout, every region it moves
arrives together, on one spring. A part that snaps beside a part that
glides reads as a glitch, to a user who could not say why as surely as to
one who could. It is the motion counterpart of one screen using one scale.

**The continuity test.** Before building a state change, compare the
screen before it with the screen after it, and list every region whose
geometry differs: the view acted on, its neighbours, and anything
re-fitted, re-centred or reflowed around it. Each one either travels
continuously from where it was, or is instant by decision, with the reason
in a comment at the swap. The list that gets written is the one for the
view that was clicked; the neighbour that snaps belongs to nobody, which is
why the test asks for every region and not for the subject.

What carries each kind of region:

| The region | Moves with |
|---|---|
| A view whose position, size or shape changes across a rebuild, including into a different parent: a panel becoming a pill, a tile becoming a detail pane | `View::transition_id` on both endpoints, with the rebuild armed by `ViewTree::begin_shared_transition` |
| Keyed siblings shifting to new positions in one container | `animate_children` with `ChildAnimation::layout` (FLIP) |
| A view entering or leaving | `transition_in` / `transition_out` |
| A laid-out size changing: a pane opening or collapsing, and every sibling that reflows into its room | Nothing. The engine has no layout-size animation, and FLIP moves a box without resizing it |

The last row is a missing primitive, and a change that needs it is blocked
on the engine rather than approximated. The same holds for anything derived
from a measurement taken after layout, such as a zoom-to-fit fed back from
the bounds of the previous frame: it lags the layout it follows by a frame,
so it cannot move with that layout however the layout moves. A value that
must track a moving layout resolves in the same pass as the layout.

Three things are instant by design and need no comment: whatever follows
the pointer during direct manipulation (a drag, a live window resize), a
change nobody caused, and everything under reduced motion, which every
primitive above already honours by completing at once.

## Colour is punctuation

The engine ships no palette; a framework's theme supplies one, and a screen
on raw lumina names its own. It needs very little: a ground, a surface, a
field tone, two text colours, and one accent that marks the primary action
and the active state and nothing else. Semantic colours (error, success,
warning) are reserved for their meaning. Hierarchy comes from the tonal step
between surfaces and between text colours before it comes from borders or
shadows, and it rarely needs all three at once.

## Glass only where it overlays content

A backdrop blur costs a pass and makes a claim: there is something behind
this surface worth keeping in view. Sidebars, toolbars, popovers and sheets
earn it because they cover content that is still the user's. A card in the
middle of a page covers nothing and needs no glass; give it a surface
colour. Each blurred region is also a budget item, so the surfaces that
overlay content are the only ones that should spend it.

## The test that falsifies all of this

Write the shortest program that puts a screen up, and look at it. Not what
a careful author can achieve with the full vocabulary; what the laziest
possible call produces. `examples/basics/starter.rs` is that program kept
honest: a complete screen with no measured value in it, under the golden
`starter/screen`, so a change to a default that would leave it looking
wrong fails a test instead of shipping.

A guide binds only the people already paying attention. A default is a
decision made for everyone, and where the two disagree the default wins.
So when a rule here is inconvenient to follow, the API is the bug: the
tier, the step and the spring must each be the shortest thing to write.

[`DesignTokens`]: ../../src/api/design/tokens.rs
