//! Fine-grained reactive [`Store`] with statically typed field and collection
//! lenses.
//!
//! A `Store<T>` keeps one single-source-of-truth value on the UI thread and
//! attaches lazy, valueless reactive triggers per accessed field path. Writing
//! one leaf field wakes only observers of that field (and whole-parent/root
//! observers), leaving sibling fields, unaffected rows, and collection length
//! observers untouched.
//!
//! Pair with `#[derive(Store)]` (enabled by default via the `macros` feature)
//! to generate ergonomic field accessors on `Store<S>`, `StoreField<Root, S>`,
//! and `OptionField<Root, S>`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::rc::{Rc, Weak};

use super::node::{NodeState, ReactiveNode, mark_dirty, maybe_flush, track_read};

/// A single step along a path inside a [`Store`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathSegment {
    /// Struct field index (typically assigned sequentially by `#[derive(Store)]`).
    Field(u16),
    /// Element index inside a `Vec<T>`.
    Index(usize),
    /// Inner payload of an `Option<T>`.
    Some,
}

/// Path from a [`Store`]'s root value to a nested field or collection element.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct StorePath {
    segments: Vec<PathSegment>,
}

impl StorePath {
    /// Returns the empty root path.
    pub fn root() -> Self {
        Self {
            segments: Vec::new(),
        }
    }

    /// Returns a new path with `segment` appended.
    pub fn child(&self, segment: PathSegment) -> Self {
        let mut segments = Vec::with_capacity(self.segments.len() + 1);
        segments.extend_from_slice(&self.segments);
        segments.push(segment);
        Self { segments }
    }

    /// Returns `true` if `self` is a prefix of (or equal to) `other`.
    fn is_prefix_of(&self, other: &Self) -> bool {
        other.segments.len() >= self.segments.len()
            && other.segments[..self.segments.len()] == self.segments[..]
    }

    /// Returns `true` if `other` is strictly deeper than `self` under `self`.
    fn is_strict_prefix_of(&self, other: &Self) -> bool {
        other.segments.len() > self.segments.len()
            && other.segments[..self.segments.len()] == self.segments[..]
    }

    /// Returns the `PathSegment::Index(i)` immediately following `prefix`, if
    /// `self` starts with `prefix` followed by an index segment.
    fn index_after(&self, prefix: &Self) -> Option<usize> {
        if self.segments.len() > prefix.segments.len()
            && self.segments[..prefix.segments.len()] == prefix.segments[..]
            && let PathSegment::Index(i) = self.segments[prefix.segments.len()]
        {
            return Some(i);
        }
        None
    }

    /// Yields every ancestor prefix of `self`, from the root up to `self`
    /// inclusive.
    fn ancestor_prefixes(&self) -> impl Iterator<Item = Self> + '_ {
        (0..=self.segments.len()).map(|len| Self {
            segments: self.segments[..len].to_vec(),
        })
    }
}

/// A valueless reactive source node backing one path or structural trigger in
/// a [`Store`].
struct TriggerNode {
    version: Cell<u64>,
    observers: RefCell<Vec<Weak<dyn ReactiveNode>>>,
}

impl TriggerNode {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            version: Cell::new(0),
            observers: RefCell::new(Vec::new()),
        })
    }

    /// Bumps version and marks all live observers dirty without flushing yet.
    fn mark_observers(&self) {
        self.version.set(self.version.get() + 1);
        let observers: Vec<Weak<dyn ReactiveNode>> = {
            let mut observers = self.observers.borrow_mut();
            observers.retain(|w| w.strong_count() > 0);
            observers.clone()
        };
        for weak in observers {
            if let Some(node) = weak.upgrade() {
                mark_dirty(node);
            }
        }
    }

    fn has_live_observers(&self) -> bool {
        self.observers.borrow().iter().any(|w| w.strong_count() > 0)
    }
}

impl ReactiveNode for TriggerNode {
    fn resolve(self: Rc<Self>) {}

    fn version(&self) -> u64 {
        self.version.get()
    }

    fn state(&self) -> NodeState {
        NodeState::Clean
    }

    fn set_state(&self, _state: NodeState) {}

    fn for_each_observer(&self, f: &mut dyn FnMut(Rc<dyn ReactiveNode>)) {
        let observers: Vec<Weak<dyn ReactiveNode>> = self.observers.borrow().clone();
        for weak in observers {
            if let Some(node) = weak.upgrade() {
                f(node);
            }
        }
    }

