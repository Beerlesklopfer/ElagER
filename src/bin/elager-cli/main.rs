// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `elager-cli` – the ElagER client of a workstation (package `elager-cli`).
//!
//! One program, two roles:
//! - **client** (the commands): login/status/logout like kinit/klist/kdestroy,
//!   the link helper `open-url`, and ElagER-level administration of the server
//!   (`server status|reload|unlock`) over its API;
//! - **daemon** (`elager-cli daemon`, run by the systemd user unit
//!   `elager-cli.service`): one per user and workstation, keeps the session
//!   renewed, answers the client on a local socket, keeps the library clone in
//!   sync ([`libsync`]) and runs "In KiCad öffnen" with a git checkout of the
//!   project ([`projsync`]).
//!
//! It has no database and reads no database configuration: everything goes
//! through the server's HTTP API (git over its smart-HTTP endpoints). Modules
//! shared with the server (`httpc`, `linkhelper`, `kicadprog`, `gitpaths`, `clihelp`,
//! `prompt`, `buildinfo`) are included from `src/` as files; none of them
//! touches the database.

#[allow(dead_code)]
#[path = "../../buildinfo.rs"]
mod buildinfo;
#[path = "../../clihelp.rs"]
mod clihelp;
#[allow(dead_code)]
#[path = "../../gitpaths.rs"]
mod gitpaths;
#[allow(dead_code)]
#[path = "../../httpc.rs"]
mod httpc;
#[allow(dead_code)]
#[path = "../../kicadprog.rs"]
mod kicadprog;
#[allow(dead_code)]
#[path = "../../linkhelper.rs"]
mod linkhelper;
#[allow(dead_code)]
#[path = "../../prompt.rs"]
mod prompt;
#[allow(dead_code)]
#[path = "../../tls.rs"]
mod tls;

mod client;
mod commands;
mod daemon;
mod desktop;
mod gitc;
mod helptexts;
mod ipc;
mod kicadsetup;
mod libsync;
mod paths;
mod projsync;
mod selfupdate;
mod sexpr;
mod store;
mod watch;
#[cfg(windows)]
mod win;

use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "elager-cli",
    // help text wrapped at the terminal width, at most 80 columns
    max_term_width = 80,
    version = buildinfo::long_static(),
    about = "ElagER-Arbeitsplatz: Anmeldung am ElagER-Server, Link-Helfer für KiCad, Verwaltung des Servers",
    after_help = "Rückgabewerte: 0 in Ordnung, 1 Fehler, 2 Aufruf falsch, 3 nicht angemeldet oder Sitzung abgelaufen, \
                  4 keine Berechtigung, 5 Server nicht erreichbar, 6 Daemon läuft bereits"
)]
// The help shown comes from helptexts (five languages, see clihelp); the doc
// comments below are the German source of those texts.
pub struct Cli {
    /// Adresse des ElagER-Servers (z. B. https://elager.example); sonst die der Anmeldung
    /// oder [Server] Url der elager-cli.ini.
    #[arg(long, global = true, env = "ELAGER_SERVER", value_name = "URL")]
    pub server: Option<String>,
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Am Server anmelden (wie kinit): fragt das Kennwort ab und legt nur eine
    /// befristete Sitzung ab, nie das Kennwort.
    Login {
        /// ElagER-Benutzername (Standard: der zuletzt angemeldete, sonst der Anmeldename am Rechner).
        #[arg(long, short = 'u', value_name = "NAME")]
        user: Option<String>,
    },
    /// Anmeldung und Daemon anzeigen (wie klist); Rückgabewert 3 ohne gültige Sitzung.
    Status,
    /// Abmelden (wie kdestroy): Sitzung auf dem Server beenden und hier löschen.
    Logout,
    /// Den Daemon im Vordergrund starten (das macht die Benutzer-Unit elager-cli.service).
    Daemon,
    /// Einen elager://-Link öffnen (KiCad-Projekt vom ElagER-Server); vom Desktop
    /// für Links aus dem Browser aufgerufen. Mit project=<ID> sperrt der Daemon das
    /// Projekt, holt es per Git und lädt es nach KiCad wieder hoch; mit readonly=1
    /// (oder --read-only) nur lesend, ohne Sperre.
    OpenUrl {
        /// Der Link, z. B. elager://kicad?url=https%3A%2F%2Fserver%2Fdav%2F…&project=12
        url: String,
        /// Nur lesen: eigene Kopie ohne Sperre, wird nach KiCad gelöscht, nie hochgeladen
        /// (auch für ein Projekt, das jemand anderes gerade bearbeitet).
        #[arg(long)]
        read_only: bool,
    },
    /// Die eigenen KiCad-Bibliotheken (Git-Klon, vom Daemon nach dem Speichern abgeglichen).
    Library {
        #[command(subcommand)]
        cmd: LibraryCmd,
    },
    /// Projektkopien, die nach KiCad nicht hochgeladen werden konnten.
    Projects {
        #[command(subcommand)]
        cmd: ProjectsCmd,
    },
    /// Diesen elager-cli als Öffner der elager://-Links des Benutzers eintragen (Windows:
    /// HKCU\Software\Classes\elager, macOS: App ElageR-Link.app bei LaunchServices,
    /// Linux: xdg-mime für elager-cli-url.desktop).
    RegisterUrl {
        /// Den Eintrag wieder entfernen (Windows, macOS).
        #[arg(long)]
        remove: bool,
    },
    /// Den Daemon bei jeder Anmeldung starten (Windows: HKCU\…\Run, macOS: LaunchAgent,
    /// Linux: systemd-Benutzer-Unit elager-cli.service).
    Autostart {
        /// on: einschalten und jetzt starten, off: ausschalten, status: anzeigen.
        #[arg(value_parser = ["on", "off", "status"], default_value = "status")]
        action: String,
    },
    /// Den ElagER-Server verwalten (Status und Neu laden: Recht „Einstellungen“).
    Server {
        #[command(subcommand)]
        cmd: ServerCmd,
    },
}

