//! Stateful property tests verifying `TextRope`, `SelectionSet`, and
//! `DocumentBuffer` against a flat `String` oracle across arbitrary UTF-8,
//! emojis, CRLF/LF mixes, multi-cursor edits, and undo/redo sequences.

#![cfg(all(feature = "text", not(target_arch = "wasm32")))]

use lumina::text::{DocumentBuffer, SelectionRange, SelectionSet, TextEdit, TextRope};
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum RopeOp {
    Insert {
        pos_frac: u16,
        text: String,
    },
    Delete {
        a_frac: u16,
        b_frac: u16,
    },
    Replace {
        a_frac: u16,
        b_frac: u16,
        text: String,
    },
}

fn text_chunk_strategy() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            4 => prop::sample::select(vec![
                "a", "b", " ", "fn ", "let x = 42;", "\n", "\r\n", "\t", "😀", "日本", "e\u{0301}",
            ]).prop_map(str::to_string),
            1 => "[a-zA-Z0-9_ \n]{0,40}",
        ],
        0..12,
    )
    .prop_map(|parts| parts.concat())
}

fn rope_op_strategy() -> impl Strategy<Value = RopeOp> {
    prop_oneof![
        3 => (any::<u16>(), text_chunk_strategy()).prop_map(|(pos_frac, text)| RopeOp::Insert { pos_frac, text }),
        2 => (any::<u16>(), any::<u16>()).prop_map(|(a_frac, b_frac)| RopeOp::Delete { a_frac, b_frac }),
        3 => (any::<u16>(), any::<u16>(), text_chunk_strategy()).prop_map(|(a_frac, b_frac, text)| RopeOp::Replace { a_frac, b_frac, text }),
    ]
}

fn floor_char(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn map_frac(frac: u16, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        ((frac as usize) * len) / (u16::MAX as usize)
    }
}

