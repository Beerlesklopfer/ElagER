// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! The Windows pieces of elager-cli, all through the Win32 API (windows-sys):
//!
//! - the SID of the current user, folders and named pipes only for that user
//!   (protected DACL: the user and SYSTEM), and the owner check of a pipe
//!   server (no other user's process can pose as the daemon);
//! - the Credential Manager for the session secret (generic credential,
//!   persisted on this machine only, never roaming);
//! - registry values below HKEY_CURRENT_USER (URL protocol, autostart);
//! - the command lines of this user's processes (KiCad still at work?);
//! - leaving a console window that was opened only for this process, a
//!   message box for errors nobody would see otherwise.
//!
//! Every `unsafe` block is a plain Win32 call with buffers owned here.

#![allow(clippy::upper_case_acronyms)]

use anyhow::{anyhow, bail, Result};
use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, LocalFree, ERROR_FILE_NOT_FOUND, ERROR_NOT_FOUND, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetSecurityDescriptorDacl, GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};

/// NUL-terminated UTF-16 for the W functions.
pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// A string the system allocated with LocalAlloc, read and freed.
unsafe fn take_local_wstr(p: *mut u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    while *p.add(n) != 0 {
        n += 1;
    }
    let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
    LocalFree(p as _);
    s
}

/// A handle closed on drop.
struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: a handle this module opened and nobody else closes.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// The TOKEN_USER of a process. The SID pointer inside points into the
/// returned buffer itself: keep the buffer, never copy it.
fn token_user(process: HANDLE) -> Result<Vec<u64>> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: valid process handle, out pointer to a local.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        bail!("OpenProcessToken: Fehler {}", unsafe { GetLastError() });
    }
    let token = Owned(token);
    let mut len = 0u32;
    // SAFETY: size query with a null buffer.
    unsafe { GetTokenInformation(token.0, TokenUser, std::ptr::null_mut(), 0, &mut len) };
    // u64 elements: the buffer is aligned for the SID pointer inside
    let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
    // SAFETY: buffer of at least `len` bytes.
    if unsafe { GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr() as *mut c_void, len, &mut len) } == 0 {
        bail!("GetTokenInformation: Fehler {}", unsafe { GetLastError() });
    }
    Ok(buf)
}

/// The SID inside a TOKEN_USER buffer from [`token_user`] (valid while the buffer lives).
fn sid_of(buf: &[u64]) -> *mut c_void {
    // SAFETY: the buffer holds a TOKEN_USER written by GetTokenInformation.
    unsafe { (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid }
}

/// The SID of the current user as text (`S-1-5-21-…`).
pub fn user_sid() -> Result<String> {
    // SAFETY: the pseudo handle of this process needs no closing.
    let buf = token_user(unsafe { GetCurrentProcess() })?;
    let mut s: *mut u16 = std::ptr::null_mut();
    // SAFETY: valid SID, out pointer to a local; the string is freed in take_local_wstr.
    if unsafe { ConvertSidToStringSidW(sid_of(&buf), &mut s) } == 0 {
        bail!("ConvertSidToStringSid: Fehler {}", unsafe { GetLastError() });
    }
    Ok(unsafe { take_local_wstr(s) })
}

/// Whether process `pid` runs as the current user.
pub fn process_is_mine(pid: u32) -> Result<bool> {
    // SAFETY: plain call; the handle is closed by Owned.
    let h = Owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) });
    if h.0.is_null() {
        bail!("Prozess {pid} nicht prüfbar: Fehler {}", unsafe { GetLastError() });
    }
    let theirs = token_user(h.0)?;
    // SAFETY: pseudo handle.
    let mine = token_user(unsafe { GetCurrentProcess() })?;
    // SAFETY: two valid SIDs.
    Ok(unsafe { EqualSid(sid_of(&theirs), sid_of(&mine)) } != 0)
}