    fn add_observer(&self, observer: Weak<dyn ReactiveNode>) {
        self.observers.borrow_mut().push(observer);
    }

    fn remove_observer(&self, observer: &Weak<dyn ReactiveNode>) {
        self.observers
            .borrow_mut()
            .retain(|w| !Weak::ptr_eq(w, observer));
    }

    fn enqueue_if_effect(self: Rc<Self>) {}
}

#[derive(Default)]
struct TriggerRegistry {
    /// Value/subtree triggers: notified when `path`, any ancestor, or any
    /// descendant of `path` changes.
    subtree: HashMap<StorePath, Rc<TriggerNode>>,
    /// Structural length triggers for collections (`Vec::len` / `is_empty`):
    /// notified on push/pop/remove/swap_remove/clear/whole replacement, NOT on
    /// leaf edits inside existing elements.
    len: HashMap<StorePath, Rc<TriggerNode>>,
}

impl TriggerRegistry {
    fn get_or_insert_subtree(&mut self, path: &StorePath) -> Rc<TriggerNode> {
        if let Some(existing) = self.subtree.get(path) {
            return Rc::clone(existing);
        }
        let node = TriggerNode::new();
        self.subtree.insert(path.clone(), Rc::clone(&node));
        node
    }

    fn get_or_insert_len(&mut self, path: &StorePath) -> Rc<TriggerNode> {
        if let Some(existing) = self.len.get(path) {
            return Rc::clone(existing);
        }
        let node = TriggerNode::new();
        self.len.insert(path.clone(), Rc::clone(&node));
        node
    }

    /// Collects triggers affected by a write at `path` (all ancestors, `path`
    /// itself, and all existing descendants under `path`, plus any `len`
    /// triggers at or under `path`).
    fn collect_write(&mut self, path: &StorePath) -> Vec<Rc<TriggerNode>> {
        self.prune_dead();
        let mut to_notify = Vec::new();

        for prefix in path.ancestor_prefixes() {
            if let Some(node) = self.subtree.get(&prefix) {
                to_notify.push(Rc::clone(node));
            }
        }
        for (p, node) in &self.subtree {
            if path.is_strict_prefix_of(p) {
                to_notify.push(Rc::clone(node));
            }
        }
        for (p, node) in &self.len {
            if path.is_prefix_of(p) {
                to_notify.push(Rc::clone(node));
            }
        }

        to_notify
    }

    /// Collects triggers affected by a collection `push` or `pop` at
    /// `vec_path` affecting element `slot_index` (leaves existing elements at
    /// other indices untouched).
    fn collect_vec_slot_and_len(
        &mut self,
        vec_path: &StorePath,
        slot_index: usize,
    ) -> Vec<Rc<TriggerNode>> {
        self.prune_dead();
        let mut to_notify = Vec::new();
        let slot_path = vec_path.child(PathSegment::Index(slot_index));

        if let Some(len_node) = self.len.get(vec_path) {
            to_notify.push(Rc::clone(len_node));
        }
        for prefix in vec_path.ancestor_prefixes() {
            if let Some(node) = self.subtree.get(&prefix) {
                to_notify.push(Rc::clone(node));
            }
        }
        for (p, node) in &self.subtree {
            if slot_path.is_prefix_of(p) {
                to_notify.push(Rc::clone(node));
            }
        }
        for (p, node) in &self.len {
            if slot_path.is_prefix_of(p) {
                to_notify.push(Rc::clone(node));
            }
        }

        to_notify
    }

    /// Collects triggers affected by `Vec::remove(from_index)` (shifts all
    /// elements with `i >= from_index`, leaving `0..from_index` untouched).
    fn collect_vec_shift_from(
        &mut self,
        vec_path: &StorePath,
        from_index: usize,
    ) -> Vec<Rc<TriggerNode>> {
        self.prune_dead();
        let mut to_notify = Vec::new();

        if let Some(len_node) = self.len.get(vec_path) {
            to_notify.push(Rc::clone(len_node));
        }
        for prefix in vec_path.ancestor_prefixes() {
            if let Some(node) = self.subtree.get(&prefix) {
                to_notify.push(Rc::clone(node));
            }
        }
        for (p, node) in &self.subtree {
            if let Some(idx) = p.index_after(vec_path)
                && idx >= from_index
            {
                to_notify.push(Rc::clone(node));
            }
        }
        for (p, node) in &self.len {
            if let Some(idx) = p.index_after(vec_path)
                && idx >= from_index
            {
                to_notify.push(Rc::clone(node));
            }
        }

        to_notify
    }

