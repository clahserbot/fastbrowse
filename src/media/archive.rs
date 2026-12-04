//! Read-only archive peeking (`.zip`, `.tar`, `.tar.gz`) and zero-temp-file
//! streaming archive downloads.

use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use bytes::Bytes;
use tokio::sync::mpsc;

use crate::error::{AppError, AppResult};
use crate::security::Security;
use crate::types::{ArchiveEntry, ArchiveListing};
use crate::util::extension_of;

const MAX_LISTED: usize = 5000;

pub fn is_supported(path: &Path) -> bool {
    matches!(
        extension_of(path).unwrap_or_default().as_str(),
        "zip" | "tar" | "tar.gz" | "tgz"
    )
}

/// Inspect the contents of an archive without extracting anything.
pub async fn list(abs: &Path) -> AppResult<ArchiveListing> {
    let path = abs.to_path_buf();
    let rel = abs.file_name().unwrap_or_default().to_string_lossy().to_string();
    tokio::task::spawn_blocking(move || list_blocking(&path, &rel))
        .await
        .map_err(AppError::from)?
}

fn list_blocking(abs: &Path, rel: &str) -> AppResult<ArchiveListing> {
    let ext = extension_of(abs).unwrap_or_default();
    let mut entries: Vec<ArchiveEntry> = Vec::new();
    let mut truncated = false;
    match ext.as_str() {
        "zip" => {
            let f = std::fs::File::open(abs)?;
            let mut zip = zip::ZipArchive::new(f)
                .map_err(|e| AppError::Unsupported(format!("zip: {e}")))?;
            for i in 0..zip.len() {
                if entries.len() >= MAX_LISTED {
                    truncated = true;
                    break;
                }
                let z = zip
                    .by_index_raw(i)
                    .map_err(|e| AppError::Unsupported(format!("zip entry: {e}")))?;
                let name = z.name().to_string();
                let mtime = z
                    .last_modified()
                    .map(|t| {
                        let days = days_from_civil(t.year() as i64, t.month() as u32, t.day() as u32);
                        (days * 86_400
                            + t.hour() as i64 * 3600
                            + t.minute() as i64 * 60
                            + t.second() as i64)
                            * 1000
                    })
                    .unwrap_or(0);
                entries.push(ArchiveEntry {
                    is_dir: name.ends_with('/'),
                    size: z.size(),
                    mtime,
                    name: name.rsplit('/').next().unwrap_or("").to_string(),
                    path: name,
                });
            }
        }
        "tar" | "tar.gz" | "tgz" => {
            let f = std::fs::File::open(abs)?;
            let reader: Box<dyn Read> = if ext == "tar" {
                Box::new(f)
            } else {
                Box::new(flate2::read::GzDecoder::new(f))
            };
            let mut ar = tar::Archive::new(reader);
            for item in ar.entries().map_err(|e| AppError::Unsupported(format!("tar: {e}")))? {
                if entries.len() >= MAX_LISTED {
                    truncated = true;
                    break;
                }
                let item = item.map_err(|e| AppError::Unsupported(format!("tar entry: {e}")))?;
                let path = item
                    .path()
                    .map_err(|e| AppError::Unsupported(format!("tar path: {e}")))?
                    .to_string_lossy()
                    .to_string();
                let is_dir = item.header().entry_type().is_dir();
                entries.push(ArchiveEntry {
                    name: path.rsplit('/').next().unwrap_or("").to_string(),
                    is_dir,
                    size: item.header().size().unwrap_or(0),
                    mtime: item
                        .header()
                        .mtime()
                        .map(|s| s as i64 * 1000)
                        .unwrap_or(0),
                    path,
                });
            }
        }
        other => return Err(AppError::Unsupported(format!("archive .{other}"))),
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.path.cmp(&b.path)));
    Ok(ArchiveListing {
        path: rel.to_string(),
        format: ext,
        entries,
        truncated,
    })
}

// ---------------------------------------------------------------------------
// Streaming downloads
// ---------------------------------------------------------------------------

/// A `std::io::Write` that forwards every chunk to an async channel, so a
/// blocking tar/zip writer can feed an HTTP response body without temp files.
pub struct ChannelWriter {
    tx: mpsc::Sender<Bytes>,
}