/// A security descriptor from SDDL (freed on drop).
pub struct SecurityDescriptor(PSECURITY_DESCRIPTOR);
unsafe impl Send for SecurityDescriptor {}
unsafe impl Sync for SecurityDescriptor {}

impl SecurityDescriptor {
    pub fn from_sddl(sddl: &str) -> Result<SecurityDescriptor> {
        let w = wide(sddl);
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: NUL-terminated string, out pointer to a local.
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
            bail!("Sicherheitsbeschreibung „{sddl}“ ungültig: Fehler {}", unsafe { GetLastError() });
        }
        Ok(SecurityDescriptor(sd))
    }

    /// Only the current user (and SYSTEM), not inherited from the parent;
    /// `inherit`: also for everything created inside (folders).
    pub fn only_me(inherit: bool) -> Result<SecurityDescriptor> {
        let sid = user_sid()?;
        let flags = if inherit { "OICI" } else { "" };
        SecurityDescriptor::from_sddl(&format!("D:P(A;{flags};GA;;;{sid})(A;{flags};GA;;;SY)"))
    }

    /// SECURITY_ATTRIBUTES pointing at this descriptor (valid while it lives).
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: self.0, bInheritHandle: 0 }
    }

    fn dacl(&self) -> Result<*mut ACL> {
        let (mut present, mut defaulted) = (0, 0);
        let mut acl: *mut ACL = std::ptr::null_mut();
        // SAFETY: valid descriptor, out pointers to locals.
        if unsafe { GetSecurityDescriptorDacl(self.0, &mut present, &mut acl, &mut defaulted) } == 0 || present == 0 {
            bail!("Sicherheitsbeschreibung ohne DACL");
        }
        Ok(acl)
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe { LocalFree(self.0 as _) };
    }
}

/// Gives the folder `dir` a protected DACL: only the current user and SYSTEM,
/// inherited by everything inside (the Windows counterpart of mode 0700).
pub fn restrict_to_me(dir: &Path) -> Result<()> {
    let sd = SecurityDescriptor::only_me(true)?;
    let acl = sd.dacl()?;
    let w = wide(dir.as_os_str());
    // SAFETY: NUL-terminated path, a DACL that lives in `sd` during the call.
    let rc = unsafe {
        SetNamedSecurityInfoW(w.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), acl, std::ptr::null())
    };
    if rc != 0 {
        bail!("Rechte von {} nicht setzbar: Fehler {rc}", dir.display());
    }
    Ok(())
}

/// Whether `dir` already has the DACL of [`restrict_to_me`]: protected, and
/// only the current user and SYSTEM in it.
pub fn is_only_me(dir: &Path) -> bool {
    let (Ok(sddl), Ok(me)) = (dacl_sddl(dir), me_in_sddl()) else { return false };
    let t = trustees(&sddl);
    sddl.starts_with("D:P") && t.contains(&me) && t.iter().all(|x| *x == me || x == "SY")
}

/// How SDDL writes the current user: the SID, or an alias such as `LA`
/// (the built-in administrator, as on the CI runners).
pub fn me_in_sddl() -> Result<String> {
    let sd = SecurityDescriptor::from_sddl(&format!("D:(A;;GA;;;{})", user_sid()?))?;
    use windows_sys::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;
    let mut s: *mut u16 = std::ptr::null_mut();
    // SAFETY: valid descriptor; freed in take_local_wstr.
    if unsafe { ConvertSecurityDescriptorToStringSecurityDescriptorW(sd.0, SDDL_REVISION_1, DACL_SECURITY_INFORMATION, &mut s, std::ptr::null_mut()) } == 0 {
        bail!("ConvertSecurityDescriptorToStringSecurityDescriptor: Fehler {}", unsafe { GetLastError() });
    }
    let text = unsafe { take_local_wstr(s) };
    Ok(text.rsplit(";;;").next().unwrap_or("").trim_end_matches(')').to_string())
}

/// The trustees of all ACEs of an SDDL DACL.
pub fn trustees(sddl: &str) -> Vec<String> {
    sddl.split('(').skip(1).map(|ace| ace.trim_end_matches(')').rsplit(';').next().unwrap_or("").to_string()).collect()
}

