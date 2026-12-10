//! HEIF container reader.
//!
//! A `.heic` file is an ISOBMFF container that stores the picture as an
//! *item* rather than as a track, which is why FFmpeg's `mov` demuxer cannot
//! read it ("moov atom not found") and why the stock FFmpeg build has no HEIF
//! demuxer at all.
//!
//! This module walks the `meta` box, resolves the primary item and hands back
//! its payload in a shape the tools we already have can decode:
//!
//! * `hvc1` / `hev1` → an Annex-B HEVC stream (the parameter sets from `hvcC`
//!   followed by the length-prefixed slices of the item),
//! * `av01` → a raw AV1 OBU stream (the `av1C` configuration OBUs followed by
//!   the frame OBUs of the item),
//! * `jpeg` / `mif1` → the bytes of the embedded image file.
//!
//! Pictures that are composed of several tiles (a `grid` item, which is what
//! WhatsApp and a few other messengers produce) are returned as a list of
//! layers plus the grid geometry, so the caller can stitch them back together.
//!
//! Nothing here needs a system libheif: FFmpeg already decodes HEVC and AV1,
//! so HEIC support works on a stock installation.

use std::collections::HashMap;

/// Codec of one layer of a HEIF picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// HEVC, delivered as an Annex-B byte stream.
    Hevc,
    /// AV1, delivered as a raw OBU stream.
    Av1,
    /// A complete image file (JPEG/PNG) stored as an item.
    Embedded,
}

/// One picture layer: a single coded image.
#[derive(Debug)]
pub struct Layer {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    /// The payload, in the format described by [`Codec`].
    pub data: Vec<u8>,
}

/// The primary picture of a HEIF file.
#[derive(Debug)]
pub struct Picture {
    /// Size of the assembled picture.
    pub width: u32,
    pub height: u32,
    /// Counter-clockwise rotation in degrees (0, 90, 180 or 270), taken from
    /// the `irot` property.
    pub rotation: u32,
    /// The mirroring taken from the `imir` property.
    pub mirror: Mirror,
    /// `(rows, columns)` when the picture is a grid of tiles.
    pub grid: Option<(u32, u32)>,
    /// The layers, in row-major order.
    pub layers: Vec<Layer>,
}

// ---------------------------------------------------------------------------
// Byte-level helpers
// ---------------------------------------------------------------------------

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }

    fn u8(&mut self) -> Option<u8> {
        let v = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(v)
    }

    fn u16(&mut self) -> Option<u16> {
        let b = self.data.get(self.pos..self.pos + 2)?;
        self.pos += 2;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        let b = self.data.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// Big-endian integer of `bytes` length (0 to 8).
    fn uint(&mut self, bytes: usize) -> Option<u64> {
        if bytes == 0 {
            return Some(0);
        }
        let slice = self.data.get(self.pos..self.pos + bytes)?;
        self.pos += bytes;
        Some(slice.iter().fold(0u64, |acc, b| (acc << 8) | *b as u64))
    }

    /// LEB128 length prefix (as used by the AV1 OBU syntax).
    fn leb128(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for i in 0..8 {
            let byte = self.u8()?;
            value |= ((byte & 0x7F) as u64) << (i * 7);
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }
}

/// A box inside the file: `typ` plus the range of its payload.
struct BoxRef {
    typ: [u8; 4],
    start: usize,
    end: usize,
}

/// Start reading a FullBox: returns its version, its flags and a cursor
/// positioned after the version/flags.
fn full_box(data: &[u8], start: usize) -> Option<(u8, u32, Cursor<'_>)> {
    let mut c = Cursor::new(data, start);
    let version = c.u8()?;
    let flags = ((c.u8()? as u32) << 16) | ((c.u8()? as u32) << 8) | (c.u8()? as u32);
    Some((version, flags, c))
}

/// All boxes between `start` and `end`.
fn boxes(data: &[u8], start: usize, end: usize) -> Vec<BoxRef> {
    let mut out = Vec::new();
    let mut pos = start;
    while pos + 8 <= end {
        let size = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as u64;
        let typ = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        let (hdr, size) = if size == 1 {
            match data.get(pos + 8..pos + 16) {
                Some(b) => (
                    16usize,
                    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
                ),
                None => break,
            }
        } else if size == 0 {
            (8usize, (end - pos) as u64)
        } else {
            (8usize, size)
        };
        if size < hdr as u64 {
            break;
        }
        let stop = pos + size as usize;
        if stop > end || stop < pos + hdr {
            break;
        }
        out.push(BoxRef {
            typ,
            start: pos + hdr,
            end: stop,
        });
        pos = stop;
    }
    out
}

// ---------------------------------------------------------------------------
// Item model
// ---------------------------------------------------------------------------

/// Where the bytes of an item live.
#[derive(Debug, Default)]
struct Location {
    /// 0 = the file itself, 1 = the `idat` box.
    method: u8,
    base: u64,
    extents: Vec<(u64, u64)>,
}

/// The mirroring transform of a HEIF picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mirror {
    /// The picture is not mirrored.
    #[default]
    None,
    /// Left and right are exchanged (the picture is flipped horizontally).
    Horizontal,
    /// Top and bottom are exchanged (the picture is flipped vertically).
    Vertical,
}

