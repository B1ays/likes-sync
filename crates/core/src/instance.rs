//! One running copy per user session: a named mutex on Windows, a locked file
//! in the private runtime directory elsewhere. Released when dropped.

// on Unix the lock is only held, never read
pub struct SingleInstance(#[cfg_attr(unix, allow(dead_code))] Inner);

#[cfg(windows)]
struct Inner(windows::Win32::Foundation::HANDLE);

#[cfg(unix)]
struct Inner(#[allow(dead_code)] std::fs::File);

impl SingleInstance {
    /// None when another process already holds `name` for the same data directory.
    pub fn acquire(name: &str) -> Option<Self> {
        match crate::paths::instance_tag() {
            Some(tag) => Self::lock(&format!("{name}-{tag}")),
            None => Self::lock(name),
        }
    }

    #[cfg(windows)]
    fn lock(name: &str) -> Option<Self> {
        use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
        use windows::Win32::System::Threading::CreateMutexW;
        use windows::core::HSTRING;
        let name = HSTRING::from(format!("Local\\{name}"));
        unsafe {
            let h = CreateMutexW(None, true, &name).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                return None;
            }
            Some(Self(Inner(h)))
        }
    }

    #[cfg(unix)]
    fn lock(name: &str) -> Option<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = crate::paths::runtime_dir().ok()?.join(format!("{name}.lock"));
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(path)
            .ok()?;
        // the lock goes away with the process, so a crash leaves nothing stale
        f.try_lock().ok()?;
        Some(Self(Inner(f)))
    }
}

#[cfg(windows)]
impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle((self.0).0);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn second_copy_is_refused() {
        let name = format!("test-{}", std::process::id());
        let a = super::SingleInstance::acquire(&name).expect("first");
        assert!(super::SingleInstance::acquire(&name).is_none());
        drop(a);
        assert!(super::SingleInstance::acquire(&name).is_some());
        std::fs::remove_file(crate::paths::runtime_dir().unwrap().join(format!("{name}.lock")))
            .ok();
    }
}
