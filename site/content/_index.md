---
title: "ElagER – Werkstatt- und Verkaufsverwaltung für Elektrotechnik"
# Introduction of the home page (layouts/home.html), Markdown; the body
# below is the section "Installation". English: _index.en.md
einleitung: |
  ElagER arbeitet direkt auf einer bestehenden **EleLa-Datenbank** (SQLite, PostgreSQL,
  MySQL/MariaDB). EleLa kann parallel weiterlaufen: Tabellen, Spalten, IDs und Lagerbuchungen werden
  so geschrieben, wie EleLa sie erwartet.
projekt_titel: "Über dieses Projekt"
projekt:
  - "**Ein Werkzeug für einen Freiberufler.** ElagER ist für den eigenen Bedarf eines Freiberuflers in der Elektrotechnik entstanden: Werkstatt, Lager, Projekte, Angebote, Rechnungen, Bestellungen und Einnahmen-Überschuss-Rechnung. Es ist kein allgemeines ERP und kein kommerzielles Produkt."
  - "**Unabhängiges Projekt.** ElagER ist kein Produkt von MmVisual, dem Autor von EleLa, und wird von dort weder geprüft noch unterstützt. Fragen und Fehlermeldungen zu ElagER bitte in die [Issues des Projekts auf GitHub](https://github.com/Beerlesklopfer/ElageR/issues), nicht an den EleLa-Autor."
  - "**Mit KI entwickelt.** Große Teile von Code, Tests und Dokumentation sind mit einem KI-Assistenten (Claude von Anthropic) entstanden; der Autor prüft und verantwortet die Änderungen."
  - "**Keine Steuer- oder Rechtsberatung.** Buchhaltung, EÜR, DATEV-Export und Prognosen sind Hilfsmittel; Kontenzuordnungen sind mit der Steuerberatung abzustimmen. ElagER ist nicht GoBD-zertifiziert; die Verfahrensdokumentation erstellt jeder Betrieb selbst ([Vorlage](/handbuch/verfahrensdokumentation/))."
  - "**Eingriff in die EleLa-Datenbank.** ElagER legt eigene Tabellen sowie Trigger und Prozeduren in der EleLa-Datenbank an; die Trigger wirken auch, wenn EleLa schreibt. Spalten der EleLa-Tabellen bleiben unverändert, EleLa kann parallel weiterlaufen. `elager db uninstall` entfernt Trigger und Prozeduren; Tabellen mit Nutzdaten wie Rechnungen und Buchungen bleiben. Vorher sichern."
  - "**Ohne Gewähr, eingeschränkter Support.** Nutzung auf eigenes Risiko (AGPL-3.0). Fehlerberichte sind willkommen; Hilfe im Rahmen der verfügbaren Zeit, ohne Zusage für Support oder fremde Anforderungen."
einleitung2: |
  Dazu kommen eine Web-Oberfläche für Lager, Bestellungen und Projekte und eine
  **KI-Schnittstelle (MCP)**, über die ein Sprachmodell Bauteile sucht, Bestand bucht
  und Etiketten druckt. Ein einzelnes Programm enthält Datenbank-Kern, REST-API, Web-Oberfläche und MCP-Server.

  Auf einem zentralen Server hält ElagER außerdem die KiCad-Projekte, die eigenen KiCad-Bibliotheken und
  die Firmware als Git-Repositories. Auf jedem Arbeitsplatz holt das kleine Programm `elager-cli`
  ein Projekt per Klick im Browser, sperrt es, startet KiCad und lädt die Änderungen danach wieder hoch.
  Wie das zusammenspielt, steht im [Handbuch](/handbuch/).
---

### Debian und Ubuntu (apt) {#debian-und-ubuntu-apt}

**Linux-Systeme:** Die Linux-Pakete (`.deb`, `.rpm`, `.tar.gz`) brauchen glibc 2.36 oder neuer, das älteste unterstützte System ist Debian 12 (bookworm). Sie laufen also auf Debian 12 und 13, Ubuntu 24.04 und neuer, Fedora 37 und neuer sowie RHEL, AlmaLinux und Rocky Linux 10; nicht auf RHEL 9 oder Ubuntu 22.04. Die Linux-Pakete von 0.5.0 brauchen versehentlich glibc 2.43 und lassen sich deshalb auf Debian 12/13, Ubuntu 24.04 und RHEL 10 weder installieren noch starten; ab 0.5.1 gilt wieder glibc 2.36.

Paketquelle mit signierten Paketen. Den Schlüssel nach `/etc/apt/keyrings`, die Quelle als `.sources`-Datei eintragen:

