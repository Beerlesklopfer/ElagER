// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `--help` in the system language, shared by `elager` and `elager-cli`.
//!
//! Parsing stays with clap derive. Only when parsing ends in help is the
//! command built a second time, here, with every text taken from the
//! binary's text table (one entry per stable id, five languages) and clap's
//! own headings and notes replaced; a normal run never pays for it.
//!
//! Language: the first non-empty of `LC_ALL`, `LC_MESSAGES`, `LANG` (POSIX
//! order; `C`/`POSIX` and unknown languages mean English). Without any of
//! them: Windows asks for the user's UI language, macOS reads
//! `defaults read -g AppleLanguages` (then `AppleLocale`; at most a second
//! each, else English), elsewhere English. GNU's `LANGUAGE` is not read.
//!
//! Ids of a text table:
//! - `""` the program's about, `"db uninstall"` the about of a subcommand
//!   (path of subcommand names, separated by spaces);
//! - `"<path>#after"` text after the options (optional);
//! - `"<path>/<arg id>"` help of an argument, global arguments under the
//!   root path (`"/server"`); `"<path>/<arg id>#value"` its value name
//!   (required for every argument that takes a value).
//!
//! Not translated (clap has no hook short of replacing its parser output):
//! the `[OPTIONS]` placeholder in the usage line, and clap's error messages
//! for wrong calls, which stay English as a whole (message and usage line).

use clap::builder::PossibleValue;
use clap::{Arg, Command};

/// One text in all languages, in the order of [`Lang`].
pub type Entry = (&'static str, [&'static str; 5]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En = 0,
    De = 1,
    Fr = 2,
    Es = 3,
    Pt = 4,
}

#[cfg(test)]
impl Lang {
    pub const ALL: [Lang; 5] = [Lang::En, Lang::De, Lang::Fr, Lang::Es, Lang::Pt];
}

/// Language of a locale name such as `de_DE.UTF-8`, `pt-BR`, `fr_CH@euro`;
/// `C`, `POSIX` and anything unknown are English.
pub fn lang_of_locale(locale: &str) -> Lang {
    let base = locale.split(['.', '@']).next().unwrap_or("");
    let code = base.split(['_', '-']).next().unwrap_or("").to_ascii_lowercase();
    match code.as_str() {
        "de" => Lang::De,
        "fr" => Lang::Fr,
        "es" => Lang::Es,
        "pt" => Lang::Pt,
        _ => Lang::En,
    }
}

/// Language from the locale variables, read through `get`: the first
/// non-empty of LC_ALL, LC_MESSAGES, LANG decides; None if all are unset.
pub fn lang_from_vars(get: impl Fn(&str) -> Option<String>) -> Option<Lang> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|v| get(v).filter(|s| !s.is_empty()))
        .map(|s| lang_of_locale(&s))
}

/// The language for the help of this process.
pub fn detect() -> Lang {
    lang_from_vars(|v| std::env::var(v).ok()).or_else(platform_lang).unwrap_or(Lang::En)
}

#[cfg(windows)]
fn platform_lang() -> Option<Lang> {
    // SAFETY: no arguments, returns the LANGID of the user's UI language
    let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    Some(lang_of_langid(id))
}

#[cfg(target_os = "macos")]
fn platform_lang() -> Option<Lang> {
    for key in ["AppleLanguages", "AppleLocale"] {
        if let Some(out) = defaults_read(key) {
            if let Some(first) = first_apple_language(&out) {
                return Some(lang_of_locale(first));
            }
        }
    }
    None
}

/// `defaults read -g <key>`, given at most a second (a hanging `defaults`
/// must not hold up `--help`; it is killed and the help comes in English).
#[cfg(target_os = "macos")]
fn defaults_read(key: &str) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let mut child = Command::new("/usr/bin/defaults")
        .args(["read", "-g", key])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    status.success().then_some(out)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_lang() -> Option<Lang> {
    None
}

