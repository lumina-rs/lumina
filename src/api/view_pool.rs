//! Arena-based view recycling for virtualized widgets.
//!
//! When virtualized widgets (lists, tables, tree views) rebuild each frame,
//! they create fresh [`View`] objects for every visible item. A `ViewPool`
//! eliminates this allocation churn by recycling [`View`] shells: when an
//! item scrolls off-screen, its View is [`reset`](View::reset) and returned
//! to the pool. When a new item scrolls in, a recycled View is acquired
//! instead of allocating from scratch.
//!
//! The primary savings come from retaining the `children: Vec<View>` capacity
//! and avoiding allocator overhead for the View struct itself.
//!
//! # Example
//!
//! ```ignore
//! use lumina::{View, ViewPool};
//!
//! let mut pool = ViewPool::new(64);
//!
//! // In a virtualized widget's build() method:
//! let mut view = pool.acquire();
//! view.key("item-42")
//!     .style(item_style)
//!     .child(render_item(&data));
//!
//! // When item scrolls off-screen:
//! pool.release(view);
//! ```

use std::cell::RefCell;
use std::rc::Rc;

use super::view::View;

/// Tracks pool utilization for performance tuning.
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewPoolMetrics {
    /// Number of views acquired from the pool (reused).
    pub acquires_recycled: u64,
    /// Number of views acquired that required fresh allocation.
    pub acquires_fresh: u64,
    /// Number of views returned to the pool.
    pub releases: u64,
    /// Number of views dropped because the pool was at capacity.
    pub drops: u64,
}

impl ViewPoolMetrics {
    /// Returns the recycling hit rate as a fraction (0.0–1.0).
    ///
    /// A rate of 1.0 means all acquires reused pooled views (zero allocation).
    /// Returns 0.0 if no acquires have occurred.
    pub fn hit_rate(&self) -> f64 {
        let total = self.acquires_recycled + self.acquires_fresh;
        if total == 0 {
            0.0
        } else {
            self.acquires_recycled as f64 / total as f64
        }
    }
}

/// Arena-based pool for recycling [`View`] allocations.
///
/// Each virtualized widget (list, table, tree view) should own its own pool.
/// The pool stores reset View shells with their backing heap capacity intact,
/// so that subsequent builder calls avoid the allocator.
///
/// # Capacity
///
/// The `max_capacity` bounds the pool to prevent unbounded memory growth.
/// Set it to roughly 2× the maximum number of simultaneously visible items —
/// this accommodates the overlap during fast scrolling where both the old
/// and new visible sets exist briefly.
pub struct ViewPool {
    pool: Vec<View>,
    max_capacity: usize,
    metrics: ViewPoolMetrics,
}

impl ViewPool {
    /// Creates a new pool with the given maximum capacity.
    ///
    /// The pool starts empty; views are added via [`release`](Self::release)
    /// as items scroll off-screen.
    pub fn new(max_capacity: usize) -> Self {
        Self {
            pool: Vec::with_capacity(max_capacity.min(64)),
            max_capacity,
            metrics: ViewPoolMetrics::default(),
        }
    }

    /// Acquires a view from the pool, or creates a fresh one if empty.
    ///
    /// Recycled views have been [`reset`](View::reset) and are equivalent
    /// to `View::new()` for all observable behavior, but their `children`
    /// Vec retains its previous capacity.
    pub fn acquire(&mut self) -> View {
        if let Some(view) = self.pool.pop() {
            self.metrics.acquires_recycled += 1;
            view
        } else {
            self.metrics.acquires_fresh += 1;
            View::new()
        }
    }

    /// Returns a view to the pool for future reuse.
    ///
    /// The view is [`reset`](View::reset) before being stored. If the pool
    /// is at capacity, the view is dropped instead.
    pub fn release(&mut self, mut view: View) {
        if self.pool.len() < self.max_capacity {
            view.reset();
            self.pool.push(view);
            self.metrics.releases += 1;
        } else {
            self.metrics.drops += 1;
        }
    }

    /// Releases multiple views back to the pool.
    ///
    /// Convenience method for returning a batch of views (e.g., all items
    /// from the previous frame's visible set).
    pub fn release_all(&mut self, views: impl IntoIterator<Item = View>) {
        for view in views {
            self.release(view);
        }
    }

    /// Returns the number of views currently available in the pool.
    #[inline]
    pub fn available(&self) -> usize {
        self.pool.len()
    }

