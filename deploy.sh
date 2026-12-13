#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ElageR contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# Build ElageR (frontend + release binary), package it into dist/
# (tar.gz and .deb) and install it to /usr/bin/elager.
# Same behaviour as deploy.fish.

set -euo pipefail

usage() {
    cat <<'EOF'
Aufruf: ./deploy.sh [OPTION] [-- ELAGER-ARGUMENTE]

Baut die Oberfläche (frontend/dist) und das Programm (cargo build --release),
legt Pakete in dist/ ab und installiert nach /usr/bin/elager (fragt nach dem
sudo-Passwort).

  --no-install    nur bauen und Pakete erzeugen, nicht installieren
  --install-only  nicht bauen, vorhandenes target/release/elager installieren
                  (mit --deb: vorhandenes Paket aus dist/)
  --deb           über das Debian-Paket installieren (sudo dpkg -i) statt
                  sudo install
  --run           danach /usr/bin/elager im Hintergrund starten, mit den
                  Argumenten nach -- (z. B. -- --ini /opt/EleLa/EleLa.ini)
  --rerun         laufende ElageR-Server aus /usr/bin/elager beenden und mit
                  denselben Argumenten, demselben Arbeitsordner und denselben
                  ELAGER_*-Variablen neu starten (MCP-Instanzen bleiben
                  unberührt); läuft keiner, wie --run. Argumente nach --
                  ersetzen die bisherigen (nur bei höchstens einem Server)
  -h, --help      diese Hilfe

Pakete:
  dist/elager-<version>-linux-x86_64.tar.gz   Programm, README, LICENSE, Changelog, man/, linux/
  dist/elager_<version>_amd64.deb             /usr/bin/elager, Handbuch, Starter, systemd-Dienste, nginx-Site (nur mit dpkg-deb)
  dist/SHA256SUMS
EOF
}

die() { echo "Fehler: $*" >&2; exit 1; }
step() { printf '\n==> %s\n' "$*"; }

build=1
install=1
use_deb=0
run=0
rerun=0
run_args=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        --no-install) install=0 ;;
        --install-only) build=0 ;;
        --deb) use_deb=1 ;;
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
if [[ $run -eq 1 && $rerun -eq 1 ]]; then
    die "--run und --rerun schließen sich aus"
fi
if [[ ($run -eq 1 || $rerun -eq 1) && $EUID -eq 0 ]]; then
    die "--run/--rerun nicht als root: ElageR soll als normaler Benutzer laufen"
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
if [[ $build -eq 1 && $EUID -eq 0 ]]; then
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
dist=dist
tarname="elager-$filever-linux-x86_64"
debfile="$dist/elager_${filever}_amd64.deb"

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

work=$(mktemp -d "${TMPDIR:-/tmp}/elager-deploy.XXXXXX")
trap 'rm -rf "$work"' EXIT
umask 022

# Desktop launcher, icon and systemd user service below root $1 (empty = /); $2 = optional "sudo".
install_desktop() {
    local root=$1 sudo=${2:-}
    $sudo install -Dm644 packaging/linux/elager.desktop "$root/usr/share/applications/elager.desktop"
    # handler of elager:// links (elager open-url, "In KiCad öffnen" from a server)
    $sudo install -Dm644 packaging/linux/elager-url.desktop "$root/usr/share/applications/elager-url.desktop"
    $sudo install -Dm644 packaging/linux/elager.svg "$root/usr/share/icons/hicolor/scalable/apps/elager.svg"
    $sudo install -Dm644 packaging/linux/elager.service "$root/usr/lib/systemd/user/elager.service"
}

