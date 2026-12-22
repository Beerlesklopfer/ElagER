#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ElagER contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# Build ElagER (frontend + release binaries), package it into dist/
# (tar.gz and .deb, each for the server `elager` and the workstation client
# `elager-cli`) and install both to /usr/bin.
# Same behaviour as deploy.fish.

set -euo pipefail

usage() {
    cat <<'EOF'
Aufruf: ./deploy.sh [OPTION] [-- ELAGER-ARGUMENTE]

Baut die Oberfläche (frontend/dist) und die Programme elager und elager-cli
(cargo build --release), legt Pakete in dist/ ab und installiert nach
/usr/bin/elager und /usr/bin/elager-cli (fragt nach dem sudo-Passwort).

  --no-install    nur bauen und Pakete erzeugen, nicht installieren
  --install-only  nicht bauen, vorhandenes target/release/elager installieren
                  (mit --deb: vorhandenes Paket aus dist/)
  --deb           über das Debian-Paket elager-cli installieren (sudo dpkg -i;
                  der Arbeitsplatz) statt sudo install
  --server        mit --deb: auch das Server-Paket elager installieren
  --run           danach /usr/bin/elager im Hintergrund starten, mit den
                  Argumenten nach -- (z. B. -- --ini /opt/EleLa/EleLa.ini)
  --rerun         laufende ElagER-Server aus /usr/bin/elager beenden und mit
                  denselben Argumenten, demselben Arbeitsordner und denselben
                  ELAGER_*-Variablen neu starten (MCP-Instanzen bleiben
                  unberührt); läuft keiner, wie --run. Argumente nach --
                  ersetzen die bisherigen (nur bei höchstens einem Server)
  -h, --help      diese Hilfe

Pakete:
  dist/elager-<version>-linux-x86_64.tar.gz       Server: Programm, README, LICENSE, Changelog, man/, linux/
  dist/elager-cli-<version>-linux-x86_64.tar.gz   Arbeitsplatz: elager-cli, Handbuch, Benutzer-Dienst, Link-Helfer
  dist/elager_<version>_amd64.deb                 Server: /usr/bin/elager, systemd-Dienst, nginx-Site (nur mit dpkg-deb)
  dist/elager-cli_<version>_amd64.deb             Arbeitsplatz: /usr/bin/elager-cli, Benutzer-Dienst, Link-Helfer
  dist/SHA256SUMS

Windows und macOS (elager-cli, nicht von diesem Skript gebaut):
  Windows: auf dem Windows-Rechner cargo build --release --bin elager-cli --bin elager-cli-launch, dann
           iscc /DAppVersion=<Version aus Cargo.toml> /DExe=<Pfad>\target\release\elager-cli.exe
                /DOutDir=<Pfad>\dist packaging\windows\elager-cli.iss
           -> elager-cli-<version>-windows-x86_64-setup.exe
  macOS:   auf dem Mac cargo build --release --bin elager-cli, dann
           packaging/macos/build-app.sh -> dist/elager-cli-<version>-macos-<arch>.tar.gz/.zip
EOF
}

die() { echo "Fehler: $*" >&2; exit 1; }
step() { printf '\n==> %s\n' "$*"; }

build=1
install=1
use_deb=0
deb_server=0
run=0
rerun=0
run_args=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        --no-install) install=0 ;;
        --install-only) build=0 ;;
        --deb) use_deb=1 ;;
        --server) deb_server=1 ;;
        --run) run=1 ;;
        --rerun) rerun=1 ;;
        --) shift; run_args=("$@"); break ;;
        -h|--help) usage; exit 0 ;;
        *) usage >&2; die "unbekannte Option: $1" ;;
    esac
    shift
