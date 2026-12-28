//! The appearance a run of glyphs shares, stored once.
//!
//! Every glyph of a text is drawn in the text's colours, with its outline
//! and its shadow, over its paper. The outlined and distance-field glyph
//! instances carry none of that: each names a row of this table, and the
//! glyph shaders read the row.
//!
//! ```text
//! a text ──► GlyphStyle (80 bytes, storage buffer, one row per appearance)
//!        └─► a glyph instance per glyph and paint layer, naming the row
//! ```
//!
//! Rows are interned, so texts that look alike share one. The table is
//! cleared at the start of a frame and only grows within it: a draw recorded
//! earlier in the frame reads rows that later texts leave as they were.

use bytemuck::{Pod, Zeroable};

/// The appearance of one run of glyphs: what its outlined or distance-field
/// instances share. `styled_text.wgsl` and `sdf_text.wgsl` declare the same
/// struct.
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub struct GlyphStyle {
    /// Fill colour [r, g, b, a], linear.
    pub fill: [f32; 4],
    /// Outline colour [r, g, b, a], linear.
    pub outline_color: [f32; 4],
    /// Shadow colour [r, g, b, a], linear.
    pub shadow_color: [f32; 4],
    /// The paper under the glyphs [r, g, b, strength], as
    /// [`TextInstance::paper`](super::buffers::TextInstance::paper) holds it.
    pub paper: [f32; 4],
    /// Shadow offset [x, y]: pixels for raster glyphs, atlas texels for
    /// distance-field ones.
    pub shadow_offset: [f32; 2],
    /// Shadow blur radius in pixels; 0 is a hard shadow.
    pub shadow_blur: f32,
    /// Outline width in pixels; 0 is no outline.
    pub outline_width: f32,
    /// How far the shader moves the edges of a distance-field glyph outward,
    /// in pixels (see [`GlyphDilation`](crate::text::GlyphDilation)). 0 for
    /// raster glyphs, which are dilated when they are rasterized.
    pub dilation: f32,
    /// Fills the row out to the 16 bytes its colours align it to.
    pub _pad_dilation: [f32; 3],
}

#[cfg_attr(not(feature = "text"), allow(dead_code))]
impl GlyphStyle {
    /// A fill in `color` over `paper` with no outline and no shadow.
    pub const fn plain(color: [f32; 4], paper: [f32; 4]) -> Self {
        Self {
            fill: color,
            outline_color: [0.0; 4],
            shadow_color: [0.0; 4],
            paper,
            shadow_offset: [0.0; 2],
            shadow_blur: 0.0,
            outline_width: 0.0,
            dilation: 0.0,
            _pad_dilation: [0.0; 3],
        }
    }

    fn dedup_hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = crate::hash::FastHasher::default();
        bytemuck::bytes_of(self).hash(&mut hasher);
        hasher.finish()
    }
}

/// The table of [`GlyphStyle`] rows a frame's outlined and distance-field
/// glyphs read.
///
/// [`begin_frame`](Self::begin_frame) empties it; [`intern`](Self::intern)
/// gives a text's appearance its row as the text's glyphs are built;
/// [`sync`](Self::sync) uploads what is new before a draw is recorded.
///
/// # Limit
///
/// The table holds as many rows as the device binds, 1.3 million in the
/// 128 MiB lumina asks for. A text whose appearance is past them draws with
/// row 0's and is counted for the frame's fidelity report.
#[cfg_attr(not(feature = "text"), allow(dead_code))]
pub struct GlyphStyleBuffer {
    rows: Vec<GlyphStyle>,
    /// Mirror of rows currently resident in `gpu_buffer` so unchanged frames
    /// skip GPU uploads after `begin_frame()`.
    uploaded_rows: Vec<GlyphStyle>,
    dedup: crate::hash::FastHashMap<u64, u32>,
    gpu_buffer: wgpu::Buffer,
    capacity: usize,
    /// The most rows the device binds.
    max_rows: usize,
    /// Texts given no row of their own since the last
    /// [`take_dropped`](Self::take_dropped).
    dropped: usize,
}

#[cfg_attr(not(feature = "text"), allow(dead_code))]
impl GlyphStyleBuffer {
    /// The rows the table starts with room for.
    const INITIAL_CAPACITY: usize = 64;

    /// Creates an empty table.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`](super::OverDeviceLimit) only for a table the
    /// device cannot bind; its rows are cut to what it binds first.
    pub fn new(device: &wgpu::Device) -> Result<Self, super::OverDeviceLimit> {
        let max_rows = super::allocate::table_rows::<GlyphStyle>(device);
        let capacity = Self::INITIAL_CAPACITY.min(max_rows);
        Ok(Self {
            rows: Vec::with_capacity(capacity),
            uploaded_rows: Vec::with_capacity(capacity),
            dedup: crate::hash::FastHashMap::with_capacity_and_hasher(capacity, Default::default()),
            gpu_buffer: Self::create_table(device, capacity)?,
            capacity,
            max_rows,
            dropped: 0,
        })
    }

