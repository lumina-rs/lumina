//! Persistent chunked B-tree rope for editor-scale text documents.
//!
//! [`TextRope`] stores UTF-8 text in balanced `Arc`-shared leaf chunks indexed
//! by [`TextSummary`] monoids. Every node carries byte, scalar (`char`),
//! UTF-16 code unit, line-break, and longest-line counts so:
//!
//! - Inserts and deletes run in $O(\log n)$ time with copy-on-write path
//!   updates (`Arc::make_mut` mutates in place when no snapshot shares a node).
//! - [`TextRope::snapshot`] produces an immutable, `Send + Sync`
//!   [`RopeSnapshot`] in $O(1)$ time for background parsing, search, or saving.
//! - Byte $\leftrightarrow$ `(line, col_utf8, col_utf16)` conversions run in
//!   $O(\log n)$ time, supporting LSP UTF-16 coordinates and Tree-sitter byte
//!   points without flattening the document.
//! - [`RopeSnapshot::longest_line_bytes`] resolves in $O(1)$ time from the
//!   root summary for horizontal scrolling.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;

/// Target upper size (in bytes) of a leaf chunk before splitting.
const LEAF_SPLIT_BYTES: usize = 1024;
/// Minimum preferred size (in bytes) of a non-root leaf chunk before merging
/// with a sibling during concatenation.
const LEAF_MERGE_BYTES: usize = 256;
/// B-tree branching factor (children per internal node before splitting).
const TREE_ORDER: usize = 16;

/// Line- and column-addressed position inside a [`TextRope`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextPosition {
    /// Zero-based logical line index (`\n`-delimited).
    pub line: usize,
    /// UTF-8 byte offset from the start of `line`.
    pub col_utf8: usize,
    /// UTF-16 code-unit offset from the start of `line` (for LSP interop).
    pub col_utf16: usize,
}

impl TextPosition {
    /// Creates a new position.
    pub const fn new(line: usize, col_utf8: usize, col_utf16: usize) -> Self {
        Self {
            line,
            col_utf8,
            col_utf16,
        }
    }
}

/// Associative summary stored on every rope node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextSummary {
    /// Total UTF-8 byte length.
    pub bytes: usize,
    /// Total Unicode scalar values (`char`s).
    pub chars: usize,
    /// Total UTF-16 code units.
    pub utf16: usize,
    /// Count of `\n` line breaks in the subtree.
    pub lines: usize,
    /// Byte length before the first `\n` (or all bytes if `lines == 0`).
    pub first_line_bytes: usize,
    /// Byte length after the last `\n` (or all bytes if `lines == 0`).
    pub last_line_bytes: usize,
    /// Byte length (excluding `\n`) of the longest logical line in the subtree.
    pub longest_line_bytes: usize,
    /// Zero-based line offset within this subtree where `longest_line_bytes` occurs.
    pub longest_line_rel: usize,
}

impl TextSummary {
    /// Computes the summary of a UTF-8 string slice.
    pub fn of_str(s: &str) -> Self {
        let bytes = s.len();
        let mut chars = 0usize;
        let mut utf16 = 0usize;
        for ch in s.chars() {
            chars += 1;
            utf16 += ch.len_utf16();
        }

        let mut lines = 0usize;
        let mut first_line_bytes = 0usize;
        let mut longest_line_bytes = 0usize;
        let mut longest_line_rel = 0usize;
        let mut line_start = 0usize;

        for (i, &b) in s.as_bytes().iter().enumerate() {
            if b == b'\n' {
                let len = i - line_start;
                if lines == 0 {
                    first_line_bytes = len;
                }
                if len > longest_line_bytes {
                    longest_line_bytes = len;
                    longest_line_rel = lines;
                }
                lines += 1;
                line_start = i + 1;
            }
        }

        let last_line_bytes = bytes - line_start;
        if lines == 0 {
            first_line_bytes = last_line_bytes;
            longest_line_bytes = last_line_bytes;
            longest_line_rel = 0;
        } else if last_line_bytes > longest_line_bytes {
            longest_line_bytes = last_line_bytes;
            longest_line_rel = lines;
        }

        Self {
            bytes,
            chars,
            utf16,
            lines,
            first_line_bytes,
            last_line_bytes,
            longest_line_bytes,
            longest_line_rel,
        }
    }

    /// Combines two adjacent subtree summaries (`a` followed by `b`).
    pub fn combine(a: Self, b: Self) -> Self {
        if a.bytes == 0 {
            return b;
        }
        if b.bytes == 0 {
            return a;
        }

        let lines = a.lines + b.lines;
        let first_line_bytes = if a.lines == 0 {
            a.bytes + b.first_line_bytes
        } else {
            a.first_line_bytes
        };
        let last_line_bytes = if b.lines == 0 {
            a.last_line_bytes + b.bytes
        } else {
            b.last_line_bytes
        };

        let joined_bytes = a.last_line_bytes + b.first_line_bytes;
        let joined_rel = a.lines;

        let mut longest_line_bytes = a.longest_line_bytes;
        let mut longest_line_rel = a.longest_line_rel;

        if joined_bytes > longest_line_bytes
            || (joined_bytes == longest_line_bytes && joined_rel < longest_line_rel)
        {
            longest_line_bytes = joined_bytes;
            longest_line_rel = joined_rel;
        }

        let b_rel = a.lines + b.longest_line_rel;
        if b.longest_line_bytes > longest_line_bytes
            || (b.longest_line_bytes == longest_line_bytes && b_rel < longest_line_rel)
        {
            longest_line_bytes = b.longest_line_bytes;
            longest_line_rel = b_rel;
        }

        Self {
            bytes: a.bytes + b.bytes,
            chars: a.chars + b.chars,
            utf16: a.utf16 + b.utf16,
            lines,
            first_line_bytes,
            last_line_bytes,
            longest_line_bytes,
            longest_line_rel,
        }
    }
}

/// Description of a single contiguous edit applied to a [`TextRope`].
///
/// Matches the byte-offset and line/column coordinates expected by incremental
/// parsers (such as Tree-sitter `InputEdit`), LSP `didChange` notifications,
/// and virtualized layout caches.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EditDelta {
    /// Starting UTF-8 byte offset of the replaced range.
    pub start_byte: usize,
    /// Ending UTF-8 byte offset in the document before the edit.
    pub old_end_byte: usize,
    /// Ending UTF-8 byte offset in the document after the edit.
    pub new_end_byte: usize,
    /// Position of `start_byte` before and after the edit.
    pub start_pos: TextPosition,
    /// Position of `old_end_byte` before the edit.
    pub old_end_pos: TextPosition,
    /// Position of `new_end_byte` after the edit.
    pub new_end_pos: TextPosition,
    /// Number of `\n` line breaks removed by the edit.
    pub old_line_breaks: usize,
    /// Number of `\n` line breaks inserted by the edit.
    pub new_line_breaks: usize,
}

#[derive(Clone, Debug)]
enum Node {
    Leaf {
        text: String,
        summary: TextSummary,
    },
    Internal {
        height: u8,
        summary: TextSummary,
        children: Vec<Arc<Node>>,
        child_summaries: Vec<TextSummary>,
    },
}

impl Node {
    fn empty_leaf() -> Arc<Self> {
        Arc::new(Self::Leaf {
            text: String::new(),
            summary: TextSummary::default(),
        })
    }

    fn leaf(text: String) -> Arc<Self> {
        let summary = TextSummary::of_str(&text);
        Arc::new(Self::Leaf { text, summary })
    }