    /// Collects triggers affected by `Vec::swap_remove(index)` where `last`
    /// was the previous final index (leaves all other elements untouched).
    fn collect_vec_swap_remove(
        &mut self,
        vec_path: &StorePath,
        index: usize,
        last: usize,
    ) -> Vec<Rc<TriggerNode>> {
        self.prune_dead();
        let mut to_notify = Vec::new();

        if let Some(len_node) = self.len.get(vec_path) {
            to_notify.push(Rc::clone(len_node));
        }
        for prefix in vec_path.ancestor_prefixes() {
            if let Some(node) = self.subtree.get(&prefix) {
                to_notify.push(Rc::clone(node));
            }
        }
        for (p, node) in &self.subtree {
            if let Some(idx) = p.index_after(vec_path)
                && (idx == index || idx == last)
            {
                to_notify.push(Rc::clone(node));
            }
        }
        for (p, node) in &self.len {
            if let Some(idx) = p.index_after(vec_path)
                && (idx == index || idx == last)
            {
                to_notify.push(Rc::clone(node));
            }
        }

        to_notify
    }

    fn prune_dead(&mut self) {
        self.subtree
            .retain(|_, node| Rc::strong_count(node) > 1 || node.has_live_observers());
        self.len
            .retain(|_, node| Rc::strong_count(node) > 1 || node.has_live_observers());
    }
}

struct StoreInner<T> {
    value: RefCell<T>,
    triggers: RefCell<TriggerRegistry>,
}

impl<T> StoreInner<T> {
    fn track_subtree(&self, path: &StorePath) {
        let node = self.triggers.borrow_mut().get_or_insert_subtree(path);
        track_read(node as Rc<dyn ReactiveNode>);
    }

    fn track_len(&self, path: &StorePath) {
        let node = self.triggers.borrow_mut().get_or_insert_len(path);
        track_read(node as Rc<dyn ReactiveNode>);
    }

    fn fire(&self, triggers: Vec<Rc<TriggerNode>>) {
        crate::engine::activity::mark_signals_dirty();
        for node in triggers {
            node.mark_observers();
        }
        maybe_flush();
    }

    fn notify_write(&self, path: &StorePath) {
        let triggers = self.triggers.borrow_mut().collect_write(path);
        self.fire(triggers);
    }

    fn notify_vec_slot(&self, vec_path: &StorePath, slot_index: usize) {
        let triggers = self
            .triggers
            .borrow_mut()
            .collect_vec_slot_and_len(vec_path, slot_index);
        self.fire(triggers);
    }

    fn notify_vec_shift(&self, vec_path: &StorePath, from_index: usize) {
        let triggers = self
            .triggers
            .borrow_mut()
            .collect_vec_shift_from(vec_path, from_index);
        self.fire(triggers);
    }

    fn notify_vec_swap_remove(&self, vec_path: &StorePath, index: usize, last: usize) {
        let triggers = self
            .triggers
            .borrow_mut()
            .collect_vec_swap_remove(vec_path, index, last);
        self.fire(triggers);
    }
}

/// A fine-grained reactive container for nested application state.
///
/// Cloning a `Store<T>` is a cheap `Rc` clone pointing to the same underlying
/// state. Instead of storing dozens of individual `Signal<Field>` handles (or
/// deep-cloning a large struct on every edit), wrap the struct in `Store<T>`,
/// derive `#[derive(Store)]`, and read or write individual fields and
/// collection elements with per-path tracking.
pub struct Store<T> {
    inner: Rc<StoreInner<T>>,
}

