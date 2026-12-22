// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! ElagER – platform-independent workshop and sales management for electrical engineering, drop-in compatible
//! with EleLa (MMVisual), with an AI interface (MCP).

mod aichat;
mod api;
mod auth;
mod belegocr;
mod buildinfo;
mod cliapi;
mod clihelp;
mod config;
mod daemon;
mod dav;
mod db;
mod domain;
mod files;
mod firmwaregit;
mod gerberregen;
mod githttp;
mod gitpaths;
mod gitrepo;
mod helptexts;
mod httpc;
mod imap;
mod imaputf7;
mod incomingmail;
#[cfg(test)]
mod inidoc;
mod instance;
mod kicadapp;
mod kicadhttp;
mod kicadprog;
mod kicadvars;
mod library;
mod linkhelper;
mod mail;
mod mailapp;
mod mcp;
mod orderconfmail;
mod projectgit;
mod projectmail;
mod projectwiki;
mod prompt;
mod reload;
mod releasefiles;
mod tls;
mod uihub;
mod settings;
mod shops;
mod web;
mod websearch;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Parser)]
#[command(name = "elager", max_term_width = 80, version = buildinfo::long_static(), about = "ElagER – workshop and sales management for electrical engineering, drop-in compatible with EleLa, with AI interface (MCP)")]
// The help shown comes from helptexts (five languages, see clihelp); the doc
// comments below are the English source of those texts.
struct Cli {
    /// ElagER's own settings file (default: ElageR.ini next to the program if present,
    /// else ~/.config/elager, macOS ~/Library/Application Support/ElageR, Windows %APPDATA%\ElageR).
    /// Command line and environment take precedence over it.
    #[arg(long, global = true, env = "ELAGER_CONFIG", value_name = "FILE")]
    config: Option<PathBuf>,
    /// Path to EleLa.ini (default: next to the program, then working directory).
    #[arg(long, global = true, env = "ELAGER_INI")]
    ini: Option<PathBuf>,
    /// Database URL, overrides EleLa.ini (sqlite://…, postgres://…, mysql://…).
    #[arg(long, global = true, env = "ELAGER_DB_URL", hide_env_values = true)]
    db: Option<String>,
    /// Open the database read-only.
    #[arg(long, global = true)]
    readonly: bool,
    /// Directory whose files (project PDFs, datasheets) may be served; repeatable.
    /// Without it no file is delivered.
    #[arg(long = "doc-root", global = true, value_name = "DIR")]
    doc_root: Vec<PathBuf>,
    /// Translate EleLa paths, e.g. `\\PDC\Users=/mnt/pdc`; repeatable.
    #[arg(long = "path-map", global = true, value_name = "FROM=TO")]
    path_map: Vec<String>,
    /// Manuals folder on this machine that EleLa's `($H)` stands for; served like a --doc-root.
    #[arg(long = "manual-dir", global = true, value_name = "DIR")]
    manual_dir: Option<PathBuf>,
    /// Folder uploaded project ZIPs are unpacked into (inside a --doc-root);
    /// without it the upload is switched off.
    #[arg(long = "project-root", global = true, value_name = "DIR")]
    project_root: Option<PathBuf>,
    /// Folder inside a --doc-root that WebDAV (/dav/) may write below; repeatable.
    /// Without it WebDAV is read-only.
    #[arg(long = "dav-writable", global = true, value_name = "DIR")]
    dav_writable: Vec<PathBuf>,
    /// Folder of the users' own KiCad libraries (server mode): ElagER keeps it as a
    /// git checkout of `<DIR>.git` and serves that at /git/library.git.
    #[arg(long = "library", global = true, value_name = "DIR")]
    library: Option<PathBuf>,
    /// Folder of the issued invoices (PDF/A-3, read-only, kept for years: back it up).
    /// Default on a server: `invoices` next to the library repository or the
    /// project folders, else `invoices` in ElagER's state folder.
    #[arg(long = "invoice-dir", global = true, value_name = "DIR", env = "ELAGER_INVOICE_DIR")]
    invoice_dir: Option<PathBuf>,
    /// MCP server on stdin/stdout only (same as the `mcp` command): never starts
    /// the HTTP server and never detaches. For Claude Code, Claude Desktop & co.
    #[arg(short = 'm', long = "mcp", global = true)]
    mcp: bool,
    /// Stay in the foreground (default for `serve`: run in the background, output to the log file).
    #[arg(short = 'f', long, global = true)]
    foreground: bool,
    /// Log file of the background server (default: ~/.local/state/elager/elager.log,
    /// macOS ~/Library/Logs/ElageR, Windows %LOCALAPPDATA%\ElageR).
    #[arg(long, global = true, value_name = "FILE", env = "ELAGER_LOG")]
    log: Option<PathBuf>,
    // Server and AI options are global, so their environment variables apply also to
    // plain `elager` and `elager --mcp` (no subcommand written).
    /// Address to listen on (serve; default 127.0.0.1:8484).
    #[arg(long, global = true, env = "ELAGER_BIND")]
    bind: Option<SocketAddr>,
    /// Do not open the browser (serve).
    #[arg(long, global = true)]
    no_browser: bool,
    /// A reverse proxy (e.g. nginx) forwards the network to this server (serve): every
    /// request counts as coming from the network even on a loopback address (token
    /// needed, no server tools without it, Origin must match the forwarded Host).
    #[arg(long = "behind-proxy", global = true, env = "ELAGER_BEHIND_PROXY")]
    behind_proxy: bool,
    /// Serve without HTTP server, only MCP over IPC for `elager --mcp` (serve;
    /// `--mcp` uses it when the configured port is taken by another database).
    #[arg(long, global = true)]
    ipc_only: bool,
    /// Default user name for GUI requests (serve; default: OS user).
    #[arg(long, global = true, env = "ELAGER_USER")]
    user: Option<String>,
    /// Bearer token required for /api and /mcp (serve; recommended when binding to the network).
    #[arg(long, global = true, env = "ELAGER_TOKEN", hide_env_values = true)]
    token: Option<String>,
    /// TLS certificate chain (PEM): serve HTTPS/WSS instead of HTTP (serve; with --tls-key).
    #[arg(long, global = true, env = "ELAGER_TLS_CERT", value_name = "PEM")]
    tls_cert: Option<PathBuf>,
    /// Private key (PEM) to --tls-cert.
    #[arg(long, global = true, env = "ELAGER_TLS_KEY", value_name = "PEM")]
    tls_key: Option<PathBuf>,
    /// User name for changes made through the AI interface (default KI-Agent).
    #[arg(long, global = true, env = "ELAGER_AI_USER")]
    ai_user: Option<String>,
    /// AI interface may only read.
    #[arg(long, global = true)]
    ai_readonly: bool,
    /// Back up the database into DIR, same as `db backup [DIR]` (default: [Backup] Ordner).
    #[arg(long, value_name = "DIR", num_args = 0..=1)]
    backup: Option<Option<String>>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start GUI server, REST API and MCP endpoint (default).
    Serve,
    /// MCP server on stdin/stdout (for Claude Desktop, Claude Code, …); same as -m/--mcp.
    Mcp,
    /// Database administration.
    Db {
        #[command(subcommand)]
        cmd: DbCmd,
    },
    /// Create a new, empty EleLa-compatible SQLite database.
    NewDb { path: PathBuf },
    /// List the running ElagER instances of this user.
    Status,
    /// Old place of the link helper, now `elager-cli open-url` (package elager-cli);
    /// kept hidden for links registered before. Only servers listed in
    /// [KiCad] Server of the ElageR.ini are accepted.
    #[command(hide = true)]
    OpenUrl {
        /// The link, e.g. elager://kicad?url=https%3A%2F%2Fserver%2Fdav%2F…
        url: String,
    },
    /// Users of the GUI login (ElagER's own users with a role each).
    User {
        #[command(subcommand)]
        cmd: UserCmd,
    },
}

