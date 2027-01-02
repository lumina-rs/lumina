//! A text field's text as AccessKit reads it: `TextRun` nodes under the
//! field, one per stretch of a drawn row, and the selection placed among them.
//!
//! The runs are what lets a screen reader follow the caret. Without them a
//! field publishes only its value: no caret moves to announce, no character,
//! word or line to read at the caret, no cursor on a braille display.

use std::collections::HashMap;
use std::ops::Range;

use accesskit::{Node, NodeId, Role, TextDirection, TextPosition, TextSelection};
use unicode_segmentation::UnicodeSegmentation;

use crate::a11y::publish::PublishedNodeId;
use crate::a11y::text_layout::{EditTextLayout, EditTextRun};
use crate::a11y::tree::{TextRunOffsets, layout_rect_to_accesskit};
use crate::api::View;
use crate::layout::Rect;

/// The most bytes one published character holds: AccessKit's character
/// lengths are a `u8` each. A longer grapheme cluster is published as several
/// characters of at most this many bytes.
const MAX_CHAR_BYTES: usize = u8::MAX as usize;

/// The most characters one published run holds: AccessKit's word starts are
/// character indices in a `u8`, which reach index 255. A longer stretch of a
/// row is published as several runs on the line.
const MAX_RUN_CHARS: usize = u8::MAX as usize + 1;

/// What a password's characters are published as, one each.
const PASSWORD_CHAR: &str = "\u{2022}";

/// The published identity of the view whose text is `field`'s value, in
/// overlay layer `layer` (`None` for the main tree): the field itself or the
/// first view inside it whose text carries edit state, which goes on the view
/// holding the value and never on decoration. The frame files that text's
/// layout under the same identity.
pub(crate) fn edit_text_of(layer: Option<&str>, field: &View) -> Option<PublishedNodeId> {
    fn search<'a>(view: &'a View, best: &mut Option<(u8, &'a View)>) {
        if let Some(edit) = view.text_content().and_then(|c| c.edit_info.as_ref()) {
            let rank = if edit.caret.is_some() {
                3
            } else if edit.selection.is_some() {
                2
            } else {
                1
            };
            if best.as_ref().is_none_or(|(r, _)| rank > *r) {
                *best = Some((rank, view));
                if rank == 3 {
                    return;
                }
            }
        }
        for child in view.child_views() {
            search(child, best);
            if best.as_ref().is_some_and(|(r, _)| *r == 3) {
                return;
            }
        }
    }

    let mut best = None;
    search(field, &mut best);
    best.map(|(_, view)| PublishedNodeId::for_view(layer, view))
}

/// Byte offset of each grapheme boundary in `text`, ending with `text.len()`.
///
/// Used so a password field's published bullets map back to real-text byte
/// offsets without keeping the password string itself in staged state.
pub(crate) fn password_grapheme_boundaries(text: &str) -> Vec<usize> {
    text.grapheme_indices(true)
        .map(|(i, _)| i)
        .chain(std::iter::once(text.len()))
        .collect()
}

/// A field's text runs and its selection among them.
pub(crate) struct TextModel {
    /// The run nodes, in reading order.
    pub runs: Vec<(NodeId, Node)>,
    /// Byte-offset lookup for each published run node.
    pub run_offsets: Vec<(NodeId, TextRunOffsets)>,
    /// The drawn selection, if the text shows one.
    pub selection: Option<TextSelection>,
}

