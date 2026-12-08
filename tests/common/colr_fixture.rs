//! Deterministic minimal OpenType COLRv0+CPAL test font builder.
//!
//! Generates a valid TrueType font (~1.6 KB) mapping `U+1F600` (😀) and
//! `U+1F525` (🔥) to distinct multi-color layered vector glyphs with known
//! CPAL palette entries, so unit and GPU visual tests run identically on any
//! OS without depending on system emoji fonts.

/// Vivid yellow (top-left of `😀`): sRGB (255, 204, 0, 255).
pub const YELLOW: [u8; 4] = [255, 204, 0, 255];
/// Vivid red (top-right of `😀`): sRGB (230, 38, 38, 255).
pub const RED: [u8; 4] = [230, 38, 38, 255];
/// Vivid blue (bottom bar of `😀`): sRGB (30, 120, 255, 255).
pub const BLUE: [u8; 4] = [30, 120, 255, 255];
/// Vivid orange (base of `🔥`): sRGB (255, 120, 0, 255).
pub const ORANGE: [u8; 4] = [255, 120, 0, 255];
/// Semi-transparent green (top overlay of `🔥`): sRGB (0, 210, 90, 128).
pub const SEMI_GREEN: [u8; 4] = [0, 210, 90, 128];

/// Builds a valid OpenType COLRv0+CPAL TTF containing:
/// - `U+1F600` (`😀`, gid 1): 3 non-overlapping layers (yellow, red, blue)
/// - `U+1F525` (`🔥`, gid 5): orange base + semi-transparent green overlay
pub fn build_colrv0_test_font() -> Vec<u8> {
    const UPEM: u16 = 1000;
    const ASCENT: i16 = 900;
    const DESCENT: i16 = -100;
    const ADVANCE: u16 = 1000;

    // 8 glyphs:
    // 0: .notdef (empty)
    // 1: U+1F600 base glyph (empty outline; drawn via COLRv0 layers 2, 3, 4)
    // 2: top-left rect  (60, 500)-(460, 880)   -> YELLOW
    // 3: top-right rect (540, 500)-(940, 880)  -> RED
    // 4: bottom rect    (80, 60)-(920, 420)    -> BLUE
    // 5: U+1F525 base glyph (empty outline; drawn via COLRv0 layers 6, 7)
    // 6: full rect      (80, 80)-(920, 880)    -> ORANGE
    // 7: upper overlay  (200, 300)-(800, 820)  -> SEMI_GREEN
    let glyphs: [Option<(i16, i16, i16, i16)>; 8] = [
        None,
        None,
        Some((60, 500, 460, 880)),
        Some((540, 500, 940, 880)),
        Some((80, 60, 920, 420)),
        None,
        Some((80, 80, 920, 880)),
        Some((200, 300, 800, 820)),
    ];

    let (glyf, loca) = build_glyf_and_loca(&glyphs);
    let maxp = build_maxp(glyphs.len() as u16);
    let head = build_head(UPEM, 0, DESCENT, ADVANCE as i16, ASCENT);
    let hhea = build_hhea(ASCENT, DESCENT, ADVANCE, glyphs.len() as u16);
    let hmtx = build_hmtx(&glyphs, ADVANCE);
    let os2 = build_os2(ASCENT, DESCENT);
    let cmap = build_cmap_format12(&[(0x1F525, 5), (0x1F600, 1)]);
    let name = build_name("Test Color Emoji");
    let post = build_post();
    let cpal = build_cpal(&[YELLOW, RED, BLUE, ORANGE, SEMI_GREEN]);
    // Base glyph records MUST be sorted by glyph_id.
    let colr = build_colrv0(
        &[
            (1, 0, 3), // gid 1 -> layers 0..3
            (5, 3, 2), // gid 5 -> layers 3..5
        ],
        &[
            (2, 0), // YELLOW
            (3, 1), // RED
            (4, 2), // BLUE
            (6, 3), // ORANGE
            (7, 4), // SEMI_GREEN
        ],
    );

    let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"COLR", colr),
        (*b"CPAL", cpal),
        (*b"OS/2", os2),
        (*b"cmap", cmap),
        (*b"glyf", glyf),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
        (*b"name", name),
        (*b"post", post),
    ];
    tables.sort_by_key(|(tag, _)| *tag);

    assemble_sfnt(&tables)
}

fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_be_bytes());
}

fn push_i16(buf: &mut Vec<u8>, v: i16) {
    buf.extend_from_slice(&v.to_be_bytes());
}

fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_be_bytes());
}