    fn internal(height: u8, children: Vec<Arc<Node>>) -> Arc<Self> {
        let mut child_summaries = Vec::with_capacity(children.len());
        let mut summary = TextSummary::default();
        for child in &children {
            let cs = child.summary();
            summary = TextSummary::combine(summary, cs);
            child_summaries.push(cs);
        }
        Arc::new(Self::Internal {
            height,
            summary,
            children,
            child_summaries,
        })
    }

    #[inline]
    fn summary(&self) -> TextSummary {
        match self {
            Self::Leaf { summary, .. } | Self::Internal { summary, .. } => *summary,
        }
    }

    #[inline]
    fn height(&self) -> u8 {
        match self {
            Self::Leaf { .. } => 0,
            Self::Internal { height, .. } => *height,
        }
    }

    fn recompute_summary(&mut self) {
        if let Self::Internal {
            summary,
            children,
            child_summaries,
            ..
        } = self
        {
            child_summaries.clear();
            let mut total = TextSummary::default();
            for child in children.iter() {
                let cs = child.summary();
                total = TextSummary::combine(total, cs);
                child_summaries.push(cs);
            }
            *summary = total;
        }
    }
}

/// Finds a valid UTF-8 split index near `target` within `s`, avoiding splitting
/// a `\r\n` sequence and preferring a `\n` boundary within the last 128 bytes.
fn choose_chunk_split(s: &str, target: usize) -> usize {
    let mut idx = floor_char_boundary_str(s, target.min(s.len()));
    if idx == 0 || idx == s.len() {
        return idx;
    }

    // Prefer ending a chunk right after a newline near the target so edits and
    // line lookups align cleanly with chunk boundaries.
    let search_lo = floor_char_boundary_str(s, idx.saturating_sub(128));
    if let Some(rel_nl) = s[search_lo..idx].rfind('\n') {
        let nl_end = search_lo + rel_nl + 1;
        if nl_end >= LEAF_MERGE_BYTES / 2 {
            return nl_end;
        }
    }

    // Never split between `\r` and `\n`.
    if s.as_bytes().get(idx.saturating_sub(1)) == Some(&b'\r')
        && s.as_bytes().get(idx) == Some(&b'\n')
    {
        if idx + 1 < s.len() {
            idx += 1;
        } else if idx > 1 {
            idx -= 1;
        }
    }
    idx
}

/// Builds a balanced B-tree rope node from `text` in $O(n)$ bottom-up time.
fn build_tree_from_str(text: &str) -> Arc<Node> {
    if text.len() <= LEAF_SPLIT_BYTES {
        return Node::leaf(text.to_string());
    }

    let mut level: Vec<Arc<Node>> = Vec::with_capacity(text.len() / (LEAF_SPLIT_BYTES / 2) + 1);
    let mut rest = text;
    while !rest.is_empty() {
        if rest.len() <= LEAF_SPLIT_BYTES {
            level.push(Node::leaf(rest.to_string()));
            break;
        }
        let split = choose_chunk_split(rest, LEAF_SPLIT_BYTES);
        let split = if split == 0 {
            ceil_char_boundary_str(rest, 1)
        } else {
            split
        };
        let (head, tail) = rest.split_at(split);
        level.push(Node::leaf(head.to_string()));
        rest = tail;
    }

    let mut height = 1u8;
    while level.len() > 1 {
        let mut next = Vec::with_capacity(level.len().div_ceil(TREE_ORDER));
        let mut iter = level.into_iter().peekable();
        while iter.peek().is_some() {
            let mut group = Vec::with_capacity(TREE_ORDER);
            for _ in 0..TREE_ORDER {
                if let Some(node) = iter.next() {
                    group.push(node);
                } else {
                    break;
                }
            }
            next.push(Node::internal(height, group));
        }
        // Avoid an underfull final internal node when there are multiple siblings.
        if next.len() >= 2 {
            let last_len = match next.last().map(Arc::as_ref) {
                Some(Node::Internal { children, .. }) => children.len(),
                _ => TREE_ORDER,
            };
            if last_len < TREE_ORDER / 2
                && let Some(last) = next.pop()
                && let Some(prev) = next.pop()
            {
                let mut merged = Vec::new();
                if let Node::Internal { children, .. } = prev.as_ref() {
                    merged.extend(children.iter().cloned());
                }
                if let Node::Internal { children, .. } = last.as_ref() {
                    merged.extend(children.iter().cloned());
                }
                let mid = merged.len() / 2;
                let right = merged.split_off(mid);
                next.push(Node::internal(height, merged));
                next.push(Node::internal(height, right));
            }
        }
        level = next;
        height = height.saturating_add(1);
    }

    level.pop().unwrap_or_else(Node::empty_leaf)
}

/// Splits `node` at `byte_offset` (which must lie on a char boundary within
/// `0..=node.summary().bytes`), returning `(left, right)`.
fn split_node(node: &Arc<Node>, byte_offset: usize) -> (Option<Arc<Node>>, Option<Arc<Node>>) {
    let total = node.summary().bytes;
    if byte_offset == 0 {
        return (None, (total > 0).then(|| Arc::clone(node)));
    }
    if byte_offset >= total {
        return ((total > 0).then(|| Arc::clone(node)), None);
    }

    match node.as_ref() {
        Node::Leaf { text, .. } => {
            let split = floor_char_boundary_str(text, byte_offset);
            let left = (split > 0).then(|| Node::leaf(text[..split].to_string()));
            let right = (split < text.len()).then(|| Node::leaf(text[split..].to_string()));
            (left, right)
        }
        Node::Internal {
            children,
            child_summaries,
            ..
        } => {
            let mut cursor = 0usize;
            for (idx, (child, cs)) in children.iter().zip(child_summaries.iter()).enumerate() {
                if byte_offset < cursor + cs.bytes {
                    let (mid_l, mid_r) = split_node(child, byte_offset - cursor);
                    let left = concat_slice(&children[..idx], mid_l);
                    let right = concat_prepend(mid_r, &children[idx + 1..]);
                    return (left, right);
                }
                cursor += cs.bytes;
                if byte_offset == cursor {
                    let left = concat_slice(&children[..=idx], None);
                    let right = concat_prepend(None, &children[idx + 1..]);
                    return (left, right);
                }
            }
            (Some(Arc::clone(node)), None)
        }
    }
}

fn concat_slice(nodes: &[Arc<Node>], tail: Option<Arc<Node>>) -> Option<Arc<Node>> {
    let mut acc: Option<Arc<Node>> = None;
    for n in nodes {
        acc = Some(match acc {
            None => Arc::clone(n),
            Some(prev) => concat_nodes(prev, Arc::clone(n)),
        });
    }
    if let Some(t) = tail {
        acc = Some(match acc {
            None => t,
            Some(prev) => concat_nodes(prev, t),
        });
    }
    acc
}

fn concat_prepend(head: Option<Arc<Node>>, nodes: &[Arc<Node>]) -> Option<Arc<Node>> {
    let mut acc = head;
    for n in nodes {
        acc = Some(match acc {
            None => Arc::clone(n),
            Some(prev) => concat_nodes(prev, Arc::clone(n)),
        });
    }
    acc
}

