#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 ElagER contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Text of a GitHub release (release.yml, job "publish").

Short on purpose: the intro of the "## [<version>]" section of Changelog.md
(everything before its first "### " entry), a fixed paragraph about the
packages, one sentence about the Windows signature of this run and a link
to the Changelog at the tag. The single entries stay in the Changelog.

    release-notes.py --changelog Changelog.md --version 0.5.0 --tag v0.5.0 \
        --repo Beerlesklopfer/ElageR --signed false --out notes.md

--signed true only when this run really signed the Windows files (SignPath,
tag build with the secret); anything else says "not signed".

Only the standard library. Test: .github/scripts/test-release-notes.py
"""

import argparse
import re
import sys

# German notes link the German page (German is the site default, at the root)
POLICY = "https://elager.bernau.family/code-signing-policy/"
SITE = "https://elager.bernau.family"
# GitHub refuses release notes over 125000 characters
LIMIT = 120000
CUT_AT = 118000

FALLBACK_INTRO = "Neue Version von ElagER; was sich geändert hat, steht im Changelog."

PACKAGES = (
    "## Pakete\n\n"
    "Linux: `.deb`, `.rpm`, `tar.gz` (x86_64) für Server und elager-cli, dazu apt- und "
    f"dnf-Paketquellen auf [elager.bernau.family]({SITE}). Windows: Installer und `.zip`. "
    "macOS: elager-cli. SBOMs und Testbericht liegen bei, `SHA256SUMS` deckt alle "
    "Dateien ab; Herkunftsnachweise (GitHub-Attestations) prüft "
    "`gh attestation verify <Datei> -R Beerlesklopfer/ElageR`."
)

WINDOWS_SIGNED = (
    "**Windows:** Programme und Installer (außer dem Deinstaller) sind per Authenticode "
    "signiert. Kostenlose Code-Signatur durch [SignPath.io](https://about.signpath.io/), "
    "Zertifikat der "
    f"[SignPath Foundation](https://signpath.org/); siehe [Code signing policy]({POLICY})."
)

WINDOWS_UNSIGNED = (
    "**Windows:** Die Windows-Dateien sind nicht signiert; Windows Defender kann sie "
    "fälschlich melden – für den Server dann das .zip nehmen. Siehe "
    f"[Code signing policy]({POLICY})."
)


def intro(changelog: str, version: str) -> str:
    """Text between "## [<version>]" (also "[v<version>]") and its first
    "### " sub-heading or the next "## " heading, trimmed; "" if missing."""
    head = re.compile(r"^## \[v?" + re.escape(version) + r"\]")
    lines = []
    inside = False
    for line in changelog.splitlines():
        if not inside:
            inside = bool(head.match(line))
            continue
        if line.startswith("### ") or line.startswith("## "):
            break
        lines.append(line)
    return "\n".join(lines).strip()


def cut(text: str) -> str:
    """Safety net: over LIMIT characters cut at a line end and mark the cut
    with "…" (the caller appends the Changelog link once, at the end)."""
    if len(text) <= LIMIT:
        return text
    out = []
    n = 0
    for line in text.split("\n"):
        n += len(line) + 1
        if n > CUT_AT:
            break
        out.append(line)
    body = "\n".join(out)
    # cut inside a code block: close it
    if sum(1 for l in out if l.lstrip().startswith("```")) % 2 == 1:
        body += "\n```"
    return body + "\n\n…"


def notes(changelog: str, version: str, tag: str, repo: str, signed: bool) -> str:
    link = f"Alle Änderungen im Einzelnen: [Changelog.md](https://github.com/{repo}/blob/{tag}/Changelog.md)"
    text = cut(intro(changelog, version) or FALLBACK_INTRO)
    windows = WINDOWS_SIGNED if signed else WINDOWS_UNSIGNED
    return f"{text}\n\n{PACKAGES}\n\n{windows}\n\n{link}\n"


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--changelog", default="Changelog.md")
    p.add_argument("--version", required=True)
    p.add_argument("--tag", required=True)
    p.add_argument("--repo", required=True, help="owner/name")
    p.add_argument("--signed", default="false", help="true only if this run signed the Windows files")
    p.add_argument("--out", help="file; default stdout")
    a = p.parse_args()
    with open(a.changelog, encoding="utf-8") as f:
        changelog = f.read()
    if not intro(changelog, a.version):
        # workflow command: shows as a warning in the run; stdout only when
        # the notes go to a file, so they are never mixed with it
        print(f"::warning::Changelog: keine Einleitung für ## [{a.version}] gefunden",
              file=sys.stdout if a.out else sys.stderr)
    text = notes(changelog, a.version, a.tag, a.repo, a.signed.strip().lower() == "true")
    if a.out:
        with open(a.out, "w", encoding="utf-8") as f:
            f.write(text)
    else:
        sys.stdout.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
