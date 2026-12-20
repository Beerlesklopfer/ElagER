#!/bin/bash
# SPDX-FileCopyrightText: 2026 ElagER contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# Builds the macOS package of elager-cli from a release binary (runs on a Mac):
#
#   ElageR-Link.app            app bundle, handler of elager:// links
#     Contents/MacOS/applet       AppleScript applet: `on open location` hands
#                                 the link to elager-cli open-url
#     Contents/MacOS/elager-cli   the program itself (also for the terminal)
#     Contents/Info.plist         CFBundleURLTypes: elager
#     Contents/Resources/applet.icns  the ElagER logo (packaging/macos/applet.icns)
#   elager-cli.1                  man page (English; de/fr/es/pt in man/)
#
# packed as dist/elager-cli-<version>-macos-<arch>.tar.gz (and .zip). Unsigned
# and not notarized (only signed ad hoc, which Apple silicon needs to run it):
# after downloading, remove the quarantine flag (see README, elager-cli on macOS):
#   xattr -dr com.apple.quarantine ElageR-Link.app
#
# Usage: packaging/macos/build-app.sh [path/to/elager-cli] [outdir]
#   default binary: target/release/elager-cli, default outdir: dist (both in the
#   repository; paths given are taken relative to the current folder)
#   the version comes from Cargo.toml (ELAGER_VERSION overrides it)
set -euo pipefail
# arguments relative to where the script is called from, defaults relative to the repository
abs() { case "$1" in /*) printf '%s\n' "$1" ;; *) printf '%s\n' "$PWD/$1" ;; esac; }
bin="${1:+$(abs "$1")}"
out="${2:+$(abs "$2")}"
cd "$(dirname "$0")/../.."
bin="${bin:-$PWD/target/release/elager-cli}"
out="${out:-$PWD/dist}"
[[ "$(uname -s)" == Darwin ]] || { echo "build-app.sh läuft nur unter macOS (osacompile, plutil, codesign)" >&2; exit 2; }
[[ -x "$bin" ]] || { echo "Programm fehlt: $bin (erst: cargo build --release --bin elager-cli)" >&2; exit 2; }
version="${ELAGER_VERSION:-$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)}"
[[ -n "$version" ]] || { echo "Version nicht aus Cargo.toml lesbar" >&2; exit 2; }
arch="$(lipo -archs "$bin" 2>/dev/null | tr ' ' '-' || uname -m)"
name="elager-cli-$version-macos-$arch"

work="$(mktemp -d "${TMPDIR:-/tmp}/elager-app.XXXXXX")"
trap 'rm -rf "$work"' EXIT
app="$work/$name/ElageR-Link.app"
mkdir -p "$work/$name"

# the applet: elager-cli lies next to it inside the bundle
cat > "$work/link.applescript" <<'APPLESCRIPT'
on open location theURL
	set cli to (POSIX path of (path to me)) & "Contents/MacOS/elager-cli"
	try
		do shell script quoted form of cli & " open-url -- " & quoted form of theURL & " >/dev/null 2>&1 &"
	end try
end open location

on run
	display dialog "ElagER-Link öffnet elager://-Links aus dem Browser mit elager-cli." buttons {"OK"} default button 1
end run
APPLESCRIPT
osacompile -o "$app" "$work/link.applescript"
install -m755 "$bin" "$app/Contents/MacOS/elager-cli"
# the logo instead of the applet's script icon (ICNS from assets/logo/elager-mark.svg)
install -m644 packaging/macos/applet.icns "$app/Contents/Resources/applet.icns"

plist="$app/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string io.github.beerlesklopfer.elager-cli.link "$plist"
plutil -replace CFBundleName -string ElageR-Link "$plist"
plutil -replace CFBundleShortVersionString -string "$version" "$plist"
plutil -replace CFBundleVersion -string "$version" "$plist"
plutil -replace LSUIElement -bool YES "$plist"
plutil -replace CFBundleURLTypes -json '[{"CFBundleURLName":"ElageR-Link","CFBundleURLSchemes":["elager"]}]' "$plist"
plutil -lint "$plist"
# the changed Info.plist breaks the applet's seal: sign again, ad hoc
codesign --force --deep --sign - "$app"

install -m644 man/elager-cli.1 "$work/$name/elager-cli.1"
install -m644 LICENSE "$work/$name/LICENSE.txt"

mkdir -p "$out"
out="$(cd "$out" && pwd)"
tar -C "$work" -czf "$out/$name.tar.gz" "$name"
(cd "$work" && ditto -c -k --keepParent "$name" "$out/$name.zip")
echo "$out/$name.tar.gz"
echo "$out/$name.zip"