```sh
sudo install -d -m 0755 /etc/apt/keyrings
sudo curl -fsSLo /etc/apt/keyrings/elager.gpg https://elager.bernau.family/elager.gpg
sudo curl -fsSLo /etc/apt/sources.list.d/elager.sources https://elager.bernau.family/apt/elager.sources
sudo apt update
sudo apt install elager
```

Die Datei `elager.sources` enthält:

```
Types: deb
URIs: https://elager.bernau.family/apt
Suites: stable
Components: main
Architectures: amd64
Signed-By: /etc/apt/keyrings/elager.gpg
```

### Fedora und RHEL (dnf) {#fedora-und-rhel-dnf}

```sh
sudo curl -fsSLo /etc/yum.repos.d/elager.repo https://elager.bernau.family/rpm/elager.repo
sudo dnf install elager
```

Pakete und Paketliste sind signiert (`gpgcheck=1`, `repo_gpgcheck=1`); dnf fragt beim ersten Mal, ob es den Schlüssel von `https://elager.bernau.family/elager.asc` übernehmen soll. Die nginx-Site liegt wie bei Debian unter `/etc/nginx/sites-available/elager.conf` (Vorlage: `/usr/share/elager/nginx/elager.conf`); ein nginx, das nur `conf.d/` liest, braucht dort einen Verweis darauf.

### Windows {#windows}

1. Das Installationsprogramm `elager-<version>-windows-x86_64-setup.exe` aus dem Download laden und starten.
2. Das Programm ist noch nicht signiert (die Signatur über die SignPath Foundation ist beantragt, siehe [Code signing policy](/code-signing-policy/)). Windows SmartScreen meldet deshalb „Der Computer wurde durch Windows geschützt“: auf **Weitere Informationen** und dann **Trotzdem ausführen** klicken. Wer sichergehen will, prüft vorher die Prüfsumme (siehe unten).
3. Das Setup fragt, ob ElagER nur für den eigenen Benutzer (ohne Administratorrechte) oder für alle Benutzer installiert wird, und bietet auf Wunsch eine Verknüpfung auf dem Desktop an.
4. ElagER aus dem Startmenü starten. Es läuft im Hintergrund und öffnet die Oberfläche im Browser unter `http://127.0.0.1:8484`.

ElagER braucht die Datenbank von EleLa. Es liest dazu die `EleLa.ini`: neben dem Programm, sonst im Arbeitsordner. Liegt sie woanders, den Pfad in der eigenen Einstellungsdatei `%APPDATA%\ElageR\ElageR.ini` eintragen:

```ini
[EleLa]
Ini=C:\EleLa\EleLa.ini
```

Ohne Installation geht es mit dem `.zip`. Es enthält einen Ordner `elager-<version>-windows-x86_64`; dessen Inhalt in den EleLa-Ordner neben die `EleLa.ini` kopieren und dort `elager.exe` starten. Bleibt der Ordner für sich, findet ElagER die `EleLa.ini` über eine `ElageR.ini` neben `elager.exe` mit demselben Eintrag `[EleLa] Ini=…` wie oben.

Ein neueres Setup ersetzt eine frühere Installation; entfernt wird ElagER unter Einstellungen › Apps. Die Datenbank bleibt dabei unberührt. ElagER läuft ohne Fenster im Hintergrund; beenden mit `taskkill /F /IM elager.exe` (die Prozessnummer steht auch in `%LOCALAPPDATA%\ElageR\elager.pid`).

Unter Windows ElagER nur für einen Benutzer je Rechner einsetzen (Einzelheiten im README).

### Paket von Hand {#paket-von-hand}

Jedes Release auf GitHub enthält:

- `elager_<version>_amd64.deb` – installieren mit `sudo dpkg -i elager_<version>_amd64.deb`
- `elager-<version>-1.x86_64.rpm`
- `elager-<version>-linux-x86_64.tar.gz` – Programm, README, LICENSE, Changelog, Handbuchseiten (`man/`), Starter und systemd-Dienste (`linux/`)
- `elager-<version>-windows-x86_64-setup.exe` – Installationsprogramm für Windows, und dasselbe Programm als `.zip`
- `elager-cli_<version>_amd64.deb`, `elager-cli-<version>-1.x86_64.rpm`, `elager-cli-<version>-linux-x86_64.tar.gz` – das Arbeitsplatz-Programm `elager-cli` für Linux
- `elager-cli-<version>-windows-x86_64-setup.exe` und `elager-cli-<version>-macos-arm64.tar.gz`/`.zip` – `elager-cli` für Windows und macOS
- `SHA256SUMS` – Prüfsummen aller Dateien