    /// Returns the maximum capacity of the pool.
    #[inline]
    pub fn max_capacity(&self) -> usize {
        self.max_capacity
    }

    /// Returns pool utilization metrics.
    #[inline]
    pub fn metrics(&self) -> &ViewPoolMetrics {
        &self.metrics
    }

    /// Resets the metrics counters to zero.
    pub fn reset_metrics(&mut self) {
        self.metrics = ViewPoolMetrics::default();
    }
}

impl std::fmt::Debug for ViewPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewPool")
            .field("available", &self.pool.len())
            .field("max_capacity", &self.max_capacity)
            .field("metrics", &self.metrics)
            .finish()
    }
}

/// Shared view pool for use across frame rebuilds.
///
/// Since [`ViewPool`] contains non-Clone [`View`] objects, it can't be stored
/// in a [`Signal`](crate::Signal). `SharedViewPool` wraps the pool in
/// `Rc<RefCell<>>` so it can be cloned into closures and widget builders
/// that are recreated each frame.
///
/// # Example
///
/// ```ignore
/// use lumina::SharedViewPool;
///
/// // Create once, outside the build loop:
/// let pool = SharedViewPool::new(64);
///
/// // In a reactive effect or build function:
/// let pool = pool.clone(); // cheap Rc clone
/// let items: Vec<View> = visible.map(|i| {
///     let mut view = pool.acquire();
///     // configure view...
///     view
/// }).collect();
///
/// // Return off-screen views:
/// pool.release(old_view);
/// ```
#[derive(Clone)]
pub struct SharedViewPool {
    inner: Rc<RefCell<ViewPool>>,
}

impl SharedViewPool {
    /// Creates a new shared pool with the given maximum capacity.
    pub fn new(max_capacity: usize) -> Self {
        Self {
            inner: Rc::new(RefCell::new(ViewPool::new(max_capacity))),
        }
    }

    /// Acquires a view from the pool, or creates a fresh one if empty.
    pub fn acquire(&self) -> View {
        self.inner.borrow_mut().acquire()
    }

    /// Returns a view to the pool for future reuse.
    pub fn release(&self, view: View) {
        self.inner.borrow_mut().release(view);
    }

    /// Releases multiple views back to the pool.
    pub fn release_all(&self, views: impl IntoIterator<Item = View>) {
        let mut pool = self.inner.borrow_mut();
        for view in views {
            pool.release(view);
        }
    }

    /// Returns the number of views currently available in the pool.
    pub fn available(&self) -> usize {
        self.inner.borrow().available()
    }

    /// Returns a snapshot of pool utilization metrics.
    pub fn metrics(&self) -> ViewPoolMetrics {
        *self.inner.borrow().metrics()
    }

    /// Resets the metrics counters to zero.
    pub fn reset_metrics(&self) {
        self.inner.borrow_mut().reset_metrics();
    }
}

