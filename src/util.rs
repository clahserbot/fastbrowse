//! Shared helpers: media classification, natural sort, formatting, small path utilities.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// Coarse media classification used by the index, the API and the thumbnail engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Image,
    Heic,
    Raw,
    Video,
    Audio,
    Pdf,
    Markdown,
    Text,
    Code,
    Archive,
    Other,
}

impl MediaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MediaKind::Image => "image",
            MediaKind::Heic => "heic",
            MediaKind::Raw => "raw",
            MediaKind::Video => "video",
            MediaKind::Audio => "audio",
            MediaKind::Pdf => "pdf",
            MediaKind::Markdown => "markdown",
            MediaKind::Text => "text",
            MediaKind::Code => "code",
            MediaKind::Archive => "archive",
            MediaKind::Other => "other",
        }
    }

    pub fn parse(s: &str) -> MediaKind {
        match s {
            "image" => MediaKind::Image,
            "heic" => MediaKind::Heic,
            "raw" => MediaKind::Raw,
            "video" => MediaKind::Video,
            "audio" => MediaKind::Audio,
            "pdf" => MediaKind::Pdf,
            "markdown" => MediaKind::Markdown,
            "text" => MediaKind::Text,
            "code" => MediaKind::Code,
            "archive" => MediaKind::Archive,
            _ => MediaKind::Other,
        }
    }

    /// Classify by lowercase file extension (without the dot).
    pub fn from_ext(ext: &str) -> MediaKind {
        match ext {
            "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "tiff" | "tif" | "avif" | "svg"
            | "ico" | "jxl" => MediaKind::Image,
            "heic" | "heif" | "hif" => MediaKind::Heic,
            "dng" | "cr2" | "cr3" | "nef" | "nrw" | "arw" | "srf" | "sr2" | "raf" | "orf" | "rw2"
            | "pef" | "srw" | "raw" | "3fr" | "erf" | "mrw" | "mos" | "x3f" => MediaKind::Raw,
            "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "flv" | "wmv" | "3gp" | "ts"
            | "mts" | "m2ts" | "ogv" | "vob" | "mpg" | "mpeg" | "m2v" | "divx" | "asf" => {
                MediaKind::Video
            }
            "mp3" | "m4a" | "flac" | "wav" | "ogg" | "opus" | "aac" | "wma" | "aiff" | "aif"
            | "ape" | "alac" | "mid" | "midi" => MediaKind::Audio,
            "pdf" => MediaKind::Pdf,
            "md" | "markdown" | "mdx" => MediaKind::Markdown,
            "txt" | "log" | "csv" | "tsv" | "json" | "yaml" | "yml" | "toml" | "xml"
            | "ini" | "conf" | "cfg" | "env" => MediaKind::Text,
            "rs" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "c" | "h"
            | "cpp" | "hpp" | "cc" | "cxx" | "hh" | "sh" | "bash" | "zsh" | "fish" | "sql"
            | "html" | "htm" | "css" | "scss" | "less" | "java" | "kt" | "kts" | "swift"
            | "rb" | "php" | "pl" | "lua" | "r" | "dart" | "vue" | "svelte" | "ex" | "exs"
            | "erl" | "hs" | "scala" | "clj" | "zig" | "nim" | "v" | "cs" | "m" | "mm"
            | "gradle" | "dockerfile" | "makefile" | "mk" | "cmake" | "proto" | "graphql"
            | "tf" | "vim" | "el" => MediaKind::Code,
            "zip" | "tar" | "gz" | "tgz" | "bz2" | "tbz2" | "xz" | "txz" | "7z" | "rar"
            | "zst" | "lz4" | "tar.gz" => MediaKind::Archive,
            _ => MediaKind::Other,
        }
    }

    pub fn from_path(p: &Path) -> MediaKind {
        match extension_of(p).as_deref() {
            Some(ext) => MediaKind::from_ext(ext),
            None => MediaKind::Other,
        }
    }

    pub fn is_image(self) -> bool {
        matches!(self, MediaKind::Image | MediaKind::Heic | MediaKind::Raw)
    }

    pub fn is_video(self) -> bool {
        matches!(self, MediaKind::Video)
    }

    pub fn is_audio(self) -> bool {
        matches!(self, MediaKind::Audio)
    }
}

/// Lowercase extension without the leading dot. Handles the `.tar.gz` compound form.
pub fn extension_of(p: &Path) -> Option<String> {
    let name = p.file_name()?.to_string_lossy().to_ascii_lowercase();
    if name.ends_with(".tar.gz") {
        return Some("tar.gz".to_string());
    }
    if name.ends_with(".tar.bz2") {
        return Some("tar.bz2".to_string());
    }
    if name.ends_with(".tar.xz") {
        return Some("tar.xz".to_string());
    }
    if name.ends_with(".tar.zst") {
        return Some("tar.zst".to_string());
    }
    name.rsplit_once('.').map(|(_, e)| e.to_string())
}

