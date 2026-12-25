//! Credentials (OAuth tokens, session cookies) stored in
//! <data dir>/secrets.bin, readable only by the current user:
//! * Windows: encrypted with DPAPI for the current user;
//! * Linux: encrypted (ChaCha20-Poly1305) with a random key kept in the
//!   desktop's password store (Secret Service: GNOME Keyring, KWallet), or in
//!   the file named by LIKES_SYNC_SECRET_KEY_FILE (servers). Without either the
//!   file is written unencrypted, with access for the owner only.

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
    /// Keep the Tumblr app keys paired for token refresh.
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub refresh_token: Option<String>,
    /// Unix seconds.
    pub expires_at: Option<i64>,
    /// Bluesky: the account's permanent id (DID) and the server that hosts it.
    pub account_id: Option<String>,
    pub service: Option<String>,
    /// Session cookies (name -> value).
    pub cookies: BTreeMap<String, String>,
}

/// A token for scripts and other programs. Only a hash of the token is kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiToken {
    pub id: String,
    pub name: String,
    /// Hex BLAKE3 of the token.
    pub hash: String,
    #[serde(default)]
    pub read_only: bool,
    pub created: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Vault {
    entries: BTreeMap<String, Credential>,
    /// Argon2 hash (PHC string) of the password for the library in a browser.
    #[serde(default)]
    web_password: Option<String>,
    #[serde(default)]
    api_tokens: Vec<ApiToken>,
    #[serde(default)]
    web_sessions: Vec<WebSession>,
}

/// A browser signed in with the password. Only a hash of its cookie is kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WebSession {
    /// Hex BLAKE3 of the cookie.
    pub hash: String,
    pub until: chrono::DateTime<chrono::Utc>,
}

/// The oldest sign-ins end when there are more than this.
const MAX_WEB_SESSIONS: usize = 100;

/// What the web server checks requests against.
#[derive(Debug, Clone, Default)]
pub struct WebAuth {
    pub password_hash: Option<String>,
    pub tokens: Vec<ApiToken>,
    pub sessions: Vec<WebSession>,
}

pub struct SecretStore {
    path: PathBuf,
    #[cfg(unix)]
    key: unix::KeySource,
}

/// A file with the key for secrets.bin (Linux; made on first use when missing).
pub const ENV_KEY_FILE: &str = "LIKES_SYNC_SECRET_KEY_FILE";

fn key(p: Platform, m: AuthMode) -> String {
    format!(
        "{}:{}",
        p.as_str(),
        match m {
            AuthMode::OAuth => "oauth",
            AuthMode::Cookie => "cookie",
        }
    )
}

