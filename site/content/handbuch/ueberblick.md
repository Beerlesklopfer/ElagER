---
title: "Überblick und Aufbau"
linkTitle: "Überblick und Aufbau"
weight: 10
kurz: "Was ElagER in welcher Version kann, die Teile und wie sie zusammenspielen, Datenbank, Rollen und Rechte."
description: "Aufbau von ElagER: Versionslinien, Server elager, Datenbank und ElagER-Erweiterung, elager-cli auf den Arbeitsplätzen, Rollen und Rechte."
---

ElagER ist eine **Werkstatt- und Verkaufsverwaltung für Elektrotechnik**: Lager, Bestellungen, KiCad-Projekte und Firmware, dazu seit Version 0.5 Verkauf und Finanzbuchhaltung.

## Versionen

| Version | Inhalt |
|---|---|
| 0.3 | nur das Lager: Lager- und Werkstattverwaltung ohne Verkauf |
| 0.5 | dazu Verkauf und Finanzbuchhaltung: Einstellungen → Betrieb, Angebote, Auftragsbestätigungen, Rechnungen mit E-Rechnung (ZUGFeRD), Versand per E-Mail, Bestellungen per E-Mail an Lieferanten, Eingangsbelege, Bankabgleich, Buchungsjournal, Anlagenverzeichnis, EÜR, DATEV-Export (0.4 wurde nie veröffentlicht) |

Dieses Handbuch beschreibt Version 0.5 (Zweig `development`).

## Die Teile

ElagER besteht aus zwei Programmen und einer Datenbank:

| Teil | Paket | Läuft auf | Aufgabe |
|---|---|---|---|
| `elager` | `elager` | dem Server (oder dem eigenen Rechner) | Web-Oberfläche, REST-Schnittstelle (`/api`), KI-Schnittstelle (`/mcp`), WebDAV (`/dav`), Git (`/git`) |
| `elager-cli` | `elager-cli` | jedem Arbeitsplatz | Anmeldung, Link-Helfer für „In KiCad öffnen“, Abgleich der KiCad-Bibliothek, Projekte per Git holen und hochladen |
| Datenbank | – | SQLite-Datei oder Datenbankserver | dieselbe Datenbank, die EleLa benutzt |

{{< bild src="img/handbuch/architektur.svg" alt="Übersicht: Browser, KI-Client und elager-cli sprechen über nginx mit dem Server elager; elager arbeitet auf der EleLa-Datenbank und hält Projekte, Bibliothek und Firmware als Git-Repositories; EleLa kann parallel auf dieselbe Datenbank zugreifen." text="Die Teile von ElagER im Serverbetrieb. Auf einem Einzelplatz entfallen nginx und elager-cli: Der Browser spricht direkt mit `elager` auf 127.0.0.1:8484." >}}

## Zwei Betriebsarten

**Einzelplatz.** `elager` läuft auf dem eigenen Rechner, lauscht auf `127.0.0.1:8484` und öffnet die Oberfläche im Browser. Eine Anmeldung ist nicht nötig, weil nur dieser Rechner Zugriff hat. „In KiCad öffnen“ startet KiCad direkt. So beginnen die meisten: neben einer vorhandenen `EleLa.ini` starten und loslegen.

**Server.** `elager` läuft als System-Dienst hinter nginx und ist im Netz erreichbar. Dann gilt:

- Browser melden sich mit eigenen ElagER-Benutzern an.
- KI-Clients und Skripte benutzen einen Token (`Authorization: Bearer …`).
- Projektordner, eigene KiCad-Bibliotheken und Firmware liegen als Git-Repositories auf dem Server.
- Auf den Arbeitsplätzen läuft `elager-cli`. Es öffnet Projekte aus dem Browser in einem lokalen KiCad und lädt die Änderungen danach wieder hoch.

Als „im Netz“ gilt ElagER, sobald es nicht auf einer Loopback-Adresse lauscht oder mit `--behind-proxy` (in der Konfiguration `[Server] Proxy=1`) läuft. Hinter nginx kommt zwar jede Anfrage von 127.0.0.1, ElagER behandelt sie aber trotzdem als Anfrage aus dem Netz.

## Der Server `elager`

Ein Programm enthält alles: Datenbankzugriff, REST-Schnittstelle, die Web-Oberfläche (Svelte, im Programm eingebettet), den MCP-Server für KI-Clients, WebDAV für Projektordner und Git über Smart-HTTP. Die Oberfläche spricht Englisch, Deutsch, Französisch, Spanisch und Portugiesisch.

| Adresse | Inhalt |
|---|---|
| `/` | Web-Oberfläche |
| `/api/…` | REST-Schnittstelle der Oberfläche, auch für Skripte |
| `/mcp`, `/mcp/ws` | KI-Schnittstelle (MCP über HTTP bzw. WebSocket) |
| `/dav/…` | freigegebene Ordner per WebDAV |
| `/git/library.git` | eigene KiCad-Bibliotheken |
| `/git/projects/<ID>.git` | Projektordner eines Projekts (Hardware) |
| `/git/projects/<ID>/firmware.git` | Firmware eines Projekts |
| `/camera` | Livebild der Kameras eines Arbeitsplatzes |

