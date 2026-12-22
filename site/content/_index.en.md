---
title: "ElagER – workshop and sales management for electrical engineering"
description: "ElagER – workshop and sales management for electrical engineering, drop-in compatible with EleLa, with web interface and AI interface (MCP). Free software under AGPL-3.0."
# English home page; German original: _index.md. The anchors (ids) are the
# same as on the German page.
einleitung: |
  ElagER works directly on an existing **EleLa database** (SQLite, PostgreSQL,
  MySQL/MariaDB). EleLa can keep running in parallel: tables, columns, IDs and stock movements are
  written exactly the way EleLa expects them.
projekt_titel: "About this project"
projekt:
  - "**A tool for one freelancer.** ElagER was written for a freelancer's own needs in electrical engineering: workshop, inventory, projects, quotations, invoices, purchase orders and cash-basis accounting (German EÜR). It is not a general-purpose ERP and not a commercial product."
  - "**Independent project.** ElagER is not a product of MmVisual, the author of EleLa, and is neither reviewed nor supported by them. Please send questions and bug reports about ElagER to the [issues of the project on GitHub](https://github.com/Beerlesklopfer/ElageR/issues), not to the author of EleLa."
  - "**Developed with AI.** Large parts of the code, tests and documentation were written with an AI assistant (Claude by Anthropic); the author reviews the changes and is responsible for them."
  - "**No tax or legal advice.** Accounting, EÜR, DATEV export and forecasts are tools; the assignment of accounts has to be agreed with your tax adviser. ElagER is not GoBD-certified; every business writes its own process documentation ([template, German](/handbuch/verfahrensdokumentation/))."
  - "**Changes to the EleLa database.** ElagER creates its own tables as well as triggers and procedures in the EleLa database; the triggers also act when EleLa writes. The columns of the EleLa tables stay unchanged, EleLa can keep running in parallel. `elager db uninstall` removes triggers and procedures; tables with business data such as invoices and bookings remain. Make a backup first."
  - "**No warranty, limited support.** Use at your own risk (AGPL-3.0). Bug reports are welcome; help as time permits, without any commitment to support or to requirements of others."
einleitung2: |
  On top of that come a web interface for inventory, purchase orders and projects and an
  **AI interface (MCP)** through which a language model searches parts, books stock
  and prints labels. A single program contains the database core, REST API, web interface and MCP server.
  The user interface speaks English, German, French, Spanish and Portuguese.

  On a central server ElagER also keeps the KiCad projects, its own KiCad libraries and
  the firmware as Git repositories. On every workstation the small program `elager-cli`
  fetches a project with one click in the browser, locks it, starts KiCad and uploads the changes afterwards.
  How this fits together is described in the [manual](/handbuch/) (currently in German).
---

### Debian and Ubuntu (apt) {#debian-und-ubuntu-apt}

**Linux systems:** the Linux packages (`.deb`, `.rpm`, `.tar.gz`) need glibc 2.36 or newer; the oldest supported system is Debian 12 (bookworm). So they run on Debian 12 and 13, Ubuntu 24.04 and newer, Fedora 37 and newer and RHEL, AlmaLinux and Rocky Linux 10; not on RHEL 9 or Ubuntu 22.04. The Linux packages of 0.5.0 need glibc 2.43 by mistake and therefore neither install nor start on Debian 12/13, Ubuntu 24.04 or RHEL 10; from 0.5.1 on glibc 2.36 applies again.

Package repository with signed packages. Put the key into `/etc/apt/keyrings` and add the repository as a `.sources` file:

```sh
sudo install -d -m 0755 /etc/apt/keyrings
sudo curl -fsSLo /etc/apt/keyrings/elager.gpg https://elager.bernau.family/elager.gpg
sudo curl -fsSLo /etc/apt/sources.list.d/elager.sources https://elager.bernau.family/apt/elager.sources
sudo apt update
sudo apt install elager
```

The file `elager.sources` contains:

```
Types: deb
URIs: https://elager.bernau.family/apt
Suites: stable
Components: main
Architectures: amd64
Signed-By: /etc/apt/keyrings/elager.gpg
```

### Fedora and RHEL (dnf) {#fedora-und-rhel-dnf}

```sh
sudo curl -fsSLo /etc/yum.repos.d/elager.repo https://elager.bernau.family/rpm/elager.repo
sudo dnf install elager
```

Packages and package metadata are signed (`gpgcheck=1`, `repo_gpgcheck=1`); the first time, dnf asks whether to import the key from `https://elager.bernau.family/elager.asc`. As on Debian, the nginx site is in `/etc/nginx/sites-available/elager.conf` (template: `/usr/share/elager/nginx/elager.conf`); an nginx that only reads `conf.d/` needs a reference to it there.

### Windows {#windows}

1. Download the installer `elager-<version>-windows-x86_64-setup.exe` and start it.
2. The program is not signed yet (signing via the SignPath Foundation has been applied for, see the [code signing policy](/en/code-signing-policy/)). Windows SmartScreen therefore reports “Windows protected your PC”: click **More info** and then **Run anyway**. If you want to be sure, verify the checksum first (see below).
3. The installer asks whether ElagER is installed for your own user only (without administrator rights) or for all users, and offers a desktop shortcut if you want one.
4. Start ElagER from the Start menu. It runs in the background and opens the user interface in the browser at `http://127.0.0.1:8484`.

