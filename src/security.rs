//! Path security: every client supplied path is normalised, canonicalised and
//! verified to live inside the canonical root. Symlinks that escape the root
//! and `../` traversal are rejected on every endpoint.

use std::path::{Component, Path, PathBuf};

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone)]
pub struct Security {
    root: PathBuf,
    /// The server's own cache/index directory when it lives inside the root:
    /// never listed, indexed or reacted to by the watcher.
    ignored: Option<PathBuf>,
}

impl Security {
    pub fn new(root: &Path) -> std::io::Result<Self> {
        let canon = std::fs::canonicalize(root)?;
        Ok(Security {
            root: canon,
            ignored: None,
        })
    }

    /// Like [`Security::new`], but also hides `cache_dir` when it is inside the
    /// root — otherwise the server would index, list and watch its own
    /// thumbnails and SQLite files.
    pub fn with_cache_dir(root: &Path, cache_dir: &Path) -> std::io::Result<Self> {
        let mut sec = Security::new(root)?;
        if let Ok(canon) = std::fs::canonicalize(cache_dir) {
            if canon.starts_with(&sec.root) && canon != sec.root {
                sec.ignored = Some(canon);
            }
        }
        Ok(sec)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolve a client path (relative to root, `/` separated) into a canonical
    /// absolute path that is guaranteed to be inside the root.
    pub fn resolve(&self, rel: &str) -> AppResult<PathBuf> {
        if rel.contains('\0') {
            return Err(AppError::bad("path contains NUL"));
        }
        // Normalise first: reject absolute paths and any `..` component before
        // touching the filesystem.
        let mut joined = self.root.clone();
        for seg in rel.split(['/', '\\']) {
            if seg.is_empty() || seg == "." {
                continue;
            }
            if seg == ".." {
                return Err(AppError::Forbidden);
            }
            let comp = Path::new(seg);
            if comp.components().any(|c| !matches!(c, Component::Normal(_))) {
                return Err(AppError::Forbidden);
            }
            joined.push(seg);
        }
        // `canonicalize` follows symlinks, so a symlink pointing outside the root
        // is caught by the prefix check below.
        let canon = match std::fs::canonicalize(&joined) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(AppError::NotFound(rel.to_string()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                return Err(AppError::Forbidden)
            }
            Err(e) => return Err(AppError::Io(e)),
        };
        if !canon.starts_with(&self.root) {
            return Err(AppError::Forbidden);
        }
        Ok(canon)
    }

    /// Resolve without touching the filesystem for the *final* component. Used
    /// for endpoints that need to report "does not exist" vs "forbidden" and for
    /// watcher events (which already carry canonical absolute paths).
    pub fn check_abs(&self, abs: &Path) -> AppResult<PathBuf> {
        let canon = std::fs::canonicalize(abs)?;
        if !canon.starts_with(&self.root) {
            return Err(AppError::Forbidden);
        }
        Ok(canon)
    }

    /// Resolve a client path into its parent directory and the name inside it.
    ///
    /// The final component is not canonicalised, so a symlink is renamed or
    /// moved as the link itself and not as its target.
    pub fn resolve_parent(&self, rel: &str) -> AppResult<(PathBuf, String)> {
        let trimmed = rel.trim_end_matches('/');
        let (parent_rel, name) = match trimmed.rsplit_once('/') {
            Some((p, n)) => (p, n),
            None => ("", trimmed),
        };
        if name.is_empty() {
            return Err(AppError::bad("the path has no name"));
        }
        if name == "." || name == ".." {
            return Err(AppError::Forbidden);
        }
        if name.contains('/') || name.contains('\\') || name.contains('\0') {
            return Err(AppError::bad("the name must not contain a path separator"));
        }
        let parent = self.resolve(parent_rel)?;
        Ok((parent, name.to_string()))
    }

    /// Convert a canonical absolute path into the client-facing relative form.
    pub fn to_rel(&self, abs: &Path) -> String {
        crate::util::rel_to_string(&self.root, abs)
    }

    pub fn is_inside(&self, abs: &Path) -> bool {
        abs.starts_with(&self.root)
    }

    /// Whether a path belongs to the server's own cache directory.
    pub fn is_ignored(&self, abs: &Path) -> bool {
        self.ignored
            .as_deref()
            .is_some_and(|ig| abs.starts_with(ig))
    }

    /// The ignored cache directory, when it lives inside the root.
    pub fn ignored_dir(&self) -> Option<&Path> {
        self.ignored.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmpdir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("fb_sec_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("sub")).unwrap();
        p
    }

    #[test]
    fn resolves_inside_and_rejects_traversal() {
        let root = tmpdir("trav");
        fs::write(root.join("sub/a.txt"), b"hi").unwrap();
        let sec = Security::new(&root).unwrap();
        assert!(sec.resolve("sub/a.txt").is_ok());
        assert!(sec.resolve("").is_ok());
        assert!(sec.resolve("/sub/a.txt").is_ok());
        assert!(matches!(sec.resolve("../etc/passwd"), Err(AppError::Forbidden)));
        assert!(matches!(sec.resolve("sub/../../etc"), Err(AppError::Forbidden)));
        assert!(matches!(sec.resolve("nope.txt"), Err(AppError::NotFound(_))));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_symlink_escape() {
        let root = tmpdir("sym");
        let outside = std::env::temp_dir().join(format!("fb_out_{}", std::process::id()));
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret"), b"x").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
        let sec = Security::new(&root).unwrap();
        assert!(matches!(sec.resolve("escape/secret"), Err(AppError::Forbidden)));
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }
}