**Eine Instanz je Datenbank und je Port.** Ein zweites `elager serve` für dieselbe Datenbank öffnet nur die Oberfläche der laufenden Instanz. Belegt eine andere Instanz den Port, bricht es mit Rückgabewert 79 ab. `elager status` listet die laufenden Instanzen des eigenen Benutzers. Auf einem Server darf deshalb neben dem System-Dienst kein weiteres ElagER dieselbe Datenbank bedienen.

## Die Datenbank

ElagER arbeitet direkt auf dem unveränderten Schema von EleLa V4.2. EleLa kann parallel weiterlaufen.

| Datenbank | ElagER |
|---|---|
| SQLite 3 | ja |
| PostgreSQL | ja |
| MySQL / MariaDB | ja |
| MS SQL Server, Firebird | nein (EleLa kann sie, ElagER weist sie ab) |

Die Verbindung kommt aus dem Abschnitt `[DB]` der `EleLa.ini` (`Protocol`, `HostName`, `Port`, `Database`, `User`, `Password`) oder aus einer Adresse wie `sqlite:///pfad/EleLa.sq3` oder `postgres://user:pass@host/EleLa`.

Was ElagER schreibt, sieht aus, als hätte EleLa es geschrieben: dieselben Tabellen, IDs, `IDGUID`/`IDGUIDT`/`AendDatum`-Stempel und Lagerbuchungen.

### Die ElagER-Erweiterung

Was EleLa nicht kennt, legt ElagER in eigene Tabellen mit dem Präfix `elager_`. Die EleLa-Tabellen bleiben unverändert. Beispiele:

| Tabelle | Inhalt |
|---|---|
| `elager_audit` | Änderungsprotokoll mit Benutzer (über Trigger, auch für Änderungen durch EleLa) |
| `elager_benutzer`, `elager_rolle` | Anmeldung, Rollen und Rechte |
| `elager_cli_sitzung` | Arbeitsplatz-Sitzungen von `elager-cli` (nur ein Hash des Schlüssels) |
| `elager_ordnersperre` | Sperren von Projektordnern (je Linie: Hauptlinie oder Variante) |
| `elager_projektlinie`, `elager_projektversion_linie` | Varianten eines Projekts (Git-Zweige) und welche Revision zu welcher Linie gehört |
| `elager_linienpos` | Stückliste einer Variante (die der Hauptlinie bleibt `projektpos`) |
| `elager_datenblatt` | Datenblätter als Dateien in der Datenbank |
| `elager_drucker`, `elager_medium`, `elager_etikett` | Etikettendrucker, Bänder und Rollen, gespeicherte Etiketten |
| `elager_fachraster`, `elager_kistenart` | Fächer-Raster der Kisten, Kistenvorlagen |
| `elager_firmware_release` | Firmware-Freigaben |
| `elager_release_file` | Dateien an Freigaben (Gerber, Firmware-Images …) |
| `elager_projekt_papierkorb` | gelöschte Projekte |
| `elager_lagerplatz`, `elager_reservekiste` | Höchstmenge und Stammplatz eines Lagerplatzes, Kisten als Reservelager |
| `elager_firma`, `elager_bankkonto`, `elager_konto_zuordnung` | Betriebsdaten mit Versionen, Bankkonten, Kontenzuordnung (Einstellungen → Betrieb) |
| `elager_adr_email` | E-Mail-Adressen einer Adresse je Zweck, mit Ansprechpartner |
| `elager_ust_satz`, `elager_nummernkreis` | USt-Sätze mit Gültigkeit, lückenlose Nummernkreise (`RE`, `GS`, `BE` …) |
| `elager_rechnung`, `elager_rechnungpos`, `elager_rechnung_versand` | Rechnungen mit Positionen und Versandprotokoll; ausgestellte Rechnungen sperrt die Datenbank |
| `elager_bestellung`, `elager_bestellungpos`, `elager_bestellung_versand` | Bestellungen per E-Mail an Lieferanten; versendete sperrt die Datenbank |
| `elager_lieferschein` (mit Positionen) | Lieferscheine: Tabellen angelegt, in der Oberfläche noch nicht benutzt |

Die Erweiterung trägt eine Versionsnummer; das Release 0.5.0 kennt Version 51, der Zweig `development` Version 52. `elager db install` richtet sie einmal ein, danach hebt jeder Start eine ältere Erweiterung von selbst auf den neuesten Stand. Ist die Erweiterung in der Datenbank neuer, als das Programm kennt, startet ElagER nicht und bittet um ein Update. Einzelheiten in [Installation und Einrichtung]({{< relref "installation.md#datenbank-und-erweiterung" >}}).

## Der Arbeitsplatz: `elager-cli`

`elager-cli` hat **keine Datenbank** und liest keine Datenbankeinstellungen. Alles geht über HTTPS zum Server. Das Programm hat zwei Rollen:

- **Befehle:** `login`, `status`, `logout` (wie `kinit`, `klist`, `kdestroy` bei Kerberos), Bibliothek und Projekte verwalten, den Server verwalten, `open-url` für Links aus dem Browser.
- **Daemon:** läuft einmal je Benutzer und Arbeitsplatz im Hintergrund. Er verlängert die Sitzung, gleicht die Bibliothek ab und führt „In KiCad öffnen“ aus: sperren, holen, KiCad starten, nach KiCad committen, hochladen, freigeben.

Die Anmeldung speichert nie das Kennwort, nur ein befristetes Sitzungsgeheimnis: unter Linux im Schlüsselbund des Desktops, unter macOS im Anmelde-Schlüsselbund, unter Windows in der Anmeldeinformationsverwaltung. Die Sitzung gilt standardmäßig 10 Stunden und lässt sich bis 7 Tage nach der Anmeldung verlängern.

Den Ablauf beschreibt das Kapitel [KiCad]({{< relref "kicad.md" >}}), alle Befehle stehen in der [Referenz]({{< relref "elager-cli.md" >}}).

## Anmeldung, Rollen und Rechte

Wer sich wie anmeldet:

| Wer | Wie | Gilt für |
|---|---|---|
| Browser | Benutzername und Kennwort, danach ein Sitzungs-Cookie | Oberfläche und `/api` |
| `elager-cli` | Arbeitsplatz-Sitzung (`elager-cli login`) | `/api`, `/dav`, `/git` |
| KI-Clients, Skripte | Token aus `[Server] Token` | `/api`, `/mcp`, `/dav`, Klonen über `/git` |
| `git`, WebDAV-Einbindung | Benutzername und Kennwort (HTTP Basic, nur über HTTPS) | `/dav`, `/git` |

`/mcp` nimmt nur den Token an, nie ein Cookie. Der Token gehört keinem Benutzer: Er kann deshalb weder eine Projektsperre nehmen noch in ein Projekt- oder Firmware-Repository hochladen.

**Rollen.** Lesen darf jede Rolle. Dazu kommen diese Rechte:

| Recht | erlaubt |
|---|---|
| `bestand` | buchen, Lagerplätze anlegen, umlagern, Kisten |
| `teile` | Bauteile, Varianten, Gehäuse, Adressen, Datenblätter, Bilder |
| `bestellungen` | Bestellungen, Lieferantenangebote, Preise, Bestellungen per E-Mail an Lieferanten |
| `projekte` | Projekte, Stücklisten-Import, Revisionen, CAD-Dateien, Hochladen in Projekt-, Bibliotheks- und Firmware-Repositories |
| `drucken` | Etiketten, Kanban-Karten |
| `einstellungen` | Einstellungen, Drucker, Etikettenmedien, `elager-cli server status/reload`; Einstellungen → Betrieb ändern, der Reiter **Verkauf** (Rechnungen), Bankverbindungen von Adressen |
| `benutzer` | Benutzer und Rollen, außerdem alles, was einer Übernahme des Servers gleichkäme (Token, Datenbankverbindung, freigegebene Ordner, KI-Server) |
| `mail` | die Mail-App: alle Mailkonten lesen, Mails schreiben, verschieben und löschen (Kapitel [Mail]({{< relref "mail.md" >}})) |

Mitgeliefert sind diese Rollen; weitere lassen sich anlegen:

| Rolle | Rechte |
|---|---|
| `admin` | alle |
| `lager` | `bestand`, `teile`, `drucken` |
| `entwickler` | `projekte`, `teile`, `drucken` |
| `buchhaltung` | `bestellungen` (ohne `einstellungen`, also ohne den Reiter Verkauf) |
| `lesen` | nur lesen |

Es muss immer einen aktiven Benutzer mit dem Recht `benutzer` geben. Den letzten kann man deshalb weder sperren noch herabstufen.

## Offenes Netz ohne Token

Solange es **keinen Benutzer und keinen Token** gibt, ist ein Server im Netz offen: Jeder, den nginx durchlässt, kann lesen und buchen. Das Log warnt davor. Einiges sperrt ElagER in diesem Zustand trotzdem:

- WebDAV schreibt nie anonym.
- Bibliothek, Projekt- und Firmware-Repositories gibt der Server nicht heraus.
- Wissen und Projekt-Wiki lassen sich nicht ändern, weder über die Oberfläche noch über MCP.
- Datenblätter lassen sich nicht von Adressen herunterladen, Dateien nicht an Freigaben hängen, Projekte nicht löschen.
- E-Mails (Rechnungen, Zahlungserinnerungen, Bestellungen) lassen sich nicht versenden.

Sobald es einen Benutzer gibt (auch einen gesperrten), zeigt die Oberfläche ohne Token die Anmeldeseite. Deshalb vor dem Freischalten den ersten Administrator anlegen, siehe [Installation]({{< relref "installation.md#benutzer-und-token" >}}).

Fremde Webseiten haben grundsätzlich keinen Zugriff: `/api`, `/mcp` und `/dav` lehnen Anfragen mit fremder `Origin` ab. Ein ElagER auf 127.0.0.1 nimmt außerdem nur Loopback-Namen als Host an (Schutz vor DNS-Rebinding).