impl<T: 'static> Store<T> {
    /// Creates a new reactive store owning `value`.
    pub fn new(value: T) -> Self {
        Self {
            inner: Rc::new(StoreInner {
                value: RefCell::new(value),
                triggers: RefCell::new(TriggerRegistry::default()),
            }),
        }
    }

    /// Clones and returns the entire root value, subscribing to any change in
    /// the store.
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.with(Clone::clone)
    }

    /// Clones and returns the entire root value without tracking dependencies.
    pub fn get_untracked(&self) -> T
    where
        T: Clone,
    {
        self.with_untracked(Clone::clone)
    }

    /// Borrows the root value without cloning, subscribing to any change in
    /// the store.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.inner.track_subtree(&StorePath::root());
        let val = self.inner.value.borrow();
        f(&val)
    }

    /// Borrows the root value without cloning or tracking dependencies.
    pub fn with_untracked<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let val = self.inner.value.borrow();
        f(&val)
    }

    /// Replaces the entire root value if it differs per `PartialEq`, notifying
    /// all live observers in the store.
    pub fn set(&self, value: T)
    where
        T: PartialEq,
    {
        let changed = {
            let current = self.inner.value.borrow();
            *current != value
        };
        if changed {
            *self.inner.value.borrow_mut() = value;
            self.inner.notify_write(&StorePath::root());
        }
    }

    /// Replaces the entire root value unconditionally, notifying all live
    /// observers in the store.
    pub fn set_unchecked(&self, value: T) {
        *self.inner.value.borrow_mut() = value;
        self.inner.notify_write(&StorePath::root());
    }

    /// Updates the root value via `f`, notifying all observers if it changed
    /// per `PartialEq`.
    pub fn update(&self, f: impl FnOnce(&mut T))
    where
        T: Clone + PartialEq,
    {
        let mut val = self.inner.value.borrow_mut();
        let old = val.clone();
        f(&mut val);
        let changed = *val != old;
        drop(val);
        if changed {
            self.inner.notify_write(&StorePath::root());
        }
    }

    /// Mutates the root value in place without cloning, unconditionally
    /// notifying all observers in the store.
    pub fn update_unchecked(&self, f: impl FnOnce(&mut T)) {
        {
            let mut val = self.inner.value.borrow_mut();
            f(&mut val);
        }
        self.inner.notify_write(&StorePath::root());
    }

    /// Mutates the root value in place without cloning, notifying observers
    /// only when `f` returns `true`.
    pub fn mutate(&self, f: impl FnOnce(&mut T) -> bool) -> bool {
        let changed = {
            let mut val = self.inner.value.borrow_mut();
            f(&mut val)
        };
        if changed {
            self.inner.notify_write(&StorePath::root());
        }
        changed
    }

    /// Projects a typed [`StoreField`] lens onto a field of `T`.
    ///
    /// Typically called by the extension trait generated by `#[derive(Store)]`,
    /// or directly when projecting without the derive macro.
    pub fn field<V: 'static>(
        &self,
        segment: PathSegment,
        get_ref: fn(&T) -> &V,
        get_mut: fn(&mut T) -> &mut V,
    ) -> StoreField<T, V> {
        StoreField {
            store: self.clone(),
            path: StorePath::root().child(segment),
            get_ref: Rc::new(get_ref),
            get_mut: Rc::new(get_mut),
        }
    }

    /// Test-only introspection: `(subtree_trigger_count, len_trigger_count)`.
    #[cfg(all(test, feature = "macros"))]
    pub(super) fn trigger_counts(&self) -> (usize, usize) {
        let t = self.inner.triggers.borrow();
        (t.subtree.len(), t.len.len())
    }
}

impl<T> Clone for Store<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Store<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store")
            .field("value", &*self.inner.value.borrow())
            .finish()
    }
}

type RefProjector<Root, V> = Rc<dyn for<'a> Fn(&'a Root) -> &'a V>;
type MutProjector<Root, V> = Rc<dyn for<'a> Fn(&'a mut Root) -> &'a mut V>;
type OptRefProjector<Root, V> = Rc<dyn for<'a> Fn(&'a Root) -> Option<&'a V>>;
type OptMutProjector<Root, V> = Rc<dyn for<'a> Fn(&'a mut Root) -> Option<&'a mut V>>;

/// A typed, statically checked reactive lens to a field `V` inside a
/// [`Store<Root>`].
pub struct StoreField<Root, V> {
    store: Store<Root>,
    path: StorePath,
    get_ref: RefProjector<Root, V>,
    get_mut: MutProjector<Root, V>,
}

