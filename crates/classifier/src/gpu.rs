//! Graphics card helpers for the DirectML runtime.

use std::path::Path;

use anyhow::Result;

/// Loads DirectML.dll from the app folder before onnxruntime.dll needs it, so
/// the system's search path is not consulted (and not changed).
#[cfg(windows)]
pub fn preload(directml: &Path) -> Result<()> {
    use windows::Win32::System::LibraryLoader::LoadLibraryW;
    use windows::core::{HSTRING, PCWSTR};
    let p = HSTRING::from(directml.as_os_str());
    // the module stays loaded for the life of the process
    unsafe { LoadLibraryW(PCWSTR(p.as_ptr())) }
        .map_err(|e| anyhow::anyhow!("load {}: {e}", directml.display()))?;
    Ok(())
}

#[cfg(not(windows))]
pub fn preload(_: &Path) -> Result<()> {
    anyhow::bail!("DirectML is only available on Windows")
}

/// The memory PixAI needs next to the other models, with some left for the screen. Cards
/// sold with 6 GB report a little less.
const PIXAI_MEMORY: u64 = 5632 << 20;

/// The graphics card has enough memory of its own for the PixAI tagger.
pub fn fits_pixai() -> bool {
    static FITS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FITS.get_or_init(|| adapter().is_some_and(|a| a.memory >= PIXAI_MEMORY))
}

pub struct Adapter {
    pub name: String,
    /// Its own memory in bytes, without what it borrows from the computer.
    pub memory: u64,
}

/// The high-performance adapter, the one DirectML picks with the high-performance
/// preference (the discrete card on laptops).
#[cfg(windows)]
pub fn adapter() -> Option<Adapter> {
    use windows::Win32::Graphics::Dxgi::*;
    let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory1() }.ok()?;
    for i in 0.. {
        let adapter: IDXGIAdapter1 =
            unsafe { factory.EnumAdapterByGpuPreference(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) }
                .ok()?;
        let desc = unsafe { adapter.GetDesc1() }.ok()?;
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        return Some(Adapter {
            name: String::from_utf16_lossy(&desc.Description[..end]).trim().to_string(),
            memory: desc.DedicatedVideoMemory as u64,
        });
    }
    None
}

#[cfg(not(windows))]
pub fn adapter() -> Option<Adapter> {
    None
}
