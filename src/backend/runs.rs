//! Runs of rows in a GPU table that other tables' rows point into: a
//! material's box-shadows, a gradient's stops.
//!
//! The rows that own runs live and die in a
//! [`TableRows`](super::table_rows::TableRows), and their runs follow them.
//! Each distinct run is laid out once however many owners share it, and the
//! table is laid out again from the live owners whenever a run no layout
//! placed arrives, which drops the runs of owners freed since. A layout moves
//! runs, so after one every owner's GPU row, which holds its run's offset, is
//! uploaded again.

use std::marker::PhantomData;

use bytemuck::Pod;

use super::allocate::{self, OverDeviceLimit};

/// A GPU table of runs, and which of them live owners use.
pub(crate) struct Runs<T> {
    gpu: wgpu::Buffer,
    label: &'static str,
    /// Rows the GPU table holds.
    capacity: usize,
    /// The most rows the device binds.
    max_rows: usize,
    /// How many live owners use each run, by its key, and its length.
    users: crate::hash::FastHashMap<u64, (usize, usize)>,
    /// The rows of every run a live owner uses: what a layout holds.
    total: usize,
    /// Where the last layout put each run.
    offsets: crate::hash::FastHashMap<u64, u32>,
    /// A live run has no place in the last layout.
    stale: bool,
    _rows: PhantomData<T>,
}

impl<T: Pod> Runs<T> {
    /// An empty table of `initial` rows, which grows to what one storage
    /// binding on `device` holds.
    pub(crate) fn new(
        device: &wgpu::Device,
        label: &'static str,
        initial: usize,
    ) -> Result<Self, OverDeviceLimit> {
        let max_rows = allocate::table_rows::<T>(device);
        let capacity = initial.clamp(1, max_rows);
        Ok(Self {
            gpu: allocate::table_buffer::<T>(device, label, capacity)?,
            label,
            capacity,
            max_rows,
            users: crate::hash::FastHashMap::default(),
            total: 0,
            offsets: crate::hash::FastHashMap::default(),
            stale: false,
            _rows: PhantomData,
        })
    }

