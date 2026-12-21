#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 ElagER contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Tests of release-notes.py against the real Changelog.md and synthetic
sections. Run from the repository root:

    python3 .github/scripts/test-release-notes.py
"""

import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
SCRIPT = os.path.join(HERE, "release-notes.py")
CHANGELOG = os.path.join(ROOT, "Changelog.md")
REPO = "Beerlesklopfer/ElageR"
POLICY = "https://elager.bernau.family/code-signing-policy/"


def run_full(version, signed, changelog=CHANGELOG, tag=None):
    """(notes, stdout of the script)"""
    tag = tag or f"v{version}"
    with tempfile.TemporaryDirectory() as d:
        out = os.path.join(d, "notes.md")
        r = subprocess.run(
            [sys.executable, SCRIPT, "--changelog", changelog, "--version", version,
             "--tag", tag, "--repo", REPO, "--signed", signed, "--out", out],
            check=True, capture_output=True, text=True,
        )
        with open(out, encoding="utf-8") as f:
            return f.read(), r.stdout


def run(version, signed, changelog=CHANGELOG, tag=None):
    return run_full(version, signed, changelog, tag)[0]


def synthetic(text):
    f = tempfile.NamedTemporaryFile("w", suffix=".md", delete=False, encoding="utf-8")
    f.write(text)
    f.close()
    return f.name


class RealChangelog(unittest.TestCase):
    def check(self, version, first_words):
        for signed in ("false", "true"):
            n, stdout = run_full(version, signed)
            self.assertNotIn("::warning::", stdout)
            self.assertEqual(n.count("[Changelog.md]("), 1)
            self.assertNotIn("/en/", n)
            self.assertIn("SBOMs und Testbericht liegen bei", n)
            self.assertIn("`gh attestation verify <Datei> -R Beerlesklopfer/ElageR`", n)
            self.assertNotIn("Herkunftsnachweise liegen", n)
            self.assertTrue(n.startswith(first_words), n[:200])
            self.assertLess(len(n), 6000, f"{version}: {len(n)} Zeichen")
            self.assertNotIn("\n### ", "\n" + n)
            headings = [l for l in n.splitlines() if l.startswith("#")]
            self.assertEqual(headings, ["## Pakete"])
            self.assertIn("SHA256SUMS", n)
            self.assertIn("https://elager.bernau.family", n)
            self.assertIn(POLICY, n)
            self.assertTrue(n.rstrip().endswith(
                f"Alle Änderungen im Einzelnen: [Changelog.md](https://github.com/{REPO}/blob/v{version}/Changelog.md)"))
            if signed == "true":
                self.assertIn("Installer (außer dem Deinstaller) sind per Authenticode signiert. "
                              "Kostenlose Code-Signatur durch [SignPath.io]", n)
                self.assertNotIn("nicht signiert", n)
            else:
                self.assertIn("nicht signiert", n)
                self.assertIn("für den Server dann das .zip nehmen", n)
                self.assertNotIn("SignPath.io", n)

    def test_050(self):
        self.check("0.5.0", "Vierte Veröffentlichung")

    def test_030(self):
        self.check("0.3.0", "Dritte Veröffentlichung")


class Synthetic(unittest.TestCase):
    def test_no_intro(self):
        p = synthetic("# Changelog\n\n## [1.0.0] – 2027-01-01\n\n### Eintrag\n\n- eins\n\n## [0.9.0]\n\nalt\n")
        try:
            n, stdout = run_full("1.0.0", "false", changelog=p)
        finally:
            os.unlink(p)
        self.assertTrue(n.startswith("Neue Version von ElagER"), n)
        self.assertIn("::warning::Changelog: keine Einleitung für ## [1.0.0] gefunden", stdout)
        self.assertNotIn("eins", n)
        self.assertNotIn("alt", n)

    def test_missing_section_and_v_prefix(self):
        p = synthetic("## [v2.0.0]\n\nZwei.\n\n## [1.0.0]\n\nEins.\n")
        try:
            self.assertTrue(run("2.0.0", "false", changelog=p).startswith("Zwei.\n\n## Pakete"))
            # regex characters in the version are literal: 1.0.0 must not match 1x0x0
            self.assertTrue(run("1x0x0", "false", changelog=p).startswith("Neue Version"))
            n, stdout = run_full("3.0.0", "false", changelog=p)
            self.assertTrue(n.startswith("Neue Version"))
            self.assertIn("::warning::Changelog: keine Einleitung für ## [3.0.0] gefunden", stdout)
        finally:
            os.unlink(p)

    def test_intro_ends_at_next_version(self):
        p = synthetic("## [1.1.0]\n\nNur das.\n## [1.0.0]\n\nNicht das.\n")
        try:
            n = run("1.1.0", "true", changelog=p)
        finally:
            os.unlink(p)
        self.assertTrue(n.startswith("Nur das.\n\n## Pakete"), n)
        self.assertNotIn("Nicht das", n)

    def test_safety_cut(self):
        body = "\n".join(["x" * 99] * 1500)  # 150000 characters
        p = synthetic(f"## [1.0.0]\n\n```\n{body}\n```\n")
        try:
            n = run("1.0.0", "false", changelog=p)
        finally:
            os.unlink(p)
        self.assertLess(len(n), 120000)
        self.assertIn("```\n\n…\n\n## Pakete", n)
        # the Changelog link only once, at the end
        self.assertEqual(n.count("Alle Änderungen im Einzelnen"), 1)
        self.assertTrue(n.rstrip().endswith("/blob/v1.0.0/Changelog.md)"))

    def test_signed_only_on_true(self):
        p = synthetic("## [1.0.0]\n\nText.\n")
        try:
            for value in ("", "false", "1", "yes", "enabled"):
                self.assertIn("nicht signiert", run("1.0.0", value, changelog=p), value)
            self.assertNotIn("nicht signiert", run("1.0.0", "true", changelog=p))
        finally:
            os.unlink(p)


if __name__ == "__main__":
    unittest.main(verbosity=2)
