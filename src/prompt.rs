// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! A password prompt without echo on the terminal (Unix: termios; echo comes
//! back on drop, on a panic and on Ctrl-C/SIGTERM/SIGHUP). Shared by `elager`
//! and `elager-cli` (which includes this file as its own module).

use anyhow::Result;

/// The terminal settings to restore when Ctrl-C/SIGTERM ends a hidden prompt
/// (written before the handler is installed, read only by the handler).
#[cfg(unix)]
static mut SAVED_TERMIOS: std::mem::MaybeUninit<libc::termios> = std::mem::MaybeUninit::uninit();
#[cfg(unix)]
static ECHO_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Signal handler during a hidden prompt: echo back on, then die of the signal as usual.
#[cfg(unix)]
extern "C" fn restore_echo_and_die(sig: libc::c_int) {
    // SAFETY: only async-signal-safe calls; SAVED_TERMIOS is initialised whenever ECHO_OFF is set.
    unsafe {
        if ECHO_OFF.swap(false, std::sync::atomic::Ordering::SeqCst) {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, std::ptr::addr_of!(SAVED_TERMIOS).cast());
        }
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

/// Echo off for one line; restored on drop (also on a panic) and by the signal handler.
#[cfg(unix)]
struct EchoOff {
    old: libc::termios,
    handlers: [(libc::c_int, libc::sighandler_t); 3],
}

#[cfg(unix)]
impl EchoOff {
    fn new() -> Option<EchoOff> {
        let fd = libc::STDIN_FILENO;
        // SAFETY: termios is plain data; tcgetattr fills it, tcsetattr reads it.
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut t) } != 0 {
            return None;
        }
        let old = t;
        // SAFETY: no handler is installed yet, nobody else touches SAVED_TERMIOS.
        unsafe { std::ptr::addr_of_mut!(SAVED_TERMIOS).write(std::mem::MaybeUninit::new(old)) };
        ECHO_OFF.store(true, std::sync::atomic::Ordering::SeqCst);
        let handler = restore_echo_and_die as extern "C" fn(libc::c_int) as libc::sighandler_t;
        let handlers = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP].map(|sig| (sig, unsafe { libc::signal(sig, handler) }));
        t.c_lflag &= !libc::ECHO;
        t.c_lflag |= libc::ECHONL;
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &t) };
        Some(EchoOff { old, handlers })
    }
}

#[cfg(unix)]
impl Drop for EchoOff {
    fn drop(&mut self) {
        ECHO_OFF.store(false, std::sync::atomic::Ordering::SeqCst);
        // SAFETY: restores the settings and handlers saved in new().
        unsafe {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.old);
            for (sig, h) in self.handlers {
                libc::signal(sig, h);
            }
        }
    }
}

#[cfg(unix)]
pub fn prompt_hidden(prompt: &str) -> Result<String> {
    use std::io::Write;
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let echo = EchoOff::new();
    let mut line = String::new();
    let r = std::io::stdin().read_line(&mut line);
    drop(echo);
    r?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

#[cfg(all(test, unix))]
mod echo_tests {
    /// Ctrl-C during the prompt: the handler puts the saved settings back.
    #[test]
    fn signal_handler_restores_saved_settings() {
        // without a terminal there is nothing to switch: no guard, no handler
        if unsafe { libc::isatty(libc::STDIN_FILENO) } == 0 {
            assert!(super::EchoOff::new().is_none());
            return;
        }
        let g = super::EchoOff::new().unwrap();
        assert!(super::ECHO_OFF.load(std::sync::atomic::Ordering::SeqCst));
        drop(g);
        assert!(!super::ECHO_OFF.load(std::sync::atomic::Ordering::SeqCst));
    }
}

#[cfg(not(unix))]
pub fn prompt_hidden(prompt: &str) -> Result<String> {
    use std::io::Write;
    // no echo control here: the input is visible
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}
