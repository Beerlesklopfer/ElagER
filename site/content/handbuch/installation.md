---
title: "Installation und Einrichtung"
linkTitle: "Installation und Einrichtung"
weight: 20
kurz: "Server mit Paket, Konfiguration und nginx, Benutzer und Token, erster Start auf einer EleLa-Datenbank, elager-cli auf den Arbeitsplätzen."
description: "ElagER-Server installieren und einrichten: Pakete, elager.ini, nginx, Benutzer, Token, EleLa-Datenbank; elager-cli auf Linux, Windows und macOS."
---

Dieses Kapitel richtet einen zentralen ElagER-Server hinter nginx ein und danach die Arbeitsplätze. Wer ElagER nur auf dem eigenen Rechner benutzt, braucht nur den Abschnitt [Einzelplatz](#einzelplatz).

> **Nie zuerst auf der Produktivdatenbank ausprobieren.** Erst eine Kopie der Datenbank nehmen, ElagER damit kennenlernen und dann umstellen.

## Unterstützte Linux-Systeme

| System | Pakete | ab |
|---|---|---|
| Debian, Ubuntu | `elager`, `elager-cli` (`.deb`, apt) | Debian 12 (bookworm), Ubuntu 24.04 |
| Fedora, RHEL und Verwandte | `elager`, `elager-cli` (`.rpm`, dnf) | Fedora 37, RHEL/AlmaLinux/Rocky Linux 10 |
| andere Linux-Systeme (x86_64) | `.tar.gz` | glibc 2.36 |

Maßgeblich unter Linux ist die C-Bibliothek: Die Programme werden auf Debian 12 gebaut und brauchen glibc 2.36 oder neuer (`ldd --version` zeigt die eigene). RHEL 9 (glibc 2.34) und Ubuntu 22.04 (2.35) sind deshalb zu alt. Ausnahme: Die Linux-Pakete des Release 0.5.0 wurden versehentlich gegen glibc 2.43 gebaut: Die Pakete lassen sich auf Debian 12/13 und Ubuntu 24.04 nicht installieren (Abhängigkeit `libc6 (>= 2.43)`), das Archiv startet dort mit der Meldung `version 'GLIBC_2.43' not found` nicht; ab 0.5.1 gilt wieder die Tabelle.

## Einzelplatz

Unter Windows das Installationsprogramm `elager-<version>-windows-x86_64-setup.exe` benutzen, unter Linux das Archiv oder das Paket `elager`. Die Schritte stehen auf der Startseite unter [Installation]({{< relref "/_index.md#installation" >}}).

```sh
elager                          # neben der EleLa.ini: im Hintergrund, Oberfläche auf http://127.0.0.1:8484
elager -f                       # im Vordergrund, Strg+C beendet
elager --ini /pfad/EleLa.ini    # EleLa.ini an anderer Stelle
elager --db sqlite:///pfad/EleLa.sq3
elager new-db Lager.sq3         # neue, leere EleLa-kompatible Datenbank
elager status                   # laufende Instanzen
```

ElagER sucht die `EleLa.ini` neben dem Programm, dann im Arbeitsordner. Liegt sie woanders, steht der Pfad in der eigenen Einstellungsdatei `ElageR.ini` unter `[EleLa] Ini=`. Diese Datei liegt unter Linux in `~/.config/elager/ElageR.ini`, unter macOS in `~/Library/Application Support/ElageR/ElageR.ini` und unter Windows in `%APPDATA%\ElageR\ElageR.ini`.

## Download prüfen

Jedes Release auf GitHub enthält neben den Paketen:

- `SHA256SUMS` (bzw. `SHA256SUMS-main` für main-Builds): Prüfsummen aller Dateien des Release,
- einen **Herkunftsnachweis** (Build Provenance, signiert über Sigstore): belegt, dass die Datei von der Release-Pipeline dieses Repositorys aus einem bestimmten Commit gebaut wurde,
- **SBOMs** im CycloneDX-Format: `elager-<version>-sbom-rust.cdx.json` (Server und `elager-cli`), `elager-<version>-sbom-wasm.cdx.json` (Code-Leser der Oberfläche), `elager-<version>-sbom-frontend.cdx.json` (Laufzeitabhängigkeiten der Oberfläche),
- den **Testbericht** der CI: `elager-<version>-testbericht.md` (Zahlen je Testlauf und Datenbank, sicherheitsrelevante Testgruppen) und `elager-<version>-testbericht-junit.tar.gz` (JUnit XML).

```sh
# Prüfsumme (im Ordner mit SHA256SUMS und der Datei)
sha256sum --check --ignore-missing SHA256SUMS
# Herkunft (GitHub CLI)
gh attestation verify elager_<version>_amd64.deb --repo Beerlesklopfer/ElageR
```

Unter Windows: `Get-FileHash elager-<version>-windows-x86_64-setup.exe` und den Wert mit `SHA256SUMS` vergleichen. Die Pakete aus den Paketquellen (apt, dnf) prüft der Paketmanager über die Signatur der Quelle.

**Schwachstellen** bitte nicht als öffentliches Issue melden, sondern vertraulich über GitHub (Security → Report a vulnerability); Ablauf und unterstützte Versionen: [SECURITY.md](https://github.com/Beerlesklopfer/ElageR/blob/development/SECURITY.md). ElagER ist freie Software ohne Geschäftstätigkeit und fällt nach eigener Einschätzung (keine Rechtsberatung) derzeit nicht unter den Cyber Resilience Act; was das ändern würde, steht in [docs/CRA.md](https://github.com/Beerlesklopfer/ElageR/blob/development/docs/CRA.md).

## Server: Paket installieren

Die Paketquellen für Debian/Ubuntu (apt) und Fedora/RHEL (dnf) stehen auf der Startseite: [apt]({{< relref "/_index.md#debian-und-ubuntu-apt" >}}), [dnf]({{< relref "/_index.md#fedora-und-rhel-dnf" >}}). Auf dem Server das Paket `elager` installieren, dazu `git` und `nginx`:

```sh
sudo apt install elager git nginx        # Debian, Ubuntu
sudo dnf install elager git nginx        # Fedora, RHEL
```

`git` braucht ElagER für die Bibliothek, die Projekt-Repositories und die Firmware; fehlt es, bleiben diese Funktionen aus. Das Paket `elager` zieht `git` nicht selbst nach. Mit installiert wird dagegen die Schrift der Rechnungen und Bestellungen, Liberation Sans (`fonts-liberation`, unter Fedora/RHEL `liberation-sans-fonts`); ohne sie erzeugt ElagER weder Rechnungen noch Bestellungen als PDF. Unter Windows und macOS die Dateien `LiberationSans-*.ttf` in einen Ordner legen und ihn unter `[Rechnung] Schriftordner` eintragen. Optional ist KiCad 9 oder neuer (`kicad-cli`) für die 3D-Ansicht und Bilder der Platine.

Das Paket schaltet nichts ein. Es bringt mit:

| Datei | Zweck |
|---|---|
| `/usr/bin/elager` | das Programm |
| `/usr/lib/systemd/system/elager-server.service` | System-Dienst unter dem Benutzer `elager`, startet `elager serve --foreground --no-browser --behind-proxy --config /etc/elager/elager.ini`; lauscht laut Vorlage auf 127.0.0.1:8484 |
| `/usr/lib/sysusers.d/elager.conf` | legt den Systembenutzer `elager` mit Heimatordner `/var/lib/elager` an |
| `/usr/share/elager/nginx/elager.conf` | Vorlage der nginx-Site mit HTTPS, WebSocket, WebDAV und Git. Bei der Erstinstallation legt das Paket sie als `/etc/nginx/sites-available/elager.conf` an, wenn es die Datei dort noch nicht gibt (nicht eingeschaltet). Diese Datei gehört dem Admin: Updates ändern, ersetzen und verschieben sie nie |
| `/usr/share/doc/elager/examples/elager-server.ini` | Vorlage für `/etc/elager/elager.ini` |
| `/usr/share/doc/elager/examples/sudoers-elager` | sudo-Rechte für eine Gruppe `elager-admin` |
| `/usr/sbin/elager-install-deb` | nur `.deb`: installiert selbst gebaute, selbst signierte Pakete `elager` (siehe [Updates]({{< relref "betrieb.md#updates" >}})) |
| `man elager`, `man elager.ini` | Handbuchseiten |

Ein Paket-Update startet einen laufenden Dienst neu.

## Konfiguration

Der Dienst liest zwei Dateien in `/etc/elager`:

- `elager.ini` – die Einstellungen von ElagER (Vorlage: `elager-server.ini`).
- `elela.ini` – die Datenbankverbindung im Format der `EleLa.ini`, Abschnitt `[DB]`.

Beide gehören `root:elager`. Die `elela.ini` hat Modus 0640: Der Dienst liest sie, ändern kann er sie nicht. Die `elager.ini` hat Modus 0660, damit Benutzer das Passwort ihres persönlichen Postfachs selbst setzen können (ElagER schreibt es in den Abschnitt `[Mail.<Kurzname>]`, siehe [Persönliches Postfach]({{< relref "firmendaten.md#mailkonten-einstellungen--mail" >}})); andere Benutzer des Rechners lesen keine der beiden. Das Paket stellt eine vorhandene `elager.ini` einmalig auf `root:elager` 0660 um (Marker `/etc/elager/.elager-ini-schreibbar`); wer sie mit `sudo chmod 0640 /etc/elager/elager.ini` wieder sperrt, behält das – dann trägt ein Administrator die Passwörter von Hand ein, und „Passwort setzen“ meldet, dass die Datei nicht beschreibbar ist. Bearbeitet wird mit `sudoedit`, danach den Dienst neu starten.

```sh
sudo install -m 0660 -o root -g elager /usr/share/doc/elager/examples/elager-server.ini /etc/elager/elager.ini
sudo install -m 0640 -o root -g elager /dev/null /etc/elager/elela.ini
sudoedit /etc/elager/elela.ini      # [DB] Protocol, HostName, Port, Database, User, Password
sudoedit /etc/elager/elager.ini     # Token setzen, Ordner prüfen
```

Eine `elela.ini` für PostgreSQL sieht so aus:

```ini
[DB]
Protocol=postgresql
HostName=db.example.org
Port=5432
Database=EleLa
User=elager
Password=…
```

`Protocol` wählt die Datenbank: Werte, die mit `sqlite` beginnen, wählen SQLite, mit `postgres` PostgreSQL, mit `mysql` oder `mariadb` MySQL/MariaDB. Bei SQLite ist `Database` der Pfad der Datei.

### Die wichtigsten Schlüssel der `elager.ini`

Die Vorlage setzt schon das meiste richtig. Jeden Abschnitt und jeden Schlüssel mit Standardwert, erlaubten Werten, Neustart oder Reload und Beispiel beschreibt die [elager.ini – Referenz]({{< relref "elager-ini.md" >}}) (auch als `man elager.ini`).

| Abschnitt | Schlüssel | Bedeutung |
|---|---|---|
| `[EleLa]` | `Ini` | Pfad der `EleLa.ini` mit der Datenbankverbindung; relativ zur `elager.ini` (Vorlage: `elela.ini`) |
| `[Server]` | `Bind` | Adresse und Port, Standard `127.0.0.1:8484`; hinter nginx so lassen |
| | `Proxy` | `1`: ElagER läuft hinter einem Reverse-Proxy (wie `--behind-proxy`) |
| | `Token` | Zugangsschlüssel für KI-Clients und Skripte, z. B. `openssl rand -hex 24` |
| | `User` | Benutzername für Buchungen ohne Anmeldung (Standard: OS-Benutzer) |
| | `AiUser` | Benutzername für Änderungen über die KI (Standard `KI-Agent`) |
| | `AiReadonly` | `1`: die KI darf nur lesen |
| | `Readonly` | `1`: Datenbank nur lesen |
| | `CliSitzung` | Dauer einer `elager-cli`-Sitzung in Stunden (1–168, Standard 10) |
| | `TlsCert`, `TlsKey` | HTTPS ohne nginx (PEM); hinter nginx nicht nötig |
| `[Dateien]` | `DocRoot` | Ordner, deren Dateien ElagER ausliefern darf (mit `;` getrennt); ohne Eintrag liefert ElagER keine Datei aus |
| | `Handbuch` | Ordner, für den EleLas `($H)` steht (Datenblatt-Pfade aus EleLa) |
| | `ProjektRoot` | Ablage der Projektordner; jeder Ordner direkt darunter wird ein Git-Repository |
| | `DavSchreibbar` | Ordner, in die WebDAV schreiben darf; ohne Eintrag ist WebDAV nur lesbar |
| | `Library` | Ordner der eigenen KiCad-Bibliotheken; ElagER macht daraus ein Git-Repository |
| | `Rechnungen` | Ordner der ausgestellten Rechnungen und versendeten Bestellungen; ohne Eintrag auf dem Server `invoices` neben dem Bibliotheks-Repository (Vorlage: `/var/lib/elager/invoices`), siehe [Verkauf: Rechnungen]({{< relref "rechnungen.md#vor-der-ersten-rechnung" >}}) |
| `[Rechnung]` | `Schriftordner` | Ordner mit Liberation Sans; leer: die Ordner der Pakete `fonts-liberation`/`liberation-sans-fonts` |
| `[Dateien]` | `PathMap` | alte EleLa-Pfade übersetzen, z. B. `\\server\EleLa\Projekte=/var/lib/elager/projects` |
| `[KI <Name>]` | `Typ`, `Url`, `ApiKey`, `Modell`, `CA` | ein KI-Server für den KI-Chat: OpenAI-kompatibel oder mit `Typ=Anthropic` die Claude API; mehrere Modelle als `Modell<N>` mit `Modell<N>.Name` (Anzeigename), `.Kann` (`text,bild,ocr`), `.Rollen` (`chat`, `bild`, `ocr`, `suche`) und bei Claude `.Effort` (`low` … `max`), Einzelheiten in `man elager.ini` |
| `[KI]` | `Standard`, `Suche` | Standard-KI-Server; Adresse einer SearXNG-Suchmaschine |
| `[KI]` | `Belege`, `BelegeServer`, `BelegeModell`, `BelegeSeiten`, `BelegeKontext` | gescannte Eingangsrechnungen per KI lesen (ab Werk aus), Server, Modell, Seiten je Beleg (2), Kontext des Modells (32768 Tokens); gescannte PDFs brauchen `pdftoppm` (Paket poppler-utils, vom Paket empfohlen) |
| `[Mail]` | `Server`, `Port`, `Sicherheit`, `Benutzer`, `Passwort` oder `PasswortDatei`, `Absender`, `Antwort_An` | E-Mail-Versand von Rechnungen und Bestellungen; ohne `Server` über das lokale Relay auf `localhost:25`, siehe [E-Mail-Versand]({{< relref "firmendaten.md#schritt-6-e-mail-versand" >}}) |
| `[Mail]` | `KiBenutzer` | Anmeldename des ElagER-Benutzers, in dessen Namen die KI (MCP), der Token und dieser Rechner Mails senden (sein persönliches Postfach, seine Kontaktdaten als Sachbearbeiter); leer: nur die Postfächer des Betriebs, kein Sachbearbeiter |

Kommandozeile und Umgebungsvariablen (`ELAGER_*`) haben Vorrang vor der Datei. Die Abschnitte `[Mouser]`, `[DigiKey]`, `[Farnell]`, `[TME]` und `[LCSC]` nehmen Zugangsdaten der Distributoren auf; ElagER nutzt bisher die von DigiKey und Mouser (siehe [Händler-Schnittstellen]({{< relref "haendler.md" >}})), die übrigen noch nicht.

**Im Browser ändern.** Die Seite „Einstellungen“ zeigt beide Dateien in den Reitern **ElageR.ini** und **EleLa.ini**. Die `elela.ini` (0640) ist dort gesperrt; die `elager.ini` (0660) lässt sich ändern. Auch dann lässt ElagER hinter nginx im Browser nur die KI-Server, die Websuche (`[KI]`) und die Shop-Zugänge ändern; alles andere, auch `[Mail]` und `[Rechnung]`, bleibt `sudoedit` vorbehalten. Den Ordner `/etc/elager` nicht freigeben: Dort liegt auch der Schlüssel, mit dem `elager-install-deb` Pakete prüft.

**Ohne Neustart.** `elager-cli server reload` (Recht `einstellungen`) liest die Datei neu. Sofort wirkt derzeit nur `[Server] CliSitzung`; `[KI …]`, `[KI] Standard`/`Suche` und `[Mail]` liest der Server ohnehin bei jeder Anfrage bzw. bei jedem Versand. Der Befehl nennt alle Schlüssel, die erst nach einem Neustart gelten.

### Ordner auf dem Server

Der Dienst legt seine Ordner in `/var/lib/elager` an. Die Namen entsprechen den Ordnern einer alten EleLa-Freigabe:

| Ordner | EleLa | Inhalt |
|---|---|---|
| `datasheets` | Bauteile | Datenblätter aus EleLa (`($H)`) |
| `pictures` | Bilder | Bilder |
| `docs` | Doku | Dokumente |
| `devices` | Geräte | Geräteunterlagen |
| `manuals` | Handbuch | Handbücher |
| `library` | Library | Arbeitskopie der eigenen KiCad-Bibliotheken |
| `projects` | Projekte | Projektordner, je einer ein Git-Repository |
| `templates` | Vorlagen | Vorlagen |

Daneben legt ElagER selbst an: `library.git` (Repository der Bibliothek), `firmware/` (ein Repository je Projekt), `releases/` (Dateien an Freigaben) und `invoices/` (ausgestellte Rechnungen, darunter `bestellungen/` mit den versendeten Bestellungen; gesetzlich aufbewahren). Mehr dazu im Kapitel [KiCad]({{< relref "kicad.md#was-wo-liegt" >}}).

Dateien einer alten EleLa-Freigabe kopiert man so hinein und übergibt sie dem Dienst:

```sh
sudo install -d -m 0750 -o elager -g elager /var/lib/elager   # vor dem ersten Dienststart
sudo rsync -a /pfad/zur/freigabe/Bauteile/ /var/lib/elager/datasheets/
sudo chown -R elager:elager /var/lib/elager
```

`PathMap` übersetzt die Pfade, die EleLa in der Datenbank gespeichert hat (etwa `\\server\…` oder `H:\…`), in diese Ordner.

## Datenbank und Erweiterung

Vor dem ersten Start gegen eine echte EleLa-Datenbank:

1. **Sicherung der Datenbank anlegen.** ElagER schreibt dieselben Tabellen wie EleLa.
2. **Verbindung prüfen:**
   ```sh
   sudo install -d -m 0750 -o elager -g elager /var/lib/elager
   sudo -u elager elager --config /etc/elager/elager.ini db info
   ```
   zeigt Verbindung, EleLa-Version und den Stand der ElagER-Erweiterung. Die erste Zeile legt den Heimatordner des Dienstbenutzers an, den sonst erst der erste Start des Dienstes anlegt (`StateDirectory=`); ohne ihn scheitern die Befehle bei SQLite, weil ElagER dort seine Sperrdateien ablegt.
3. **Erweiterung einrichten** (einmal, bei gestopptem Dienst):
   ```sh
   sudo systemctl stop elager-server.service
   sudo -u elager elager --config /etc/elager/elager.ini db install
   ```
   Das legt die `elager_*`-Tabellen an und die Trigger, die `AendDatum`/`IDGUID`/`IDGUIDT` stempeln und das Änderungsprotokoll mit Benutzer schreiben – auch wenn EleLa oder ein anderes Programm ändert. Die EleLa-Tabellen selbst werden nicht verändert. `elager db ddl` zeigt vorher, was ausgeführt wird.

Ohne Erweiterung arbeitet ElagER nur mit den EleLa-Tabellen: Benutzer und Anmeldung, Ordnersperren, Datenblätter in der Datenbank, Etikettendruck, Firmware-Freigaben und Papierkorb fehlen dann.

Spätere Versionen heben eine eingerichtete Erweiterung beim Start selbst an. Starten mehrere ElagER gleichzeitig, wartet jeder, bis der erste fertig ist (höchstens `ELAGER_UPGRADE_WAIT` Sekunden, Standard 120). `elager db uninstall` entfernt die Trigger und Funktionen und den Versionseintrag der Erweiterung. Mit `--purge` löscht es zusätzlich das Änderungsprotokoll (`elager_audit`), die Browser- und Arbeitsplatz-Sitzungen (`elager_session`, `elager_cli_sitzung`) und `elager_meta`. Die Tabellen mit Daten der Benutzer bleiben immer stehen: Datenblätter, Benutzer und Rollen, CAD-Verknüpfungen, Etiketten, Fachraster, Firmware-Freigaben, Freigabe-Dateien und Papierkorb. Ebenso bleiben die Tabellen des Verkaufs mit ihren Sperr-Triggern (Betriebsdaten, Rechnungen, Bestellungen, Nummernkreise): Ausgestellte Belege dürfen nicht verschwinden.

## Benutzer und Token

Vor dem Freischalten im Netz den ersten Administrator anlegen. Das Kennwort fragt der Befehl ohne Echo ab, es wird nie als Argument übergeben:

```sh
sudo -u elager elager --config /etc/elager/elager.ini user add anna --role admin
sudo -u elager elager --config /etc/elager/elager.ini user list
```

Der erste Benutzer wird `admin`, weitere bekommen ohne `--role` die Rolle `lesen`. Weitere Befehle: `user passwd <name>`, `user disable <name>`, `user enable <name>`. Läuft der Dienst schon, führt er den Befehl selbst aus. Benutzer und Rollen lassen sich auch in der Oberfläche verwalten (Einstellungen → Benutzer, Recht `benutzer`).

Kennwörter liegen nur als argon2id-Hash in der Datenbank. Nach mehreren Fehlversuchen bremst ElagER weitere Versuche je Name und Adresse aus.

Den **Token** in `[Server] Token` setzen. Er ist für KI-Clients, Skripte und die VS-Code-Erweiterung gedacht, nicht für Menschen im Browser.

Was sonst zum Betrieb im Netz gehört (kein Zugang aus dem Internet, VPN, HTTPS, Umgang mit dem Token, Sicherung), steht unter [Sicherer Betrieb]({{< relref "betrieb.md#sicherer-betrieb" >}}).

## nginx

```sh
sudoedit /etc/nginx/sites-available/elager.conf      # server_name und Zertifikat
sudo ln -s /etc/nginx/sites-available/elager.conf /etc/nginx/sites-enabled/
# Fedora/RHEL (ohne sites-enabled): sudo ln -s /etc/nginx/sites-available/elager.conf /etc/nginx/conf.d/elager.conf
sudo nginx -t && sudo systemctl reload nginx.service
sudo systemctl enable --now elager-server.service
journalctl -u elager-server                          # Log des Dienstes
```

Neue Blöcke einer neueren Version stehen in der Vorlage `/usr/share/elager/nginx/elager.conf`; vergleichen mit `diff /usr/share/elager/nginx/elager.conf /etc/nginx/sites-available/elager.conf` und von Hand übernehmen.

Die mitgelieferte Site enthält alles, was ElagER braucht. Wer eine eigene Site schreibt, übernimmt diese Punkte:

- **Eigener Hostname, kein Unterpfad.** ElagER prüft, dass die `Origin` des Browsers zum weitergereichten Host passt. Also `https://elager.example.org/`, nicht `https://www.example.org/elager/`, und ohne ausdrücklichen Port aufrufen.
- `proxy_set_header Host $http_host;` und `X-Forwarded-Proto $scheme;` in jedem Block. Ohne `X-Forwarded-Proto: https` gilt die Verbindung als unverschlüsselt: Dann setzt der Browser das Anmelde-Cookie nicht, und WebDAV und Git lehnen Benutzername und Kennwort ab.
- **WebSocket** für die Oberfläche (`/api/ui/ws`) und für MCP (`/mcp/ws`), dazu `proxy_buffering off` und eine Zeitgrenze von 660 s für Fragen an den KI-Chat.
- `location /dav` mit allen WebDAV-Methoden (kein `limit_except`), `client_max_body_size 260m` und `proxy_request_buffering off`.
- `location /git/` mit `client_max_body_size 520m` und `proxy_request_buffering off`. Diesen Block brauchen Bibliothek, Projekte und Firmware; ohne ihn scheitern `git push` und „In KiCad öffnen“ über `elager-cli`.
- Der Block für `/api/projects/<ID>/folder-zip` erlaubt Projekt-ZIPs bis 256 MiB, der für die Dateien an Revisionen und Firmware-Freigaben (`/api/projects/<ID>/revisions/<V>/files`, `…/firmware/releases/<F>/files`) bis 1 GiB je Hochladen, der Rest bis 80 MB.
- Das Zugriffslog ohne Query-Strings: Bild- und Dateilinks tragen einen Lese-Schlüssel als `?token=`.

## Erster Start

Nach `systemctl enable --now elager-server.service` und dem Neuladen von nginx unter `https://elager.example.org/` anmelden. Was zu prüfen ist:

- Die Übersicht zeigt Lagerwert und letzte Buchungen aus der EleLa-Datenbank.
- Unter Einstellungen → Allgemein stehen die Pfade so, wie sie in der `elager.ini` stehen.
- `elager-cli server status` (von einem Arbeitsplatz aus, Recht `einstellungen`) zeigt Version, Datenbank, Sitzungen und den Git-Stand.
- Wer Rechnungen schreiben oder Bestellungen per E-Mail senden will, richtet danach Einstellungen → Betrieb und den E-Mail-Versand ein, siehe [Betrieb und Adressen]({{< relref "firmendaten.md" >}}).

Das Log nennt beim Start alles, was ausgeschaltet bleibt, etwa eine Bibliothek, deren Ordner sich mit anderen Ordnern überschneidet, oder ein fehlendes `git`.

**Nur ein ElagER je Datenbank.** Laufen auf den Arbeitsplätzen noch lokale ElagER-Instanzen gegen dieselbe Datenbank, diese beenden. Seit der Aufteilung in die Pakete `elager` und `elager-cli` bringt kein Paket mehr einen Benutzerdienst für eine lokale Oberfläche mit; wer früher einen eingerichtet hat, schaltet ihn mit `systemctl --user mask --now elager` ab.

**USB-Etikettendrucker am Server** gehen mit dem abgeschotteten Dienst nicht, Netzwerkdrucker und CUPS-Warteschlangen schon. Für USB per `systemctl edit elager-server` `PrivateDevices=no`, `DeviceAllow=char-usb_device rw` und `SupplementaryGroups=lp` setzen.

**sudo für Administratoren ohne Root.** Die Vorlage `sudoers-elager` erlaubt einer Gruppe `elager-admin` genau das Nötige: Dienst starten und stoppen, nginx prüfen und neu laden, selbst signierte `.deb`-Pakete von `elager` installieren, die beiden ini-Dateien mit `sudoedit` bearbeiten.

```sh
sudo groupadd --system elager-admin && sudo usermod -aG elager-admin <benutzer>
sudo install -m 0440 -o root -g root /usr/share/doc/elager/examples/sudoers-elager /etc/sudoers.d/elager
sudo visudo -cf /etc/sudoers.d/elager
```

## Arbeitsplätze: elager-cli

Auf jedem Rechner, auf dem jemand KiCad-Projekte vom Server bearbeitet, wird `elager-cli` installiert. Das Paket `elager` braucht ein Arbeitsplatz nicht.

### Linux

```sh
sudo apt install elager-cli        # oder: sudo dnf install elager-cli
```

Das Paket bringt `/usr/bin/elager-cli`, die Benutzer-Unit `elager-cli.service` (bei der Erstinstallation für alle Benutzer eingeschaltet, startet mit der nächsten Anmeldung) und den Link-Helfer `elager-cli-url.desktop` für `elager://`-Links. Empfohlen sind `libsecret-tools` (Schlüsselbund), `libnotify-bin` (Benachrichtigungen) sowie `gvfs-fuse` und `gvfs-backends` (nur für den älteren WebDAV-Weg). Außerdem braucht `elager-cli` das `git` des Systems.

### Windows

`elager-cli-<version>-windows-x86_64-setup.exe` aus dem [Release](https://github.com/Beerlesklopfer/ElageR/releases/latest) starten. Es installiert ohne Administratorrechte für den angemeldeten Benutzer nach `%LOCALAPPDATA%\Programs\elager-cli`, nimmt den Ordner in den `PATH` auf, trägt die `elager://`-Links ein, auf Wunsch den Autostart des Daemons, und startet ihn. Das Programm ist noch nicht signiert; SmartScreen fragt deshalb nach (siehe [Fehlerbehebung]({{< relref "fehlerbehebung.md#windows-warnt-vor-dem-installationsprogramm" >}})). `git` für Windows muss installiert sein.

Die Deinstallation entfernt Programm, Link-Eintrag und Autostart. Es **bleiben** die Daten in `%LOCALAPPDATA%\elager-cli\` (Bibliothek und Projektkopien, die vielleicht noch nicht hochgeladen sind), die Einstellungen in `%APPDATA%\elager-cli\` und die Sitzung in der Anmeldeinformationsverwaltung. Vorher `elager-cli logout` aufrufen.

### macOS

Das Release enthält `elager-cli-<version>-macos-arm64.tar.gz` (und `.zip`) mit dem App-Bündel `ElageR-Link.app`. Es ist nicht notarisiert, nur ad hoc signiert.

```sh
# nach dem Entpacken
mkdir -p ~/Applications && mv ElageR-Link.app ~/Applications/
xattr -dr com.apple.quarantine ~/Applications/ElageR-Link.app
~/Applications/ElageR-Link.app/Contents/MacOS/elager-cli register-url
~/Applications/ElageR-Link.app/Contents/MacOS/elager-cli autostart on
# für das Terminal (oder in einen anderen Ordner im eigenen PATH)
ln -s ~/Applications/ElageR-Link.app/Contents/MacOS/elager-cli /usr/local/bin/elager-cli
```

`register-url` meldet das Bündel als Öffner von `elager://` an, `autostart on` richtet den Daemon als LaunchAgent ein.

### Anmelden und KiCad einrichten

Auf jedem System gleich:

```sh
elager-cli login --server https://elager.example.org --user lea
elager-cli status                  # Server, Benutzer, gültig bis, Daemon
elager-cli library status          # Bibliothek: geklont? Stand?
elager-cli library setup           # zeigt, was in KiCad eingetragen würde
elager-cli library setup --apply   # … und trägt es ein (KiCad vorher schließen)
```

`login` merkt sich Server und Benutzer; beim nächsten Mal genügt `elager-cli login`. KiCad muss einmal gestartet worden sein, bevor `library setup` seine Einstellungen findet. Was `library setup` genau tut, steht im Kapitel [KiCad]({{< relref "kicad.md#kicad-auf-die-bibliothek-einrichten" >}}).

Eine eigene Zertifizierungsstelle (etwa im Firmennetz) kommt aus dem System oder aus `[Server] CA` in der `elager-cli.ini`; sie gilt auch für die Git-Aufrufe. Die Datei liegt unter Linux in `~/.config/elager-cli/`, unter Windows in `%APPDATA%\elager-cli\` und unter macOS in `~/Library/Application Support/elager-cli/` (siehe [Befehlsreferenz]({{< relref "elager-cli.md#elager-cliini" >}})).
