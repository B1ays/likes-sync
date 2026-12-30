//! NVIDIA TensorRT RTX: runs the taggers on RTX cards in place of DirectML. Only the taggers:
//! the other models failed or gave wrong numbers with it.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, anyhow};
use libloading::{Library, Symbol};
use ort::environment::Environment;
use ort::memory::DeviceType;
use ort::session::Session;
use ort::session::builder::SessionBuilder;

const NAME: &str = "NvTensorRTRTXExecutionProvider";
const READY: &str = "model.onnx";
const REFUSED: &str = "refused.txt";
/// Written last: without it the prepared model is not used.
pub(crate) const MADE_FOR: &str = "made-for.txt";
/// RTX 30 and newer.
const COMPUTE: (i32, i32) = (8, 0);
/// The oldest driver the package works with.
const DRIVER: [u32; 2] = if cfg!(windows) { [580, 88] } else { [590, 48] };

/// An NVIDIA card and its driver.
#[derive(Debug, Clone, PartialEq)]
struct Card {
    name: String,
    compute: (i32, i32),
    driver: String,
}

impl Card {
    fn fits(&self) -> bool {
        let mut driver = self.driver.split('.').map(|n| n.parse().unwrap_or(0));
        let driver = [driver.next().unwrap_or(0), driver.next().unwrap_or(0)];
        self.compute >= COMPUTE && driver >= DRIVER
    }
}

/// The first card TensorRT RTX can use.
fn card() -> Option<&'static Card> {
    static CARD: OnceLock<Option<Card>> = OnceLock::new();
    CARD.get_or_init(|| cards().unwrap_or_default().into_iter().find(Card::fits)).as_ref()
}

/// This computer has a card and a driver for TensorRT RTX.
pub fn fits() -> bool {
    card().is_some()
}

/// The library of the driver that tells about the cards.
fn nvml() -> Option<Library> {
    // SAFETY: it is from the system's own folder
    #[cfg(windows)]
    let library = unsafe {
        use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
        Library::load_with_flags("nvml.dll", LOAD_LIBRARY_SEARCH_SYSTEM32).map(Into::into)
    };
    // SAFETY: as above
    #[cfg(not(windows))]
    let library = unsafe { Library::new("libnvidia-ml.so.1") };
    library.ok()
}

/// None without a driver.
fn cards() -> Option<Vec<Card>> {
    use std::ffi::{c_char, c_int, c_uint, c_void};
    type Device = *mut c_void;

    fn text(read: impl Fn(*mut c_char, c_uint) -> c_int) -> Option<String> {
        let mut buf = [0u8; 96];
        // the last byte is not offered, so there is always an end
        (read(buf.as_mut_ptr().cast(), buf.len() as c_uint - 1) == 0).then_some(())?;
        let text = std::ffi::CStr::from_bytes_until_nul(&buf).ok()?;
        Some(text.to_string_lossy().into_owned())
    }

    let nvml = nvml()?;
    // SAFETY: the types are those of nvml.h
    unsafe {
        let init: Symbol<unsafe extern "C" fn() -> c_int> = nvml.get(b"nvmlInit_v2\0").ok()?;
        let shutdown: Symbol<unsafe extern "C" fn() -> c_int> = nvml.get(b"nvmlShutdown\0").ok()?;
        let driver: Symbol<unsafe extern "C" fn(*mut c_char, c_uint) -> c_int> =
            nvml.get(b"nvmlSystemGetDriverVersion\0").ok()?;
        let count: Symbol<unsafe extern "C" fn(*mut c_uint) -> c_int> =
            nvml.get(b"nvmlDeviceGetCount_v2\0").ok()?;
        let device: Symbol<unsafe extern "C" fn(c_uint, *mut Device) -> c_int> =
            nvml.get(b"nvmlDeviceGetHandleByIndex_v2\0").ok()?;
        let name: Symbol<unsafe extern "C" fn(Device, *mut c_char, c_uint) -> c_int> =
            nvml.get(b"nvmlDeviceGetName\0").ok()?;
        let compute: Symbol<unsafe extern "C" fn(Device, *mut c_int, *mut c_int) -> c_int> =
            nvml.get(b"nvmlDeviceGetCudaComputeCapability\0").ok()?;
        if init() != 0 {
            return None;
        }
        let read = || {
            let version = text(|buf, len| driver(buf, len))?;
            let mut n = 0;
            (count(&mut n) == 0).then_some(())?;
            let cards = (0..n).filter_map(|i| {
                let (mut d, mut major, mut minor) = (std::ptr::null_mut(), 0, 0);
                let known = device(i, &mut d) == 0 && compute(d, &mut major, &mut minor) == 0;
                known.then_some(())?;
                Some(Card {
                    name: text(|buf, len| name(d, buf, len))?,
                    compute: (major, minor),
                    driver: version.clone(),
                })
            });
            Some(cards.collect())
        };
        let cards = read();
        shutdown();
        cards
    }
}

