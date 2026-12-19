---
title: "elager-cli und elager: Referenz"
linkTitle: "Befehlsreferenz"
weight: 80
kurz: "Alle Befehle, Optionen, Umgebungsvariablen, Dateien und Rückgabewerte von elager-cli und dem Server-Programm elager."
description: "Referenz der Befehle von elager-cli (Arbeitsplatz) und elager (Server): Optionen, Dateien, Umgebung, Rückgabewerte."
---

Diese Seite fasst die Hilfe der beiden Programme zusammen. Die vollständige Fassung steht in den Handbuchseiten `elager-cli(1)`, `elager(1)` und `elager.ini(5)`, die die Pakete mitbringen (`man elager-cli`), und in `--help`. Die Hilfe (`--help`) gibt es in der Sprache des Systems (Deutsch, Englisch, Französisch, Spanisch, Portugiesisch). Meldungen der Programme sind deutsch; Fehler beim Aufruf selbst (unbekannte Option, fehlendes Argument) meldet die Befehlszeilen-Bibliothek englisch.

## elager-cli

`elager-cli` läuft auf jedem Arbeitsplatz. Es hat keine Datenbank und spricht nur mit der HTTP-Schnittstelle eines ElagER-Servers.

```text
elager-cli [--server URL] <Befehl>
```

`--server URL` (oder `ELAGER_SERVER`) wählt den Server; ohne Angabe gilt der Server der aktuellen Anmeldung oder `[Server] Url` aus der `elager-cli.ini`.

### Anmeldung

| Befehl | Wirkung |
|---|---|
| `login [-u NAME]` | Am Server anmelden, wie `kinit`. Fragt das Kennwort ohne Echo ab (oder liest eine Zeile von der Standardeingabe) und legt nur eine befristete Sitzung ab, nie das Kennwort. Benutzer: `-u`, sonst der zuletzt benutzte, sonst der Anmeldename am Rechner. Eine Sitzung an einem anderen Server wird vorher beendet. Der Server nimmt die Anmeldung nur über https an (oder vom eigenen Rechner). |
| `status` | Server, Benutzer, Rolle, gültig bis, verlängerbar bis, Ablage des Geheimnisses, Zustand des Daemons – wie `klist`. Rückgabewert 3 ohne gültige Sitzung. |
| `logout` | Sitzung auf dem Server beenden und hier löschen, wie `kdestroy`. |

Die Sitzung gilt so lange, wie `[Server] CliSitzung` in der `elager.ini` des Servers sagt (Standard 10 Stunden). Der Daemon verlängert sie, höchstens bis sieben Tage nach der Anmeldung. Das Geheimnis liegt im Schlüsselbund des Desktops (Secret Service), wenn einer antwortet, sonst in einer Datei mit Modus 0600.

### Daemon und Desktop

| Befehl | Wirkung |
|---|---|
| `daemon` | Den Daemon im Vordergrund ausführen. Unter Linux startet ihn die Benutzer-Unit `elager-cli.service`. Ein zweiter Daemon desselben Benutzers endet sofort mit Rückgabewert 6. Nach einem Paket-Update startet der Daemon das neue Programm von selbst, sobald kein Projekt mehr in KiCad offen ist und nichts mehr abgeglichen oder hochgeladen wird; `open-url` sagt Bescheid, wenn noch ein Daemon einer anderen Version läuft. |
| `autostart [on\|off\|status]` | Daemon bei jeder Anmeldung starten (`on`, startet ihn auch gleich), nicht mehr starten (`off`) oder anzeigen (`status`, Standard). Windows: `HKCU\…\Run`, macOS: LaunchAgent, Linux: `systemctl --user enable --now elager-cli.service`. |
| `register-url [--remove]` | `elager-cli` als Öffner der `elager://`-Links eintragen. Windows: `HKCU\Software\Classes\elager`, macOS: App `ElageR-Link.app` bei LaunchServices, Linux: `xdg-mime` für `elager-cli-url.desktop`. `--remove` entfernt den Eintrag (Windows, macOS). |
| `open-url LINK [--read-only]` | Einen `elager://`-Link öffnen; ruft der Desktop auf, wenn jemand im Browser „In KiCad öffnen“ klickt. Mit `project=<ID>` übernimmt der Daemon: Sperre, Git-Checkout, KiCad, Hochladen. Mit `--read-only` (oder `readonly=1` im Link) eine eigene Kopie ohne Sperre, die nie hochgeladen wird. Angenommen werden nur https-Server, die freigegeben sind. |