fn verify_rope_against_oracle(rope: &TextRope, oracle: &str) {
    let snap = rope.snapshot();
    assert_eq!(snap.to_string(), oracle);
    assert_eq!(snap.len_bytes(), oracle.len());
    assert_eq!(snap.len_chars(), oracle.chars().count());
    assert_eq!(snap.len_utf16(), oracle.encode_utf16().count());

    let lines: Vec<&str> = oracle.split('\n').collect();
    assert_eq!(snap.line_count(), lines.len());

    let longest = lines.iter().map(|l| l.len()).max().unwrap_or(0);
    assert_eq!(snap.longest_line_bytes(), longest);

    // Check CRLF atomicity across leaf chunks.
    let mut prev_cr = false;
    for chunk in snap.chunks() {
        assert!(!chunk.is_empty() || oracle.is_empty());
        if prev_cr {
            assert!(!chunk.starts_with('\n'), "CRLF split across leaf boundary");
        }
        prev_cr = chunk.ends_with('\r');
    }

    // Spot-check line starts, content ranges, and UTF-16 round-trips.
    let mut byte_cursor = 0usize;
    for (line_idx, line) in lines.iter().enumerate() {
        assert_eq!(snap.line_to_byte(line_idx), byte_cursor);
        let expected_content = if line_idx + 1 < lines.len() {
            line.strip_suffix('\r').unwrap_or(line)
        } else {
            line
        };
        assert_eq!(
            snap.line_to_string(line_idx).as_deref(),
            Some(expected_content)
        );
        let pos = snap.byte_to_position(byte_cursor);
        assert_eq!(pos.line, line_idx);
        assert_eq!(pos.col_utf8, 0);
        assert_eq!(pos.col_utf16, 0);

        // End of line content UTF-16 round trip.
        let end_byte = byte_cursor + expected_content.len();
        let end_pos = snap.byte_to_position(end_byte);
        assert_eq!(end_pos.line, line_idx);
        assert_eq!(end_pos.col_utf8, expected_content.len());
        assert_eq!(end_pos.col_utf16, expected_content.encode_utf16().count());
        assert_eq!(snap.utf16_to_byte(line_idx, end_pos.col_utf16), end_byte);

        byte_cursor += line.len() + 1;
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn rope_matches_string_oracle(
        initial in "[a-zA-Z0-9 \n\r😀日]{0,3000}",
        ops in prop::collection::vec(rope_op_strategy(), 1..40),
    ) {
        let mut rope = TextRope::from_str(&initial);
        let mut oracle = initial;
        verify_rope_against_oracle(&rope, &oracle);

        for op in ops {
            let pre_snap = rope.snapshot();
            let pre_oracle = oracle.clone();
            match op {
                RopeOp::Insert { pos_frac, text } => {
                    let raw = map_frac(pos_frac, oracle.len());
                    let pos = floor_char(&oracle, raw);
                    let delta = rope.insert(raw, &text);
                    oracle.insert_str(pos, &text);
                    prop_assert_eq!(delta.start_byte, pos);
                    prop_assert_eq!(delta.new_end_byte, pos + text.len());
                }
                RopeOp::Delete { a_frac, b_frac } => {
                    let raw_a = map_frac(a_frac, oracle.len());
                    let raw_b = map_frac(b_frac, oracle.len());
                    let (lo, hi) = if raw_a <= raw_b { (raw_a, raw_b) } else { (raw_b, raw_a) };
                    let start = floor_char(&oracle, lo);
                    let end = if hi <= lo {
                        start
                    } else {
                        ceil_char(&oracle, hi).max(start)
                    };
                    rope.remove(lo..hi);
                    oracle.replace_range(start..end, "");
                }
                RopeOp::Replace { a_frac, b_frac, text } => {
                    let raw_a = map_frac(a_frac, oracle.len());
                    let raw_b = map_frac(b_frac, oracle.len());
                    let (lo, hi) = if raw_a <= raw_b { (raw_a, raw_b) } else { (raw_b, raw_a) };
                    let start = floor_char(&oracle, lo);
                    let end = if hi <= lo {
                        start
                    } else {
                        ceil_char(&oracle, hi).max(start)
                    };
                    rope.replace_range(lo..hi, &text);
                    oracle.replace_range(start..end, &text);
                }
            }
            // Prior snapshot stayed immutable.
            prop_assert_eq!(pre_snap.to_string(), pre_oracle);
            verify_rope_against_oracle(&rope, &oracle);
        }
    }

    #[test]
    fn document_undo_redo_round_trips(
        initial in "[a-z0-9 \n😀]{0,500}",
        edits in prop::collection::vec((any::<u16>(), any::<u16>(), "[a-z\n😀]{0,20}"), 1..25),
    ) {
        let mut doc = DocumentBuffer::new(&initial).with_undo_limit(200);
        let mut history = vec![initial];

        for (a, b, rep) in edits {
            let cur_len = doc.len_bytes();
            let lo = map_frac(a.min(b), cur_len);
            let hi = map_frac(a.max(b), cur_len);
            doc.break_undo_group();
            let deltas = doc.apply_edits(&[TextEdit::new(lo..hi, rep)]);
            if !deltas.is_empty() {
                history.push(doc.snapshot().to_string());
            }
        }

        // Undo all the way back to initial.
        for expected in history.iter().rev().skip(1) {
            prop_assert!(doc.undo().is_some());
            prop_assert_eq!(doc.snapshot().to_string(), expected.as_str());
        }
        prop_assert!(doc.undo().is_none());

        // Redo all the way forward.
        for expected in history.iter().skip(1) {
            prop_assert!(doc.redo().is_some());
            prop_assert_eq!(doc.snapshot().to_string(), expected.as_str());
        }
        prop_assert!(doc.redo().is_none());
    }

    #[test]
    fn selection_set_always_sorted_disjoint_and_non_empty(
        raw in prop::collection::vec((0usize..500, 0usize..500), 1..20),
        primary in 0usize..20,
    ) {
        let ranges = raw.into_iter().map(|(a, b)| SelectionRange::new(a, b));
        let set = SelectionSet::from_ranges(ranges, primary);
        prop_assert!(!set.is_empty());
        prop_assert!(set.primary_index() < set.len());
        for pair in set.ranges().windows(2) {
            let a = pair[0];
            let b = pair[1];
            prop_assert!(a.end() <= b.start());
            if a.is_empty() && b.is_empty() {
                prop_assert!(a.start() < b.start());
            }
        }
    }
}