/// The installed package, and where the prepared PixAI is kept.
#[derive(Debug, Clone, PartialEq)]
pub struct TensorRt {
    pub(crate) library: PathBuf,
    pub(crate) prepared: PathBuf,
    /// What the prepared model depends on besides the card: the package and the model.
    pub(crate) version: String,
}

impl TensorRt {
    fn builder(&self, env: &Environment) -> Result<SessionBuilder> {
        static REGISTERED: Mutex<bool> = Mutex::new(false);
        let mut registered = REGISTERED.lock().unwrap();
        if !*registered {
            self.preload()?;
            env.register_ep_library(NAME, &self.library)?;
            *registered = true;
        }
        drop(registered);
        let device = env
            .devices()
            .find(|d| {
                d.ep().is_ok_and(|n| n == NAME) && d.hardware_device().ty() == DeviceType::GPU
            })
            .context("no NVIDIA card was found")?;
        // what the driver compiles for the card: a few megabytes
        let mut options = Vec::new();
        if let Some(dir) = ascii(&self.prepared).to_str().filter(|p| p.is_ascii()) {
            options.push((format!("{NAME}.nv_runtime_cache_path"), dir.to_string()));
        }
        Session::builder(env)
            .map_err(|e| anyhow!("{e}"))?
            .with_devices([device], Some(&options))
            .map_err(|e| anyhow!("{e}"))
    }

    /// Loads everything the library needs. By itself it does that at the first use, and ends
    /// the whole program if a file is damaged or the Visual C++ runtime is missing.
    #[cfg(windows)]
    fn preload(&self) -> Result<()> {
        use libloading::os::windows::*;
        let dir = self.library.parent().context("no folder")?;
        for file in std::fs::read_dir(dir)? {
            let path = file?.path();
            if path.extension().is_none_or(|e| e != "dll") || path == self.library {
                continue;
            }
            // SAFETY: libraries of the checked package
            let library = unsafe {
                Library::load_with_flags(
                    &path,
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                )
            };
            // stays loaded for the life of the process
            std::mem::forget(library.with_context(|| format!("load {}", path.display()))?);
        }
        Ok(())
    }

    #[cfg(not(windows))]
    fn preload(&self) -> Result<()> {
        Ok(())
    }

    pub(crate) fn session(&self, env: &Environment, model: &[u8]) -> Result<Session> {
        self.builder(env)?.commit_from_memory(model).map_err(|e| anyhow!("{e}"))
    }

