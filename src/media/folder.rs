//! Folder mosaics: a live 2x2 collage built from the folder's own thumbnails.

use std::path::{Path, PathBuf};

use bytes::Bytes;

use crate::error::{AppError, AppResult};
use crate::lanes::CancelToken;
use crate::media::image::{encode_webp, resize};
use crate::util::{ext_is_media, extension_of, natural_cmp};

/// Pick up to four representative media files for a folder mosaic:
/// a shallow scan first, then a one-level-deep fallback for folders that only
/// contain subdirectories.
pub fn pick_representatives(dir: &Path, limit: usize) -> Vec<PathBuf> {
    let mut files = scan_media(dir, limit);
    if files.is_empty() {
        let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                    .map(|e| e.path())
                    .collect()
            })
            .unwrap_or_default();
        subdirs.sort_by(|a, b| {
            natural_cmp(
                &a.file_name().unwrap_or_default().to_string_lossy(),
                &b.file_name().unwrap_or_default().to_string_lossy(),
            )
        });
        for sub in subdirs.into_iter().take(8) {
            for f in scan_media(&sub, limit) {
                if files.len() >= limit {
                    break;
                }
                files.push(f);
            }
            if files.len() >= limit {
                break;
            }
        }
    }
    files.truncate(limit);
    files
}

fn scan_media(dir: &Path, limit: usize) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| {
                    let p = e.path();
                    let is_file = e.file_type().map(|t| t.is_file()).unwrap_or(false);
                    if !is_file {
                        return None;
                    }
                    let ext = extension_of(&p)?;
                    if ext_is_media(&ext) {
                        Some(p)
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| {
        natural_cmp(
            &a.file_name().unwrap_or_default().to_string_lossy(),
            &b.file_name().unwrap_or_default().to_string_lossy(),
        )
    });
    out.truncate(limit);
    out
}