    /// The key a run is laid out under, its bytes hashed: identical runs
    /// share it, and one place in the table.
    pub(crate) fn key(run: &[T]) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = crate::hash::FastHasher::default();
        bytemuck::cast_slice::<T, u8>(run).hash(&mut hasher);
        hasher.finish()
    }

    /// Whether the run `key` names, `len` rows long, fits beside the runs
    /// live owners use: it is one of them, or the table binds them all.
    pub(crate) fn has_room(&self, key: u64, len: usize) -> bool {
        self.users.contains_key(&key) || self.total + len <= self.max_rows
    }

    /// Counts a new owner's use of the run `key` names, `len` rows long. A
    /// run no live owner used before, and no layout placed, needs the table
    /// laid out again.
    pub(crate) fn add_user(&mut self, key: u64, len: usize) {
        let (users, _) = self.users.entry(key).or_insert((0, len));
        if *users == 0 {
            self.total += len;
            self.stale |= !self.offsets.contains_key(&key);
        }
        *users += 1;
    }

    /// Ends a freed or replaced owner's use of the run `key` names.
    pub(crate) fn remove_user(&mut self, key: u64) {
        if let Some((users, len)) = self.users.get_mut(&key) {
            *users = users.saturating_sub(1);
            if *users == 0 {
                self.total = self.total.saturating_sub(*len);
                self.users.remove(&key);
            }
        }
    }

    /// Whether a live run has no place in the last layout: the next upload
    /// must lay the table out again, and upload every owner after it.
    pub(crate) fn is_stale(&self) -> bool {
        self.stale
    }

    /// Where the last layout put the run `key` names.
    pub(crate) fn offset(&self, key: u64) -> u32 {
        self.offsets.get(&key).copied().unwrap_or(0)
    }

    /// Lays out `runs`, the live owners' runs with their keys, each once in
    /// the order given, and uploads them. Returns whether the GPU table was
    /// reallocated, after which bind groups that hold it must be rebuilt.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`] only for runs longer than the device binds, which
    /// [`has_room`](Self::has_room) keeps out.
    pub(crate) fn lay_out<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        runs: impl IntoIterator<Item = (u64, &'a [T])>,
    ) -> Result<bool, OverDeviceLimit>
    where
        T: 'a,
    {
        let mut table = Vec::with_capacity(self.total);
        self.offsets.clear();
        for (key, run) in runs {
            self.offsets.entry(key).or_insert_with(|| {
                let offset = table.len() as u32;
                table.extend_from_slice(run);
                offset
            });
        }
        let reallocated = table.len() > self.capacity;
        if reallocated {
            let capacity = (self.capacity.max(table.len()) * 2).min(self.max_rows);
            self.gpu = allocate::table_buffer::<T>(device, self.label, capacity)?;
            self.capacity = capacity;
        }
        if !table.is_empty() {
            queue.write_buffer(&self.gpu, 0, bytemuck::cast_slice(&table));
        }
        self.stale = false;
        Ok(reallocated)
    }

    /// The GPU table, for binding beside its owners' table.
    pub(crate) fn gpu_buffer(&self) -> &wgpu::Buffer {
        &self.gpu
    }

    /// The rows of every run live owners use.
    #[cfg(test)]
    pub(crate) fn total(&self) -> usize {
        self.total
    }

    /// Runs the last layout placed.
    #[cfg(test)]
    pub(crate) fn laid_out(&self) -> usize {
        self.offsets.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(max_buffer_size: Option<u64>) -> (crate::HeadlessContext, Runs<u32>) {
        let mut config = crate::HeadlessConfig::new(16, 16).software();
        if let Some(bytes) = max_buffer_size {
            config = config.max_buffer_size(bytes);
        }
        let ctx = pollster::block_on(crate::HeadlessContext::new(config))
            .expect("software GPU for run tests");
        let runs = Runs::new(ctx.device(), "test runs", 4).expect("a table");
        (ctx, runs)
    }

    /// Owners sharing a run count it once; a run no owner uses leaves the
    /// next layout, and only a run no layout placed asks for one.
    #[test]
    fn runs_are_counted_once_and_laid_out_from_their_live_owners() {
        let (ctx, mut runs) = runs(None);
        let (a, b): (&[u32], &[u32]) = (&[1, 2, 3], &[4]);
        let (ka, kb) = (Runs::key(a), Runs::key(b));
        runs.add_user(ka, 3);
        runs.add_user(ka, 3);
        runs.add_user(kb, 1);
        assert_eq!(runs.total(), 4);
        assert!(runs.is_stale());
        let grew = runs
            .lay_out(ctx.device(), ctx.queue(), [(ka, a), (ka, a), (kb, b)])
            .expect("layout");
        assert!(!grew, "four rows fit the first table");
        assert_eq!(
            (runs.offset(ka), runs.offset(kb), runs.laid_out()),
            (0, 3, 2)
        );

        runs.remove_user(ka);
        runs.remove_user(ka);
        assert_eq!(runs.total(), 1);
        runs.add_user(ka, 3);
        assert!(!runs.is_stale(), "the last layout still holds it");
        runs.remove_user(ka);

        let c: &[u32] = &[5, 6];
        runs.add_user(Runs::key(c), 2);
        assert!(runs.is_stale());
        runs.lay_out(ctx.device(), ctx.queue(), [(kb, b), (Runs::key(c), c)])
            .expect("layout");
        assert_eq!(
            (runs.offset(kb), runs.offset(Runs::key(c)), runs.laid_out()),
            (0, 1, 2)
        );
    }

    /// On 64 KiB buffers the table binds 16384 rows: a run past them has no
    /// room unless it is already live.
    #[test]
    fn a_run_past_what_the_device_binds_has_no_room() {
        let (_ctx, mut runs) = runs(Some(64 * 1024));
        let (long, short) = (vec![7u32; 10_000], vec![8u32; 7_000]);
        assert!(runs.has_room(Runs::key(&long), long.len()));
        runs.add_user(Runs::key(&long), long.len());
        assert!(!runs.has_room(Runs::key(&short), short.len()));
        assert!(runs.has_room(Runs::key(&long), long.len()), "a live run");
    }
}
