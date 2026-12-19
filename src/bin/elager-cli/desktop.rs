// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Desktop integration of elager-cli: notifications, the handler of
//! `elager://` links (`register-url`) and the daemon's autostart (`autostart`),
//! for Linux, macOS and Windows.
//!
//! | | Linux | macOS | Windows |
//! |---|---|---|---|
//! | notification | `notify-send` | `osascript` (`display notification`) | message box |
//! | link handler | `elager-cli-url.desktop` (package), `xdg-mime default` | app bundle `ElageR-Link.app` (`CFBundleURLTypes`), registered with LaunchServices | `HKCU\Software\Classes\elager` |
//! | autostart | systemd user unit `elager-cli.service` | LaunchAgent `~/Library/LaunchAgents/io.github.beerlesklopfer.elager-cli.plist` | `HKCU\…\Run`, value `elager-cli` |

// the entries of the other systems are built (and tested) everywhere
#![allow(dead_code)]

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// The URL scheme of the server's "In KiCad öffnen" links.
pub const SCHEME: &str = "elager";
/// Name of the autostart entry (systemd unit, Run value; LaunchAgent label below).
pub const AUTOSTART_NAME: &str = "elager-cli";
/// Label of the LaunchAgent and bundle identifier prefix on macOS.
pub const MAC_LABEL: &str = "io.github.beerlesklopfer.elager-cli";
/// The link helper's app bundle on macOS.
pub const MAC_APP: &str = "ElageR-Link.app";

// ------------------------------------------------------------------ notifications