/// The parts of an item property we care about.
#[derive(Debug)]
enum Property {
    Size(u32, u32),
    Rotation(u32),
    Mirror(Mirror),
    Hevc(HvcC),
    Av1(Vec<u8>),
    /// The `grid` property: rows and columns of the tile grid.
    Grid(u32, u32),
    /// The `dimg` property: the items a derived image is built from.
    Dimg(Vec<u32>),
    Other,
}

/// Which kind of property this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PropKind {
    Size,
    Rotation,
    Mirror,
    Hevc,
    Av1,
    Grid,
    Dimg,
}

impl Property {
    fn kind(&self) -> Option<PropKind> {
        match self {
            Property::Size(..) => Some(PropKind::Size),
            Property::Rotation(..) => Some(PropKind::Rotation),
            Property::Mirror(..) => Some(PropKind::Mirror),
            Property::Hevc(..) => Some(PropKind::Hevc),
            Property::Av1(..) => Some(PropKind::Av1),
            Property::Grid(..) => Some(PropKind::Grid),
            Property::Dimg(..) => Some(PropKind::Dimg),
            Property::Other => None,
        }
    }
}

/// The HEVC decoder configuration record (`hvcC`).
#[derive(Debug, Default)]
struct HvcC {
    /// Size in bytes of the NAL length prefix used inside the item payload.
    length_size: usize,
    /// The parameter sets (VPS/SPS/PPS) as raw NAL units.
    parameter_sets: Vec<Vec<u8>>,
}

fn parse_hvcc(raw: &[u8]) -> Option<HvcC> {
    if raw.len() < 23 {
        return None;
    }
    let length_size = ((raw[21] & 0x03) as usize) + 1;
    let num_arrays = raw[22] as usize;
    let mut parameter_sets = Vec::new();
    let mut pos = 23usize;
    for _ in 0..num_arrays {
        if pos + 3 > raw.len() {
            break;
        }
        let num_nals = u16::from_be_bytes([raw[pos + 1], raw[pos + 2]]) as usize;
        pos += 3;
        for _ in 0..num_nals {
            if pos + 2 > raw.len() {
                return None;
            }
            let len = u16::from_be_bytes([raw[pos], raw[pos + 1]]) as usize;
            pos += 2;
            if pos + len > raw.len() {
                return None;
            }
            parameter_sets.push(raw[pos..pos + len].to_vec());
            pos += len;
        }
    }
    Some(HvcC {
        length_size,
        parameter_sets,
    })
}