/// Builds the run nodes of `field` from the text it drew. A password's runs
/// read as bullets, one per character, as its value does; when
/// `password_boundaries` is provided (from the field's real value), each
/// bullet maps back to the corresponding grapheme's byte range in the real
/// text rather than the mask.
pub(crate) fn text_model(
    field: PublishedNodeId,
    layout: &EditTextLayout,
    password: bool,
    password_boundaries: Option<&[usize]>,
    scale_factor: f64,
) -> TextModel {
    let field_node = NodeId(field.0);
    let mut runs: Vec<(NodeId, Node)> = Vec::new();
    let mut run_offsets: Vec<(NodeId, TextRunOffsets)> = Vec::new();
    // Where each of the layout's runs went: its first node, and the published
    // index each of its characters starts at, its length last.
    let mut placed: Vec<(usize, Vec<usize>)> = Vec::with_capacity(layout.runs.len());
    let mut row_of_previous: Option<usize> = None;
    let mut grapheme_cursor: usize = 0;

    for (run_index, run) in layout.runs.iter().enumerate() {
        let (chars, starts) = published_chars(
            layout,
            run,
            password,
            password_boundaries,
            &mut grapheme_cursor,
        );
        let word_starts = match (password, run.bytes.start) {
            // A password reads as one word: its own spaces are not told.
            (true, 0) => vec![0],
            (true, _) => Vec::new(),
            (false, _) => layout.word_starts(run_index),
        };
        let first_node = runs.len();

        let chunks: Vec<&[PublishedChar<'_>]> = if chars.is_empty() {
            vec![&[]]
        } else {
            chars.chunks(MAX_RUN_CHARS).collect()
        };
        for (chunk_index, chunk) in chunks.into_iter().enumerate() {
            let chunk_start = chunk_index * MAX_RUN_CHARS;
            let id = NodeId(PublishedNodeId::for_text_run(field, runs.len()).0);
            let mut node = Node::new(Role::TextRun);
            node.set_bounds(layout_rect_to_accesskit(
                &chunk_bounds(run, chunk),
                scale_factor,
            ));
            node.set_text_direction(if run.rtl {
                TextDirection::RightToLeft
            } else {
                TextDirection::LeftToRight
            });
            node.set_value(chunk.iter().map(|c| c.text).collect::<String>());
            node.set_character_lengths(
                chunk
                    .iter()
                    .map(|c| u8::try_from(c.text.len()).unwrap_or(u8::MAX))
                    .collect::<Vec<u8>>(),
            );
            let leading = chunk.first().map_or(0.0, |c| c.offset);
            let scale = scale_factor as f32;
            node.set_character_positions(
                chunk
                    .iter()
                    .map(|c| (c.offset - leading) * scale)
                    .collect::<Vec<f32>>(),
            );
            node.set_character_widths(
                chunk
                    .iter()
                    .map(|c| c.advance * scale)
                    .collect::<Vec<f32>>(),
            );
            node.set_word_starts(
                word_starts
                    .iter()
                    .filter_map(|&start| starts.get(start))
                    .filter_map(|&published| published.checked_sub(chunk_start))
                    .filter(|&local| local < chunk.len())
                    .filter_map(|local| u8::try_from(local).ok())
                    .collect::<Vec<u8>>(),
            );
            if row_of_previous == Some(run.row)
                && let Some((previous_id, previous)) = runs.last_mut()
            {
                previous.set_next_on_line(id);
                node.set_previous_on_line(*previous_id);
            }
            row_of_previous = Some(run.row);
            let positions = if let Some(last) = chunk.last() {
                chunk
                    .iter()
                    .map(|c| c.source_bytes.start)
                    .chain(std::iter::once(last.source_bytes.end))
                    .collect()
            } else {
                let empty_offset = if password && let Some(boundaries) = password_boundaries {
                    boundaries
                        .get(grapheme_cursor)
                        .or_else(|| boundaries.last())
                        .copied()
                        .unwrap_or(0)
                } else {
                    run.bytes.start
                };
                vec![empty_offset]
            };
            run_offsets.push((
                id,
                TextRunOffsets {
                    field: field_node,
                    positions,
                },
            ));
            runs.push((id, node));
        }
        placed.push((first_node, starts));
    }

    let selection = layout.selection.and_then(|(anchor, focus)| {
        let anchor = position(layout, &placed, &runs, anchor)?;
        let focus = position(layout, &placed, &runs, focus)?;
        Some(TextSelection { anchor, focus })
    });
    TextModel {
        runs,
        run_offsets,
        selection,
    }
}

/// Fills in what the frame drew for every staged text field: its runs become
/// its first children and its selection is set. A field whose text was not
/// drawn this frame keeps only its value. Returns the reverse offset table for
/// every published `TextRun` node.
pub(crate) fn complete_text_fields(
    nodes: &mut Vec<(NodeId, Node)>,
    fields: &[StagedTextField],
    layouts: &HashMap<PublishedNodeId, EditTextLayout>,
    scale_factor: f64,
) -> HashMap<NodeId, TextRunOffsets> {
    let mut run_nodes = Vec::new();
    let mut all_offsets = HashMap::new();
    for field in fields {
        let (Some(layout), Some((id, node))) =
            (layouts.get(&field.edit_text), nodes.get_mut(field.node))
        else {
            continue;
        };
        let model = text_model(
            PublishedNodeId(id.0),
            layout,
            field.password,
            field.password_boundaries.as_deref(),
            scale_factor,
        );
        let mut children: Vec<NodeId> = model.runs.iter().map(|(id, _)| *id).collect();
        children.extend_from_slice(node.children());
        node.set_children(children);
        if let Some(selection) = model.selection {
            node.set_text_selection(selection);
        }
        all_offsets.extend(model.run_offsets);
        run_nodes.extend(model.runs);
    }
    nodes.extend(run_nodes);
    all_offsets
}

/// A published text field whose runs wait for the frame to draw its text.
pub(crate) struct StagedTextField {
    /// The field's index among the update's nodes.
    pub node: usize,
    /// The view holding the field's text ([`edit_text_of`]).
    pub edit_text: PublishedNodeId,
    /// Whether the field is a password.
    pub password: bool,
    /// Grapheme-boundary byte offsets of a password field's real value, so
    /// selection requests on its published bullets map back to real-text bytes.
    pub password_boundaries: Option<Vec<usize>>,
}