impl std::fmt::Debug for SharedViewPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Ok(pool) = self.inner.try_borrow() {
            write!(f, "SharedViewPool({:?})", *pool)
        } else {
            write!(f, "SharedViewPool(<borrowed>)")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::view::View;
    use crate::api::{Color, Style};

    #[test]
    fn acquire_from_empty_pool_creates_fresh_view() {
        let mut pool = ViewPool::new(10);
        let view = pool.acquire();
        assert!(view.key.is_none());
        assert!(view.children.is_empty());
        assert_eq!(pool.metrics().acquires_fresh, 1);
        assert_eq!(pool.metrics().acquires_recycled, 0);
    }

    #[test]
    fn release_and_acquire_recycles_view() {
        let mut pool = ViewPool::new(10);

        // Create a view with some children to build up Vec capacity
        let mut view = View::new();
        view = view
            .key("test")
            .child(View::new())
            .child(View::new())
            .child(View::new());
        assert_eq!(view.children.len(), 3);

        // Release it
        pool.release(view);
        assert_eq!(pool.available(), 1);

        // Acquire — should get the recycled view
        let recycled = pool.acquire();
        assert!(recycled.key.is_none()); // reset cleared the key
        assert!(recycled.children.is_empty()); // reset cleared children
        assert!(recycled.children.capacity() >= 3); // but capacity is retained!
        assert_eq!(pool.metrics().acquires_recycled, 1);
    }

    #[test]
    fn capacity_bound_prevents_unbounded_growth() {
        let mut pool = ViewPool::new(2);

        pool.release(View::new());
        pool.release(View::new());
        pool.release(View::new()); // exceeds capacity — dropped

        assert_eq!(pool.available(), 2);
        assert_eq!(pool.metrics().releases, 2);
        assert_eq!(pool.metrics().drops, 1);
    }

    #[test]
    fn release_all_returns_batch() {
        let mut pool = ViewPool::new(10);
        let views = vec![View::new(), View::new(), View::new()];
        pool.release_all(views);
        assert_eq!(pool.available(), 3);
        assert_eq!(pool.metrics().releases, 3);
    }

    #[test]
    fn reset_view_is_equivalent_to_fresh() {
        let fresh = View::new();

        let mut recycled = View::new();
        recycled = recycled
            .key("item-42")
            .style(Style::new().background(Color::RED).width(100.0))
            .child(View::new().key("child-1"))
            .child(View::new().key("child-2"))
            .tab_index(3)
            .focusable(true)
            .on_click(|| {});
        recycled.collection_tag = true;

        recycled.reset();

        // All observable fields match a fresh view
        assert!(recycled.key.is_none());
        assert_eq!(recycled.style.background, fresh.style.background);
        assert!(recycled.children.is_empty());
        assert!(recycled.text_content.is_none());
        assert!(recycled.handlers.is_none());
        assert!(recycled.interactive.is_none());
        assert_eq!(recycled.tab_index, None);
        assert_eq!(recycled.focus_group, None);
        assert_eq!(recycled.focusable, None);
        assert!(recycled.user_data.is_none());
        assert!(recycled.drag.is_none());
        assert!(recycled.animation.is_none());
        assert!(recycled.foreign_texture_id.is_none());
        assert!(!recycled.collection_tag);
        assert!(!recycled.is_interactive());
    }

    #[test]
    fn recycled_view_can_be_reconfigured() {
        let mut pool = ViewPool::new(10);

        // Build a view, release it
        let view = View::new()
            .key("old-key")
            .style(Style::new().background(Color::RED))
            .child(View::new());
        pool.release(view);

        // Acquire and reconfigure
        let recycled = pool
            .acquire()
            .key("new-key")
            .style(Style::new().background(Color::BLUE))
            .on_click(|| {});

        assert_eq!(recycled.key.as_deref(), Some("new-key"));
        assert_eq!(recycled.style.background, Color::BLUE);
        assert!(recycled.is_interactive());
    }

    #[test]
    fn hit_rate_reports_correctly() {
        let mut pool = ViewPool::new(10);

        // First acquire is fresh
        let v1 = pool.acquire();
        assert_eq!(pool.metrics().hit_rate(), 0.0);

        // Release and re-acquire
        pool.release(v1);
        let _v2 = pool.acquire();
        assert_eq!(pool.metrics().hit_rate(), 0.5); // 1 recycled, 1 fresh

        // Another fresh
        let _v3 = pool.acquire();
        assert!((pool.metrics().hit_rate() - 1.0 / 3.0).abs() < f64::EPSILON);
    }

    #[test]
    fn reset_metrics_clears_counters() {
        let mut pool = ViewPool::new(10);
        let _ = pool.acquire();
        pool.reset_metrics();
        assert_eq!(pool.metrics().acquires_fresh, 0);
        assert_eq!(pool.metrics().acquires_recycled, 0);
    }

    #[test]
    fn shared_pool_acquire_and_release() {
        let pool = SharedViewPool::new(10);

        // Acquire fresh
        let view = pool.acquire();
        assert_eq!(pool.metrics().acquires_fresh, 1);

        // Release and re-acquire
        pool.release(view);
        assert_eq!(pool.available(), 1);

        let _recycled = pool.acquire();
        assert_eq!(pool.metrics().acquires_recycled, 1);
    }

    #[test]
    fn shared_pool_clone_shares_state() {
        let pool1 = SharedViewPool::new(10);
        let pool2 = pool1.clone();

        // Release via pool1
        pool1.release(View::new());

        // Acquire via pool2 — same underlying pool
        let _v = pool2.acquire();
        assert_eq!(pool2.metrics().acquires_recycled, 1);
        assert_eq!(pool1.available(), 0);
    }

    #[test]
    fn shared_pool_release_all() {
        let pool = SharedViewPool::new(10);
        let views = vec![View::new(), View::new(), View::new()];
        pool.release_all(views);
        assert_eq!(pool.available(), 3);
    }
}
