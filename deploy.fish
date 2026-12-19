#!/usr/bin/env fish
# SPDX-FileCopyrightText: 2026 ElagER contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# Build ElagER (frontend + release binaries), package it into dist/
# (tar.gz and .deb, each for the server `elager` and the workstation client
# `elager-cli`) and install both to /usr/bin.
# Same behaviour as deploy.sh. fish has no `set -e`: every step is
# checked explicitly and aborts via `die`. Note: $version is a read-only
# fish variable (the fish version), hence $ver.

function usage
    echo 'Aufruf: fish deploy.fish [OPTION] [-- ELAGER-ARGUMENTE]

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
           iscc /DAppVersion=<Version aus Cargo.toml> /DExe=<Pfad>\\target\\release\\elager-cli.exe
                /DOutDir=<Pfad>\\dist packaging\\windows\\elager-cli.iss
           -> elager-cli-<version>-windows-x86_64-setup.exe
  macOS:   auf dem Mac cargo build --release --bin elager-cli, dann
           packaging/macos/build-app.sh -> dist/elager-cli-<version>-macos-<arch>.tar.gz/.zip'
end

set -g work ''

function cleanup
    test -n "$work"; and rm -rf $work
end

function die
    echo "Fehler: $argv" >&2
    cleanup
    exit 1
end

function step
    printf '\n==> %s\n' "$argv"
end

# Man pages: source in man/ -> path below /usr/share/man (gzipped).
set -g man_pages \
    man/elager.1:man1/elager.1.gz \
    man/elager.ini.5:man5/elager.ini.5.gz \
    man/de/elager.1:de/man1/elager.1.gz \
    man/de/elager.ini.5:de/man5/elager.ini.5.gz \
    man/fr/elager.1:fr/man1/elager.1.gz \
    man/fr/elager.ini.5:fr/man5/elager.ini.5.gz \
    man/es/elager.1:es/man1/elager.1.gz \
    man/es/elager.ini.5:es/man5/elager.ini.5.gz \
    man/pt/elager.1:pt/man1/elager.1.gz \
    man/pt/elager.ini.5:pt/man5/elager.ini.5.gz
# the workstation client's man pages (package elager-cli)
set -g cli_man_pages \
    man/elager-cli.1:man1/elager-cli.1.gz \
    man/de/elager-cli.1:de/man1/elager-cli.1.gz \
    man/fr/elager-cli.1:fr/man1/elager-cli.1.gz \
    man/es/elager-cli.1:es/man1/elager-cli.1.gz \
    man/pt/elager-cli.1:pt/man1/elager-cli.1.gz

# Workstation pieces (package elager-cli) below root $argv[1] (empty = /); $argv[2] = optional "sudo":
# handler of elager:// links, icon, systemd user unit of the daemon. Own file
# names (elager-cli-url.desktop, elager-cli.svg): the former single package
# elager shipped elager-url.desktop and elager.svg, so the two packages share
# no file and install in any order, without Breaks/Replaces. The local
# GUI launcher elager.desktop and the user service elager.service are no longer
# packaged (ElagER runs as a server; the files stay in packaging/linux/).
function install_desktop
    set -l root $argv[1]
    set -l cmd install -Dm644
    test "$argv[2]" = sudo; and set cmd sudo install -Dm644
    $cmd packaging/linux/elager-cli-url.desktop $root/usr/share/applications/elager-cli-url.desktop
    and $cmd packaging/linux/elager-cli.svg $root/usr/share/icons/hicolor/scalable/apps/elager-cli.svg
    and $cmd packaging/linux/elager-cli.service $root/usr/lib/systemd/user/elager-cli.service
end