/// The DACL of `path` as SDDL.
pub fn dacl_sddl(path: &Path) -> Result<String> {
    use windows_sys::Win32::Security::Authorization::{ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW};
    let w = wide(path.as_os_str());
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let n = std::ptr::null_mut();
    // SAFETY: NUL-terminated path, out pointer to a local, freed below.
    let rc = unsafe { GetNamedSecurityInfoW(w.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, n, n, std::ptr::null_mut(), std::ptr::null_mut(), &mut sd) };
    if rc != 0 {
        bail!("GetNamedSecurityInfo: Fehler {rc}");
    }
    let sd = SecurityDescriptor(sd);
    let mut s: *mut u16 = std::ptr::null_mut();
    // SAFETY: valid descriptor; the string is freed in take_local_wstr.
    if unsafe { ConvertSecurityDescriptorToStringSecurityDescriptorW(sd.0, SDDL_REVISION_1, DACL_SECURITY_INFORMATION, &mut s, std::ptr::null_mut()) } == 0 {
        bail!("ConvertSecurityDescriptorToStringSecurityDescriptor: Fehler {}", unsafe { GetLastError() });
    }
    Ok(unsafe { take_local_wstr(s) })
}

// ------------------------------------------------------------------ named pipes

/// The process id of the server end of a connected pipe.
pub fn pipe_server_pid(pipe: HANDLE) -> Result<u32> {
    let mut pid = 0u32;
    // SAFETY: a connected pipe handle owned by the caller.
    if unsafe { windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId(pipe, &mut pid) } == 0 {
        bail!("GetNamedPipeServerProcessId: Fehler {}", unsafe { GetLastError() });
    }
    Ok(pid)
}

// ------------------------------------------------------------------ Credential Manager

/// Writes a generic credential `target` (persisted on this machine only).
pub fn cred_write(target: &str, user: &str, secret: &[u8]) -> Result<()> {
    use windows_sys::Win32::Security::Credentials::{CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC};
    let mut t = wide(target);
    let mut u = wide(user);
    let mut blob = secret.to_vec();
    let c = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: t.as_mut_ptr(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: u.as_mut_ptr(),
        ..Default::default()
    };
    // SAFETY: all pointers point into buffers alive during the call.
    let ok = unsafe { CredWriteW(&c, 0) } != 0;
    blob.iter_mut().for_each(|b| *b = 0);
    if !ok {
        bail!("Anmeldeinformationsverwaltung: Schreiben fehlgeschlagen (Fehler {})", unsafe { GetLastError() });
    }
    Ok(())
}

/// Reads the generic credential `target`; None when there is none.
pub fn cred_read(target: &str) -> Result<Option<Vec<u8>>> {
    use windows_sys::Win32::Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC};
    let t = wide(target);
    let mut c: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: NUL-terminated name, out pointer to a local, freed with CredFree.
    if unsafe { CredReadW(t.as_ptr(), CRED_TYPE_GENERIC, 0, &mut c) } == 0 {
        let e = unsafe { GetLastError() };
        if e == ERROR_NOT_FOUND {
            return Ok(None);
        }
        bail!("Anmeldeinformationsverwaltung: Lesen fehlgeschlagen (Fehler {e})");
    }
    // SAFETY: CredReadW returned a valid credential.
    let v = unsafe {
        let (p, n) = ((*c).CredentialBlob, (*c).CredentialBlobSize as usize);
        // an empty credential may have no blob at all
        let blob = if p.is_null() || n == 0 { Vec::new() } else { std::slice::from_raw_parts(p, n).to_vec() };
        CredFree(c as *const c_void);
        blob
    };
    Ok(Some(v))
}

