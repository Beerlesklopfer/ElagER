#!/usr/bin/env fish
# SPDX-FileCopyrightText: 2026 ElageR contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# Build ElageR (frontend + release binary), package it into dist/
# (tar.gz and .deb) and install it to /usr/bin/elager.
# Same behaviour as deploy.sh. fish has no `set -e`: every step is
# checked explicitly and aborts via `die`. Note: $version is a read-only
# fish variable (the fish version), hence $ver.

function usage
    echo 'Aufruf: fish deploy.fish [OPTION] [-- ELAGER-ARGUMENTE]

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
  dist/SHA256SUMS'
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

# Desktop launcher, icon and systemd user service below root $argv[1] (empty = /); $argv[2] = optional "sudo".
function install_desktop
    set -l root $argv[1]
    set -l cmd install -Dm644
    test "$argv[2]" = sudo; and set cmd sudo install -Dm644
    $cmd packaging/linux/elager.desktop $root/usr/share/applications/elager.desktop
    # handler of elager:// links (elager open-url, "In KiCad öffnen" from a server)
    and $cmd packaging/linux/elager-url.desktop $root/usr/share/applications/elager-url.desktop
    and $cmd packaging/linux/elager.svg $root/usr/share/icons/hicolor/scalable/apps/elager.svg
    and $cmd packaging/linux/elager.service $root/usr/lib/systemd/user/elager.service
end

# Server pieces below root $argv[1] (Debian package only): system service, its
# system user, nginx site (a conffile, not enabled) and the example elager.ini.
function install_server
    set -l root $argv[1]
    install -Dm644 packaging/linux/elager-server.service $root/usr/lib/systemd/system/elager-server.service
    and install -Dm644 packaging/linux/elager.sysusers $root/usr/lib/sysusers.d/elager.conf
    and install -Dm644 packaging/linux/nginx-elager.conf $root/etc/nginx/sites-available/elager.conf
    and install -Dm644 packaging/linux/elager-server.ini $root/usr/share/doc/elager/examples/elager-server.ini
    and install -Dm644 packaging/linux/sudoers-elager $root/usr/share/doc/elager/examples/sudoers-elager
    and install -Dm755 packaging/linux/elager-install-deb $root/usr/sbin/elager-install-deb
end

# Write the gzipped man pages that exist below $argv[1]; prints their relative paths.
function gzip_man
    for entry in $man_pages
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
if test $run -eq 1 -a $rerun -eq 1
    die "--run und --rerun schließen sich aus"
end
if test \( $run -eq 1 -o $rerun -eq 1 \) -a (id -u) -eq 0
    die "--run/--rerun nicht als root: ElageR soll als normaler Benutzer laufen"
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
set -l dist dist
set -l tarname elager-$filever-linux-x86_64
set -l debfile $dist/elager_$filever"_amd64.deb"

set -g work (mktemp -d (set -q TMPDIR; and echo $TMPDIR; or echo /tmp)/elager-deploy.XXXXXX)
or die "mktemp fehlgeschlagen"
umask 022