/// Language of a Windows LANGID (primary language in the low 10 bits).
#[cfg_attr(not(windows), allow(dead_code))]
fn lang_of_langid(id: u16) -> Lang {
    match id & 0x3ff {
        0x07 => Lang::De,
        0x0c => Lang::Fr,
        0x0a => Lang::Es,
        0x16 => Lang::Pt,
        _ => Lang::En,
    }
}

/// First entry of `defaults read -g AppleLanguages` (a plist array such as
/// `(\n    "de-DE",\n    en\n)`) or the plain value of AppleLocale.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn first_apple_language(out: &str) -> Option<&str> {
    out.split(['(', ')', ',', '"', '\n']).map(str::trim).find(|t| !t.is_empty())
}

/// clap's own words in one language.
struct Builtins {
    usage: &'static str,
    commands: &'static str,
    arguments: &'static str,
    options: &'static str,
    command: &'static str,
    help: &'static str,
    version: &'static str,
    help_cmd: &'static str,
    help_cmd_arg: &'static str,
    env: &'static str,
    default: &'static str,
    possible: &'static str,
}

const BUILTINS: [Builtins; 5] = [
    Builtins {
        usage: "Usage",
        commands: "Commands",
        arguments: "Arguments",
        options: "Options",
        command: "COMMAND",
        help: "Print help",
        version: "Print version",
        help_cmd: "Print this message or the help of the given subcommand(s)",
        help_cmd_arg: "Print help for the subcommand(s)",
        env: "env",
        default: "default",
        possible: "possible values",
    },
    Builtins {
        usage: "Aufruf",
        commands: "Befehle",
        arguments: "Argumente",
        options: "Optionen",
        command: "BEFEHL",
        help: "Hilfe anzeigen",
        version: "Version anzeigen",
        help_cmd: "Diese Hilfe oder die Hilfe der angegebenen Befehle anzeigen",
        help_cmd_arg: "Hilfe zu den Befehlen anzeigen",
        env: "Umgebung",
        default: "Standard",
        possible: "mögliche Werte",
    },
    Builtins {
        usage: "Utilisation",
        // clap adds the colon to a heading: French's no-break space is part of it
        commands: "Commandes\u{a0}",
        arguments: "Arguments\u{a0}",
        options: "Options\u{a0}",
        command: "COMMANDE",
        help: "Afficher l'aide",
        version: "Afficher la version",
        help_cmd: "Afficher ce message ou l'aide des sous-commandes indiquées",
        help_cmd_arg: "Afficher l'aide des sous-commandes",
        env: "env",
        default: "par défaut",
        possible: "valeurs possibles",
    },
    Builtins {
        usage: "Uso",
        commands: "Comandos",
        arguments: "Argumentos",
        options: "Opciones",
        command: "COMANDO",
        help: "Mostrar la ayuda",
        version: "Mostrar la versión",
        help_cmd: "Mostrar este mensaje o la ayuda de los subcomandos indicados",
        help_cmd_arg: "Mostrar la ayuda de los subcomandos",
        env: "entorno",
        default: "por defecto",
        possible: "valores posibles",
    },
    Builtins {
        usage: "Uso",
        commands: "Comandos",
        arguments: "Argumentos",
        options: "Opções",
        command: "COMANDO",
        help: "Mostrar a ajuda",
        version: "Mostrar a versão",
        help_cmd: "Mostrar esta mensagem ou a ajuda dos subcomandos indicados",
        help_cmd_arg: "Mostrar a ajuda dos subcomandos",
        env: "ambiente",
        default: "padrão",
        possible: "valores possíveis",
    },
];

/// What goes between a word and its colon: French has a no-break space.
fn sep(lang: Lang) -> &'static str {
    if lang == Lang::Fr {
        "\u{a0}"
    } else {
        ""
    }
}

fn lookup(texts: &[Entry], id: &str, lang: Lang) -> Option<&'static str> {
    texts.iter().find(|(k, _)| *k == id).map(|(_, t)| t[lang as usize])
}