    fn create_table(
        device: &wgpu::Device,
        rows: usize,
    ) -> Result<wgpu::Buffer, super::OverDeviceLimit> {
        super::allocate::table_buffer::<GlyphStyle>(device, "Glyph Style Storage Buffer", rows)
    }

    /// Empties the table for a new frame.
    pub fn begin_frame(&mut self) {
        self.rows.clear();
        self.dedup.clear();
    }

    /// The row holding `style`, added if no row holds it yet.
    ///
    /// A table as long as the device binds takes no more: the text then
    /// shares row 0, which is some text's appearance and not its own, and is
    /// counted for [`take_dropped`](Self::take_dropped).
    pub fn intern(&mut self, style: GlyphStyle) -> u32 {
        let hash = style.dedup_hash();
        if let Some(&row) = self.dedup.get(&hash)
            && self.rows.get(row as usize) == Some(&style)
        {
            return row;
        }
        if self.rows.len() >= self.max_rows {
            self.dropped += 1;
            return 0;
        }
        let row = self.rows.len() as u32;
        self.rows.push(style);
        self.dedup.insert(hash, row);
        row
    }

    /// The texts [`intern`](Self::intern) gave no row of their own since the
    /// last call.
    pub fn take_dropped(&mut self) -> usize {
        std::mem::take(&mut self.dropped)
    }

    /// Uploads the rows added since the last call, growing the buffer first
    /// if they do not fit. Returns whether the buffer was replaced, in which
    /// case a bind group made over the old one reads the old one.
    ///
    /// Rows are only ever appended within a frame, so each upload writes
    /// bytes no earlier upload of the frame wrote: a draw recorded before it
    /// still reads what it was recorded against.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`](super::OverDeviceLimit) if the grown table is
    /// refused, which the cap on its rows rules out.
    pub fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<bool, super::OverDeviceLimit> {
        self.sync_with(device, |gpu_buffer, offset, data| {
            queue.write_buffer(gpu_buffer, offset, data);
        })
    }

    /// Like [`sync`](Self::sync), routing changed rows through `uploader` onto
    /// `encoder`.
    #[cfg(feature = "text")]
    pub(crate) fn sync_staged(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        uploader: &mut super::staging::StagingUploader,
    ) -> Result<bool, super::OverDeviceLimit> {
        self.sync_with(device, |gpu_buffer, offset, data| {
            uploader.write(encoder, queue, gpu_buffer, offset, data);
        })
    }

    fn sync_with(
        &mut self,
        device: &wgpu::Device,
        write_fn: impl FnOnce(&wgpu::Buffer, u64, &[u8]),
    ) -> Result<bool, super::OverDeviceLimit> {
        let replaced = self.rows.len() > self.capacity;
        if replaced {
            let capacity = (self.rows.len() * 2).min(self.max_rows);
            self.gpu_buffer = Self::create_table(device, capacity)?;
            self.capacity = capacity;
            self.uploaded_rows.clear();
        }
        let first_diff = self.first_diff_index();
        if let Some(new) = self.rows.get(first_diff..)
            && !new.is_empty()
        {
            let offset = (first_diff * std::mem::size_of::<GlyphStyle>()) as u64;
            write_fn(&self.gpu_buffer, offset, bytemuck::cast_slice(new));
            self.uploaded_rows.truncate(first_diff);
            self.uploaded_rows.extend_from_slice(new);
        }
        Ok(replaced)
    }

    fn first_diff_index(&self) -> usize {
        let common = self.rows.len().min(self.uploaded_rows.len());
        for i in 0..common {
            if bytemuck::bytes_of(&self.rows[i]) != bytemuck::bytes_of(&self.uploaded_rows[i]) {
                return i;
            }
        }
        common
    }

    /// The GPU buffer the rows are uploaded to.
    pub fn gpu_buffer(&self) -> &wgpu::Buffer {
        &self.gpu_buffer
    }