/// `true` when the extension (already lowercase) denotes a still image or video.
pub fn ext_is_media(ext: &str) -> bool {
    MediaKind::from_ext(ext).is_image() || MediaKind::from_ext(ext).is_video()
}

/// Lowercase stem of a file name (everything before the last dot).
pub fn stem_of(p: &Path) -> String {
    p.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Relative path as a `/`-separated string ("" for the root itself).
pub fn rel_to_string(root: &Path, abs: &Path) -> String {
    match abs.strip_prefix(root) {
        Ok(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => abs.to_string_lossy().to_string(),
    }
}

pub fn join_rel(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_string()
    } else {
        format!("{}/{}", rel.trim_end_matches('/'), name)
    }
}

pub fn parent_rel(rel: &str) -> Option<String> {
    let trimmed = rel.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rsplit_once('/') {
        Some((p, _)) => Some(p.to_string()),
        None => Some(String::new()),
    }
}

/// Split a relative path into its segments, skipping empties.
pub fn segments(rel: &str) -> Vec<String> {
    rel.split('/')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

/// Fast-path MIME for raw file streaming. Falls back to extension guessing.
pub fn mime_for(p: &Path) -> String {
    let ext = extension_of(p).unwrap_or_default();
    let custom = match ext.as_str() {
        "heic" | "heif" | "hif" => Some("image/heic"),
        "jxl" => Some("image/jxl"),
        "avif" => Some("image/avif"),
        "mkv" => Some("video/x-matroska"),
        "mov" => Some("video/quicktime"),
        "ts" | "mts" | "m2ts" => Some("video/mp2t"),
        "flac" => Some("audio/flac"),
        "opus" => Some("audio/ogg"),
        "md" | "markdown" => Some("text/markdown; charset=utf-8"),
        "rs" | "go" | "c" | "h" | "cpp" | "hpp" | "py" | "tsx" | "js" | "jsx"
        | "java" | "kt" | "swift" | "rb" | "php" | "sql" | "sh" | "yaml" | "yml" | "toml"
        | "ini" | "conf" | "log" | "csv" | "env" => Some("text/plain; charset=utf-8"),
        "json" => Some("application/json; charset=utf-8"),
        "xml" => Some("application/xml; charset=utf-8"),
        "html" | "htm" => Some("text/html; charset=utf-8"),
        "css" => Some("text/css; charset=utf-8"),
        "svg" => Some("image/svg+xml"),
        "wasm" => Some("application/wasm"),
        "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" | "orf" | "rw2" | "pef" | "srw" => {
            Some("application/octet-stream")
        }
        _ => None,
    };
    if let Some(m) = custom {
        return m.to_string();
    }
    mime_guess::from_path(p)
        .first_or_octet_stream()
        .essence_str()
        .to_string()
}

/// Percent-encode a filename for `Content-Disposition: filename*=UTF-8''…`.
pub fn percent_encode(s: &str) -> String {
    const KEEP: &[u8] = b"-_.~";
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || KEEP.contains(b) {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn mtime_ns_of(meta: &std::fs::Metadata) -> i64 {
    use std::os::unix::fs::MetadataExt;
    meta.mtime() * 1_000_000_000 + meta.mtime_nsec()
}

/// Version token used for immutable browser caching: `<mtime_ns>_<size>`.
pub fn version_token(meta: &std::fs::Metadata) -> String {
    format!("{}_{}", mtime_ns_of(meta), meta.len())
}

/// Natural (human) ordering: "IMG_2" < "IMG_10". Case-insensitive first, then
/// case-sensitive as a stable tie breaker.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    natural_tokens_cmp(&natural_tokens(a), a, &natural_tokens(b), b)
}

/// One token of a name for natural ordering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NaturalToken {
    /// A run of digits: the significant digits plus the number of leading zeros.
    Digits { sig: Vec<u8>, zeros: u32 },
    /// A run of non-digits, lower-cased.
    Text(Vec<u8>),
}

/// Split a name into natural-order tokens.
///
/// Tokenising once and comparing the tokens is ~10x faster than re-walking both
/// names on every comparison, which is what a 50 000-entry directory needs
/// (800 000 comparisons).
pub fn natural_tokens(name: &str) -> Vec<NaturalToken> {
    let b = name.as_bytes();
    let mut out = Vec::with_capacity(4);
    let mut i = 0;
    while i < b.len() {
        let start = i;
        if b[i].is_ascii_digit() {
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let run = &b[start..i];
            let sig_start = run.iter().take_while(|c| **c == b'0').count();
            out.push(NaturalToken::Digits {
                sig: run[sig_start..].to_vec(),
                zeros: sig_start as u32,
            });
        } else {
            while i < b.len() && !b[i].is_ascii_digit() {
                i += 1;
            }
            out.push(NaturalToken::Text(
                b[start..i].iter().map(|c| c.to_ascii_lowercase()).collect(),
            ));
        }
    }
    out
}

/// Ordering over pre-tokenised names; identical to [`natural_cmp`].
pub fn natural_tokens_cmp(
    a: &[NaturalToken],
    a_raw: &str,
    b: &[NaturalToken],
    b_raw: &str,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    for (ta, tb) in a.iter().zip(b.iter()) {
        let ord = match (ta, tb) {
            (
                NaturalToken::Digits { sig: sa, zeros: za },
                NaturalToken::Digits { sig: sb, zeros: zb },
            ) => sa
                .len()
                .cmp(&sb.len())
                .then_with(|| sa.cmp(sb))
                // Same value: fewer leading zeros first ("2" before "02").
                .then_with(|| zb.cmp(za)),
            (NaturalToken::Text(x), NaturalToken::Text(y)) => x.cmp(y),
            // Digits sort before letters so "2 apples" < "apples".
            (NaturalToken::Digits { .. }, NaturalToken::Text(_)) => Ordering::Less,
            (NaturalToken::Text(_), NaturalToken::Digits { .. }) => Ordering::Greater,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    match a.len().cmp(&b.len()) {
        // Case only breaks ties between otherwise equal names.
        Ordering::Equal => a_raw.cmp(b_raw),
        other => other,
    }
}

/// Case-insensitive "contains" used for client-side filtering.
pub fn contains_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// Cheap fuzzy match used by the search index fallback: all chars of `needle`
/// appear in order in `haystack` (case-insensitive). Returns a score (higher is
/// better) or `None`.
pub fn fuzzy_score(haystack: &str, needle: &str) -> Option<i32> {
    if needle.is_empty() {
        return Some(0);
    }
    let h: Vec<char> = haystack.chars().flat_map(|c| c.to_lowercase()).collect();
    let n: Vec<char> = needle.chars().flat_map(|c| c.to_lowercase()).collect();
    let mut hi = 0usize;
    let mut score = 0i32;
    let mut last_match: Option<usize> = None;
    for nc in &n {
        let mut found = None;
        while hi < h.len() {
            if h[hi] == *nc {
                found = Some(hi);
                hi += 1;
                break;
            }
            hi += 1;
        }
        let idx = found?;
        if let Some(prev) = last_match {
            if idx == prev + 1 {
                score += 8;
            }
        }
        if idx == 0 || !h[idx - 1].is_alphanumeric() {
            score += 6;
        }
        score -= (idx as i32) / 8;
        last_match = Some(idx);
    }
    // Substring bonus.
    let hs: String = h.iter().collect();
    let ns: String = n.iter().collect();
    if hs.contains(&ns) {
        score += 30;
    }
    if hs == ns {
        score += 40;
    }
    Some(score)
}

pub fn path_buf_from_rel(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for seg in segments(rel) {
        p.push(seg);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn natural_order_sorts_numbers_numerically() {
        assert_eq!(natural_cmp("IMG_2", "IMG_10"), Ordering::Less);
        assert_eq!(natural_cmp("IMG_10", "IMG_9"), Ordering::Greater);
        assert_eq!(natural_cmp("a", "a"), Ordering::Equal);
        assert_eq!(natural_cmp("file1", "file1a"), Ordering::Less);
        assert_eq!(natural_cmp("2 apples", "apples"), Ordering::Less);
        assert_eq!(natural_cmp("IMG_02", "IMG_2"), Ordering::Less);
        // Case-insensitive first: "B" sorts after "a" …
        assert_eq!(natural_cmp("B", "a"), Ordering::Greater);
        // … and case only breaks ties between otherwise equal names.
        assert_eq!(natural_cmp("A", "a"), Ordering::Less);
    }

    /// The original byte-walking comparison, kept as the oracle for the
    /// tokenised key that `sort_entries` now uses.
    fn legacy_natural_cmp(a: &str, b: &str) -> Ordering {
        let (mut ia, mut ib) = (a.as_bytes(), b.as_bytes());
        let mut tie = Ordering::Equal;
        loop {
            let da = ia.first().map(|c| c.is_ascii_digit()).unwrap_or(false);
            let db = ib.first().map(|c| c.is_ascii_digit()).unwrap_or(false);
            if ia.is_empty() || ib.is_empty() {
                break;
            }
            if da && db {
                let na = ia.iter().take_while(|c| c.is_ascii_digit()).count();
                let nb = ib.iter().take_while(|c| c.is_ascii_digit()).count();
                let sa = &ia[..na];
                let sb = &ib[..nb];
                let ta = sa.iter().skip_while(|c| **c == b'0').collect::<Vec<_>>();
                let tb = sb.iter().skip_while(|c| **c == b'0').collect::<Vec<_>>();
                let ord = ta
                    .len()
                    .cmp(&tb.len())
                    .then_with(|| ta.cmp(&tb))
                    .then_with(|| nb.cmp(&na));
                if ord != Ordering::Equal {
                    return ord;
                }
                ia = &ia[na..];
                ib = &ib[nb..];
            } else if da != db {
                return if da { Ordering::Less } else { Ordering::Greater };
            } else {
                let na = ia.iter().take_while(|c| !c.is_ascii_digit()).count();
                let nb = ib.iter().take_while(|c| !c.is_ascii_digit()).count();
                let sa = &ia[..na];
                let sb = &ib[..nb];
                for (ca, cb) in sa.iter().zip(sb.iter()) {
                    let (la, lb) = (ca.to_ascii_lowercase(), cb.to_ascii_lowercase());
                    if la != lb {
                        return la.cmp(&lb);
                    }
                    if tie == Ordering::Equal && ca != cb {
                        tie = ca.cmp(cb);
                    }
                }
                if sa.len() != sb.len() {
                    return sa.len().cmp(&sb.len());
                }
                ia = &ia[na..];
                ib = &ib[nb..];
            }
        }
        if ia.is_empty() && !ib.is_empty() {
            return Ordering::Less;
        }
        if !ia.is_empty() && ib.is_empty() {
            return Ordering::Greater;
        }
        tie
    }

    /// The tokenised key must reproduce the original comparison exactly,
    /// including the leading-zero and case tie breakers, for every pair.
    #[test]
    fn natural_tokens_match_natural_cmp() {
        let names = [
            "", "a", "A", "ab", "aB", "IMG_1", "IMG_01", "IMG_001", "IMG_10", "IMG_9",
            "IMG_2.jpg", "IMG_2.JPG", "IMG_20", "IMG_2a", "IMG_2_", "2 apples", "apples",
            "10", "010", "0", "00", "1.2.3", "1.10.3", "v1.9", "v1.10", "x-0-y", "x-y",
            "\u{e9}t\u{e9}", "2024-01-02", "2024-1-2", "z", "Z", "zz", "z9z", "z10z",
        ];
        let keyed: Vec<(Vec<NaturalToken>, &str)> =
            names.iter().map(|n| (natural_tokens(n), *n)).collect();
        for (ka, na) in &keyed {
            for (kb, nb) in &keyed {
                assert_eq!(
                    natural_tokens_cmp(ka, na, kb, nb),
                    legacy_natural_cmp(na, nb),
                    "{na:?} vs {nb:?}"
                );
            }
        }
        // Antisymmetry + transitivity on the key path.
        for a in names {
            for b in names {
                for c in names {
                    let ab = natural_tokens_cmp(&natural_tokens(a), a, &natural_tokens(b), b);
                    let bc = natural_tokens_cmp(&natural_tokens(b), b, &natural_tokens(c), c);
                    let ac = natural_tokens_cmp(&natural_tokens(a), a, &natural_tokens(c), c);
                    assert_eq!(
                        ab.reverse(),
                        natural_tokens_cmp(&natural_tokens(b), b, &natural_tokens(a), a)
                    );
                    if ab != Ordering::Greater && bc != Ordering::Greater {
                        assert_ne!(ac, Ordering::Greater, "{a:?} <= {b:?} <= {c:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn kinds_are_classified() {
        assert_eq!(MediaKind::from_ext("heic"), MediaKind::Heic);
        assert_eq!(MediaKind::from_ext("cr3"), MediaKind::Raw);
        assert_eq!(MediaKind::from_ext("mkv"), MediaKind::Video);
        assert_eq!(MediaKind::from_ext("rs"), MediaKind::Code);
        assert_eq!(MediaKind::from_ext("tar.gz"), MediaKind::Archive);
        assert!(MediaKind::from_ext("jpg").is_image());
    }

    #[test]
    fn rel_helpers() {
        assert_eq!(join_rel("", "a"), "a");
        assert_eq!(join_rel("a/b", "c"), "a/b/c");
        assert_eq!(parent_rel("a/b/c").as_deref(), Some("a/b"));
        assert_eq!(parent_rel("a").as_deref(), Some(""));
        assert_eq!(parent_rel(""), None);
    }

    #[test]
    fn fuzzy_matches_subsequences() {
        assert!(fuzzy_score("Vacation Photos 2024", "vac24").is_some());
        assert!(fuzzy_score("abc", "acb").is_none());
        assert!(fuzzy_score("abc", "abc").unwrap() > fuzzy_score("abc", "ac").unwrap());
    }
}