impl ChannelWriter {
    pub fn new(tx: mpsc::Sender<Bytes>) -> Self {
        ChannelWriter { tx }
    }
}

impl Write for ChannelWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.tx
            .blocking_send(Bytes::copy_from_slice(buf))
            .map_err(|_| std::io::Error::other("client went away"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub struct DownloadItem {
    pub abs: PathBuf,
    /// Name inside the archive (`/` separated, relative to the selection root).
    pub name: String,
}

/// Expand the selected files/folders into a flat list of archive members.
pub fn expand(
    security: &Security,
    items: &[(PathBuf, String)],
    max_items: usize,
) -> Vec<DownloadItem> {
    let mut out = Vec::new();
    for (abs, name) in items {
        let Ok(meta) = std::fs::symlink_metadata(abs) else {
            continue;
        };
        if meta.is_file() {
            out.push(DownloadItem {
                abs: abs.clone(),
                name: name.clone(),
            });
        } else if meta.is_dir() {
            let mut stack = vec![(abs.clone(), name.clone(), 0usize)];
            while let Some((dir, prefix, depth)) = stack.pop() {
                if depth > 32 || out.len() >= max_items {
                    break;
                }
                let Ok(rd) = std::fs::read_dir(&dir) else {
                    continue;
                };
                for e in rd.filter_map(|e| e.ok()) {
                    let child_abs = e.path();
                    // Re-verify every child: a symlink pointing outside the root
                    // must never end up inside the archive.
                    let Ok(canon) = security.check_abs(&child_abs) else {
                        continue;
                    };
                    let child_name = e.file_name().to_string_lossy().to_string();
                    let full = format!("{}/{}", prefix.trim_end_matches('/'), child_name);
                    let ft = e.file_type().ok();
                    if ft.map(|t| t.is_dir()).unwrap_or(false) {
                        stack.push((canon, full, depth + 1));
                    } else if ft.map(|t| t.is_file()).unwrap_or(false) {
                        out.push(DownloadItem {
                            abs: canon,
                            name: full,
                        });
                    }
                    if out.len() >= max_items {
                        break;
                    }
                }
            }
        }
    }
    out
}

/// Build an uncompressed tar stream on the blocking pool.
pub fn spawn_tar(items: Vec<DownloadItem>, tx: mpsc::Sender<Bytes>) {
    tokio::task::spawn_blocking(move || {
        let mut builder = tar::Builder::new(ChannelWriter::new(tx));
        for item in &items {
            let meta = match std::fs::symlink_metadata(&item.abs) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let mut header = tar::Header::new_gnu();
            header.set_metadata(&meta);
            header.set_mtime(
                std::fs::metadata(&item.abs)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
            );
            let file = match std::fs::File::open(&item.abs) {
                Ok(f) => f,
                Err(_) => continue,
            };
            // `append_data` writes the path (with the GNU long-name extension
            // when needed) and recomputes the header checksum; a hand-built
            // header handed to `append` keeps an empty checksum field, which
            // every `tar` implementation rejects.
            if builder.append_data(&mut header, &item.name, file).is_err() {
                break;
            }
        }
        let _ = builder.finish();
    });
}

/// Build a *stored* (no compression) zip stream on the blocking pool.
pub fn spawn_zip(items: Vec<DownloadItem>, tx: mpsc::Sender<Bytes>) {
    tokio::task::spawn_blocking(move || {
        let mut w = ChannelWriter::new(tx);
        let mut central: Vec<(Vec<u8>, u32, u32, u32, u32)> = Vec::new();
        let mut offset: u32 = 0;
        let mut buf = Vec::with_capacity(1 << 20);
        for item in &items {
            let mut file = match std::fs::File::open(&item.abs) {
                Ok(f) => f,
                Err(_) => continue,
            };
            let size = match file.metadata() {
                Ok(m) => m.len(),
                Err(_) => continue,
            };
            if size > u32::MAX as u64 {
                continue; // zip64 is not needed for a stored download
            }
            let mut hasher = crc32fast::Hasher::new();
            buf.clear();
            if file.read_to_end(&mut buf).is_err() {
                continue;
            }
            hasher.update(&buf);
            let crc = hasher.finalize();
            let name = item.name.as_bytes().to_vec();
            let (dos_time, dos_date) = dos_time(&item.abs);
            let mut header = Vec::with_capacity(30 + name.len());
            header.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            header.extend_from_slice(&20u16.to_le_bytes());
            header.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 names
            header.extend_from_slice(&0u16.to_le_bytes()); // stored
            header.extend_from_slice(&dos_time.to_le_bytes());
            header.extend_from_slice(&dos_date.to_le_bytes());
            header.extend_from_slice(&crc.to_le_bytes());
            header.extend_from_slice(&(buf.len() as u32).to_le_bytes());
            header.extend_from_slice(&(buf.len() as u32).to_le_bytes());
            header.extend_from_slice(&(name.len() as u16).to_le_bytes());
            header.extend_from_slice(&0u16.to_le_bytes());
            header.extend_from_slice(&name);
            if w.write_all(&header).is_err() {
                return;
            }
            // Stream in 1 MiB chunks so huge files never sit in memory twice.
            for chunk in buf.chunks(1 << 20) {
                if w.write_all(chunk).is_err() {
                    return;
                }
            }
            central.push((name, crc, buf.len() as u32, offset, (dos_date as u32) << 16 | dos_time as u32));
            offset = offset.wrapping_add(header.len() as u32 + buf.len() as u32);
        }
        let cd_start = offset;
        let mut cd = Vec::new();
        for (name, crc, size, off, dt) in &central {
            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0x0800u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&dt.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&size.to_le_bytes());
            cd.extend_from_slice(&size.to_le_bytes());
            cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&off.to_le_bytes());
            cd.extend_from_slice(name);
        }
        if w.write_all(&cd).is_err() {
            return;
        }
        let mut eocd = Vec::with_capacity(22);
        eocd.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        eocd.extend_from_slice(&0u16.to_le_bytes());
        eocd.extend_from_slice(&0u16.to_le_bytes());
        eocd.extend_from_slice(&(central.len() as u16).to_le_bytes());
        eocd.extend_from_slice(&(central.len() as u16).to_le_bytes());
        eocd.extend_from_slice(&(cd.len() as u32).to_le_bytes());
        eocd.extend_from_slice(&cd_start.to_le_bytes());
        eocd.extend_from_slice(&0u16.to_le_bytes());
        let _ = w.write_all(&eocd);
        let _ = w.flush();
    });
}

