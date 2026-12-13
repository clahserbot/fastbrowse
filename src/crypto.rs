//! Password-based encryption of files and folders.
//!
//! The container is a standard [age](https://age-encryption.org/v1) file in
//! passphrase mode: XChaCha20-Poly1305 for the data (the same cipher that
//! `age` uses), scrypt for the password and a streaming, authenticated
//! envelope that works for files of any size without loading them into
//! memory. The result can be decrypted with any other age implementation
//! (`age -d file.age`).
//!
//! A folder is packed into a tar stream first, so it becomes a single
//! `<name>.tar.age` file. Decrypting it unpacks the folder again — every
//! archive entry is checked, an entry that tries to escape the destination
//! folder aborts the whole extraction.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};

use age::secrecy::SecretString;

/// The extension of an encrypted file.
pub const EXT: &str = "age";

/// The scrypt work factor: 2^17 = 128 MiB of memory per operation.
///
/// age's own default is 18 (256 MiB, ~1 s per file). 17 keeps a bulk run
/// responsive and still clears OWASP's minimum for a memory-hard KDF.
const WORK_FACTOR: u8 = 17;

/// The highest work factor that is accepted while decrypting.
const MAX_WORK_FACTOR: u8 = 22;

/// The shortest password that may be used to encrypt.
pub const MIN_PASSWORD: usize = 8;

/// Everything that can go wrong while encrypting or decrypting.
#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("wrong password or damaged file")]
    WrongPassword,
    #[error("this is not an encrypted file")]
    NotEncrypted,
    #[error("the archive tries to escape the destination folder")]
    UnsafeArchive,
    #[error("{0}")]
    Invalid(String),
}

/// What came out of a decryption.
#[derive(Debug)]
pub struct Decrypted {
    /// The path of the decrypted entry.
    pub path: PathBuf,
    /// Its size in bytes.
    pub bytes: u64,
    /// Whether it is a folder.
    pub is_dir: bool,
}

/// Encrypt `src` into `dst` with `password`.
///
/// The source is never modified and the encrypted file is written with
/// owner-only permissions.
pub fn encrypt(src: &Path, dst: &Path, password: &str) -> Result<u64, CryptoError> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(CryptoError::Invalid(format!(
            "the password needs at least {MIN_PASSWORD} characters"
        )));
    }
    let mut recipient = age::scrypt::Recipient::new(SecretString::from(password.to_string()));
    recipient.set_work_factor(WORK_FACTOR);
    let encryptor = age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))
        .map_err(|e| CryptoError::Invalid(format!("cannot set up the encryption: {e}")))?;

    let file = File::create(dst)?;
    set_mode(&file, 0o600)?;
    let mut writer = encryptor
        .wrap_output(file)
        .map_err(|e| CryptoError::Invalid(format!("cannot start the encryption: {e}")))?;

    let meta = fs::symlink_metadata(src)?;
    if meta.is_dir() {
        let name = src
            .file_name()
            .ok_or_else(|| CryptoError::Invalid("the folder has no name".into()))?;
        let mut tar = tar::Builder::new(&mut writer);
        tar.append_dir_all(name, src)?;
        tar.finish()?;
    } else {
        let mut input = File::open(src)?;
        std::io::copy(&mut input, &mut writer)?;
    }
    writer.finish()?;

    Ok(fs::metadata(dst)?.len())
}

