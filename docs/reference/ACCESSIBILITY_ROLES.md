# Accessible roles

What a view says it *is*. The mechanics of publishing — node ids, overlay reach, actions, focus —
are in [EVENT_DISPATCH.md](EVENT_DISPATCH.md); this is the vocabulary those mechanics carry, and the
reasoning behind each choice, so a widget author picks a role by precedent rather than by feel.

`Role` is Lumina's own enum, mapped to AccessKit on desktop, iOS, and Android (`a11y::tree::convert_role`) and to ARIA
on web (`a11y::web::role_to_aria_string`). Both mappings are exhaustive matches, so a role added to
the vocabulary cannot reach only one platform.

## The rule

**Take the role ARIA and AccessKit already agree on.** Both vocabularies descend from the same
platform APIs, and a screen-reader user has learned what each announcement means somewhere else.
Lumina invents a role only where neither has one, and then it says so here.

A role is a claim about behaviour, not about looks. A control that shows a current choice and opens
a list of the others is a combo box whether it is drawn as a select, a pill, or a toolbar button.

## What each widget publishes

| Widget | Role | Why |
|---|---|---|
| `button`, icon button, `menu_button` | `Button` | With `HasPopup::Menu` when it opens one. |
| `toggle` | `Switch` | Its two states are on and off, not ticked and unticked — see the fork below. |
| `checkbox` | `Checkbox` | |
| `radio` | `RadioButton` | The choice travels as `checked`: AT-SPI's `Checked` comes from the toggled property for radios as for checkboxes. |
| `select` trigger | `ComboBox` | Shows the current choice and opens the rest. It was `Menu`, which is the *popup's* role, not the trigger's. |
| `slider` | `Slider` + `a11y_number` | |
| `number_input` | `TextField` + `a11y_number` | Editable text that is also a number. |
| `text_input`, `text_area` | `TextField` | Multiline and password are derived from `ime_content`. |
| `progress_bar` | `ProgressBar` + `a11y_number` | |
| indeterminate `spinner` | `ProgressBar`, no number | AccessKit announces a progress indicator with no numeric value as *indeterminate*, which is exactly what a spinner is. It was `Image`. |
| `badge` | `Status` + `Live::Polite` | A count that changes should be heard without interrupting. |
| `toast` | `Status` + `Live::Polite`, `Alert` + `Live::Assertive` | Polite status for info/success/warning; assertive alert for errors. |
| `alert` | `Status` + `Live::Polite`, `Alert` + `Live::Assertive` | Polite status for info/success; assertive alert for warning/error. |
| `error_state` | `Alert` + `Live::Assertive` | Recoverable failure surfaces announce headline and description assertively. |
| validation message | `Alert` + `Live::Assertive` (errors), `Status` + `Live::Polite` (warnings) | Announced on appearance/change; also attached via `a11y_description` on the owning input. |
| `tooltip` | `Tooltip` | |
| `dialog`, and any modal / sheet / drawer / fullscreen presentation | `Dialog` | They trap focus and take over interaction; that is what a dialog is. |
| dropdown / popover / context-menu wrapper | *none* | See below. |
| `menu` | `Menu`, items `MenuItem` | |
| `tabs` strip | `TabList`, tabs `Tab`, panel `TabPanel` | It was `Navigation`, which is a landmark — a document region, not a control. |
| `list` | `List` + `a11y_set_size`, items `ListItem` | |
| `virtual_list` | `List` + `a11y_set_size`, rows `a11y_in_set` | What a row *is* stays the caller's — see below. |
| `table` | `Table`, rows `Row`, cells `Cell`, header cells `ColumnHeader` + `a11y_sort_direction` | |
| `tree_view` | `Tree`, items `TreeItem` | |
| `scroll_view` | `ScrollView` | |
| `scrollbar` | `ScrollBar` + `a11y_number` | Its number *is* the scroll position — see below. |
| `xy_pad` | `Group` + `a11y_value` | No two-axis role exists — see below. |
| `breadcrumb` | `Navigation`, segments `Link` | |
| colour swatch | `ColorWell` | |
| section header that collapses | `DisclosureTriangle` + `expanded` | |

