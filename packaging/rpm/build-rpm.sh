#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ElagER contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# Build an RPM package from a Debian package that deploy.sh made (the server
# package elager or the workstation package elager-cli), so both carry exactly
# the same files. Needs dpkg-deb and rpmbuild (Debian/Ubuntu: apt install rpm).
# Used by .github/workflows/release.yml.
#
# Differences to the .deb:
#  - no /usr/sbin/elager-install-deb (installs signed .deb files only);
#    the sudoers example still mentions it
#  - licence in /usr/share/licenses/<package>/LICENSE instead of the Debian
#    copyright file
#  - the nginx site: the .deb carries only the template
#    /usr/share/elager/nginx/elager.conf (its postinst writes the site once);
#    the RPM also ships it as /etc/nginx/sites-available/elager.conf marked
#    %config(noreplace): rpm never replaces an edited file there (the new one
#    goes to .rpmnew) and asks nothing, and dropping it from the RPM would
#    move an edited site to .rpmsave. nginx on Fedora/RHEL/openSUSE reads
#    conf.d/ instead, so link or copy it there
#  - no move of an old configuration from /var/lib/elager (only earlier .deb
#    packages put it there)
#  - dependencies come from rpmbuild's automatic ELF scan (glibc symbols)
#  - rpm has no purge: the chat history /var/cache/elager/chat.sqlite stays
#    on removal like /var/lib/elager (the .deb removes it on purge only)

set -euo pipefail

die() { echo "Fehler: $*" >&2; exit 1; }

[[ $# -eq 2 ]] || die "Aufruf: $0 <elager[-cli]_VERSION_amd64.deb> <Zielordner>"
deb=$1
out=$2
command -v dpkg-deb >/dev/null || die "dpkg-deb nicht gefunden"
command -v rpmbuild >/dev/null || die "rpmbuild nicht gefunden (Debian/Ubuntu: apt install rpm)"
[[ -f $deb ]] || die "$deb fehlt – erst ./deploy.sh --no-install"

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
version=$(dpkg-deb -f "$deb" Version)
name=$(dpkg-deb -f "$deb" Package)
case "$name" in
    elager | elager-cli) ;;
    *) die "unbekanntes Paket $name" ;;