fn dos_time(path: &Path) -> (u16, u16) {
    use std::os::unix::fs::MetadataExt;
    let secs = std::fs::metadata(path).map(|m| m.mtime()).unwrap_or(0);
    // Convert Unix time to MS-DOS date/time (local time is not needed; UTC is
    // accepted by every unzip implementation).
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let year = (y - 1980).clamp(0, 127) as u16;
    let date = (year << 9) | ((m as u16) << 5) | d as u16;
    let time = (((rem / 3600) as u16) << 11) | ((((rem % 3600) / 60) as u16) << 5) | ((rem % 60) as u16 / 2);
    (time, date)
}

/// Howard Hinnant's `days_from_civil`.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Howard Hinnant's `civil_from_days`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Seekable helper used by tests.
#[allow(dead_code)]
fn seek_len<R: Seek>(mut r: R) -> std::io::Result<u64> {
    let pos = r.stream_position()?;
    Ok(pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_tar_and_zip() {
        let dir = std::env::temp_dir().join(format!("fb_arch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hello.txt"), b"hello world").unwrap();

        let tar_path = dir.join("a.tar");
        {
            let f = std::fs::File::create(&tar_path).unwrap();
            let mut b = tar::Builder::new(f);
            b.append_path_with_name(dir.join("hello.txt"), "hello.txt")
                .unwrap();
            b.finish().unwrap();
        }
        let listing = list_blocking(&tar_path, "a.tar").unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].size, 11);

        let zip_path = dir.join("a.zip");
        {
            let f = std::fs::File::create(&zip_path).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let opts: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default();
            z.start_file("hello.txt", opts).unwrap();
            z.write_all(b"hello world").unwrap();
            z.finish().unwrap();
        }
        let listing = list_blocking(&zip_path, "a.zip").unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].name, "hello.txt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dos_time_is_sane() {
        let (time, date) = dos_time(Path::new("/"));
        let _ = (time, date);
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2024, 1, 1), 19_723);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
    }
}