/// Composite 1-4 WebP tiles into a crisp collage with 2px dividers.
pub fn compose(tiles: &[Bytes], max_side: u32, token: &CancelToken) -> AppResult<Bytes> {
    if tiles.is_empty() {
        return Err(AppError::NotFound("no representative media".into()));
    }
    let mut imgs: Vec<(Vec<u8>, u32, u32)> = Vec::new();
    for t in tiles.iter().take(4) {
        if token.is_cancelled() {
            return Err(AppError::Cancelled);
        }
        let img = image::load_from_memory(t)
            .map_err(|e| AppError::internal(format!("collage tile: {e}")))?
            .into_rgb8();
        let (w, h) = img.dimensions();
        imgs.push((img.into_raw(), w, h));
    }

    if imgs.len() == 1 {
        let (buf, w, h) = imgs.pop().unwrap();
        let (buf, w, h) = resize(buf, w, h, 3, max_side, token)?;
        return Ok(encode_webp(&buf, w, h, 3, 78, 2));
    }

    const GAP: u32 = 2;
    let side = max_side - if max_side > 8 { GAP } else { 0 };
    let cell = (side / 2).max(1);
    let mut canvas = vec![0u8; (max_side * max_side * 3) as usize];
    let cw = max_side;

    let mut place = |buf: Vec<u8>, w: u32, h: u32, x: u32, y: u32, tw: u32, th: u32, token: &CancelToken| -> AppResult<()> {
        // Cover-fit: scale so the tile fills the target box, then centre-crop.
        let scale = (tw as f64 / w as f64).max(th as f64 / h as f64);
        let sw = ((w as f64 * scale).round() as u32).max(tw);
        let sh = ((h as f64 * scale).round() as u32).max(th);
        let (scaled, sw2, sh2) = resize(buf, w, h, 3, sw.max(sh), token)?;
        let _ = (sw2, sh2);
        let ox = ((sw - tw) / 2) as usize;
        let oy = ((sh - th) / 2) as usize;
        // `resize` keeps the aspect ratio based on the longest side, so derive
        // the real scaled dimensions from the requested maximum.
        let longest = w.max(h) as f64;
        let ratio = (sw.max(sh) as f64 / longest).min(scale.max(1.0));
        let (rw, rh) = (
            ((w as f64 * ratio).round() as usize).max(1),
            ((h as f64 * ratio).round() as usize).max(1),
        );
        let (rw, rh) = if (rw, rh) == (sw as usize, sh as usize) {
            (sw as usize, sh as usize)
        } else {
            (rw.min(sw as usize), rh.min(sh as usize))
        };
        for row in 0..th as usize {
            let sy = oy.min(rh.saturating_sub(1)) + row;
            if sy >= rh {
                break;
            }
            let dy = y as usize + row;
            if dy >= cw as usize {
                break;
            }
            let span = (tw as usize).min(rw.saturating_sub(ox.min(rw.saturating_sub(1))));
            let src_start = (sy * rw + ox.min(rw.saturating_sub(1))) * 3;
            let dst_start = (dy * cw as usize + x as usize) * 3;
            if src_start + span * 3 <= scaled.len() && dst_start + span * 3 <= canvas.len() {
                canvas[dst_start..dst_start + span * 3]
                    .copy_from_slice(&scaled[src_start..src_start + span * 3]);
            }
        }
        Ok(())
    };

    match imgs.len() {
        2 => {
            let (b, w, h) = imgs.remove(0);
            place(b, w, h, 0, 0, cell, max_side, token)?;
            let (b, w, h) = imgs.remove(0);
            place(b, w, h, cell + GAP, 0, cell, max_side, token)?;
        }
        3 => {
            let (b, w, h) = imgs.remove(0);
            place(b, w, h, 0, 0, cell, max_side, token)?;
            let (b, w, h) = imgs.remove(0);
            place(b, w, h, cell + GAP, 0, cell, cell, token)?;
            let (b, w, h) = imgs.remove(0);
            place(b, w, h, cell + GAP, cell + GAP, cell, cell, token)?;
        }
        _ => {
            let mut it = imgs.into_iter();
            let mut idx = 0;
            while let Some((b, w, h)) = it.next() {
                let x = if idx % 2 == 0 { 0 } else { cell + GAP };
                let y = if idx < 2 { 0 } else { cell + GAP };
                place(b, w, h, x, y, cell, cell, token)?;
                idx += 1;
            }
        }
    }
    Ok(encode_webp(&canvas, cw, cw, 3, 78, 2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::image::encode_webp;

    #[test]
    fn picks_media_then_falls_back_to_subfolders() {
        let dir = std::env::temp_dir().join(format!("fb_folder_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.jpg"), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.join("sub/b.png"), b"x").unwrap();
        let shallow = pick_representatives(&dir, 4);
        assert_eq!(shallow.len(), 1);
        assert!(shallow[0].ends_with("a.jpg"));

        let only_sub = dir.join("only");
        std::fs::create_dir_all(only_sub.join("deep")).unwrap();
        std::fs::write(only_sub.join("deep/c.mov"), b"x").unwrap();
        let deep = pick_representatives(&only_sub, 4);
        assert_eq!(deep.len(), 1);
        assert!(deep[0].ends_with("c.mov"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn composes_single_and_grid() {
        let tile = encode_webp(&vec![200u8; 64 * 48 * 3], 64, 48, 3, 70, 2);
        let one = compose(&[tile.clone()], 240, &CancelToken::new()).unwrap();
        assert_eq!(&one[..4], b"RIFF");
        let four = compose(&[tile.clone(), tile.clone(), tile.clone(), tile.clone()], 240, &CancelToken::new()).unwrap();
        assert_eq!(&four[..4], b"RIFF");
        let dims = image::load_from_memory(&four).unwrap();
        assert_eq!(dims.width(), 240);
        assert_eq!(dims.height(), 240);
    }
}