## Decisions worth the argument

### A toggle is a switch, not a checkbox

ARIA has `switch` and AccessKit has `Switch` for precisely this control, and the distinction is
audible: a checkbox is ticked or not, a switch is on or off. Lumina published `Checkbox`, which is
the only place in this pass where an existing role *changed* rather than filling a gap.

The trap that comes with it: `accesskit_consumer` derives a name from descendant labels only for
`Button`, `CheckBox`, `DefaultButton`, `Link`, `MenuItem`, `MenuItemCheckBox`, `MenuItemRadio` and
`RadioButton` (`descendant_label_filter`). `Switch` is not in that list, and neither are `ComboBox`,
`Cell`, `Row` or `Status`. **A view given one of those roles must name itself** — `label`, or
`a11y_labelled_by` at a caption on screen — or it announces as nothing at all. lumina-ui's toggle
and select trigger already do; a new widget in this family must.

### A positioning container has no role, because it has no node

`Dropdown`, `Popover` and the context menu place their content on screen; the content itself is the
layer's root, so there is no wrapper node to give a role to. That is the right shape: what the user
reached is the menu, and it carries its own role — a `Menu` of `MenuItem`s, a listbox, a panel. A
wrapper would be one more node to step through on the way to the same place.

Presentations are the opposite case and do take a role. A modal, sheet, drawer or fullscreen surface
traps focus and takes over interaction, so `Dialog` is what it is. The resolver supplies that role
only when the content does not already declare one, the same way static text derives its role: a
caller whose content is a `dialog()` keeps what it said. **A dialog is named by its content** —
give the content view a `label` (or a role and label of its own) and the layer announces it;
without one a reader hears "dialog" and then its contents.

### A scrollbar's number is the scroll position

AT-SPI exposes no scroll offset of its own: `accesskit_atspi_common` maps `Role::ScrollView` to a
plain panel and reads no `ScrollX`/`ScrollY`. What a Linux screen reader can read is a `ScrollBar`
node's numeric value, so that is where the position lives — value, minimum and maximum in content
pixels, the same shape a slider reports.

This is why `scroll_view` publishes its bars rather than an attribute on the container, and why the
bars must be in the tree even when idle. Their *opacity* is what fades.

**A bar is in the tree whenever there is something to scroll**, whether or not anyone can see it,
because a screen-reader user has no way to make one appear and the position is exactly what they
came for. The fade decides only how visible it is and whether it answers the pointer: a bar at zero
opacity is `pointer_events(false)`, so the strip it occupies still belongs to the content beneath.
`BarBuildState::interactive` carries that, and it flips twice per fade rather than every tick.

The consequence for anything that renders a tree without the app runner: a bar is *built* fully
opaque and faded by `scroll_registry::drive_fades`, so a harness that skips that step draws every
resting bar at full strength. lumina-ui's golden harness drives it for exactly this reason — eleven
baselines change without it.

The number itself cannot come from the build. Scrolling a cached container costs no rebuild by
design, so a position copied into the bar when it was built would be the position the content held
then — usually zero, forever. `View::a11y_scroll_position(key, axis)` names the scrolling view
instead, and the tree resolves it against the live scroll offsets when it publishes, the same
offsets that translate the content at render time. A container that *does* rebuild as it scrolls —
the table positions its rows at build — names a key that resolves to nothing, and keeps the number
its build supplied. One declaration serves both.

### Set position is stated, never counted

`a11y_in_set(position, total)` on a row, `a11y_set_size(total)` on the list. Both, because the two
platforms read the total from different places: AccessKit walks up to the nearest ancestor that
declares it (`size_of_set_from_container`), ARIA reads `aria-setsize` from the item.

A virtual list says where each row stands but never what it is. It virtualizes *rows*, and a row may
be one item or a shelf of several — the image viewer's library is a grid — so a `ListItem` supplied
by the list would be a claim it cannot support. A row that is one item says so itself, as `list`'s
items do.