/// Concatenates two non-empty rope subtrees while maintaining B-tree balance,
/// leaf chunk-size bounds, and atomic `\r\n` boundaries.
fn concat_nodes(left: Arc<Node>, right: Arc<Node>) -> Arc<Node> {
    if left.summary().bytes == 0 {
        return right;
    }
    if right.summary().bytes == 0 {
        return left;
    }

    // If the seam joins a trailing `\r` on `left` with a leading `\n` on `right`,
    // or if the two boundary leaves are small enough to coalesce, merge the
    // boundary leaves cleanly first.
    let lh = left.height();
    let rh = right.height();

    if lh == 0
        && rh == 0
        && let (Node::Leaf { text: lt, .. }, Node::Leaf { text: rt, .. }) =
            (left.as_ref(), right.as_ref())
    {
        let crlf_seam = lt.ends_with('\r') && rt.starts_with('\n');
        if lt.len() + rt.len() <= LEAF_SPLIT_BYTES {
            let mut combined = String::with_capacity(lt.len() + rt.len());
            combined.push_str(lt);
            combined.push_str(rt);
            return Node::leaf(combined);
        }
        if crlf_seam {
            // Move the `\r` onto the right leaf so `\r\n` stays in one leaf.
            let l_new = Node::leaf(lt[..lt.len() - 1].to_string());
            let mut r_text = String::with_capacity(rt.len() + 1);
            r_text.push('\r');
            r_text.push_str(rt);
            let r_new = build_tree_from_str(&r_text);
            return concat_nodes(l_new, r_new);
        }
        return Node::internal(1, vec![left, right]);
    }

    // Merge tiny boundary leaves or repair a split `\r\n` seam across taller trees.
    let (left, right) = reconcile_seam(left, right);
    if left.summary().bytes == 0 {
        return right;
    }
    if right.summary().bytes == 0 {
        return left;
    }

    let lh = left.height();
    let rh = right.height();
    if lh == rh {
        match (left.as_ref(), right.as_ref()) {
            (Node::Internal { children: lc, .. }, Node::Internal { children: rc, .. })
                if lc.len() + rc.len() <= TREE_ORDER =>
            {
                let mut combined = Vec::with_capacity(lc.len() + rc.len());
                combined.extend(lc.iter().cloned());
                combined.extend(rc.iter().cloned());
                Node::internal(lh, combined)
            }
            _ => Node::internal(lh.saturating_add(1), vec![left, right]),
        }
    } else if lh > rh {
        match push_right(left, right) {
            PushResult::Single(n) => n,
            PushResult::Split(a, b) => Node::internal(a.height().saturating_add(1), vec![a, b]),
        }
    } else {
        match push_left(left, right) {
            PushResult::Single(n) => n,
            PushResult::Split(a, b) => Node::internal(a.height().saturating_add(1), vec![a, b]),
        }
    }
}

/// Checks if the rightmost leaf of `left` and leftmost leaf of `right` should
/// be merged (underfull leaf or `\r` + `\n` seam) and rewrites them if so.
fn reconcile_seam(left: Arc<Node>, right: Arc<Node>) -> (Arc<Node>, Arc<Node>) {
    let l_leaf = rightmost_leaf(&left);
    let r_leaf = leftmost_leaf(&right);
    let needs_merge = (l_leaf.len() < LEAF_MERGE_BYTES || r_leaf.len() < LEAF_MERGE_BYTES)
        && (l_leaf.len() + r_leaf.len() <= LEAF_SPLIT_BYTES);
    let crlf_seam = l_leaf.ends_with('\r') && r_leaf.starts_with('\n');
    if !needs_merge && !crlf_seam {
        return (left, right);
    }

    let (l_prefix, l_last) = pop_rightmost_leaf(left);
    let (r_first, r_suffix) = pop_leftmost_leaf(right);
    let mut seam = String::with_capacity(l_last.len() + r_first.len());
    seam.push_str(&l_last);
    seam.push_str(&r_first);
    let middle = build_tree_from_str(&seam);

    let new_left = match l_prefix {
        Some(lp) => concat_no_seam(lp, middle),
        None => middle,
    };
    let new_right = r_suffix.unwrap_or_else(Node::empty_leaf);
    (new_left, new_right)
}

fn concat_no_seam(left: Arc<Node>, right: Arc<Node>) -> Arc<Node> {
    if left.summary().bytes == 0 {
        return right;
    }
    if right.summary().bytes == 0 {
        return left;
    }
    let lh = left.height();
    let rh = right.height();
    if lh == rh {
        match (left.as_ref(), right.as_ref()) {
            (Node::Internal { children: lc, .. }, Node::Internal { children: rc, .. })
                if lc.len() + rc.len() <= TREE_ORDER =>
            {
                let mut combined = Vec::with_capacity(lc.len() + rc.len());
                combined.extend(lc.iter().cloned());
                combined.extend(rc.iter().cloned());
                Node::internal(lh, combined)
            }
            _ => Node::internal(lh.saturating_add(1), vec![left, right]),
        }
    } else if lh > rh {
        match push_right(left, right) {
            PushResult::Single(n) => n,
            PushResult::Split(a, b) => Node::internal(a.height().saturating_add(1), vec![a, b]),
        }
    } else {
        match push_left(left, right) {
            PushResult::Single(n) => n,
            PushResult::Split(a, b) => Node::internal(a.height().saturating_add(1), vec![a, b]),
        }
    }
}

fn rightmost_leaf(mut node: &Arc<Node>) -> &str {
    loop {
        match node.as_ref() {
            Node::Leaf { text, .. } => return text,
            Node::Internal { children, .. } => {
                if let Some(last) = children.last() {
                    node = last;
                } else {
                    return "";
                }
            }
        }
    }
}

fn leftmost_leaf(mut node: &Arc<Node>) -> &str {
    loop {
        match node.as_ref() {
            Node::Leaf { text, .. } => return text,
            Node::Internal { children, .. } => {
                if let Some(first) = children.first() {
                    node = first;
                } else {
                    return "";
                }
            }
        }
    }
}

fn pop_rightmost_leaf(mut node: Arc<Node>) -> (Option<Arc<Node>>, String) {
    match Arc::make_mut(&mut node) {
        Node::Leaf { text, .. } => (None, std::mem::take(text)),
        Node::Internal { children, .. } => {
            let Some(last) = children.pop() else {
                return (None, String::new());
            };
            let (rem, popped) = pop_rightmost_leaf(last);
            if let Some(r) = rem {
                children.push(r);
            }
            let remaining = match children.len() {
                0 => None,
                1 => children.pop(),
                _ => {
                    Arc::make_mut(&mut node).recompute_summary();
                    Some(node)
                }
            };
            (remaining, popped)
        }
    }
}

fn pop_leftmost_leaf(mut node: Arc<Node>) -> (String, Option<Arc<Node>>) {
    match Arc::make_mut(&mut node) {
        Node::Leaf { text, .. } => (std::mem::take(text), None),
        Node::Internal { children, .. } => {
            if children.is_empty() {
                return (String::new(), None);
            }
            let first = children.remove(0);
            let (popped, rem) = pop_leftmost_leaf(first);
            if let Some(r) = rem {
                children.insert(0, r);
            }
            let remaining = match children.len() {
                0 => None,
                1 => children.pop(),
                _ => {
                    Arc::make_mut(&mut node).recompute_summary();
                    Some(node)
                }
            };
            (popped, remaining)
        }
    }
}

enum PushResult {
    Single(Arc<Node>),
    Split(Arc<Node>, Arc<Node>),
}

/// Inserts `right` (height < `left.height()`) on the right spine of `left`.
fn push_right(mut left: Arc<Node>, right: Arc<Node>) -> PushResult {
    let lh = left.height();
    let rh = right.height();
    debug_assert!(lh > rh);

    let Node::Internal { children, .. } = Arc::make_mut(&mut left) else {
        return PushResult::Split(left, right);
    };

    if lh == rh + 1 {
        children.push(right);
    } else if let Some(last) = children.pop() {
        match push_right(last, right) {
            PushResult::Single(n) => children.push(n),
            PushResult::Split(a, b) => {
                children.push(a);
                children.push(b);
            }
        }
    }

    if children.len() <= TREE_ORDER {
        Arc::make_mut(&mut left).recompute_summary();
        PushResult::Single(left)
    } else {
        let mid = children.len() / 2;
        let right_children = children.split_off(mid);
        let right_node = Node::internal(lh, right_children);
        Arc::make_mut(&mut left).recompute_summary();
        PushResult::Split(left, right_node)
    }
}