done
if [[ ${#run_args[@]} -gt 0 && $run -eq 0 && $rerun -eq 0 ]]; then
    die "Argumente nach -- gibt es nur mit --run oder --rerun"
fi
if [[ $deb_server -eq 1 && $use_deb -eq 0 ]]; then
    die "--server gibt es nur mit --deb"
fi
if [[ $run -eq 1 && $rerun -eq 1 ]]; then
    die "--run und --rerun schließen sich aus"
fi
if [[ ($run -eq 1 || $rerun -eq 1) && $EUID -eq 0 ]]; then
    die "--run/--rerun nicht als root: ElagER soll als normaler Benutzer laufen"
fi
start_dir=$PWD
if [[ $build -eq 0 && $install -eq 0 ]]; then
    die "--no-install und --install-only schließen sich aus"
fi
if [[ $install -eq 0 && ($run -eq 1 || $rerun -eq 1) ]]; then
    die "--no-install mit --run/--rerun würde das alte /usr/bin/elager starten"
fi
# Building as root (sudo ./deploy.sh) uses root's Rust toolchain and leaves
# root-owned files in frontend/ and target/; sudo is only needed for installing.
# ELAGER_BUILD_AS_ROOT=1: building in a throwaway container as root (the
# release workflow builds the Linux packages in debian:12, see
# .github/workflows/linux-packages.yml).
if [[ $build -eq 1 && $EUID -eq 0 && ${ELAGER_BUILD_AS_ROOT:-} != 1 ]]; then
    die "nicht mit sudo bzw. als root starten: gebaut wird als normaler Benutzer, sudo fragt das Skript nur zum Installieren selbst ab (nur --install-only darf als root laufen)"
fi

# Always work from the repository root (directory of this script).
root=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
cd "$root"

# Version from the [package] section of Cargo.toml.
version=$(awk -F'"' '/^\[/{p=($0=="[package]")} p && /^version *=/{print $2; exit}' Cargo.toml)
[[ -n $version ]] || die "Version in Cargo.toml nicht gefunden"
# builds between two releases (release.yml on main): "+git<N>.<hash>", also
# compiled into the program by build.rs
version+=${ELAGER_VERSION_SUFFIX:-}
# file names without "+" (GitHub turns it into "." in release assets)
filever=${version//+/.}

bin=target/release/elager
clibin=target/release/elager-cli
dist=dist
tarname="elager-$filever-linux-x86_64"
clitarname="elager-cli-$filever-linux-x86_64"
debfile="$dist/elager_${filever}_amd64.deb"
clidebfile="$dist/elager-cli_${filever}_amd64.deb"

# Man pages: source in man/ -> path below /usr/share/man (gzipped).
man_pages=(
    "man/elager.1:man1/elager.1.gz"
    "man/elager.ini.5:man5/elager.ini.5.gz"
    "man/de/elager.1:de/man1/elager.1.gz"
    "man/de/elager.ini.5:de/man5/elager.ini.5.gz"
    "man/fr/elager.1:fr/man1/elager.1.gz"
    "man/fr/elager.ini.5:fr/man5/elager.ini.5.gz"
    "man/es/elager.1:es/man1/elager.1.gz"
    "man/es/elager.ini.5:es/man5/elager.ini.5.gz"
    "man/pt/elager.1:pt/man1/elager.1.gz"
    "man/pt/elager.ini.5:pt/man5/elager.ini.5.gz"
)
# the workstation client's man pages (package elager-cli)
cli_man_pages=(
    "man/elager-cli.1:man1/elager-cli.1.gz"
    "man/de/elager-cli.1:de/man1/elager-cli.1.gz"
    "man/fr/elager-cli.1:fr/man1/elager-cli.1.gz"
    "man/es/elager-cli.1:es/man1/elager-cli.1.gz"
    "man/pt/elager-cli.1:pt/man1/elager-cli.1.gz"
)

work=$(mktemp -d "${TMPDIR:-/tmp}/elager-deploy.XXXXXX")
trap 'rm -rf "$work"' EXIT
umask 022

# Workstation pieces (package elager-cli) below root $1 (empty = /); $2 = optional "sudo":
# handler of elager:// links, icon, systemd user unit of the daemon. Own file
# names (elager-cli-url.desktop, elager-cli.svg): the former single package
# elager shipped elager-url.desktop and elager.svg, so the two packages share
# no file and install in any order, without Breaks/Replaces. The local
# GUI launcher elager.desktop and the user service elager.service are no longer
# packaged (ElagER runs as a server; the files stay in packaging/linux/).
install_desktop() {
    local root=$1 sudo=${2:-}
    $sudo install -Dm644 packaging/linux/elager-cli-url.desktop "$root/usr/share/applications/elager-cli-url.desktop"
    $sudo install -Dm644 packaging/linux/elager-cli.svg "$root/usr/share/icons/hicolor/scalable/apps/elager-cli.svg"
    $sudo install -Dm644 packaging/linux/elager-cli.service "$root/usr/lib/systemd/user/elager-cli.service"
}

# Server pieces below root $1 (Debian package only): system service, its system
# user, the nginx site template (/usr/share/elager/nginx, not a conffile: postinst
# copies it to /etc/nginx/sites-available on a fresh install only, never
# enabled), the example elager.ini and the charts of accounts (data/kontenrahmen, as /usr/share/elager/kontenrahmen).
install_server() {
    local root=$1
    install -Dm644 packaging/linux/elager-server.service "$root/usr/lib/systemd/system/elager-server.service"
    install -Dm644 packaging/linux/elager.sysusers "$root/usr/lib/sysusers.d/elager.conf"
    install -Dm644 packaging/linux/nginx-elager.conf "$root/usr/share/elager/nginx/elager.conf"
    install -Dm644 packaging/linux/elager-server.ini "$root/usr/share/doc/elager/examples/elager-server.ini"
    install -Dm644 packaging/linux/sudoers-elager "$root/usr/share/doc/elager/examples/sudoers-elager"
    install -Dm755 packaging/linux/elager-install-deb "$root/usr/sbin/elager-install-deb"
    # charts of accounts (also built into the binary): for admins to read and adapt
    local f
    for f in data/kontenrahmen/*.csv; do
        install -Dm644 "$f" "$root/usr/share/elager/kontenrahmen/$(basename "$f")"
    done
}

# Write the gzipped man pages that exist below $1; prints their relative paths.
# $2: "cli" for the pages of elager-cli, else those of elager.
gzip_man() {
    local entry src dst list=("${man_pages[@]}")
    [[ ${2:-} == cli ]] && list=("${cli_man_pages[@]}")
    for entry in "${list[@]}"; do
        src=${entry%%:*}
        dst=${entry#*:}
        if [[ -f $src ]]; then
            install -d -m755 "$1/${dst%/*}"
            gzip -9n -c "$src" >"$1/$dst"
            chmod 644 "$1/$dst"
            echo "$dst"
        else
            echo "Hinweis: $src fehlt – Handbuchseite übersprungen." >&2
        fi
    done
}

if [[ $build -eq 1 ]]; then
    # the camera window reads codes in the browser: crates/scanread-wasm, built by
    # npm run build; needs the Rust target and wasm-bindgen-cli in the crate's version
    # (both per user: rustup, ~/.cargo/bin). ELAGER_SKIP_WASM=1: without, the server reads.
    if [[ ${ELAGER_SKIP_WASM:-} != 1 ]]; then
        step "Werkzeuge für den Code-Leser (WebAssembly)"
        command -v cargo >/dev/null || die "cargo nicht gefunden"
        skip_hint="(ohne Code-Leser im Browser bauen: ELAGER_SKIP_WASM=1 ./deploy.sh …)"
        if command -v rustup >/dev/null && ! rustup target list --installed | grep -qx wasm32-unknown-unknown; then
            echo "rustup target add wasm32-unknown-unknown"
            rustup target add wasm32-unknown-unknown || die "Rust-Ziel wasm32-unknown-unknown nicht installierbar $skip_hint"
        fi
        wbv=$(sed -n 's/^wasm-bindgen = "=\(.*\)"$/\1/p' crates/scanread-wasm/Cargo.toml)
        [[ -n $wbv ]] || die "Version von wasm-bindgen in crates/scanread-wasm/Cargo.toml nicht gefunden"
        if [[ $("${WASM_BINDGEN:-wasm-bindgen}" --version 2>/dev/null) != "wasm-bindgen $wbv" ]]; then
            echo "cargo install --locked -j 8 wasm-bindgen-cli --version $wbv"
            cargo install --locked -j 8 wasm-bindgen-cli --version "$wbv" \
                || die "wasm-bindgen-cli $wbv nicht installierbar $skip_hint"
        fi
    fi

    step "Oberfläche bauen (frontend/dist)"
    command -v npm >/dev/null || die "npm nicht gefunden"
    (
        cd frontend
        if [[ -f package-lock.json ]]; then npm ci; else npm install; fi
        npm run build
    )

    step "Programme bauen (cargo build --release: elager, elager-cli)"
    command -v cargo >/dev/null || die "cargo nicht gefunden"
    cargo build --release --bins
    [[ -x $bin ]] || die "$bin wurde nicht erzeugt"
    [[ -x $clibin ]] || die "$clibin wurde nicht erzeugt"

    step "Pakete erzeugen ($dist/)"
    mkdir -p "$dist"

    # tar.gz: binary + documentation in a versioned top-level directory.
    mkdir "$work/$tarname"
    install -m755 "$bin" "$work/$tarname/elager"
    install -m644 README.md LICENSE Changelog.md "$work/$tarname/"
    if [[ -d man ]]; then
        cp -r man "$work/$tarname/man"
    else
        echo "Hinweis: Ordner man/ fehlt – keine Handbuchseiten im tar.gz."
    fi
    # server: system service, system user, nginx site, example elager.ini
    install -d -m755 "$work/$tarname/linux"
    install -m644 packaging/linux/elager-server.service packaging/linux/elager.sysusers packaging/linux/nginx-elager.conf packaging/linux/elager-server.ini packaging/linux/sudoers-elager "$work/$tarname/linux/"
    install -m755 packaging/linux/elager-install-deb "$work/$tarname/linux/"
    tar -C "$work" --owner=0 --group=0 --numeric-owner -czf "$dist/$tarname.tar.gz" "$tarname"
    echo "  $dist/$tarname.tar.gz"

    # tar.gz of the workstation client
    mkdir -p "$work/$clitarname/linux"
    install -m755 "$clibin" "$work/$clitarname/elager-cli"
    install -m644 README.md LICENSE Changelog.md "$work/$clitarname/"
    install -m644 packaging/linux/elager-cli-url.desktop packaging/linux/elager-cli.svg packaging/linux/elager-cli.service "$work/$clitarname/linux/"
    for entry in "${cli_man_pages[@]}"; do
        src=${entry%%:*}
        if [[ -f $src ]]; then install -Dm644 "$src" "$work/$clitarname/$src"; fi
    done
    tar -C "$work" --owner=0 --group=0 --numeric-owner -czf "$dist/$clitarname.tar.gz" "$clitarname"
    echo "  $dist/$clitarname.tar.gz"

    # .deb: built with plain dpkg-deb, no further tools.
    if command -v dpkg-deb >/dev/null; then
        pkg="$work/deb"
        install -d -m755 "$pkg/DEBIAN" "$pkg/usr/bin" "$pkg/usr/share/doc/elager"
        install -m755 "$bin" "$pkg/usr/bin/elager"
        {
            echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
            echo "Upstream-Name: ElagER"
            echo "Source: https://github.com/Beerlesklopfer/ElageR"
            echo
            echo "Files: *"
            echo "Copyright: 2026 ElagER contributors"
            echo "License: AGPL-3.0-only"
            # Debian has no AGPL text in /usr/share/common-licenses: include it.
            sed -e 's/^[[:space:]]*$/./' -e 's/^/ /' LICENSE
        } >"$pkg/usr/share/doc/elager/copyright"
        chmod 644 "$pkg/usr/share/doc/elager/copyright"
        install -d -m755 "$pkg/usr/share/man"
        gzip_man "$pkg/usr/share/man" >/dev/null
        rmdir "$pkg/usr/share/man" 2>/dev/null || true
        install_server "$pkg"

        # Minimum glibc version the binary needs (highest GLIBC_x.y symbol).
        glibc=$(grep -aoE 'GLIBC_[0-9]+(\.[0-9]+)+' "$bin" | sed 's/GLIBC_//' | sort -uV | tail -n1 || true)
        # Liberation Sans: the only font of the invoice PDFs (loaded from the package folder)
        depends="libc6${glibc:+ (>= $glibc)}, fonts-liberation (>= 1:2.1) | fonts-liberation2"
        # poppler-utils (Recommends): pdftoppm renders scanned PDFs for reading them by AI ([KI] Belege)
        size=$(du -sk "$pkg/usr" | cut -f1)
        cat >"$pkg/DEBIAN/control" <<EOF
Package: elager
Version: $version
Architecture: amd64
Maintainer: ElagER contributors
Installed-Size: $size
Depends: $depends
Recommends: poppler-utils
Section: misc
Priority: optional
Homepage: https://github.com/Beerlesklopfer/ElageR
Description: Werkstatt- und Verkaufsverwaltung für Elektrotechnik, drop-in kompatibel zu EleLa (Server)
 ElagER arbeitet direkt auf einer bestehenden EleLa-Datenbank (SQLite,
 PostgreSQL, MySQL/MariaDB) und bietet eine Web-Oberfläche sowie eine
 KI-Schnittstelle (MCP). Dieses Paket ist der Server (systemd-Dienst
 elager-server, nginx-Site); Arbeitsplätze installieren elager-cli.
EOF
        chmod 644 "$pkg/DEBIAN/control"
        # no conffiles: the nginx site in /etc belongs to the admin. Earlier
        # packages shipped it as a conffile; dpkg keeps such a file in place
        # (as an obsolete conffile) when a newer version no longer ships it.
        # maintainer scripts: system user, /etc/elager, the server service
        install -m755 packaging/debian/postinst packaging/debian/prerm packaging/debian/postrm "$pkg/DEBIAN/"
        dpkg-deb --build --root-owner-group "$pkg" "$debfile" >/dev/null
        echo "  $debfile"
        # signature for elager-install-deb on the server (gpg key from ELAGER_SIGN_KEY)
        rm -f "$debfile.asc"
        if [[ -n ${ELAGER_SIGN_KEY:-} ]]; then
            gpg --batch --yes --armor --local-user "$ELAGER_SIGN_KEY" --detach-sign -o "$debfile.asc" "$debfile" \
                || die "Paket kann nicht signiert werden (ELAGER_SIGN_KEY=$ELAGER_SIGN_KEY)"
            echo "  $debfile.asc"
        fi

        # .deb of the workstation client: no database, no server pieces
        cpkg="$work/deb-cli"
        install -d -m755 "$cpkg/DEBIAN" "$cpkg/usr/bin" "$cpkg/usr/share/doc/elager-cli" "$cpkg/usr/share/man"
        install -m755 "$clibin" "$cpkg/usr/bin/elager-cli"
        install -m644 "$pkg/usr/share/doc/elager/copyright" "$cpkg/usr/share/doc/elager-cli/copyright"
        gzip_man "$cpkg/usr/share/man" cli >/dev/null
        install_desktop "$cpkg"
        cglibc=$(grep -aoE 'GLIBC_[0-9]+(\.[0-9]+)+' "$clibin" | sed 's/GLIBC_//' | sort -uV | tail -n1 || true)
        csize=$(du -sk "$cpkg/usr" | cut -f1)
        cat >"$cpkg/DEBIAN/control" <<CONTROL
Package: elager-cli
Version: $version
Architecture: amd64
Maintainer: ElagER contributors
Installed-Size: $csize
Depends: libc6${cglibc:+ (>= $cglibc)}
Recommends: git, libsecret-tools, gvfs-fuse, gvfs-backends, libnotify-bin
Section: misc
Priority: optional
Homepage: https://github.com/Beerlesklopfer/ElageR
Description: ElagER-Arbeitsplatz: Anmeldung, Link-Helfer, Serververwaltung
 elager-cli meldet den Arbeitsplatz befristet an einem ElagER-Server an
 (wie kinit), öffnet elager://-Links aus dem Browser in KiCad und verwaltet
 den Server (Status, Konfiguration neu laden, Sperren aufheben). Ein
 Benutzer-Dienst hält die Anmeldung aktuell. Ohne Datenbank.
CONTROL
        chmod 644 "$cpkg/DEBIAN/control"
        install -m755 packaging/debian-cli/postinst packaging/debian-cli/prerm "$cpkg/DEBIAN/"
        dpkg-deb --build --root-owner-group "$cpkg" "$clidebfile" >/dev/null
        echo "  $clidebfile"
    else
        echo "Hinweis: dpkg-deb nicht gefunden – die Debian-Pakete werden übersprungen."
        rm -f "$debfile" "$clidebfile"
    fi

    (
        cd "$dist"
        files=("$tarname.tar.gz" "$clitarname.tar.gz")
        [[ -f ${debfile##*/} ]] && files+=("${debfile##*/}")
        [[ -f ${clidebfile##*/} ]] && files+=("${clidebfile##*/}")
        sha256sum "${files[@]}" >SHA256SUMS
    )
    ls -lh "$dist"
fi

if [[ $install -eq 1 ]]; then
    if [[ $use_deb -eq 1 ]]; then
        command -v dpkg >/dev/null || die "dpkg nicht gefunden – ohne --deb installieren"
        # server first: dpkg configures in this order
        debs=()
        [[ $deb_server -eq 1 ]] && debs+=("$debfile")
        debs+=("$clidebfile")
        for d in "${debs[@]}"; do
            [[ -f $d ]] || die "$d fehlt – erst ohne --install-only bauen"
        done
        step "Installieren: sudo dpkg -i ${debs[*]}"
        sudo dpkg -i "${debs[@]}"
        # the former single package elager (local GUI, own link helper) stays
        # until it is upgraded to the server package or removed
        if [[ $deb_server -eq 0 ]] && dpkg-query -L elager 2>/dev/null | grep -qx /usr/share/applications/elager-url.desktop; then
            echo "Hinweis: Das alte Paket elager (lokale Oberfläche, eigener Link-Helfer) ist noch installiert."
            echo "  Entfernen: sudo dpkg -r elager   ·   oder zum Server-Paket machen: $0 --deb --server --install-only"
        fi
    else
        [[ -x $bin ]] || die "$bin fehlt – erst ohne --install-only bauen"
        [[ -x $clibin ]] || die "$clibin fehlt – erst ohne --install-only bauen"
        step "Installieren: sudo install -m755 $bin /usr/bin/elager, $clibin /usr/bin/elager-cli"
        sudo install -m755 "$bin" /usr/bin/elager
        sudo install -m755 "$clibin" /usr/bin/elager-cli

        mapfile -t pages < <(gzip_man "$work/man"; gzip_man "$work/man" cli)
        if [[ ${#pages[@]} -gt 0 ]]; then
            step "Handbuchseiten installieren (/usr/share/man)"
            for page in "${pages[@]}"; do
                sudo install -Dm644 "$work/man/$page" "/usr/share/man/$page"
            done
            if command -v mandb >/dev/null; then sudo mandb -q || true; fi
        fi

        step "Link-Helfer und Benutzer-Dienst elager-cli installieren (/usr/share/applications, /usr/lib/systemd/user; nicht eingeschaltet)"
        install_desktop "" sudo
        if command -v update-desktop-database >/dev/null; then sudo update-desktop-database -q /usr/share/applications || true; fi
        if command -v gtk-update-icon-cache >/dev/null; then sudo gtk-update-icon-cache -q -t /usr/share/icons/hicolor || true; fi
    fi

    step "Installiert"
    /usr/bin/elager --version
    if [[ -x /usr/bin/elager-cli ]]; then /usr/bin/elager-cli --version; fi
    pidfile="${XDG_STATE_HOME:-$HOME/.local/state}/elager/elager.pid"
    [[ $run -eq 1 || $rerun -eq 1 ]] || cat <<EOF

Hinweis: Eine bereits laufende ElagER-Instanz im Hintergrund arbeitet noch mit
dem alten Programm und muss neu gestartet werden. Finden:
  ss -ltnp | grep elager
  cat $pidfile
Neu starten: kill <PID>, danach elager (bzw. elager --ini … serve) erneut aufrufen.

Der in Claude Code eingetragene MCP-Server verwendet /usr/bin/elager; er nutzt
die neue Fassung ab der nächsten Claude-Code-Sitzung (bzw. nach /mcp → reconnect).
EOF
fi

# --- start / restart the installed server -----------------------------------

# Arguments for display: the value after --token is never shown.
shown() {
    local out=() hide=0 a
    for a in "$@"; do
        if [[ $hide -eq 1 ]]; then out+=("***"); hide=0; continue; fi
        case "$a" in
            --token) out+=("$a"); hide=1 ;;
            --token=*) out+=("--token=***") ;;
            *) out+=("$a") ;;
        esac
    done
    printf '%q ' "${out[@]}"
}

# PIDs of this user's ElagER servers running /usr/bin/elager (also an
# overwritten, "deleted" one) that listen on a port; MCP-over-stdio instances
# of Claude Code never listen and are left alone.
servers() {
    local pid exe listening
    listening=$(ss -Hltnp 2>/dev/null || true)
    for pid in $(pgrep -u "$(id -u)" -x elager || true); do
        exe=$(readlink "/proc/$pid/exe" 2>/dev/null || true)
        [[ $exe == /usr/bin/elager || $exe == "/usr/bin/elager (deleted)" ]] || continue
        grep -q "pid=$pid," <<<"$listening" || continue
        # the systemd user service is restarted through systemctl, not by PID
        grep -q '/elager\.service$' "/proc/$pid/cgroup" 2>/dev/null && continue
        echo "$pid"
    done
}

start_server() { # dir, env assignments (array name), args...
    local dir=$1 envname=$2
    shift 2
    local -n _envs=$envname
    step "Starten: elager $(shown "$@")"
    (cd "$dir" && env "${_envs[@]}" /usr/bin/elager "$@") || die "Start fehlgeschlagen"
}

if [[ $run -eq 1 || $rerun -eq 1 ]]; then
    [[ -x /usr/bin/elager ]] || die "/usr/bin/elager ist nicht installiert"
    svc=0
    if [[ $rerun -eq 1 ]] && systemctl --user -q is-active elager.service 2>/dev/null; then
        step "Neustart des Dienstes: systemctl --user restart elager"
        systemctl --user daemon-reload || die "systemctl --user daemon-reload fehlgeschlagen"
        systemctl --user restart elager.service || die "systemctl --user restart elager fehlgeschlagen"
        svc=1
        if [[ ${#run_args[@]} -gt 0 ]]; then
            echo "Hinweis: Argumente nach -- gelten nicht für den Dienst – dessen Optionen in der Unit bzw. ElageR.ini ändern." >&2
        fi
    fi
    mapfile -t pids < <(if [[ $rerun -eq 1 ]]; then servers; fi)
    if [[ ${#run_args[@]} -gt 0 && ${#pids[@]} -gt 1 ]]; then
        die "${#pids[@]} ElagER-Server laufen (PID ${pids[*]}) – Argumente nach -- sind nur bei einem eindeutig"
    fi
    if [[ ${#pids[@]} -eq 0 && $svc -eq 0 ]]; then
        [[ $rerun -eq 1 ]] && echo "Kein laufender ElagER-Server aus /usr/bin/elager gefunden – starte neu."
        no_env=()
        start_server "$start_dir" no_env "${run_args[@]}"
    fi
    for pid in "${pids[@]}"; do
        mapfile -d '' -t cmd <"/proc/$pid/cmdline"
        dir=$(readlink "/proc/$pid/cwd")
        mapfile -d '' -t envs < <(grep -z '^ELAGER_' "/proc/$pid/environ" | grep -zv '^ELAGER_DAEMON_CHILD=' || true)
        args=()
        if [[ ${#run_args[@]} -gt 0 ]]; then
            args=("${run_args[@]}")
        else
            # the background child got --foreground appended; a server started
            # with -f in a terminal now continues in the background
            for a in "${cmd[@]:1}"; do
                [[ $a == --foreground || $a == -f ]] || args+=("$a")
            done
        fi
        step "Beenden: PID $pid (elager $(shown "${cmd[@]:1}"))"
        kill "$pid"
        for _ in $(seq 1 50); do [[ -e /proc/$pid ]] || break; sleep 0.2; done
        [[ -e /proc/$pid ]] && die "PID $pid hat sich nach 10 s nicht beendet – bitte selbst prüfen"
        start_server "$dir" envs "${args[@]}"
    done
    cat <<EOF

Der in Claude Code eingetragene MCP-Server verwendet /usr/bin/elager; er nutzt
die neue Fassung ab der nächsten Claude-Code-Sitzung (bzw. nach /mcp → reconnect).
EOF
fi