    /// How many rows the table holds.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether the table holds no row.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Looks up the [`GlyphStyle`] stored at `row`.
    #[cfg(feature = "text")]
    pub(crate) fn get(&self, row: u32) -> Option<&GlyphStyle> {
        self.rows.get(row as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [f32; 4] = [1.0; 4];
    const NO_PAPER: [f32; 4] = [0.0; 4];

    #[test]
    fn a_row_is_ninety_six_bytes_with_its_scalars_last() {
        assert_eq!(std::mem::size_of::<GlyphStyle>(), 96);
        assert_eq!(std::mem::offset_of!(GlyphStyle, dilation), 80);
        assert_eq!(std::mem::offset_of!(GlyphStyle, paper), 48);
        assert_eq!(std::mem::offset_of!(GlyphStyle, shadow_offset), 64);
        assert_eq!(std::mem::offset_of!(GlyphStyle, shadow_blur), 72);
        assert_eq!(std::mem::offset_of!(GlyphStyle, outline_width), 76);
    }

    #[test]
    fn a_plain_style_has_no_outline_and_no_shadow() {
        let style = GlyphStyle::plain(WHITE, [0.2, 0.2, 0.2, 1.0]);
        assert_eq!(style.fill, WHITE);
        assert_eq!(style.paper, [0.2, 0.2, 0.2, 1.0]);
        assert_eq!((style.outline_width, style.shadow_blur), (0.0, 0.0));
        assert_eq!(style.outline_color[3], 0.0);
        assert_eq!(style.shadow_color[3], 0.0);
    }

    #[test]
    fn styles_that_differ_in_any_field_hash_apart() {
        let base = GlyphStyle::plain(WHITE, NO_PAPER);
        let variants = [
            GlyphStyle {
                fill: [0.5, 1.0, 1.0, 1.0],
                ..base
            },
            GlyphStyle {
                outline_color: [0.0, 0.0, 0.0, 1.0],
                ..base
            },
            GlyphStyle {
                shadow_color: [0.0, 0.0, 0.0, 0.5],
                ..base
            },
            GlyphStyle {
                paper: [1.0; 4],
                ..base
            },
            GlyphStyle {
                shadow_offset: [1.0, 0.0],
                ..base
            },
            GlyphStyle {
                shadow_blur: 2.0,
                ..base
            },
            GlyphStyle {
                outline_width: 1.5,
                ..base
            },
        ];
        for variant in variants {
            assert_ne!(variant.dedup_hash(), base.dedup_hash(), "{variant:?}");
        }
        assert_eq!(
            base.dedup_hash(),
            GlyphStyle::plain(WHITE, NO_PAPER).dedup_hash()
        );
    }

    fn software(max_buffer_size: u64) -> crate::backend::headless::HeadlessContext {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(16, 16)
                .software()
                .max_buffer_size(max_buffer_size),
        ))
        .expect("software GPU")
    }

    fn tinted(i: u32) -> GlyphStyle {
        GlyphStyle::plain([i as f32 / 4096.0, 0.0, 0.0, 1.0], NO_PAPER)
    }

    #[test]
    fn texts_that_look_alike_share_a_row() {
        let ctx = software(64 * 1024);
        let mut table = GlyphStyleBuffer::new(ctx.device()).expect("table");
        let first = table.intern(tinted(1));
        let second = table.intern(tinted(2));
        assert_ne!(first, second);
        assert_eq!(table.intern(tinted(1)), first);
        assert_eq!(table.len(), 2);

        table.begin_frame();
        assert!(table.is_empty(), "a new frame starts with no rows");
        assert_eq!(table.intern(tinted(2)), 0);
    }

    /// The table starts with room for 64 rows and is replaced by a larger
    /// one when a frame needs more; rows added after an upload are uploaded
    /// on their own, after the ones already there.
    #[test]
    fn the_table_grows_within_a_frame_and_uploads_only_what_is_new() {
        let ctx = software(64 * 1024);
        let mut table = GlyphStyleBuffer::new(ctx.device()).expect("table");
        for i in 0..GlyphStyleBuffer::INITIAL_CAPACITY as u32 {
            table.intern(tinted(i));
        }
        let replaced = table.sync(ctx.device(), ctx.queue()).expect("sync");
        assert!(!replaced, "64 rows fit the table it started with");
        assert_eq!(table.uploaded_rows.len(), 64);

        table.intern(tinted(1000));
        let replaced = table.sync(ctx.device(), ctx.queue()).expect("sync");
        assert!(replaced, "a 65th row needs a larger table");
        assert_eq!(table.uploaded_rows.len(), 65, "which is given every row");

        table.intern(tinted(1001));
        let replaced = table.sync(ctx.device(), ctx.queue()).expect("sync");
        assert!(!replaced);
        assert_eq!(table.uploaded_rows.len(), 66);
        assert!(!table.sync(ctx.device(), ctx.queue()).expect("sync"));
    }

    /// On a device whose buffers stop at 64 KiB the table holds 682 rows: a
    /// text past them shares row 0 and is counted, while an appearance the
    /// table holds is still found.
    #[test]
    fn a_full_table_gives_new_appearances_the_first_row_and_counts_them() {
        let ctx = software(64 * 1024);
        let mut table = GlyphStyleBuffer::new(ctx.device()).expect("table");
        let rows = 64 * 1024 / std::mem::size_of::<GlyphStyle>() as u32;
        assert_eq!(rows, 682);
        let held: Vec<u32> = (0..rows).map(|i| table.intern(tinted(i))).collect();
        assert_eq!(table.take_dropped(), 0);

        assert_eq!(table.intern(tinted(rows)), 0);
        assert_eq!(table.intern(tinted(rows + 1)), 0);
        assert_eq!(table.intern(tinted(5)), held[5]);
        assert_eq!(table.take_dropped(), 2);
        assert_eq!(table.len(), rows as usize);

        table
            .sync(ctx.device(), ctx.queue())
            .expect("a table the device binds");
    }
}