/// A help text ready to show: French keeps its space before `:` `;` `»` and
/// after `«` as a no-break space, so wrapping never starts a line with them.
fn text(texts: &[Entry], id: &str, lang: Lang) -> Option<String> {
    let t = lookup(texts, id, lang)?;
    Some(if lang == Lang::Fr {
        t.replace(" :", "\u{a0}:").replace(" ;", "\u{a0};").replace(" »", "\u{a0}»").replace("« ", "«\u{a0}")
    } else {
        t.to_owned()
    })
}

fn child_path(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.to_owned()
    } else {
        format!("{path} {name}")
    }
}

fn arg_key(path: &str, a: &Arg) -> String {
    let id = a.get_id().as_str();
    if a.is_global_set() {
        format!("/{id}")
    } else {
        format!("{path}/{id}")
    }
}

#[cfg(test)]
fn is_builtin(a: &Arg) -> bool {
    matches!(a.get_id().as_str(), "help" | "version")
}

/// Parses the command line like `T::parse()`; the help comes in the system
/// language with the texts of `texts`.
pub fn parse<T: clap::Parser>(texts: &[Entry]) -> T {
    use clap::error::ErrorKind;
    match T::try_parse() {
        Ok(t) => t,
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand) => {
            // the same again, localized: prints the help and exits
            let mut cmd = localize(T::command(), texts, detect());
            let m = cmd.get_matches_mut();
            T::from_arg_matches(&m).unwrap_or_else(|e| e.format(&mut cmd).exit())
        }
        // the version needs no language; clap's error messages are English
        // only: keep them whole
        Err(e) => e.exit(),
    }
}

/// `cmd` built (help and version flags, help subcommand, global arguments in
/// every subcommand) with all texts in `lang`. Texts missing in the table
/// keep what clap derive gave them.
pub fn localize(mut cmd: Command, texts: &[Entry], lang: Lang) -> Command {
    cmd.build();
    let s = cmd.get_styles().get_usage();
    let usage = format!("{}{}{}:{}", s.render(), BUILTINS[lang as usize].usage, sep(lang), s.render_reset());
    let t = Templates {
        full: format!("{{before-help}}{{about-with-newline}}\n{usage} {{usage}}\n\n{{all-args}}{{after-help}}"),
        bare: format!("{{before-help}}{{about-with-newline}}\n{usage} {{usage}}{{after-help}}"),
    };
    apply(cmd, "", texts, lang, &t)
}

/// clap's help templates with the usage heading translated: `bare` for a
/// command with nothing to list (clap's own choice then).
struct Templates {
    full: String,
    bare: String,
}

/// Template and clap's headings of one command.
fn frame(cmd: Command, lang: Lang, t: &Templates) -> Command {
    let b = &BUILTINS[lang as usize];
    let lists = cmd.get_arguments().any(|a| !a.is_hide_set()) || cmd.has_subcommands();
    cmd.help_template(if lists { t.full.clone() } else { t.bare.clone() })
        .subcommand_help_heading(b.commands)
        .subcommand_value_name(b.command)
}

fn apply(cmd: Command, path: &str, texts: &[Entry], lang: Lang, t: &Templates) -> Command {
    let mut cmd = frame(cmd, lang, t);
    if let Some(t) = text(texts, path, lang) {
        cmd = cmd.about(t).long_about(None);
    }
    if let Some(t) = text(texts, &format!("{path}#after"), lang) {
        cmd = cmd.after_help(t).after_long_help(None);
    }
    cmd = cmd.mut_args(|a| localize_arg(a, path, texts, lang));
    cmd.mut_subcommands(|sc| {
        if sc.get_name() == "help" {
            help_subcommand(sc, path, texts, lang, t)
        } else {
            let p = child_path(path, sc.get_name());
            apply(sc, &p, texts, lang, t)
        }
    })
}