/// Encodes a single clockwise rectangular TrueType glyph contour.
fn encode_rect_glyph(x0: i16, y0: i16, x1: i16, y1: i16) -> Vec<u8> {
    let mut g = Vec::new();
    // Header: numberOfContours = 1, xMin, yMin, xMax, yMax
    push_i16(&mut g, 1);
    push_i16(&mut g, x0);
    push_i16(&mut g, y0);
    push_i16(&mut g, x1);
    push_i16(&mut g, y1);
    // endPtsOfContours[0] = 3 (4 points)
    push_u16(&mut g, 3);
    // instructionLength = 0
    push_u16(&mut g, 0);
    // Flags: 4 on-curve points, 16-bit deltas (ON_CURVE = 0x01)
    g.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
    // Clockwise contour in Y-up space: (x0, y0) -> (x0, y1) -> (x1, y1) -> (x1, y0)
    let pts = [(x0, y0), (x0, y1), (x1, y1), (x1, y0)];
    let mut prev_x = 0i16;
    for &(x, _) in &pts {
        push_i16(&mut g, x - prev_x);
        prev_x = x;
    }
    let mut prev_y = 0i16;
    for &(_, y) in &pts {
        push_i16(&mut g, y - prev_y);
        prev_y = y;
    }
    // Pad glyph to 4-byte boundary for clean loca offsets.
    while g.len() % 4 != 0 {
        g.push(0);
    }
    g
}

fn build_glyf_and_loca(glyphs: &[Option<(i16, i16, i16, i16)>]) -> (Vec<u8>, Vec<u8>) {
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    for rect in glyphs {
        push_u32(&mut loca, glyf.len() as u32);
        if let Some((x0, y0, x1, y1)) = *rect {
            glyf.extend_from_slice(&encode_rect_glyph(x0, y0, x1, y1));
        }
    }
    push_u32(&mut loca, glyf.len() as u32);
    (glyf, loca)
}

fn build_maxp(num_glyphs: u16) -> Vec<u8> {
    let mut t = Vec::with_capacity(32);
    push_u32(&mut t, 0x0001_0000); // version 1.0
    push_u16(&mut t, num_glyphs);
    push_u16(&mut t, 4); // maxPoints
    push_u16(&mut t, 1); // maxContours
    push_u16(&mut t, 0); // maxCompositePoints
    push_u16(&mut t, 0); // maxCompositeContours
    push_u16(&mut t, 2); // maxZones
    push_u16(&mut t, 0); // maxTwilightPoints
    push_u16(&mut t, 0); // maxStorage
    push_u16(&mut t, 0); // maxFunctionDefs
    push_u16(&mut t, 0); // maxInstructionDefs
    push_u16(&mut t, 0); // maxStackElements
    push_u16(&mut t, 0); // maxSizeOfInstructions
    push_u16(&mut t, 0); // maxComponentElements
    push_u16(&mut t, 0); // maxComponentDepth
    t
}

fn build_head(upem: u16, x_min: i16, y_min: i16, x_max: i16, y_max: i16) -> Vec<u8> {
    let mut t = Vec::with_capacity(54);
    push_u32(&mut t, 0x0001_0000); // majorVersion=1, minorVersion=0
    push_u32(&mut t, 0x0001_0000); // fontRevision
    push_u32(&mut t, 0); // checksumAdjustment (filled in assemble_sfnt)
    push_u32(&mut t, 0x5F0F_3CF5); // magicNumber
    push_u16(&mut t, 0x000B); // flags
    push_u16(&mut t, upem);
    t.extend_from_slice(&[0u8; 16]); // created + modified
    push_i16(&mut t, x_min);
    push_i16(&mut t, y_min);
    push_i16(&mut t, x_max);
    push_i16(&mut t, y_max);
    push_u16(&mut t, 0); // macStyle
    push_u16(&mut t, 8); // lowestRecPPEM
    push_i16(&mut t, 2); // fontDirectionHint
    push_i16(&mut t, 1); // indexToLocFormat = 1 (long 32-bit offsets)
    push_i16(&mut t, 0); // glyphDataFormat
    t
}

fn build_hhea(ascent: i16, descent: i16, advance: u16, num_metrics: u16) -> Vec<u8> {
    let mut t = Vec::with_capacity(36);
    push_u32(&mut t, 0x0001_0000); // version
    push_i16(&mut t, ascent);
    push_i16(&mut t, descent);
    push_i16(&mut t, 0); // lineGap
    push_u16(&mut t, advance); // advanceWidthMax
    push_i16(&mut t, 0); // minLeftSideBearing
    push_i16(&mut t, 0); // minRightSideBearing
    push_i16(&mut t, advance as i16); // xMaxExtent
    push_i16(&mut t, 1); // caretSlopeRise
    push_i16(&mut t, 0); // caretSlopeRun
    push_i16(&mut t, 0); // caretOffset
    t.extend_from_slice(&[0u8; 8]); // reserved
    push_i16(&mut t, 0); // metricDataFormat
    push_u16(&mut t, num_metrics);
    t
}