#[derive(Subcommand)]
enum UserCmd {
    /// Create a user; the password is read from the terminal (or the first line of stdin).
    Add {
        name: String,
        /// Role (name), e.g. admin, lager, entwickler, buchhaltung, lesen.
        /// Default: admin for the first user, lesen afterwards.
        #[arg(long)]
        role: Option<String>,
    },
    /// Set a new password (read from the terminal or stdin); open sessions end.
    Passwd { name: String },
    /// List the users with role, state and last login.
    List,
    /// Lock a user out; open sessions end.
    Disable { name: String },
    /// Let a locked user in again.
    Enable { name: String },
}

#[derive(Subcommand)]
enum DbCmd {
    /// Show connection, EleLa version and installed extension.
    Info,
    /// Print the DDL of the ElagER extension (triggers + audit).
    Ddl,
    /// Install the ElagER extension (timestamp/user triggers, audit table).
    Install,
    /// Remove the ElagER extension.
    Uninstall {
        /// Also drop the audit table.
        #[arg(long)]
        purge: bool,
    },
    /// Back up the whole database into a folder: one CSV file per table, schema and
    /// manifest (PostgreSQL, MySQL/MariaDB: procedure elager_backup on the database
    /// server; SQLite: copy of the file). Read-only, also while ElagER runs.
    Backup {
        /// Folder (on the database server); default: [Backup] Ordner of the ElageR.ini.
        dir: Option<String>,
        /// Replace an earlier backup in the folder (only its files are removed).
        #[arg(long)]
        replace: bool,
    },
    /// Restore a backup into an empty database of the same kind (ElagER must not run).
    Restore {
        /// Folder of the backup on this computer.
        dir: PathBuf,
    },
}

const DEFAULT_BIND: &str = "127.0.0.1:8484";

/// Requests count as local (no token needed, server tools allowed, loopback Host
/// required) only on a loopback address without a reverse proxy in front: behind
/// nginx every request arrives from 127.0.0.1 but comes from the network.
/// Folders the library folder must never hold: HOME, the folders of the
/// settings files and of an SQLite database.
fn protected_dirs(elager_ini: &std::path::Path, elela_ini: Option<&str>, db_url: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if let Some(h) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        out.push(PathBuf::from(h));
    }
    out.extend(elager_ini.parent().map(PathBuf::from));
    out.extend(elela_ini.and_then(|p| std::path::Path::new(p).parent().map(PathBuf::from)));
    if let Some(rest) = db_url.strip_prefix("sqlite:") {
        let file = rest.trim_start_matches("//").split('?').next().unwrap_or("");
        if !file.is_empty() && file != ":memory:" {
            out.extend(std::path::Path::new(file).parent().map(PathBuf::from));
        }
    }
    out.retain(|p| !p.as_os_str().is_empty());
    out
}

/// [`shutdown_signal`], then tells the MCP sessions over IPC that the stop is meant.
async fn shutdown_announced() {
    shutdown_signal().await;
    tracing::info!("ElagER wird beendet");
    instance::announce_shutdown();
}

/// Ctrl-C, and on Unix also SIGTERM (`kill <pid>`, systemd stop).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn main() {
    // the PDF reader child of read_datasheet (hidden, before anything else:
    // no runtime, no logging, no configuration)
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new(domain::datasheet_text::CHILD_ARG)) {
        let limits = args.next().and_then(|a| a.into_string().ok()).unwrap_or_default();
        std::process::exit(domain::datasheet_text::child_main(&limits));
    }
    // help in the system language (clihelp)
    let cli: Cli = clihelp::parse(helptexts::TEXTS);
    // Secrets read from the environment must not reach child processes
    // (browser, KiCad, SolidCraft …); our own children get them explicitly.
    // Removed before the runtime starts: no other thread may read the
    // environment meanwhile.
    std::env::remove_var("ELAGER_DB_URL");
    std::env::remove_var("ELAGER_TOKEN");
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("Fehler: Laufzeitumgebung nicht startbar: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = rt.block_on(run(cli)) {
        eprintln!("Fehler: {e:#}");
        std::process::exit(daemon::exit_code(&e));
    }
}

/// Database URL plus the EleLa.ini it came from (None with --db).
fn db_url(cli: &Cli) -> Result<(String, Option<String>)> {
    if let Some(u) = &cli.db {
        return Ok((u.clone(), None));
    }
    match config::find_ini(cli.ini.as_deref()) {
        Some(p) => {
            let url = config::EleLaIni::load(&p)?.db_url()?;
            // absolute() keeps plain Windows paths (canonicalize would give \\?\C:\…).
            let abs = std::path::absolute(&p).unwrap_or(p);
            Ok((url, Some(abs.display().to_string())))
        }
        None => Err(daemon::NoDatabase.into()),
    }
}

/// Fills in what neither command line nor environment set from the ElageR.ini.
/// An ElageR.ini named with `--config` must exist. Read as empty, a server
/// would start without its token, folders and EleLa.ini and fall back to an
/// EleLa.ini in the working directory (an old one after a move). Lasting: a
/// restart would not help, the unit shows the error.
fn check_explicit_config(explicit: Option<&std::path::Path>, path: &std::path::Path) -> Result<()> {
    if explicit.is_some() && !path.is_file() {
        return Err(daemon::Lasting::unusable(format!(
            "Konfiguration {} nicht gefunden (--config): ohne sie fehlen Token, Datenbank und Ordner",
            path.display()
        )));
    }
    Ok(())
}

fn apply_elager_ini(cli: &mut Cli, ini: &settings::ElagerIni) -> Result<()> {
    // relative paths in the ElageR.ini count from its own folder (portable install)
    let base = ini.path.parent().map(PathBuf::from).unwrap_or_default();
    let rel = |p: String| base.join(p);
    if cli.ini.is_none() {
        cli.ini = ini.get("EleLa", "Ini").map(rel);
    }
    if cli.doc_root.is_empty() {
        cli.doc_root = ini.list("Dateien", "DocRoot").into_iter().map(rel).collect();
    }
    if cli.path_map.is_empty() {
        cli.path_map = ini.list("Dateien", "PathMap");
    }
    if cli.dav_writable.is_empty() {
        cli.dav_writable = ini.list("Dateien", "DavSchreibbar").into_iter().map(rel).collect();
    }
    if cli.manual_dir.is_none() {
        cli.manual_dir = ini.get("Dateien", "Handbuch").filter(|v| !v.trim().is_empty()).map(rel);
    }
    if cli.project_root.is_none() {
        cli.project_root = ini.get("Dateien", "ProjektRoot").filter(|v| !v.trim().is_empty()).map(rel);
    }
    if cli.library.is_none() {
        cli.library = ini.get("Dateien", "Library").filter(|v| !v.trim().is_empty()).map(rel);
    }
    if cli.invoice_dir.is_none() {
        cli.invoice_dir = ini.get("Dateien", "Rechnungen").filter(|v| !v.trim().is_empty()).map(rel);
    }
    cli.readonly |= ini.flag("Server", "Readonly");
    if cli.cmd.is_none() {
        cli.cmd = Some(Cmd::Serve);
    }
    if cli.bind.is_none() {
        cli.bind = Some(match ini.get("Server", "Bind") {
            Some(b) => b.parse().with_context(|| format!("{}: [Server] Bind={b} ist keine Adresse", ini.path.display()))?,
            None => DEFAULT_BIND.parse()?,
        });
    }
    if cli.user.is_none() {
        cli.user = ini.get("Server", "User");
    }
    if cli.token.is_none() {
        cli.token = ini.get("Server", "Token");
    }
    if cli.tls_cert.is_none() {
        cli.tls_cert = ini.get("Server", "TlsCert").map(rel);
    }
    if cli.tls_key.is_none() {
        cli.tls_key = ini.get("Server", "TlsKey").map(rel);
    }
    if cli.ai_user.is_none() {
        cli.ai_user = Some(ini.get("Server", "AiUser").unwrap_or_else(|| "KI-Agent".into()));
    }
    cli.ai_readonly |= ini.flag("Server", "AiReadonly");
    cli.behind_proxy |= ini.flag("Server", "Proxy");
    Ok(())
}