/// Inserts `left` (height < `right.height()`) on the left spine of `right`.
fn push_left(left: Arc<Node>, mut right: Arc<Node>) -> PushResult {
    let lh = left.height();
    let rh = right.height();
    debug_assert!(rh > lh);

    let Node::Internal { children, .. } = Arc::make_mut(&mut right) else {
        return PushResult::Split(left, right);
    };

    if rh == lh + 1 {
        children.insert(0, left);
    } else if !children.is_empty() {
        let first = children.remove(0);
        match push_left(left, first) {
            PushResult::Single(n) => children.insert(0, n),
            PushResult::Split(a, b) => {
                children.insert(0, b);
                children.insert(0, a);
            }
        }
    }

    if children.len() <= TREE_ORDER {
        Arc::make_mut(&mut right).recompute_summary();
        PushResult::Single(right)
    } else {
        let mid = children.len() / 2;
        let right_children = children.split_off(mid);
        let right_node = Node::internal(rh, right_children);
        Arc::make_mut(&mut right).recompute_summary();
        PushResult::Split(right, right_node)
    }
}

/// Attempts an in-place single-leaf edit along the root-to-leaf path. Returns
/// `true` if handled without splitting/concatenating the tree.
fn try_edit_single_leaf(
    node: &mut Arc<Node>,
    start: usize,
    end: usize,
    replacement: &str,
    is_root: bool,
) -> bool {
    let total = node.summary().bytes;
    if start > total || end > total {
        return false;
    }

    match node.as_ref() {
        Node::Leaf { text, .. } => {
            let new_len = text.len() - (end - start) + replacement.len();
            if new_len > LEAF_SPLIT_BYTES {
                return false;
            }
            if !is_root && new_len < LEAF_MERGE_BYTES {
                return false;
            }
            // Reject edits that could create a `\r` at the end or `\n` at the
            // start of a non-root leaf (which could split CRLF across siblings).
            if !is_root
                && ((start == 0 && replacement.starts_with('\n'))
                    || (end == text.len() && replacement.ends_with('\r')))
            {
                return false;
            }
            if let Node::Leaf { text, summary } = Arc::make_mut(node) {
                text.replace_range(start..end, replacement);
                *summary = TextSummary::of_str(text);
                true
            } else {
                false
            }
        }
        Node::Internal {
            child_summaries, ..
        } => {
            let mut cursor = 0usize;
            let mut target_idx = None;
            for (idx, cs) in child_summaries.iter().enumerate() {
                let child_end = cursor + cs.bytes;
                if start >= cursor && end <= child_end {
                    // For a zero-width edit right on an interior boundary, avoid
                    // mutating a leaf boundary that could create a CRLF split.
                    if start > cursor && end < child_end || idx == 0 && start == 0 {
                        target_idx = Some((idx, start - cursor, end - cursor));
                        break;
                    }
                    // Safe if replacement doesn't start with '\n' or end with '\r'.
                    if !replacement.starts_with('\n') && !replacement.ends_with('\r') {
                        target_idx = Some((idx, start - cursor, end - cursor));
                        break;
                    }
                    return false;
                }
                if start < child_end {
                    // Range spans multiple children.
                    return false;
                }
                cursor = child_end;
            }

            let Some((idx, local_start, local_end)) = target_idx else {
                return false;
            };

            if let Node::Internal {
                children,
                child_summaries,
                summary,
                ..
            } = Arc::make_mut(node)
            {
                let Some(child) = children.get_mut(idx) else {
                    return false;
                };
                if !try_edit_single_leaf(child, local_start, local_end, replacement, false) {
                    return false;
                }
                if let Some(cs) = child_summaries.get_mut(idx) {
                    *cs = child.summary();
                }
                let mut total = TextSummary::default();
                for &cs in child_summaries.iter() {
                    total = TextSummary::combine(total, cs);
                }
                *summary = total;
                true
            } else {
                false
            }
        }
    }
}

/// Mutable persistent B-tree rope for large text documents.
#[derive(Clone, Debug)]
pub struct TextRope {
    root: Arc<Node>,
}

impl Default for TextRope {
    fn default() -> Self {
        Self::new()
    }
}

impl TextRope {
    /// Creates an empty rope.
    pub fn new() -> Self {
        Self {
            root: Node::empty_leaf(),
        }
    }

    /// Builds a rope from `text` in $O(n)$ time.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(text: &str) -> Self {
        Self {
            root: build_tree_from_str(text),
        }
    }

    /// Restores a mutable rope from an immutable [`RopeSnapshot`] in $O(1)$ time.
    pub fn from_snapshot(snapshot: RopeSnapshot) -> Self {
        Self {
            root: snapshot.root,
        }
    }

    /// Returns an immutable, `Send + Sync` snapshot in $O(1)$ time.
    #[inline]
    pub fn snapshot(&self) -> RopeSnapshot {
        RopeSnapshot {
            root: Arc::clone(&self.root),
        }
    }

    /// Returns the root [`TextSummary`].
    #[inline]
    pub fn summary(&self) -> TextSummary {
        self.root.summary()
    }

    /// Total UTF-8 byte length.
    #[inline]
    pub fn len_bytes(&self) -> usize {
        self.root.summary().bytes
    }

    /// Total Unicode scalar count.
    #[inline]
    pub fn len_chars(&self) -> usize {
        self.root.summary().chars
    }

    /// Total UTF-16 code-unit count.
    #[inline]
    pub fn len_utf16(&self) -> usize {
        self.root.summary().utf16
    }

    /// Returns `true` when the rope contains zero bytes.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len_bytes() == 0
    }

    /// Total number of logical lines (always at least `1`).
    #[inline]
    pub fn line_count(&self) -> usize {
        self.root.summary().lines + 1
    }

    /// Byte length (excluding `\n`) of the longest logical line, in $O(1)$ time.
    #[inline]
    pub fn longest_line_bytes(&self) -> usize {
        self.root.summary().longest_line_bytes
    }

    /// Zero-based line index of the longest logical line, in $O(1)$ time.
    #[inline]
    pub fn longest_line_index(&self) -> usize {
        self.root.summary().longest_line_rel
    }

    /// Replaces `range` (clamped and snapped outward to valid UTF-8 char
    /// boundaries) with `replacement`, returning the exact [`EditDelta`].
    pub fn replace_range(&mut self, range: Range<usize>, replacement: &str) -> EditDelta {
        let snap_before = self.snapshot();
        let len = snap_before.len_bytes();
        let start = snap_before.floor_char_boundary(range.start.min(len));
        let end = if range.end <= range.start {
            start
        } else {
            snap_before
                .ceil_char_boundary(range.end.min(len))
                .max(start)
        };

        let start_pos = snap_before.byte_to_position(start);
        let old_end_pos = snap_before.byte_to_position(end);
        let old_line_breaks = old_end_pos.line.saturating_sub(start_pos.line);

        if (start != end || !replacement.is_empty())
            && !try_edit_single_leaf(&mut self.root, start, end, replacement, true)
        {
            let (left, mid_right) = split_node(&self.root, start);
            let right = mid_right.and_then(|mr| split_node(&mr, end - start).1);
            let mid = (!replacement.is_empty()).then(|| build_tree_from_str(replacement));
            let combined = match (left, mid) {
                (Some(l), Some(m)) => Some(concat_nodes(l, m)),
                (Some(l), None) => Some(l),
                (None, Some(m)) => Some(m),
                (None, None) => None,
            };
            self.root = match (combined, right) {
                (Some(lm), Some(r)) => concat_nodes(lm, r),
                (Some(lm), None) => lm,
                (None, Some(r)) => r,
                (None, None) => Node::empty_leaf(),
            };
        }

        let new_end_byte = start + replacement.len();
        let new_end_pos = self.snapshot().byte_to_position(new_end_byte);
        let new_line_breaks = new_end_pos.line.saturating_sub(start_pos.line);

        EditDelta {
            start_byte: start,
            old_end_byte: end,
            new_end_byte,
            start_pos,
            old_end_pos,
            new_end_pos,
            old_line_breaks,
            new_line_breaks,
        }
    }

    /// Inserts `text` at `byte_offset` (snapped to a char boundary).
    pub fn insert(&mut self, byte_offset: usize, text: &str) -> EditDelta {
        self.replace_range(byte_offset..byte_offset, text)
    }

    /// Removes `range` (clamped/snapped to char boundaries).
    pub fn remove(&mut self, range: Range<usize>) -> EditDelta {
        self.replace_range(range, "")
    }
}