fn localize_arg(mut a: Arg, path: &str, texts: &[Entry], lang: Lang) -> Arg {
    let b = &BUILTINS[lang as usize];
    let heading = if a.is_positional() { b.arguments } else { b.options };
    match a.get_id().as_str() {
        "help" => return a.help(b.help).long_help(None).help_heading(heading),
        "version" => return a.help(b.version).long_help(None).help_heading(heading),
        _ => {}
    }
    let key = arg_key(path, &a);
    if let Some(v) = lookup(texts, &format!("{key}#value"), lang) {
        a = a.value_name(v);
    }
    // the variable's name only: clap would also print its value (a token,
    // say); always hidden, a text from the table or not
    let env = a.get_env().filter(|_| !a.is_hide_env_set()).map(|e| e.to_string_lossy().into_owned());
    a = a.hide_env(true);
    let c = format!("{}:", sep(lang));
    let help = text(texts, &key, lang).or_else(|| env.as_ref().map(|_| a.get_help().map(ToString::to_string).unwrap_or_default()));
    if let Some(mut help) = help {
        // clap's bracketed notes after the help, translated
        if a.get_action().takes_values() {
            let pv: Vec<String> =
                a.get_possible_values().iter().filter(|p| !p.is_hide_set()).map(PossibleValue::get_name).map(str::to_owned).collect();
            if !pv.is_empty() && !a.is_hide_possible_values_set() {
                help.push_str(&format!(" [{}{c} {}]", b.possible, pv.join(", ")));
                a = a.hide_possible_values(true);
            }
            let dv: Vec<String> = a.get_default_values().iter().map(|v| v.to_string_lossy().into_owned()).collect();
            if !dv.is_empty() && !a.is_hide_default_value_set() {
                help.push_str(&format!(" [{}{c} {}]", b.default, dv.join(", ")));
                a = a.hide_default_value(true);
            }
        }
        if let Some(env) = env {
            help.push_str(&format!(" [{}{c} {env}]", b.env));
        }
        a = a.help(help.trim_start().to_owned()).long_help(None);
    }
    a.help_heading(heading)
}

/// The help subcommand mirrors the tree of subcommands (for `help <cmd>`).
fn help_subcommand(sc: Command, path: &str, texts: &[Entry], lang: Lang, t: &Templates) -> Command {
    let b = &BUILTINS[lang as usize];
    frame(sc, lang, t)
        .about(b.help_cmd)
        .mut_args(|a| {
            let h = if a.is_positional() { b.arguments } else { b.options };
            if a.get_id() == "subcommand" { a.help(b.help_cmd_arg).value_name(b.command).help_heading(h) } else { a.help_heading(h) }
        })
        .mut_subcommands(|c| mirror(c, path, texts, lang, t))
}

fn mirror(c: Command, parent: &str, texts: &[Entry], lang: Lang, t: &Templates) -> Command {
    let c = frame(c, lang, t);
    if c.get_name() == "help" {
        return c.about(BUILTINS[lang as usize].help_cmd);
    }
    let p = child_path(parent, c.get_name());
    let c = match text(texts, &p, lang) {
        Some(t) => c.about(t),
        None => c,
    };
    c.mut_subcommands(|g| mirror(g, &p, texts, lang, t))
}

/// All ids `cmd` needs in a text table (for the tests of each binary).
#[cfg(test)]
pub fn required_ids(cmd: &Command) -> Vec<String> {
    fn walk(cmd: &Command, path: &str, out: &mut Vec<String>) {
        out.push(path.to_owned());
        for a in cmd.get_arguments().filter(|a| !is_builtin(a)) {
            let key = arg_key(path, a);
            if a.get_action().takes_values() {
                out.push(format!("{key}#value"));
            }
            out.push(key);
        }
        for sc in cmd.get_subcommands().filter(|sc| sc.get_name() != "help") {
            walk(sc, &child_path(path, sc.get_name()), out);
        }
    }
    let mut cmd = cmd.clone();
    cmd.build();
    let mut out = Vec::new();
    walk(&cmd, "", &mut out);
    out.sort();
    out.dedup();
    out
}