esac
[[ -n $version ]] || die "Version im Debian-Paket nicht gefunden"
# RPM versions must not contain '-': a pre-release (0.2.0-rc1) becomes
# 0.2.0~rc1, which sorts before 0.2.0. A build between releases keeps
# "+git<N>.<hash>": rpm compares it as further segments, so it sorts after
# 0.2.0 and before 0.2.1 (also with rpm older than 4.15, unlike '^').
rpmversion=${version//-/\~}
# file name without "+" (GitHub turns it into "." in release assets)
filever=${version//+/.}

work=$(mktemp -d "${TMPDIR:-/tmp}/elager-rpm.XXXXXX")
trap 'rm -rf "$work"' EXIT
umask 022

tree="$work/tree"
dpkg-deb -x "$deb" "$tree"
rm -f "$tree/usr/sbin/elager-install-deb" "$tree/usr/share/doc/$name/copyright"
if [[ -f $tree/usr/share/elager/nginx/elager.conf ]]; then
    install -Dm644 "$tree/usr/share/elager/nginx/elager.conf" "$tree/etc/nginx/sites-available/elager.conf"
fi
rmdir "$tree/usr/sbin" "$tree/usr/share/doc/$name" 2>/dev/null || true
install -Dm644 "$root/LICENSE" "$tree/usr/share/licenses/$name/LICENSE"

# file list: every file of the tree, the nginx site as an admin-owned config
files="$work/files.txt"
(
    cd "$tree"
    find . -type f -o -type l | sed 's|^\.||' | sort | while read -r f; do
        case "$f" in
            /etc/nginx/*) echo "%config(noreplace) $f" ;;
            /usr/share/licenses/*) echo "%license $f" ;;
            *) echo "$f" ;;
        esac
    done
    # directories that belong to the package alone
    [[ -d usr/share/doc/$name ]] && echo "%dir /usr/share/doc/$name"
    [[ -d usr/share/doc/$name/examples ]] && echo "%dir /usr/share/doc/$name/examples"
    [[ -d usr/share/$name/kontenrahmen ]] && echo "%dir /usr/share/$name" && echo "%dir /usr/share/$name/kontenrahmen"
    [[ -d usr/share/$name/nginx ]] && echo "%dir /usr/share/$name/nginx"
    echo "%dir /usr/share/licenses/$name"
) >"$files"

# scriptlets: the server's system user and service, or the workstation daemon
if [[ $name == elager-cli ]]; then
    summary="ElagER-Arbeitsplatz: Anmeldung, Link-Helfer, Serververwaltung"
    description="elager-cli meldet den Arbeitsplatz befristet an einem ElagER-Server an
(wie kinit), öffnet elager://-Links aus dem Browser in KiCad und verwaltet
den Server (Status, Konfiguration neu laden, Sperren aufheben). Ohne Datenbank."
    # no Obsoletes/Conflicts: the former single package elager shipped
    # elager-url.desktop and elager.svg, elager-cli ships elager-cli-url.desktop
    # and elager-cli.svg, so both install side by side in any order
    extra="Recommends:     git"
    posttrans='exit 0'
    post='# $1: 1 = first installation, 2 or more = upgrade
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true
fi
if command -v systemctl >/dev/null 2>&1; then
    systemctl daemon-reload >/dev/null 2>&1 || true
fi
if [ "$1" -eq 1 ] && command -v systemctl >/dev/null 2>&1; then
    systemctl --global enable elager-cli.service >/dev/null 2>&1 || true
    echo "elager-cli-Daemon eingeschaltet: startet bei der nächsten Anmeldung."
    echo "Anmelden: elager-cli login --server https://<ElagER-Server>"
fi
exit 0'
    preun='if [ "$1" -eq 0 ] && command -v systemctl >/dev/null 2>&1; then
    systemctl --global disable elager-cli.service >/dev/null 2>&1 || true
fi
exit 0'
else
    summary="Werkstatt- und Verkaufsverwaltung für Elektrotechnik, drop-in kompatibel zu EleLa (Server)"
    description="ElagER arbeitet direkt auf einer bestehenden EleLa-Datenbank (SQLite,
PostgreSQL, MySQL/MariaDB) und bietet eine Web-Oberfläche sowie eine
KI-Schnittstelle (MCP). Dieses Paket ist der Server; Arbeitsplätze
installieren elager-cli."
    # Liberation Sans: the only font of the invoice PDFs (Fedora/RHEL package name)
    # poppler-utils: pdftoppm renders scanned PDFs for reading them by AI ([KI] Belege)
    extra="Suggests:       elager-cli
Requires:       liberation-sans-fonts
Recommends:     poppler-utils"
    # after the old package's files are gone (in %post of an upgrade the old
    # elager.service still exists): earlier packages enabled the local user
    # service elager.service for all users; that link marks an upgrade from the
    # former single package (once): tell a workstation what to install
    posttrans='wants=/etc/systemd/user/default.target.wants/elager.service
if [ -L "$wants" ] && [ ! -e /usr/lib/systemd/user/elager.service ]; then
    if command -v systemctl >/dev/null 2>&1; then
        systemctl --global disable elager.service >/dev/null 2>&1 || true
    fi
    rm -f "$wants"
    if [ ! -x /usr/bin/elager-cli ]; then
        echo "Hinweis: Das Paket elager ist jetzt nur noch der ElagER-Server (lokale Oberfläche und Link-Helfer sind entfallen)."
        echo "Auf einem Arbeitsplatz (Link-Helfer, Anmeldung am Server) das Paket elager-cli installieren: sudo dnf install elager-cli"
    fi
fi
exit 0'
    post='# $1: 1 = first installation, 2 or more = upgrade (Debian: configure / configure <old>)
if command -v systemd-sysusers >/dev/null 2>&1; then
    systemd-sysusers elager.conf >/dev/null 2>&1 || true
fi
install -d -m 0755 -o root -g root /etc/elager
# backups of elager.ini (written by the service when saving settings in
# place): outside the document root /var/lib/elager, for the service user only.
# Own subfolder ini: /var/backups/elager may hold database dumps (db), it stays
if getent passwd elager >/dev/null 2>&1; then
    [ -e /var/backups/elager ] || install -d -m 0755 -o root -g root /var/backups/elager
    if [ -d /var/backups/elager ] && [ ! -L /var/backups/elager/ini ]; then
        install -d -m 0700 -o elager -g elager /var/backups/elager/ini
    fi
    # chat history of the AI chat (own SQLite file, [KI] ChatDatei): outside the
    # document root, for the service user only (the unit also has CacheDirectory=elager)
    if [ ! -L /var/cache/elager ]; then
        install -d -m 0700 -o elager -g elager /var/cache/elager
    fi
fi
# personal mailboxes (v45): users set their mailbox password themselves, the
# service writes it into elager.ini (in place, root stays owner); once per
# installation (marker), an admin who sets 0640 again keeps it
ini=/etc/elager/elager.ini
mark=/etc/elager/.elager-ini-schreibbar
if [ -f "$ini" ] && [ ! -L "$ini" ] && [ ! -e "$mark" ] && getent group elager >/dev/null 2>&1; then
    if chown root:elager "$ini" && chmod 0660 "$ini"; then
        : >"$mark"
        echo "ElagER-Server: /etc/elager/elager.ini für den Dienst beschreibbar (root:elager 0660) – Benutzer setzen das Passwort ihres Postfachs selbst."
    fi
fi
if command -v systemctl >/dev/null 2>&1; then
    systemctl daemon-reload >/dev/null 2>&1 || true
    if [ "$1" -ge 2 ]; then
        systemctl try-restart elager-server.service >/dev/null 2>&1 || true
    fi
fi
if [ "$1" -eq 1 ]; then
    echo "ElagER-Server installiert (nicht eingeschaltet): /etc/elager/elager.ini anlegen (Vorlage in /usr/share/doc/elager/examples),"
    echo "dann systemctl enable --now elager-server; nginx: /etc/nginx/sites-available/elager.conf (ohne sites-enabled nach /etc/nginx/conf.d/ verlinken)."
    echo "Arbeitsplätze installieren das Paket elager-cli."
fi
exit 0'
    preun='# $1: 0 = removal, 1 or more = upgrade (Debian: remove)
if [ "$1" -eq 0 ] && command -v systemctl >/dev/null 2>&1; then
    # the server service, if an admin switched it on; /var/lib/elager stays
    systemctl disable --now elager-server.service >/dev/null 2>&1 || true
fi
exit 0'
fi

spec="$work/$name.spec"
cat >"$spec" <<EOF
# the tree is already built and stripped: no debuginfo, no post-processing
%global debug_package %{nil}
%global __os_install_post %{nil}

Name:           $name
Version:        $rpmversion
Release:        1
Summary:        $summary
License:        AGPL-3.0-only
URL:            https://github.com/Beerlesklopfer/ElageR
$extra

%description
$description

%install
mkdir -p "%{buildroot}"
cp -a "$tree/." "%{buildroot}/"

%post
$post

%preun
$preun

%posttrans
$posttrans

%postun
if command -v systemctl >/dev/null 2>&1; then
    systemctl daemon-reload >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true
fi
exit 0

%files -f $files
EOF

mkdir -p "$out"
rpmbuild -bb --target x86_64 \
    --define "_topdir $work/rpmbuild" \
    --define "_rpmdir $work/rpms" \
    --define "_build_name_fmt %%{NAME}-%%{VERSION}-%%{RELEASE}.%%{ARCH}.rpm" \
    "$spec" >"$work/rpmbuild.log" 2>&1 || { cat "$work/rpmbuild.log" >&2; die "rpmbuild fehlgeschlagen"; }
rpm=$(find "$work/rpms" -name '*.rpm' | head -n1)
[[ -n $rpm ]] || die "rpmbuild hat kein Paket erzeugt"
target="$out/$name-$filever-1.x86_64.rpm"
install -m644 "$rpm" "$target"
echo "  $target"