/// Deletes the generic credential `target` (none there: fine).
pub fn cred_delete(target: &str) -> Result<()> {
    use windows_sys::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};
    let t = wide(target);
    // SAFETY: NUL-terminated name.
    if unsafe { CredDeleteW(t.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        let e = unsafe { GetLastError() };
        if e != ERROR_NOT_FOUND {
            bail!("Anmeldeinformationsverwaltung: Löschen fehlgeschlagen (Fehler {e})");
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ registry (HKCU)

/// Sets the string value `name` (None: the default value) of `HKCU\<key>`, creating the key.
pub fn reg_set(key: &str, name: Option<&str>, value: &str) -> Result<()> {
    use windows_sys::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
    let k = wide(key);
    let n = name.map(wide);
    let v = wide(value);
    // SAFETY: NUL-terminated strings; the data size includes the terminating NUL.
    let rc = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()), REG_SZ, v.as_ptr() as *const c_void, (v.len() * 2) as u32)
    };
    if rc != 0 {
        bail!("Registrierung HKCU\\{key}: Schreiben fehlgeschlagen (Fehler {rc})");
    }
    Ok(())
}

/// The string value `name` (None: default) of `HKCU\<key>`; None when missing.
pub fn reg_get(key: &str, name: Option<&str>) -> Result<Option<String>> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let k = wide(key);
    let n = name.map(wide);
    let np = n.as_ref().map_or(std::ptr::null(), |n| n.as_ptr());
    let mut len = 0u32;
    // SAFETY: size query.
    let rc = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), np, RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut len) };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if rc != 0 {
        bail!("Registrierung HKCU\\{key}: Lesen fehlgeschlagen (Fehler {rc})");
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: buffer of `len` bytes.
    let rc = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), np, RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut c_void, &mut len) };
    if rc != 0 {
        bail!("Registrierung HKCU\\{key}: Lesen fehlgeschlagen (Fehler {rc})");
    }
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    Ok(Some(String::from_utf16_lossy(&buf[..end])))
}

/// Deletes the value `name` of `HKCU\<key>` (missing: fine).
pub fn reg_delete_value(key: &str, name: &str) -> Result<()> {
    use windows_sys::Win32::System::Registry::{RegDeleteKeyValueW, HKEY_CURRENT_USER};
    let (k, n) = (wide(key), wide(name));
    // SAFETY: NUL-terminated strings.
    let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr()) };
    if rc != 0 && rc != ERROR_FILE_NOT_FOUND {
        bail!("Registrierung HKCU\\{key}: Löschen von {name} fehlgeschlagen (Fehler {rc})");
    }
    Ok(())
}

/// Deletes `HKCU\<key>` itself with everything below it (missing: fine).
pub fn reg_delete_tree(key: &str) -> Result<()> {
    use windows_sys::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
    let k = wide(key);
    // SAFETY: NUL-terminated string.
    let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr()) };
    if rc != 0 && rc != ERROR_FILE_NOT_FOUND {
        bail!("Registrierung HKCU\\{key}: Löschen fehlgeschlagen (Fehler {rc})");
    }
    Ok(())
}

// ------------------------------------------------------------------ processes

/// The processes of the current user other than this one: (pid, image name, command line).
/// The command line is empty when it cannot be read.
pub fn my_processes() -> Result<Vec<(u32, String, String)>> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    // ERROR_BAD_LENGTH while processes are being created: try again (as documented)
    let mut tries = 0;
    let snap = loop {
        // SAFETY: plain call; closed by Owned.
        let snap = Owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) });
        if snap.0 != INVALID_HANDLE_VALUE {
            break snap;
        }
        let e = unsafe { GetLastError() };
        tries += 1;
        if e != windows_sys::Win32::Foundation::ERROR_BAD_LENGTH || tries > 20 {
            bail!("Prozessliste nicht lesbar: Fehler {e}");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    // SAFETY: pseudo handle.
    let mine = token_user(unsafe { GetCurrentProcess() })?;
    let me = std::process::id();
    let mut out = Vec::new();
    let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    // SAFETY: valid snapshot, entry with dwSize set.
    let mut more = unsafe { Process32FirstW(snap.0, &mut e) } != 0;
    if !more {
        bail!("Prozessliste leer: Fehler {}", unsafe { GetLastError() });
    }
    while more {
        let pid = e.th32ProcessID;
        let end = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
        let image = String::from_utf16_lossy(&e.szExeFile[..end]);
        if pid != 0 && pid != me {
            // SAFETY: plain call; closed by Owned.
            let h = Owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) });
            if !h.0.is_null() {
                let same = token_user(h.0).is_ok_and(|theirs| unsafe { EqualSid(sid_of(&theirs), sid_of(&mine)) } != 0);
                if same {
                    out.push((pid, image, command_line(h.0).unwrap_or_default()));
                }
            }
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snap.0, &mut e) } != 0;
    }
    Ok(out)
}