### Bibliothek

| Befehl | Wirkung |
|---|---|
| `library clone` | Die Bibliothek des Servers in den Ordner klonen (`[Bibliothek] Ordner`). Macht der Daemon selbst, wenn der Ordner fehlt oder leer ist. |
| `library status` | Ordner, Stand gegenüber dem Server, nicht committete Änderungen, Konflikt. Rückgabewert 1, solange ein Konflikt den Abgleich anhält. |
| `library sync` | Jetzt abgleichen: committen, holen, umsetzen, hochladen. Hebt nach einem von Hand gelösten Konflikt den Stopp auf. |
| `library import ORDNER` | Einen vorhandenen Bibliotheksordner in den Klon kopieren und hochladen. Gibt es eine Datei im Klon schon mit anderem Inhalt, wird nichts kopiert. |
| `library setup [--dry-run\|--apply] [--kicad-version X.Y] [--kicad-closed] [--keep-stale]` | KiCad auf den Klon einrichten: Pfadvariable `ELAGER_LIB` und die Bibliotheken des Klons in `sym-lib-table` und `fp-lib-table`. Ohne `--apply` nur zeigen. `--kicad-closed` bestätigt, dass KiCad nicht läuft, wo `elager-cli` das nicht selbst prüfen kann. `--keep-stale` lässt Einträge stehen, deren Bibliothek es nicht mehr gibt. |
| `library httplib [--dry-run\|--apply] [--kicad-version X.Y] [--kicad-closed]` | Das Lager als KiCad-HTTP-Bibliothek einrichten: `ElagER.kicad_httplib` mit dem eigenen Lese-Schlüssel vom Server holen und als Bibliothek „ElagER“ (Typ HTTP) in `sym-lib-table` eintragen, siehe [KiCad]({{< relref "kicad.md#das-lager-in-kicad-http-bibliothek" >}}). Ohne `--apply` nur zeigen. |

### Projekte

| Befehl | Wirkung |
|---|---|
| `projects status` | Projektkopien dieses Arbeitsplatzes mit Zustand (KiCad offen, nicht hochgeladen, Fehler) und beiseitegelegte Kopien mit Anleitung. |
| `projects push ID` | Die Kopie jetzt hochladen, die Sperre freigeben, die Kopie löschen. |
| `projects discard ID [-y\|--yes] [--force]` | Sperre freigeben und die Kopie samt nicht hochgeladener Änderungen löschen; fragt nach (ohne Terminal nur mit `--yes`). Ohne Kopie: zeigt und löscht die beiseitegelegten Kopien; solche mit nicht hochgeladenen Commits nur mit `--force`. |

`push` und `discard` verweigern, solange KiCad das Projekt noch offen hat.

### Server verwalten

| Befehl | Wirkung |
|---|---|
| `server status` | Version, Laufzeit, Datenbank, Sitzungen, Ordnersperren, Git-Stand von Projekten und Bibliothek. Recht „Einstellungen“. |
| `server reload` | Konfiguration neu lesen: übernimmt, was im Betrieb änderbar ist (derzeit `[Server] CliSitzung`), und nennt Schlüssel, die einen Neustart brauchen. Recht „Einstellungen“. |
| `server unlock ID\|PFAD [--force]` | Sperre eines Projektordners aufheben; eine Zahl ist eine Projekt-ID, sonst ein Pfad unter `/dav/`. Eigene Sperre: Recht „Projekte“, fremde: Recht „Benutzer“. Eine an einem anderen Arbeitsplatz genommene Sperre nur mit `--force`. |

### Umgebung