impl From<&str> for TextRope {
    fn from(s: &str) -> Self {
        Self::from_str(s)
    }
}

impl From<String> for TextRope {
    fn from(s: String) -> Self {
        Self::from_str(&s)
    }
}

impl PartialEq for TextRope {
    fn eq(&self, other: &Self) -> bool {
        self.snapshot() == other.snapshot()
    }
}

impl Eq for TextRope {}

impl fmt::Display for TextRope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.snapshot(), f)
    }
}

/// Immutable, `Send + Sync`, $O(1)$-clonable snapshot of a [`TextRope`].
#[derive(Clone, Debug)]
pub struct RopeSnapshot {
    root: Arc<Node>,
}

impl Default for RopeSnapshot {
    fn default() -> Self {
        Self {
            root: Node::empty_leaf(),
        }
    }
}

impl RopeSnapshot {
    /// Returns the root [`TextSummary`].
    #[inline]
    pub fn summary(&self) -> TextSummary {
        self.root.summary()
    }

    /// Total UTF-8 byte length.
    #[inline]
    pub fn len_bytes(&self) -> usize {
        self.root.summary().bytes
    }

    /// Total Unicode scalar count.
    #[inline]
    pub fn len_chars(&self) -> usize {
        self.root.summary().chars
    }

    /// Total UTF-16 code-unit count.
    #[inline]
    pub fn len_utf16(&self) -> usize {
        self.root.summary().utf16
    }