impl<Root, V> Clone for StoreField<Root, V> {
    fn clone(&self) -> Self {
        Self {
            store: self.store.clone(),
            path: self.path.clone(),
            get_ref: Rc::clone(&self.get_ref),
            get_mut: Rc::clone(&self.get_mut),
        }
    }
}

impl<Root: 'static, V: 'static> StoreField<Root, V> {
    /// Clones and returns this field's value, tracking reads on this path only.
    pub fn get(&self) -> V
    where
        V: Clone,
    {
        self.with(Clone::clone)
    }

    /// Clones and returns this field's value without tracking dependencies.
    pub fn get_untracked(&self) -> V
    where
        V: Clone,
    {
        self.with_untracked(Clone::clone)
    }

    /// Borrows this field's value without cloning, tracking reads on this path.
    pub fn with<R>(&self, f: impl FnOnce(&V) -> R) -> R {
        self.store.inner.track_subtree(&self.path);
        let root = self.store.inner.value.borrow();
        let field = (self.get_ref)(&root);
        f(field)
    }

    /// Borrows this field's value without cloning or tracking dependencies.
    pub fn with_untracked<R>(&self, f: impl FnOnce(&V) -> R) -> R {
        let root = self.store.inner.value.borrow();
        let field = (self.get_ref)(&root);
        f(field)
    }

    /// Replaces this field's value if it differs per `PartialEq`, notifying
    /// only observers of this path, its ancestors, and its descendants.
    pub fn set(&self, value: V)
    where
        V: PartialEq,
    {
        let changed = {
            let root = self.store.inner.value.borrow();
            *(self.get_ref)(&root) != value
        };
        if changed {
            {
                let mut root = self.store.inner.value.borrow_mut();
                *(self.get_mut)(&mut root) = value;
            }
            self.store.inner.notify_write(&self.path);
        }
    }

    /// Replaces this field's value unconditionally and notifies observers on
    /// this path.
    pub fn set_unchecked(&self, value: V) {
        {
            let mut root = self.store.inner.value.borrow_mut();
            *(self.get_mut)(&mut root) = value;
        }
        self.store.inner.notify_write(&self.path);
    }

    /// Updates this field via `f`, notifying observers if it changed per
    /// `PartialEq`.
    pub fn update(&self, f: impl FnOnce(&mut V))
    where
        V: Clone + PartialEq,
    {
        let changed = {
            let mut root = self.store.inner.value.borrow_mut();
            let slot = (self.get_mut)(&mut root);
            let old = slot.clone();
            f(slot);
            *slot != old
        };
        if changed {
            self.store.inner.notify_write(&self.path);
        }
    }

    /// Mutates this field in place without cloning, unconditionally notifying
    /// observers on this path.
    pub fn update_unchecked(&self, f: impl FnOnce(&mut V)) {
        {
            let mut root = self.store.inner.value.borrow_mut();
            let slot = (self.get_mut)(&mut root);
            f(slot);
        }
        self.store.inner.notify_write(&self.path);
    }

    /// Mutates this field in place without cloning, notifying observers only
    /// when `f` returns `true`.
    pub fn mutate(&self, f: impl FnOnce(&mut V) -> bool) -> bool {
        let changed = {
            let mut root = self.store.inner.value.borrow_mut();
            let slot = (self.get_mut)(&mut root);
            f(slot)
        };
        if changed {
            self.store.inner.notify_write(&self.path);
        }
        changed
    }

    /// Projects further into a nested field `U` of `V`.
    pub fn field<U: 'static>(
        &self,
        segment: PathSegment,
        child_ref: fn(&V) -> &U,
        child_mut: fn(&mut V) -> &mut U,
    ) -> StoreField<Root, U> {
        let parent_ref = Rc::clone(&self.get_ref);
        let parent_mut = Rc::clone(&self.get_mut);
        StoreField {
            store: self.store.clone(),
            path: self.path.child(segment),
            get_ref: Rc::new(move |root| child_ref(parent_ref(root))),
            get_mut: Rc::new(move |root| child_mut(parent_mut(root))),
        }
    }
}

impl<Root: 'static, E: 'static> StoreField<Root, Vec<E>> {
    /// Returns the collection's length, subscribing ONLY to structural length
    /// changes (`push`, `pop`, `remove`, `clear`, or full replacement) — not
    /// to leaf field edits inside elements.
    pub fn len(&self) -> usize {
        self.store.inner.track_len(&self.path);
        self.len_untracked()
    }