Position cannot be derived from a row's place among its siblings, which is the obvious
implementation and is wrong for the widget that needs it most: a virtual list publishes only the rows on screen, and
the first of those is rarely the first of the set. AccessKit counts from zero and platforms announce
from one — the +1 belongs to the platform layer (AT-SPI does it; `a11y::web` does it for
`aria-posinset`), never to the caller.

### The xy_pad keeps `Group`

Neither ARIA nor AccessKit has a two-axis control. The candidates are two nested sliders, which
claims a keyboard model the widget does not have, or a group whose value is text. Lumina publishes
the group with `a11y_value("x 0.32, y 0.75")`, which is what the control actually communicates, and
leaves the invented role unwritten. Revisit if a platform grows one.

### Table indices are not published

`Table`/`Row`/`Cell`/`ColumnHeader` carry the structure; `row_index` and `column_index` do not,
because nothing reads them on the primary platform — `accesskit_atspi_common` implements no table
interface, only the role mapping. Sort direction *is* published, because a reader needs to know
which way a column is sorted before choosing to sort it again, and `aria-sort` carries it on web.
An unsorted column carries no direction at all: the absence is what says "sortable, not sorted".

Linux is the platform that cannot hear it: `accesskit_atspi_common` exposes no sort property, so the
direction reaches AccessKit and a browser but not AT-SPI. Verified on the bus — a column header
publishes no attributes there at all. It is published anyway, because the node is right and the
platform will catch up.

### The window is named by its title

`Window::title()` returns an empty string on X11 and Wayland — the compositor owns the title and
winit never asks for it back — so the name cannot be read off the window at publish time. It is
taken where the window is created, from the attributes that set it, and handed to
`AccessibilityBridge::new`. A title changed afterwards is not followed; on the platforms that could
report one, nothing in Lumina changes it.

## Traps

- **A dangling `labelled_by` panics the consumer.** `accesskit_consumer` resolves an explicit
  relation with `node_by_id(..).unwrap()`. The bridge publishes a relation only when its target is
  in the same update and drops the rest.
- **A node's own label shadows its `labelled_by`.** `write_label_direct` takes the label first and
  never follows the relation, so the bridge drops the label when it publishes a relation — and
  keeps it when the relation is dropped, so a control whose caption went missing still has a name.
  Set both: the caption names the control, the label is what it falls back to.
- **A scroll position is republished on the frames that move it**, not only on input. The bridge's
  resend gate reads `ViewTree::scroll_offsets_changed`, because a fling or a reveal moves the
  offsets long after the last event that marked the tree dirty.
- **A label node's name comes from its `value`**, not its label (`label_comes_from_value`). Static
  text published only as a label reaches a screen reader as an empty string; `build_node` sets both.
- **A view built from `.text(..)` alone has no role.** `published_attrs` derives `StaticText` and
  the text as its name, so every caption and line of copy is heard. Derived, not declared — a view
  that gives itself a role or a name keeps it.
- **A role outside the name-from-descendants list needs its own name.** See the switch above.
- **Live announcements are routed centrally by both bridges.** Views declare `.live(Live::Polite | Live::Assertive)` alongside their semantic role and label. On desktop, iOS, and Android, `AccessibilityBridge` diffs live nodes across delivered frames and publishes synthesized `Role::Label` announcement nodes (so macOS reads `node.value()`, iOS `accesskit_ios` posts `UIAccessibilityAnnouncementNotification` with high/low priority, Android `accesskit_android` sets live-region updates for TalkBack, Linux AT-SPI and Windows UIA fire once, and Windows does not expose `UIA_ValuePatternId` on `Alert`/`Status` containers). On web, `WebAccessibilityBridge` owns persistent, alternating `aria-live` slots mounted in `document.body` outside `role="application"`, and sets `aria-live="off"` on shadow nodes to prevent duplicate announcements.
