#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 ElagER contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Test report of the CI (Testbericht).

`junit`: converts the output of `cargo test` (libtest, stable: no JSON
format) into JUnit XML, one file per CI job and database.

    testbericht.py junit --log cargo.log --suite "SQLite" --exit-code 0 \
        --out target/testbericht/junit-sqlite.xml

`summary`: reads JUnit files and writes a Markdown summary: counts per
suite and per database, failed tests, security-relevant test groups.

    testbericht.py summary target/testbericht/*.xml --out testbericht.md

Only the standard library; runs on the Linux, Windows and macOS runners.
"""

import argparse
import os
import re
import sys
import xml.etree.ElementTree as ET

# "Running unittests src/main.rs (target/debug/deps/elager-0123)",
# "Running tests/einzelinstanz.rs (…)", "Doc-tests scanread"
RUNNING = re.compile(r"^\s*(?:Running\s+(?:unittests\s+)?(\S+)|Doc-tests\s+(\S+))")
# "test a::b ... ok", "test a::b - should panic ... ok",
# "test a::b ... ignored, reason"; searched, not anchored: output of child
# processes may precede it on the same line
RESULT = re.compile(r"test (\S+)(?: - should panic)? \.\.\. (ok|FAILED|ignored(?:, .*)?)\s*$")
# doc tests: "test src/lib.rs - f (line 1) ... ok" (name with spaces)
RESULT_LINE = re.compile(r"^test (.+?)(?: - should panic)? \.\.\. (ok|FAILED|ignored(?:, .*)?)\s*$")
# "test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out"
TOTALS = re.compile(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored")
FAILURE_HEAD = re.compile(r"^---- (\S+)(?: - should panic)? (stdout|stderr) ----$")
MAX_DETAIL = 20000
# colour codes: the CI sets CARGO_TERM_COLOR=always
ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")

# Security-relevant groups: matched against the full test name (module path
# and function), lower case. Listed explicitly in the summary.
SECURITY_GROUPS = [
    ("Anmeldung, Sitzungen, Kennwörter, Token",
     re.compile(r"(^|::|_)(auth|login|logout|session|sitzung|passw|kennwort|argon|csrf|cookie)|(^|::|_)tokens?(_|$)")),
    ("Rechte und Rollen",
     re.compile(r"recht|rolle|(^|::|_)roles?(_|$|::)|permission|forbidden|unauthori|readonly|read_only|ai_readonly")),
    ("Offener Netzwerkserver",
     re.compile(r"open_network|open_without")),
    ("TLS",
     re.compile(r"(^|::|_)tls(_|$|::)|https|certificate|zertifikat")),
    ("Pfade, WebDAV, Link-Helfer",
     re.compile(r"(^|::)dav(_tests)?::|webdav|travers|dot_path|dotfile|hidden|gitpaths|linkhelper|path_escape|outside")),
    ("Datensicherung",
     re.compile(r"backup|sicherung|restore|ruecksicher|rücksicher")),
    ("Bank und Zahlungen",
     re.compile(r"bank|iban|camt|payment|zahlung")),
    ("Änderungsprotokoll (Audit)",
     re.compile(r"audit")),
]

DATABASES = [
    ("PostgreSQL", re.compile(r"postgres|(^|::|_)pg(_|$|::)")),
    ("MariaDB/MySQL", re.compile(r"mysql|maria")),
]


def parse_log(text):
    """Returns ([(binary, name, status, detail)], [(passed, failed, ignored)])."""
    binary = "tests"
    cases = []
    totals = []
    details = {}
    current = None
    buf = []
    in_failures = False
    for raw in text.splitlines():
        line = ANSI.sub("", raw.rstrip("\r"))
        m = RUNNING.match(line)
        if m:
            binary = m.group(1) or ("doctests " + m.group(2))
            in_failures = False
            continue
        m = FAILURE_HEAD.match(line)
        if m:
            if current:
                details.setdefault((binary, current), []).extend(buf)
            current, buf, in_failures = m.group(1), [], True
            continue
        if in_failures and current is not None:
            if line.strip() == "failures:" or line.startswith("test result:"):
                details.setdefault((binary, current), []).extend(buf)
                current, buf = None, []
                if line.startswith("test result:"):
                    in_failures = False
            else:
                buf.append(line)
                continue
        m = TOTALS.search(line)
        if m:
            totals.append(tuple(int(x) for x in m.groups()))
            continue
        m = RESULT_LINE.match(line) or RESULT.search(line)
        if m:
            status = m.group(2)
            status = "failed" if status == "FAILED" else ("ok" if status == "ok" else "skipped")
            cases.append([binary, m.group(1), status, ""])
    if current:
        details.setdefault((binary, current), []).extend(buf)
    for case in cases:
        if case[2] == "failed":
            lines = details.get((case[0], case[1]), [])
            case[3] = "\n".join(lines).strip()[-MAX_DETAIL:]
    return cases, totals


def failure_message(detail):
    """The panic message (line after "panicked at"), else the first line."""
    lines = [l for l in detail.splitlines() if l.strip()]
    for i, l in enumerate(lines):
        if "panicked at" in l:
            return (lines[i + 1] if i + 1 < len(lines) else l)[:200]
    return (lines or ["fehlgeschlagen"])[0][:200]


def write_junit(suite, cases, totals, exit_code, out):
    root = ET.Element("testsuites", name=suite)
    by_binary = {}
    for binary, name, status, detail in cases:
        by_binary.setdefault(binary, []).append((name, status, detail))
    parsed = (sum(1 for c in cases if c[2] == "ok"), sum(1 for c in cases if c[2] == "failed"),
              sum(1 for c in cases if c[2] == "skipped"))
    summed = tuple(sum(t[i] for t in totals) for i in range(3)) if totals else None
    problems = []
    warnings = []
    if exit_code != 0 and parsed[1] == 0:
        problems.append(f"cargo test endete mit {exit_code}, ohne dass ein Test fehlschlug "
                        "(Übersetzungsfehler, Absturz oder Abbruch; siehe Log des Jobs)")
    if summed is not None and summed != parsed:
        warnings.append(f"Zählung aus 'test result:' {summed} weicht von den gelesenen Zeilen {parsed} ab")
    if not cases and exit_code == 0:
        problems.append("keine Testergebnisse im Log gefunden")
    if problems:
        by_binary.setdefault("Testlauf", []).extend(
            ("testlauf_vollstaendig", "failed", p) for p in problems)
    for binary, items in by_binary.items():
        ts = ET.SubElement(root, "testsuite", name=f"{suite}: {binary}",
                           tests=str(len(items)),
                           failures=str(sum(1 for i in items if i[1] == "failed")),
                           skipped=str(sum(1 for i in items if i[1] == "skipped")),
                           errors="0")
        for name, status, detail in items:
            classname, _, short = name.rpartition("::")
            tc = ET.SubElement(ts, "testcase", classname=classname or binary, name=short or name)
            if status == "failed":
                f = ET.SubElement(tc, "failure", message=failure_message(detail))
                f.text = detail
            elif status == "skipped":
                ET.SubElement(tc, "skipped")
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    ET.ElementTree(root).write(out, encoding="utf-8", xml_declaration=True)
    return parsed, problems + warnings


def read_junit(path):
    """Returns (suite name, [(full test name, status)])."""
    root = ET.parse(path).getroot()
    suite = root.get("name") or os.path.basename(path)
    cases = []
    for tc in root.iter("testcase"):
        name = (tc.get("classname", "") + "::" + tc.get("name", "")).strip(":")
        if tc.find("failure") is not None or tc.find("error") is not None:
            status = "failed"
        elif tc.find("skipped") is not None:
            status = "skipped"
        else:
            status = "ok"
        cases.append((name, status))
    return suite, cases


def counts(cases):
    return (sum(1 for c in cases if c[1] == "ok"), sum(1 for c in cases if c[1] == "failed"),
            sum(1 for c in cases if c[1] == "skipped"))


def gaps(suites, jobs=(), required=()):
    """What keeps the report from "bestanden" besides failed tests: a job that did not
    succeed (jobs: (name, result) of GitHub's needs.<job>.result) and a required test run
    without a JUnit file or without a single test (e.g. the browser tests when their
    global setup failed: Playwright then writes no or an empty report)."""
    out = [f"Job „{name}“: {result or 'kein Ergebnis'}" for name, result in jobs if result != "success"]
    ran = {}
    for suite, cs in suites:
        ran[suite] = ran.get(suite, 0) + len(cs)
    out += [f"Testlauf „{name}“: keine Tests gelaufen" for name in required if not ran.get(name)]
    return out


def summary(paths, title, note="", jobs=(), required=()):
    suites = [read_junit(p) for p in sorted(paths)]
    out = [f"# {title}", ""]
    if note:
        out += [note, ""]
    missing = gaps(suites, jobs, required)
    if not suites:
        out += ["Keine JUnit-Dateien gefunden – die Testjobs haben keinen Bericht hochgeladen.", ""]
        out += [f"- {m}" for m in missing]
        return "\n".join(out), True
    total = counts([c for _, cs in suites for c in cs])
    state = "bestanden" if total[1] == 0 and not missing else "FEHLGESCHLAGEN"
    out += [f"**{state}:** {total[0]} bestanden, {total[1]} fehlgeschlagen, {total[2]} übersprungen "
            f"in {len(suites)} Testläufen.", ""]
    if missing:
        out += ["Ohne Ergebnis oder nicht erfolgreich:", ""] + [f"- {m}" for m in missing] + [""]
    out += ["| Testlauf (Job/Datenbank) | bestanden | fehlgeschlagen | übersprungen |",
            "|---|---:|---:|---:|"]
    for suite, cs in suites:
        p, f, s = counts(cs)
        out.append(f"| {suite} | {p} | {f} | {s} |")
    out.append("")

    out += ["## Nach Datenbank", "",
            "Tests, die eine bestimmte Datenbank im Namen tragen; alle übrigen laufen auf SQLite "
            "oder ohne Datenbank.", "",
            "| Datenbank | bestanden | fehlgeschlagen | übersprungen |", "|---|---:|---:|---:|"]
    rest = []
    db_cases = {name: [] for name, _ in DATABASES}
    for _, cs in suites:
        for c in cs:
            low = c[0].lower()
            for name, rx in DATABASES:
                if rx.search(low):
                    db_cases[name].append(c)
                    break
            else:
                rest.append(c)
    for name, _ in DATABASES:
        p, f, s = counts(db_cases[name])
        out.append(f"| {name} | {p} | {f} | {s} |")
    p, f, s = counts(rest)
    out += [f"| SQLite bzw. ohne Datenbank | {p} | {f} | {s} |", ""]

    failed = [(suite, c[0]) for suite, cs in suites for c in cs if c[1] == "failed"]
    out += ["## Fehlgeschlagene Tests", ""]
    if failed:
        out += [f"- `{name}` ({suite})" for suite, name in failed]
    else:
        out.append("Keine.")
    out.append("")

    out += ["## Sicherheitsrelevante Testgruppen", "",
            "Zuordnung über den Testnamen (Modulpfad und Funktion).", "",
            "| Gruppe | bestanden | fehlgeschlagen | übersprungen |", "|---|---:|---:|---:|"]
    details = []
    for group, rx in SECURITY_GROUPS:
        members = sorted({(c[0], c[1]) for _, cs in suites for c in cs if rx.search(c[0].lower())})
        p, f, s = counts(members)
        out.append(f"| {group} | {p} | {f} | {s} |")
        mark = {"ok": "ok", "failed": "**FEHLGESCHLAGEN**", "skipped": "übersprungen"}
        details += ["", f"<details><summary>{group} ({len(members)})</summary>", ""]
        details += [f"- `{n}` – {mark[st]}" for n, st in members] or ["- (keine Tests gefunden)"]
        details += ["", "</details>"]
    out += details
    out.append("")
    return "\n".join(out), total[1] > 0 or bool(missing)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    j = sub.add_parser("junit")
    j.add_argument("--log", required=True)
    j.add_argument("--suite", required=True)
    j.add_argument("--exit-code", type=int, default=0)
    j.add_argument("--out", required=True)
    s = sub.add_parser("summary")
    s.add_argument("files", nargs="*")
    s.add_argument("--out", required=True)
    s.add_argument("--title", default="Testbericht")
    s.add_argument("--note", default="", help="line below the title (commit, workflow run)")
    s.add_argument("--job", action="append", default=[], metavar="NAME=RESULT",
                   help="result of a test job (needs.<job>.result); anything but success fails the report")
    s.add_argument("--require", action="append", default=[], metavar="SUITE",
                   help="a test run that must have run at least one test")
    a = ap.parse_args()

    if a.cmd == "junit":
        try:
            with open(a.log, encoding="utf-8", errors="replace") as fh:
                text = fh.read()
        except FileNotFoundError:
            text = ""
        cases, totals = parse_log(text)
        (p, f, sk), problems = write_junit(a.suite, cases, totals, a.exit_code, a.out)
        print(f"{a.suite}: {p} bestanden, {f} fehlgeschlagen, {sk} übersprungen -> {a.out}")
        for problem in problems:
            print(f"::warning::{a.suite}: {problem}")
        return 0

    jobs = [tuple(j.split("=", 1)) if "=" in j else (j, "") for j in a.job]
    md, _ = summary([f for f in a.files if f.endswith(".xml")], a.title, a.note, jobs, a.require)
    with open(a.out, "w", encoding="utf-8") as fh:
        fh.write(md)
    step = os.environ.get("GITHUB_STEP_SUMMARY")
    if step:
        with open(step, "a", encoding="utf-8") as fh:
            fh.write(md + "\n")
    print(md)
    return 0


if __name__ == "__main__":
    sys.exit(main())