    /// Returns the collection's length without tracking dependencies.
    pub fn len_untracked(&self) -> usize {
        let root = self.store.inner.value.borrow();
        (self.get_ref)(&root).len()
    }

    /// Returns `true` if the collection is empty, tracking structural length
    /// changes only.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns a panic-free [`OptionField`] lens to element `index`.
    ///
    /// Reads and writes return `Option` / `bool` if `index` is out of bounds
    /// (for example after the row is removed).
    pub fn at(&self, index: usize) -> OptionField<Root, E> {
        let parent_ref = Rc::clone(&self.get_ref);
        let parent_mut = Rc::clone(&self.get_mut);
        OptionField {
            store: self.store.clone(),
            path: self.path.child(PathSegment::Index(index)),
            get_ref: Rc::new(move |root| parent_ref(root).get(index)),
            get_mut: Rc::new(move |root| parent_mut(root).get_mut(index)),
        }
    }

    /// Appends `item` to the end of the vector, notifying length observers and
    /// ancestors without waking observers of existing elements.
    pub fn push(&self, item: E) {
        let old_len = {
            let mut root = self.store.inner.value.borrow_mut();
            let vec = (self.get_mut)(&mut root);
            let old_len = vec.len();
            vec.push(item);
            old_len
        };
        self.store.inner.notify_vec_slot(&self.path, old_len);
    }

    /// Removes and returns the last element, notifying length observers and
    /// observers of the popped slot without waking earlier elements.
    pub fn pop(&self) -> Option<E> {
        let (removed, new_len) = {
            let mut root = self.store.inner.value.borrow_mut();
            let vec = (self.get_mut)(&mut root);
            let removed = vec.pop();
            (removed, vec.len())
        };
        if removed.is_some() {
            self.store.inner.notify_vec_slot(&self.path, new_len);
        }
        removed
    }

    /// Removes and returns the element at `index`, or `None` if `index` is out
    /// of bounds (never panics). Notifies length observers and elements at or
    /// after `index`, leaving earlier elements `0..index` untouched.
    pub fn remove(&self, index: usize) -> Option<E> {
        let removed = {
            let mut root = self.store.inner.value.borrow_mut();
            let vec = (self.get_mut)(&mut root);
            if index < vec.len() {
                Some(vec.remove(index))
            } else {
                None
            }
        };
        if removed.is_some() {
            self.store.inner.notify_vec_shift(&self.path, index);
        }
        removed
    }

    /// Removes and returns the element at `index` by swapping in the last
    /// element, or `None` if out of bounds (never panics). Notifies only
    /// length observers, `index`, and the moved final slot.
    pub fn swap_remove(&self, index: usize) -> Option<E> {
        let result = {
            let mut root = self.store.inner.value.borrow_mut();
            let vec = (self.get_mut)(&mut root);
            if index < vec.len() {
                let last = vec.len() - 1;
                Some((vec.swap_remove(index), last))
            } else {
                None
            }
        };
        if let Some((removed, last)) = result {
            self.store
                .inner
                .notify_vec_swap_remove(&self.path, index, last);
            Some(removed)
        } else {
            None
        }
    }

    /// Removes all elements from the vector (no-op if already empty).
    pub fn clear(&self) {
        let had_items = {
            let mut root = self.store.inner.value.borrow_mut();
            let vec = (self.get_mut)(&mut root);
            let had_items = !vec.is_empty();
            vec.clear();
            had_items
        };
        if had_items {
            self.store.inner.notify_write(&self.path);
        }
    }
}

impl<Root: 'static, E: 'static> StoreField<Root, Option<E>> {
    /// Projects a fallible [`OptionField`] lens into the `Some` payload.
    pub fn as_some(&self) -> OptionField<Root, E> {
        let parent_ref = Rc::clone(&self.get_ref);
        let parent_mut = Rc::clone(&self.get_mut);
        OptionField {
            store: self.store.clone(),
            path: self.path.child(PathSegment::Some),
            get_ref: Rc::new(move |root| parent_ref(root).as_ref()),
            get_mut: Rc::new(move |root| parent_mut(root).as_mut()),
        }
    }