/// Checks a binary's text table against its command; returns the problems.
#[cfg(test)]
pub fn check_table(cmd: &Command, texts: &[Entry]) -> Vec<String> {
    let need = required_ids(cmd);
    let mut problems = Vec::new();
    // custom headings come in the order of the first argument carrying them:
    // positionals first, so "Arguments" stays above "Options" as with clap
    fn order(cmd: &Command, path: &str, problems: &mut Vec<String>) {
        let mut seen_option = false;
        for a in cmd.get_arguments() {
            if a.is_positional() && seen_option {
                problems.push(format!("positional {:?} after an option in {path:?}", a.get_id().as_str()));
            }
            seen_option |= !a.is_positional();
        }
        for sc in cmd.get_subcommands().filter(|sc| sc.get_name() != "help") {
            order(sc, &child_path(path, sc.get_name()), problems);
        }
    }
    let mut built = cmd.clone();
    built.build();
    order(&built, "", &mut problems);
    for id in &need {
        if !texts.iter().any(|(k, _)| k == id) {
            problems.push(format!("missing: {id:?}"));
        }
    }
    for (i, (k, t)) in texts.iter().enumerate() {
        let known = need.contains(&k.to_string()) || k.strip_suffix("#after").is_some_and(|p| need.contains(&p.to_string()));
        if !known {
            problems.push(format!("unknown id: {k:?}"));
        }
        if texts[..i].iter().any(|(o, _)| o == k) {
            problems.push(format!("duplicate id: {k:?}"));
        }
        for l in Lang::ALL {
            if t[l as usize].trim().is_empty() {
                problems.push(format!("empty: {k:?} {l:?}"));
            }
        }
    }
    problems
}

/// Rendered help of every (sub)command in `lang` as `--help` prints it (no
/// long help anywhere), wrapped at 80 columns,
/// with the command path.
#[cfg(test)]
pub fn render_all(cmd: &Command, texts: &[Entry], lang: Lang) -> Vec<(String, String)> {
    fn walk(cmd: &Command, path: &str, out: &mut Vec<(String, String)>) {
        let mut c = cmd.clone().term_width(80);
        out.push((path.to_owned(), c.render_help().to_string()));
        for sc in cmd.get_subcommands() {
            if sc.get_name() == "help" {
                // `help help`; its mirrored subtree is never shown (`help db`
                // shows the real `db`)
                out.push((child_path(path, "help"), sc.clone().term_width(80).render_help().to_string()));
            } else {
                walk(sc, &child_path(path, sc.get_name()), out);
            }
        }
    }
    let cmd = localize(cmd.clone(), texts, lang);
    let mut out = Vec::new();
    walk(&cmd, "", &mut out);
    out
}

