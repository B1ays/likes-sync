//! Text output for the command-line modes of a Windows GUI program.

/// Windows: a GUI program starts without a console; attach to the one it was
/// started from (cmd, PowerShell), if any, so --help, `server` and its commands
/// can print and ask. Elsewhere there is nothing to do.
#[cfg(windows)]
pub fn attach() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // fails when there is no parent console, or when this build already has one
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

#[cfg(not(windows))]
pub fn attach() {}