    /// Returns `true` when empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len_bytes() == 0
    }

    /// Total number of logical lines (always at least `1`).
    #[inline]
    pub fn line_count(&self) -> usize {
        self.root.summary().lines + 1
    }

    /// Byte length (excluding `\n`) of the longest logical line, in $O(1)$ time.
    #[inline]
    pub fn longest_line_bytes(&self) -> usize {
        self.root.summary().longest_line_bytes
    }

    /// Zero-based line index of the longest logical line, in $O(1)$ time.
    #[inline]
    pub fn longest_line_index(&self) -> usize {
        self.root.summary().longest_line_rel
    }

    /// Returns the largest valid UTF-8 character boundary `<= byte`.
    pub fn floor_char_boundary(&self, byte: usize) -> usize {
        let len = self.len_bytes();
        if byte >= len {
            return len;
        }
        let (leaf, leaf_start) = leaf_at_byte(&self.root, byte);
        leaf_start + floor_char_boundary_str(leaf, byte - leaf_start)
    }

    /// Returns the smallest valid UTF-8 character boundary `>= byte`.
    pub fn ceil_char_boundary(&self, byte: usize) -> usize {
        let len = self.len_bytes();
        if byte >= len {
            return len;
        }
        let (leaf, leaf_start) = leaf_at_byte(&self.root, byte);
        leaf_start + ceil_char_boundary_str(leaf, byte - leaf_start)
    }

    /// Returns the byte at `index`, or `None` if out of bounds.
    pub fn byte_at(&self, index: usize) -> Option<u8> {
        if index >= self.len_bytes() {
            return None;
        }
        let (leaf, leaf_start) = leaf_at_byte(&self.root, index);
        leaf.as_bytes().get(index - leaf_start).copied()
    }

    /// Returns the 0-based logical line index containing `byte_offset`.
    pub fn byte_to_line(&self, byte_offset: usize) -> usize {
        let target = byte_offset.min(self.len_bytes());
        let mut node = &self.root;
        let mut byte_acc = 0usize;
        let mut line_acc = 0usize;

        loop {
            match node.as_ref() {
                Node::Leaf { text, .. } => {
                    let local = (target - byte_acc).min(text.len());
                    line_acc += text.as_bytes()[..local]
                        .iter()
                        .filter(|&&b| b == b'\n')
                        .count();
                    return line_acc;
                }
                Node::Internal {
                    children,
                    child_summaries,
                    ..
                } => {
                    let mut descended = false;
                    for (child, cs) in children.iter().zip(child_summaries.iter()) {
                        if target < byte_acc + cs.bytes {
                            node = child;
                            descended = true;
                            break;
                        }
                        byte_acc += cs.bytes;
                        line_acc += cs.lines;
                    }
                    if !descended {
                        return line_acc;
                    }
                }
            }
        }
    }

    /// Returns the starting UTF-8 byte offset of 0-based `line`.
    ///
    /// If `line >= self.line_count()`, returns `self.len_bytes()`.
    pub fn line_to_byte(&self, line: usize) -> usize {
        if line == 0 {
            return 0;
        }
        let total_breaks = self.root.summary().lines;
        if line > total_breaks {
            return self.len_bytes();
        }
        let mut node = &self.root;
        let mut byte_acc = 0usize;
        let mut breaks_needed = line;

        loop {
            match node.as_ref() {
                Node::Leaf { text, .. } => {
                    for (i, &b) in text.as_bytes().iter().enumerate() {
                        if b == b'\n' {
                            breaks_needed -= 1;
                            if breaks_needed == 0 {
                                return byte_acc + i + 1;
                            }
                        }
                    }
                    return byte_acc + text.len();
                }
                Node::Internal {
                    children,
                    child_summaries,
                    ..
                } => {
                    let mut descended = false;
                    for (child, cs) in children.iter().zip(child_summaries.iter()) {
                        if breaks_needed <= cs.lines {
                            node = child;
                            descended = true;
                            break;
                        }
                        breaks_needed -= cs.lines;
                        byte_acc += cs.bytes;
                    }
                    if !descended {
                        return self.len_bytes();
                    }
                }
            }
        }
    }

    /// Returns the full byte range of `line`, including its trailing `\n` (if any).
    pub fn line_byte_range(&self, line: usize) -> Option<Range<usize>> {
        if line >= self.line_count() {
            return None;
        }
        let start = self.line_to_byte(line);
        let end = if line + 1 < self.line_count() {
            self.line_to_byte(line + 1)
        } else {
            self.len_bytes()
        };
        Some(start..end)
    }

    /// Returns the byte range of `line` excluding its trailing `\n` or `\r\n`.
    pub fn line_content_byte_range(&self, line: usize) -> Option<Range<usize>> {
        let mut range = self.line_byte_range(line)?;
        if range.end > range.start && self.byte_at(range.end - 1) == Some(b'\n') {
            range.end -= 1;
            if range.end > range.start && self.byte_at(range.end - 1) == Some(b'\r') {
                range.end -= 1;
            }
        }
        Some(range)
    }

    /// Converts a UTF-8 byte offset to a [`TextPosition`] in $O(\log n)$ time.
    pub fn byte_to_position(&self, byte_offset: usize) -> TextPosition {
        let byte = self.floor_char_boundary(byte_offset);
        let line = self.byte_to_line(byte);
        let line_start = self.line_to_byte(line);
        let col_utf8 = byte - line_start;
        let col_utf16 = self.utf16_len_in_range(line_start..byte);
        TextPosition {
            line,
            col_utf8,
            col_utf16,
        }
    }

    /// Converts a `(line, col_utf8)` [`TextPosition`] into a valid UTF-8 byte
    /// offset clamped to the line's content.
    pub fn position_to_byte(&self, pos: TextPosition) -> usize {
        let clamped_line = pos.line.min(self.line_count().saturating_sub(1));
        let Some(content) = self.line_content_byte_range(clamped_line) else {
            return 0;
        };
        let raw = content.start.saturating_add(pos.col_utf8).min(content.end);
        self.floor_char_boundary(raw)
    }

    /// Converts a `(line, col_utf16)` LSP position to a UTF-8 byte offset.
    pub fn utf16_to_byte(&self, line: usize, col_utf16: usize) -> usize {
        let clamped_line = line.min(self.line_count().saturating_sub(1));
        let Some(content) = self.line_content_byte_range(clamped_line) else {
            return 0;
        };
        let mut utf16_acc = 0usize;
        let mut byte_acc = content.start;
        for chunk in self.chunks_in_range(content.clone()) {
            for ch in chunk.chars() {
                let u16_len = ch.len_utf16();
                if utf16_acc + u16_len > col_utf16 {
                    return byte_acc;
                }
                utf16_acc += u16_len;
                byte_acc += ch.len_utf8();
            }
        }
        byte_acc
    }

    /// Converts a UTF-8 byte offset into a global UTF-16 code-unit offset.
    pub fn byte_to_utf16(&self, byte_offset: usize) -> usize {
        let target = self.floor_char_boundary(byte_offset);
        let mut node = &self.root;
        let mut byte_acc = 0usize;
        let mut utf16_acc = 0usize;
        loop {
            match node.as_ref() {
                Node::Leaf { text, .. } => {
                    let local = (target - byte_acc).min(text.len());
                    utf16_acc += text[..local].encode_utf16().count();
                    return utf16_acc;
                }
                Node::Internal {
                    children,
                    child_summaries,
                    ..
                } => {
                    let mut descended = false;
                    for (child, cs) in children.iter().zip(child_summaries.iter()) {
                        if target < byte_acc + cs.bytes {
                            node = child;
                            descended = true;
                            break;
                        }
                        byte_acc += cs.bytes;
                        utf16_acc += cs.utf16;
                    }
                    if !descended {
                        return utf16_acc;
                    }
                }
            }
        }
    }

    /// Converts a UTF-8 byte offset into a global `char` index.
    pub fn byte_to_char(&self, byte_offset: usize) -> usize {
        let target = self.floor_char_boundary(byte_offset);
        let mut node = &self.root;
        let mut byte_acc = 0usize;
        let mut char_acc = 0usize;
        loop {
            match node.as_ref() {
                Node::Leaf { text, .. } => {
                    let local = (target - byte_acc).min(text.len());
                    char_acc += text[..local].chars().count();
                    return char_acc;
                }
                Node::Internal {
                    children,
                    child_summaries,
                    ..
                } => {
                    let mut descended = false;
                    for (child, cs) in children.iter().zip(child_summaries.iter()) {
                        if target < byte_acc + cs.bytes {
                            node = child;
                            descended = true;
                            break;
                        }
                        byte_acc += cs.bytes;
                        char_acc += cs.chars;
                    }
                    if !descended {
                        return char_acc;
                    }
                }
            }
        }
    }

    /// Converts a global `char` index into a UTF-8 byte offset.
    pub fn char_to_byte(&self, char_idx: usize) -> usize {
        if char_idx >= self.len_chars() {
            return self.len_bytes();
        }
        let mut node = &self.root;
        let mut byte_acc = 0usize;
        let mut char_rem = char_idx;
        loop {
            match node.as_ref() {
                Node::Leaf { text, .. } => {
                    for (i, _) in text.char_indices() {
                        if char_rem == 0 {
                            return byte_acc + i;
                        }
                        char_rem -= 1;
                    }
                    return byte_acc + text.len();
                }
                Node::Internal {
                    children,
                    child_summaries,
                    ..
                } => {
                    let mut descended = false;
                    for (child, cs) in children.iter().zip(child_summaries.iter()) {
                        if char_rem < cs.chars {
                            node = child;
                            descended = true;
                            break;
                        }
                        char_rem -= cs.chars;
                        byte_acc += cs.bytes;
                    }
                    if !descended {
                        return self.len_bytes();
                    }
                }
            }
        }
    }

    /// Computes UTF-16 code units within `range` in $O(\log n)$ via prefix difference.
    pub fn utf16_len_in_range(&self, range: Range<usize>) -> usize {
        if range.start >= range.end {
            return 0;
        }
        self.byte_to_utf16(range.end)
            .saturating_sub(self.byte_to_utf16(range.start))
    }

    /// Iterates over all non-empty `&str` leaf chunks in the rope.
    pub fn chunks(&self) -> RopeChunks<'_> {
        self.chunks_in_range(0..self.len_bytes())
    }

    /// Iterates over `&str` slices covering `range` (clamped/snapped to char boundaries).
    pub fn chunks_in_range(&self, range: Range<usize>) -> RopeChunks<'_> {
        let len = self.len_bytes();
        let start = self.floor_char_boundary(range.start.min(len));
        let end = self.ceil_char_boundary(range.end.min(len)).max(start);
        RopeChunks::new(&self.root, start, end)
    }

    /// Copies `range` into a freshly allocated `String`.
    pub fn slice_to_string(&self, range: Range<usize>) -> String {
        let len = self.len_bytes();
        let start = self.floor_char_boundary(range.start.min(len));
        let end = self.ceil_char_boundary(range.end.min(len)).max(start);
        let mut out = String::with_capacity(end - start);
        for chunk in self.chunks_in_range(start..end) {
            out.push_str(chunk);
        }
        out
    }

    /// Copies the content of `line` (without trailing `\r\n` or `\n`) into `out`,
    /// clearing `out` first so callers can reuse a scratch buffer.
    pub fn line_str_into(&self, line: usize, out: &mut String) -> bool {
        out.clear();
        let Some(range) = self.line_content_byte_range(line) else {
            return false;
        };
        out.reserve(range.len());
        for chunk in self.chunks_in_range(range) {
            out.push_str(chunk);
        }
        true
    }

    /// Returns the content of `line` (without trailing `\r\n` or `\n`) as a `String`.
    pub fn line_to_string(&self, line: usize) -> Option<String> {
        let mut out = String::new();
        self.line_str_into(line, &mut out).then_some(out)
    }

    /// Moves one grapheme cluster backward from `byte_offset`, keeping `\r\n` atomic.
    pub fn prev_grapheme(&self, byte_offset: usize) -> usize {
        let pos = self.floor_char_boundary(byte_offset);
        if pos == 0 {
            return 0;
        }
        if self.byte_at(pos - 1) == Some(b'\n') {
            if pos >= 2 && self.byte_at(pos - 2) == Some(b'\r') {
                return pos - 2;
            }
            return pos - 1;
        }
        let line = self.byte_to_line(pos);
        let line_start = self.line_to_byte(line);
        let slice = self.slice_to_string(line_start..pos);
        let prev_local = slice
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(idx, _)| idx);
        line_start + prev_local
    }

    /// Moves one grapheme cluster forward from `byte_offset`, keeping `\r\n` atomic.
    pub fn next_grapheme(&self, byte_offset: usize) -> usize {
        let len = self.len_bytes();
        let pos = self.floor_char_boundary(byte_offset);
        if pos >= len {
            return len;
        }
        if self.byte_at(pos) == Some(b'\r') && self.byte_at(pos + 1) == Some(b'\n') {
            return pos + 2;
        }
        if self.byte_at(pos) == Some(b'\n') {
            return pos + 1;
        }
        let line = self.byte_to_line(pos);
        let line_end = self.line_content_byte_range(line).map_or(len, |r| r.end);
        if pos >= line_end {
            // At end of line content before line break; step across the line break.
            if self.byte_at(pos) == Some(b'\r') && self.byte_at(pos + 1) == Some(b'\n') {
                return pos + 2;
            }
            return (pos + 1).min(len);
        }
        let slice = self.slice_to_string(pos..line_end);
        let step = slice.graphemes(true).next().map_or(0, str::len);
        pos + step
    }

    /// Moves one word boundary backward from `byte_offset` without flattening the rope.
    pub fn prev_word(&self, byte_offset: usize) -> usize {
        let pos = self.floor_char_boundary(byte_offset);
        if pos == 0 {
            return 0;
        }
        let line = self.byte_to_line(pos);
        let line_start = self.line_to_byte(line);
        if pos == line_start {
            return self.prev_grapheme(pos);
        }
        let slice = self.slice_to_string(line_start..pos);
        line_start + crate::text::prev_word(&slice, slice.len())
    }

    /// Moves one word boundary forward from `byte_offset` without flattening the rope.
    pub fn next_word(&self, byte_offset: usize) -> usize {
        let len = self.len_bytes();
        let pos = self.floor_char_boundary(byte_offset);
        if pos >= len {
            return len;
        }
        let line = self.byte_to_line(pos);
        let line_end = self.line_content_byte_range(line).map_or(len, |r| r.end);
        if pos >= line_end {
            return self.next_grapheme(pos);
        }
        let slice = self.slice_to_string(pos..line_end);
        pos + crate::text::next_word(&slice, 0)
    }

    /// Returns `(start, end)` byte offsets of the word around `byte_offset`.
    pub fn word_boundaries_at(&self, byte_offset: usize) -> (usize, usize) {
        let pos = self.floor_char_boundary(byte_offset);
        let line = self.byte_to_line(pos);
        let Some(content) = self.line_content_byte_range(line) else {
            return (pos, pos);
        };
        let slice = self.slice_to_string(content.clone());
        let local = pos.saturating_sub(content.start).min(slice.len());
        let (lo, hi) = crate::text::find_word_boundaries(&slice, local);
        (content.start + lo, content.start + hi)
    }

    /// Streams over the rope to find all non-overlapping occurrences of `query`.
    pub fn find_all(&self, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
        if query.is_empty() || self.is_empty() {
            return Vec::new();
        }
        let mut results = Vec::new();
        let needle_lower = if case_sensitive {
            String::new()
        } else {
            query.to_lowercase()
        };
        let mut line_buf = String::new();
        // Fast path: single-line query searches line-by-line with zero full-file alloc.
        if !query.contains('\n') {
            for line_idx in 0..self.line_count() {
                let Some(range) = self.line_content_byte_range(line_idx) else {
                    continue;
                };
                if range.len() < query.len() && case_sensitive {
                    continue;
                }
                self.line_str_into(line_idx, &mut line_buf);
                if case_sensitive {
                    let mut search_from = 0usize;
                    while let Some(rel) = line_buf[search_from..].find(query) {
                        let start = range.start + search_from + rel;
                        let end = start + query.len();
                        results.push(start..end);
                        search_from += rel + query.len();
                    }
                } else {
                    find_case_insensitive_in_line(
                        &line_buf,
                        &needle_lower,
                        range.start,
                        &mut results,
                    );
                }
            }
            return results;
        }

        // Multi-line query: scan sliding window over chunks.
        let full = self.to_string();
        if case_sensitive {
            let mut search_from = 0usize;
            while let Some(rel) = full[search_from..].find(query) {
                let start = search_from + rel;
                let end = start + query.len();
                results.push(start..end);
                search_from = end;
            }
        } else {
            find_case_insensitive_in_line(&full, &needle_lower, 0, &mut results);
        }
        results
    }
}