    /// Returns `true` if the `Option` is `Some`, tracking this path.
    pub fn is_some(&self) -> bool {
        self.with(Option::is_some)
    }

    /// Returns `true` if the `Option` is `None`, tracking this path.
    pub fn is_none(&self) -> bool {
        self.with(Option::is_none)
    }
}

/// A panic-free reactive lens to an optional target `V` (such as a `Vec`
/// element or `Option` payload) inside a [`Store<Root>`].
pub struct OptionField<Root, V> {
    store: Store<Root>,
    path: StorePath,
    get_ref: OptRefProjector<Root, V>,
    get_mut: OptMutProjector<Root, V>,
}

impl<Root, V> Clone for OptionField<Root, V> {
    fn clone(&self) -> Self {
        Self {
            store: self.store.clone(),
            path: self.path.clone(),
            get_ref: Rc::clone(&self.get_ref),
            get_mut: Rc::clone(&self.get_mut),
        }
    }
}

impl<Root: 'static, V: 'static> OptionField<Root, V> {
    /// Clones and returns the target value if present, tracking this path.
    pub fn get(&self) -> Option<V>
    where
        V: Clone,
    {
        self.with(Clone::clone)
    }

    /// Clones and returns the target value if present without tracking.
    pub fn get_untracked(&self) -> Option<V>
    where
        V: Clone,
    {
        self.with_untracked(Clone::clone)
    }

    /// Borrows the target value without cloning if present, tracking this path.
    pub fn with<R>(&self, f: impl FnOnce(&V) -> R) -> Option<R> {
        self.store.inner.track_subtree(&self.path);
        let root = self.store.inner.value.borrow();
        (self.get_ref)(&root).map(f)
    }

    /// Borrows the target value without cloning or tracking if present.
    pub fn with_untracked<R>(&self, f: impl FnOnce(&V) -> R) -> Option<R> {
        let root = self.store.inner.value.borrow();
        (self.get_ref)(&root).map(f)
    }

    /// Replaces the target value if present and different per `PartialEq`.
    /// Returns `true` iff the target existed and changed.
    pub fn set(&self, value: V) -> bool
    where
        V: PartialEq,
    {
        let changed = {
            let root = self.store.inner.value.borrow();
            match (self.get_ref)(&root) {
                Some(current) => *current != value,
                None => false,
            }
        };
        if changed {
            let written = {
                let mut root = self.store.inner.value.borrow_mut();
                if let Some(slot) = (self.get_mut)(&mut root) {
                    *slot = value;
                    true
                } else {
                    false
                }
            };
            if written {
                self.store.inner.notify_write(&self.path);
                return true;
            }
        }
        false
    }

    /// Replaces the target value unconditionally if present. Returns `true`
    /// iff the target existed.
    pub fn set_unchecked(&self, value: V) -> bool {
        let written = {
            let mut root = self.store.inner.value.borrow_mut();
            if let Some(slot) = (self.get_mut)(&mut root) {
                *slot = value;
                true
            } else {
                false
            }
        };
        if written {
            self.store.inner.notify_write(&self.path);
        }
        written
    }

    /// Updates the target value via `f` if present, notifying observers if it
    /// changed per `PartialEq`. Returns `true` iff it existed and changed.
    pub fn update(&self, f: impl FnOnce(&mut V)) -> bool
    where
        V: Clone + PartialEq,
    {
        let changed = {
            let mut root = self.store.inner.value.borrow_mut();
            if let Some(slot) = (self.get_mut)(&mut root) {
                let old = slot.clone();
                f(slot);
                *slot != old
            } else {
                false
            }
        };
        if changed {
            self.store.inner.notify_write(&self.path);
        }
        changed
    }

    /// Mutates the target value in place if present, unconditionally notifying
    /// observers. Returns `true` iff the target existed.
    pub fn update_unchecked(&self, f: impl FnOnce(&mut V)) -> bool {
        let existed = {
            let mut root = self.store.inner.value.borrow_mut();
            if let Some(slot) = (self.get_mut)(&mut root) {
                f(slot);
                true
            } else {
                false
            }
        };
        if existed {
            self.store.inner.notify_write(&self.path);
        }
        existed
    }