/// Checks the rendered help of every (sub)command in every language: lines
/// of at most 80 columns, the about of the root, clap's headings and notes
/// translated (no English left over outside English); returns the problems.
#[cfg(test)]
pub fn check_rendered(cmd: &Command, texts: &[Entry]) -> Vec<String> {
    let mut problems = Vec::new();
    for lang in Lang::ALL {
        let b = &BUILTINS[lang as usize];
        for (path, help) in render_all(cmd, texts, lang) {
            for line in help.lines() {
                if line.chars().count() > 80 {
                    problems.push(format!("{lang:?} {path:?}: line longer than 80: {line:?}"));
                }
            }
            let help_node = path == "help" || path.ends_with(" help");
            let headings = if help_node {
                help.contains(&format!("{}:\n", b.commands))
            } else {
                help.contains(&format!("{}:\n", b.options)) && help.contains(b.help)
            };
            if !help.contains(&format!("{}{}: ", b.usage, sep(lang))) || !headings {
                problems.push(format!("{lang:?} {path:?}: clap headings not translated"));
            }
            if help.contains(&format!("<{}>", BUILTINS[0].command)) && lang != Lang::En {
                problems.push(format!("{lang:?} {path:?}: English placeholder left"));
            }
            let en = &BUILTINS[0];
            let pairs = [
                (en.usage, b.usage),
                (en.commands, b.commands),
                (en.options, b.options),
                (en.arguments, b.arguments),
                (en.help, b.help),
                (en.version, b.version),
                (en.env, b.env),
                (en.default, b.default),
                (en.possible, b.possible),
            ];
            for (english, local) in pairs.into_iter().filter(|(e, l)| e != l) {
                for left in [format!("{english}:"), format!("[{english}"), format!("  {english}\n")] {
                    if help.contains(&left) && !help.contains(&format!("{}:", local)) {
                        problems.push(format!("{lang:?} {path:?}: English {left:?} left"));
                    }
                }
                if help.contains(english) && (english == en.help || english == en.version) {
                    problems.push(format!("{lang:?} {path:?}: English {english:?} left"));
                }
            }
            if path.is_empty() {
                let about = text(texts, "", lang).unwrap_or_default();
                let first_words: String = about.split_whitespace().take(3).collect::<Vec<_>>().join(" ");
                if !help.starts_with(&first_words) {
                    problems.push(format!("{lang:?}: help does not start with {first_words:?}"));
                }
            }
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn vars(pairs: &[(&str, &str)]) -> Option<Lang> {
        let m: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        lang_from_vars(|k| m.get(k).cloned())
    }

    #[test]
    fn locale_names() {
        assert_eq!(lang_of_locale("de_DE.UTF-8"), Lang::De);
        assert_eq!(lang_of_locale("pt_BR"), Lang::Pt);
        assert_eq!(lang_of_locale("pt-PT"), Lang::Pt);
        assert_eq!(lang_of_locale("fr_CH@euro"), Lang::Fr);
        assert_eq!(lang_of_locale("es"), Lang::Es);
        assert_eq!(lang_of_locale("DE_at"), Lang::De);
        assert_eq!(lang_of_locale("C"), Lang::En);
        assert_eq!(lang_of_locale("C.UTF-8"), Lang::En);
        assert_eq!(lang_of_locale("POSIX"), Lang::En);
        assert_eq!(lang_of_locale("ja_JP.UTF-8"), Lang::En);
        assert_eq!(lang_of_locale("en_GB.UTF-8"), Lang::En);
        assert_eq!(lang_of_locale(""), Lang::En);
    }

    #[test]
    fn env_precedence() {
        assert_eq!(vars(&[]), None);
        assert_eq!(vars(&[("LANG", "de_DE.UTF-8")]), Some(Lang::De));
        assert_eq!(vars(&[("LANG", "de_DE.UTF-8"), ("LC_MESSAGES", "fr_FR.UTF-8")]), Some(Lang::Fr));
        assert_eq!(vars(&[("LANG", "de_DE"), ("LC_MESSAGES", "fr_FR"), ("LC_ALL", "es_ES")]), Some(Lang::Es));
        // empty values do not count
        assert_eq!(vars(&[("LANG", "pt_BR.UTF-8"), ("LC_ALL", "")]), Some(Lang::Pt));
        // the first set one decides, even when it is C or unknown
        assert_eq!(vars(&[("LANG", "de_DE.UTF-8"), ("LC_ALL", "C")]), Some(Lang::En));
        assert_eq!(vars(&[("LANG", "de_DE.UTF-8"), ("LC_MESSAGES", "POSIX")]), Some(Lang::En));
        assert_eq!(vars(&[("LANG", "fr_FR"), ("LC_ALL", "ja_JP.UTF-8")]), Some(Lang::En));
    }

    #[test]
    fn platform_values() {
        assert_eq!(lang_of_langid(0x0407), Lang::De);
        assert_eq!(lang_of_langid(0x0807), Lang::De);
        assert_eq!(lang_of_langid(0x040c), Lang::Fr);
        assert_eq!(lang_of_langid(0x0c0a), Lang::Es);
        assert_eq!(lang_of_langid(0x0416), Lang::Pt);
        assert_eq!(lang_of_langid(0x0409), Lang::En);
        assert_eq!(lang_of_langid(0x0411), Lang::En);
        assert_eq!(first_apple_language("(\n    \"de-DE\",\n    \"en-US\"\n)\n"), Some("de-DE"));
        assert_eq!(first_apple_language("(\n    fr,\n    en\n)\n"), Some("fr"));
        assert_eq!(first_apple_language("pt_BR\n"), Some("pt_BR"));
        assert_eq!(first_apple_language("(\n)\n"), None);
    }
}