| Variable | Bedeutung |
|---|---|
| `ELAGER_SERVER` | wie `--server` |
| `ELAGER_CLI_STORE=file` | nie den Schlüsselbund benutzen, nur die Sitzungsdatei |
| `ELAGER_KICAD` | KiCad-Programm für `open-url` |
| `ELAGER_KICAD_CLI` | `kicad-cli`, das nach der installierten KiCad-Version gefragt wird |
| `ELAGER_LIB` | setzt `elager-cli` für das KiCad, das es startet: der Bibliotheksklon |
| `KICAD_CONFIG_HOME` | Basisordner der KiCad-Einstellungen für `library setup` (Standard `~/.config/kicad`) |
| `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME`, `XDG_STATE_HOME`, `XDG_RUNTIME_DIR` | Ordner, siehe unten |

### Dateien (Linux)

| Pfad | Inhalt |
|---|---|
| `~/.config/elager-cli/elager-cli.ini` | Einstellungen (nur gelesen), siehe unten |
| `$XDG_RUNTIME_DIR/elager-cli/` | Sitzungsdatei `session.json` (0600), Socket `daemon.sock`, Sperrdatei `daemon.lock`; ohne `XDG_RUNTIME_DIR` unter `~/.cache/elager-cli/` |
| `~/.local/state/elager-cli/last.json` | letzter Server und Benutzer (kein Geheimnis) |
| `~/.local/state/elager-cli/library-conflict.txt` | Abgleich wegen Konflikt angehalten |
| `~/.local/share/elager-cli/library` | Bibliotheksklon (Standard) |
| `~/.cache/elager-cli/projects/` | Projektkopien, solange KiCad läuft und bis sie hochgeladen sind |
| `/usr/lib/systemd/user/elager-cli.service` | Benutzer-Unit des Daemons; das Paket schaltet sie bei der Erstinstallation für alle Benutzer ein |
| `/usr/share/applications/elager-cli-url.desktop` | Empfänger der `elager://`-Links |

Unter Windows liegen die Einstellungen (`elager-cli.ini`) in `%APPDATA%\elager-cli\`, Sitzung, Bibliothek und Projektkopien in `%LOCALAPPDATA%\elager-cli\`. Unter macOS liegen Einstellungen, letzter Server und Bibliothek in `~/Library/Application Support/elager-cli/`, die Projektkopien in `~/Library/Caches/elager-cli/`.

### elager-cli.ini

```ini
[Server]
Url=https://elager.example.org
; CA=firma-ca.pem          ; CA-Datei für https, relativ zum Ordner der ini

[KiCad]
; Server=elager2.example.org;elager3.example.org:8443   ; weitere Server für open-url

[Bibliothek]
; Ordner=~/.local/share/elager-cli/library
; Automatisch=ja
; Ruhezeit=5        ; Sekunden Ruhe nach dem Speichern bis zum Commit
; Abgleich=180      ; so oft beim Server nachsehen
; Beobachtung=Ereignisse   ; oder Abfrage
; Nachsehen=60      ; auch mit Ereignissen so oft im Ordner nachsehen