ElagER needs the EleLa database. For that it reads `EleLa.ini`: next to the program, otherwise in the working directory. If it is somewhere else, enter the path in ElagER's own settings file `%APPDATA%\ElageR\ElageR.ini`:

```ini
[EleLa]
Ini=C:\EleLa\EleLa.ini
```

Without installation, use the `.zip`. It contains a folder `elager-<version>-windows-x86_64`; copy its contents into the EleLa folder next to `EleLa.ini` and start `elager.exe` there. If the folder stays on its own, ElagER finds `EleLa.ini` through an `ElageR.ini` next to `elager.exe` with the same entry `[EleLa] Ini=…` as above.

A newer installer replaces an earlier installation; ElagER is removed under Settings › Apps. The database is not touched. ElagER runs in the background without a window; stop it with `taskkill /F /IM elager.exe` (the process ID is also in `%LOCALAPPDATA%\ElageR\elager.pid`).

On Windows, use ElagER for only one user per computer (details in the README).

### Packages by hand {#paket-von-hand}

Every release on GitHub contains:

- `elager_<version>_amd64.deb` – install with `sudo dpkg -i elager_<version>_amd64.deb`
- `elager-<version>-1.x86_64.rpm`
- `elager-<version>-linux-x86_64.tar.gz` – program, README, LICENSE, changelog, manual pages (`man/`), launchers and systemd services (`linux/`)
- `elager-<version>-windows-x86_64-setup.exe` – installer for Windows, and the same program as `.zip`
- `elager-cli_<version>_amd64.deb`, `elager-cli-<version>-1.x86_64.rpm`, `elager-cli-<version>-linux-x86_64.tar.gz` – the workstation program `elager-cli` for Linux
- `elager-cli-<version>-windows-x86_64-setup.exe` and `elager-cli-<version>-macos-arm64.tar.gz`/`.zip` – `elager-cli` for Windows and macOS
- `SHA256SUMS` – checksums of all files

Between two versions, builds from the branch `main` are added to the release of the current version: package version `<version>+git<N>.<hash>` (N commits after the tag), in the file names `<version>.git<N>.<hash>`, checksums in `SHA256SUMS-main`. apt and dnf treat them as newer than the version itself and older than the next one; the package repositories therefore always offer the latest state. `elager --version` shows the same version.

The package `elager` is the **server**: `/usr/bin/elager`, system service `elager-server.service`, nginx site, templates and the manual pages `elager(1)` and `elager.ini(5)`. The package `elager-cli` is the **workstation**: `/usr/bin/elager-cli`, user service `elager-cli.service`, link helper for `elager://` and `elager-cli(1)`. What goes where is described in the [manual (German)](/handbuch/installation/).

### Archive (.tar.gz) {#archiv-tar-gz}

For Linux systems without apt or dnf:

```sh
tar xzf elager-<version>-linux-x86_64.tar.gz
cd elager-<version>-linux-x86_64
sudo install -m 0755 elager /usr/local/bin/elager
```

The manual pages are in `man/`, launchers and systemd services in `linux/`. The services call `/usr/bin/elager`; for `/usr/local/bin` adjust the line `ExecStart`.

### Verify the download {#download-pruefen}

Every release has a file `SHA256SUMS`, the builds from the branch `main` are in `SHA256SUMS-main`. On Linux, in the download folder:

```sh
sha256sum --check --ignore-missing SHA256SUMS
```

On Windows, show the checksum in PowerShell and compare it with the line in `SHA256SUMS`:

```powershell
Get-FileHash .\elager-<version>-windows-x86_64-setup.exe -Algorithm SHA256
```

apt and dnf verify the packages from the repositories themselves through the signature.

### First start {#erster-start}

```sh
# start next to EleLa.ini – the connection comes from the INI
elager                      # runs in the background, user interface at http://127.0.0.1:8484
elager -f                   # in the foreground (Ctrl+C stops it)

# or with an explicit database
elager --db sqlite:///path/EleLa.sq3
elager --db 'postgres://user:pass@host/EleLa'

# new, empty EleLa-compatible database
elager new-db Lager.sq3
```

Never try it against your production database – use a copy first.

### Connect an AI {#ki-anbinden}

```sh
claude mcp add --scope user elager -- /usr/bin/elager --mcp --ini /path/EleLa.ini
```

On the network, ElagER speaks MCP at `http://<host>:8484/mcp`.

### Server behind nginx {#server-hinter-nginx}

For a central server, the Debian package contains the system service `elager-server.service` running as user `elager`, the configuration in `/etc/elager`, the data in `/var/lib/elager` and an nginx site with HTTPS. None of this is switched on automatically. The server also needs `git` (library, projects, firmware; the package does not pull it in) and `nginx`: `sudo apt install elager git nginx` or `sudo dnf install elager git nginx`.

Once the database connection is entered in `/etc/elager/elela.ini`, set up the ElagER extension once (with the service stopped) – without it there are no users, locks, sessions and no recycle bin – and create the first administrator before going live:

```sh
sudo install -d -m 0750 -o elager -g elager /var/lib/elager   # otherwise created by the first service start
sudo -u elager elager --config /etc/elager/elager.ini db install
sudo -u elager elager --config /etc/elager/elager.ini user add anna --role admin
```

The individual steps are in the [README under “Server hinter nginx” (German)](https://github.com/Beerlesklopfer/ElageR#server-hinter-nginx).