# Server pieces below root $1 (Debian package only): system service, its system
# user, nginx site (a conffile, not enabled) and the example elager.ini.
install_server() {
    local root=$1
    install -Dm644 packaging/linux/elager-server.service "$root/usr/lib/systemd/system/elager-server.service"
    install -Dm644 packaging/linux/elager.sysusers "$root/usr/lib/sysusers.d/elager.conf"
    install -Dm644 packaging/linux/nginx-elager.conf "$root/etc/nginx/sites-available/elager.conf"
    install -Dm644 packaging/linux/elager-server.ini "$root/usr/share/doc/elager/examples/elager-server.ini"
    install -Dm644 packaging/linux/sudoers-elager "$root/usr/share/doc/elager/examples/sudoers-elager"
    install -Dm755 packaging/linux/elager-install-deb "$root/usr/sbin/elager-install-deb"
}

# Write the gzipped man pages that exist below $1; prints their relative paths.
gzip_man() {
    local entry src dst
    for entry in "${man_pages[@]}"; do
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
    step "Oberfläche bauen (frontend/dist)"
    command -v npm >/dev/null || die "npm nicht gefunden"
    (
        cd frontend
        if [[ -f package-lock.json ]]; then npm ci; else npm install; fi
        npm run build
    )

    step "Programm bauen (cargo build --release)"
    command -v cargo >/dev/null || die "cargo nicht gefunden"
    cargo build --release
    [[ -x $bin ]] || die "$bin wurde nicht erzeugt"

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
    # Desktop launcher, icon and systemd user service.
    install -d -m755 "$work/$tarname/linux"
    install -m644 packaging/linux/elager.desktop packaging/linux/elager-url.desktop packaging/linux/elager.svg packaging/linux/elager.service "$work/$tarname/linux/"
    # server: system service, system user, nginx site, example elager.ini
    install -m644 packaging/linux/elager-server.service packaging/linux/elager.sysusers packaging/linux/nginx-elager.conf packaging/linux/elager-server.ini packaging/linux/sudoers-elager "$work/$tarname/linux/"
    install -m755 packaging/linux/elager-install-deb "$work/$tarname/linux/"
    tar -C "$work" --owner=0 --group=0 --numeric-owner -czf "$dist/$tarname.tar.gz" "$tarname"
    echo "  $dist/$tarname.tar.gz"

    # .deb: built with plain dpkg-deb, no further tools.
    if command -v dpkg-deb >/dev/null; then
        pkg="$work/deb"
        install -d -m755 "$pkg/DEBIAN" "$pkg/usr/bin" "$pkg/usr/share/doc/elager"
        install -m755 "$bin" "$pkg/usr/bin/elager"
        {
            echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
            echo "Upstream-Name: ElageR"
            echo "Source: https://github.com/Beerlesklopfer/ElageR"
            echo
            echo "Files: *"
            echo "Copyright: 2026 ElageR contributors"
            echo "License: AGPL-3.0-only"
            # Debian has no AGPL text in /usr/share/common-licenses: include it.
            sed -e 's/^[[:space:]]*$/./' -e 's/^/ /' LICENSE
        } >"$pkg/usr/share/doc/elager/copyright"
        chmod 644 "$pkg/usr/share/doc/elager/copyright"
        install -d -m755 "$pkg/usr/share/man"
        gzip_man "$pkg/usr/share/man" >/dev/null
        rmdir "$pkg/usr/share/man" 2>/dev/null || true
        install_desktop "$pkg"
        install_server "$pkg"

        # Minimum glibc version the binary needs (highest GLIBC_x.y symbol).
        glibc=$(grep -aoE 'GLIBC_[0-9]+(\.[0-9]+)+' "$bin" | sed 's/GLIBC_//' | sort -uV | tail -n1 || true)
        depends="libc6${glibc:+ (>= $glibc)}"
        size=$(du -sk "$pkg/usr" | cut -f1)
        cat >"$pkg/DEBIAN/control" <<EOF
Package: elager
Version: $version
Architecture: amd64
Maintainer: ElageR contributors
Installed-Size: $size
Depends: $depends
Section: misc
Priority: optional
Homepage: https://github.com/Beerlesklopfer/ElageR
Description: Elektronik-Lagerverwaltung, drop-in kompatibel zu EleLa
 ElageR arbeitet direkt auf einer bestehenden EleLa-Datenbank (SQLite,
 PostgreSQL, MySQL/MariaDB) und bietet eine Web-Oberfläche sowie eine
 KI-Schnittstelle (MCP).
EOF
        chmod 644 "$pkg/DEBIAN/control"
        # the nginx site is the admin's to edit: dpkg keeps their changes on upgrades
        echo /etc/nginx/sites-available/elager.conf >"$pkg/DEBIAN/conffiles"
        chmod 644 "$pkg/DEBIAN/conffiles"
        # maintainer scripts: enable/disable the user service for all users
        install -m755 packaging/debian/postinst packaging/debian/prerm "$pkg/DEBIAN/"
        dpkg-deb --build --root-owner-group "$pkg" "$debfile" >/dev/null
        echo "  $debfile"
        # signature for elager-install-deb on the server (gpg key from ELAGER_SIGN_KEY)
        rm -f "$debfile.asc"
        if [[ -n ${ELAGER_SIGN_KEY:-} ]]; then
            gpg --batch --yes --armor --local-user "$ELAGER_SIGN_KEY" --detach-sign -o "$debfile.asc" "$debfile" \
                || die "Paket kann nicht signiert werden (ELAGER_SIGN_KEY=$ELAGER_SIGN_KEY)"
            echo "  $debfile.asc"
        fi
    else
        echo "Hinweis: dpkg-deb nicht gefunden – das Debian-Paket wird übersprungen."
        rm -f "$debfile"
    fi

    (
        cd "$dist"
        files=("$tarname.tar.gz")
        [[ -f ${debfile##*/} ]] && files+=("${debfile##*/}")
        sha256sum "${files[@]}" >SHA256SUMS
    )
    ls -lh "$dist"
fi

if [[ $install -eq 1 ]]; then
    if [[ $use_deb -eq 1 ]]; then
        command -v dpkg >/dev/null || die "dpkg nicht gefunden – ohne --deb installieren"
        [[ -f $debfile ]] || die "$debfile fehlt – erst ohne --install-only bauen"
        step "Installieren: sudo dpkg -i $debfile"
        sudo dpkg -i "$debfile"
    else
        [[ -x $bin ]] || die "$bin fehlt – erst ohne --install-only bauen"
        step "Installieren: sudo install -m755 $bin /usr/bin/elager"
        sudo install -m755 "$bin" /usr/bin/elager

        mapfile -t pages < <(gzip_man "$work/man")
        if [[ ${#pages[@]} -gt 0 ]]; then
            step "Handbuchseiten installieren (/usr/share/man)"
            for page in "${pages[@]}"; do
                sudo install -Dm644 "$work/man/$page" "/usr/share/man/$page"
            done
            if command -v mandb >/dev/null; then sudo mandb -q || true; fi
        fi

        step "Starter und Dienst installieren (/usr/share/applications, /usr/lib/systemd/user)"
        install_desktop "" sudo
        if command -v update-desktop-database >/dev/null; then sudo update-desktop-database -q /usr/share/applications || true; fi
        if command -v gtk-update-icon-cache >/dev/null; then sudo gtk-update-icon-cache -q -t /usr/share/icons/hicolor || true; fi
    fi

    step "Installiert"
    /usr/bin/elager --version
    pidfile="${XDG_STATE_HOME:-$HOME/.local/state}/elager/elager.pid"
    [[ $run -eq 1 || $rerun -eq 1 ]] || cat <<EOF

Hinweis: Eine bereits laufende ElageR-Instanz im Hintergrund arbeitet noch mit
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

# PIDs of this user's ElageR servers running /usr/bin/elager (also an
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
        die "${#pids[@]} ElageR-Server laufen (PID ${pids[*]}) – Argumente nach -- sind nur bei einem eindeutig"
    fi
    if [[ ${#pids[@]} -eq 0 && $svc -eq 0 ]]; then
        [[ $rerun -eq 1 ]] && echo "Kein laufender ElageR-Server aus /usr/bin/elager gefunden – starte neu."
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