fn find_case_insensitive_in_line(
    haystack: &str,
    needle_lower: &str,
    base_offset: usize,
    out: &mut Vec<Range<usize>>,
) {
    if needle_lower.is_empty() {
        return;
    }
    // Map each byte of lowercased haystack back to its originating char boundary
    // in `haystack` so Unicode case folding with byte-length changes stays safe.
    let mut lowered = String::with_capacity(haystack.len());
    let mut lower_to_orig: Vec<usize> = Vec::with_capacity(haystack.len() + 1);
    for (orig_idx, ch) in haystack.char_indices() {
        for lch in ch.to_lowercase() {
            let start_len = lowered.len();
            lowered.push(lch);
            for _ in start_len..lowered.len() {
                lower_to_orig.push(orig_idx);
            }
        }
    }
    lower_to_orig.push(haystack.len());

    let mut search_from = 0usize;
    while let Some(rel) = lowered[search_from..].find(needle_lower) {
        let l_start = search_from + rel;
        let l_end = l_start + needle_lower.len();
        if let (Some(&o_start), Some(&o_end)) =
            (lower_to_orig.get(l_start), lower_to_orig.get(l_end))
        {
            out.push((base_offset + o_start)..(base_offset + o_end));
        }
        search_from = l_end;
    }
}

impl PartialEq for RopeSnapshot {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.root, &other.root) {
            return true;
        }
        if self.len_bytes() != other.len_bytes() || self.summary().lines != other.summary().lines {
            return false;
        }
        let mut a_chunks = self.chunks();
        let mut b_chunks = other.chunks();
        let mut a_cur = a_chunks.next().unwrap_or("");
        let mut b_cur = b_chunks.next().unwrap_or("");
        loop {
            if a_cur.is_empty() && b_cur.is_empty() {
                return true;
            }
            if a_cur.is_empty() || b_cur.is_empty() {
                return false;
            }
            let n = a_cur.len().min(b_cur.len());
            if a_cur.as_bytes()[..n] != b_cur.as_bytes()[..n] {
                return false;
            }
            a_cur = &a_cur[n..];
            b_cur = &b_cur[n..];
            if a_cur.is_empty() {
                a_cur = a_chunks.next().unwrap_or("");
            }
            if b_cur.is_empty() {
                b_cur = b_chunks.next().unwrap_or("");
            }
        }
    }
}

impl Eq for RopeSnapshot {}

impl fmt::Display for RopeSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.chunks() {
            f.write_str(chunk)?;
        }
        Ok(())
    }
}

/// Iterator over UTF-8 `&str` chunks within a byte range of a [`RopeSnapshot`].
pub struct RopeChunks<'a> {
    stack: Vec<(&'a Node, usize, usize)>,
    start: usize,
    end: usize,
}

impl<'a> RopeChunks<'a> {
    fn new(root: &'a Node, start: usize, end: usize) -> Self {
        let mut iter = Self {
            stack: Vec::with_capacity(8),
            start,
            end,
        };
        if start < end {
            iter.descend(root, 0);
        }
        iter
    }