/// Decrypt `src` into `dest_dir` with `password`.
///
/// A name that is already taken is never overwritten: the decrypted entry
/// gets a free name (`photo.jpg` -> `photo (decrypted).jpg`).
pub fn decrypt(src: &Path, dest_dir: &Path, password: &str) -> Result<Decrypted, CryptoError> {
    let mut identity = age::scrypt::Identity::new(SecretString::from(password.to_string()));
    identity.set_max_work_factor(MAX_WORK_FACTOR);

    let input = File::open(src)?;
    let decryptor =
        age::Decryptor::new(BufReader::new(input)).map_err(|_| CryptoError::NotEncrypted)?;
    let reader = decryptor
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .map_err(|_| CryptoError::WrongPassword)?;
    let mut buffered = BufReader::with_capacity(64 * 1024, reader);

    // A tar header carries the "ustar" magic at offset 257: that is how a
    // folder archive is told apart from a single file.
    let is_archive = {
        let head = buffered.fill_buf()?;
        head.len() >= 262 && &head[257..262] == b"ustar"
    };

    let base = output_name(src);
    if is_archive {
        let temp = temp_dir(dest_dir)?;
        if let Err(e) = extract(&mut buffered, &temp) {
            let _ = fs::remove_dir_all(&temp);
            return Err(e);
        }
        // The archive holds the folder with its original name; move it to the
        // name the encrypted file had.
        let mut roots: Vec<PathBuf> = fs::read_dir(&temp)?
            .flatten()
            .map(|e| e.path())
            .collect();
        roots.sort();
        let out = dest_dir.join(free_name(dest_dir, &base));
        let moved = if roots.len() == 1 && roots[0].is_dir() {
            fs::rename(&roots[0], &out)?;
            true
        } else {
            fs::rename(&temp, &out)?;
            false
        };
        if !moved {
            let _ = fs::remove_dir_all(&temp);
        }
        let bytes = dir_size(&out);
        Ok(Decrypted {
            path: out,
            bytes,
            is_dir: true,
        })
    } else {
        let out = dest_dir.join(free_name(dest_dir, &base));
        let temp = temp_file(dest_dir)?;
        let result = (|| -> Result<u64, CryptoError> {
            let mut file = File::create(&temp)?;
            set_mode(&file, 0o600)?;
            std::io::copy(&mut buffered, &mut file)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, &out)?;
            Ok(fs::metadata(&out)?.len())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        Ok(Decrypted {
            path: out,
            bytes: result?,
            is_dir: false,
        })
    }
}

/// The name the decrypted entry gets: the encrypted name without the `.age`
/// extension and without a `.tar` in front of it.
fn output_name(src: &Path) -> String {
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let stem = name.strip_suffix(&format!(".{EXT}")).unwrap_or(&name);
    stem.strip_suffix(".tar").unwrap_or(stem).to_string()
}

/// A name inside `dir` that is not taken yet.
fn free_name(dir: &Path, name: &str) -> String {
    crate::api::mutate::unique_name(dir, name, "decrypted")
}

/// Unpack a tar stream into `dest`.
///
/// Every entry is checked: absolute paths, `..` components and links that
/// point outside the destination abort the extraction. Files are written
/// owner-only.
fn extract<R: Read>(reader: R, dest: &Path) -> Result<(), CryptoError> {
    let mut archive = tar::Archive::new(reader);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        if path.is_absolute()
            || path.components().any(|c| {
                matches!(
                    c,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err(CryptoError::UnsafeArchive);
        }
        let out = dest.join(&path);
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            fs::create_dir_all(&out)?;
            set_dir_mode(&out, 0o700)?;
        } else if kind.is_file() {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut file = File::create(&out)?;
            set_mode(&file, 0o600)?;
            std::io::copy(&mut entry, &mut file)?;
        } else if kind.is_symlink() || kind.is_hard_link() {
            let target = entry.link_name()?.ok_or(CryptoError::UnsafeArchive)?;
            let target = target.into_owned();
            let base = out.parent().unwrap_or(dest);
            let joined = if target.is_absolute() {
                target.clone()
            } else {
                base.join(&target)
            };
            let resolved = normalise(&joined);
            if !resolved.starts_with(dest) {
                return Err(CryptoError::UnsafeArchive);
            }
            if kind.is_symlink() {
                std::os::unix::fs::symlink(&target, &out)?;
            } else {
                fs::hard_link(&resolved, &out)?;
            }
        }
        // Everything else (devices, fifos, sockets) is skipped.
    }
    Ok(())
}

/// Resolve `.` and `..` in a path without touching the file system.
fn normalise(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// A fresh, empty folder inside `dir` for the extraction.
fn temp_dir(dir: &Path) -> Result<PathBuf, CryptoError> {
    for n in 0..1000u32 {
        let path = dir.join(format!(".fastbrowse-decrypt-{}-{n}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => {
                set_dir_mode(&path, 0o700)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(CryptoError::Invalid(
        "cannot create a temporary folder for the extraction".into(),
    ))
}

/// A fresh, empty file inside `dir` for the plaintext.
fn temp_file(dir: &Path) -> Result<PathBuf, CryptoError> {
    for n in 0..1000u32 {
        let path = dir.join(format!(".fastbrowse-decrypt-{}-{n}.part", std::process::id()));
        match File::create(&path) {
            Ok(file) => {
                set_mode(&file, 0o600)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(CryptoError::Invalid(
        "cannot create a temporary file for the decryption".into(),
    ))
}

/// The size of a folder tree.
fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            total += dir_size(&entry.path());
        } else {
            total += meta.len();
        }
    }
    total
}

/// Restrict a file to its owner.
fn set_mode(file: &File, mode: u32) -> Result<(), CryptoError> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    Ok(())
}

/// Restrict a folder to its owner.
fn set_dir_mode(dir: &Path, mode: u32) -> Result<(), CryptoError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmpdir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("fb_crypto_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn encrypts_and_decrypts_a_file() {
        let root = tmpdir("file");
        fs::write(root.join("secret.txt"), b"top secret payload").unwrap();
        let enc = root.join("secret.txt.age");
        let bytes = encrypt(&root.join("secret.txt"), &enc, "correct horse").unwrap();
        assert!(bytes > 0);
        // The plaintext must not be in the encrypted file.
        let raw = fs::read(&enc).unwrap();
        assert!(!raw.windows(7).any(|w| w == b"top sec"));

        let out = decrypt(&enc, &root, "correct horse").unwrap();
        assert!(!out.is_dir);
        assert_eq!(fs::read(&out.path).unwrap(), b"top secret payload");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_a_wrong_password() {
        let root = tmpdir("wrong");
        fs::write(root.join("a.txt"), b"hello").unwrap();
        encrypt(&root.join("a.txt"), &root.join("a.txt.age"), "right password").unwrap();
        let err = decrypt(&root.join("a.txt.age"), &root, "wrong password").unwrap_err();
        assert!(matches!(err, CryptoError::WrongPassword));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_a_short_password() {
        let root = tmpdir("short");
        fs::write(root.join("a.txt"), b"hello").unwrap();
        assert!(encrypt(&root.join("a.txt"), &root.join("a.age"), "abc").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn encrypts_and_decrypts_a_folder() {
        let root = tmpdir("dir");
        fs::create_dir_all(root.join("holiday/day1")).unwrap();
        fs::write(root.join("holiday/day1/a.jpg"), b"jpeg bytes").unwrap();
        fs::write(root.join("holiday/notes.txt"), b"notes").unwrap();
        let enc = root.join("holiday.tar.age");
        encrypt(&root.join("holiday"), &enc, "folder password").unwrap();

        let out = decrypt(&enc, &root, "folder password").unwrap();
        assert!(out.is_dir);
        // The original folder is still there, so the decrypted one gets a free
        // name instead of overwriting it.
        assert_eq!(out.path.file_name().unwrap(), "holiday (decrypted)");
        assert_eq!(
            fs::read(out.path.join("day1/a.jpg")).unwrap(),
            b"jpeg bytes"
        );
        assert_eq!(fs::read(out.path.join("notes.txt")).unwrap(), b"notes");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn never_overwrites_an_existing_entry() {
        let root = tmpdir("clash");
        fs::write(root.join("a.txt"), b"hello").unwrap();
        encrypt(&root.join("a.txt"), &root.join("a.txt.age"), "password123").unwrap();
        let out = decrypt(&root.join("a.txt.age"), &root, "password123").unwrap();
        assert_eq!(out.path.file_name().unwrap(), "a (decrypted).txt");
        assert_eq!(fs::read(root.join("a.txt")).unwrap(), b"hello");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_a_file_that_is_not_encrypted() {
        let root = tmpdir("plain");
        fs::write(root.join("a.txt"), b"hello").unwrap();
        let err = decrypt(&root.join("a.txt"), &root, "password123").unwrap_err();
        assert!(matches!(err, CryptoError::NotEncrypted));
        let _ = fs::remove_dir_all(&root);
    }
}
