//! Pooled per-frame GPU buffer staging via [`wgpu::util::StagingBelt`].
//!
//! `wgpu::Queue::write_buffer` allocates a fresh transient staging buffer on
//! every call. Under continuous 60–120 Hz animation that causes hundreds of
//! `MTLBuffer` / `IOGPUResourceCreate` allocations per second, expanding Apple
//! Metal's AGX/IOGPU driver pools by 150–200+ MiB.
//!
//! [`StagingUploader`] packs all per-frame uniform, style, and instance writes
//! up to [`STAGING_BELT_CHUNK_SIZE`] into a small set of reused `MAP_WRITE |
//! COPY_SRC` chunks, encodes `copy_buffer_to_buffer` onto the frame's
//! `CommandEncoder`, and schedules automatic re-mapping on submission via
//! [`wgpu::util::StagingBelt::finish_and_recall_on_submit`].

use std::num::NonZeroU64;

/// Size in bytes of each reused mapped chunk held by [`StagingUploader`].
///
/// 256 KiB holds ~3,700 `CompactInstance` rows or ~2,000 `InstanceStyle` rows
/// plus every per-frame uniform update in one pooled chunk (~512–768 KiB total
/// with 2–3 frames in flight). Writes larger than this bypass the belt so a
/// one-off bulk upload never pins a multi-megabyte chunk in the free list.
pub(crate) const STAGING_BELT_CHUNK_SIZE: u64 = 256 * 1024;

/// Pooled staging uploader owned by `CompositorResources`.
pub(crate) struct StagingUploader {
    belt: wgpu::util::StagingBelt,
    has_writes: bool,
}

impl StagingUploader {
    /// Creates a staging uploader backed by `device` with chunks of
    /// [`STAGING_BELT_CHUNK_SIZE`] bytes.
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        Self {
            belt: wgpu::util::StagingBelt::new(device.clone(), STAGING_BELT_CHUNK_SIZE),
            has_writes: false,
        }
    }

    /// Returns whether a write of `len` bytes at `offset` should use the pooled
    /// belt rather than falling back to `queue.write_buffer`.
    #[inline]
    pub(crate) fn should_stage(offset: u64, len: usize) -> bool {
        let len_u64 = len as u64;
        len > 0
            && len_u64 <= STAGING_BELT_CHUNK_SIZE
            && offset.is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
            && len_u64.is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
    }

    /// Writes `data` into `target` at `offset`, staging through the pooled belt
    /// when `offset` and `data.len()` are aligned and fit within
    /// [`STAGING_BELT_CHUNK_SIZE`], or falling back to `queue.write_buffer`
    /// for oversized bulk uploads.
    pub(crate) fn write(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        target: &wgpu::Buffer,
        offset: u64,
        data: &[u8],
    ) {
        if data.is_empty() {
            return;
        }
        if Self::should_stage(offset, data.len())
            && let Some(size) = NonZeroU64::new(data.len() as u64)
        {
            let mut view = self.belt.write_buffer(encoder, target, offset, size);
            view.copy_from_slice(data);
            self.has_writes = true;
            return;
        }
        queue.write_buffer(target, offset, data);
    }

    /// Unmaps every chunk written since the last finish and schedules automatic
    /// recall once `encoder` is submitted.
    pub(crate) fn finish(&mut self, encoder: &wgpu::CommandEncoder) {
        if self.has_writes {
            self.belt.finish_and_recall_on_submit(encoder);
            self.has_writes = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_threshold_accepts_aligned_writes_up_to_chunk_size() {
        assert!(!StagingUploader::should_stage(0, 0));
        assert!(StagingUploader::should_stage(0, 4));
        assert!(StagingUploader::should_stage(
            64,
            STAGING_BELT_CHUNK_SIZE as usize
        ));
        assert!(!StagingUploader::should_stage(
            0,
            STAGING_BELT_CHUNK_SIZE as usize + 4
        ));
        assert!(!StagingUploader::should_stage(2, 4));
        assert!(!StagingUploader::should_stage(0, 6));
    }
}