#[derive(Subcommand, Debug)]
pub enum ServerCmd {
    /// Zustand des Servers: Version, Laufzeit, Datenbank, Sitzungen, Sperren.
    Status,
    /// Konfiguration neu laden: übernimmt, was im Betrieb änderbar ist, und nennt
    /// die Schlüssel, die einen Neustart brauchen.
    Reload,
    /// Sperre eines Projektordners aufheben (eigene: Recht „Projekte“, fremde: „Benutzer“).
    Unlock {
        /// Projekt-ID oder Pfad des Ordners unter /dav/ (auch als volle Adresse).
        target: String,
        /// Auch eine Sperre aufheben, die an einem anderen Arbeitsplatz genommen wurde.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum LibraryCmd {
    /// Die Bibliothek des Servers in den Ordner klonen ([Bibliothek] Ordner, Standard
    /// ~/.local/share/elager-cli/library); macht der Daemon auch von selbst.
    Clone,
    /// Ordner, Stand gegenüber dem Server, Änderungen, Konflikt.
    Status,
    /// Jetzt abgleichen: committen, holen, hochladen; hebt nach gelöstem Konflikt den Stopp auf.
    Sync,
    /// Einen vorhandenen Bibliotheksordner in den Klon kopieren und hochladen.
    Import {
        /// Der Ordner mit den Bibliotheken (Symbole, Footprints, 3D-Modelle).
        ordner: std::path::PathBuf,
    },
    /// KiCad auf die Bibliothek einrichten: Pfadvariable ELAGER_LIB und die Symbol- und
    /// Footprint-Bibliotheken des Klons in den globalen Bibliothekstabellen; Einträge, deren
    /// Bibliothek es im Klon nicht mehr gibt, werden entfernt. Ohne --apply wird nur
    /// gezeigt, was sich ändern würde.
    Setup {
        /// Nur zeigen, was sich ändern würde (Standard).
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        /// Ändern: Sicherung jeder Datei, dann atomar schreiben (nicht, solange KiCad läuft).
        #[arg(long)]
        apply: bool,
        /// KiCad-Version der Einstellungen (z. B. 9.0); sonst von kicad-cli oder der neueste Ordner.
        #[arg(long, value_name = "X.Y")]
        kicad_version: Option<String>,
        /// Bestätigt, dass kein KiCad-Programm läuft – nur nötig, wo elager-cli die Prozesse
        /// nicht auflisten kann.
        #[arg(long, requires = "apply")]
        kicad_closed: bool,
        /// Einträge mit ${ELAGER_LIB}, deren Bibliothek es im Klon nicht mehr gibt, stehen lassen
        /// (sonst werden sie entfernt).
        #[arg(long)]
        keep_stale: bool,
    },
    /// Das Lager als KiCad-HTTP-Bibliothek einrichten: die Datei ElageR.kicad_httplib mit dem
    /// eigenen Lese-Schlüssel vom Server holen und als Symbolbibliothek „ElageR“ (Typ HTTP) in
    /// die globale sym-lib-table eintragen. Ohne --apply wird nur gezeigt, was sich ändern würde.
    Httplib {
        /// Nur zeigen, was sich ändern würde (Standard).
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        /// Datei schreiben und eintragen (Sicherung der Tabelle; nicht, solange KiCad läuft).
        #[arg(long)]
        apply: bool,
        /// KiCad-Version der Einstellungen (z. B. 9.0); sonst von kicad-cli oder der neueste Ordner.
        #[arg(long, value_name = "X.Y")]
        kicad_version: Option<String>,
        /// Bestätigt, dass kein KiCad-Programm läuft – nur nötig, wo elager-cli die Prozesse
        /// nicht auflisten kann.
        #[arg(long, requires = "apply")]
        kicad_closed: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum ProjectsCmd {
    /// Projektkopien dieses Arbeitsplatzes mit Zustand (offen, nicht hochgeladen, Fehler).
    Status,
    /// Eine Kopie jetzt hochladen, Sperre freigeben und Kopie löschen.
    Push {
        /// Projekt-ID
        id: i64,
        /// Kopie einer Variante (Zweig variante/<Name>) statt der Hauptlinie.
        #[arg(long)]
        variant: Option<String>,
    },
    /// Eine Kopie verwerfen: Sperre freigeben und Kopie samt nicht hochgeladener Änderungen löschen; ohne Kopie die beiseitegelegten Kopien.
    Discard {
        /// Projekt-ID
        id: i64,
        /// Kopie einer Variante (Zweig variante/<Name>) statt der Hauptlinie.
        #[arg(long)]
        variant: Option<String>,
        /// Ohne Rückfrage.
        #[arg(long, short = 'y')]
        yes: bool,
        /// Beiseitegelegte Kopien auch mit nicht hochgeladenen Commits löschen.
        #[arg(long)]
        force: bool,
    },
}

/// Exit codes (also in `--help` and the man page).
pub mod exit {
    pub const ERROR: i32 = 1;
    pub const NOT_LOGGED_IN: i32 = 3;
    pub const FORBIDDEN: i32 = 4;
    pub const UNREACHABLE: i32 = 5;
    pub const ALREADY_RUNNING: i32 = 6;
}

/// Errors with their own exit code.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{0}")]
    NotLoggedIn(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    Unreachable(String),
    #[error("{0}")]
    AlreadyRunning(String),
}

pub fn exit_code(e: &anyhow::Error) -> i32 {
    match e.downcast_ref::<CliError>() {
        Some(CliError::NotLoggedIn(_)) => exit::NOT_LOGGED_IN,
        Some(CliError::Forbidden(_)) => exit::FORBIDDEN,
        Some(CliError::Unreachable(_)) => exit::UNREACHABLE,
        Some(CliError::AlreadyRunning(_)) => exit::ALREADY_RUNNING,
        None => exit::ERROR,
    }
}

fn main() {
    // help in the system language (clihelp)
    let cli: Cli = clihelp::parse(helptexts::TEXTS);
    // Windows: started without the launcher (elager-cli-launch.exe) from the Run
    // key or by the browser, the daemon and the link helper get a console window
    // of their own – leave it at once (the daemon logs to daemon.log in its
    // runtime folder once it is the one daemon of the user)
    #[cfg(windows)]
    if matches!(cli.cmd, Cmd::Daemon | Cmd::OpenUrl { .. }) {
        win::leave_own_console();
    }
    // the link helper is started by the browser: no runtime needed, errors as notification
    if let Cmd::OpenUrl { url, read_only } = &cli.cmd {
        let r = paths::Paths::from_env().and_then(|p| commands::open_url(&p, cli.server.as_deref(), url, *read_only));
        if let Err(e) = r {
            eprintln!("Fehler: {e:#}");
            std::process::exit(exit_code(&e));
        }
        return;
    }
    let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("Fehler: Laufzeitumgebung nicht startbar: {e}");
            std::process::exit(exit::ERROR);
        }
    };
    let daemon = matches!(cli.cmd, Cmd::Daemon);
    let r = paths::Paths::from_env().and_then(|p| rt.block_on(commands::run(cli, p)));
    if let Err(e) = r {
        eprintln!("Fehler: {e:#}");
        let code = exit_code(&e);
        // under launchd (LaunchAgent of `autostart on`) "another daemon runs" is
        // no failure: exit 0, so KeepAlive does not restart it every few seconds
        if daemon && code == exit::ALREADY_RUNNING && std::env::var_os("ELAGER_CLI_UNDER_LAUNCHD").is_some_and(|v| v == "1") {
            std::process::exit(0);
        }
        std::process::exit(code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("elager-cli").chain(args.iter().copied()))
    }

    #[test]
    fn arguments() {
        let c = parse(&["login", "--server", "https://e.lan", "--user", "anna"]).unwrap();
        assert_eq!(c.server.as_deref(), Some("https://e.lan"));
        assert!(matches!(c.cmd, Cmd::Login { user: Some(ref u) } if u == "anna"));
        // --server is global: also after the subcommand of a subcommand
        let c = parse(&["server", "unlock", "12", "--force", "--server", "https://x"]).unwrap();
        assert!(matches!(c.cmd, Cmd::Server { cmd: ServerCmd::Unlock { ref target, force: true } } if target == "12"));
        assert_eq!(c.server.as_deref(), Some("https://x"));
        assert!(matches!(parse(&["server", "reload"]).unwrap().cmd, Cmd::Server { cmd: ServerCmd::Reload }));
        assert!(matches!(parse(&["status"]).unwrap().cmd, Cmd::Status));
        assert!(matches!(parse(&["open-url", "elager://kicad?url=x"]).unwrap().cmd, Cmd::OpenUrl { .. }));
        assert!(matches!(parse(&["library", "import", "/x"]).unwrap().cmd, Cmd::Library { cmd: LibraryCmd::Import { .. } }));
        assert!(matches!(parse(&["library", "setup"]).unwrap().cmd, Cmd::Library { cmd: LibraryCmd::Setup { apply: false, dry_run: false, kicad_version: None, kicad_closed: false, keep_stale: false } }));
        assert!(matches!(parse(&["library", "setup", "--apply", "--kicad-version", "9.0"]).unwrap().cmd, Cmd::Library { cmd: LibraryCmd::Setup { apply: true, .. } }));
        assert!(parse(&["library", "setup", "--apply", "--dry-run"]).is_err());
        assert!(parse(&["library", "setup", "--kicad-closed"]).is_err());
        assert!(matches!(parse(&["library", "setup", "--keep-stale"]).unwrap().cmd, Cmd::Library { cmd: LibraryCmd::Setup { apply: false, keep_stale: true, .. } }));
        assert!(matches!(parse(&["library", "httplib"]).unwrap().cmd, Cmd::Library { cmd: LibraryCmd::Httplib { apply: false, .. } }));
        assert!(matches!(parse(&["library", "httplib", "--apply"]).unwrap().cmd, Cmd::Library { cmd: LibraryCmd::Httplib { apply: true, .. } }));
        assert!(parse(&["library", "httplib", "--apply", "--dry-run"]).is_err());
        assert!(matches!(parse(&["open-url", "--read-only", "elager://kicad?url=x"]).unwrap().cmd, Cmd::OpenUrl { read_only: true, .. }));
        assert!(matches!(parse(&["projects", "discard", "4", "-y"]).unwrap().cmd, Cmd::Projects { cmd: ProjectsCmd::Discard { id: 4, variant: None, yes: true, force: false } }));
        assert!(matches!(parse(&["projects", "discard", "4", "--force"]).unwrap().cmd, Cmd::Projects { cmd: ProjectsCmd::Discard { id: 4, variant: None, yes: false, force: true } }));
        assert!(matches!(parse(&["projects", "push", "4", "--variant", "RPI"]).unwrap().cmd, Cmd::Projects { cmd: ProjectsCmd::Push { id: 4, variant: Some(ref v) } } if v == "RPI"));
        assert!(parse(&["projects", "push", "x"]).is_err());
        assert!(matches!(parse(&["register-url"]).unwrap().cmd, Cmd::RegisterUrl { remove: false }));
        assert!(matches!(parse(&["register-url", "--remove"]).unwrap().cmd, Cmd::RegisterUrl { remove: true }));
        assert!(matches!(parse(&["autostart"]).unwrap().cmd, Cmd::Autostart { ref action } if action == "status"));
        assert!(matches!(parse(&["autostart", "on"]).unwrap().cmd, Cmd::Autostart { ref action } if action == "on"));
        assert!(parse(&["autostart", "vielleicht"]).is_err());
        // wrong calls: clap's exit code 2
        for bad in [&["server"][..], &["server", "unlock"], &["login", "extra"], &["gibtsnicht"]] {
            let e = parse(bad).unwrap_err();
            assert_eq!(e.exit_code(), 2, "{bad:?}");
        }
        Cli::command_for_tests().debug_assert();
    }

    impl Cli {
        fn command_for_tests() -> clap::Command {
            <Cli as clap::CommandFactory>::command()
        }
    }

    /// Every help text in all five languages, rendered within 80 columns.
    #[test]
    fn help_languages() {
        let cmd = Cli::command_for_tests();
        let problems = clihelp::check_table(&cmd, helptexts::TEXTS);
        assert!(problems.is_empty(), "{problems:#?}");
        let problems = clihelp::check_rendered(&cmd, helptexts::TEXTS);
        assert!(problems.is_empty(), "{problems:#?}");
        let root = |lang| clihelp::render_all(&cmd, helptexts::TEXTS, lang).remove(0).1;
        assert!(root(clihelp::Lang::En).starts_with("ElagER workstation client:"));
        assert!(root(clihelp::Lang::De).starts_with("ElagER-Arbeitsplatz:"));
        assert!(root(clihelp::Lang::Fr).starts_with("Poste de travail ElagER\u{a0}: connexion"));
        assert!(root(clihelp::Lang::Es).starts_with("Puesto de trabajo ElagER:"));
        assert!(root(clihelp::Lang::Pt).starts_with("Posto de trabalho ElagER:"));
        let de = root(clihelp::Lang::De);
        assert!(de.contains("Aufruf: elager-cli [OPTIONS] <BEFEHL>"), "{de}");
        assert!(de.contains("Befehle:\n") && de.contains("Optionen:\n"), "{de}");
        assert!(de.contains("[Umgebung: ELAGER_SERVER]"), "{de}");
        assert!(de.contains("Rückgabewerte: 0 in Ordnung"), "{de}");
        let all = clihelp::render_all(&cmd, helptexts::TEXTS, clihelp::Lang::Fr);
        let autostart = &all.iter().find(|(p, _)| p == "autostart").unwrap().1;
        assert!(autostart.contains("[valeurs possibles\u{a0}: on, off, status] [par défaut\u{a0}: status]"), "{autostart}");
        assert!(autostart.contains("Utilisation\u{a0}: elager-cli autostart"), "{autostart}");
        assert!(autostart.contains("Arguments\u{a0}:\n  [ACTION]"), "{autostart}");
        // `help help` localized as well
        let help = &all.iter().find(|(p, _)| p == "help").unwrap().1;
        assert!(help.contains("Utilisation\u{a0}: elager-cli help [COMMANDE]") && help.contains("Commandes\u{a0}:\n"), "{help}");
        // the real path: --help ends in DisplayHelp with the localized text,
        // a wrong call in clap's usage error (exit code 2)
        let e = clihelp::localize(Cli::command_for_tests(), helptexts::TEXTS, clihelp::Lang::Es)
            .try_get_matches_from(["elager-cli", "library", "--help"])
            .unwrap_err();
        assert_eq!(e.kind(), clap::error::ErrorKind::DisplayHelp);
        assert_eq!(e.exit_code(), 0);
        assert!(e.to_string().contains("Las bibliotecas KiCad propias") && e.to_string().contains("Uso: elager-cli library"), "{e}");
        let e = clihelp::localize(Cli::command_for_tests(), helptexts::TEXTS, clihelp::Lang::Es)
            .try_get_matches_from(["elager-cli", "gibtsnicht"])
            .unwrap_err();
        assert_eq!(e.exit_code(), 2);
        // the localized command parses like the derived one
        let m = clihelp::localize(Cli::command_for_tests(), helptexts::TEXTS, clihelp::Lang::Pt)
            .try_get_matches_from(["elager-cli", "open-url", "--read-only", "elager://kicad?url=x"])
            .unwrap();
        let c = <Cli as clap::FromArgMatches>::from_arg_matches(&m).unwrap();
        assert!(matches!(c.cmd, Cmd::OpenUrl { read_only: true, ref url } if url == "elager://kicad?url=x"));
    }

    #[test]
    fn exit_codes() {
        assert_eq!(exit_code(&CliError::NotLoggedIn("x".into()).into()), 3);
        assert_eq!(exit_code(&CliError::Forbidden("x".into()).into()), 4);
        assert_eq!(exit_code(&CliError::Unreachable("x".into()).into()), 5);
        assert_eq!(exit_code(&CliError::AlreadyRunning("x".into()).into()), 6);
        assert_eq!(exit_code(&anyhow::anyhow!("x")), 1);
        // through a context, too
        let e = anyhow::Error::from(CliError::Forbidden("x".into())).context("y");
        assert_eq!(exit_code(&e), 4);
    }
}