fn build_hmtx(glyphs: &[Option<(i16, i16, i16, i16)>], advance: u16) -> Vec<u8> {
    let mut t = Vec::with_capacity(glyphs.len() * 4);
    for rect in glyphs {
        push_u16(&mut t, advance);
        let lsb = rect.map_or(0, |(x0, _, _, _)| x0);
        push_i16(&mut t, lsb);
    }
    t
}

fn build_os2(ascent: i16, descent: i16) -> Vec<u8> {
    let mut t = Vec::with_capacity(78);
    push_u16(&mut t, 4); // version 4
    push_i16(&mut t, 1000); // xAvgCharWidth
    push_u16(&mut t, 400); // usWeightClass (Normal)
    push_u16(&mut t, 5); // usWidthClass (Medium)
    push_u16(&mut t, 0); // fsType
    t.extend_from_slice(&[0u8; 22]); // subscript/superscript/strikeout + sFamilyClass
    t.extend_from_slice(&[0u8; 10]); // panose
    t.extend_from_slice(&[0u8; 16]); // ulUnicodeRange1..4
    t.extend_from_slice(b"LUMN"); // achVendID
    push_u16(&mut t, 0x0040); // fsSelection (REGULAR)
    push_u16(&mut t, 0xFFFF); // usFirstCharIndex
    push_u16(&mut t, 0xFFFF); // usLastCharIndex
    push_i16(&mut t, ascent); // sTypoAscender
    push_i16(&mut t, descent); // sTypoDescender
    push_i16(&mut t, 0); // sTypoLineGap
    push_u16(&mut t, ascent as u16); // usWinAscent
    push_u16(&mut t, (-descent) as u16); // usWinDescent
    // Version 4 needs ulCodePageRange1..2, sxHeight, sCapHeight, usDefaultChar, usBreakChar, usMaxContext
    push_u32(&mut t, 0);
    push_u32(&mut t, 0);
    push_i16(&mut t, 500);
    push_i16(&mut t, 700);
    push_u16(&mut t, 0);
    push_u16(&mut t, 32);
    push_u16(&mut t, 0);
    t
}

/// Builds a cmap table with a single Unicode full-repertoire Format 12 subtable.
fn build_cmap_format12(mappings: &[(u32, u32)]) -> Vec<u8> {
    let mut subtable = Vec::new();
    let length = 16 + mappings.len() as u32 * 12;
    push_u16(&mut subtable, 12); // format
    push_u16(&mut subtable, 0); // reserved
    push_u32(&mut subtable, length);
    push_u32(&mut subtable, 0); // language
    push_u32(&mut subtable, mappings.len() as u32); // numGroups
    for &(cp, gid) in mappings {
        push_u32(&mut subtable, cp); // startCharCode
        push_u32(&mut subtable, cp); // endCharCode
        push_u32(&mut subtable, gid); // startGlyphID
    }

    let mut t = Vec::new();
    push_u16(&mut t, 0); // version
    push_u16(&mut t, 2); // numTables (Platform 0/4 + Platform 3/10)
    let offset = 4 + 2 * 8;
    // Platform 0 (Unicode), Encoding 4 (full repertoire)
    push_u16(&mut t, 0);
    push_u16(&mut t, 4);
    push_u32(&mut t, offset);
    // Platform 3 (Windows), Encoding 10 (Unicode UCS-4)
    push_u16(&mut t, 3);
    push_u16(&mut t, 10);
    push_u32(&mut t, offset);
    t.extend_from_slice(&subtable);
    t
}