    /// Mutates the target value in place if present, notifying observers only
    /// when `f` returns `true`. Returns `false` if the target is absent.
    pub fn mutate(&self, f: impl FnOnce(&mut V) -> bool) -> bool {
        let changed = {
            let mut root = self.store.inner.value.borrow_mut();
            if let Some(slot) = (self.get_mut)(&mut root) {
                f(slot)
            } else {
                false
            }
        };
        if changed {
            self.store.inner.notify_write(&self.path);
        }
        changed
    }

    /// Projects further into a nested field `U` of `V`, preserving fallibility.
    pub fn field<U: 'static>(
        &self,
        segment: PathSegment,
        child_ref: fn(&V) -> &U,
        child_mut: fn(&mut V) -> &mut U,
    ) -> OptionField<Root, U> {
        let parent_ref = Rc::clone(&self.get_ref);
        let parent_mut = Rc::clone(&self.get_mut);
        OptionField {
            store: self.store.clone(),
            path: self.path.child(segment),
            get_ref: Rc::new(move |root| parent_ref(root).map(child_ref)),
            get_mut: Rc::new(move |root| parent_mut(root).map(child_mut)),
        }
    }
}

impl<Root: 'static, E: 'static> OptionField<Root, Vec<E>> {
    /// Returns the nested vector's length if present, tracking structural
    /// length changes only.
    pub fn len(&self) -> Option<usize> {
        self.store.inner.track_len(&self.path);
        let root = self.store.inner.value.borrow();
        (self.get_ref)(&root).map(Vec::len)
    }

    /// Returns `Some(true)` if the nested vector is present and empty,
    /// tracking structural length changes only.
    pub fn is_empty(&self) -> Option<bool> {
        self.len().map(|n| n == 0)
    }

    /// Projects a fallible lens to element `index` of this nested vector.
    pub fn at(&self, index: usize) -> OptionField<Root, E> {
        let parent_ref = Rc::clone(&self.get_ref);
        let parent_mut = Rc::clone(&self.get_mut);
        OptionField {
            store: self.store.clone(),
            path: self.path.child(PathSegment::Index(index)),
            get_ref: Rc::new(move |root| parent_ref(root).and_then(|v| v.get(index))),
            get_mut: Rc::new(move |root| parent_mut(root).and_then(|v| v.get_mut(index))),
        }
    }

    /// Appends `item` if the nested vector is present. Returns `true` iff it
    /// existed.
    pub fn push(&self, item: E) -> bool {
        let pushed = {
            let mut root = self.store.inner.value.borrow_mut();
            if let Some(vec) = (self.get_mut)(&mut root) {
                let old_len = vec.len();
                vec.push(item);
                Some(old_len)
            } else {
                None
            }
        };
        if let Some(old_len) = pushed {
            self.store.inner.notify_vec_slot(&self.path, old_len);
            true
        } else {
            false
        }
    }

    /// Pops the last element if the nested vector is present and non-empty.
    pub fn pop(&self) -> Option<E> {
        let popped = {
            let mut root = self.store.inner.value.borrow_mut();
            (self.get_mut)(&mut root).and_then(|vec| vec.pop().map(|item| (item, vec.len())))
        };
        if let Some((item, new_len)) = popped {
            self.store.inner.notify_vec_slot(&self.path, new_len);
            Some(item)
        } else {
            None
        }
    }

    /// Removes the element at `index` if present and in bounds (never panics).
    pub fn remove(&self, index: usize) -> Option<E> {
        let removed = {
            let mut root = self.store.inner.value.borrow_mut();
            (self.get_mut)(&mut root).and_then(|vec| {
                if index < vec.len() {
                    Some(vec.remove(index))
                } else {
                    None
                }
            })
        };
        if removed.is_some() {
            self.store.inner.notify_vec_shift(&self.path, index);
        }
        removed
    }
}

impl<Root: 'static, E: 'static> OptionField<Root, Option<E>> {
    /// Projects into a nested `Option`'s `Some` payload.
    pub fn as_some(&self) -> OptionField<Root, E> {
        let parent_ref = Rc::clone(&self.get_ref);
        let parent_mut = Rc::clone(&self.get_mut);
        OptionField {
            store: self.store.clone(),
            path: self.path.child(PathSegment::Some),
            get_ref: Rc::new(move |root| parent_ref(root).and_then(Option::as_ref)),
            get_mut: Rc::new(move |root| parent_mut(root).and_then(Option::as_mut)),
        }
    }
}