# Server pieces below root $argv[1] (Debian package only): system service, its
# system user, the nginx site template (/usr/share/elager/nginx, not a conffile:
# postinst copies it to /etc/nginx/sites-available on a fresh install only,
# never enabled), the example elager.ini and the charts of accounts (data/kontenrahmen, as /usr/share/elager/kontenrahmen).
function install_server
    set -l root $argv[1]
    install -Dm644 packaging/linux/elager-server.service $root/usr/lib/systemd/system/elager-server.service
    and install -Dm644 packaging/linux/elager.sysusers $root/usr/lib/sysusers.d/elager.conf
    and install -Dm644 packaging/linux/nginx-elager.conf $root/usr/share/elager/nginx/elager.conf
    and install -Dm644 packaging/linux/elager-server.ini $root/usr/share/doc/elager/examples/elager-server.ini
    and install -Dm644 packaging/linux/sudoers-elager $root/usr/share/doc/elager/examples/sudoers-elager
    and install -Dm755 packaging/linux/elager-install-deb $root/usr/sbin/elager-install-deb
    or return 1
    # charts of accounts (also built into the binary): for admins to read and adapt
    for f in data/kontenrahmen/*.csv
        install -Dm644 $f $root/usr/share/elager/kontenrahmen/(basename $f)
        or return 1
    end
end

# Write the gzipped man pages that exist below $argv[1]; prints their relative paths.
# $argv[2]: "cli" for the pages of elager-cli, else those of elager.
function gzip_man
    set -l list $man_pages
    test "$argv[2]" = cli; and set list $cli_man_pages
    for entry in $list
        set -l parts (string split -m1 : $entry)
        set -l src $parts[1]
        set -l dst $parts[2]
        if test -f $src
            install -d -m755 $argv[1]/(path dirname $dst); or return 1
            gzip -9n -c $src >$argv[1]/$dst; or return 1
            chmod 644 $argv[1]/$dst
            echo $dst
        else
            echo "Hinweis: $src fehlt – Handbuchseite übersprungen." >&2
        end
    end
end

set -l build 1
set -l do_install 1
set -l use_deb 0
set -l deb_server 0
set -l run 0
set -l rerun 0
set -l run_args
set -l i 1
while test $i -le (count $argv)
    set -l arg $argv[$i]
    switch $arg
        case --no-install
            set do_install 0
        case --install-only
            set build 0
        case --deb
            set use_deb 1
        case --server
            set deb_server 1
        case --run
            set run 1
        case --rerun
            set rerun 1
        case --
            set run_args $argv[(math $i + 1)..-1]
            break
        case -h --help
            usage
            exit 0
        case '*'
            usage >&2
            die "unbekannte Option: $arg"
    end
    set i (math $i + 1)
end
if test (count $run_args) -gt 0 -a $run -eq 0 -a $rerun -eq 0
    die "Argumente nach -- gibt es nur mit --run oder --rerun"
end
if test $deb_server -eq 1 -a $use_deb -eq 0
    die "--server gibt es nur mit --deb"
end
if test $run -eq 1 -a $rerun -eq 1
    die "--run und --rerun schließen sich aus"
end
if test \( $run -eq 1 -o $rerun -eq 1 \) -a (id -u) -eq 0
    die "--run/--rerun nicht als root: ElagER soll als normaler Benutzer laufen"
end
set -l start_dir $PWD
if test $build -eq 0 -a $do_install -eq 0
    die "--no-install und --install-only schließen sich aus"
end
if test $do_install -eq 0 -a \( $run -eq 1 -o $rerun -eq 1 \)
    die "--no-install mit --run/--rerun würde das alte /usr/bin/elager starten"
end
# Building as root (sudo ./deploy.fish) uses root's Rust toolchain and leaves
# root-owned files in frontend/ and target/; sudo is only needed for installing.
if test $build -eq 1 -a (id -u) -eq 0
    die "nicht mit sudo bzw. als root starten: gebaut wird als normaler Benutzer, sudo fragt das Skript nur zum Installieren selbst ab (nur --install-only darf als root laufen)"
end

# Always work from the repository root (directory of this script).
set -l root (path resolve (path dirname (status filename)))
cd $root; or die "Verzeichnis $root nicht erreichbar"

# Version from the [package] section of Cargo.toml.
set -l ver (awk -F'"' '/^\[/{p=($0=="[package]")} p && /^version *=/{print $2; exit}' Cargo.toml)
test -n "$ver"; or die "Version in Cargo.toml nicht gefunden"
# builds between two releases (release.yml on main): "+git<N>.<hash>", also
# compiled into the program by build.rs
set -q ELAGER_VERSION_SUFFIX; and set ver $ver$ELAGER_VERSION_SUFFIX
# file names without "+" (GitHub turns it into "." in release assets)
set -l filever (string replace -a + . -- $ver)

set -l bin target/release/elager
set -l clibin target/release/elager-cli
set -l dist dist
set -l tarname elager-$filever-linux-x86_64
set -l clitarname elager-cli-$filever-linux-x86_64
set -l debfile $dist/elager_$filever"_amd64.deb"
set -l clidebfile $dist/elager-cli_$filever"_amd64.deb"

set -g work (mktemp -d (set -q TMPDIR; and echo $TMPDIR; or echo /tmp)/elager-deploy.XXXXXX)
or die "mktemp fehlgeschlagen"
umask 022

if test $build -eq 1
    # the camera window reads codes in the browser: crates/scanread-wasm, built by
    # npm run build; needs the Rust target and wasm-bindgen-cli in the crate's version
    # (both per user: rustup, ~/.cargo/bin). ELAGER_SKIP_WASM=1: without, the server reads.
    if test "$ELAGER_SKIP_WASM" != 1
        step "Werkzeuge für den Code-Leser (WebAssembly)"
        command -q cargo; or die "cargo nicht gefunden"
        set -l skip_hint "(ohne Code-Leser im Browser bauen: ELAGER_SKIP_WASM=1 ./deploy.fish …)"
        if command -q rustup; and not rustup target list --installed | grep -qx wasm32-unknown-unknown
            echo "rustup target add wasm32-unknown-unknown"
            rustup target add wasm32-unknown-unknown; or die "Rust-Ziel wasm32-unknown-unknown nicht installierbar $skip_hint"
        end
        set -l wbv (sed -n 's/^wasm-bindgen = "=\(.*\)"$/\1/p' crates/scanread-wasm/Cargo.toml)
        test -n "$wbv"; or die "Version von wasm-bindgen in crates/scanread-wasm/Cargo.toml nicht gefunden"
        set -l wb wasm-bindgen
        set -q WASM_BINDGEN; and set wb $WASM_BINDGEN
        if test "$($wb --version 2>/dev/null)" != "wasm-bindgen $wbv"
            echo "cargo install --locked -j 8 wasm-bindgen-cli --version $wbv"
            cargo install --locked -j 8 wasm-bindgen-cli --version $wbv; or die "wasm-bindgen-cli $wbv nicht installierbar $skip_hint"
        end
    end

    step "Oberfläche bauen (frontend/dist)"
    command -q npm; or die "npm nicht gefunden"
    pushd frontend
    if test -f package-lock.json
        npm ci; or die "npm ci fehlgeschlagen"
    else
        npm install; or die "npm install fehlgeschlagen"
    end
    npm run build; or die "npm run build fehlgeschlagen"
    popd

    step "Programme bauen (cargo build --release: elager, elager-cli)"
    command -q cargo; or die "cargo nicht gefunden"
    cargo build --release --bins; or die "cargo build fehlgeschlagen"
    test -x $bin; or die "$bin wurde nicht erzeugt"
    test -x $clibin; or die "$clibin wurde nicht erzeugt"

    step "Pakete erzeugen ($dist/)"
    mkdir -p $dist; or die "$dist/ kann nicht angelegt werden"

    # tar.gz: binary + documentation in a versioned top-level directory.
    mkdir $work/$tarname
    and install -m755 $bin $work/$tarname/elager
    and install -m644 README.md LICENSE Changelog.md $work/$tarname/
    or die "tar.gz-Inhalt kann nicht zusammengestellt werden"
    if test -d man
        cp -r man $work/$tarname/man; or die "man/ kann nicht kopiert werden"
    else
        echo "Hinweis: Ordner man/ fehlt – keine Handbuchseiten im tar.gz."
    end
    # server: system service, system user, nginx site, example elager.ini
    install -d -m755 $work/$tarname/linux
    and install -m644 packaging/linux/elager-server.service packaging/linux/elager.sysusers packaging/linux/nginx-elager.conf packaging/linux/elager-server.ini packaging/linux/sudoers-elager $work/$tarname/linux/
    and install -m755 packaging/linux/elager-install-deb $work/$tarname/linux/
    or die "Starter können nicht kopiert werden"
    tar -C $work --owner=0 --group=0 --numeric-owner -czf $dist/$tarname.tar.gz $tarname
    or die "tar fehlgeschlagen"
    echo "  $dist/$tarname.tar.gz"

    # tar.gz of the workstation client
    mkdir -p $work/$clitarname/linux
    and install -m755 $clibin $work/$clitarname/elager-cli
    and install -m644 README.md LICENSE Changelog.md $work/$clitarname/
    and install -m644 packaging/linux/elager-cli-url.desktop packaging/linux/elager-cli.svg packaging/linux/elager-cli.service $work/$clitarname/linux/
    or die "tar.gz-Inhalt von elager-cli kann nicht zusammengestellt werden"
    for entry in $cli_man_pages
        set -l src (string split -m1 : $entry)[1]
        test -f $src; and install -Dm644 $src $work/$clitarname/$src
    end
    tar -C $work --owner=0 --group=0 --numeric-owner -czf $dist/$clitarname.tar.gz $clitarname
    or die "tar fehlgeschlagen"
    echo "  $dist/$clitarname.tar.gz"

    # .deb: built with plain dpkg-deb, no further tools.
    if command -q dpkg-deb
        set -l pkg $work/deb
        install -d -m755 $pkg/DEBIAN $pkg/usr/bin $pkg/usr/share/doc/elager $pkg/usr/share/man
        and install -m755 $bin $pkg/usr/bin/elager
        or die "Paketinhalt kann nicht zusammengestellt werden"
        begin
            echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
            echo "Upstream-Name: ElagER"
            echo "Source: https://github.com/Beerlesklopfer/ElageR"
            echo
            echo "Files: *"
            echo "Copyright: 2026 ElagER contributors"
            echo "License: AGPL-3.0-only"
            # Debian has no AGPL text in /usr/share/common-licenses: include it.
            sed -e 's/^[[:space:]]*$/./' -e 's/^/ /' LICENSE
        end >$pkg/usr/share/doc/elager/copyright
        chmod 644 $pkg/usr/share/doc/elager/copyright
        gzip_man $pkg/usr/share/man >/dev/null; or die "Handbuchseiten können nicht gepackt werden"
        rmdir $pkg/usr/share/man 2>/dev/null
        install_server $pkg; or die "Serverdateien können nicht ins Paket"

        # Minimum glibc version the binary needs (highest GLIBC_x.y symbol).
        set -l glibc (grep -aoE 'GLIBC_[0-9]+(\.[0-9]+)+' $bin | sed 's/GLIBC_//' | sort -uV | tail -n1)
        set -l depends libc6
        test -n "$glibc"; and set depends "libc6 (>= $glibc)"
        set -l size (du -sk $pkg/usr | cut -f1)
        printf '%s\n' \
            "Package: elager" \
            "Version: $ver" \
            "Architecture: amd64" \
            "Maintainer: ElagER contributors" \
            "Installed-Size: $size" \
            "Depends: $depends" \
            "Section: misc" \
            "Priority: optional" \
            "Homepage: https://github.com/Beerlesklopfer/ElageR" \
            "Description: Werkstatt- und Verkaufsverwaltung für Elektrotechnik, drop-in kompatibel zu EleLa (Server)" \
            " ElagER arbeitet direkt auf einer bestehenden EleLa-Datenbank (SQLite," \
            " PostgreSQL, MySQL/MariaDB) und bietet eine Web-Oberfläche sowie eine" \
            " KI-Schnittstelle (MCP). Dieses Paket ist der Server (systemd-Dienst" \
            " elager-server, nginx-Site); Arbeitsplätze installieren elager-cli." >$pkg/DEBIAN/control
        chmod 644 $pkg/DEBIAN/control
        # no conffiles: the nginx site in /etc belongs to the admin. Earlier
        # packages shipped it as a conffile; dpkg keeps such a file in place
        # (as an obsolete conffile) when a newer version no longer ships it.
        # maintainer scripts: system user, /etc/elager, the server service
        install -m755 packaging/debian/postinst packaging/debian/prerm packaging/debian/postrm $pkg/DEBIAN/
        or die "Paketskripte können nicht ins Paket"
        dpkg-deb --build --root-owner-group $pkg $debfile >/dev/null; or die "dpkg-deb fehlgeschlagen"
        echo "  $debfile"
        # signature for elager-install-deb on the server (gpg key from ELAGER_SIGN_KEY)
        rm -f $debfile.asc
        if set -q ELAGER_SIGN_KEY; and test -n "$ELAGER_SIGN_KEY"
            gpg --batch --yes --armor --local-user $ELAGER_SIGN_KEY --detach-sign -o $debfile.asc $debfile
            or die "Paket kann nicht signiert werden (ELAGER_SIGN_KEY=$ELAGER_SIGN_KEY)"
            echo "  $debfile.asc"
        end

        # .deb of the workstation client: no database, no server pieces
        set -l cpkg $work/deb-cli
        install -d -m755 $cpkg/DEBIAN $cpkg/usr/bin $cpkg/usr/share/doc/elager-cli $cpkg/usr/share/man
        and install -m755 $clibin $cpkg/usr/bin/elager-cli
        and install -m644 $pkg/usr/share/doc/elager/copyright $cpkg/usr/share/doc/elager-cli/copyright
        or die "Paketinhalt von elager-cli kann nicht zusammengestellt werden"
        gzip_man $cpkg/usr/share/man cli >/dev/null; or die "Handbuchseiten können nicht gepackt werden"
        install_desktop $cpkg; or die "Link-Helfer und Benutzer-Dienst können nicht ins Paket"
        set -l cglibc (grep -aoE 'GLIBC_[0-9]+(\.[0-9]+)+' $clibin | sed 's/GLIBC_//' | sort -uV | tail -n1)
        set -l cdepends libc6
        test -n "$cglibc"; and set cdepends "libc6 (>= $cglibc)"
        set -l csize (du -sk $cpkg/usr | cut -f1)
        printf '%s\n' \
            "Package: elager-cli" \
            "Version: $ver" \
            "Architecture: amd64" \
            "Maintainer: ElagER contributors" \
            "Installed-Size: $csize" \
            "Depends: $cdepends" \
            "Recommends: libsecret-tools, gvfs-fuse, gvfs-backends, libnotify-bin" \
            "Section: misc" \
            "Priority: optional" \
            "Homepage: https://github.com/Beerlesklopfer/ElageR" \
            "Description: ElagER-Arbeitsplatz: Anmeldung, Link-Helfer, Serververwaltung" \
            " elager-cli meldet den Arbeitsplatz befristet an einem ElagER-Server an" \
            " (wie kinit), öffnet elager://-Links aus dem Browser in KiCad und verwaltet" \
            " den Server (Status, Konfiguration neu laden, Sperren aufheben). Ein" \
            " Benutzer-Dienst hält die Anmeldung aktuell. Ohne Datenbank." >$cpkg/DEBIAN/control
        chmod 644 $cpkg/DEBIAN/control
        install -m755 packaging/debian-cli/postinst packaging/debian-cli/prerm $cpkg/DEBIAN/
        or die "Paketskripte von elager-cli können nicht ins Paket"
        dpkg-deb --build --root-owner-group $cpkg $clidebfile >/dev/null; or die "dpkg-deb fehlgeschlagen"
        echo "  $clidebfile"
    else
        echo "Hinweis: dpkg-deb nicht gefunden – die Debian-Pakete werden übersprungen."
        rm -f $debfile $clidebfile
    end

    pushd $dist
    set -l files $tarname.tar.gz $clitarname.tar.gz
    test -f (path basename $debfile); and set -a files (path basename $debfile)
    test -f (path basename $clidebfile); and set -a files (path basename $clidebfile)
    sha256sum $files >SHA256SUMS; or die "sha256sum fehlgeschlagen"
    popd
    ls -lh $dist
end

if test $do_install -eq 1
    if test $use_deb -eq 1
        command -q dpkg; or die "dpkg nicht gefunden – ohne --deb installieren"
        # server first: dpkg configures in this order
        set -l debs
        test $deb_server -eq 1; and set -a debs $debfile
        set -a debs $clidebfile
        for d in $debs
            test -f $d; or die "$d fehlt – erst ohne --install-only bauen"
        end
        step "Installieren: sudo dpkg -i $debs"
        sudo dpkg -i $debs; or die "dpkg -i fehlgeschlagen"
        # the former single package elager (local GUI, own link helper) stays
        # until it is upgraded to the server package or removed
        if test $deb_server -eq 0; and dpkg-query -L elager 2>/dev/null | grep -qx /usr/share/applications/elager-url.desktop
            echo "Hinweis: Das alte Paket elager (lokale Oberfläche, eigener Link-Helfer) ist noch installiert."
            echo "  Entfernen: sudo dpkg -r elager   ·   oder zum Server-Paket machen: fish deploy.fish --deb --server --install-only"
        end
    else
        test -x $bin; or die "$bin fehlt – erst ohne --install-only bauen"
        test -x $clibin; or die "$clibin fehlt – erst ohne --install-only bauen"
        step "Installieren: sudo install -m755 $bin /usr/bin/elager, $clibin /usr/bin/elager-cli"
        sudo install -m755 $bin /usr/bin/elager; or die "Installation fehlgeschlagen"
        sudo install -m755 $clibin /usr/bin/elager-cli; or die "Installation fehlgeschlagen"

        set -l pages (gzip_man $work/man) (gzip_man $work/man cli)
        if test (count $pages) -gt 0
            step "Handbuchseiten installieren (/usr/share/man)"
            for page in $pages
                sudo install -Dm644 $work/man/$page /usr/share/man/$page
                or die "Handbuchseite $page kann nicht installiert werden"
            end
            command -q mandb; and sudo mandb -q
        end

        step "Link-Helfer und Benutzer-Dienst elager-cli installieren (/usr/share/applications, /usr/lib/systemd/user; nicht eingeschaltet)"
        install_desktop "" sudo; or die "Starter können nicht installiert werden"
        command -q update-desktop-database; and sudo update-desktop-database -q /usr/share/applications
        command -q gtk-update-icon-cache; and sudo gtk-update-icon-cache -q -t /usr/share/icons/hicolor
    end

    step Installiert
    /usr/bin/elager --version
    test -x /usr/bin/elager-cli; and /usr/bin/elager-cli --version
    set -l state_home $HOME/.local/state
    set -q XDG_STATE_HOME; and test -n "$XDG_STATE_HOME"; and set state_home $XDG_STATE_HOME
    test $run -eq 1 -o $rerun -eq 1; or echo "
Hinweis: Eine bereits laufende ElagER-Instanz im Hintergrund arbeitet noch mit
dem alten Programm und muss neu gestartet werden. Finden:
  ss -ltnp | grep elager
  cat $state_home/elager/elager.pid
Neu starten: kill <PID>, danach elager (bzw. elager --ini … serve) erneut aufrufen.

Der in Claude Code eingetragene MCP-Server verwendet /usr/bin/elager; er nutzt
die neue Fassung ab der nächsten Claude-Code-Sitzung (bzw. nach /mcp → reconnect)."
end

# --- start / restart the installed server -----------------------------------

# Arguments for display: the value after --token is never shown.
function shown
    set -l out
    set -l hide 0
    for a in $argv
        if test $hide -eq 1
            set -a out '***'
            set hide 0
            continue
        end
        switch $a
            case --token
                set -a out $a
                set hide 1
            case '--token=*'
                set -a out '--token=***'
            case '*'
                set -a out (string escape -- $a)
        end
    end
    echo (string join ' ' -- $out)
end

# PIDs of this user's ElagER servers running /usr/bin/elager (also an
# overwritten, "deleted" one) that listen on a port; MCP-over-stdio instances
# of Claude Code never listen and are left alone.
function servers
    set -l listening (ss -Hltnp 2>/dev/null)
    for pid in (pgrep -u (id -u) -x elager)
        set -l exe (readlink /proc/$pid/exe 2>/dev/null)
        contains -- "$exe" /usr/bin/elager '/usr/bin/elager (deleted)'; or continue
        string match -q -- "*pid=$pid,*" $listening; or continue
        # the systemd user service is restarted through systemctl, not by PID
        grep -q '/elager\.service$' /proc/$pid/cgroup 2>/dev/null; and continue
        echo $pid
    end
end

# start_server DIR ENV-COUNT ENV... ARGS...
function start_server
    set -l dir $argv[1]
    set -l n $argv[2]
    # fish ranges run backwards when end < start ($argv[3..2]), hence the test
    set -l envs
    test $n -gt 0; and set envs $argv[3..(math 2 + $n)]
    set -l args $argv[(math 3 + $n)..-1]
    step "Starten: elager "(shown $args)
    fish -c 'cd $argv[1]; and env $argv[2..-1]' -- $dir $envs /usr/bin/elager $args
    or die "Start fehlgeschlagen"
end

if test $run -eq 1 -o $rerun -eq 1
    test -x /usr/bin/elager; or die "/usr/bin/elager ist nicht installiert"
    set -l svc 0
    if test $rerun -eq 1; and systemctl --user -q is-active elager.service 2>/dev/null
        step "Neustart des Dienstes: systemctl --user restart elager"
        systemctl --user daemon-reload; or die "systemctl --user daemon-reload fehlgeschlagen"
        systemctl --user restart elager.service; or die "systemctl --user restart elager fehlgeschlagen"
        set svc 1
        if test (count $run_args) -gt 0
            echo "Hinweis: Argumente nach -- gelten nicht für den Dienst – dessen Optionen in der Unit bzw. ElageR.ini ändern." >&2
        end
    end
    set -l pids
    test $rerun -eq 1; and set pids (servers)
    if test (count $run_args) -gt 0 -a (count $pids) -gt 1
        die (count $pids)" ElagER-Server laufen (PID $pids) – Argumente nach -- sind nur bei einem eindeutig"
    end
    if test (count $pids) -eq 0 -a $svc -eq 0
        test $rerun -eq 1; and echo "Kein laufender ElagER-Server aus /usr/bin/elager gefunden – starte neu."
        start_server $start_dir 0 $run_args
    end
    for pid in $pids
        set -l cmd (string split0 < /proc/$pid/cmdline)
        set -l dir (readlink /proc/$pid/cwd)
        set -l envs (string split0 < /proc/$pid/environ | string match -r '^ELAGER_.*' | string match -v -r '^ELAGER_DAEMON_CHILD=')
        set -l args
        if test (count $run_args) -gt 0
            set args $run_args
        else
            # the background child got --foreground appended; a server started
            # with -f in a terminal now continues in the background
            for a in $cmd[2..-1]
                contains -- $a --foreground -f; or set -a args $a
            end
        end
        step "Beenden: PID $pid (elager "(shown $cmd[2..-1])")"
        kill $pid
        for try in (seq 1 50)
            test -e /proc/$pid; or break
            sleep 0.2
        end
        test -e /proc/$pid; and die "PID $pid hat sich nach 10 s nicht beendet – bitte selbst prüfen"
        start_server $dir (count $envs) $envs $args
    end
    echo "
Der in Claude Code eingetragene MCP-Server verwendet /usr/bin/elager; er nutzt
die neue Fassung ab der nächsten Claude-Code-Sitzung (bzw. nach /mcp → reconnect)."
end

cleanup