    /// Preparing a big model for the card takes many seconds, so the result is kept (about as
    /// large as the model) and made again for another card, driver, package or model. Says
    /// also whether it was made now.
    pub(crate) fn prepared_session(
        &self,
        env: &Environment,
        model: &Path,
    ) -> Result<(Session, bool)> {
        let now = self.now();
        anyhow::ensure!(
            std::fs::read_to_string(self.prepared.join(REFUSED)).ok().as_ref() != Some(&now),
            "it gave wrong numbers on this card before"
        );
        let made_for = self.prepared.join(MADE_FOR);
        if std::fs::read_to_string(&made_for).is_ok_and(|was| was == now) {
            match self.builder(env)?.commit_from_file(ascii(&self.prepared).join(READY)) {
                Ok(s) => return Ok((s, false)),
                Err(e) => tracing::warn!("the prepared model is made again: {e}"),
            }
        }
        match self.prepare(env, model) {
            Ok(s) => {
                // comes last: without it the rest is not used
                if let Err(e) = std::fs::write(&made_for, now) {
                    tracing::warn!("write {}: {e}", made_for.display());
                }
                return Ok((s, true));
            }
            // no space, for example
            Err(e) => tracing::warn!("the prepared model is not kept: {e:#}"),
        }
        self.forget();
        let session = self.builder(env)?.commit_from_file(model).map_err(|e| anyhow!("{e}"))?;
        Ok((session, true))
    }

    /// What the prepared model is good for.
    fn now(&self) -> String {
        format!("{}\n{:?}\n", self.version, card())
    }

    /// The prepared model gives wrong numbers. One made just now is not made again until
    /// something changes, one from before may only be damaged.
    pub(crate) fn wrong(&self, new: bool) {
        self.forget();
        let write = || {
            std::fs::create_dir_all(&self.prepared)?;
            std::fs::write(self.prepared.join(REFUSED), self.now())
        };
        if new && let Err(e) = write() {
            tracing::warn!("write {REFUSED}: {e}");
        }
    }

    fn prepare(&self, env: &Environment, model: &Path) -> Result<Session> {
        self.forget();
        std::fs::create_dir_all(&self.prepared)?;
        let ready = ascii(&self.prepared).join(READY);
        let path = ready.to_str().filter(|p| p.is_ascii());
        let path = path.context("the package cannot write to a folder with such a name")?;
        let mut builder = self.builder(env)?;
        for (key, value) in [
            ("ep.context_enable", "1"),
            ("ep.context_file_path", path),
            // in a file next to it: all in one loads several times longer
            ("ep.context_embed_mode", "0"),
        ] {
            builder = builder.with_config_entry(key, value).map_err(|e| anyhow!("{e}"))?;
        }
        let session = builder.commit_from_file(model).map_err(|e| anyhow!("{e}"))?;
        anyhow::ensure!(ready.is_file(), "nothing was written");
        Ok(session)
    }

    /// Removes the prepared model.
    fn forget(&self) {
        if let Err(e) = std::fs::remove_dir_all(&self.prepared)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("remove {}: {e}", self.prepared.display());
        }
    }
}

/// The package cannot open files in a folder with, say, Cyrillic letters in its path. Windows
/// has a short name for such a folder, unless that is turned off for the disk.
#[cfg(windows)]
fn ascii(dir: &Path) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    use windows::core::HSTRING;
    let mut buf = [0u16; 1024];
    if dir.as_os_str().is_ascii() {
        return dir.into();
    }
    // SAFETY: the buffer is as long as the binding says
    let len = unsafe { GetShortPathNameW(&HSTRING::from(dir.as_os_str()), Some(&mut buf)) };
    match buf.get(..len as usize) {
        Some(short) if !short.is_empty() => std::ffi::OsString::from_wide(short).into(),
        _ => dir.into(),
    }
}

#[cfg(not(windows))]
fn ascii(dir: &Path) -> PathBuf {
    dir.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_a_new_card_and_driver() {
        let fits = |compute, driver: &str| {
            Card { name: "RTX".into(), compute, driver: driver.into() }.fits()
        };
        assert!(fits((8, 6), "621.47") && fits((12, 0), "621.47.01") && fits((8, 0), "1000.10"));
        // RTX 20 and GTX 10
        assert!(!fits((7, 5), "621.47") && !fits((6, 1), "621.47"));
        assert!(!fits((8, 6), "576.88") && !fits((8, 6), ""));
        assert_eq!(fits((8, 6), "580.88"), cfg!(windows));
        assert!(!fits((8, 6), "580.65"));
    }
}