    fn descend(&mut self, mut node: &'a Node, mut base: usize) {
        loop {
            match node {
                Node::Leaf { .. } => {
                    self.stack.push((node, base, 0));
                    return;
                }
                Node::Internal {
                    children,
                    child_summaries,
                    ..
                } => {
                    let mut child_base = base;
                    let mut chosen = None;
                    for (idx, cs) in child_summaries.iter().enumerate() {
                        let child_end = child_base + cs.bytes;
                        if child_end > self.start {
                            chosen = Some((idx, child_base));
                            break;
                        }
                        child_base = child_end;
                    }
                    let Some((idx, cbase)) = chosen else {
                        return;
                    };
                    self.stack.push((node, cbase, idx));
                    if let Some(child) = children.get(idx) {
                        node = child.as_ref();
                        base = cbase;
                    } else {
                        return;
                    }
                }
            }
        }
    }
}

impl<'a> Iterator for RopeChunks<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some((node, base, idx)) = self.stack.pop() {
            match node {
                Node::Leaf { text, .. } => {
                    let leaf_end = base + text.len();
                    if base >= self.end {
                        self.stack.clear();
                        return None;
                    }
                    let lo = self.start.saturating_sub(base).min(text.len());
                    let hi = self.end.saturating_sub(base).min(text.len());

                    // Advance parent frames to the next sibling before returning.
                    while let Some((pnode, pbase, pidx)) = self.stack.pop() {
                        if let Node::Internal {
                            children,
                            child_summaries,
                            ..
                        } = pnode
                        {
                            let cur_bytes = child_summaries.get(pidx).map_or(0, |cs| cs.bytes);
                            let next_base = pbase + cur_bytes;
                            let next_idx = pidx + 1;
                            if next_idx < children.len() && next_base < self.end {
                                self.stack.push((pnode, next_base, next_idx));
                                if let Some(next_child) = children.get(next_idx) {
                                    self.descend(next_child.as_ref(), next_base);
                                }
                                break;
                            }
                        }
                    }

                    if leaf_end > self.start && lo < hi {
                        return Some(&text[lo..hi]);
                    }
                }
                Node::Internal {
                    children,
                    child_summaries,
                    ..
                } => {
                    let cur_bytes = child_summaries.get(idx).map_or(0, |cs| cs.bytes);
                    let next_base = base + cur_bytes;
                    let next_idx = idx + 1;
                    if next_idx < children.len() && next_base < self.end {
                        self.stack.push((node, next_base, next_idx));
                        if let Some(next_child) = children.get(next_idx) {
                            self.descend(next_child.as_ref(), next_base);
                        }
                    }
                }
            }
        }
        None
    }
}

fn leaf_at_byte(root: &Arc<Node>, byte: usize) -> (&str, usize) {
    let mut node = root;
    let mut base = 0usize;
    loop {
        match node.as_ref() {
            Node::Leaf { text, .. } => return (text, base),
            Node::Internal {
                children,
                child_summaries,
                ..
            } => {
                let mut descended = false;
                for (child, cs) in children.iter().zip(child_summaries.iter()) {
                    if byte < base + cs.bytes {
                        node = child;
                        descended = true;
                        break;
                    }
                    base += cs.bytes;
                }
                if !descended {
                    if let Some(last) = children.last() {
                        base = base.saturating_sub(last.summary().bytes);
                        node = last;
                    } else {
                        return ("", base);
                    }
                }
            }
        }
    }
}

#[inline]
fn floor_char_boundary_str(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[inline]
fn ceil_char_boundary_str(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_invariants(rope: &TextRope, expected: &str) {
        let snap = rope.snapshot();
        assert_eq!(snap.to_string(), expected);
        assert_eq!(snap.len_bytes(), expected.len());
        assert_eq!(snap.len_chars(), expected.chars().count());
        assert_eq!(snap.len_utf16(), expected.encode_utf16().count());

        let expected_lines: Vec<&str> = expected.split('\n').collect();
        assert_eq!(snap.line_count(), expected_lines.len());

        let expected_longest = expected_lines.iter().map(|l| l.len()).max().unwrap_or(0);
        assert_eq!(snap.longest_line_bytes(), expected_longest);

        // Verify CRLF is never split across leaves.
        let mut prev_ended_cr = false;
        for chunk in snap.chunks() {
            if prev_ended_cr {
                assert!(!chunk.starts_with('\n'), "CRLF split across leaf chunks");
            }
            prev_ended_cr = chunk.ends_with('\r');
        }
    }

    #[test]
    fn empty_and_small_edits() {
        let mut rope = TextRope::new();
        assert_invariants(&rope, "");
        rope.insert(0, "hello");
        assert_invariants(&rope, "hello");
        rope.insert(5, " world\nsecond line");
        assert_invariants(&rope, "hello world\nsecond line");
        rope.remove(5..11);
        assert_invariants(&rope, "hello\nsecond line");
    }

    #[test]
    fn bulk_load_and_snapshot_isolation() {
        let mut big = String::new();
        for i in 0..500 {
            big.push_str(&format!(
                "line {i:04}: fn example_{i}() -> usize {{ {i} }}\n"
            ));
        }
        let mut rope = TextRope::from_str(&big);
        assert_invariants(&rope, &big);

        let snap = rope.snapshot();
        let edit_pos = big.len() / 2;
        let delta = rope.replace_range(edit_pos..edit_pos + 12, "REPLACED\nNEW_LINE");
        assert_eq!(delta.start_byte, edit_pos);

        // Snapshot remains untouched after mutating the rope.
        assert_eq!(snap.to_string(), big);

        let mut expected = big;
        expected.replace_range(edit_pos..edit_pos + 12, "REPLACED\nNEW_LINE");
        assert_invariants(&rope, &expected);
    }

    #[test]
    fn utf16_and_multibyte_positions() {
        let text = "a😀b\n日本語\r\nend";
        let rope = TextRope::from_str(text);
        let snap = rope.snapshot();
        assert_invariants(&rope, text);

        // Line 0: 'a' (1B, 1 u16), '😀' (4B, 2 u16), 'b' (1B, 1 u16)
        assert_eq!(snap.byte_to_position(0), TextPosition::new(0, 0, 0));
        assert_eq!(snap.byte_to_position(1), TextPosition::new(0, 1, 1));
        assert_eq!(snap.byte_to_position(5), TextPosition::new(0, 5, 3));
        assert_eq!(snap.utf16_to_byte(0, 3), 5);

        // Line 1: "日本語" starts at byte 7
        assert_eq!(snap.line_to_byte(1), 7);
        assert_eq!(snap.line_to_string(1).as_deref(), Some("日本語"));
        assert_eq!(snap.utf16_to_byte(1, 2), 7 + "日本".len());

        // Line 2: "end"
        assert_eq!(snap.line_to_string(2).as_deref(), Some("end"));
    }

    #[test]
    fn crlf_seam_preserved_on_edits() {
        let mut rope = TextRope::from_str(&"a".repeat(1200));
        rope.insert(1023, "\r");
        rope.insert(1024, "\n");
        let mut expected = "a".repeat(1200);
        expected.insert_str(1023, "\r\n");
        assert_invariants(&rope, &expected);
    }

    #[test]
    fn snapshot_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<RopeSnapshot>();
    }

    #[test]
    fn find_all_single_and_multiline() {
        let rope = TextRope::from_str("Foo bar\nfoo BAZ\nbar foo");
        let snap = rope.snapshot();
        assert_eq!(snap.find_all("foo", true), vec![8..11, 20..23]);
        assert_eq!(snap.find_all("foo", false), vec![0..3, 8..11, 20..23]);
        assert_eq!(snap.find_all("bar\nfoo", true), vec![4..11]);
    }
}