Zwischen zwei Versionen kommen Builds vom Zweig `main` zum Release der aktuellen Version dazu: Paketversion `<version>+git<N>.<hash>` (N Commits nach dem Tag), in den Dateinamen `<version>.git<N>.<hash>`, Prüfsummen in `SHA256SUMS-main`. Sie gelten für apt und dnf als neuer als die Version selbst und älter als die nächste; die Paketquellen bieten deshalb immer den neuesten Stand an. `elager --version` nennt dieselbe Version.

Das Paket `elager` ist der **Server**: `/usr/bin/elager`, System-Dienst `elager-server.service`, nginx-Site, Vorlagen und die Handbuchseiten `elager(1)` und `elager.ini(5)`. Das Paket `elager-cli` ist der **Arbeitsplatz**: `/usr/bin/elager-cli`, Benutzerdienst `elager-cli.service`, Link-Helfer für `elager://` und `elager-cli(1)`. Was wohin gehört, beschreibt das [Handbuch]({{< relref "handbuch/installation.md" >}}).

### Archiv (.tar.gz) {#archiv-tar-gz}

Für Linux-Systeme ohne apt oder dnf:

```sh
tar xzf elager-<version>-linux-x86_64.tar.gz
cd elager-<version>-linux-x86_64
sudo install -m 0755 elager /usr/local/bin/elager
```

Die Handbuchseiten liegen in `man/`, Starter und systemd-Dienste in `linux/`. Die Dienste rufen `/usr/bin/elager` auf; bei `/usr/local/bin` die Zeile `ExecStart` anpassen.

### Download prüfen {#download-pruefen}

Jedes Release hat eine Datei `SHA256SUMS`, die Builds vom Zweig `main` stehen in `SHA256SUMS-main`. Unter Linux im Download-Ordner:

```sh
sha256sum --check --ignore-missing SHA256SUMS
```

Unter Windows in PowerShell die Prüfsumme anzeigen und mit der Zeile in `SHA256SUMS` vergleichen:

```powershell
Get-FileHash .\elager-<version>-windows-x86_64-setup.exe -Algorithm SHA256
```

Die Pakete aus den Paketquellen prüfen apt und dnf selbst über die Signatur.

### Erster Start

```sh
# neben der EleLa.ini starten – die Verbindung kommt aus der INI
elager                      # läuft im Hintergrund, Oberfläche auf http://127.0.0.1:8484
elager -f                   # im Vordergrund (Strg+C beendet)

# oder mit ausdrücklicher Datenbank
elager --db sqlite:///pfad/EleLa.sq3
elager --db 'postgres://user:pass@host/EleLa'

# neue, leere EleLa-kompatible Datenbank
elager new-db Lager.sq3
```

Nie gegen die Produktivdatenbank ausprobieren – erst auf einer Kopie.

### KI anbinden

```sh
claude mcp add --scope user elager -- /usr/bin/elager --mcp --ini /pfad/EleLa.ini
```

Im Netz spricht ElagER MCP über `http://<host>:8484/mcp`.

### Server hinter nginx

Für einen zentralen Server enthält das Debian-Paket den System-Dienst `elager-server.service` unter dem Benutzer `elager`, die Konfiguration in `/etc/elager`, die Daten in `/var/lib/elager` und eine nginx-Site mit HTTPS. Nichts davon wird automatisch eingeschaltet. Auf den Server gehören außerdem `git` (Bibliothek, Projekte, Firmware; das Paket zieht es nicht nach) und `nginx`: `sudo apt install elager git nginx` bzw. `sudo dnf install elager git nginx`.

Ist die Datenbankverbindung in `/etc/elager/elela.ini` eingetragen, einmal die ElagER-Erweiterung einrichten (bei gestopptem Dienst) – ohne sie gibt es keine Benutzer, Sperren, Sitzungen und keinen Papierkorb – und vor dem Freischalten den ersten Administrator anlegen:

```sh
sudo install -d -m 0750 -o elager -g elager /var/lib/elager   # legt sonst erst der erste Dienststart an
sudo -u elager elager --config /etc/elager/elager.ini db install
sudo -u elager elager --config /etc/elager/elager.ini user add anna --role admin
```

Die einzelnen Schritte stehen im [README unter „Server hinter nginx“](https://github.com/Beerlesklopfer/ElageR#server-hinter-nginx).
