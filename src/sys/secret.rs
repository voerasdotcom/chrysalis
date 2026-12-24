//! API keys. Windows encrypts them per user with DPAPI. On Linux only the file's rights protect them, like the keys of most programs there.
use anyhow::{Result, ensure};
use std::{io::ErrorKind, path::{Path, PathBuf}};

fn file(dir: &Path, name: &str) -> Option<PathBuf> {
    let ok = !name.is_empty() && name.bytes().all(|b| b == b'_' || b.is_ascii_lowercase());
    ok.then(|| dir.join("secrets").join(format!("{name}.bin")))
}

pub fn get(dir: &Path, name: &str) -> Option<String> {
    let blob = std::fs::read(file(dir, name)?).ok()?;
    match crypt(&blob, false) {
        Ok(v) => String::from_utf8(v).ok(),
        Err(e) => { log::warn!("Secret {name} cannot be decrypted: {e}"); None }
    }
}

/// An empty value deletes the secret.
pub fn set(dir: &Path, name: &str, value: &str) -> Result<()> {
    let path = file(dir, name);
    ensure!(path.is_some(), "Invalid secret name");
    let path = path.unwrap_or_default();
    if value.is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let blob = crypt(value.as_bytes(), true)?;
    std::fs::create_dir_all(dir.join("secrets"))?;
    let tmp = path.with_extension("tmp");
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::remove_file(&tmp);
        std::io::Write::write_all(&mut std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?, &blob)?;
    }
    #[cfg(not(unix))]
    std::fs::write(&tmp, blob)?;
    Ok(std::fs::rename(tmp, path)?)
}

#[cfg(windows)]
fn crypt(data: &[u8], protect: bool) -> Result<Vec<u8>> {
    use windows::{Win32::{Foundation::{HLOCAL, LocalFree}, Security::Cryptography::*}, core::PCWSTR};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len().try_into()?, pbData: data.as_ptr().cast_mut() };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if protect { CryptProtectData(&input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)? }
        else { CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)? }
        let v = if out.pbData.is_null() { vec![] } else { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        Ok(v)
    }
}
#[cfg(not(windows))]
fn crypt(data: &[u8], _: bool) -> Result<Vec<u8>> { Ok(data.to_vec()) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_cannot_leave_the_directory() {
        let d = tempfile::tempdir().unwrap();
        for bad in ["", "..", "a/b", "a\\b", "A", "a.b", "c:x"] {
            assert!(file(d.path(), bad).is_none() && set(d.path(), bad, "").is_err(), "{bad}");
        }
        assert_eq!(file(d.path(), "igdb_id"), Some(d.path().join("secrets").join("igdb_id.bin")));
    }
    #[test]
    fn empty_value_deletes() {
        let d = tempfile::tempdir().unwrap();
        let p = file(d.path(), "key").unwrap();
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"x").unwrap();
        set(d.path(), "key", "").unwrap();
        assert!(!p.exists());
        set(d.path(), "key", "").unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn round_trip() {
        let d = tempfile::tempdir().unwrap();
        set(d.path(), "key", "héllo").unwrap();
        assert_eq!(get(d.path(), "key").as_deref(), Some("héllo"));
    }
}