/// The command line of a process (Windows 8.1 and later; needs only
/// PROCESS_QUERY_LIMITED_INFORMATION).
fn command_line(h: HANDLE) -> Option<String> {
    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
    use windows_sys::Win32::Foundation::UNICODE_STRING;
    let mut len = 0u32;
    // SAFETY: size query (returns STATUS_INFO_LENGTH_MISMATCH with the size).
    unsafe { NtQueryInformationProcess(h, ProcessCommandLineInformation, std::ptr::null_mut(), 0, &mut len) };
    if len == 0 || len > 1 << 20 {
        return None;
    }
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: buffer of at least `len` bytes, aligned for UNICODE_STRING.
    let st = unsafe { NtQueryInformationProcess(h, ProcessCommandLineInformation, buf.as_mut_ptr() as *mut c_void, len, &mut len) };
    if st < 0 {
        return None;
    }
    // SAFETY: the buffer starts with a UNICODE_STRING whose text lies inside the buffer.
    unsafe {
        let us = &*(buf.as_ptr() as *const UNICODE_STRING);
        if us.Buffer.is_null() {
            return Some(String::new());
        }
        let s = std::slice::from_raw_parts(us.Buffer, us.Length as usize / 2);
        Some(OsString::from_wide(s).to_string_lossy().into_owned())
    }
}

// ------------------------------------------------------------------ console, messages

/// Leaves the console when it was opened only for this process (started from
/// the Run key, the URL protocol or a shortcut without the launcher, not from
/// a terminal): its window closes right away.
pub fn leave_own_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut pids = [0u32; 4];
    // SAFETY: buffer of 4 entries.
    let n = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) };
    if n == 1 {
        // SAFETY: plain call.
        unsafe { FreeConsole() };
    }
}

/// Whether this process has no console window to write to (started by the
/// launcher, detached, or after [`leave_own_console`]).
pub fn without_console() -> bool {
    use windows_sys::Win32::System::Console::GetConsoleWindow;
    // SAFETY: plain call.
    unsafe { GetConsoleWindow() }.is_null()
}

/// From now on stderr and stdout go to the file `log` (appended; a log over
/// 1 MiB is kept as `.log.old` and started anew).
pub fn log_to(log: &Path) {
    use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
    if let Some(dir) = log.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(log).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::rename(log, log.with_extension("log.old"));
    }
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
        use std::os::windows::io::IntoRawHandle;
        let h = f.into_raw_handle();
        // SAFETY: a file handle that stays open for the rest of the process.
        unsafe {
            SetStdHandle(STD_ERROR_HANDLE, h as HANDLE);
            SetStdHandle(STD_OUTPUT_HANDLE, h as HANDLE);
        }
    }
}

/// A message box (blocks until it is closed).
pub fn message_box(title: &str, body: &str, warning: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST};
    let (t, b) = (wide(title), wide(body));
    let icon = if warning { MB_ICONWARNING } else { MB_ICONINFORMATION };
    // SAFETY: NUL-terminated strings, no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), b.as_ptr(), t.as_ptr(), MB_OK | icon | MB_SETFOREGROUND | MB_TOPMOST) };
}