async fn run(mut cli: Cli) -> Result<()> {
    // only an explicit --readonly locks the settings files; Readonly=1 in the
    // ElageR.ini must stay switchable from the settings page
    let cli_readonly = cli.readonly;
    if cli.mcp {
        match &cli.cmd {
            None => cli.cmd = Some(Cmd::Mcp),
            Some(Cmd::Mcp) => {}
            Some(_) => bail!("-m/--mcp startet nur den MCP-Server über stdin/stdout und lässt sich nicht mit einem anderen Befehl kombinieren"),
        }
    }
    // `elager --backup [DIR]` is `elager db backup [DIR]`
    if let Some(dir) = cli.backup.take() {
        if cli.cmd.is_some() {
            bail!("--backup sichert die Datenbank und lässt sich nicht mit einem anderen Befehl kombinieren");
        }
        cli.cmd = Some(Cmd::Db { cmd: DbCmd::Backup { dir, replace: false } });
    }
    // what the user gave explicitly, for the server `--mcp` may have to start
    let passthrough = serve_passthrough(&cli);
    let explicit_ai_user = cli.ai_user.clone();
    let elager_ini = settings::ElagerIni::load(settings::elager_ini_path(cli.config.as_deref()))?;
    check_explicit_config(cli.config.as_deref(), &elager_ini.path)?;
    if let Some(d) = elager_ini.get("Rechnung", "Schriftordner").filter(|v| !v.trim().is_empty()) {
        domain::invoicepdf::set_font_dir(PathBuf::from(d.trim()));
    }
    // the link helper needs no database, server or log: only the allowlist
    if let Some(Cmd::OpenUrl { url }) = &cli.cmd {
        let (url, ini) = (url.clone(), elager_ini.clone());
        return tokio::task::spawn_blocking(move || {
            let entries = ini.list(linkhelper::ALLOW_SECTION, linkhelper::ALLOW_KEY);
            let source = format!("[{}] {} in {}", linkhelper::ALLOW_SECTION, linkhelper::ALLOW_KEY, ini.path.display());
            linkhelper::run(&url, &linkhelper::Allow { entries: &entries, source: &source })
        })
        .await?;
    }
    apply_elager_ini(&mut cli, &elager_ini)?;
    // URLs printed by the starter (background start) already carry https://
    daemon::set_tls(cli.tls_cert.is_some() && cli.tls_key.is_some());
    // `serve` runs in the background unless -f/--foreground: start a detached copy and return.
    let serve_bind = match &cli.cmd {
        Some(Cmd::Serve) => cli.bind,
        _ => None,
    };
    if let Some(bind) = serve_bind {
        if !cli.foreground && !daemon::is_child() {
            // refuse in the terminal, before detaching (the background process checks again)
            let started = async {
                let (url, _) = db_url(&cli)?;
                if refuse_if_running(&url, (!cli.ipc_only).then_some(bind), cli.no_browser).await? {
                    return Ok(()); // already running: its GUI was opened
                }
                let log = cli.log.clone().unwrap_or_else(daemon::default_log);
                daemon::detach(bind, cli.ipc_only, &log, !cli.no_browser, &passthrough.1, &instance::Kind::db(&url)?).await
            };
            return started.await.inspect_err(daemon::notify_failure);
        }
    }
    let log_file = cli.log.clone().unwrap_or_else(daemon::default_log);
    let stdio_mcp = matches!(cli.cmd, Some(Cmd::Mcp));
    // Logs go to stderr so the stdio MCP transport stays clean (and into the log file in the background).
    use std::io::IsTerminal;
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn,pdf_extract=error,lopdf=error".into()))
        .with_writer(std::io::stderr)
        .with_ansi(!stdio_mcp && std::io::stderr().is_terminal())
        .init();

    if let Some(Cmd::NewDb { path }) = &cli.cmd {
        return new_db(path).await;
    }
    if let Some(Cmd::Status) = &cli.cmd {
        return instance::status().await;
    }

    let (url, ini_path) = db_url(&cli)?;
    let display_url = db::redact_url(&url);
    let kind = instance::Kind::db(&url)?;
    // `elager user …`: through the running instance of this database (IPC), else here
    let mut user_op = None;
    if let Some(Cmd::User { cmd }) = &cli.cmd {
        let op = user_op_from(cmd).await?;
        match instance::probe(&kind).await {
            instance::Probe::Running(h) => {
                eprintln!("Über die laufende ElagER-Instanz ({}):", h.describe());
                println!("{}", instance::user_request(&kind, &op).await?);
                return Ok(());
            }
            instance::Probe::Busy => return Err(daemon::Lasting::taken(db_taken(&display_url, None))),
            instance::Probe::Absent => user_op = Some(op),
        }
    }
    let standalone = std::env::var_os(instance::STANDALONE_ENV).is_some_and(|v| v == "1");
    if stdio_mcp && !standalone {
        // never open the database next to a running instance: proxy to it
        let o = instance::ProxyOpts {
            kind,
            readonly: cli.readonly || cli.ai_readonly,
            ai_user: explicit_ai_user,
            user: cli.user.clone(),
            args: passthrough.0,
            envs: passthrough.1,
            log: log_file.clone(),
            bind: cli.bind,
        };
        instance::mcp_proxy(&o).await?;
        // stdin may still be held by a blocking reader thread; do not wait for it
        std::process::exit(0);
    }

    // One process per database and per port (other databases and ports are never
    // affected): IPC endpoints name the running instance; SQLite files are also
    // locked by inode, the extension in the database by version check and marker.
    let (state_tx, state_rx) = tokio::sync::watch::channel(instance::State::Connecting);
    let mut ipc = Vec::new();
    let mut locking = true;
    match &cli.cmd {
        Some(Cmd::Serve) => {
            let bind = cli.bind.expect("set by apply_elager_ini");
            if !cli.ipc_only {
                // the server of another OS user is invisible over IPC; never join it (exit 77)
                daemon::check_port_owner(bind)?;
            }
            let hello = instance::Hello::new(&display_url, (!cli.ipc_only).then_some(bind), "serve", cli.readonly, cli.ai_readonly);
            ipc.extend(claim(&kind, hello.clone(), state_rx.clone(), true, |h| db_taken(&display_url, h)).await?);
            if bind.port() != 0 && !cli.ipc_only {
                ipc.extend(claim(&instance::Kind::Port(bind.port()), hello, state_rx.clone(), false, |h| port_taken(bind.port(), h)).await?);
            }
        }
        Some(Cmd::Mcp) => {
            let hello = instance::Hello::new(&display_url, None, "mcp", cli.readonly, cli.ai_readonly);
            ipc.extend(claim(&kind, hello, state_rx.clone(), true, |h| db_taken(&display_url, h)).await?);
        }
        // a restore writes the whole database: like install, never next to a running ElagER.
        // A backup only reads (one snapshot) and runs while the server runs: no claim.
        Some(Cmd::Db { cmd: DbCmd::Install | DbCmd::Uninstall { .. } | DbCmd::Restore { .. } }) | Some(Cmd::User { .. }) => {
            let hello = instance::Hello::new(&display_url, None, "admin", cli.readonly, true);
            ipc.extend(
                claim(&kind, hello, state_rx.clone(), false, |h| match h {
                    Some(h) => format!(
                        "Für die Datenbank {display_url} läuft ElagER ({}). Bitte diese Instanz zuerst beenden, dann den Befehl wiederholen.",
                        h.describe()
                    ),
                    None => db_taken(&display_url, None),
                })
                .await?,
            );
        }
        _ => locking = false,
    }
    for g in &ipc {
        if let Some(p) = g.endpoint() {
            tracing::info!("IPC: {}", p.display());
        }
    }

    let restoring = matches!(cli.cmd, Some(Cmd::Db { cmd: DbCmd::Restore { .. } }));
    let backing_up = matches!(cli.cmd, Some(Cmd::Db { cmd: DbCmd::Backup { .. } }));
    // IPC clients see why the start takes longer
    let waiting = |note: String| {
        let _ = state_tx.send(instance::State::Waiting(note));
    };
    let started = async {
        // before anything touches the database (connect, extension upgrade)
        let lock = match locking {
            true => Some(db::lock::acquire(&url, &display_url)?),
            false => None,
        };
        let db = db::Db::connect(db::ConnectOptions {
            url: url.clone(),
            // a backup never writes; a restore may start from a new SQLite file
            readonly: cli.readonly || backing_up,
            create: restoring,
        })
        .await?;
        {
            let s = db.schema().await;
            // the target of a restore is empty (it checks that itself)
            if !s.is_elela() && !restoring {
                return Err(daemon::Lasting::unusable(format!(
                    "{} ist keine EleLa-Datenbank (Tabellen bauteil/bauteilvariante/kiste fehlen)",
                    db.display_url
                )));
            }
            tracing::info!(
                "Datenbank {} ({}) · EleLa {} · ElagER-Erweiterung {}",
                db.display_url,
                db.backend.name(),
                s.elela_version.as_deref().unwrap_or("?"),
                s.elager_ddl_version.map(|v| format!("v{v}")).unwrap_or_else(|| "nicht installiert".into())
            );
        }
        if locking {
            // a newer extension or a running upgrade in this database stops us
            db::guard::check(&db, &waiting).await?;
            let _ = state_tx.send(instance::State::Connecting);
        }
        Ok::<_, anyhow::Error>((lock, db))
    }
    .await;
    let (lock, db) = match started {
        Ok(x) => x,
        Err(e) => {
            // clients waiting on the IPC channel get the real reason
            let _ = state_tx.send(instance::State::Failed(format!("{e:#}")));
            if !ipc.is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
            return Err(e);
        }
    };

    let mut files = files::FileAccess::new(&cli.doc_root, &cli.path_map)?;
    if let Some(d) = &cli.manual_dir {
        files = files.with_handbuch(d)?;
    }
    if files.enabled() {
        files = files.with_snapshots(&kicadapp::cache_dir().join("revisions"));
    }
    if let Some(d) = &cli.project_root {
        files = files.with_project_root(d);
    }
    let (f, warnings) = files.with_dav_writable(&cli.dav_writable);
    files = f;
    for w in warnings {
        tracing::warn!("{w}");
    }
    let settings_locked = cli_readonly.then(|| "Schreibgeschützter Betrieb (--readonly): Einstellungen nicht änderbar".to_string());
    match cli.cmd.expect("set by apply_elager_ini") {
        Cmd::Serve => {
            let (no_browser, user, ai_readonly, token) = (cli.no_browser, cli.user, cli.ai_readonly, cli.token);
            let bind = cli.bind.expect("set by apply_elager_ini");
            let ai_user = cli.ai_user.expect("set by apply_elager_ini");
            let tls = match (&cli.tls_cert, &cli.tls_key) {
                (Some(c), Some(k)) => Some(tls::server_config(c, k)?),
                (None, None) => None,
                _ => bail!("Für HTTPS braucht es beides: --tls-cert und --tls-key ([Server] TlsCert und TlsKey)"),
            };
            daemon::set_tls(tls.is_some());
            let loopback_only = auth::local_only(bind, cli.behind_proxy);
            // the library repository: server mode only (network or behind a proxy)
            let mut files = files;
            match (&cli.library, loopback_only) {
                (Some(d), false) => {
                    let forbidden = library::Forbidden {
                        doc_roots: files.roots.clone(),
                        project_root: files.project_root.clone(),
                        dav_writable: files.dav_writable.clone(),
                        protected: protected_dirs(&elager_ini.path, ini_path.as_deref(), &db.display_url),
                    };
                    match library::check_location(d, &forbidden) {
                        Err(e) => tracing::error!("{e} – Git-Ablage der Bibliothek ausgeschaltet"),
                        Ok(()) => match library::setup(d).await {
                            Ok(lib) => {
                                tracing::info!("Bibliothek: {} unter /git/library.git (Repository {})", lib.checkout.display(), lib.bare.display());
                                library::set_checkout_dir(&lib.checkout);
                                files.library = Some(lib);
                            }
                            Err(e) => tracing::error!("Bibliothek {} nicht eingerichtet: {e:#}", d.display()),
                        },
                    }
                }
                (Some(d), true) => tracing::info!("Bibliothek {}: Git-Ablage nur im Serverbetrieb (Netzwerk oder hinter Proxy)", d.display()),
                (None, _) => {}
            }
            // project repositories: server mode only, below the project folder storage
            if !loopback_only && files.project_root.is_some() {
                files.project_git = true;
                tracing::info!("Projekt-Repositories unter /git/projects/<Projekt-ID>.git (Projektordner unter {})", files.project_root.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
                // firmware repositories: next to the library repository, else next to ProjektRoot
                let bare = files.library.as_ref().map(|l| l.bare.clone());
                if let Some(d) = firmwaregit::default_root(bare.as_deref(), files.project_root.as_deref()) {
                    let protected = protected_dirs(&elager_ini.path, ini_path.as_deref(), &db.display_url);
                    match firmwaregit::check_location(&d, &files, &protected).map_err(anyhow::Error::msg).and_then(|()| firmwaregit::setup_root(&d)) {
                        Ok(root) => {
                            tracing::info!("Firmware-Repositories unter /git/projects/<Projekt-ID>/firmware.git (Ordner {})", root.display());
                            files.firmware_root = Some(root);
                        }
                        Err(e) => tracing::error!("{e:#} – Firmware-Repositories ausgeschaltet"),
                    }
                }
                // files attached to releases: next to the firmware repositories (never in a repository)
                if let Some(d) = releasefiles::default_root(bare.as_deref(), files.project_root.as_deref()) {
                    let protected = protected_dirs(&elager_ini.path, ini_path.as_deref(), &db.display_url);
                    match releasefiles::check_location(&d, &files, &protected).map_err(anyhow::Error::msg).and_then(|()| releasefiles::setup_root(&d)) {
                        Ok(root) => {
                            tracing::info!("Freigabe-Dateien im Ordner {}", root.display());
                            files.release_root = Some(root);
                        }
                        Err(e) => tracing::error!("{e:#} – Dateien an Freigaben ausgeschaltet"),
                    }
                }
            }
            // invoice font ([Rechnung] Schriftordner, else the package folders)
            match domain::invoicepdf::font_status() {
                Ok(d) => tracing::info!("Rechnungsschrift Liberation Sans aus {}", d.display()),
                Err(e) => tracing::warn!("{e} – Rechnungen ausstellen erst nach der Installation möglich"),
            }
            // issued invoices: given folder, else next to the server's data, else the state folder
            {
                let bare = files.library.as_ref().map(|l| l.bare.clone());
                let dir = cli
                    .invoice_dir
                    .clone()
                    .or_else(|| (!loopback_only).then(|| releasefiles::default_root(bare.as_deref(), files.project_root.as_deref())).flatten().and_then(|d| d.parent().map(|p| p.join(domain::invoice::DIR_NAME))))
                    .unwrap_or_else(|| instance::state_dir().join(domain::invoice::DIR_NAME));
                match releasefiles::setup_root(&dir) {
                    Ok(root) => {
                        tracing::info!("Rechnungen im Ordner {}", root.display());
                        files.invoice_root = Some(root);
                    }
                    Err(e) => tracing::error!("Rechnungsordner {}: {e:#} – Rechnungen ausstellen nicht möglich", dir.display()),
                }
            }
            let login = Arc::new(auth::Auth::new(cli.behind_proxy, tls.is_some()));
            // lifetime of workstation sessions, and the start values a reload compares with
            match reload::cli_lifetime(&elager_ini) {
                Ok(Some(d)) => login.set_cli_lifetime(d),
                Ok(None) => {}
                Err(e) => tracing::warn!("{e} – Standard {} h", auth::CLI_LIFETIME.as_secs() / 3600),
            }
            reload::remember_start(&elager_ini.path, ini_path.as_deref().map(std::path::Path::new));
            cliapi::mark_started();
            let users = login.login_enabled(&db).await;
            if !loopback_only && token.is_none() && users {
                tracing::info!("Anmeldung mit ElagER-Benutzern; MCP-Clients aus dem Netz brauchen --token");
            }
            if auth::open_without_login(loopback_only, token.is_some(), users) {
                if cli.behind_proxy {
                    tracing::warn!("Server hinter einem Proxy ({bind}) ohne --token und ohne Benutzer – jeder, den der Proxy durchlässt, kann lesen und buchen; KI-Fernsteuerung ist gesperrt (elager user add <name> --role admin). Nur im geschützten LAN oder über VPN betreiben – siehe Handbuch „Sicherer Betrieb“");
                } else {
                    tracing::warn!("Server lauscht im Netzwerk ({bind}) ohne --token und ohne Benutzer – jeder im Netz kann lesen und buchen; KI-Fernsteuerung ist gesperrt (elager user add <name> --role admin). Nur im geschützten LAN oder über VPN betreiben – siehe Handbuch „Sicherer Betrieb“");
                }
            }
            if !bind.ip().is_loopback() && tls.is_none() {
                tracing::warn!("Server lauscht im Netzwerk ({bind}) ohne TLS – Token und Daten gehen unverschlüsselt durchs Netz (--tls-cert/--tls-key)");
            }
            let state = Arc::new(api::AppState {
                db,
                loopback_only,
                ini_path: ini_path.clone(),
                files: files.clone(),
                default_user: user.unwrap_or_else(domain::os_user),
                ai_user,
                ai_readonly,
                token,
                elager_ini: elager_ini.path.clone(),
                settings_locked: settings_locked.clone(),
                ui: Default::default(),
                chats: Default::default(),
                auth: login,
                read_token: uuid::Uuid::new_v4().simple().to_string(),
            });
            // No CORS: the GUI is served from the same origin; foreign pages get no access.
            let http = if cli.ipc_only {
                None
            } else {
                let app = api::router(state.clone());
                // Foreground (systemd unit, -f): another ElagER on the port is not an
                // error, otherwise the unit would restart in a loop.
                if daemon::elager_running(bind) {
                    tracing::info!("ElagER läuft bereits auf {} – nichts zu tun", daemon::browser_url(bind));
                    let _ = state_tx.send(instance::State::Failed(format!("ElagER läuft bereits auf {}", daemon::browser_url(bind))));
                    return Ok(());
                }
                let listener = match tokio::net::TcpListener::bind(bind).await {
                    Ok(l) => l,
                    Err(e) => {
                        let e = if e.kind() == std::io::ErrorKind::AddrInUse {
                            // taken meanwhile by another OS user: same exit code as above
                            if let Err(f) = daemon::check_port_owner(bind) {
                                let _ = state_tx.send(instance::State::Failed(format!("{f:#}")));
                                return Err(f);
                            }
                            daemon::Lasting::taken(format!(
                                "Port {} ist bereits belegt (ein anderes Programm oder ElagER eines anderen Benutzers). \
                                 Das Programm beenden oder mit --bind einen anderen Port wählen.",
                                bind.port()
                            ))
                        } else {
                            anyhow::Error::new(e).context(format!("Adresse {bind} nicht nutzbar"))
                        };
                        let _ = state_tx.send(instance::State::Failed(format!("{e:#}")));
                        return Err(e);
                    }
                };
                Some((listener, app, tls))
            };
            // Raise an installed older ElagER extension (v1/v2 → v3: table elager_cad,
            // path_hash, cleanup trigger), only here in the GUI server once it owns the
            // port, never with --readonly; the marker column in elager_temp keeps other
            // starters of this database waiting. A failure (e.g. missing rights, lock
            // held elsewhere) only disables the feature; waiting for markers and the DDL
            // itself are bounded in guard::upgrade (the marker is removed on timeout).
            match db::guard::upgrade(&state.db, &waiting).await {
                Ok(Some(old)) => tracing::info!("ElagER-Erweiterung v{old} → v{} aktualisiert", db::ddl::DDL_VERSION),
                Ok(None) => {}
                Err(e) => tracing::warn!("ElagER-Erweiterung ließ sich nicht aktualisieren: {e:#}"),
            }
            // workstation sessions survive a restart; the expired ones go now
            match auth::cleanup_cli_sessions(&state.db).await {
                Ok(0) => {}
                Ok(n) => tracing::info!("{n} abgelaufene Arbeitsplatz-Sitzung(en) gelöscht"),
                Err(e) => tracing::warn!("Abgelaufene Arbeitsplatz-Sitzungen nicht gelöscht: {e:#}"),
            }
            // temporary folders of Gerber exports an earlier run left behind
            tokio::task::spawn_blocking(gerberregen::remove_leftovers);
            // read-only copies of variant heads no view used for long: now and once a day
            let snapshots = state.files.snapshots.clone();
            tokio::spawn(async move {
                let mut every = tokio::time::interval(std::time::Duration::from_secs(24 * 3600));
                loop {
                    every.tick().await;
                    let s = snapshots.clone();
                    let _ = tokio::task::spawn_blocking(move || domain::lineview::remove_stale(s)).await;
                }
            });
            // chat history of the camera AI chat (own SQLite file): opened now, old
            // conversations purged now and once a day (`[KI] ChatTage`); only with the GUI
            if http.is_some() {
                tokio::spawn(aichat::store::purge_loop(state.clone()));
            }
            // Claude answers without a request (mail fetch, MCP) are counted here too,
            // with or without the GUI
            aichat::costs::set_server(&state);
            // replies to project-related mails into the project folders (`[Mail] Antwortabruf`)
            if !state.db.readonly {
                projectmail::spawn_poller(api::mail_ctx(&state));
                // automatic period lock (J3), when chosen in Einstellungen → Betrieb
                domain::periods::spawn(state.db.clone());
                // nightly refresh of the DigiKey and Mouser offers, when switched on (`[DigiKey] Abgleich`, `[Mouser] Abgleich`)
                shops::spawn_nightly(state.db.clone(), state.elager_ini.clone());
            }
            let _ = state_tx.send(instance::State::Ready(state));
            if daemon::is_child() {
                daemon::write_pid_file(&log_file);
            }
            match http {
                Some((listener, app, tls)) => {
                    let url = daemon::browser_url(bind);
                    tracing::info!("ElagER läuft: {url}  ·  MCP: {url}/mcp");
                    if !no_browser {
                        let _ = open::that_detached(&url);
                    }
                    match tls {
                        // the peer address counts failed logins (not behind a proxy)
                        Some(cfg) => axum::serve(tls::TlsListener::new(listener, cfg), app.into_make_service_with_connect_info::<auth::Peer>())
                            .with_graceful_shutdown(shutdown_announced())
                            .await?,
                        None => axum::serve(listener, app.into_make_service_with_connect_info::<auth::Peer>()).with_graceful_shutdown(shutdown_announced()).await?,
                    }
                }
                None => {
                    tracing::info!("ElagER läuft ohne HTTP-Server, nur MCP über IPC (elager --mcp)");
                    shutdown_announced().await;
                }
            }
            if !ipc.is_empty() {
                // open MCP sessions send their bye
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            if daemon::is_child() {
                daemon::remove_pid_file(&log_file);
            }
            tracing::info!("ElagER beendet");
        }
        Cmd::Mcp => {
            let ai_readonly = cli.ai_readonly;
            let ai_user = cli.ai_user.expect("set by apply_elager_ini");
            let state = Arc::new(api::AppState {
                db,
                loopback_only: true,
                ini_path: ini_path.clone(),
                files: files.clone(),
                default_user: ai_user.clone(),
                ai_user,
                ai_readonly,
                token: None,
                elager_ini: elager_ini.path.clone(),
                settings_locked: Some("MCP über stdio".into()),
                ui: Default::default(),
                chats: Default::default(),
                auth: Default::default(),
                read_token: uuid::Uuid::new_v4().simple().to_string(),
            });
            let _ = state_tx.send(instance::State::Ready(state.clone()));
            mcp::run_stdio(state).await?;
        }
        Cmd::Db { cmd } => match cmd {
            DbCmd::Info => {
                let s = db.schema().await;
                println!("Datenbank:          {} ({})", db.display_url, db.backend.name());
                println!("EleLa-DB-Version:   {}", s.elela_version.as_deref().unwrap_or("?"));
                println!("Tabellen:           {}", s.tables.len());
                println!(
                    "ElagER-Erweiterung: {}",
                    s.elager_ddl_version.map(|v| format!("v{v} installiert")).unwrap_or_else(|| "nicht installiert".into())
                );
            }
            DbCmd::Ddl => {
                let s = db.schema().await;
                print!("{}", db::ddl::script(db.backend, &db::ddl::stamped_tables(&s)));
            }
            DbCmd::Install => {
                let n = db::guard::with_marker(&db, db::guard::Op::Upgrade, db::ddl::DDL_VERSION, &db::guard::quiet, || async {
                    let n = db::ddl::install(&db).await?;
                    db::guard::record_program(&db).await?;
                    Ok(n)
                })
                .await?;
                println!("ElagER-Erweiterung v{} installiert: Trigger auf {n} Tabellen, Audit in elager_audit.", db::ddl::DDL_VERSION);
            }
            DbCmd::Uninstall { purge } => {
                db::guard::with_marker(&db, db::guard::Op::Uninstall, 0, &db::guard::quiet, || db::ddl::uninstall(&db, purge)).await?;
                // the marker table goes too, unless another ElagER has a marker set right now
                let temp = purge && db::guard::drop_table_if_unused(&db).await?;
                println!(
                    "ElagER-Erweiterung entfernt{}.",
                    match (purge, temp) {
                        (true, true) => " (inkl. Audit-Tabelle und elager_temp)",
                        (true, false) => " (inkl. Audit-Tabelle; elager_temp bleibt, dort steht ein Marker eines anderen ElagER)",
                        _ => "",
                    }
                );
            }
            DbCmd::Backup { dir, replace } => {
                let dir = match dir {
                    Some(d) => d,
                    None => elager_ini.get("Backup", "Ordner").map(|d| d.trim().to_string()).filter(|d| !d.is_empty()).ok_or_else(|| {
                        anyhow::anyhow!(
                            "Kein Sicherungsordner: „elager db backup <ordner>“ oder [Backup] Ordner= in {} eintragen",
                            elager_ini.path.display()
                        )
                    })?,
                };
                let s = db::backup::backup(&db, &dir, replace).await?;
                println!("{}", s.report());
            }
            DbCmd::Restore { dir } => {
                let s = db::backup::restore(&db, &dir).await?;
                println!("{}", s.report(&dir));
            }
        },
        Cmd::User { .. } => {
            let op = user_op.expect("set above");
            if !matches!(op, auth::UserOp::List) {
                // the tables come with extension v14: raise an older one first (as a server start would)
                if let Some(old) = db::guard::upgrade(&db, &waiting).await? {
                    eprintln!("ElagER-Erweiterung v{old} → v{} aktualisiert", db::ddl::DDL_VERSION);
                }
            }
            println!("{}", auth::run_op(&db, None, op).await.map_err(db::user_error)?);
        }
        Cmd::NewDb { .. } | Cmd::Status | Cmd::OpenUrl { .. } => unreachable!(),
    }
    drop(ipc);
    drop(lock);
    Ok(())
}

/// The user command with its password read and hashed here (it never goes over IPC).
async fn user_op_from(cmd: &UserCmd) -> Result<auth::UserOp> {
    Ok(match cmd {
        UserCmd::Add { name, role } => {
            let pw = read_password(true)?;
            auth::UserOp::Add { name: name.clone(), role: role.clone(), hash: auth::hash_blocking(pw).await.map_err(db::user_error)? }
        }
        UserCmd::Passwd { name } => {
            let pw = read_password(true)?;
            auth::UserOp::Passwd { name: name.clone(), hash: auth::hash_blocking(pw).await.map_err(db::user_error)? }
        }
        UserCmd::List => auth::UserOp::List,
        UserCmd::Disable { name } => auth::UserOp::Disable { name: name.clone() },
        UserCmd::Enable { name } => auth::UserOp::Enable { name: name.clone() },
    })
}

/// Password from the terminal without echo (asked twice), else the first line of stdin.
fn read_password(confirm: bool) -> Result<String> {
    use prompt::prompt_hidden;
    use std::io::{BufRead, IsTerminal};
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        let mut line = String::new();
        stdin.lock().read_line(&mut line)?;
        return Ok(line.trim_end_matches(['\r', '\n']).to_string());
    }
    let first = prompt_hidden(&format!("Kennwort (mindestens {} Zeichen): ", auth::MIN_PASSWORD))?;
    if confirm && prompt_hidden("Kennwort wiederholen: ")? != first {
        bail!("Die beiden Kennwörter stimmen nicht überein");
    }
    Ok(first)
}

/// Arguments for the `elager serve` that `elager --mcp` starts when no instance
/// runs: only neutral options given explicitly (the ElageR.ini is read by the
/// server itself). `--readonly`/`--ai-readonly` stay restrictions of the client's
/// session. Database URL and token go through the environment, not argv.
fn serve_passthrough(cli: &Cli) -> (Vec<std::ffi::OsString>, Vec<(&'static str, String)>) {
    let mut a: Vec<std::ffi::OsString> = Vec::new();
    let mut opt = |k: &str, v: std::ffi::OsString| {
        a.push(k.into());
        a.push(v);
    };
    let abs = |p: &PathBuf| std::path::absolute(p).unwrap_or_else(|_| p.clone()).into_os_string();
    if let Some(p) = &cli.config {
        opt("--config", abs(p));
    }
    if let Some(p) = &cli.ini {
        opt("--ini", abs(p));
    }
    for d in &cli.doc_root {
        opt("--doc-root", abs(d));
    }
    for m in &cli.path_map {
        opt("--path-map", m.into());
    }
    if let Some(d) = &cli.manual_dir {
        opt("--manual-dir", abs(d));
    }
    if let Some(d) = &cli.project_root {
        opt("--project-root", abs(d));
    }
    for d in &cli.dav_writable {
        opt("--dav-writable", abs(d));
    }
    if let Some(d) = &cli.library {
        opt("--library", abs(d));
    }
    if let Some(b) = cli.bind {
        opt("--bind", b.to_string().into());
    }
    if let Some(l) = &cli.log {
        opt("--log", abs(l));
    }
    if let Some(u) = &cli.user {
        opt("--user", u.into());
    }
    if let Some(u) = &cli.ai_user {
        opt("--ai-user", u.into());
    }
    if let Some(p) = &cli.tls_cert {
        opt("--tls-cert", abs(p));
    }
    if let Some(p) = &cli.tls_key {
        opt("--tls-key", abs(p));
    }
    let mut env = Vec::new();
    if let Some(d) = &cli.db {
        env.push(("ELAGER_DB_URL", d.clone()));
    }
    if let Some(t) = &cli.token {
        env.push(("ELAGER_TOKEN", t.clone()));
    }
    (a, env)
}

fn db_taken(display_url: &str, h: Option<&instance::Hello>) -> String {
    match h {
        Some(h) => format!(
            "Für die Datenbank {display_url} läuft bereits ElagER ({}). Es darf nur ein ElagER-Prozess je Datenbank laufen.",
            h.describe()
        ),
        None => format!(
            "Die Datenbank {display_url} ist von einem anderen ElagER-Prozess belegt, der nicht antwortet. \
             Es darf nur ein ElagER-Prozess je Datenbank laufen."
        ),
    }
}

fn port_taken(port: u16, h: Option<&instance::Hello>) -> String {
    match h {
        Some(h) => format!(
            "Port {port} ist bereits von einer ElagER-Instanz belegt ({}). Es darf nur ein ElagER-Prozess je Port laufen – mit --bind einen anderen Port wählen.",
            h.describe()
        ),
        None => format!("Port {port} ist von einem anderen Prozess belegt, der nicht antwortet. Mit --bind einen anderen Port wählen."),
    }
}

/// Claims an IPC endpoint and starts answering on it, or fails with `refuse`'s
/// message. None: IPC is not possible here (SQLite files stay locked by inode).
async fn claim(
    kind: &instance::Kind,
    hello: instance::Hello,
    state: tokio::sync::watch::Receiver<instance::State>,
    mcp: bool,
    refuse: impl FnOnce(Option<&instance::Hello>) -> String,
) -> Result<Option<instance::Guard>> {
    match instance::Claim::acquire(kind).await {
        Ok(Ok(c)) => Ok(Some(c.serve(hello, state, mcp))),
        Ok(Err(h)) => Err(daemon::Lasting::taken(refuse(h.as_ref()))),
        Err(e) => {
            tracing::warn!("IPC aus ({e:#}); eine zweite Instanz auf dieser Datenbank oder diesem Port wird nicht erkannt (SQLite-Dateien bleiben gesperrt)");
            Ok(None)
        }
    }
}

/// Before detaching `serve`: is an instance already running for this database
/// (true: its GUI was opened) or is the port taken by another one (error)?
async fn refuse_if_running(url: &str, bind: Option<SocketAddr>, no_browser: bool) -> Result<bool> {
    let display_url = db::redact_url(url);
    if let Some(h) = instance::running(&instance::Kind::db(url)?).await {
        if let Some(u) = h.url() {
            eprintln!("ElagER läuft für {display_url} bereits ({}).", h.describe());
            if !no_browser {
                let _ = open::that_detached(&u);
                eprintln!("Öffne {u}");
            }
            return Ok(true);
        }
        return Err(daemon::Lasting::taken(db_taken(&display_url, Some(&h))));
    }
    if let Some(port) = bind.map(|b| b.port()).filter(|p| *p != 0) {
        if let Some(h) = instance::running(&instance::Kind::Port(port)).await {
            return Err(daemon::Lasting::taken(port_taken(port, Some(&h))));
        }
    }
    Ok(false)
}

/// Reference schema of EleLa V4.2 (dumped from the EleLa demo database).
const ELELA_SCHEMA: &str = include_str!("../reference/elela_v4_schema_sqlite.sql");
/// EleLa's category tree: a part cannot be created without a category.
const ELELA_TREE_TYP: &str = include_str!("../reference/elela_v4_tree_typ.sql");

pub(crate) async fn new_db(path: &std::path::Path) -> Result<()> {
    if path.exists() {
        bail!("{} existiert bereits", path.display());
    }
    let url = format!("sqlite://{}", path.display());
    let db = db::Db::connect(db::ConnectOptions { url, readonly: false, create: true }).await?;
    db.execute_raw(ELELA_SCHEMA).await?;
    // Parameters EleLa expects in a fresh database (values as in EleLa's demo DB).
    db.execute_raw(
        "INSERT INTO param (ParNr, ParName, ValText, ValInt) VALUES \
         (1, 'DB-Version', 'V4.2.23A04', NULL), (10, 'BarcodeFormat', '######', NULL), \
         (11, 'BestellAuftragFormat', 'EK######', 0), (12, 'ISO9001Konform', NULL, 0), \
         (13, 'RMANrFormat', 'RMA######', 0), (15, 'KVNrFormat', 'KV######', 0), \
         (16, 'ProjektAuftragFormat', 'P######', NULL), (14, 'DateFormat', NULL, NULL)",
    )
    .await?;
    db.execute_raw(ELELA_TREE_TYP).await?;
    println!("Neue EleLa-kompatible Datenbank angelegt: {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::db::RowExt;

    /// Every help text in all five languages, rendered within 80 columns.
    #[test]
    fn help_languages() {
        use crate::clihelp::{self, Lang};
        let cmd = <super::Cli as clap::CommandFactory>::command();
        let problems = clihelp::check_table(&cmd, crate::helptexts::TEXTS);
        assert!(problems.is_empty(), "{problems:#?}");
        let problems = clihelp::check_rendered(&cmd, crate::helptexts::TEXTS);
        assert!(problems.is_empty(), "{problems:#?}");
        let root = |lang| clihelp::render_all(&cmd, crate::helptexts::TEXTS, lang).remove(0).1;
        assert!(root(Lang::En).starts_with("ElagER – workshop and sales management for electrical engineering"));
        assert!(root(Lang::De).starts_with("ElagER – Werkstatt- und Verkaufsverwaltung für Elektrotechnik"));
        assert!(root(Lang::Fr).starts_with("ElagER – gestion d'atelier et de ventes pour l'électrotechnique"));
        assert!(root(Lang::Es).starts_with("ElagER – gestión de taller y ventas para electrotecnia"));
        assert!(root(Lang::Pt).starts_with("ElagER – gestão de oficina e vendas para eletrotecnia"));
        let es = root(Lang::Es);
        assert!(es.contains("Uso: elager [OPTIONS] [COMANDO]"), "{es}");
        assert!(es.contains("--bind <DIRECCIÓN:PUERTO>"), "{es}");
        // the variable's name only, never its value
        assert!(es.contains("[entorno: ELAGER_TOKEN]"), "{es}");
        // never a variable's value in the help
        std::env::set_var("ELAGER_TOKEN", "geheim-123");
        let all = clihelp::render_all(&cmd, crate::helptexts::TEXTS, Lang::En);
        let raw = <super::Cli as clap::CommandFactory>::command().render_help().to_string();
        std::env::remove_var("ELAGER_TOKEN");
        assert!(all.iter().all(|(_, h)| !h.contains("geheim-123")) && !raw.contains("geheim-123"));
        // the real path: --help ends in DisplayHelp with the localized text,
        // a wrong call in clap's usage error (exit code 2)
        let e = clihelp::localize(<super::Cli as clap::CommandFactory>::command(), crate::helptexts::TEXTS, Lang::De)
            .try_get_matches_from(["elager", "--help"])
            .unwrap_err();
        assert_eq!(e.kind(), clap::error::ErrorKind::DisplayHelp);
        assert_eq!(e.exit_code(), 0);
        assert!(e.to_string().starts_with("ElagER – Werkstatt- und Verkaufsverwaltung für Elektrotechnik") && e.to_string().contains("Aufruf: elager"), "{e}");
        let e = clihelp::localize(<super::Cli as clap::CommandFactory>::command(), crate::helptexts::TEXTS, Lang::De)
            .try_get_matches_from(["elager", "--gibtsnicht"])
            .unwrap_err();
        assert_eq!(e.exit_code(), 2);
        // the localized command parses like the derived one
        let m = clihelp::localize(<super::Cli as clap::CommandFactory>::command(), crate::helptexts::TEXTS, Lang::De)
            .try_get_matches_from(["elager", "user", "add", "anna", "--role", "lager", "--readonly"])
            .unwrap();
        let c = <super::Cli as clap::FromArgMatches>::from_arg_matches(&m).unwrap();
        assert!(c.readonly);
        assert!(matches!(c.cmd, Some(super::Cmd::User { cmd: super::UserCmd::Add { ref name, role: Some(ref r) } }) if name == "anna" && r == "lager"));
    }

    /// Behind a reverse proxy a loopback address no longer means "local".
    #[test]
    fn a_missing_explicit_config_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("elager.ini");
        let e = super::check_explicit_config(Some(&missing), &missing).unwrap_err();
        assert_eq!(super::daemon::exit_code(&e), super::daemon::EXIT_UNUSABLE);
        assert!(e.to_string().contains("nicht gefunden"));
        // without --config the default file may be missing
        assert!(super::check_explicit_config(None, &missing).is_ok());
        std::fs::write(&missing, "[Server]\n").unwrap();
        assert!(super::check_explicit_config(Some(&missing), &missing).is_ok());
    }

    #[test]
    fn a_proxy_makes_loopback_requests_count_as_network() {
        let lo = "127.0.0.1:8484".parse().unwrap();
        let lo6 = "[::1]:8484".parse().unwrap();
        let lan = "0.0.0.0:8484".parse().unwrap();
        assert!(crate::auth::local_only(lo, false) && crate::auth::local_only(lo6, false));
        assert!(!crate::auth::local_only(lo, true) && !crate::auth::local_only(lo6, true));
        assert!(!crate::auth::local_only(lan, false) && !crate::auth::local_only(lan, true));
        // [Server] Proxy in the ElageR.ini switches it on, the command line cannot switch it off
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("ElageR.ini");
        std::fs::write(&f, "[Server]\nProxy=1\n").unwrap();
        let ini = crate::settings::ElagerIni::load(f).unwrap();
        let mut cli = <super::Cli as clap::Parser>::parse_from(["elager", "serve"]);
        super::apply_elager_ini(&mut cli, &ini).unwrap();
        assert!(cli.behind_proxy);
    }

    /// A new database has EleLa's category tree, so the first part can be created.
    #[tokio::test]
    async fn new_db_has_type_tree() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("neu.sq3");
        super::new_db(&path).await.unwrap();
        let db = crate::db::Db::connect(crate::db::ConnectOptions { url: format!("sqlite://{}", path.display()), readonly: false, create: false })
            .await
            .unwrap();
        db.reload_schema().await.unwrap();
        crate::db::ddl::install(&db).await.unwrap();
        let n = db.scalar("SELECT COUNT(*) AS n FROM tree_typ", &[]).await.unwrap().as_i64();
        assert_eq!(n, Some(100));
        // every parent exists
        let orphans = db
            .scalar("SELECT COUNT(*) AS n FROM tree_typ t WHERE t.ID_ID IS NOT NULL AND NOT EXISTS (SELECT 1 FROM tree_typ p WHERE p.ID = t.ID_ID)", &[])
            .await
            .unwrap()
            .as_i64();
        assert_eq!(orphans, Some(0));
        let a = crate::domain::Actor::new("tester");
        let typ = db.query_one("SELECT ID FROM tree_typ WHERE Bezeichnung = 'Widerstand'", &[]).await.unwrap().unwrap().int("id").unwrap();
        let id = crate::domain::parts::create_part(&db, &a, crate::data! {"bezeichnung" => "10k", "tree_typ_id" => typ}).await.unwrap();
        assert!(id > 0);
        // no type, unknown type, clearing the type: refused
        assert!(crate::domain::parts::create_part(&db, &a, crate::data! {"bezeichnung" => "x"}).await.is_err());
        let e = crate::domain::parts::create_part(&db, &a, crate::data! {"bezeichnung" => "y", "tree_typ_id" => 9999}).await.unwrap_err();
        assert!(e.to_string().contains("9999"), "{e}");
        assert!(crate::domain::parts::update_part(&db, &a, id, crate::data! {"tree_typ_id" => crate::db::Value::Null}).await.is_err());
        crate::domain::parts::update_part(&db, &a, id, crate::data! {"tree_typ_id" => 2}).await.unwrap();
    }
}
