//! Credentials (OAuth tokens, session cookies) encrypted with Windows DPAPI
//! for the current user and stored in %LOCALAPPDATA%\likes-sync\secrets.bin.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::model::{AuthMode, Platform};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Credential {
    pub username: Option<String>,
    /// OAuth access token.
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    /// Unix seconds.
    pub expires_at: Option<i64>,
    /// Session cookies (name -> value).
    pub cookies: BTreeMap<String, String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Vault {
    entries: BTreeMap<String, Credential>,
    /// Argon2 hash (PHC string) of the password for the library in a browser.
    #[serde(default)]
    web_password: Option<String>,
}

pub struct SecretStore {
    path: PathBuf,
}

fn key(p: Platform, m: AuthMode) -> String {
    format!("{}:{}", p.as_str(), match m {
        AuthMode::OAuth => "oauth",
        AuthMode::Cookie => "cookie",
    })
}

impl SecretStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn default_location() -> Result<Self> {
        Ok(Self::new(crate::paths::secrets_file()?))
    }

    fn load(&self) -> Result<Vault> {
        if !self.path.exists() {
            return Ok(Vault::default());
        }
        let enc = std::fs::read(&self.path)?;
        let plain = unprotect(&enc).context("decrypt secrets (DPAPI)")?;
        Ok(serde_json::from_slice(&plain)?)
    }

    fn store(&self, vault: &Vault) -> Result<()> {
        let plain = serde_json::to_vec(vault)?;
        let enc = protect(&plain).context("encrypt secrets (DPAPI)")?;
        write_atomic(&self.path, &enc)
    }

    pub fn get(&self, p: Platform, m: AuthMode) -> Result<Option<Credential>> {
        Ok(self.load()?.entries.remove(&key(p, m)))
    }

    pub fn set(&self, p: Platform, m: AuthMode, c: Credential) -> Result<()> {
        let mut v = self.load()?;
        v.entries.insert(key(p, m), c);
        self.store(&v)
    }

    pub fn remove(&self, p: Platform, m: AuthMode) -> Result<()> {
        let mut v = self.load()?;
        v.entries.remove(&key(p, m));
        self.store(&v)
    }

    pub fn web_password_hash(&self) -> Result<Option<String>> {
        Ok(self.load()?.web_password)
    }

    pub fn set_web_password_hash(&self, hash: Option<String>) -> Result<()> {
        let mut v = self.load()?;
        v.web_password = hash;
        self.store(&v)
    }
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(windows)]
fn dpapi(data: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if encrypt {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        }
        let result = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        Ok(result)
    }
}

#[cfg(windows)]
fn protect(data: &[u8]) -> Result<Vec<u8>> {
    dpapi(data, true)
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    dpapi(data, false)
}

// Non-Windows builds (tests/CI only): no encryption.
#[cfg(not(windows))]
fn protect(data: &[u8]) -> Result<Vec<u8>> {
    Ok(data.to_vec())
}

#[cfg(not(windows))]
fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    Ok(data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let path = std::env::temp_dir().join(format!("likes-secrets-{}.bin", std::process::id()));
        let s = SecretStore::new(&path);
        assert!(s.get(Platform::X, AuthMode::Cookie).unwrap().is_none());
        let mut c = Credential::default();
        c.cookies.insert("auth_token".into(), "abc".into());
        s.set(Platform::X, AuthMode::Cookie, c.clone()).unwrap();
        assert_eq!(s.get(Platform::X, AuthMode::Cookie).unwrap(), Some(c));
        let raw = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("auth_token"));
        s.remove(Platform::X, AuthMode::Cookie).unwrap();
        assert!(s.get(Platform::X, AuthMode::Cookie).unwrap().is_none());
        std::fs::remove_file(path).ok();
    }
}
