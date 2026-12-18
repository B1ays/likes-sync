//! Credentials (OAuth tokens, session cookies) stored in
//! <data dir>/secrets.bin, readable only by the current user:
//! * Windows: encrypted with DPAPI for the current user;
//! * Linux: encrypted (ChaCha20-Poly1305) with a random key kept in the
//!   desktop's password store (Secret Service: GNOME Keyring, KWallet). Without
//!   one the file is written unencrypted, with access for the owner only.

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
    #[cfg(unix)]
    key: unix::KeySource,
}

fn key(p: Platform, m: AuthMode) -> String {
    format!("{}:{}", p.as_str(), match m {
        AuthMode::OAuth => "oauth",
        AuthMode::Cookie => "cookie",
    })
}

impl SecretStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            #[cfg(unix)]
            key: unix::KeySource::system(),
        }
    }

    /// With a fixed key instead of the desktop's password store (tests).
    #[cfg(unix)]
    pub fn with_key(path: impl Into<PathBuf>, key: Option<[u8; 32]>) -> Self {
        Self { path: path.into(), key: unix::KeySource::fixed(key) }
    }

    pub fn default_location() -> Result<Self> {
        Ok(Self::new(crate::paths::secrets_file()?))
    }

    fn load(&self) -> Result<Vault> {
        if !self.path.exists() {
            return Ok(Vault::default());
        }
        let enc = std::fs::read(&self.path)?;
        let plain = self.unprotect(&enc).context("decrypt secrets")?;
        Ok(serde_json::from_slice(&plain)?)
    }

    fn store(&self, vault: &Vault) -> Result<()> {
        let plain = serde_json::to_vec(vault)?;
        let enc = self.protect(&plain).context("encrypt secrets")?;
        write_atomic(&self.path, &enc)
    }

    #[cfg(windows)]
    fn protect(&self, data: &[u8]) -> Result<Vec<u8>> {
        dpapi(data, true)
    }

    #[cfg(windows)]
    fn unprotect(&self, data: &[u8]) -> Result<Vec<u8>> {
        dpapi(data, false)
    }

    #[cfg(unix)]
    fn protect(&self, data: &[u8]) -> Result<Vec<u8>> {
        self.key.seal(data)
    }

    #[cfg(unix)]
    fn unprotect(&self, data: &[u8]) -> Result<Vec<u8>> {
        self.key.open(data)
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
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    {
        use std::io::Write;
        let mut f = opts.open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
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

#[cfg(unix)]
mod unix {
    use std::sync::Mutex;

    use anyhow::{Context, Result, anyhow, bail};
    use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng};
    use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};

    /// Marks an encrypted file; a file without it is plain JSON (no password store).
    const MAGIC: &[u8; 4] = b"LSV1";
    const SERVICE: &str = "likes-sync";
    const ACCOUNT: &str = "secrets-key";

    pub(super) enum KeySource {
        /// The desktop's password store (entry service, cached key); the key, once read,
        /// is kept for the process.
        System(&'static str, Mutex<Option<[u8; 32]>>),
        /// Tests: a fixed key, or None for "no password store".
        Fixed(Option<[u8; 32]>),
    }

    impl KeySource {
        pub fn system() -> Self {
            Self::System(SERVICE, Mutex::new(None))
        }

        #[cfg(test)]
        pub fn system_named(service: &'static str) -> Self {
            Self::System(service, Mutex::new(None))
        }

        pub fn fixed(key: Option<[u8; 32]>) -> Self {
            Self::Fixed(key)
        }

        /// The key, created on first use when `create`.
        fn key(&self, create: bool) -> Result<[u8; 32]> {
            match self {
                Self::Fixed(k) => k.ok_or_else(|| anyhow!("no password store")),
                Self::System(service, cache) => {
                    let mut cache = cache.lock().unwrap();
                    if let Some(k) = *cache {
                        return Ok(k);
                    }
                    let entry = keyring::Entry::new(service, ACCOUNT)?;
                    let k = match entry.get_secret() {
                        Ok(v) => v.try_into().map_err(|_| anyhow!("stored key has the wrong length"))?,
                        Err(keyring::Error::NoEntry) if create => {
                            let k: [u8; 32] = ChaCha20Poly1305::generate_key(&mut OsRng).into();
                            entry.set_secret(&k)?;
                            k
                        }
                        Err(e) => return Err(e.into()),
                    };
                    *cache = Some(k);
                    Ok(k)
                }
            }
        }

        pub fn seal(&self, plain: &[u8]) -> Result<Vec<u8>> {
            let key = match self.key(true) {
                Ok(k) => k,
                Err(e) => {
                    tracing::warn!("no password store ({e:#}); secrets.bin is stored unencrypted, readable by this user only");
                    return Ok(plain.to_vec());
                }
            };
            let cipher = ChaCha20Poly1305::new(Key::from_slice(&key));
            let nonce = ChaCha20Poly1305::generate_nonce(&mut OsRng);
            let ct = cipher.encrypt(&nonce, plain).map_err(|_| anyhow!("encryption failed"))?;
            let mut out = Vec::with_capacity(MAGIC.len() + nonce.len() + ct.len());
            out.extend_from_slice(MAGIC);
            out.extend_from_slice(&nonce);
            out.extend_from_slice(&ct);
            Ok(out)
        }

        pub fn open(&self, data: &[u8]) -> Result<Vec<u8>> {
            let Some(rest) = data.strip_prefix(MAGIC.as_slice()) else {
                return Ok(data.to_vec());
            };
            if rest.len() < 12 {
                bail!("secrets file is truncated");
            }
            let key = self.key(false).context("the key for secrets.bin is not in the password store")?;
            let (nonce, ct) = rest.split_at(12);
            ChaCha20Poly1305::new(Key::from_slice(&key))
                .decrypt(Nonce::from_slice(nonce), ct)
                .map_err(|_| anyhow!("secrets.bin does not match the key in the password store"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let path = std::env::temp_dir().join(format!("likes-secrets-{}.bin", std::process::id()));
        #[cfg(windows)]
        let s = SecretStore::new(&path);
        #[cfg(unix)]
        let s = SecretStore::with_key(&path, Some([7; 32]));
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

    /// Without a password store the file is plain, but only its owner can read it.
    #[cfg(unix)]
    #[test]
    fn no_password_store() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("likes-secrets-plain-{}.bin", std::process::id()));
        let s = SecretStore::with_key(&path, None);
        s.set_web_password_hash(Some("h".into())).unwrap();
        assert_eq!(s.web_password_hash().unwrap().as_deref(), Some("h"));
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        // a store that later gets a key still reads the plain file, then encrypts it
        let s = SecretStore::with_key(&path, Some([1; 32]));
        assert_eq!(s.web_password_hash().unwrap().as_deref(), Some("h"));
        s.set_web_password_hash(Some("h2".into())).unwrap();
        assert!(std::fs::read(&path).unwrap().starts_with(b"LSV1"));
        assert!(SecretStore::with_key(&path, Some([2; 32])).web_password_hash().is_err());
        std::fs::remove_file(path).ok();
    }

    /// The real password store: run with a Secret Service on the session bus, e.g.
    /// dbus-run-session -- sh -c 'echo | gnome-keyring-daemon --unlock --components=secrets; cargo test -p likes-core -- --ignored'
    #[cfg(unix)]
    #[test]
    #[ignore = "needs a Secret Service (gnome-keyring) on the session bus"]
    fn system_password_store() {
        const SERVICE: &str = "likes-sync-test";
        let path = std::env::temp_dir().join(format!("likes-secrets-ss-{}.bin", std::process::id()));
        let store = |p: &Path| SecretStore { path: p.to_path_buf(), key: unix::KeySource::system_named(SERVICE) };
        let mut c = Credential::default();
        c.cookies.insert("auth_token".into(), "secret-value".into());
        store(&path).set(Platform::X, AuthMode::Cookie, c.clone()).unwrap();
        let raw = std::fs::read(&path).unwrap();
        assert!(raw.starts_with(b"LSV1"), "file is not encrypted");
        assert!(!String::from_utf8_lossy(&raw).contains("secret-value"));
        // a fresh store has no cached key: it must come from the password store
        assert_eq!(store(&path).get(Platform::X, AuthMode::Cookie).unwrap(), Some(c));
        keyring::Entry::new(SERVICE, "secrets-key").unwrap().delete_credential().unwrap();
        // without the key the file cannot be read
        assert!(store(&path).get(Platform::X, AuthMode::Cookie).is_err());
        std::fs::remove_file(path).ok();
    }
}