/// An error text for a Win32 error code.
#[allow(dead_code)]
pub fn last_error() -> anyhow::Error {
    anyhow!("{}", std::io::Error::last_os_error())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn sid_and_own_process() {
        let sid = user_sid().unwrap();
        assert!(sid.starts_with("S-1-5-"), "{sid}");
        assert!(process_is_mine(std::process::id()).unwrap());
    }

    #[test]
    fn folders_only_for_me() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("privat");
        std::fs::create_dir(&dir).unwrap();
        assert!(!is_only_me(&dir), "inherited rights of the temp folder");
        restrict_to_me(&dir).unwrap();
        assert!(is_only_me(&dir));
        let sddl = dacl_sddl(&dir).unwrap();
        let me = me_in_sddl().unwrap();
        // protected (not inherited from the temp folder), the user and SYSTEM only
        assert!(sddl.starts_with("D:P"), "{sddl}");
        let t = trustees(&sddl);
        assert!(t.contains(&me) && t.contains(&"SY".to_string()), "{sddl} ({me})");
        assert!(t.iter().all(|x| *x == me || x == "SY"), "{sddl} ({me})");
        // a file created inside inherits it
        std::fs::write(dir.join("f"), "x").unwrap();
        let f = dacl_sddl(&dir.join("f")).unwrap();
        assert!(trustees(&f).iter().all(|x| *x == me || x == "SY") && trustees(&f).contains(&me), "{f}");
    }

    #[test]
    fn credentials_round_trip() {
        let target = format!("elager-cli-test-{}-{}:https://e.lan|anna", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
        assert_eq!(cred_read(&target).unwrap(), None);
        cred_write(&target, "anna", b"geheim").unwrap();
        assert_eq!(cred_read(&target).unwrap().as_deref(), Some(&b"geheim"[..]));
        cred_write(&target, "anna", b"neu").unwrap();
        assert_eq!(cred_read(&target).unwrap().as_deref(), Some(&b"neu"[..]));
        cred_delete(&target).unwrap();
        assert_eq!(cred_read(&target).unwrap(), None);
        cred_delete(&target).unwrap();
    }

    #[test]
    fn registry_round_trip() {
        let key = format!("Software\\elager-cli-test-{}", std::process::id());
        assert_eq!(reg_get(&key, None).unwrap(), None);
        reg_set(&format!("{key}\\shell\\open\\command"), None, "\"C:\\x y\\elager-cli.exe\" open-url -- \"%1\"").unwrap();
        reg_set(&key, Some("URL Protocol"), "").unwrap();
        assert_eq!(reg_get(&format!("{key}\\shell\\open\\command"), None).unwrap().as_deref(), Some("\"C:\\x y\\elager-cli.exe\" open-url -- \"%1\""));
        assert_eq!(reg_get(&key, Some("URL Protocol")).unwrap().as_deref(), Some(""));
        reg_delete_value(&key, "URL Protocol").unwrap();
        assert_eq!(reg_get(&key, Some("URL Protocol")).unwrap(), None);
        reg_delete_tree(&key).unwrap();
        assert_eq!(reg_get(&format!("{key}\\shell\\open\\command"), None).unwrap(), None);
        reg_delete_tree(&key).unwrap();
    }

    #[test]
    fn command_lines_of_my_processes() {
        let marker = format!("elager-marker-{}", std::process::id());
        let mut ch = std::process::Command::new("cmd").args(["/c", &format!("ping -n 30 127.0.0.1 >nul & rem {marker}")]).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let ps = my_processes().unwrap();
        let found = ps.iter().find(|(pid, _, _)| *pid == ch.id()).expect("own child listed");
        assert!(found.1.eq_ignore_ascii_case("cmd.exe"), "{found:?}");
        assert!(found.2.contains(&marker), "{found:?}");
        assert!(!ps.iter().any(|(pid, _, _)| *pid == std::process::id()));
        ch.kill().unwrap();
        ch.wait().unwrap();
    }
}