/// A character as published: a whole character of the layout, a piece of one
/// too long for AccessKit, or a password's bullet.
struct PublishedChar<'a> {
    text: &'a str,
    /// Byte range this published character covers in the field's real text.
    source_bytes: Range<usize>,
    /// From the run's leading edge, in logical pixels.
    offset: f32,
    /// Along the run, in logical pixels.
    advance: f32,
}

/// The characters `run` is published as, and the published index each of
/// its layout characters starts at, with the total last.
fn published_chars<'a>(
    layout: &'a EditTextLayout,
    run: &EditTextRun,
    password: bool,
    password_boundaries: Option<&[usize]>,
    grapheme_cursor: &mut usize,
) -> (Vec<PublishedChar<'a>>, Vec<usize>) {
    let mut chars = Vec::with_capacity(run.chars.len());
    let mut starts = Vec::with_capacity(run.chars.len() + 1);
    for ch in &run.chars {
        starts.push(chars.len());
        let text = layout.text.get(ch.bytes.clone()).unwrap_or_default();
        if password {
            let source_bytes = match password_boundaries {
                Some(boundaries) => {
                    let start = boundaries
                        .get(*grapheme_cursor)
                        .or_else(|| boundaries.last())
                        .copied()
                        .unwrap_or(0);
                    let end = boundaries
                        .get(*grapheme_cursor + 1)
                        .copied()
                        .unwrap_or(start);
                    start..end
                }
                None => ch.bytes.clone(),
            };
            *grapheme_cursor += 1;
            chars.push(PublishedChar {
                text: PASSWORD_CHAR,
                source_bytes,
                offset: ch.offset,
                advance: ch.advance,
            });
            continue;
        }
        let pieces = split_at_most(text, MAX_CHAR_BYTES);
        let per_byte = if text.is_empty() {
            0.0
        } else {
            ch.advance / text.len() as f32
        };
        let mut done = 0;
        for piece in pieces {
            let piece_start = ch.bytes.start + done;
            let piece_end = piece_start + piece.len();
            chars.push(PublishedChar {
                text: piece,
                source_bytes: piece_start..piece_end,
                offset: ch.offset + done as f32 * per_byte,
                advance: piece.len() as f32 * per_byte,
            });
            done += piece.len();
        }
    }
    starts.push(chars.len());
    (chars, starts)
}

/// Splits `text` into pieces of at most `max` bytes, each ending on a char
/// boundary; a single char longer than `max` stays whole.
fn split_at_most(text: &str, max: usize) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while rest.len() > max {
        let cut = (1..=max).rev().find(|&i| rest.is_char_boundary(i));
        let Some(cut) = cut else { break };
        let (piece, tail) = rest.split_at(cut);
        pieces.push(piece);
        rest = tail;
    }
    pieces.push(rest);
    pieces
}