if test $build -eq 1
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

    step "Programm bauen (cargo build --release)"
    command -q cargo; or die "cargo nicht gefunden"
    cargo build --release; or die "cargo build fehlgeschlagen"
    test -x $bin; or die "$bin wurde nicht erzeugt"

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
    # Desktop launcher, icon and systemd user service.
    install -d -m755 $work/$tarname/linux
    and install -m644 packaging/linux/elager.desktop packaging/linux/elager-url.desktop packaging/linux/elager.svg packaging/linux/elager.service $work/$tarname/linux/
    # server: system service, system user, nginx site, example elager.ini
    and install -m644 packaging/linux/elager-server.service packaging/linux/elager.sysusers packaging/linux/nginx-elager.conf packaging/linux/elager-server.ini packaging/linux/sudoers-elager $work/$tarname/linux/
    and install -m755 packaging/linux/elager-install-deb $work/$tarname/linux/
    or die "Starter können nicht kopiert werden"
    tar -C $work --owner=0 --group=0 --numeric-owner -czf $dist/$tarname.tar.gz $tarname
    or die "tar fehlgeschlagen"
    echo "  $dist/$tarname.tar.gz"

    # .deb: built with plain dpkg-deb, no further tools.
    if command -q dpkg-deb
        set -l pkg $work/deb
        install -d -m755 $pkg/DEBIAN $pkg/usr/bin $pkg/usr/share/doc/elager $pkg/usr/share/man
        and install -m755 $bin $pkg/usr/bin/elager
        or die "Paketinhalt kann nicht zusammengestellt werden"
        begin
            echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
            echo "Upstream-Name: ElageR"
            echo "Source: https://github.com/Beerlesklopfer/ElageR"
            echo
            echo "Files: *"
            echo "Copyright: 2026 ElageR contributors"
            echo "License: AGPL-3.0-only"
            # Debian has no AGPL text in /usr/share/common-licenses: include it.
            sed -e 's/^[[:space:]]*$/./' -e 's/^/ /' LICENSE
        end >$pkg/usr/share/doc/elager/copyright
        chmod 644 $pkg/usr/share/doc/elager/copyright
        gzip_man $pkg/usr/share/man >/dev/null; or die "Handbuchseiten können nicht gepackt werden"
        rmdir $pkg/usr/share/man 2>/dev/null
        install_desktop $pkg; or die "Starter können nicht ins Paket"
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
            "Maintainer: ElageR contributors" \
            "Installed-Size: $size" \
            "Depends: $depends" \
            "Section: misc" \
            "Priority: optional" \
            "Homepage: https://github.com/Beerlesklopfer/ElageR" \
            "Description: Elektronik-Lagerverwaltung, drop-in kompatibel zu EleLa" \
            " ElageR arbeitet direkt auf einer bestehenden EleLa-Datenbank (SQLite," \
            " PostgreSQL, MySQL/MariaDB) und bietet eine Web-Oberfläche sowie eine" \
            " KI-Schnittstelle (MCP)." >$pkg/DEBIAN/control
        chmod 644 $pkg/DEBIAN/control
        # the nginx site is the admin's to edit: dpkg keeps their changes on upgrades
        echo /etc/nginx/sites-available/elager.conf >$pkg/DEBIAN/conffiles
        chmod 644 $pkg/DEBIAN/conffiles
        # maintainer scripts: enable/disable the user service for all users
        install -m755 packaging/debian/postinst packaging/debian/prerm $pkg/DEBIAN/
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
    else
        echo "Hinweis: dpkg-deb nicht gefunden – das Debian-Paket wird übersprungen."
        rm -f $debfile
    end

    pushd $dist
    set -l files $tarname.tar.gz
    test -f (path basename $debfile); and set -a files (path basename $debfile)
    sha256sum $files >SHA256SUMS; or die "sha256sum fehlgeschlagen"
    popd
    ls -lh $dist
end

if test $do_install -eq 1
    if test $use_deb -eq 1
        command -q dpkg; or die "dpkg nicht gefunden – ohne --deb installieren"
        test -f $debfile; or die "$debfile fehlt – erst ohne --install-only bauen"
        step "Installieren: sudo dpkg -i $debfile"
        sudo dpkg -i $debfile; or die "dpkg -i fehlgeschlagen"
    else
        test -x $bin; or die "$bin fehlt – erst ohne --install-only bauen"
        step "Installieren: sudo install -m755 $bin /usr/bin/elager"
        sudo install -m755 $bin /usr/bin/elager; or die "Installation fehlgeschlagen"

        set -l pages (gzip_man $work/man)
        if test (count $pages) -gt 0
            step "Handbuchseiten installieren (/usr/share/man)"
            for page in $pages
                sudo install -Dm644 $work/man/$page /usr/share/man/$page
                or die "Handbuchseite $page kann nicht installiert werden"
            end
            command -q mandb; and sudo mandb -q
        end

        step "Starter und Dienst installieren (/usr/share/applications, /usr/lib/systemd/user)"
        install_desktop "" sudo; or die "Starter können nicht installiert werden"
        command -q update-desktop-database; and sudo update-desktop-database -q /usr/share/applications
        command -q gtk-update-icon-cache; and sudo gtk-update-icon-cache -q -t /usr/share/icons/hicolor
    end

    step Installiert
    /usr/bin/elager --version
    set -l state_home $HOME/.local/state
    set -q XDG_STATE_HOME; and test -n "$XDG_STATE_HOME"; and set state_home $XDG_STATE_HOME
    test $run -eq 1 -o $rerun -eq 1; or echo "
Hinweis: Eine bereits laufende ElageR-Instanz im Hintergrund arbeitet noch mit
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

# PIDs of this user's ElageR servers running /usr/bin/elager (also an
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
        die (count $pids)" ElageR-Server laufen (PID $pids) – Argumente nach -- sind nur bei einem eindeutig"
    end
    if test (count $pids) -eq 0 -a $svc -eq 0
        test $rerun -eq 1; and echo "Kein laufender ElageR-Server aus /usr/bin/elager gefunden – starte neu."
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