fn build_name(family: &str) -> Vec<u8> {
    let utf16 = |s: &str| -> Vec<u8> {
        let mut out = Vec::with_capacity(s.len() * 2);
        for u in s.encode_utf16() {
            push_u16(&mut out, u);
        }
        out
    };
    let entries: [(u16, Vec<u8>); 4] = [
        (1, utf16(family)),           // Family
        (2, utf16("Regular")),        // Subfamily
        (4, utf16(family)),           // Full name
        (6, utf16("TestColorEmoji")), // PostScript name
    ];
    let mut storage = Vec::new();
    let mut records = Vec::new();
    for (name_id, bytes) in &entries {
        let offset = storage.len() as u16;
        storage.extend_from_slice(bytes);
        // Platform 3 (Windows), Encoding 1 (Unicode BMP), Language 0x0409 (en-US)
        records.push((3u16, 1u16, 0x0409u16, *name_id, bytes.len() as u16, offset));
    }

    let mut t = Vec::new();
    push_u16(&mut t, 0); // format
    push_u16(&mut t, records.len() as u16);
    let string_offset = 6 + records.len() as u16 * 12;
    push_u16(&mut t, string_offset);
    for (plat, enc, lang, nid, len, off) in records {
        push_u16(&mut t, plat);
        push_u16(&mut t, enc);
        push_u16(&mut t, lang);
        push_u16(&mut t, nid);
        push_u16(&mut t, len);
        push_u16(&mut t, off);
    }
    t.extend_from_slice(&storage);
    t
}

fn build_post() -> Vec<u8> {
    let mut t = Vec::with_capacity(32);
    push_u32(&mut t, 0x0003_0000); // format 3.0 (no glyph names)
    push_u32(&mut t, 0); // italicAngle
    push_i16(&mut t, -50); // underlinePosition
    push_i16(&mut t, 50); // underlineThickness
    push_u32(&mut t, 0); // isFixedPitch
    push_u32(&mut t, 0);
    push_u32(&mut t, 0);
    push_u32(&mut t, 0);
    push_u32(&mut t, 0);
    t
}

/// Builds a CPAL v0 table with one palette of RGBA colors (stored as BGRA in OpenType).
fn build_cpal(rgba_colors: &[[u8; 4]]) -> Vec<u8> {
    let count = rgba_colors.len() as u16;
    let mut t = Vec::new();
    push_u16(&mut t, 0); // version = 0
    push_u16(&mut t, count); // numPaletteEntries
    push_u16(&mut t, 1); // numPalettes
    push_u16(&mut t, count); // numColorRecords
    push_u32(&mut t, 14); // colorRecordsArrayOffset (12 header + 2 paletteIndex)
    push_u16(&mut t, 0); // colorRecordIndices[0] = 0
    for &[r, g, b, a] in rgba_colors {
        // OpenType ColorRecord byte order is BGRA.
        t.extend_from_slice(&[b, g, r, a]);
    }
    t
}

/// Builds a COLR v0 table.
fn build_colrv0(base_records: &[(u16, u16, u16)], layer_records: &[(u16, u16)]) -> Vec<u8> {
    let base_offset = 14u32;
    let layer_offset = base_offset + base_records.len() as u32 * 6;
    let mut t = Vec::new();
    push_u16(&mut t, 0); // version = 0
    push_u16(&mut t, base_records.len() as u16);
    push_u32(&mut t, base_offset);
    push_u32(&mut t, layer_offset);
    push_u16(&mut t, layer_records.len() as u16);
    for &(gid, first, num) in base_records {
        push_u16(&mut t, gid);
        push_u16(&mut t, first);
        push_u16(&mut t, num);
    }
    for &(gid, palette_idx) in layer_records {
        push_u16(&mut t, gid);
        push_u16(&mut t, palette_idx);
    }
    t
}

fn table_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    for chunk in data.chunks(4) {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum = sum.wrapping_add(u32::from_be_bytes(word));
    }
    sum
}

fn assemble_sfnt(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let num_tables = tables.len() as u16;
    let entry_selector = (num_tables as f32).log2().floor() as u16;
    let search_range = (1u16 << entry_selector) * 16;
    let range_shift = num_tables * 16 - search_range;

    let mut font = Vec::new();
    push_u32(&mut font, 0x0001_0000); // sfntVersion (TrueType)
    push_u16(&mut font, num_tables);
    push_u16(&mut font, search_range);
    push_u16(&mut font, entry_selector);
    push_u16(&mut font, range_shift);

    let header_len = 12 + tables.len() * 16;
    let mut offset = header_len;
    let mut head_offset = 0usize;

    for (tag, data) in tables {
        if tag == b"head" {
            head_offset = offset;
        }
        font.extend_from_slice(tag);
        push_u32(&mut font, table_checksum(data));
        push_u32(&mut font, offset as u32);
        push_u32(&mut font, data.len() as u32);
        offset += (data.len() + 3) & !3;
    }

    for (_, data) in tables {
        font.extend_from_slice(data);
        while font.len() % 4 != 0 {
            font.push(0);
        }
    }

    let check_adj = 0xB1B0_AFBAu32.wrapping_sub(table_checksum(&font));
    font[head_offset + 8..head_offset + 12].copy_from_slice(&check_adj.to_be_bytes());
    font
}