/// The bounds of the stretch of `run` that `chunk` covers.
fn chunk_bounds(run: &EditTextRun, chunk: &[PublishedChar<'_>]) -> Rect {
    let (Some(first), Some(last)) = (chunk.first(), chunk.last()) else {
        return run.bounds;
    };
    let near = first.offset;
    let far = last.offset + last.advance;
    let bounds = run.bounds;
    if run.rtl {
        let right = bounds.x + bounds.width;
        Rect::new(right - far, bounds.y, far - near, bounds.height)
    } else {
        Rect::new(bounds.x + near, bounds.y, far - near, bounds.height)
    }
}

/// The published position of a caret at `byte`.
fn position(
    layout: &EditTextLayout,
    placed: &[(usize, Vec<usize>)],
    runs: &[(NodeId, Node)],
    byte: usize,
) -> Option<TextPosition> {
    let (run, char_index) = layout.position_of(byte)?;
    let (first_node, starts) = placed.get(run)?;
    let published = *starts.get(char_index)?;
    let total = starts.last().copied().unwrap_or(0);
    // The end of the run is the end of its last node, not the start of a
    // node after it.
    let chunk = if published == total && total > 0 {
        (total - 1) / MAX_RUN_CHARS
    } else {
        published / MAX_RUN_CHARS
    };
    let (node, _) = runs.get(first_node + chunk)?;
    Some(TextPosition {
        node: *node,
        character_index: published - chunk * MAX_RUN_CHARS,
    })
}

#[cfg(all(test, feature = "text"))]
mod tests {
    use super::*;
    use crate::a11y::tree::WINDOW_NODE_ID;
    use crate::text::TextRenderer;
    use accesskit::{TreeId, TreeInfo, TreeUpdate};

    const FIELD: PublishedNodeId = PublishedNodeId(7);
    const UNBOUNDED: f32 = 100_000.0;

    fn layout(text: &str, width: f32, selection: Option<(usize, usize)>) -> EditTextLayout {
        let mut renderer = TextRenderer::new();
        let buffer = renderer.create_buffer_with_width(text, 16.0, 20.0, width);
        EditTextLayout::from_buffer(
            &buffer,
            [10.0, 40.0],
            1.0 / renderer.scale_factor(),
            selection,
        )
    }

    fn caret(model: &TextModel) -> Option<(NodeId, usize)> {
        let selection = model.selection?;
        assert_eq!(selection.anchor, selection.focus, "a bare caret");
        Some((selection.focus.node, selection.focus.character_index))
    }

    fn run_id(index: usize) -> NodeId {
        NodeId(PublishedNodeId::for_text_run(FIELD, index).0)
    }

    #[test]
    fn a_run_publishes_its_characters_and_the_caret() {
        let model = text_model(
            FIELD,
            &layout("hello world", UNBOUNDED, Some((5, 5))),
            false,
            None,
            1.0,
        );
        assert_eq!(model.runs.len(), 1);
        let (id, run) = &model.runs[0];
        assert_eq!(*id, run_id(0));
        assert_eq!(run.role(), Role::TextRun);
        assert_eq!(run.value(), Some("hello world"));
        assert_eq!(run.character_lengths(), &[1; 11]);
        assert_eq!(run.character_positions().map(<[f32]>::len), Some(11));
        assert_eq!(
            run.character_positions().and_then(<[f32]>::first),
            Some(&0.0)
        );
        assert!(
            run.character_widths()
                .is_some_and(|w| w.iter().all(|&w| w > 0.0))
        );
        assert_eq!(run.word_starts(), &[0, 6]);
        assert_eq!(run.text_direction(), Some(TextDirection::LeftToRight));
        assert_eq!(caret(&model), Some((run_id(0), 5)));
    }

    #[test]
    fn bounds_and_positions_are_physical_pixels() {
        let layout = layout("hello", UNBOUNDED, None);
        let model = text_model(FIELD, &layout, false, None, 2.0);
        let run = &model.runs[0].1;
        let bounds = run.bounds().expect("a run has bounds");
        assert_eq!(bounds.x0, f64::from(layout.runs[0].bounds.x) * 2.0);
        assert_eq!(
            bounds.y1 - bounds.y0,
            f64::from(layout.runs[0].bounds.height) * 2.0
        );
        let positions = run.character_positions().expect("positions");
        assert_eq!(positions[1], layout.runs[0].chars[1].offset * 2.0);
    }

    #[test]
    fn a_password_reads_as_bullets_in_one_word() {
        // The mask as drawn, echoing a space and then an `a`.
        let shown = "\u{2022}\u{2022} a";
        let model = text_model(
            FIELD,
            &layout(shown, UNBOUNDED, Some((8, 8))),
            true,
            None,
            1.0,
        );
        let run = &model.runs[0].1;
        assert_eq!(run.value(), Some("\u{2022}\u{2022}\u{2022}\u{2022}"));
        assert_eq!(run.character_lengths(), &[3, 3, 3, 3]);
        assert_eq!(run.word_starts(), &[0], "its space is not told");
        assert_eq!(caret(&model), Some((run_id(0), 4)));
    }

    #[test]
    fn a_long_row_is_published_as_runs_on_one_line() {
        let text = "ab ".repeat(200);
        let mut layout = layout(&text, UNBOUNDED, None);
        assert_eq!(layout.runs.len(), 1, "one row");
        let model = text_model(FIELD, &layout, false, None, 1.0);
        let lengths: Vec<usize> = model
            .runs
            .iter()
            .map(|(_, n)| n.character_lengths().len())
            .collect();
        assert_eq!(
            lengths,
            vec![MAX_RUN_CHARS, MAX_RUN_CHARS, 600 - 2 * MAX_RUN_CHARS]
        );
        let ids: Vec<NodeId> = model.runs.iter().map(|(id, _)| *id).collect();
        assert_eq!(model.runs[0].1.next_on_line(), Some(ids[1]));
        assert_eq!(model.runs[1].1.previous_on_line(), Some(ids[0]));
        assert_eq!(model.runs[1].1.next_on_line(), Some(ids[2]));
        assert_eq!(model.runs[2].1.next_on_line(), None);
        // Words start every three characters, counted afresh in each run.
        assert_eq!(model.runs[0].1.word_starts().last(), Some(&255));
        assert_eq!(model.runs[1].1.word_starts().first(), Some(&2));
        assert_eq!(model.runs[2].1.word_starts().first(), Some(&1));
        let text_of_runs: String = model.runs.iter().filter_map(|(_, n)| n.value()).collect();
        assert_eq!(text_of_runs, text);

        for (byte, expected) in [
            (0, (0, 0)),
            (255, (0, 255)),
            (256, (1, 0)),
            (300, (1, 44)),
            (600, (2, 88)),
        ] {
            layout.selection = Some((byte, byte));
            let model = text_model(FIELD, &layout, false, None, 1.0);
            assert_eq!(
                caret(&model),
                Some((ids[expected.0], expected.1)),
                "at {byte}"
            );
        }
    }

    #[test]
    fn an_overlong_cluster_is_published_in_pieces() {
        let cluster = format!("e{}", "\u{301}".repeat(200));
        let text = format!("{cluster}x");
        let mut layout = layout(&text, UNBOUNDED, None);
        assert_eq!(layout.runs[0].chars.len(), 2, "one cluster and an x");
        let model = text_model(FIELD, &layout, false, None, 1.0);
        let run = &model.runs[0].1;
        assert_eq!(run.character_lengths(), &[255, 146, 1]);
        assert_eq!(run.value(), Some(text.as_str()));
        for (byte, index) in [(0, 0), (cluster.len(), 2), (text.len(), 3)] {
            layout.selection = Some((byte, byte));
            let model = text_model(FIELD, &layout, false, None, 1.0);
            assert_eq!(caret(&model), Some((run_id(0), index)), "at {byte}");
        }
    }

    #[test]
    fn rows_are_separate_lines_and_a_rows_runs_are_one() {
        let wrapped = text_model(
            FIELD,
            &layout("one two three four five", 60.0, None),
            false,
            None,
            1.0,
        );
        assert!(wrapped.runs.len() > 1);
        assert!(wrapped.runs.iter().all(|(_, n)| n.next_on_line().is_none()));

        let mixed = text_model(
            FIELD,
            &layout("abc \u{5E9}\u{5DC}\u{5D5}\u{5DD}", UNBOUNDED, None),
            false,
            None,
            1.0,
        );
        assert_eq!(mixed.runs.len(), 2);
        assert_eq!(mixed.runs[0].1.next_on_line(), Some(mixed.runs[1].0));
        assert_eq!(
            mixed.runs[1].1.text_direction(),
            Some(TextDirection::RightToLeft)
        );
    }

    #[test]
    fn a_field_gets_its_runs_ahead_of_its_other_children() {
        let edit_text = PublishedNodeId::for_key(None, "field-text");
        let icon = NodeId(99);
        let mut field = Node::new(Role::TextInput);
        field.set_children(vec![icon]);
        let mut nodes = vec![(NodeId(FIELD.0), field)];
        let staged = [StagedTextField {
            node: 0,
            edit_text,
            password: false,
            password_boundaries: None,
        }];
        let layouts = HashMap::from([(edit_text, layout("hi", UNBOUNDED, Some((2, 2))))]);
        complete_text_fields(&mut nodes, &staged, &layouts, 1.0);

        assert_eq!(nodes.len(), 2, "the field, then its run");
        assert_eq!(nodes[1].0, run_id(0));
        assert_eq!(nodes[0].1.children(), &[run_id(0), icon]);
        let selection = nodes[0].1.text_selection().expect("the caret is set");
        assert_eq!(
            selection.focus,
            TextPosition {
                node: run_id(0),
                character_index: 2
            }
        );
    }

    #[test]
    fn a_field_whose_text_was_not_drawn_keeps_only_its_value() {
        let mut field = Node::new(Role::TextInput);
        field.set_value("hi");
        let mut nodes = vec![(NodeId(FIELD.0), field.clone())];
        let staged = [StagedTextField {
            node: 0,
            edit_text: PublishedNodeId::for_key(None, "field-text"),
            password: false,
            password_boundaries: None,
        }];
        complete_text_fields(&mut nodes, &staged, &HashMap::new(), 1.0);
        assert_eq!(nodes, vec![(NodeId(FIELD.0), field)]);
    }

    #[test]
    fn the_view_holding_the_value_is_found_in_its_layer() {
        use crate::api::text_content::TextEditInfo;
        let edit = TextEditInfo {
            caret: None,
            selection: None,
        };
        let value = View::new()
            .key("value")
            .text("hunter2")
            .text_edit_info(Some(edit.clone()));
        let field = View::new()
            .child(View::new().text("placeholder"))
            .child(View::new().child(value));
        assert_eq!(
            edit_text_of(None, &field),
            Some(PublishedNodeId::for_key(None, "value"))
        );
        assert_eq!(
            edit_text_of(Some("dialog"), &field),
            Some(PublishedNodeId::for_key(Some("dialog"), "value")),
            "keys are scoped by their tree, as published nodes are"
        );

        let itself = View::new().key("x").text("x").text_edit_info(Some(edit));
        assert_eq!(
            edit_text_of(None, &itself),
            Some(PublishedNodeId::for_key(None, "x"))
        );
        let label_only = View::new().child(View::new().text("label"));
        assert_eq!(edit_text_of(None, &label_only), None);
    }

    #[test]
    fn edit_text_of_prefers_caret_line_over_hit_only_siblings() {
        use crate::api::Color;
        use crate::api::text_content::{CaretInfo, SelectionInfo, TextEditInfo};

        let hit_only = TextEditInfo {
            caret: None,
            selection: None,
        };
        let selected_only = TextEditInfo {
            caret: None,
            selection: Some(SelectionInfo {
                anchor: 0,
                active: 4,
                color: Color::rgb(0, 120, 255),
            }),
        };
        let with_caret = TextEditInfo {
            caret: Some(CaretInfo {
                byte_offset: 2,
                color: Color::WHITE,
                width: 2.0,
                corner_radius: 1.0,
                height_padding: 0.0,
            }),
            selection: None,
        };

        let editor = View::new()
            .child(
                View::new()
                    .key("line-0")
                    .text("line zero")
                    .text_edit_info(Some(hit_only)),
            )
            .child(
                View::new()
                    .key("line-1")
                    .text("line one")
                    .text_edit_info(Some(selected_only)),
            )
            .child(
                View::new()
                    .key("line-2")
                    .text("line two")
                    .text_edit_info(Some(with_caret)),
            );

        assert_eq!(
            edit_text_of(None, &editor),
            Some(PublishedNodeId::for_key(None, "line-2"))
        );
    }

    /// Publishes `text` with a caret at `caret` as a field of `role`, and
    /// reads it back as AccessKit's platform adapters do.
    fn read_back(text: &str, caret: usize, role: Role, password: bool) -> accesskit_consumer::Tree {
        let field_id = NodeId(FIELD.0);
        let mut window = Node::new(Role::Window);
        window.set_children(vec![field_id]);
        let mut field = Node::new(role);
        field.set_value(if password {
            PASSWORD_CHAR.repeat(text.chars().count())
        } else {
            text.to_owned()
        });
        let mut nodes = vec![(WINDOW_NODE_ID, window), (field_id, field)];
        let edit_text = PublishedNodeId::for_key(None, "field-text");
        let staged = [StagedTextField {
            node: 1,
            edit_text,
            password,
            password_boundaries: None,
        }];
        let layouts = HashMap::from([(edit_text, layout(text, UNBOUNDED, Some((caret, caret))))]);
        complete_text_fields(&mut nodes, &staged, &layouts, 1.0);
        accesskit_consumer::Tree::new(
            TreeUpdate {
                nodes,
                tree: Some(TreeInfo::new(WINDOW_NODE_ID)),
                tree_id: TreeId::ROOT,
                focus: field_id,
            },
            true,
        )
    }

    #[test]
    fn accesskit_reads_the_lines_and_the_caret() {
        let text = "ab\ncd ef";
        for (caret, line, index) in [(5, 1, 5), (2, 0, 2), (3, 1, 3), (text.len(), 1, text.len())] {
            let tree = read_back(text, caret, Role::MultilineTextInput, false);
            let field = tree
                .state()
                .node_by_tree_local_id(NodeId(FIELD.0), TreeId::ROOT)
                .expect("the field is in the tree");
            assert!(field.supports_text_ranges());
            assert_eq!(field.document_range().text(), text);
            let focus = field
                .text_selection_focus()
                .expect("AccessKit resolves the caret");
            assert_eq!(focus.to_global_usv_index(), index, "caret at {caret}");
            assert_eq!(focus.to_line_index(), line, "caret at {caret}");
            let boxes = field
                .text_selection()
                .map(|r| r.bounding_boxes())
                .unwrap_or_default();
            assert_eq!(
                boxes.len(),
                1,
                "a caret has a box for magnifiers and highlights"
            );
        }
    }

    #[test]
    fn accesskit_reads_a_passwords_caret_among_its_bullets() {
        let shown = "\u{2022}\u{2022}\u{2022}";
        let tree = read_back(shown, 3, Role::PasswordInput, true);
        let field = tree
            .state()
            .node_by_tree_local_id(NodeId(FIELD.0), TreeId::ROOT)
            .expect("the field is in the tree");
        assert_eq!(field.document_range().text(), shown);
        let focus = field
            .text_selection_focus()
            .expect("AccessKit resolves the caret");
        assert_eq!(focus.to_global_usv_index(), 1);
    }

    /// The pipeline the bridge relies on: the layout a frame records for a
    /// field's text is filed under the identity the publish walk finds for
    /// the view holding it, on both render paths, across a rebuild, and in an
    /// overlay layer that repeats the main tree's keys.
    #[test]
    fn a_drawn_fields_text_is_recorded_under_the_identity_the_walk_finds() {
        use crate::api::Color;
        use crate::api::text_content::{CaretInfo, TextEditInfo};
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        use crate::layout::{OverlayLayer, ViewTree};

        let field_of = |text: &str| {
            let caret = TextEditInfo {
                caret: Some(CaretInfo {
                    byte_offset: 3,
                    color: Color::BLACK,
                    width: 2.0,
                    corner_radius: 1.0,
                    height_padding: 2.0,
                }),
                selection: None,
            };
            View::new()
                .key("field")
                .role(crate::a11y::Role::TextField)
                .a11y_value(text)
                .child(
                    View::new()
                        .key("field-text")
                        .text(text)
                        .font_size(16.0)
                        .text_edit_info(Some(caret)),
                )
        };
        for animated in [false, true] {
            let mut ctx = pollster::block_on(HeadlessContext::new(
                HeadlessConfig::new(200, 80).with_text(),
            ))
            .expect("a headless GPU context");
            let mut tree = ViewTree::new(View::new().child(field_of("hello"))).expect("a tree");
            let dialog = View::new()
                .style(crate::api::Style::new().background(Color::WHITE))
                .child(field_of("there"));
            let dialog = ViewTree::new(dialog).expect("a tree");
            tree.set_overlay(OverlayLayer::new("dialog", dialog));
            for frame in 0..2 {
                if frame > 0 {
                    tree.set_root(View::new().child(field_of("hello")))
                        .expect("a rebuild");
                }
                ctx.layout_view_tree(&mut tree, 200.0, 80.0, 0.0)
                    .expect("layout");
                // Shown in full: an entering overlay starts transparent and
                // is not drawn.
                for overlay in tree.overlays_mut() {
                    overlay.animation_progress = 1.0;
                }
                let drawn = if animated {
                    ctx.frame(wgpu::Color::BLACK)
                        .animated_view_tree(&tree)
                        .render()
                } else {
                    ctx.render_view_tree(&tree, wgpu::Color::BLACK)
                };
                drawn.expect("the frame draws");

                let layouts = ctx.compositor().edit_text_layouts();
                let dialog = &tree.overlays().next().expect("the dialog").tree;
                let fields = [
                    (None, &tree.root().child_views()[0], "hello"),
                    (Some("dialog"), &dialog.root().child_views()[0], "there"),
                ];
                for (layer, field, text) in fields {
                    let edit_text = edit_text_of(layer, field).expect("the field holds edit text");
                    let layout = layouts.get(&edit_text).unwrap_or_else(|| {
                        panic!("frame {frame}, animated {animated}, layer {layer:?}: not recorded")
                    });
                    assert_eq!(layout.text, text);
                    assert_eq!(layout.selection, Some((3, 3)));
                }
            }
        }
    }

    /// The clipped path replays a keyed subtree's cached scene while it is
    /// unchanged, text included, so after a rebuild its text still carries
    /// the `ViewId` of the tree that built the cache. Its key is the live
    /// view's, and that is what the frame files the text under.
    #[test]
    fn a_replayed_fields_text_keeps_the_identity_the_walk_finds() {
        use crate::api::text_content::TextEditInfo;
        use crate::api::{Overflow, Style};
        use crate::layout::{InteractionContext, TextMeasurer, ViewTree};

        struct Monospace;
        impl TextMeasurer for Monospace {
            fn measure_text(
                &mut self,
                text: &str,
                font_size: f32,
                line_height: f32,
                _max_width: Option<f32>,
                _font_weight: Option<u16>,
                _font_family: Option<&str>,
            ) -> (f32, f32) {
                (text.len() as f32 * font_size * 0.6, line_height)
            }
        }

        let build = || {
            let field = View::new().key("field").child(
                View::new()
                    .key("field-text")
                    .text("hello")
                    .text_edit_info(Some(TextEditInfo {
                        caret: None,
                        selection: None,
                    })),
            );
            View::new().child(
                View::new()
                    .key("scroller")
                    .style(Style::new().height(60.0).overflow(Overflow::Scroll))
                    .child(field)
                    .child(View::new().style(Style::new().height(300.0))),
            )
        };
        let mut tree = ViewTree::new(build()).expect("a tree");
        let state = InteractionContext::new();
        let mut first_id = None;
        for frame in 0..3 {
            if frame > 0 {
                tree.set_root(build()).expect("a rebuild");
            }
            tree.compute_layout_with_text(200.0, 80.0, &mut Monospace)
                .expect("layout");
            let scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &Default::default());
            let drawn = scene
                .text
                .iter()
                .find(|t| t.edit_info.is_some())
                .expect("the field's text is in the scene");
            let field = &tree.root().child_views()[0].child_views()[0];
            let live = &field.child_views()[0];
            let first = *first_id.get_or_insert(drawn.view_id);
            if frame > 0 {
                assert_eq!(
                    drawn.view_id, first,
                    "frame {frame}: replayed, not regenerated"
                );
                assert_ne!(
                    drawn.view_id,
                    live.id(),
                    "frame {frame}: the rebuild renumbered"
                );
            }
            let key = drawn
                .view_key
                .as_deref()
                .expect("a laid-out view has a key");
            assert_eq!(
                Some(PublishedNodeId::for_key(None, key)),
                edit_text_of(None, field),
                "frame {frame}"
            );
        }
    }

    #[test]
    fn a_piece_never_splits_a_char() {
        assert_eq!(split_at_most("abc", 2), vec!["ab", "c"]);
        assert_eq!(
            split_at_most("\u{301}\u{301}", 3),
            vec!["\u{301}", "\u{301}"]
        );
        assert_eq!(split_at_most("", 3), vec![""]);
        assert_eq!(
            split_at_most("\u{1F468}", 2),
            vec!["\u{1F468}"],
            "a char longer than the limit stays whole"
        );
    }

    #[test]
    fn run_offsets_round_trip_every_published_caret_position() {
        let long_row = "ab ".repeat(200);
        let overlong = format!("e{}x", "\u{301}".repeat(200));
        let cases: &[(&str, f32)] = &[
            ("", UNBOUNDED),
            ("hello world", UNBOUNDED),
            ("ab\ncd ef", UNBOUNDED),
            ("ab\n", UNBOUNDED),
            ("ab\r\ncd", UNBOUNDED),
            ("one two three four five", 60.0),
            ("well-known-hyphenated-words", 60.0),
            ("abc \u{5E9}\u{5DC}\u{5D5}\u{5DD}", UNBOUNDED),
            (&long_row, UNBOUNDED),
            (&overlong, UNBOUNDED),
        ];

        for &(text, width) in cases {
            let mut l = layout(text, width, None);
            let boundaries: Vec<usize> = text
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .chain(std::iter::once(text.len()))
                .collect();
            for &byte in &boundaries {
                l.selection = Some((byte, byte));
                let model = text_model(FIELD, &l, false, None, 1.0);
                let offsets: HashMap<NodeId, TextRunOffsets> =
                    model.run_offsets.into_iter().collect();
                let sel = model.selection.expect("caret placed");
                let run = offsets.get(&sel.focus.node).expect("published run mapped");
                assert_eq!(run.field, NodeId(FIELD.0));
                assert_eq!(
                    run.positions.get(sel.focus.character_index).copied(),
                    Some(byte),
                    "text {text:?} width {width} byte {byte}"
                );
            }
        }
    }

    #[test]
    fn accesskit_consumer_selection_resolves_back_to_source_bytes() {
        let text = "ab\ncd \u{6771}\u{4EAC}";
        let field_id = NodeId(FIELD.0);
        let mut window = Node::new(Role::Window);
        window.set_children(vec![field_id]);
        let mut field = Node::new(Role::MultilineTextInput);
        field.set_value(text);
        let mut nodes = vec![(WINDOW_NODE_ID, window), (field_id, field)];
        let edit_text = PublishedNodeId::for_key(None, "field-text");
        let staged = [StagedTextField {
            node: 1,
            edit_text,
            password: false,
            password_boundaries: None,
        }];
        let layouts = HashMap::from([(edit_text, layout(text, UNBOUNDED, Some((0, 0))))]);
        let offsets = complete_text_fields(&mut nodes, &staged, &layouts, 1.0);
        let tree = accesskit_consumer::Tree::new(
            TreeUpdate {
                nodes,
                tree: Some(TreeInfo::new(WINDOW_NODE_ID)),
                tree_id: TreeId::ROOT,
                focus: field_id,
            },
            true,
        );
        let node = tree
            .state()
            .node_by_tree_local_id(field_id, TreeId::ROOT)
            .expect("field");
        // Select "b\ncd 東" (USV indices 1..7 → bytes 1..9).
        let start = node
            .text_position_from_global_usv_index(1)
            .expect("start pos");
        let end = node
            .text_position_from_global_usv_index(7)
            .expect("end pos");
        let mut range = start.to_degenerate_range();
        range.set_end(end);
        let selection = range.to_text_selection();
        let anchor_run = offsets.get(&selection.anchor.node).expect("anchor run");
        let focus_run = offsets.get(&selection.focus.node).expect("focus run");
        assert_eq!(anchor_run.positions[selection.anchor.character_index], 1);
        assert_eq!(focus_run.positions[selection.focus.character_index], 9);
        assert_eq!(&text[1..9], "b\ncd \u{6771}");
    }

    #[test]
    fn a_password_selection_maps_bullets_back_to_real_text_bytes() {
        // Real password: "pä!🚀" (bytes 0, 1, 3, 4, 8; 4 graphemes).
        let real = "p\u{00E4}!\u{1F680}";
        let boundaries = password_grapheme_boundaries(real);
        assert_eq!(boundaries, vec![0, 1, 3, 4, 8]);

        for shown in [
            "\u{2022}\u{2022}\u{2022}\u{2022}",
            "\u{2022}\u{00E4}\u{2022}\u{2022}",
            real,
        ] {
            let model = text_model(
                FIELD,
                &layout(shown, UNBOUNDED, None),
                true,
                Some(&boundaries),
                1.0,
            );
            assert_eq!(model.run_offsets.len(), 1);
            assert_eq!(
                model.run_offsets[0].1.positions,
                vec![0, 1, 3, 4, 8],
                "shown {shown:?}"
            );
        }
    }
}