[Projekte]
; Erneuern=120      ; Sperre so oft erneuern
; Wiederholen=300   ; gescheitertes Hochladen so oft neu versuchen
; Nachlauf=15       ; nach schnellem Ende des Startprogramms so lange auf KiCad achten
```

Die auskommentierten Werte sind die Standards. Was die Abläufe dahinter tun, beschreibt das [Kapitel KiCad]({{< relref "kicad.md" >}}).

### Rückgabewerte

| Wert | Bedeutung |
|---|---|
| 0 | in Ordnung |
| 1 | Fehler |
| 2 | Aufruf falsch |
| 3 | nicht angemeldet oder Sitzung abgelaufen |
| 4 | keine Berechtigung (Recht fehlt) |
| 5 | Server nicht erreichbar |
| 6 | Daemon läuft bereits |

## elager (Server)

```text
elager [Optionen] [serve | mcp | db … | new-db PFAD | status | user …]
```

Ohne Befehl gilt `serve`.

| Befehl | Wirkung |
|---|---|
| `serve` | Oberfläche, REST-Schnittstelle und MCP starten (Standard). Ohne `-f` im Hintergrund. |
| `mcp` | MCP über stdin/stdout, wie `-m`/`--mcp` |
| `db info` | Verbindung, EleLa-Version und installierte Erweiterung zeigen |
| `db ddl` | DDL der ElagER-Erweiterung ausgeben |
| `db install` | ElagER-Erweiterung installieren |
| `db uninstall [--purge]` | Erweiterung entfernen; `--purge` löscht auch die Audit-Tabelle |
| `new-db PFAD` | eine neue, leere EleLa-kompatible SQLite-Datenbank anlegen |
| `status` | laufende ElagER-Instanzen dieses Benutzers |
| `user add NAME [--role ROLLE]` | Benutzer anlegen; Kennwort vom Terminal oder erste Zeile der Standardeingabe. Standard-Rolle: `admin` für den ersten Benutzer, danach `lesen`. |
| `user passwd NAME` | neues Kennwort; offene Sitzungen enden |
| `user list` | Benutzer mit Rolle, Zustand und letzter Anmeldung |
| `user disable NAME` / `user enable NAME` | Benutzer sperren (Sitzungen enden) / wieder zulassen |

### Optionen

| Option | Umgebung | Bedeutung |
|---|---|---|
| `--config DATEI` | `ELAGER_CONFIG` | eigene Einstellungsdatei (Server-Paket: `/etc/elager/elager.ini`); Kommandozeile und Umgebung gehen vor |
| `--ini DATEI` | `ELAGER_INI` | `EleLa.ini` mit der Datenbankverbindung |
| `--db URL` | `ELAGER_DB_URL` | Datenbank direkt als URL (`sqlite://…`, `postgres://…`, `mysql://…`), geht vor `EleLa.ini` |
| `--readonly` | | Datenbank nur lesend öffnen |
| `--bind ADRESSE` | `ELAGER_BIND` | Adresse und Port (Standard `127.0.0.1:8484`) |
| `--behind-proxy` | `ELAGER_BEHIND_PROXY` | hinter einem Reverse-Proxy: keine Anfrage gilt als lokal |
| `--token TOKEN` | `ELAGER_TOKEN` | Token für `/api`, `/mcp` und `/dav` |
| `--user NAME` | `ELAGER_USER` | Standard-Benutzername für Anfragen aus der Oberfläche (Standard: Benutzer am Rechner) |
| `--ai-user NAME` | `ELAGER_AI_USER` | Benutzername für Änderungen über die KI (Standard `KI-Agent`) |
| `--ai-readonly` | | KI darf nur lesen |
| `--tls-cert PEM`, `--tls-key PEM` | `ELAGER_TLS_CERT`, `ELAGER_TLS_KEY` | selbst HTTPS/WSS sprechen statt HTTP |
| `--doc-root`, `--path-map`, `--manual-dir`, `--project-root`, `--library`, `--dav-writable` | | Ordner und WebDAV, siehe [Installation]({{< relref "installation.md" >}}) |
| `--invoice-dir DIR` | `ELAGER_INVOICE_DIR` | Rechnungsordner (ausgestellte Rechnungen, versendete Bestellungen); wie `[Dateien] Rechnungen` |
| `-m`, `--mcp` | | MCP über stdin/stdout |
| `-f`, `--foreground` | | im Vordergrund laufen (systemd, Container, Fehlersuche) |
| `--log DATEI` | `ELAGER_LOG` | Protokolldatei des Hintergrundservers (Standard `~/.local/state/elager/elager.log`) |
| `--no-browser` | | beim Start keinen Browser öffnen |
| `--ipc-only` | | kein HTTP-Server, nur MCP über IPC für `elager --mcp` |

### Rückgabewerte

| Wert | Bedeutung |
|---|---|
| 0 | Erfolg; bei `serve` läuft der Hintergrundserver und antwortet |
| 1 | Fehler (Datenbank nicht erreichbar, Hintergrundprozess fehlgeschlagen …) |
| 2 | ungültige Kommandozeile |
| 65 | die Datenbank weist dieses ElagER ab: Erweiterung neuer als das Programm, stehen gebliebener Upgrade-Marker, keine EleLa-Datenbank, SQLite-Datei nicht zu öffnen |
| 77 | auf dem Port lauscht ein Programm eines anderen Betriebssystem-Benutzers |
| 78 | keine Datenbank angegeben (keine `EleLa.ini`, kein `--db`) |
| 79 | Datenbank oder Port werden schon von einer anderen ElagER-Instanz dieses Benutzers bedient |

Bei 65, 77, 78 und 79 startet die systemd-Unit nicht neu, und `elager --mcp` versucht keinen neuen Start.
