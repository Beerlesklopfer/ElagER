// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `elager-cli-launch.exe` – starts `elager-cli.exe` without a console window
//! (Windows).
//!
//! elager-cli is a console program: started from the Run key (autostart of the
//! daemon) or by the browser (`elager://` links), Windows would open a console
//! window for it, if only for a moment. This launcher is a GUI-subsystem
//! program (no console at all): it starts the `elager-cli.exe` next to it with
//! the same arguments and `CREATE_NO_WINDOW`, waits for it and ends with its
//! exit code. When elager-cli cannot be started, a message box says so
//! (elager-cli shows its own errors, e.g. of `open-url`, itself).
//!
//! On other systems it is not needed and only says so.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn message_box(title: &str, body: &str) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST};
    let w = |s: &str| std::ffi::OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (t, b) = (w(title), w(body));
    // SAFETY: NUL-terminated strings, no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), b.as_ptr(), t.as_ptr(), MB_OK | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST) };
}

/// The program to start: `elager-cli.exe` next to this one. Debug builds
/// (tests) may name another one in `ELAGER_CLI_LAUNCH_TARGET`.
#[cfg(windows)]
fn target() -> std::io::Result<std::path::PathBuf> {
    if cfg!(debug_assertions) {
        if let Some(t) = std::env::var_os("ELAGER_CLI_LAUNCH_TARGET").filter(|t| !t.is_empty()) {
            return Ok(t.into());
        }
    }
    let me = std::env::current_exe()?;
    Ok(me.with_file_name("elager-cli.exe"))
}

#[cfg(windows)]
fn main() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let code = match target().and_then(|t| {
        std::process::Command::new(&t)
            .args(std::env::args_os().skip(1))
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", t.display())))
    }) {
        Ok(st) => st.code().unwrap_or(1),
        Err(e) => {
            message_box("ElageR: elager-cli nicht startbar", &format!("elager-cli ließ sich nicht starten:\n{e}"));
            1
        }
    };
    std::process::exit(code);
}

#[cfg(not(windows))]
fn main() {
    eprintln!("elager-cli-launch wird nur unter Windows gebraucht – bitte elager-cli direkt aufrufen");
    std::process::exit(2);
}