impl SecretStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            #[cfg(unix)]
            key: match std::env::var_os(ENV_KEY_FILE).filter(|v| !v.is_empty()) {
                Some(f) => unix::KeySource::file(f.into()),
                None => unix::KeySource::system(),
            },
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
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

    /// Changes the file; one change at a time, so that none is lost.
    fn update<T>(&self, change: impl FnOnce(&mut Vault) -> T) -> Result<T> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut v = self.load()?;
        let out = change(&mut v);
        self.store(&v)?;
        Ok(out)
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
        self.update(|v| {
            v.entries.insert(key(p, m), c);
        })
    }

    /// Compare-and-replace under the vault's existing write lock. A stale renewal
    /// must not resurrect a logged-out session or overwrite a manual sign-in.
    pub fn replace_if_current(
        &self,
        p: Platform,
        m: AuthMode,
        expected: &Credential,
        replacement: Credential,
    ) -> Result<bool> {
        self.update(|v| {
            let k = key(p, m);
            if v.entries.get(&k) != Some(expected) {
                return false;
            }
            v.entries.insert(k, replacement);
            true
        })
    }

    pub fn remove(&self, p: Platform, m: AuthMode) -> Result<()> {
        self.update(|v| {
            v.entries.remove(&key(p, m));
        })
    }

    pub fn web_password_hash(&self) -> Result<Option<String>> {
        Ok(self.load()?.web_password)
    }

    /// Also signs every browser out.
    pub fn set_web_password_hash(&self, hash: Option<String>) -> Result<()> {
        self.update(|v| {
            v.web_password = hash;
            v.web_sessions.clear();
        })
    }

    /// False when the password is no longer the one the browser signed in with.
    pub fn add_web_session(&self, s: WebSession, password_hash: &str) -> Result<bool> {
        self.update(|v| {
            if v.web_password.as_deref() != Some(password_hash) {
                return false;
            }
            let now = chrono::Utc::now();
            v.web_sessions.retain(|s| s.until > now);
            v.web_sessions.push(s);
            let extra = v.web_sessions.len().saturating_sub(MAX_WEB_SESSIONS);
            v.web_sessions.drain(..extra);
            true
        })
    }

    pub fn remove_web_session(&self, hash: &str) -> Result<()> {
        self.update(|v| v.web_sessions.retain(|s| s.hash != hash))
    }

    /// The password hash, the API tokens and the signed-in browsers, in one read.
    pub fn web_auth(&self) -> Result<WebAuth> {
        let v = self.load()?;
        Ok(WebAuth {
            password_hash: v.web_password,
            tokens: v.api_tokens,
            sessions: v.web_sessions,
        })
    }

    pub fn api_tokens(&self) -> Result<Vec<ApiToken>> {
        Ok(self.load()?.api_tokens)
    }

    pub fn add_api_token(&self, t: ApiToken) -> Result<()> {
        self.update(|v| v.api_tokens.push(t))
    }

    /// False when there is no token with this id.
    pub fn remove_api_token(&self, id: &str) -> Result<bool> {
        self.update(|v| {
            let before = v.api_tokens.len();
            v.api_tokens.retain(|t| t.id != id);
            v.api_tokens.len() != before
        })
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
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )?;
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
        /// A key file (servers): the key is the SHA-256 of its contents.
        File(std::path::PathBuf, Mutex<Option<[u8; 32]>>),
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

        pub fn file(path: std::path::PathBuf) -> Self {
            Self::File(path, Mutex::new(None))
        }

        /// The key, created on first use when `create`.
        fn key(&self, create: bool) -> Result<[u8; 32]> {
            match self {
                Self::Fixed(k) => k.ok_or_else(|| anyhow!("no password store")),
                Self::File(path, cache) => {
                    let mut cache = cache.lock().unwrap();
                    if let Some(k) = *cache {
                        return Ok(k);
                    }
                    let text = match std::fs::read(path) {
                        Ok(t) => t,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
                            use std::io::Write;
                            use std::os::unix::fs::OpenOptionsExt;
                            let k: [u8; 32] = ChaCha20Poly1305::generate_key(&mut OsRng).into();
                            let hex: String = k.iter().map(|b| format!("{b:02x}")).collect();
                            let mut f = std::fs::OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .mode(0o600)
                                .open(path)
                                .with_context(|| format!("create key file {}", path.display()))?;
                            f.write_all(hex.as_bytes())?;
                            tracing::info!("created the key file {}", path.display());
                            hex.into_bytes()
                        }
                        Err(e) => return Err(anyhow!("key file {}: {e}", path.display())),
                    };
                    let text = text.trim_ascii();
                    if text.len() < 16 {
                        bail!("key file {} is too short", path.display());
                    }
                    use sha2::Digest;
                    let k: [u8; 32] = sha2::Sha256::digest(text).into();
                    *cache = Some(k);
                    Ok(k)
                }
                Self::System(service, cache) => {
                    let mut cache = cache.lock().unwrap();
                    if let Some(k) = *cache {
                        return Ok(k);
                    }
                    let entry = keyring::Entry::new(service, ACCOUNT)?;
                    let k = match entry.get_secret() {
                        Ok(v) => {
                            v.try_into().map_err(|_| anyhow!("stored key has the wrong length"))?
                        }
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
                    tracing::warn!(
                        "no password store ({e:#}); secrets.bin is stored unencrypted, readable by this user only"
                    );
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
            let key = self.key(false).context("the key for secrets.bin is missing")?;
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

    #[test]
    fn stale_reconnect_cannot_overwrite_a_new_login_or_restore_logout() {
        let path = std::env::temp_dir()
            .join(format!("likes-secrets-reconnect-{}.bin", std::process::id()));
        #[cfg(windows)]
        let store = SecretStore::new(&path);
        #[cfg(unix)]
        let store = SecretStore::with_key(&path, Some([7; 32]));
        let p = Platform::GooglePhotos;
        let m = AuthMode::Cookie;
        let previous = Credential { username: Some("fixture".into()), ..Default::default() };
        let mut replacement = previous.clone();
        replacement.cookies.insert("fixture".into(), "replacement".into());
        store.set(p, m, previous.clone()).unwrap();
        assert!(store.replace_if_current(p, m, &previous, replacement.clone()).unwrap());
        assert!(!store.replace_if_current(p, m, &previous, previous.clone()).unwrap());
        assert_eq!(store.get(p, m).unwrap(), Some(replacement.clone()));
        store.remove(p, m).unwrap();
        assert!(!store.replace_if_current(p, m, &replacement, previous).unwrap());
        assert!(store.get(p, m).unwrap().is_none());
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn web_sessions_survive_a_restart_but_not_a_new_password() {
        let path =
            std::env::temp_dir().join(format!("likes-secrets-web-{}.bin", std::process::id()));
        #[cfg(windows)]
        let store = || SecretStore::new(&path);
        #[cfg(unix)]
        let store = || SecretStore::with_key(&path, Some([7; 32]));
        let session = |hash: &str, days| WebSession {
            hash: hash.into(),
            until: chrono::Utc::now() + chrono::Duration::days(days),
        };
        let hashes =
            || store().web_auth().unwrap().sessions.into_iter().map(|s| s.hash).collect::<Vec<_>>();
        store().set_web_password_hash(Some("p1".into())).unwrap();
        assert!(!store().add_web_session(session("late", 1), "p0").unwrap());
        assert!(store().add_web_session(session("old", -1), "p1").unwrap());
        assert!(store().add_web_session(session("a", 1), "p1").unwrap());
        assert!(store().add_web_session(session("b", 1), "p1").unwrap());
        assert_eq!(hashes(), ["a", "b"], "expired ones are dropped");
        store().remove_web_session("a").unwrap();
        assert_eq!(hashes(), ["b"]);
        for i in 0..MAX_WEB_SESSIONS {
            store().add_web_session(session(&i.to_string(), 1), "p1").unwrap();
        }
        assert_eq!(hashes().len(), MAX_WEB_SESSIONS);
        assert!(!hashes().contains(&"b".to_string()));
        store().set_web_password_hash(Some("p2".into())).unwrap();
        assert!(hashes().is_empty());
        std::fs::remove_file(path).ok();
    }

    /// Without a password store the file is plain, but only its owner can read it.
    #[cfg(unix)]
    #[test]
    fn no_password_store() {
        use std::os::unix::fs::PermissionsExt;
        let path =
            std::env::temp_dir().join(format!("likes-secrets-plain-{}.bin", std::process::id()));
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

    #[cfg(unix)]
    #[test]
    fn key_file_and_tokens() {
        let dir = std::env::temp_dir().join(format!("likes-keyfile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (path, keyf) = (dir.join("secrets.bin"), dir.join("key"));
        let store = || SecretStore { path: path.clone(), key: unix::KeySource::file(keyf.clone()) };
        let t = ApiToken {
            id: "a1".into(),
            name: "script".into(),
            hash: "00".into(),
            read_only: true,
            created: chrono::Utc::now(),
        };
        store().add_api_token(t.clone()).unwrap();
        assert!(std::fs::read(&path).unwrap().starts_with(b"LSV1"));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&keyf).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(store().web_auth().unwrap().tokens, vec![t]);
        assert!(!store().remove_api_token("nope").unwrap());
        assert!(store().remove_api_token("a1").unwrap());
        assert!(store().api_tokens().unwrap().is_empty());
        // another key cannot read it
        std::fs::write(&keyf, "another key, long enough").unwrap();
        assert!(store().api_tokens().is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    /// The real password store: run with a Secret Service on the session bus, e.g.
    /// dbus-run-session -- sh -c 'echo | gnome-keyring-daemon --unlock --components=secrets; cargo test -p likes-core -- --ignored'
    #[cfg(unix)]
    #[test]
    #[ignore = "needs a Secret Service (gnome-keyring) on the session bus"]
    fn system_password_store() {
        const SERVICE: &str = "likes-sync-test";
        let path =
            std::env::temp_dir().join(format!("likes-secrets-ss-{}.bin", std::process::id()));
        let store = |p: &Path| SecretStore {
            path: p.to_path_buf(),
            key: unix::KeySource::system_named(SERVICE),
        };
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