/// Offset of the `configOBUs` inside an `av1C` record.
fn av1c_config_offset(raw: &[u8]) -> Option<usize> {
    if raw.len() < 4 {
        return None;
    }
    // marker/version, seq_profile/level/tier, bitdepth/chroma, reserved/delay
    let delay_present = raw[3] & 0x01 != 0;
    let offset = if delay_present { 5 } else { 4 };
    if offset <= raw.len() {
        Some(offset)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// The item table of a HEIF file.
struct Meta {
    /// item id -> item type
    items: HashMap<u32, [u8; 4]>,
    /// item id -> where its bytes live
    locations: HashMap<u32, Location>,
    /// the item properties, in `ipco` order (index 0 is property 1)
    properties: Vec<Property>,
    /// item id -> indexes into `properties`
    associations: HashMap<u32, Vec<usize>>,
    /// master item -> thumbnail item ('thmb' reference)
    thumbs: HashMap<u32, u32>,
    /// master item -> the items it is derived from ('dimg' reference)
    dimg: HashMap<u32, Vec<u32>>,
    /// the `idat` box, if the file has one
    idat: Option<(usize, usize)>,
    /// the primary item ('pitm')
    primary: Option<u32>,
    /// whether the property indices are 1-based (the spec) or 0-based
    base: usize,
}

impl Meta {
    /// The property of the given kind that belongs to `item`.
    fn property(&self, item: u32, kind: PropKind) -> Option<&Property> {
        if let Some(list) = self.associations.get(&item) {
            for &idx in list {
                // The index is 1-based by the spec; a 0-based table writes
                // the first property as 0.
                let Some(idx) = idx.checked_sub(self.base) else {
                    continue;
                };
                if self.properties.get(idx)?.kind() == Some(kind) {
                    return self.properties.get(idx);
                }
            }
        }
        // Fall back to any property of that kind: some writers omit the
        // association table for the obvious properties.
        self.properties.iter().find(|p| p.kind() == Some(kind))
    }
}

/// Work out whether the property indices of an `ipma` box are 1-based, as
/// the spec says, or 0-based, as some encoders write them.
///
/// A table is 1-based when it refers to a property that does not exist in a
/// 0-based reading, and 0-based when that reading gives every picture item
/// exactly one size - which is what a `0`-based table of a picture with
/// several tiles looks like.
fn detect_base(meta: &Meta) -> usize {
    let mut items: Vec<u32> = meta
        .items
        .iter()
        .filter(|(_, t)| is_image_type(t))
        .map(|(id, _)| *id)
        .collect();
    items.sort_unstable();
    for base in [1usize, 0] {
        let mut sizes = 0usize;
        let mut ok = true;
        for item in &items {
            let mut count = 0usize;
            for &idx in meta.associations.get(item).map(|v| v.as_slice()).unwrap_or(&[]) {
                let Some(i) = idx.checked_sub(base) else {
                    continue;
                };
                if matches!(meta.properties.get(i), Some(Property::Size(..))) {
                    count += 1;
                }
            }
            if count > 1 {
                ok = false;
                break;
            }
            sizes += count;
        }
        if ok && sizes > 0 {
            return base;
        }
    }
    1
}

/// Read the primary picture of a HEIF file.
pub fn parse(data: &[u8]) -> Option<Picture> {
    let meta = parse_meta(data)?;

    // The primary item, or - for composed (`grid`) images - its thumbnail.
    let mut item_id = meta
        .primary
        .or_else(|| {
            meta.items
                .iter()
                .find(|(_, t)| is_image_type(t))
                .map(|(id, _)| *id)
        })?;
    let item_type = *meta.items.get(&item_id)?;
    if !is_image_type(&item_type) {
        return None;
    }

    let rotation = match meta.property(item_id, PropKind::Rotation) {
        Some(Property::Rotation(r)) => *r,
        _ => 0,
    };
    let mirror = match meta.property(item_id, PropKind::Mirror) {
        Some(Property::Mirror(m)) => *m,
        _ => Mirror::None,
    };

    // A composed picture: assemble it from its tiles.
    if &item_type == b"grid" {
        let (out_w, out_h) = match meta.property(item_id, PropKind::Size) {
            Some(Property::Size(w, h)) => (*w, *h),
            _ => (0, 0),
        };
        // The tiles come either from the 'dimg' property or - as several
        // encoders write it - from an 'dimg' item reference.
        let tiles: Vec<u32> = match meta.property(item_id, PropKind::Dimg) {
            Some(Property::Dimg(ids)) => ids.clone(),
            _ => meta.dimg.get(&item_id).cloned().unwrap_or_default(),
        };
        if tiles.is_empty() {
            // Without a tile list the grid cannot be assembled; fall back to
            // the thumbnail of the grid, a scaled copy of the whole picture.
            let thumb = meta.thumbs.get(&item_id).copied()?;
            item_id = thumb;
            let layer = layer_of(data, &meta, item_id)?;
            let (width, height) = (layer.width, layer.height);
            return Some(Picture {
                width,
                height,
                rotation,
                mirror,
                grid: None,
                layers: vec![layer],
            });
        }
        let (rows, cols) = match meta.property(item_id, PropKind::Grid) {
            Some(Property::Grid(r, c)) => (*r, *c),
            _ => grid_shape(tiles.len(), out_w, out_h),
        };
        let mut layers = Vec::with_capacity(tiles.len());
        for tile in &tiles {
            let Some(layer) = layer_of(data, &meta, *tile) else {
                continue;
            };
            layers.push(layer);
        }
        if layers.is_empty() {
            return None;
        }
        let (width, height) = if out_w > 0 && out_h > 0 {
            (out_w, out_h)
        } else {
            tile_extent(&layers, cols)
        };
        return Some(Picture {
            width,
            height,
            rotation,
            mirror,
            grid: Some((rows, cols)),
            layers,
        });
    }

    let layer = layer_of(data, &meta, item_id)?;
    let (width, height) = (layer.width, layer.height);
    Some(Picture {
        width,
        height,
        rotation,
        mirror,
        grid: None,
        layers: vec![layer],
    })
}

/// Extract one item as a decodable layer.
fn layer_of(data: &[u8], meta: &Meta, item: u32) -> Option<Layer> {
    let typ = *meta.items.get(&item)?;
    let loc = meta.locations.get(&item)?;
    let payload = item_bytes(data, loc, meta.idat)?;
    let (width, height) = match meta.property(item, PropKind::Size) {
        Some(Property::Size(w, h)) => (*w, *h),
        _ => (0, 0),
    };
    match &typ {
        b"hvc1" | b"hev1" => {
            let Property::Hevc(hvcc) = meta.property(item, PropKind::Hevc)? else {
                return None;
            };
            let data = hevc_annexb(hvcc, &payload)?;
            Some(Layer {
                codec: Codec::Hevc,
                width,
                height,
                data,
            })
        }
        b"av01" => {
            let Property::Av1(raw) = meta.property(item, PropKind::Av1)? else {
                return None;
            };
            let mut data = Vec::new();
            if let Some(offset) = av1c_config_offset(raw) {
                data.extend_from_slice(&strip_obb(&raw[offset..]));
            }
            data.extend_from_slice(&strip_obb(&payload));
            Some(Layer {
                codec: Codec::Av1,
                width,
                height,
                data,
            })
        }
        _ => Some(Layer {
            codec: Codec::Embedded,
            width,
            height,
            data: payload,
        }),
    }
}

/// Guess the shape of a tile grid for a file that does not say.
///
/// The tiles are laid out row-major, and the grid that comes closest to the
/// aspect ratio of the assembled picture - i.e. the one with the most square
/// cells - is the right one.
fn grid_shape(tiles: usize, width: u32, height: u32) -> (u32, u32) {
    if tiles == 0 {
        return (1, 1);
    }
    if width == 0 || height == 0 {
        return (tiles as u32, 1);
    }
    let mut best = 1usize;
    let mut best_score = f64::MAX;
    for cols in 1..=tiles {
        let rows = tiles.div_ceil(cols);
        let cell_w = width as f64 / cols as f64;
        let cell_h = height as f64 / rows as f64;
        let score = (cell_w / cell_h).ln().abs();
        if score < best_score {
            best_score = score;
            best = cols;
        }
    }
    let rows = tiles.div_ceil(best) as u32;
    (rows, best as u32)
}
fn tile_extent(layers: &[Layer], cols: u32) -> (u32, u32) {
    let cols = cols.max(1) as usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut row_width = 0u32;
    let mut row_height = 0u32;
    for (i, layer) in layers.iter().enumerate() {
        row_width += layer.width;
        row_height = row_height.max(layer.height);
        if (i + 1) % cols == 0 {
            width = width.max(row_width);
            height += row_height;
            row_width = 0;
            row_height = 0;
        }
    }
    width = width.max(row_width);
    height += row_height;
    (width, height)
}

/// Parse the items of an `iloc` box.
///
/// Returns the locations and the position right after the last item, so the
/// caller can check that the box was read to the end.
#[allow(clippy::too_many_arguments)]
fn parse_iloc_items(
    data: &[u8],
    version: u8,
    offset_size: usize,
    length_size: usize,
    base_offset_size: usize,
    index_size: usize,
    count: usize,
    pos: usize,
) -> Option<(HashMap<u32, Location>, usize)> {
    let mut c = Cursor::new(data, pos);
    let mut locations = HashMap::new();
    for _ in 0..count {
        let id = if version < 2 {
            c.u16().map(|v| v as u32)
        } else {
            c.u32()
        };
        let Some(id) = id else { break };
        let mut method = 0u8;
        // Versions 1/2 pack the construction method and the data reference
        // index into a single 16-bit field.
        let reference = c.u16().unwrap_or(0);
        if version == 1 || version == 2 {
            method = (reference & 0x0F) as u8;
        }
        let base = c.uint(base_offset_size).unwrap_or(0);
        let extent_count = c.u16().unwrap_or(0);
        let mut extents = Vec::new();
        for _ in 0..extent_count {
            if index_size > 0 {
                let _ = c.uint(index_size);
            }
            let offset = c.uint(offset_size).unwrap_or(0);
            let length = c.uint(length_size).unwrap_or(0);
            extents.push((offset, length));
        }
        locations.insert(
            id,
            Location {
                method,
                base,
                extents,
            },
        );
    }
    Some((locations, c.pos))
}

/// Parse the item table of a HEIF file.
fn parse_meta(data: &[u8]) -> Option<Meta> {
    let meta_box = boxes(data, 0, data.len())
        .into_iter()
        .find(|b| &b.typ == b"meta")?;

    let mut handler_ok = false;
    let mut primary = None;
    let mut items: HashMap<u32, [u8; 4]> = HashMap::new();
    let mut locations: HashMap<u32, Location> = HashMap::new();
    let mut properties: Vec<Property> = Vec::new();
    let mut associations: HashMap<u32, Vec<usize>> = HashMap::new();
    let mut idat: Option<(usize, usize)> = None;
    // master item -> thumbnail item ('thmb' reference)
    let mut thumbs: HashMap<u32, u32> = HashMap::new();
    // master item -> the items it is derived from ('dimg' reference)
    let mut dimg: HashMap<u32, Vec<u32>> = HashMap::new();

    // `meta` is a FullBox: version/flags come before its children.
    for b in boxes(data, meta_box.start + 4, meta_box.end) {
        match &b.typ {
            b"hdlr" => {
                if b.end - b.start >= 12 {
                    handler_ok = &data[b.start + 8..b.start + 12] == b"pict";
                }
            }
            b"pitm" => {
                let Some((version, _, mut c)) = full_box(data, b.start) else {
                    continue;
                };
                primary = if version == 0 {
                    c.u16().map(|v| v as u32)
                } else {
                    c.u32()
                };
            }
            b"iinf" => {
                let Some((version, _, mut c)) = full_box(data, b.start) else {
                    continue;
                };
                let count = if version == 0 {
                    c.u16().map(|v| v as usize)
                } else {
                    c.u32().map(|v| v as usize)
                }
                .unwrap_or(0);
                for ib in boxes(data, c.pos, b.end).into_iter().take(count) {
                    if &ib.typ != b"infe" {
                        continue;
                    }
                    let Some((iver, _, _)) = full_box(data, ib.start) else {
                        continue;
                    };
                    if iver >= 2 {
                        // HEIF writes a 16-bit item_ID followed by the
                        // protection index, but some writers use 32 bits. The
                        // item type tells the two layouts apart.
                        let p = &data[ib.start..ib.end];
                        if p.len() >= 12 {
                            let typ16 = &p[8..12];
                            if is_item_type(typ16) {
                                let id = u16::from_be_bytes([p[4], p[5]]) as u32;
                                items.insert(id, [typ16[0], typ16[1], typ16[2], typ16[3]]);
                            } else if p.len() >= 14 {
                                let id = u32::from_be_bytes([p[4], p[5], p[6], p[7]]);
                                items.insert(id, [p[10], p[11], p[12], p[13]]);
                            }
                        }
                    } else if ib.end >= ib.start + 10 {
                        // Versions 0/1 store the item type in 16 bits.
                        let id = u16::from_be_bytes([data[ib.start + 4], data[ib.start + 5]]);
                        let raw = u16::from_be_bytes([data[ib.start + 8], data[ib.start + 9]]);
                        items.insert(id as u32, [(raw >> 8) as u8, raw as u8, 0, 0]);
                    }
                }
            }
            b"iloc" => {
                let Some((version, _, mut c)) = full_box(data, b.start) else {
                    continue;
                };
                let sizes = c.u8().unwrap_or(0);
                let offset_size = (sizes >> 4) as usize;
                let length_size = (sizes & 0x0F) as usize;
                let base_index = c.u8().unwrap_or(0);
                let header_base = (base_index >> 4) as usize;
                // Version 1/2 reuse the low nibble of the next byte for
                // `index_size`; version 0 has it reserved.
                let index_size = if version == 1 || version == 2 {
                    (base_index & 0x0F) as usize
                } else {
                    0
                };
                let count = if version < 2 {
                    c.u16().map(|v| v as usize)
                } else {
                    c.u32().map(|v| v as usize)
                }
                .unwrap_or(0);
                // A few encoders write the base offset with a width that does
                // not match the header, so the width is taken from the data
                // when the header does not add up.
                let mut chosen = None;
                for base_offset_size in [header_base, 2usize, 4, 8] {
                    let Some((locs, end)) = parse_iloc_items(
                        data,
                        version,
                        offset_size,
                        length_size,
                        base_offset_size,
                        index_size,
                        count,
                        c.pos,
                    ) else {
                        continue;
                    };
                    if end == b.end {
                        chosen = Some(locs);
                        break;
                    }
                    if chosen.is_none() {
                        chosen = Some(locs);
                    }
                }
                if let Some(locs) = chosen {
                    locations = locs;
                }
            }
            b"idat" => idat = Some((b.start, b.end)),
            b"iprp" => {
                for pb in boxes(data, b.start, b.end) {
                    if &pb.typ == b"ipco" {
                        properties.extend(parse_ipco(data, &pb));
                    } else if &pb.typ == b"ipma" {
                        let Some((version, flags, mut c)) = full_box(data, pb.start) else {
                            continue;
                        };
                        // Flag bit 0 selects 16-bit property indices.
                        let large = flags & 0x01 != 0;
                        let count = c.u32().unwrap_or(0);
                        for _ in 0..count {
                            let id = if version < 1 {
                                c.u16().map(|v| v as u32)
                            } else {
                                c.u32()
                            };
                            let Some(id) = id else { break };
                            let assoc_count = c.u8().unwrap_or(0);
                            let mut list = Vec::new();
                            for _ in 0..assoc_count {
                                let index = if large {
                                    (c.u16().unwrap_or(0) & 0x7FFF) as usize
                                } else {
                                    (c.u8().unwrap_or(0) & 0x7F) as usize
                                };
                                // The index is kept as it is written: whether
                                // it counts from 0 or from 1 is worked out
                                // from the whole table.
                                list.push(index);
                            }
                            associations.insert(id, list);
                        }
                    }
                }
            }
            b"iref" => {
                let Some((version, _, c)) = full_box(data, b.start) else {
                    continue;
                };
                for rb in boxes(data, c.pos, b.end) {
                    // The children of an `iref` are plain boxes: the item the
                    // reference comes from, then the items it points to.
                    let mut rc = Cursor::new(data, rb.start);
                    let from = if version == 0 {
                        rc.u16().map(|v| v as u32)
                    } else {
                        rc.u32()
                    };
                    let Some(from) = from else { continue };
                    let count = rc.u16().unwrap_or(0);
                    let mut to = Vec::new();
                    for _ in 0..count {
                        let id = if version == 0 {
                            rc.u16().map(|v| v as u32)
                        } else {
                            rc.u32()
                        };
                        if let Some(id) = id {
                            to.push(id);
                        }
                    }
                    if &rb.typ == b"thmb" {
                        if let Some(master) = to.first() {
                            thumbs.insert(*master, from);
                        }
                    }
                    if &rb.typ == b"dimg" {
                        dimg.insert(from, to);
                    }
                }
            }
            _ => {}
        }
    }

    if !handler_ok {
        return None;
    }

    let meta = Meta {
        items,
        locations,
        properties,
        associations,
        thumbs,
        dimg,
        idat,
        primary,
        base: 1,
    };
    let base = detect_base(&meta);
    Some(Meta { base, ..meta })
}

/// Item types we recognise. Also used to tell the two `infe` layouts apart.
fn is_item_type(typ: &[u8]) -> bool {
    matches!(
        typ,
        b"hvc1" | b"hvc2" | b"hev1" | b"av01" | b"jpeg" | b"j2k1" | b"mif1" | b"png "
            | b"grid" | b"dimg" | b"Exif" | b"mime" | b"cdsc" | b"thmb" | b"auxl" | b"alpha"
            | b"uri " | b"unkn"
    )
}

/// Item types that hold a picture.
fn is_image_type(typ: &[u8; 4]) -> bool {
    matches!(
        typ,
        b"hvc1" | b"hev1" | b"av01" | b"jpeg" | b"j2k1" | b"mif1" | b"png " | b"grid"
    )
}

/// Concatenate the extents of an item.
fn item_bytes(data: &[u8], loc: &Location, idat: Option<(usize, usize)>) -> Option<Vec<u8>> {
    let base = match loc.method {
        1 => idat.map(|(start, _)| start as u64)? + loc.base,
        _ => loc.base,
    };
    let mut out = Vec::new();
    for (offset, length) in &loc.extents {
        let start = base + offset;
        let end = start + length;
        let slice = data.get(start as usize..end as usize)?;
        out.extend_from_slice(slice);
    }
    Some(out)
}

/// Build an Annex-B HEVC stream: parameter sets first, then the slices.
fn hevc_annexb(hvcc: &HvcC, payload: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(payload.len() + 1024);
    for set in &hvcc.parameter_sets {
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(set);
    }
    let len_size = hvcc.length_size.max(1);
    let mut pos = 0usize;
    while pos + len_size <= payload.len() {
        let mut len = 0usize;
        for i in 0..len_size {
            len = (len << 8) | payload[pos + i] as usize;
        }
        pos += len_size;
        if len == 0 || pos + len > payload.len() {
            break;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&payload[pos..pos + len]);
        pos += len;
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Strip the LEB128 length prefixes of a sequence of OBUs.
fn strip_obb(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut c = Cursor::new(data, 0);
    while c.pos < data.len() {
        let Some(len) = c.leb128() else { break };
        let len = len as usize;
        let Some(end) = c.pos.checked_add(len) else { break };
        if end > data.len() {
            break;
        }
        out.extend_from_slice(&data[c.pos..end]);
        c.pos = end;
    }
    out
}

/// The properties of an `ipco` box.
///
/// The box is a FullBox by the spec, but some encoders leave the
/// version/flags out, so both readings are tried and the one that yields the
/// more meaningful properties wins.
fn parse_ipco(data: &[u8], pb: &BoxRef) -> Vec<Property> {
    let mut best: Vec<Property> = Vec::new();
    for start in [pb.start + 4, pb.start] {
        if start > pb.end {
            continue;
        }
        let props: Vec<Property> = boxes(data, start, pb.end)
            .iter()
            .map(|prop| parse_property(data, prop))
            .collect();
        let known = props.iter().filter(|p| p.kind().is_some()).count();
        let best_known = best.iter().filter(|p| p.kind().is_some()).count();
        if known > best_known {
            best = props;
        }
    }
    best
}

fn parse_property(data: &[u8], b: &BoxRef) -> Property {
    match &b.typ {
        b"ispe" => {
            let mut c = Cursor::new(data, b.start + 4);
            match (c.u32(), c.u32()) {
                (Some(w), Some(h)) => Property::Size(w, h),
                _ => Property::Other,
            }
        }
        b"irot" => {
            // The `irot` property is a plain box: one byte with the angle in
            // counter-clockwise quarter turns.
            match transformative_byte(data, b) {
                Some(angle) => Property::Rotation(((angle & 0x03) as u32) * 90),
                None => Property::Other,
            }
        }
        b"imir" => {
            // The `imir` property is a plain box as well: one byte with the
            // axis of the mirror. An axis of 1 exchanges left and right, an
            // axis of 0 exchanges top and bottom.
            match transformative_byte(data, b) {
                Some(axis) => {
                    if axis & 1 == 1 {
                        Property::Mirror(Mirror::Horizontal)
                    } else {
                        Property::Mirror(Mirror::Vertical)
                    }
                }
                None => Property::Other,
            }
        }
        b"hvcC" => match parse_hvcc(&data[b.start..b.end]) {
            Some(c) => Property::Hevc(c),
            None => Property::Other,
        },
        b"av1C" => Property::Av1(data[b.start..b.end].to_vec()),
        b"grid" => {
            // rows_minus_one, columns_minus_one, output width, output height
            let p = &data[b.start + 4..b.end];
            if p.len() < 10 {
                return Property::Other;
            }
            let rows = p[0] as u32 + 1;
            let cols = p[1] as u32 + 1;
            Property::Grid(rows, cols)
        }
        b"dimg" => {
            // reference_count followed by 16-bit item references
            let p = &data[b.start + 4..b.end];
            if p.len() < 4 {
                return Property::Other;
            }
            let count = u32::from_be_bytes([p[0], p[1], p[2], p[3]]) as usize;
            let mut ids = Vec::new();
            for i in 0..count {
                let off = 4 + i * 2;
                if off + 2 > p.len() {
                    break;
                }
                ids.push(u16::from_be_bytes([p[off], p[off + 1]]) as u32);
            }
            Property::Dimg(ids)
        }
        _ => Property::Other,
    }
}

/// The value of a transformative property (`irot`, `imir`).
///
/// These properties are plain boxes with a one byte payload; a few encoders
/// write them as full boxes, so the version and flags are skipped then.
fn transformative_byte(data: &[u8], b: &BoxRef) -> Option<u8> {
    let payload = data.get(b.start..b.end)?;
    match payload.len() {
        1 => Some(payload[0]),
        5 => Some(payload[4]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A HEIF file that is not a HEIF file must not panic.
    #[test]
    fn garbage_is_not_an_image() {
        assert!(parse(&[0u8; 64]).is_none());
        assert!(parse(b"not a heif file at all").is_none());
    }

    /// The grid shape is derived from the aspect ratio when the file does not
    /// say how the tiles are laid out.
    #[test]
    fn grid_shape_from_aspect_ratio() {
        // 35 tiles in a 5x7 grid of a portrait picture.
        assert_eq!(grid_shape(35, 2324, 3100), (7, 5));
        // 4 tiles in a 2x2 grid.
        assert_eq!(grid_shape(4, 1000, 1000), (2, 2));
    }
}