/// Tells the user something (best effort). `wait`: return only when the user
/// has seen it (Windows message box of a short-lived process such as the link
/// helper; elsewhere notifications outlive the process anyway).
pub fn notify(title: &str, body: &str, critical: bool, wait: bool) {
    let body: String = body.lines().take(8).collect::<Vec<_>>().join("\n");
    #[cfg(windows)]
    {
        let (t, b) = (title.to_string(), body);
        if wait {
            crate::win::message_box(&t, &b, critical);
        } else {
            std::thread::spawn(move || crate::win::message_box(&t, &b, critical));
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (critical, wait);
        // title and text as arguments of the script, never inside its source
        let _ = std::process::Command::new("/usr/bin/osascript")
            .args(["-e", "on run argv", "-e", "display notification (item 2 of argv) with title (item 1 of argv)", "-e", "end run", "--"])
            .arg(title)
            .arg(body)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = wait;
        let mut c = std::process::Command::new("notify-send");
        c.args(["--app-name=ElagER", "--icon=elager-cli"]);
        if critical {
            c.arg("--urgency=critical");
        }
        let _ = c
            .arg("--")
            .arg(title)
            .arg(crate::linkhelper::escape_markup(&body))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// This program, with symbolic links resolved (the entries must keep working
/// when a link in PATH changes).
pub fn this_exe() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("Pfad von elager-cli nicht bestimmbar")?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    // Windows: no \\?\ prefix in registry entries
    #[cfg(windows)]
    let exe = PathBuf::from(plain_windows_path(&exe.to_string_lossy()));
    Ok(exe)
}

/// A verbatim Windows path as other programs read it: `\\?\UNC\srv\share\x`
/// → `\\srv\share\x`, `\\?\C:\x` → `C:\x`.
pub fn plain_windows_path(p: &str) -> String {
    if let Some(rest) = p.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        p.strip_prefix(r"\\?\").unwrap_or(p).to_string()
    }
}

/// The launcher without a console window next to elager-cli
/// (`elager-cli-launch.exe`), when it is there.
pub fn launcher_next_to(exe: &Path) -> Option<PathBuf> {
    Some(exe.with_file_name(LAUNCHER)).filter(|l| l.is_file())
}

/// File name of the Windows launcher.
pub const LAUNCHER: &str = "elager-cli-launch.exe";

// ------------------------------------------------------------------ Windows registry entries

/// Registry key of the URL protocol below HKCU.
pub fn win_protocol_key(scheme: &str) -> String {
    format!(r"Software\Classes\{scheme}")
}
/// Registry key of the autostart entries below HKCU.
pub const WIN_RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The values of the URL protocol: (subkey below the protocol key, value name
/// (None: default), data). `run`: the program the command starts – the
/// launcher without console when there is one, else elager-cli itself.
pub fn win_protocol_values(exe: &Path, run: &Path) -> Vec<(&'static str, Option<&'static str>, String)> {
    let (e, r) = (exe.display(), run.display());
    vec![
        ("", None, "URL:ElageR-Link".to_string()),
        ("", Some("URL Protocol"), String::new()),
        ("DefaultIcon", None, format!("\"{e}\",0")),
        (r"shell\open\command", None, format!("\"{r}\" open-url -- \"%1\"")),
    ]
}

/// The command of the autostart entry (`run`: launcher or elager-cli).
pub fn win_run_command(run: &Path) -> String {
    format!("\"{}\" daemon", run.display())
}

#[cfg(windows)]
fn win_register(scheme: &str, exe: &Path) -> Result<()> {
    let key = win_protocol_key(scheme);
    let run = launcher_next_to(exe).unwrap_or_else(|| exe.to_path_buf());
    for (sub, name, data) in win_protocol_values(exe, &run) {
        let k = if sub.is_empty() { key.clone() } else { format!(r"{key}\{sub}") };
        crate::win::reg_set(&k, name, &data)?;
    }
    Ok(())
}

// ------------------------------------------------------------------ macOS bundle and LaunchAgent

/// AppleScript text of a string (quotes and backslashes escaped).
fn applescript_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The source of the link helper applet: hands the link to `elager-cli
/// open-url` (`cli`: None = `Contents/MacOS/elager-cli` inside the bundle) in
/// the background, so the applet ends at once. The link reaches the shell only
/// as a quoted word (`quoted form of`).
pub fn mac_applet_source(cli: Option<&Path>) -> String {
    let cli = match cli {
        Some(p) => applescript_string(&p.to_string_lossy()),
        None => "(POSIX path of (path to me)) & \"Contents/MacOS/elager-cli\"".to_string(),
    };
    format!(
        "on open location theURL\n\tset cli to {cli}\n\ttry\n\t\tdo shell script quoted form of cli & \" open-url -- \" & quoted form of theURL & \" >/dev/null 2>&1 &\"\n\tend try\nend open location\n\non run\n\tdisplay dialog \"ElageR-Link öffnet elager://-Links aus dem Browser mit elager-cli.\" buttons {{\"OK\"}} default button 1\nend run\n"
    )
}

/// The keys the link helper's Info.plist needs: (key, plutil type, value).
pub fn mac_plist_entries(version: &str) -> Vec<(&'static str, &'static str, String)> {
    vec![
        ("CFBundleIdentifier", "-string", format!("{MAC_LABEL}.link")),
        ("CFBundleName", "-string", "ElageR-Link".into()),
        ("CFBundleShortVersionString", "-string", version.into()),
        ("LSUIElement", "-bool", "YES".into()),
        ("CFBundleURLTypes", "-json", format!(r#"[{{"CFBundleURLName":"ElageR-Link","CFBundleURLSchemes":["{SCHEME}"]}}]"#)),
    ]
}

/// Builds the link helper `app` with `osacompile`, sets the keys of
/// [`mac_plist_entries`] and signs it ad hoc again (the changed Info.plist
/// breaks the seal of the applet; Apple silicon runs no unsigned code). `cli`:
/// the elager-cli it calls (None: the one inside the bundle).
pub fn mac_build_applet(app: &Path, cli: Option<&Path>, version: &str) -> Result<()> {
    let dir = app.parent().context("Ungültiger Ort für die App")?;
    std::fs::create_dir_all(dir)?;
    let script = dir.join(format!(".elager-link-{}.applescript", std::process::id()));
    std::fs::write(&script, mac_applet_source(cli))?;
    if app.exists() {
        std::fs::remove_dir_all(app)?;
    }
    let st = std::process::Command::new("/usr/bin/osacompile").arg("-o").arg(app).arg(&script).status();
    let _ = std::fs::remove_file(&script);
    if !st.is_ok_and(|s| s.success()) {
        bail!("osacompile konnte {} nicht bauen", app.display());
    }
    let plist = app.join("Contents/Info.plist");
    for (key, kind, value) in mac_plist_entries(version) {
        let st = std::process::Command::new("/usr/bin/plutil").args(["-replace", key, kind, &value]).arg(&plist).status();
        if !st.is_ok_and(|s| s.success()) {
            bail!("plutil: {key} in {} nicht setzbar", plist.display());
        }
    }
    let _ = std::process::Command::new("/usr/bin/codesign").args(["--force", "--deep", "--sign", "-"]).arg(app).stderr(std::process::Stdio::null()).status();
    Ok(())
}

/// The LaunchAgent of the daemon.
pub fn mac_launch_agent(exe: &Path, log: &Path) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- elager-cli daemon of this user (elager-cli autostart on|off) -->
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{MAC_LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>daemon</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<!-- restart after a crash or an error, not after a clean end; "another daemon
	     runs" ends with 0 here (ELAGER_CLI_UNDER_LAUNCHD) -->
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>ThrottleInterval</key>
	<integer>10</integer>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>EnvironmentVariables</key>
	<dict>
		<key>PATH</key>
		<string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
		<!-- another daemon already runs: end with 0, not 6, so launchd does not restart it -->
		<key>ELAGER_CLI_UNDER_LAUNCHD</key>
		<string>1</string>
	</dict>
	<key>StandardOutPath</key>
	<string>{}</string>
	<key>StandardErrorPath</key>
	<string>{}</string>
</dict>
</plist>
"#,
        esc(&exe.to_string_lossy()),
        esc(&log.to_string_lossy()),
        esc(&log.to_string_lossy())
    )
}

#[cfg(target_os = "macos")]
fn home() -> Result<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).context("HOME ist nicht gesetzt")
}

#[cfg(target_os = "macos")]
const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

/// The app bundle this program lies in (`…/X.app/Contents/MacOS/elager-cli`).
pub fn enclosing_app(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && app.extension()? == "app").then(|| app.to_path_buf())
}

// ------------------------------------------------------------------ commands

/// `elager-cli register-url [--remove]`: makes this program the handler of
/// `elager://` links for the current user.
pub fn register_url(remove: bool) -> Result<String> {
    let exe = this_exe()?;
    #[cfg(windows)]
    {
        let key = win_protocol_key(SCHEME);
        if remove {
            crate::win::reg_delete_tree(&key)?;
            return Ok(format!("elager://-Links abgemeldet (HKCU\\{key} entfernt)"));
        }
        win_register(SCHEME, &exe)?;
        Ok(format!("elager://-Links öffnet jetzt {} (HKCU\\{key}); beim ersten Klick fragt der Browser nach", exe.display()))
    }
    #[cfg(target_os = "macos")]
    {
        let own = home()?.join("Applications").join(MAC_APP);
        if remove {
            // the packaged bundle elager-cli lies in, too
            if let Some(app) = enclosing_app(&exe) {
                let _ = std::process::Command::new(LSREGISTER).arg("-u").arg(&app).status();
            }
            let _ = std::process::Command::new(LSREGISTER).arg("-u").arg(&own).status();
            if own.exists() {
                std::fs::remove_dir_all(&own)?;
            }
            return Ok(format!("{} entfernt und abgemeldet", own.display()));
        }
        // inside the packaged bundle: register that one; else build an own applet
        let app = match enclosing_app(&exe) {
            Some(app) => app,
            None => {
                mac_build_applet(&own, Some(&exe), crate::buildinfo::VERSION)?;
                own
            }
        };
        let st = std::process::Command::new(LSREGISTER).arg("-f").arg(&app).status();
        if !st.is_ok_and(|s| s.success()) {
            bail!("lsregister konnte {} nicht anmelden", app.display());
        }
        Ok(format!("elager://-Links öffnet jetzt {} (ruft {} auf)", app.display(), exe.display()))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = exe;
        if remove {
            bail!("Unter Linux bringt das Paket elager-cli den Link-Helfer mit (elager-cli-url.desktop); abwählen über die Standardanwendungen des Desktops");
        }
        let st = std::process::Command::new("xdg-mime").args(["default", "elager-cli-url.desktop", "x-scheme-handler/elager"]).status();
        if !st.is_ok_and(|s| s.success()) {
            bail!("xdg-mime default elager-cli-url.desktop x-scheme-handler/elager fehlgeschlagen (Paket elager-cli installiert?)");
        }
        Ok("elager://-Links öffnet jetzt elager-cli-url.desktop".into())
    }
}

/// `elager-cli autostart on|off|status`.
pub fn autostart(action: &str) -> Result<String> {
    let exe = this_exe()?;
    #[cfg(windows)]
    {
        match action {
            "on" => {
                let run = launcher_next_to(&exe).unwrap_or_else(|| exe.clone());
                crate::win::reg_set(WIN_RUN_KEY, Some(AUTOSTART_NAME), &win_run_command(&run))?;
                crate::commands::start_daemon()?;
                Ok(format!("Daemon startet bei jeder Anmeldung (HKCU\\{WIN_RUN_KEY}, {AUTOSTART_NAME}) und läuft jetzt"))
            }
            "off" => {
                crate::win::reg_delete_value(WIN_RUN_KEY, AUTOSTART_NAME)?;
                Ok("Autostart aus; ein laufender Daemon läuft bis zur Abmeldung weiter (beenden im Task-Manager)".into())
            }
            _ => Ok(match crate::win::reg_get(WIN_RUN_KEY, Some(AUTOSTART_NAME))? {
                Some(cmd) => format!("Autostart an: {cmd}"),
                None => "Autostart aus".into(),
            }),
        }
    }
    #[cfg(target_os = "macos")]
    {
        let agents = home()?.join("Library/LaunchAgents");
        let plist = agents.join(format!("{MAC_LABEL}.plist"));
        // SAFETY: getuid has no preconditions.
        let domain = format!("gui/{}", unsafe { libc::getuid() });
        let launchctl = |args: &[&str]| std::process::Command::new("/bin/launchctl").args(args).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        match action {
            "on" => {
                let log = home()?.join("Library/Logs/elager-cli.log");
                std::fs::create_dir_all(&agents)?;
                if let Some(d) = log.parent() {
                    std::fs::create_dir_all(d)?;
                }
                std::fs::write(&plist, mac_launch_agent(&exe, &log))?;
                launchctl(&["bootout", &format!("{domain}/{MAC_LABEL}")]);
                if !launchctl(&["bootstrap", &domain, &plist.to_string_lossy()]) {
                    bail!("launchctl bootstrap {domain} {} fehlgeschlagen", plist.display());
                }
                Ok(format!("Daemon startet bei jeder Anmeldung ({}) und läuft jetzt; Protokoll {}", plist.display(), log.display()))
            }
            "off" => {
                launchctl(&["bootout", &format!("{domain}/{MAC_LABEL}")]);
                if plist.exists() {
                    std::fs::remove_file(&plist)?;
                }
                Ok("Autostart aus; der Daemon von launchd ist beendet (ein von Hand gestarteter läuft weiter)".into())
            }
            _ => Ok(if plist.exists() { format!("Autostart an: {}", plist.display()) } else { "Autostart aus".into() }),
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = exe;
        let args: &[&str] = match action {
            "on" => &["--user", "enable", "--now", "elager-cli.service"],
            "off" => &["--user", "disable", "--now", "elager-cli.service"],
            _ => &["--user", "is-enabled", "elager-cli.service"],
        };
        let o = std::process::Command::new("systemctl").args(args).output().context("systemctl nicht startbar")?;
        let text = String::from_utf8_lossy(&o.stdout).trim().to_string();
        match action {
            "on" | "off" if !o.status.success() => bail!("systemctl {}: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim()),
            "on" => Ok("Daemon startet bei jeder Anmeldung (systemd-Benutzer-Unit elager-cli.service) und läuft jetzt".into()),
            "off" => Ok("Autostart aus, Daemon beendet (systemd-Benutzer-Unit elager-cli.service)".into()),
            _ => Ok(format!("Autostart: {}", if text.is_empty() { "unbekannt".into() } else { text })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_of_each_system() {
        let exe = Path::new(r"C:\Users\a b\AppData\Local\Programs\elager-cli\elager-cli.exe");
        let v = win_protocol_values(exe, exe);
        assert!(v.contains(&("", Some("URL Protocol"), String::new())));
        assert!(v.contains(&(r"shell\open\command", None, r#""C:\Users\a b\AppData\Local\Programs\elager-cli\elager-cli.exe" open-url -- "%1""#.to_string())));
        // with the launcher: the command starts it, the icon stays elager-cli's
        let l = Path::new(r"C:\P\elager-cli-launch.exe");
        let v = win_protocol_values(exe, l);
        assert!(v.contains(&(r"shell\open\command", None, r#""C:\P\elager-cli-launch.exe" open-url -- "%1""#.to_string())));
        assert!(v.iter().any(|(k, _, d)| *k == "DefaultIcon" && d.contains("elager-cli.exe")));
        assert_eq!(win_run_command(l), r#""C:\P\elager-cli-launch.exe" daemon"#);
        assert_eq!(plain_windows_path(r"\\?\UNC\srv\share\x\elager-cli.exe"), r"\\srv\share\x\elager-cli.exe");
        assert_eq!(plain_windows_path(r"\\?\C:\x\elager-cli.exe"), r"C:\x\elager-cli.exe");
        assert_eq!(plain_windows_path(r"C:\x"), r"C:\x");
        assert_eq!(win_protocol_key("elager"), r"Software\Classes\elager");
        assert_eq!(win_run_command(exe), r#""C:\Users\a b\AppData\Local\Programs\elager-cli\elager-cli.exe" daemon"#);
        // the applet: the link only as a quoted word; a path with quotes stays a string
        let src = mac_applet_source(Some(Path::new("/Users/a/bin/elager \"cli\"")));
        assert!(src.contains(r#"set cli to "/Users/a/bin/elager \"cli\"""#), "{src}");
        assert!(src.contains("quoted form of theURL") && src.contains("on open location"), "{src}");
        assert!(mac_applet_source(None).contains("Contents/MacOS/elager-cli"));
        let e = mac_plist_entries("0.2.1");
        assert!(e.iter().any(|(k, _, v)| *k == "CFBundleURLTypes" && v.contains("\"elager\"")));
        let la = mac_launch_agent(Path::new("/Applications/ElageR-Link.app/Contents/MacOS/elager-cli"), Path::new("/Users/a/Library/Logs/elager-cli.log"));
        assert!(la.contains("<string>io.github.beerlesklopfer.elager-cli</string>") && la.contains("<string>daemon</string>"), "{la}");
        assert!(la.contains("<key>ELAGER_CLI_UNDER_LAUNCHD</key>") && la.contains("<key>SuccessfulExit</key>"), "{la}");
        assert_eq!(enclosing_app(Path::new("/Applications/ElageR-Link.app/Contents/MacOS/elager-cli")), Some(PathBuf::from("/Applications/ElageR-Link.app")));
        assert_eq!(enclosing_app(Path::new("/usr/local/bin/elager-cli")), None);
    }

    /// The URL protocol and the autostart value really land in the registry
    /// (below a test name, removed again).
    #[cfg(windows)]
    #[test]
    fn registry_entries_round_trip() {
        let scheme = format!("elager-test-{}", std::process::id());
        let exe = this_exe().unwrap();
        win_register(&scheme, &exe).unwrap();
        let key = win_protocol_key(&scheme);
        assert_eq!(crate::win::reg_get(&format!(r"{key}\shell\open\command"), None).unwrap(), Some(format!("\"{}\" open-url -- \"%1\"", exe.display())));
        assert_eq!(crate::win::reg_get(&key, Some("URL Protocol")).unwrap().as_deref(), Some(""));
        crate::win::reg_delete_tree(&key).unwrap();
        assert_eq!(crate::win::reg_get(&key, None).unwrap(), None);
        let name = format!("elager-cli-test-{}", std::process::id());
        crate::win::reg_set(WIN_RUN_KEY, Some(&name), &win_run_command(&exe)).unwrap();
        assert!(crate::win::reg_get(WIN_RUN_KEY, Some(&name)).unwrap().unwrap().ends_with("\" daemon"));
        crate::win::reg_delete_value(WIN_RUN_KEY, &name).unwrap();
        assert_eq!(crate::win::reg_get(WIN_RUN_KEY, Some(&name)).unwrap(), None);
    }

    /// The PE subsystem of a Windows program (2: GUI, 3: console).
    #[cfg(windows)]
    fn pe_subsystem(path: &Path) -> u16 {
        let b = std::fs::read(path).unwrap();
        assert_eq!(&b[..2], b"MZ");
        let pe = u32::from_le_bytes(b[0x3c..0x40].try_into().unwrap()) as usize;
        assert_eq!(&b[pe..pe + 4], b"PE\0\0");
        // optional header after the 4-byte signature and the 20-byte file header;
        // Subsystem at offset 68 for PE32 and PE32+ alike
        let opt = pe + 24;
        u16::from_le_bytes(b[opt + 68..opt + 70].try_into().unwrap())
    }

    /// The launcher (built next to elager-cli by `cargo build --bin elager-cli
    /// --bin elager-cli-launch`, as the CI does): a GUI-subsystem program that
    /// hands its arguments on and ends with the exit code of what it started.
    #[cfg(windows)]
    #[test]
    fn launcher_without_console() {
        // the test exe lies below target\debug (deps\ or build\<pkg>\<hash>\out\,
        // depending on the cargo layout): the nearest ancestor with the launcher
        let me = std::env::current_exe().unwrap();
        let dir = me.ancestors().skip(1).find(|d| d.join(LAUNCHER).is_file()).unwrap_or_else(|| me.parent().unwrap().parent().unwrap()).to_path_buf();
        let launcher = dir.join(LAUNCHER);
        let cli = dir.join("elager-cli.exe");
        if !launcher.is_file() || !cli.is_file() {
            assert!(std::env::var_os("CI").is_none(), "{} or {} missing – the CI builds both before the tests", launcher.display(), cli.display());
            eprintln!("übersprungen: {} nicht gebaut", launcher.display());
            return;
        }
        assert_eq!(pe_subsystem(&launcher), 2, "GUI subsystem: no console window");
        assert_eq!(pe_subsystem(&cli), 3, "elager-cli stays a console program");
        assert_eq!(launcher_next_to(&cli), Some(launcher.clone()));
        // arguments and exit code pass through (a stand-in program in debug builds)
        let st = std::process::Command::new(&launcher).args(["/c", "exit", "7"]).env("ELAGER_CLI_LAUNCH_TARGET", "cmd.exe").status().unwrap();
        assert_eq!(st.code(), Some(7));
        // an argument with a space reaches cmd as one (relative file name in the
        // working directory: cmd does not understand the \" escapes of embedded
        // quotes that Rust and the CRT use)
        let wd = tempfile::tempdir().unwrap();
        let st = std::process::Command::new(&launcher)
            .args(["/c", "echo weiter>marker.txt"])
            .current_dir(wd.path())
            .env("ELAGER_CLI_LAUNCH_TARGET", "cmd.exe")
            .status()
            .unwrap();
        assert_eq!(st.code(), Some(0));
        assert_eq!(std::fs::read_to_string(wd.path().join("marker.txt")).unwrap().trim(), "weiter");
        // the real elager-cli next to it: a wrong call gives clap's 2, --version 0
        let run = |args: &[&str]| std::process::Command::new(&launcher).args(args).env_remove("ELAGER_CLI_LAUNCH_TARGET").status().unwrap().code();
        assert_eq!(run(&["--version"]), Some(0));
        assert_eq!(run(&["autostart", "vielleicht"]), Some(2));
    }

    /// The applet builds and declares the scheme; the LaunchAgent is a valid plist.
    #[cfg(target_os = "macos")]
    #[test]
    fn applet_and_launch_agent_on_macos() {
        let d = tempfile::tempdir().unwrap();
        let app = d.path().join(MAC_APP);
        mac_build_applet(&app, Some(Path::new("/usr/local/bin/elager-cli")), "0.2.1").unwrap();
        let plist = app.join("Contents/Info.plist");
        let get = |k: &str| String::from_utf8(std::process::Command::new("/usr/bin/plutil").args(["-extract", k, "raw", "-o", "-"]).arg(&plist).output().unwrap().stdout).unwrap();
        assert_eq!(get("CFBundleURLTypes.0.CFBundleURLSchemes.0").trim(), "elager");
        assert_eq!(get("CFBundleIdentifier").trim(), "io.github.beerlesklopfer.elager-cli.link");
        assert!(app.join("Contents/MacOS/applet").is_file() || app.join("Contents/MacOS").read_dir().unwrap().next().is_some());
        let la = d.path().join("agent.plist");
        std::fs::write(&la, mac_launch_agent(Path::new("/x/elager-cli"), Path::new("/x/log"))).unwrap();
        assert!(std::process::Command::new("/usr/bin/plutil").arg("-lint").arg(&la).status().unwrap().success());
    }
}
