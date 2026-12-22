---
title: "elager.ini – Referenz"
linkTitle: "elager.ini – Referenz"
weight: 85
kurz: "Jeder Abschnitt und jeder Schlüssel der elager.ini: Bedeutung, Standard, erlaubte Werte, welches Programm ihn liest, wann eine Änderung wirkt, Beispiel."
description: "Referenz der Einstellungsdatei elager.ini (ElageR.ini) von ElagER: Speicherort, Format, Vorrang von Kommandozeile und Umgebung, Neustart oder Reload, Geheimnisse und Dateirechte, alle Abschnitte und Schlüssel mit Standardwert und Beispiel, dazu [DB] der EleLa.ini."
---

<!-- Erzeugt aus docs/ini/elager-ini.toml – nicht von Hand ändern. Neu erzeugen: ELAGER_INIDOC_WRITE=1 cargo test --locked --bin elager inidoc -->

Diese Seite beschreibt jeden Abschnitt und jeden Schlüssel der `elager.ini`. Dieselben Angaben stehen in der Handbuchseite `man elager.ini` (deutsch und englisch); beide entstehen aus einer Quelle im Quelltext (`docs/ini/elager-ini.toml`), und ein Test prüft, dass jeder Schlüssel, den das Programm liest, hier steht.

## Übersicht {#uebersicht}

| Abschnitt | Schlüssel | Typ | Standard | Liest | Wirksam |
|---|---|---|---|---|---|
| `[EleLa]` | [`Ini`](#elela-ini) | Datei | – | elager | Neustart |
| `[Server]` | [`Bind`](#server-bind) | Adresse | `127.0.0.1:8484` | elager | Neustart |
| `[Server]` | [`User`](#server-user) | Benutzername | – | elager | Neustart |
| `[Server]` | [`AiUser`](#server-aiuser) | Benutzername | `KI-Agent` | elager | Neustart |
| `[Server]` | [`AiReadonly`](#server-aireadonly) | Schalter | `0` | elager | Neustart |
| `[Server]` | [`Readonly`](#server-readonly) | Schalter | `0` | elager | Neustart |
| `[Server]` | [`Proxy`](#server-proxy) | Schalter | `0` | elager | Neustart |
| `[Server]` | [`Token`](#server-token) | Text, geheim | – | elager | Neustart |
| `[Server]` | [`TlsCert`](#server-tlscert) | Datei | – | elager | Neustart |
| `[Server]` | [`TlsKey`](#server-tlskey) | Datei | – | elager | Neustart |
| `[Server]` | [`CliSitzung`](#server-clisitzung) | ganze Zahl | `10` | elager | Reload |
| `[Dateien]` | [`DocRoot`](#dateien-docroot) | Liste von Ordnern | – | elager | Neustart |
| `[Dateien]` | [`DavSchreibbar`](#dateien-davschreibbar) | Liste von Ordnern | – | elager | Neustart |
| `[Dateien]` | [`PathMap`](#dateien-pathmap) | Liste | – | elager | Neustart |
| `[Dateien]` | [`Handbuch`](#dateien-handbuch) | Ordner | – | elager | Neustart |
| `[Dateien]` | [`ProjektRoot`](#dateien-projektroot) | Ordner | – | elager | Neustart |
| `[Dateien]` | [`Library`](#dateien-library) | Ordner | – | elager | Neustart |
| `[Dateien]` | [`Rechnungen`](#dateien-rechnungen) | Ordner | – | elager | Neustart |
| `[Backup]` | [`Ordner`](#backup-ordner) | Ordner | – | elager | Aufruf |
| `[Rechnung]` | [`Schriftordner`](#rechnung-schriftordner) | Ordner | – | elager | Neustart |
| `[Mail]` | [`Server`](#mail-server) | Text | – | elager | sofort |
| `[Mail]` | [`Port`](#mail-port) | Port | – | elager | sofort |
| `[Mail]` | [`Sicherheit`](#mail-sicherheit) | Auswahl | `starttls` | elager | sofort |
| `[Mail]` | [`Benutzer`](#mail-benutzer) | Text | – | elager | sofort |
| `[Mail]` | [`Passwort`](#mail-passwort) | Text, geheim | – | elager | sofort |
| `[Mail]` | [`PasswortDatei`](#mail-passwortdatei) | Datei | – | elager | sofort |
| `[Mail]` | [`Absender`](#mail-absender) | E-Mail-Adresse | – | elager | sofort |
| `[Mail]` | [`Antwort_An`](#mail-antwort-an) | E-Mail-Adresse | – | elager | sofort |
| `[Mail]` | [`KiBenutzer`](#mail-kibenutzer) | Benutzername | – | elager | sofort |
| `[Mail]` | [`Antwortabruf`](#mail-antwortabruf) | ganze Zahl | `5` | elager | sofort |
| `[Mail.<Kurzname>]` | [`Server`](#mail-kurzname-server) | Text | – | elager | sofort |
| `[Mail.<Kurzname>]` | [`Port`](#mail-kurzname-port) | Port | – | elager | sofort |
| `[Mail.<Kurzname>]` | [`TLS`](#mail-kurzname-tls) | Auswahl | – | elager | sofort |
| `[Mail.<Kurzname>]` | [`IMAPServer`](#mail-kurzname-imapserver) | Text | – | elager | sofort |
| `[Mail.<Kurzname>]` | [`IMAPPort`](#mail-kurzname-imapport) | Port | – | elager | sofort |
| `[Mail.<Kurzname>]` | [`IMAPTLS`](#mail-kurzname-imaptls) | Auswahl | – | elager | sofort |
| `[Mail.<Kurzname>]` | [`Passwort`](#mail-kurzname-passwort) | Text, geheim | – | elager | sofort |
| `[Mail.<Kurzname>]` | [`PasswortDatei`](#mail-kurzname-passwortdatei) | Datei | – | elager | sofort |
| `[Mail.<Kurzname>]` | [`CA`](#mail-kurzname-ca) | Datei | – | elager | sofort |
| `[KiCad]` | [`Server`](#kicad-server) | Liste von Servernamen | – | elager, elager-cli | Aufruf |
| `[KiCad]` | [`HttpIntern`](#kicad-httpintern) | Schalter | `0` | elager | sofort |
| `[KI]` | [`Standard`](#ki-standard) | Name | – | elager | sofort |
| `[KI]` | [`Suche`](#ki-suche) | URL | – | elager | sofort |
| `[KI]` | [`Belege`](#ki-belege) | Schalter | `0` | elager | sofort |
| `[KI]` | [`BelegeServer`](#ki-belegeserver) | Name | – | elager | sofort |
| `[KI]` | [`BelegeModell`](#ki-belegemodell) | Modellkennung | – | elager | sofort |
| `[KI]` | [`BelegeSeiten`](#ki-belegeseiten) | ganze Zahl | `2` | elager | sofort |
| `[KI]` | [`BelegeKontext`](#ki-belegekontext) | ganze Zahl | `32768` | elager | sofort |
| `[KI]` | [`ChatTage`](#ki-chattage) | ganze Zahl | `30` | elager | sofort |
| `[KI]` | [`ChatDatei`](#ki-chatdatei) | Datei | – | elager | Neustart |
| `[KI]` | [`Monatslimit`](#ki-monatslimit) | Text | – | elager | sofort |
| `[KI]` | [`AdminKey`](#ki-adminkey) | Text, geheim | – | elager | sofort |
| `[KI <Name>]` | [`Typ`](#ki-name-typ) | Auswahl | – | elager | sofort |
| `[KI <Name>]` | [`Url`](#ki-name-url) | URL | – | elager | sofort |
| `[KI <Name>]` | [`ApiKey`](#ki-name-apikey) | Text, geheim | – | elager | sofort |
| `[KI <Name>]` | [`CA`](#ki-name-ca) | Datei | – | elager | sofort |
| `[KI <Name>]` | [`Modell<N>`](#ki-name-modell-n) | Modellkennung | – | elager | sofort |
| `[KI <Name>]` | [`Modell<N>.Name`](#ki-name-modell-n-name) | Text | – | elager | sofort |
| `[KI <Name>]` | [`Modell<N>.Kann`](#ki-name-modell-n-kann) | Liste | – | elager | sofort |
| `[KI <Name>]` | [`Modell<N>.Rollen`](#ki-name-modell-n-rollen) | Liste | – | elager | sofort |
| `[KI <Name>]` | [`Modell<N>.Effort`](#ki-name-modell-n-effort) | Auswahl | – | elager | sofort |
| `[KI <Name>]` | [`Modell`](#ki-name-modell) | Modellkennung | – | elager | sofort |
| `[Mouser]` | [`ApiKey`](#mouser-apikey) | Text, geheim | – | elager | sofort |
| `[Mouser]` | [`Tageslimit`](#mouser-tageslimit) | ganze Zahl | `1000` | elager | sofort |
| `[Mouser]` | [`Abgleich`](#mouser-abgleich) | Schalter | `0` | elager | sofort |
| `[Mouser]` | [`AbgleichStunde`](#mouser-abgleichstunde) | ganze Zahl | `3` | elager | sofort |
| `[Mouser]` | [`AbgleichMax`](#mouser-abgleichmax) | ganze Zahl | `200` | elager | sofort |
| `[DigiKey]` | [`ClientId`](#digikey-clientid) | Text | – | elager | sofort |
| `[DigiKey]` | [`ClientSecret`](#digikey-clientsecret) | Text, geheim | – | elager | sofort |
| `[DigiKey]` | [`Sandbox`](#digikey-sandbox) | Schalter | `0` | elager | sofort |
| `[DigiKey]` | [`Tageslimit`](#digikey-tageslimit) | ganze Zahl | `1000` | elager | sofort |
| `[DigiKey]` | [`Abgleich`](#digikey-abgleich) | Schalter | `0` | elager | sofort |
| `[DigiKey]` | [`AbgleichStunde`](#digikey-abgleichstunde) | ganze Zahl | `3` | elager | sofort |
| `[DigiKey]` | [`AbgleichMax`](#digikey-abgleichmax) | ganze Zahl | `200` | elager | sofort |
| `[Farnell]` | [`ApiKey`](#farnell-apikey) | Text, geheim | – | – | – |
| `[Farnell]` | [`Store`](#farnell-store) | Text | `de.farnell.com` | – | – |
| `[TME]` | [`Token`](#tme-token) | Text, geheim | – | – | – |
| `[TME]` | [`Secret`](#tme-secret) | Text, geheim | – | – | – |
| `[LCSC]` | [`Key`](#lcsc-key) | Text, geheim | – | – | – |
| `[LCSC]` | [`Secret`](#lcsc-secret) | Text, geheim | – | – | – |
| `[DB]` (EleLa.ini) | [`Protocol`](#db-protocol) | Auswahl | `sqlite-3` | elager | Neustart |
| `[DB]` (EleLa.ini) | [`HostName`](#db-hostname) | Text | `localhost` | elager | Neustart |
| `[DB]` (EleLa.ini) | [`Port`](#db-port) | Port | – | elager | Neustart |
| `[DB]` (EleLa.ini) | [`Database`](#db-database) | Text | `EleLa.sq3` | elager | Neustart |
| `[DB]` (EleLa.ini) | [`User`](#db-user) | Text | – | elager | Neustart |
| `[DB]` (EleLa.ini) | [`Password`](#db-password) | Text, geheim | – | elager | Neustart |

## Speicherort {#speicherort}

Die `elager.ini` enthält die Einstellungen von ElagER, die nicht zu EleLa gehören: wo die `EleLa.ini` mit der Datenbankverbindung liegt, wie der Server lauscht, welche Ordner er ausliefern darf, Mailversand, KI-Server und Zugangsdaten. Die Datei ist optional; fehlt sie, gelten die Standardwerte unten.

`elager` nimmt die erste dieser Dateien:

1. die mit `--config` oder der Umgebungsvariablen `ELAGER_CONFIG` genannte Datei. Das Server-Paket startet den Dienst mit `--config /etc/elager/elager.ini`. Eine so genannte Datei muss existieren, sonst startet `elager` nicht (ohne sie fehlten Token, Datenbank und Ordner);
2. `ElageR.ini` im Ordner des Programms `elager`, wenn sie dort liegt (portable Installation wie bei EleLa);
3. die Datei im Konfigurationsordner des Benutzers: `$XDG_CONFIG_HOME/elager/ElageR.ini` (Standard `~/.config/elager/ElageR.ini`) unter Linux und anderen Unix-Systemen, `~/Library/Application Support/ElageR/ElageR.ini` unter macOS, `%APPDATA%\ElageR\ElageR.ini` unter Windows.

Der Dateiname ohne `--config` ist also `ElageR.ini`; auf einem Server heißt die Datei nach der Vorlage `/etc/elager/elager.ini`. Diese Seite schreibt durchgehend `elager.ini` und meint beide.

Relative Pfade in `[EleLa] Ini`, in den Ordnern von `[Dateien]` und in `[Server]` (`TlsCert`, `TlsKey`) gelten vom Ordner der `elager.ini` aus, sodass sich eine portable Installation als Ganzes verschieben lässt. Ausnahme in `[Dateien]`: die Einträge von [`[Dateien] PathMap`](#dateien-pathmap) (Ziele wie Quellen) nimmt ElagER so, wie sie dastehen. Alle anderen Pfade (`[Rechnung] Schriftordner`, `[Backup] Ordner`, `CA`, `PasswortDatei`) nimmt ElagER ebenfalls so, wie sie dastehen: relativ zum Arbeitsordner des Prozesses. Dort am besten absolute Pfade eintragen.

`elager-cli`, das Programm der Arbeitsplätze, hat eine eigene Datei `elager-cli.ini` (`[Server] Url`, `[Bibliothek]`, `[Projekte]`, `[KiCad] Server`), beschrieben in `man elager-cli` und im Kapitel [elager-cli]({{< relref "elager-cli.md" >}}). Aus der `elager.ini` liest es nur [`[KiCad] Server`](#kicad-server) einer früheren lokalen Installation.

## Format {#format}

Eine klassische INI-Datei:

- Zeilen `[Abschnitt]` beginnen einen Abschnitt, Zeilen `Schlüssel=Wert` setzen einen Wert. Groß-/Kleinschreibung der Abschnitts- und Schlüsselnamen zählt nicht.
- Zeilen, die mit `;` oder `#` beginnen, sind Kommentare; Leerzeilen zählen nicht. Ein Kommentar hinter einem Wert ist Teil des Wertes – außer bei den Bindungszeilen von `[Mail.<Kurzname>]` (`Server`, `Port`, `TLS`, `IMAPServer`, `IMAPPort`, `IMAPTLS`, `CA`).
- Steht ein Schlüssel in einem Abschnitt mehrmals, gilt das erste Vorkommen (wie bei EleLa).
- Leerzeichen am Anfang und Ende eines Wertes fallen weg; ein leerer Wert gilt als nicht gesetzt, es gilt der Standardwert.
- Schalter sind an mit `1`, `true` oder `yes` (Groß-/Kleinschreibung egal), alles andere ist aus. Die Einstellungsseite schreibt `0` und `1`.
- Listen trennt `;`.
- Die Datei wird als UTF-8 (mit oder ohne Byte Order Mark) gelesen, ist sie kein gültiges UTF-8, als Windows-1252. Beim Speichern aus der Oberfläche bleiben Kodierung, Byte Order Mark, Zeilenenden, Kommentare, Reihenfolge und unbekannte Einträge erhalten.

## Vorrang {#vorrang}

Für jede Einstellung gilt die erste Quelle, die einen Wert liefert:

1. die Option auf der Kommandozeile von `elager`,
2. die zugehörige Umgebungsvariable `ELAGER_*`,
3. die `elager.ini`,
4. der eingebaute Standardwert.

Ausnahmen:

- `Readonly`, `AiReadonly` und `Proxy` in `[Server]` lassen sich nur einschalten: Sie sind an, wenn die Kommandozeile (bzw. Umgebung) oder die Datei es verlangt.
- `DocRoot`, `PathMap` und `DavSchreibbar` sind Listen: Steht die Option (`--doc-root`, `--path-map`, `--dav-writable`) einmal auf der Kommandozeile, gilt die Liste aus der Datei gar nicht, sie wird nicht zusammengeführt.
- `[EleLa] Ini` gilt nicht, wenn die Datenbank mit `--db` (bzw. `ELAGER_DB_URL`) angegeben ist.

Bei jedem Schlüssel unten steht, welche Option und welche Umgebungsvariable zu ihm gehören.

## Wann eine Änderung wirkt {#wirksam}

Bei jedem Schlüssel steht unter **Wirksam**, wann eine Änderung gilt:

- **Neustart:** ElagER liest den Wert beim Start und baut ihn in den laufenden Server ein (Adresse, Token, Ordner, Datenbank). Nach der Änderung den Dienst neu starten (`sudo systemctl restart elager-server` bzw. `elager stop` und neu starten).
- **Reload:** `elager-cli server reload` (REST `POST /api/admin/reload`, Recht `einstellungen`) übernimmt den Wert ohne Neustart. Derzeit gilt das nur für [`[Server] CliSitzung`](#server-clisitzung).
- **Sofort:** ElagER liest den Wert bei jeder Verwendung neu (jede Anfrage, jeder Versand, jeder Abruf).
- **Beim Aufruf:** gilt für den Befehl, der ihn liest (`elager db backup`, der Link-Helfer).

`elager-cli server reload` vergleicht außerdem die Startwerte der Schlüssel aus `[EleLa]`, `[Server]`, `[Dateien]` und `[Rechnung]`, die das Formular der Einstellungsseite kennt, und von `[DB]` der `EleLa.ini` mit der Datei und nennt jeden, der sich seit dem Start geändert hat und einen Neustart braucht – Geheimnisse nur mit Namen. Schlüssel außerhalb des Formulars ([`[Server] TlsCert`](#server-tlscert), [`[Server] TlsKey`](#server-tlskey)) meldet er nie, obwohl auch sie einen Neustart brauchen. Bei welchen Schlüsseln die Meldung kommt, steht bei **Wirksam** („Reload meldet die Änderung“).

## Geheimnisse und Dateirechte {#geheimnisse}

Die Datei enthält Geheimnisse: [`[Server] Token`](#server-token), Passwörter ([`[Mail] Passwort`](#mail-passwort), [`[Mail.<Kurzname>] Passwort`](#mail-kurzname-passwort)), API-Schlüssel der KI-Server ([`[KI <Name>] ApiKey`](#ki-name-apikey)) und der Distributoren. Bei jedem solchen Schlüssel steht **Geheimnis: ja**.

- **Einzelplatz:** Eine neue `ElageR.ini` legt die Einstellungsseite nur für den Besitzer lesbar und schreibbar an (Modus 0600).
- **Server-Paket:** `/etc/elager/elager.ini` gehört `root:elager` mit Modus 0660, damit ElagER das Passwort eines persönlichen Postfachs selbst eintragen kann („Mein Postfach“); wer das nicht will, setzt 0640 und trägt Passwörter selbst ein. Den Ordner `/etc/elager` nie freigeben. Bearbeiten mit `sudoedit /etc/elager/elager.ini` (siehe [Installation]({{< relref "installation.md#konfiguration" >}})).
- Statt eines Passworts im Klartext kann bei `[Mail]` und `[Mail.<Kurzname>]` eine `PasswortDatei` stehen (z. B. `root:elager`, 0640).
- Die Einstellungsseite schickt Geheimnisse nie an den Browser; sie zeigt nur, ob sie gesetzt sind. Das gilt auch für unbekannte Schlüssel, deren Name `pass`, `secret`, `token`, `apikey`, `api_key` oder `key` enthält. Ein leeres Feld behält das gespeicherte Geheimnis; nur „Entfernen“ löscht es.
- Echte Werte gehören nie in Beispiele, Tickets oder Chats. Die Beispiele auf dieser Seite enthalten keine.

## Bearbeiten über die Einstellungsseite {#einstellungsseite}

Die Seite **Einstellungen** der Oberfläche zeigt die `elager.ini` (Reiter **ElageR.ini**) und die `EleLa.ini`:

- Jeder bekannte Schlüssel erscheint als Feld mit seinem Standardwert; Schlüssel, die das Formular nicht kennt (etwa [`[Server] TlsCert`](#server-tlscert), [`[Mail] Antwortabruf`](#mail-antwortabruf), `[Mail.<Kurzname>]`), erscheinen als einfache Zeilen und bleiben erhalten.
- Jedes Ordner- und Dateifeld hat einen Auswahlknopf, der die Ordner des Rechners zeigt, auf dem ElagER läuft (nur lokal oder mit Token).
- Beim Speichern schreibt die Seite in die `elager.ini` auch die Standardwerte aller Schlüssel, die einen haben und fehlen, damit die wirksamen Werte in der Datei zu sehen sind. Ein bekannter Schlüssel, der leer gespeichert wird, verschwindet aus der Datei.
- Hat jemand die Datei inzwischen geändert, lehnt die Seite das Speichern ab: neu laden und noch einmal. Die vorige Fassung bleibt als `ElageR.ini.bak` bzw. `elager.ini.bak` daneben. Ist nur die Datei, nicht ihr Ordner schreibbar (Server-Paket: `/etc/elager` gehört root), schreibt ElagER die Datei an Ort und Stelle und legt die vorige Fassung mit Zeitstempel (`<Name>.<Kennung>.<UTC-Zeit>.bak`, Modus 0600) in den Sicherungsordner: beim Server-Paket unter Linux `/var/backups/elager/ini` (legt das Paket an, `elager:elager`, 0700; genommen, wenn der Ordner existiert und ElagER dort schreiben darf), sonst der Ordner `backup` neben der Logdatei (Linux `~/.local/state/elager/backup`). Je Datei bleiben die letzten 10 Fassungen, ältere löscht ElagER. Liegt der Sicherungsordner in einem freigegebenen Ordner ([`[Dateien] DocRoot`](#dateien-docroot)), speichert die Seite nicht und meldet das: eine Kopie mit Zugangsdaten gehört nie in die Ablage. Beim Eintragen eines Passworts entsteht keine Kopie.
- Speichern braucht das Recht `benutzer`; nur die Distributor-Abschnitte (`[Mouser]`, `[DigiKey]`, `[Farnell]`, `[TME]`, `[LCSC]`) genügen mit `einstellungen`.
- Hinter einem Reverse-Proxy (Server-Paket, [`[Server] Proxy`](#server-proxy)) ändert der Browser nur `[KI]`, die `[KI <Name>]`-Abschnitte und die Distributor-Abschnitte; alles andere bleibt `sudoedit` vorbehalten.
- Passwörter der Mailkonten (`[Mail.<Kurzname>] Passwort`/`PasswortDatei`) nimmt die Seite nie an; das eigene Postfachpasswort setzt „Mein Postfach“.
- Mit `elager --readonly` gestartet ist die Seite gesperrt.

## `[EleLa]` {#abschnitt-elela}

Wo die `EleLa.ini` mit der Datenbankverbindung liegt.

### `Ini` {#elela-ini}

- **Typ:** Datei
- **Standard:** leer: `EleLa.ini` neben dem Programm, dann im Arbeitsordner
- **Werte:** Pfad einer `EleLa.ini`; relativ zur `elager.ini`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--ini`, Umgebung `ELAGER_INI` (gehen der Datei vor)
- **Siehe auch:** [`[DB] Protocol`](#db-protocol), Handbuch: [Installation und Einrichtung]({{< relref "installation.md#konfiguration" >}})

Pfad der `EleLa.ini`, aus der ElagER die Datenbankverbindung liest (Abschnitt `[DB]`). Gilt nicht, wenn die Datenbank mit `--db` angegeben ist.

```ini
[EleLa]
Ini=elela.ini
```

## `[Server]` {#abschnitt-server}

Wie der Server lauscht, wer zugreifen darf und unter welchem Namen Änderungen eingetragen werden.

### `Bind` {#server-bind}

- **Typ:** Adresse
- **Standard:** `127.0.0.1:8484`
- **Werte:** `IP:Port`, IPv6 als `[::1]:8484`; keine Hostnamen
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--bind`, Umgebung `ELAGER_BIND` (gehen der Datei vor)
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `Bind=127.0.0.1:8484`, wenn der Schlüssel fehlt.
- **Siehe auch:** [`[Server] Token`](#server-token), [`[Server] Proxy`](#server-proxy)

Adresse und Port, auf denen der Server lauscht. `0.0.0.0:8484` macht ElagER aus dem Netz erreichbar; dann [`[Server] Token`](#server-token) setzen oder Benutzer mit Anmeldung anlegen und für TLS sorgen – [`[Server] TlsCert`](#server-tlscert)/[`[Server] TlsKey`](#server-tlskey) oder ein Reverse-Proxy mit TLS davor –, sonst gehen Token und Daten unverschlüsselt durchs Netz (ElagER warnt beim Start). Hinter nginx `127.0.0.1:8484` lassen. Eine Adresse, die sich nicht lesen lässt, verhindert den Start.

```ini
[Server]
Bind=0.0.0.0:8484
```

### `User` {#server-user}

- **Typ:** Benutzername
- **Standard:** der Benutzer des Betriebssystems
- **Werte:** Benutzername
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--user`, Umgebung `ELAGER_USER` (gehen der Datei vor)
- **Siehe auch:** [`[Server] AiUser`](#server-aiuser)

Standard-Benutzername, den ElagER bei Änderungen über die Oberfläche einträgt (wie `--user`).

```ini
[Server]
User=werkstatt
```

### `AiUser` {#server-aiuser}

- **Typ:** Benutzername
- **Standard:** `KI-Agent`
- **Werte:** Benutzername
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--ai-user`, Umgebung `ELAGER_AI_USER` (gehen der Datei vor)
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `AiUser=KI-Agent`, wenn der Schlüssel fehlt.
- **Siehe auch:** [`[Server] AiReadonly`](#server-aireadonly), [`[Mail] KiBenutzer`](#mail-kibenutzer), Handbuch: [KI-Schnittstelle (MCP)]({{< relref "ki-mcp.md" >}})

Benutzername, den ElagER bei Änderungen über die KI-Schnittstelle (MCP) einträgt – im Server (`serve`) und im MCP-Server auf stdio (`elager mcp`, `elager --mcp`). In wessen Namen die KI Mails sendet, regelt [`[Mail] KiBenutzer`](#mail-kibenutzer).

```ini
[Server]
AiUser=KI-Agent
```

### `AiReadonly` {#server-aireadonly}

- **Typ:** Schalter
- **Standard:** `0`
- **Werte:** `0` oder `1`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--ai-readonly` (gehen der Datei vor)
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `AiReadonly=0`, wenn der Schlüssel fehlt.
- **Siehe auch:** [`[Server] AiUser`](#server-aiuser), [`[Server] Readonly`](#server-readonly)

Die KI-Schnittstelle darf nur lesen: Schreibende MCP-Werkzeuge werden weder angeboten noch ausgeführt. Gilt für den Server und für `elager --mcp`. Lässt sich nur einschalten: Ist `--ai-readonly` gesetzt, hilft `0` hier nicht.

```ini
[Server]
AiReadonly=1
```

### `Readonly` {#server-readonly}

- **Typ:** Schalter
- **Standard:** `0`
- **Werte:** `0` oder `1`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--readonly` (gehen der Datei vor)
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `Readonly=0`, wenn der Schlüssel fehlt.
- **Siehe auch:** [`[Server] AiReadonly`](#server-aireadonly)

Öffnet die Datenbank nur lesend. Anders als die Option `--readonly` sperrt der Schlüssel die Einstellungsseite nicht, sodass er sich dort wieder ausschalten lässt.

```ini
[Server]
Readonly=1
```

### `Proxy` {#server-proxy}

- **Typ:** Schalter
- **Standard:** `0`
- **Werte:** `0` oder `1`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--behind-proxy`, Umgebung `ELAGER_BEHIND_PROXY` (gehen der Datei vor)
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `Proxy=0`, wenn der Schlüssel fehlt.
- **Siehe auch:** [`[Server] Token`](#server-token), [`[Server] Bind`](#server-bind), Handbuch: [Installation und Einrichtung]({{< relref "installation.md#konfiguration" >}})

ElagER läuft hinter einem Reverse-Proxy wie nginx: Jede Anfrage gilt als aus dem Netz, auch wenn [`[Server] Bind`](#server-bind) eine Loopback-Adresse ist. Dann braucht der Zugriff ein Token oder eine Anmeldung, Server-Werkzeuge gehen nur damit, der `Origin` muss zum weitergereichten Host passen, und der Browser ändert in der `elager.ini` nur KI- und Distributor-Abschnitte. Die Vorlage des Server-Pakets setzt `Proxy=1`, der Dienst zusätzlich `--behind-proxy`.

```ini
[Server]
Proxy=1
```

### `Token` {#server-token}

- **Typ:** Text
- **Standard:** leer: kein Token
- **Werte:** beliebige Zeichenfolge, z. B. `openssl rand -hex 24`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--token`, Umgebung `ELAGER_TOKEN` (gehen der Datei vor)
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist
- **Siehe auch:** [`[Server] Bind`](#server-bind), [`[Server] Proxy`](#server-proxy), Handbuch: [KI-Schnittstelle (MCP)]({{< relref "ki-mcp.md" >}})

Bearer-Token für `/api` und `/mcp` (KI-Clients, Skripte). Leer ist nur unbedenklich, solange [`[Server] Bind`](#server-bind) eine Loopback-Adresse ist und kein Proxy davor steht. Hier statt auf der Kommandozeile steht das Token nicht in der Prozessliste. Aus dem Token leitet ElagER auch den KiCad-Schlüssel `t.…` ab; ein neues Token macht ihn ungültig.

```ini
[Server]
Token=<openssl rand -hex 24>
```

### `TlsCert` {#server-tlscert}

- **Typ:** Datei
- **Standard:** leer: HTTP
- **Werte:** PEM-Datei mit der Zertifikatskette; relativ zur `elager.ini`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER
- **Kommandozeile:** Option `--tls-cert`, Umgebung `ELAGER_TLS_CERT` (gehen der Datei vor)
- **Siehe auch:** [`[Server] TlsKey`](#server-tlskey)

Zertifikatskette für HTTPS/WSS direkt in ElagER; nur zusammen mit [`[Server] TlsKey`](#server-tlskey). Hinter nginx nicht nötig. Das Einstellungsformular kennt den Schlüssel nicht; er erscheint dort als einfache Zeile. Eine Änderung braucht einen Neustart; `elager-cli server reload` meldet sie nicht.

```ini
[Server]
TlsCert=tls/elager.crt
```

### `TlsKey` {#server-tlskey}

- **Typ:** Datei
- **Standard:** leer
- **Werte:** PEM-Datei mit dem privaten Schlüssel; relativ zur `elager.ini`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER
- **Kommandozeile:** Option `--tls-key`, Umgebung `ELAGER_TLS_KEY` (gehen der Datei vor)
- **Siehe auch:** [`[Server] TlsCert`](#server-tlscert)

Privater Schlüssel zu [`[Server] TlsCert`](#server-tlscert). Die Datei selbst ist ein Geheimnis: nur für den Dienst lesbar halten. Eine Änderung braucht einen Neustart; `elager-cli server reload` meldet sie nicht.

```ini
[Server]
TlsKey=tls/elager.key
```

### `CliSitzung` {#server-clisitzung}

- **Typ:** ganze Zahl
- **Standard:** `10`
- **Werte:** Stunden, 1 bis 168
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort mit `elager-cli server reload`, sonst nach einem Neustart
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `CliSitzung=10`, wenn der Schlüssel fehlt.
- **Siehe auch:** `elager-cli(1)`, Handbuch: [elager-cli und elager: Referenz]({{< relref "elager-cli.md" >}})

Dauer einer Arbeitsplatz-Sitzung (`elager-cli login`). Der Daemon verlängert sie, solange sie gilt, höchstens bis sieben Tage nach der Anmeldung. Ein ungültiger Wert lässt beim Reload den bisherigen Wert stehen (mit Warnung).

```ini
[Server]
CliSitzung=12
```

## `[Dateien]` {#abschnitt-dateien}

Ordner, die ElagER ausliefert, beschreibt oder als Git-Repository führt. Ohne `[Dateien]` liefert ElagER keine Datei aus.

### `DocRoot` {#dateien-docroot}

- **Typ:** Liste von Ordnern
- **Standard:** leer: keine Datei wird ausgeliefert
- **Werte:** Ordner, getrennt durch `;`; relativ zur `elager.ini`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--doc-root` (gehen der Datei vor)
- **Siehe auch:** [`[Dateien] Handbuch`](#dateien-handbuch), [`[Dateien] PathMap`](#dateien-pathmap), [`[Dateien] DavSchreibbar`](#dateien-davschreibbar)

Ordner, deren Dateien (Projektordner, PDFs, KiCad- und Gerber-Dateien, Datenblätter) an Oberfläche, WebDAV und KI ausgeliefert werden dürfen. Jeder Ordner muss existieren, sonst startet ElagER nicht.

```ini
[Dateien]
DocRoot=/var/lib/elager/manuals;/var/lib/elager/docs
```

### `DavSchreibbar` {#dateien-davschreibbar}

- **Typ:** Liste von Ordnern
- **Standard:** leer: WebDAV nur lesbar
- **Werte:** Ordner innerhalb von [`[Dateien] DocRoot`](#dateien-docroot), getrennt durch `;`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--dav-writable` (gehen der Datei vor)
- **Siehe auch:** [`[Dateien] DocRoot`](#dateien-docroot), [`[Dateien] ProjektRoot`](#dateien-projektroot), Handbuch: [KiCad: Bibliothek, Projekte und Revisionen]({{< relref "kicad.md" >}})

Ordner, unterhalb derer WebDAV (`/dav/`, KiCad auf den Arbeitsplätzen) schreiben darf; Schreiben braucht zudem das Recht `projekte`. Ordner außerhalb der freigegebenen Ordner und versteckte ignoriert ElagER mit Warnung. Nie das ganze Heimatverzeichnis des Dienstes (dort lagen bis 2026-12 Sicherungen der Einstellungen; heute legt ElagER sie nie in einen freigegebenen Ordner).

```ini
[Dateien]
DavSchreibbar=/var/lib/elager/projects
```

### `PathMap` {#dateien-pathmap}

- **Typ:** Liste
- **Standard:** leer
- **Werte:** Einträge `VON=NACH`, getrennt durch `;`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--path-map` (gehen der Datei vor)
- **Siehe auch:** [`[Dateien] DocRoot`](#dateien-docroot), [`[Dateien] Handbuch`](#dateien-handbuch)

Übersetzt Pfade, die EleLa gespeichert hat (so, wie ein Windows-Client sie sah), in Pfade auf diesem Rechner. Der Vergleich des Anfangs beachtet keine Groß-/Kleinschreibung und behandelt `\` und `/` gleich; der längste passende Anfang gewinnt. `($P)=/srv/projects` bildet EleLas Platzhalter für das Projektverzeichnis ab, wenn es in EleLa nicht gesetzt ist. Beide Seiten nimmt ElagER so, wie sie dastehen (nicht relativ zur `elager.ini`). Die Einstellungsseite lehnt Einträge ohne `=` ab; steht in der Datei ein Eintrag ohne `=` oder mit leerer Seite, startet ElagER nicht.

```ini
[Dateien]
PathMap=\\PDC\Users=/mnt/pdc;H:=/mnt/h;($P)=/srv/projects
```

### `Handbuch` {#dateien-handbuch}

- **Typ:** Ordner
- **Standard:** leer
- **Werte:** Ordner; relativ zur `elager.ini`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--manual-dir` (gehen der Datei vor)
- **Siehe auch:** [`[Dateien] DocRoot`](#dateien-docroot), [`[Dateien] PathMap`](#dateien-pathmap)

Ordner auf diesem Rechner, für den EleLas Platzhalter `($H)` steht (Datenblatt-Pfade aus EleLa). ElagER liefert die Dateien darunter selbst aus; der Ordner zählt wie ein [`[Dateien] DocRoot`](#dateien-docroot)-Ordner und schaltet den Dateizugriff auch ohne `DocRoot` ein. In der Oberfläche hochgeladene Datenblätter landen in der Datenbank, nicht hier.

```ini
[Dateien]
Handbuch=/var/lib/elager/datasheets
```

### `ProjektRoot` {#dateien-projektroot}

- **Typ:** Ordner
- **Standard:** leer: Hochladen von Projekt-ZIPs aus
- **Werte:** Ordner innerhalb eines [`[Dateien] DocRoot`](#dateien-docroot)-Ordners, nicht versteckt; relativ zur `elager.ini`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--project-root` (gehen der Datei vor)
- **Siehe auch:** [`[Dateien] DocRoot`](#dateien-docroot), [`[Dateien] DavSchreibbar`](#dateien-davschreibbar), Handbuch: [KiCad: Bibliothek, Projekte und Revisionen]({{< relref "kicad.md" >}})

Ablage der Projektordner: Hochgeladene Projekt-ZIPs werden hier entpackt (je Upload ein neuer Ordner, der als Projektordner eingetragen wird); fehlt der Ordner, legt ElagER ihn an. Im Serverbetrieb ist jeder Projektordner direkt darunter ein Git-Repository unter `/git/projects/<id>.git` (Push nur mit der Sperre des Projekts). Unbrauchbar (außerhalb von `DocRoot`, versteckt): Hochladen aus.

```ini
[Dateien]
ProjektRoot=/var/lib/elager/projects
```

### `Library` {#dateien-library}

- **Typ:** Ordner
- **Standard:** leer
- **Werte:** Ordner; relativ zur `elager.ini`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--library` (gehen der Datei vor)
- **Siehe auch:** [`[Dateien] DocRoot`](#dateien-docroot), Handbuch: [KiCad: Bibliothek, Projekte und Revisionen]({{< relref "kicad.md" >}}), `elager-cli(1)`

Ordner der eigenen KiCad-Bibliotheken (Symbole, Footprints, 3D-Modelle). Im Serverbetrieb hält ElagER ihn als Git-Arbeitskopie von `<Ordner>.git` daneben (beim Start angelegt, vorhandene Dateien werden der erste Commit) und stellt das Repository unter `/git/library.git` bereit (Lesen: jede Anmeldung, Push: Recht `projekte`). KiCad findet den Ordner als `${ELAGER_LIB}`; die Arbeitsplätze halten mit `elager-cli` einen Klon.

```ini
[Dateien]
Library=/var/lib/elager/library
```

### `Rechnungen` {#dateien-rechnungen}

- **Typ:** Ordner
- **Standard:** leer: im Serverbetrieb `invoices` neben dem Bibliotheks-Repository bzw. den Projektordnern, sonst `invoices` im Zustandsordner (Linux `~/.local/state/elager/invoices`)
- **Werte:** Ordner; relativ zur `elager.ini`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Kommandozeile:** Option `--invoice-dir`, Umgebung `ELAGER_INVOICE_DIR` (gehen der Datei vor)
- **Siehe auch:** [`[Rechnung] Schriftordner`](#rechnung-schriftordner), Handbuch: [Verkauf: Rechnungen]({{< relref "rechnungen.md#vor-der-ersten-rechnung" >}})

Ordner der ausgestellten Rechnungen und versendeten Bestellungen: schreibgeschützte PDF/A-3-Dateien mit eingebetteter E-Rechnung (ZUGFeRD/Factur-X) als `<Jahr>/<Nummer>.pdf`. Gesetzlich aufzubewahren: in die Datensicherung aufnehmen. Eine Datei `vorlage/rechnung.typ` darin ersetzt das eingebaute Rechnungslayout (Typst). Lässt sich der Ordner nicht anlegen, ist Ausstellen nicht möglich.

```ini
[Dateien]
Rechnungen=/var/lib/elager/invoices
```

## `[Backup]` {#abschnitt-backup}

Datensicherung der Datenbank mit `elager db backup` (siehe [Sichern]({{< relref "betrieb.md" >}})).

### `Ordner` {#backup-ordner}

- **Typ:** Ordner
- **Standard:** leer: `elager db backup` verlangt einen Ordner
- **Werte:** PostgreSQL, MySQL/MariaDB: absoluter Pfad auf dem Datenbankserver, in den der Datenbankdienst schreiben darf; SQLite: Ordner auf diesem Rechner
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** beim nächsten Aufruf des Befehls
- **Siehe auch:** Handbuch: [Löschen, Sichern, Aktualisieren]({{< relref "betrieb.md" >}}), Handbuch: [Sicherung mit Bareos / Onesimus]({{< relref "backup-bareos.md" >}})

Standardordner von `elager db backup` und `elager --backup`, wenn kein Ordner angegeben ist.

```ini
[Backup]
Ordner=/var/backups/elager/db
```

## `[Rechnung]` {#abschnitt-rechnung}

Ausstellen von Rechnungen (siehe [Verkauf: Rechnungen]({{< relref "rechnungen.md#vor-der-ersten-rechnung" >}})).

### `Schriftordner` {#rechnung-schriftordner}

- **Typ:** Ordner
- **Standard:** leer: die Ordner der Pakete `fonts-liberation` (Debian/Ubuntu) und `liberation-sans-fonts` (Fedora/RHEL)
- **Werte:** Ordner mit `LiberationSans-*.ttf`; am besten absolut
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Siehe auch:** [`[Dateien] Rechnungen`](#dateien-rechnungen), Handbuch: [Verkauf: Rechnungen]({{< relref "rechnungen.md#vor-der-ersten-rechnung" >}})

Ordner mit der Schrift der Rechnungen, Liberation Sans. Eine andere Schrift nimmt ElagER nie: Ohne sie lässt sich keine Rechnung ausstellen. Unter Windows und macOS nötig. Ein relativer Pfad gilt vom Arbeitsordner des Prozesses aus, nicht von der `elager.ini`.

```ini
[Rechnung]
Schriftordner=C:\Fonts\Liberation
```

## `[Mail]` {#abschnitt-mail}

E-Mail-Versand von Rechnungen, Angeboten und Bestellungen ohne Mailkonto (der **Rückfall**), dazu zwei Einstellungen für alle Konten. Mailkonten unter Einstellungen → Mail gehen vor; ihre Passwörter stehen in `[Mail.<Kurzname>]`. Ohne [`[Mail] Server`](#mail-server) geht die Mail an das lokale Relay (`localhost`, Port 25, ohne TLS und Anmeldung). Siehe [E-Mail-Versand]({{< relref "firmendaten.md#schritt-6-e-mail-versand" >}}).

### `Server` {#mail-server}

- **Typ:** Text
- **Standard:** leer: lokales Relay `localhost`
- **Werte:** Hostname des SMTP-Servers
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[Mail] Sicherheit`](#mail-sicherheit), [`[Mail] Port`](#mail-port), Handbuch: [Betrieb und Adressen einrichten]({{< relref "firmendaten.md#schritt-6-e-mail-versand" >}})

SMTP-Server für den Versand ohne Mailkonto. Ohne Server geht die Mail an `localhost` (Port 25 oder [`[Mail] Port`](#mail-port)), ohne TLS und ohne Anmeldung; [`[Mail] Benutzer`](#mail-benutzer) und Passwort sind dann nicht erlaubt.

```ini
[Mail]
Server=smtp.example.org
```

### `Port` {#mail-port}

- **Typ:** Port
- **Standard:** 587 bei `starttls`, 465 bei `tls`, 25 bei `none` und beim Relay
- **Werte:** 1 bis 65535
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[Mail] Sicherheit`](#mail-sicherheit)

Port des SMTP-Servers; gilt auch für das lokale Relay.

```ini
[Mail]
Port=587
```

### `Sicherheit` {#mail-sicherheit}

- **Typ:** Auswahl
- **Standard:** `starttls`
- **Werte:** `starttls`, `tls` (auch `ssl`, `smtps`), `none` (auch `keine`, `aus`)
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `Sicherheit=starttls`, wenn der Schlüssel fehlt.
- **Siehe auch:** [`[Mail] Port`](#mail-port), [`[Mail] Benutzer`](#mail-benutzer)

Verschlüsselung zum SMTP-Server. Gilt nicht für das lokale Relay (immer ohne TLS). Eine Anmeldung geht nur verschlüsselt.

```ini
[Mail]
Sicherheit=starttls
```

### `Benutzer` {#mail-benutzer}

- **Typ:** Text
- **Standard:** leer: ohne Anmeldung
- **Werte:** Anmeldename beim SMTP-Server
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[Mail] Passwort`](#mail-passwort), [`[Mail] PasswortDatei`](#mail-passwortdatei)

Anmeldung beim SMTP-Server; nur zusammen mit [`[Mail] Passwort`](#mail-passwort) oder [`[Mail] PasswortDatei`](#mail-passwortdatei), nur mit [`[Mail] Server`](#mail-server) und nur mit `starttls` oder `tls`.

```ini
[Mail]
Benutzer=rechnung@example.org
```

### `Passwort` {#mail-passwort}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Passwort im Klartext
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist
- **Siehe auch:** [`[Mail] PasswortDatei`](#mail-passwortdatei), [`[Mail] Benutzer`](#mail-benutzer)

Passwort zu [`[Mail] Benutzer`](#mail-benutzer). Geht vor [`[Mail] PasswortDatei`](#mail-passwortdatei). Steht nie in der Datenbank und erscheint in keiner Antwort von Oberfläche, REST oder KI.

```ini
[Mail]
Passwort=<Passwort>
```

### `PasswortDatei` {#mail-passwortdatei}

- **Typ:** Datei
- **Standard:** leer
- **Werte:** Pfad einer Datei, am besten absolut (z. B. `root:elager` 0640)
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[Mail] Passwort`](#mail-passwort)

Statt [`[Mail] Passwort`](#mail-passwort): Datei mit dem Passwort. ElagER nimmt den ganzen Inhalt der Datei ohne abschließende Zeilenumbrüche. Fehlt die Datei, ist der Versand nicht eingerichtet.

```ini
[Mail]
PasswortDatei=/etc/elager/mail.pass
```

### `Absender` {#mail-absender}

- **Typ:** E-Mail-Adresse
- **Standard:** leer: die E-Mail unter Einstellungen → Betrieb
- **Werte:** `adresse` oder `Name <adresse>`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[Mail] Antwort_An`](#mail-antwort-an), Handbuch: [Betrieb und Adressen einrichten]({{< relref "firmendaten.md" >}})

Absender der Mails ohne Mailkonto. Ohne Absender und ohne E-Mail in den Firmendaten ist der Versand nicht eingerichtet („Absender fehlt“).

```ini
[Mail]
Absender=Musterwerkstatt <rechnung@example.org>
```

### `Antwort_An` {#mail-antwort-an}

- **Typ:** E-Mail-Adresse
- **Standard:** leer
- **Werte:** `adresse` oder `Name <adresse>`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[Mail] Absender`](#mail-absender)

Optional: Adresse für Antworten (`Reply-To`) der Mails ohne Mailkonto.

```ini
[Mail]
Antwort_An=buero@example.org
```

### `KiBenutzer` {#mail-kibenutzer}

- **Typ:** Benutzername
- **Standard:** leer: nur die Postfächer des Betriebs, kein Sachbearbeiter
- **Werte:** Anmeldename eines ElagER-Benutzers
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[Server] AiUser`](#server-aiuser), Handbuch: [Betrieb und Adressen einrichten]({{< relref "firmendaten.md#mailkonten-einstellungen--mail" >}})

In wessen Namen Zugriffe ohne Anmeldung – die KI (MCP), der Token und dieser Rechner – Mails senden: das persönliche Postfach dieses Benutzers und seine Kontaktdaten als Sachbearbeiter auf Belegen. Ein Benutzername, den ein Client mitschickt (`X-ElageR-User`, `--user`), zählt dafür nie. Gilt für alle Mailkonten, nicht nur den Rückfall.

```ini
[Mail]
KiBenutzer=anna
```

### `Antwortabruf` {#mail-antwortabruf}

- **Typ:** ganze Zahl
- **Standard:** `5`
- **Werte:** Minuten; `0` = aus
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** Handbuch: [Betrieb und Adressen einrichten]({{< relref "firmendaten.md#mailordner-je-projekt" >}})

Abstand, in dem ElagER in den Posteingang der Konten mit Zweck **Antworten** oder **Projektordner** schaut und Antworten auf Projekt-Mails in den Mailordner des Projekts verschiebt. Vor jedem Lauf neu gelesen. Ein Wert, der keine ganze Zahl ist, zählt wie der Standard. Das Einstellungsformular kennt den Schlüssel nicht; er erscheint dort als einfache Zeile.

```ini
[Mail]
Antwortabruf=5
```

## `[Mail.<Kurzname>]` {#abschnitt-mail-kurzname}

Ein Abschnitt je Mailkonto (Einstellungen → Mail), benannt nach dem Kurznamen des Kontos, z. B. `[Mail.rechnung]`. Die Verbindung (Server, Ports, Verschlüsselung, Benutzer) steht in der Datenbank; hier stehen nur das **Passwort** und die Zeilen, an die es gebunden ist. Passt der Server, Port oder die Verschlüsselung des Kontos nicht zu diesen Zeilen, verwendet ElagER das Passwort nicht und nennt den Unterschied – so geht ein Passwort nie an einen anderen Server. Ein Passwort gilt für SMTP und IMAP des Kontos. Die Seite Einstellungen → Mail zeigt bei fehlendem Passwort genau die Zeilen, die einzutragen sind. Wird ein Konto gelöscht, bleibt sein Abschnitt stehen, bis man ihn entfernt. Siehe [Mailkonten]({{< relref "firmendaten.md#mailkonten-einstellungen--mail" >}}).

### `Server` {#mail-kurzname-server}

- **Typ:** Text
- **Standard:** leer
- **Werte:** SMTP-Server des Kontos, wie unter Einstellungen → Mail
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** „Mein Postfach“ schreibt die Zeile mit dem Passwort.
- **Siehe auch:** [`[Mail.<Kurzname>] IMAPServer`](#mail-kurzname-imapserver), [`[Mail.<Kurzname>] Passwort`](#mail-kurzname-passwort)

Der SMTP-Server, für den das Passwort gilt (Groß-/Kleinschreibung egal). Fehlt die Zeile oder passt sie nicht zum Konto, verweigert ElagER die Anmeldung. Gilt auch für IMAP, wenn [`[Mail.<Kurzname>] IMAPServer`](#mail-kurzname-imapserver) fehlt.

```ini
[Mail.rechnung]
Server=mail.example.org
```

### `Port` {#mail-kurzname-port}

- **Typ:** Port
- **Standard:** leer: nicht gebunden
- **Werte:** 1 bis 65535; ein leerer Port im Konto zählt als Standardport (587 bei STARTTLS, 465 bei TLS)
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** „Mein Postfach“ schreibt die Zeile mit dem Passwort.
- **Siehe auch:** [`[Mail.<Kurzname>] TLS`](#mail-kurzname-tls)

Optional: bindet das Passwort an den SMTP-Port des Kontos.

```ini
[Mail.rechnung]
Port=587
```

### `TLS` {#mail-kurzname-tls}

- **Typ:** Auswahl
- **Standard:** leer: nicht gebunden
- **Werte:** `starttls` oder `tls` (`ssl` gilt als `tls`); unverschlüsselt nie
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** „Mein Postfach“ schreibt die Zeile mit dem Passwort.
- **Siehe auch:** [`[Mail.<Kurzname>] Port`](#mail-kurzname-port)

Optional: bindet das Passwort an die SMTP-Verschlüsselung des Kontos.

```ini
[Mail.rechnung]
TLS=starttls
```

### `IMAPServer` {#mail-kurzname-imapserver}

- **Typ:** Text
- **Standard:** leer: [`[Mail.<Kurzname>] Server`](#mail-kurzname-server) gilt auch für IMAP
- **Werte:** IMAP-Server des Kontos
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** „Mein Postfach“ schreibt die Zeile, wenn IMAP auf einem anderen Rechner läuft.
- **Siehe auch:** [`[Mail.<Kurzname>] Server`](#mail-kurzname-server)

Der IMAP-Server, für den das Passwort gilt, wenn er nicht der SMTP-Server ist.

```ini
[Mail.rechnung]
IMAPServer=imap.example.org
```

### `IMAPPort` {#mail-kurzname-imapport}

- **Typ:** Port
- **Standard:** leer: nicht gebunden
- **Werte:** 1 bis 65535; ein leerer Port im Konto zählt als 993 bei TLS, sonst 143
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** „Mein Postfach“ schreibt die Zeile mit dem Passwort.
- **Siehe auch:** [`[Mail.<Kurzname>] IMAPTLS`](#mail-kurzname-imaptls)

Optional: bindet das Passwort an den IMAP-Port des Kontos.

```ini
[Mail.rechnung]
IMAPPort=993
```

### `IMAPTLS` {#mail-kurzname-imaptls}

- **Typ:** Auswahl
- **Standard:** leer: nicht gebunden
- **Werte:** `starttls` oder `tls` (`ssl` gilt als `tls`)
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** „Mein Postfach“ schreibt die Zeile mit dem Passwort.
- **Siehe auch:** [`[Mail.<Kurzname>] IMAPPort`](#mail-kurzname-imapport)

Optional: bindet das Passwort an die IMAP-Verschlüsselung des Kontos. IMAP geht nur verschlüsselt.

```ini
[Mail.rechnung]
IMAPTLS=tls
```

### `Passwort` {#mail-kurzname-passwort}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Passwort im Klartext; beim Setzen über „Mein Postfach“ höchstens 256 Zeichen, keine Steuerzeichen, keine Leerzeichen am Anfang oder Ende
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist
- **Schreibt ElagER:** „Mein Postfach“ (Einstellungen → Allgemein) schreibt das Passwort des eigenen Postfachs hierher, zusammen mit den Bindungszeilen, und entfernt eine `PasswortDatei`. Dafür muss der Dienst die Datei schreiben dürfen (Server-Paket: 0660).
- **Siehe auch:** [`[Mail.<Kurzname>] PasswortDatei`](#mail-kurzname-passwortdatei), [`[Mail.<Kurzname>] Server`](#mail-kurzname-server)

Passwort des Kontos für SMTP und IMAP. Geht vor [`[Mail.<Kurzname>] PasswortDatei`](#mail-kurzname-passwortdatei). Über die Einstellungsseite, REST oder KI nimmt ElagER es nie an; ein Kommentar hinter dem Wert wäre Teil des Passworts.

```ini
[Mail.rechnung]
Passwort=<Passwort>
```

### `PasswortDatei` {#mail-kurzname-passwortdatei}

- **Typ:** Datei
- **Standard:** leer
- **Werte:** Pfad einer Datei, am besten absolut
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[Mail.<Kurzname>] Passwort`](#mail-kurzname-passwort)

Statt [`[Mail.<Kurzname>] Passwort`](#mail-kurzname-passwort): Datei mit dem Passwort (ganzer Inhalt ohne abschließende Zeilenumbrüche). Ist sie nicht lesbar, verweigert ElagER Versand mit Anmeldung und IMAP; ohne SMTP-Anmeldung geht die Mail hinaus, nur die Kopie nach Gesendet entfällt.

```ini
[Mail.rechnung]
PasswortDatei=/etc/elager/mail-rechnung.pass
```

### `CA` {#mail-kurzname-ca}

- **Typ:** Datei
- **Standard:** leer
- **Werte:** PEM-Datei, am besten absolut; muss existieren
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI <Name>] CA`](#ki-name-ca)

Optional: eigene Zertifizierungsstelle, der ElagER für SMTP und IMAP dieses Kontos zusätzlich vertraut (z. B. Hausnetz-CA). Fehlt die Datei, ist das Konto nicht einsatzbereit.

```ini
[Mail.rechnung]
CA=/etc/elager/mail-ca.pem
```

## `[KiCad]` {#abschnitt-kicad}

KiCad-Anbindung: Link-Helfer und KiCad-HTTP-Bibliothek (siehe [KiCad]({{< relref "kicad.md" >}})).

### `Server` {#kicad-server}

- **Typ:** Liste von Servernamen
- **Standard:** leer: kein Server
- **Werte:** `name` oder `name:port` (auch `https://name/`), getrennt durch `;`
- **Liest:** `elager` und `elager-cli`
- **Wirksam:** beim nächsten Aufruf des Befehls
- **Siehe auch:** `elager-cli(1)`, Handbuch: [KiCad: Bibliothek, Projekte und Revisionen]({{< relref "kicad.md" >}})

Nur auf dem Arbeitsplatz, für den Link-Helfer: ElagER-Server, deren Knopf „In KiCad öffnen“ auf diesem Rechner KiCad starten darf; Links aller anderen Server werden abgelehnt. Heute steht die Liste in der `elager-cli.ini`; `elager-cli open-url` liest zusätzlich `[KiCad] Server` aus der `ElageR.ini` einer früheren lokalen Installation, und der alte, versteckte Befehl `elager open-url` liest nur diese. Die Einstellungsseite lehnt Einträge ab, die kein reiner Servername sind.

```ini
[KiCad]
Server=elager.example.org;elager.example.org:8443
```

### `HttpIntern` {#kicad-httpintern}

- **Typ:** Schalter
- **Standard:** `0`
- **Werte:** `0` oder `1`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `HttpIntern=0`, wenn der Schlüssel fehlt.
- **Siehe auch:** Handbuch: [KiCad: Bibliothek, Projekte und Revisionen]({{< relref "kicad.md" >}})

KiCad-HTTP-Bibliothek: schickt zusätzlich die internen Felder – Bestand, Lagerplätze, Lieferant, Link auf ElagER und das gespeicherte Datenblatt. Gilt für alle, die die Bibliothek nutzen; sinnvoll nur, wenn die Schaltpläne im Haus bleiben. Fehlt die Datei oder ist sie nicht lesbar, ist der Schalter aus.

```ini
[KiCad]
HttpIntern=1
```

## `[KI]` {#abschnitt-ki}

KI-Chat im Kamerafenster, Websuche und das Lesen gescannter Eingangsrechnungen (siehe [KI und MCP]({{< relref "ki-mcp.md" >}})). Die KI-Server selbst stehen in den Abschnitten `[KI <Name>]`.

### `Standard` {#ki-standard}

- **Typ:** Name
- **Standard:** leer: der erste KI-Server der Datei
- **Werte:** Name eines Abschnitts `[KI <Name>]`; Groß-/Kleinschreibung egal
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI <Name>] Url`](#ki-name-url), [`[KI] BelegeServer`](#ki-belegeserver)

KI-Server, den der Chat ohne Auswahl nimmt. Ein unbekannter Name zählt wie leer.

```ini
[KI]
Standard=Lokal
```

### `Suche` {#ki-suche}

- **Typ:** URL
- **Standard:** leer: keine Websuche
- **Werte:** Adresse einer SearXNG-Instanz, beginnend mit `http://` oder `https://`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** Handbuch: [KI-Schnittstelle (MCP)]({{< relref "ki-mcp.md" >}})

Websuche des KI-Chats, des MCP-Werkzeugs `web_search` und der Datenblattsuche.

```ini
[KI]
Suche=http://search.example.org:8080
```

### `Belege` {#ki-belege}

- **Typ:** Schalter
- **Standard:** `0`
- **Werte:** `0` oder `1`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI] BelegeServer`](#ki-belegeserver), [`[KI] BelegeModell`](#ki-belegemodell), [`[KI] BelegeSeiten`](#ki-belegeseiten), [`[KI] BelegeKontext`](#ki-belegekontext), Handbuch: [Verkauf: Rechnungen]({{< relref "rechnungen.md" >}})

Gescannte Eingangsrechnungen (PDF ohne Textebene, Fotos; nie ZUGFeRD/XRechnung) beim Mailabruf und beim Hochladen mit dem Bild-Modell lesen. Füllt den Beleg nur vor (Status bleibt neu), gebucht wird nichts. Gescannte PDFs brauchen `pdftoppm` (Paket poppler-utils). Der Knopf „Mit KI lesen“ geht auch ohne diesen Schalter.

```ini
[KI]
Belege=1
```

### `BelegeServer` {#ki-belegeserver}

- **Typ:** Name
- **Standard:** leer: der Standard-Server ([`[KI] Standard`](#ki-standard))
- **Werte:** Name eines Abschnitts `[KI <Name>]`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI] Belege`](#ki-belege)

KI-Server für das Lesen der Belege.

```ini
[KI]
BelegeServer=Lokal
```

### `BelegeModell` {#ki-belegemodell}

- **Typ:** Modellkennung
- **Standard:** leer: das Modell des Servers mit der Rolle `bild`, sonst sein Chat-Modell
- **Werte:** Modellkennung; das Modell muss Bilder lesen
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI] Belege`](#ki-belege), [`[KI <Name>] Modell<N>.Rollen`](#ki-name-modell-n-rollen)

Modell für das Lesen der Belege. Ist bekannt, dass es keine Bilder liest, lehnt ElagER das Lesen mit Hinweis ab.

```ini
[KI]
BelegeModell=qwen3-vl-8b
```

### `BelegeSeiten` {#ki-belegeseiten}

- **Typ:** ganze Zahl
- **Standard:** `2`
- **Werte:** 1 bis 5 (größere Werte zählen als 5)
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI] BelegeKontext`](#ki-belegekontext)

Seiten eines PDFs, die je Beleg gelesen werden.

```ini
[KI]
BelegeSeiten=2
```

### `BelegeKontext` {#ki-belegekontext}

- **Typ:** ganze Zahl
- **Standard:** `32768`
- **Werte:** Tokens, mindestens 4096 (die Einstellungsseite nimmt 4096 bis 1048576)
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI] BelegeSeiten`](#ki-belegeseiten)

Kontextfenster des Modells. Gerechnet werden etwa 2400 Tokens je Seite (1600 px); Seiten, die nicht hineinpassen (Prompt und Antwort bleiben frei), fallen weg, ein Fenster zu klein für eine Seite beendet das Lesen mit Hinweis.

```ini
[KI]
BelegeKontext=32768
```

### `ChatTage` {#ki-chattage}

- **Typ:** ganze Zahl
- **Standard:** `30`
- **Werte:** 1 bis 3650 Tage
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI] ChatDatei`](#ki-chatdatei), Handbuch: [KI-Schnittstelle (MCP)]({{< relref "ki-mcp.md" >}})

So viele Tage nach der letzten Änderung bleibt ein Gespräch des KI-Chats im Kamerafenster gespeichert. Ältere Gespräche löscht der Server selbst: beim Start und einmal am Tag. Einstellbar unter Einstellungen → KI.

```ini
[KI]
ChatTage=30
```

### `ChatDatei` {#ki-chatdatei}

- **Typ:** Datei
- **Standard:** leer: `chat.sqlite` im Cache-Ordner des Dienstes (`/var/cache/elager` beim Serverdienst), sonst im Cache-Ordner des Benutzers (`~/.cache/elager`, Windows `%LOCALAPPDATA%\elager`, macOS `~/Library/Caches/elager`)
- **Werte:** Pfad einer SQLite-Datei; relativ zur `elager.ini`; nie in einem freigegebenen Ordner (DocRoot)
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER
- **Siehe auch:** [`[KI] ChatTage`](#ki-chattage), Handbuch: [KI-Schnittstelle (MCP)]({{< relref "ki-mcp.md" >}})

Eigene SQLite-Datei mit dem Chatverlauf des KI-Chats im Kamerafenster – nicht die EleLa-Datenbank. Gespeichert werden Text, Werkzeugschritte und die Einlager-/Umlagerkarten mit ihrem Stand, nie Kamerabilder. Jeder angemeldete Benutzer sieht nur seine eigenen Gespräche, an jedem Arbeitsplatz; ohne Anmeldung gehören die Gespräche einem festen Besitzer je Zugang (dieser Rechner, Token). Nur ein ElagER-Prozess öffnet die Datei (exklusive Sperre). Ein Pfad in einem freigegebenen Ordner wird abgelehnt; hinter dem Proxy nicht über die Einstellungsseite änderbar.

```ini
[KI]
ChatDatei=/var/cache/elager/chat.sqlite
```

### `Monatslimit` {#ki-monatslimit}

- **Typ:** Text
- **Standard:** leer: kein Limit
- **Werte:** Betrag in US-Dollar, z. B. `20` oder `12,50`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI] AdminKey`](#ki-adminkey), Handbuch: [KI-Schnittstelle (MCP)]({{< relref "ki-mcp.md#claude-kosten" >}})

Monatliches Limit der Claude-Kosten, die ElagER selbst zählt (Anzeige „Claude … $ heute · … $ Monat“ oben rechts). Ab 80 % wird die Anzeige gelb, ab 100 % rot. Fragen bleibt erlaubt – das Limit sperrt nichts. Einstellbar unter Einstellungen → KI.

```ini
[KI]
Monatslimit=20
```

### `AdminKey` {#ki-adminkey}

- **Typ:** Text
- **Standard:** leer: keine Zahlen der Organisation
- **Werte:** Admin-API-Schlüssel der Claude Console (`sk-ant-admin…`)
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist
- **Siehe auch:** [`[KI] Monatslimit`](#ki-monatslimit), Handbuch: [KI-Schnittstelle (MCP)]({{< relref "ki-mcp.md#claude-kosten" >}})

Mit diesem Schlüssel zeigt das Kosten-Fenster der Kopfleiste zusätzlich die Kosten der ganzen Organisation von heute und vom Monat (Usage and Cost Analytics API der Claude Console, je Modell, mit Datenstand; die Daten sind 4 bis 24 Stunden alt). Der Server fragt höchstens einmal in der Stunde und schickt den Schlüssel nur an `https://api.anthropic.com`, nie an die Adresse eines eingetragenen Servers ([`[KI <Name>] Url`](#ki-name-url), etwa eines Proxys). Nur Benutzer mit dem Recht „Einstellungen“ sehen diese Zahlen. Anlegen in der Claude Console unter Settings → Admin keys (nur Organisations-Admins). Der Schlüssel bleibt auf dem Server: Die Einstellungsseite kann ihn nur setzen oder löschen, nie anzeigen.

```ini
[KI]
AdminKey=<sk-ant-admin…>
```

## `[KI <Name>]` {#abschnitt-ki-name}

Ein Abschnitt je KI-Server: mit OpenAI-kompatibler Schnittstelle (z. B. LM Studio, Ollama, ein lokaler Server) oder mit [`[KI <Name>] Typ`](#ki-name-typ)`=Anthropic` die Claude API; der Name nach `KI ` ist der Name des Servers, z. B. `[KI Lokal]` oder `[KI Claude]`. Ein OpenAI-kompatibler Abschnitt ohne [`[KI <Name>] Url`](#ki-name-url) zählt nicht. Die Einstellungsseite lehnt einen zweiten Abschnitt ab, dessen Name sich nur in Groß-/Kleinschreibung oder doppelten Leerzeichen unterscheidet.

### `Typ` {#ki-name-typ}

- **Typ:** Auswahl
- **Standard:** leer: OpenAI-kompatibel
- **Werte:** `Anthropic` (auch `Claude`, Groß-/Kleinschreibung egal); alles andere: OpenAI-kompatibel
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI <Name>] Url`](#ki-name-url), [`[KI <Name>] Modell<N>.Effort`](#ki-name-modell-n-effort), Handbuch: [KI-Schnittstelle (MCP)]({{< relref "ki-mcp.md" >}})

Welche Schnittstelle der Server spricht. `Anthropic`: die Claude API (Messages API). Dann ist [`[KI <Name>] Url`](#ki-name-url) optional (Standard `https://api.anthropic.com`), [`[KI <Name>] ApiKey`](#ki-name-apikey) nötig, und die Modelle lesen Bilder (`Kann` = `text,bild`). ElagER fragt mit adaptivem Denken, ohne Temperatur, mit Prompt-Caching für Systemtext und Werkzeugliste; der Aufwand kommt aus [`[KI <Name>] Modell<N>.Effort`](#ki-name-modell-n-effort).

Für `claude-opus-5-5` und `claude-sonnet-5-5` sind die serverseitigen Ersatzmodelle bei einer Ablehnung eingeschaltet (Beta `server-side-fallback-2026-07-01`): Lehnt das Modell ab, antwortet ein Ersatzmodell, und der Chat sagt es dazu. Eine Ablehnung ohne Ersatz zeigt der Chat auf Deutsch mit ihrer Kategorie.

Jede Frage kostet Tokens, eine Frage mit Kamerabild mehr. Auch das Lesen gescannter Belege ([`[KI] Belege`](#ki-belege)) kann einen solchen Server nehmen.

```ini
[KI Claude]
Typ=Anthropic
```

### `Url` {#ki-name-url}

- **Typ:** URL
- **Standard:** leer
- **Werte:** Basisadresse der API, beginnend mit `http://` oder `https://`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI <Name>] ApiKey`](#ki-name-apikey), [`[KI] Standard`](#ki-standard)

Adresse des KI-Servers (OpenAI-kompatibel, z. B. `…/v1`). Ohne sie zählt der Abschnitt nicht – außer bei [`[KI <Name>] Typ`](#ki-name-typ)`=Anthropic`, dort gilt leer als `https://api.anthropic.com`. Der KI-Chat gibt sie nicht an den Browser, die Einstellungsseite zeigt sie aber im Klartext (kein Geheimnis, auch hinter dem Proxy änderbar). Deshalb keine Zugangsdaten in die Adresse schreiben (`user:pass@`, `?key=`), sondern [`[KI <Name>] ApiKey`](#ki-name-apikey) verwenden.

```ini
[KI Lokal]
Url=http://ai.example.org:1234/v1
```

### `ApiKey` {#ki-name-apikey}

- **Typ:** Text
- **Standard:** leer: ohne Schlüssel
- **Werte:** Schlüssel des Servers
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist
- **Siehe auch:** [`[KI <Name>] Url`](#ki-name-url)

Schlüssel, der als Bearer-Token mitgeht (auch bei [`[KI <Name>] Typ`](#ki-name-typ)`=Anthropic`: der API-Schlüssel der Claude Platform). Die Oberfläche zeigt ihn nie, er steht in keinem Log und in keiner Fehlermeldung. Ändert sich bei [`[KI <Name>] Url`](#ki-name-url) Schema, Host oder Port, speichert die Einstellungsseite erst, wenn der Schlüssel neu eingegeben oder entfernt wird – ein gespeicherter Schlüssel geht nie an einen anderen Server.

```ini
[KI Lokal]
ApiKey=<Schlüssel>
```

### `CA` {#ki-name-ca}

- **Typ:** Datei
- **Standard:** leer
- **Werte:** PEM-Datei, am besten absolut
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[Mail.<Kurzname>] CA`](#mail-kurzname-ca)

Zusätzlich vertraute Zertifizierungsstelle für einen `https`-Server mit eigenem Zertifikat.

```ini
[KI Lokal]
CA=/etc/elager/ki-ca.pem
```

### `Modell<N>` {#ki-name-modell-n}

- **Typ:** Modellkennung
- **Standard:** leer
- **Werte:** Modellkennung des Servers; `<N>` ist eine Zahl (`Modell1`, `Modell2`, …)
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI <Name>] Modell<N>.Rollen`](#ki-name-modell-n-rollen), [`[KI <Name>] Modell<N>.Kann`](#ki-name-modell-n-kann)

Ein Modell dieses Servers. Die Modelle zählen in der Reihenfolge ihrer Nummern; eine Kennung, die zweimal vorkommt, zählt einmal.

```ini
[KI Lokal]
Modell1=qwen3-vl-8b
```

### `Modell<N>.Name` {#ki-name-modell-n-name}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Anzeigename
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI <Name>] Modell<N>`](#ki-name-modell-n)

Name des Modells in der Oberfläche (optional).

```ini
[KI Lokal]
Modell1.Name=Qwen3 VL
```

### `Modell<N>.Kann` {#ki-name-modell-n-kann}

- **Typ:** Liste
- **Standard:** leer oder `auto`: wie der Server es meldet oder wie aus einer Ablehnung gelernt
- **Werte:** `text`, `bild` (auch `image`, `vision`), `ocr`, getrennt durch Komma, `;` oder Leerzeichen
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI <Name>] Modell<N>.Rollen`](#ki-name-modell-n-rollen)

Fähigkeiten des Modells, von Hand gesetzt. `bild` heißt: liest Bilder.

```ini
[KI Lokal]
Modell1.Kann=text,bild
```

### `Modell<N>.Rollen` {#ki-name-modell-n-rollen}

- **Typ:** Liste
- **Standard:** leer: ohne Modell in der Rolle `chat` chattet das erste Modell
- **Werte:** `chat`, `bild` (auch `image`, `vision`), `ocr`, `suche` (auch `search`), getrennt durch Komma, `;` oder Leerzeichen
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI <Name>] Modell<N>.Kann`](#ki-name-modell-n-kann), [`[KI] BelegeModell`](#ki-belegemodell)

Aufgaben des Modells auf diesem Server: `chat` beantwortet Fragen (im Kamerafenster lässt sich rechts im Chat jedes Modell jedes Servers wählen), `bild` Fragen mit Bild (wenn das Chat-Modell keine Bilder liest), `ocr` liest den Aufdruck eines Bildes für das Chat-Modell, `suche` ist gespeichert, wird aber noch nicht genutzt. Je Rolle ein Modell: Das erste Modell mit der Rolle behält sie.

```ini
[KI Lokal]
Modell1.Rollen=chat,bild
```

### `Modell<N>.Effort` {#ki-name-modell-n-effort}

- **Typ:** Auswahl
- **Standard:** leer: Standard des Modells (Opus 5.5: `medium`)
- **Werte:** `low`, `medium`, `high`, `xhigh`, `max`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Siehe auch:** [`[KI <Name>] Typ`](#ki-name-typ)

Nur bei [`[KI <Name>] Typ`](#ki-name-typ)`=Anthropic`: wie gründlich das Claude-Modell nachdenkt (`output_config.effort`). Höher heißt gründlicher, langsamer und teurer. Ein unbekannter Wert zählt wie leer; bei anderen Servern bleibt der Schlüssel unbeachtet.

```ini
[KI Claude]
Modell1.Effort=high
```

### `Modell` {#ki-name-modell}

- **Typ:** Modellkennung
- **Standard:** leer
- **Werte:** Modellkennung
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** Die Einstellungsseite hält den Schlüssel gleich dem Chat-Modell, für ältere Versionen.
- **Siehe auch:** [`[KI <Name>] Modell<N>.Rollen`](#ki-name-modell-n-rollen)

Älterer Einzelschlüssel: das Chat-Modell, wenn kein nummeriertes Modell die Rolle `chat` hat.

```ini
[KI Lokal]
Modell=qwen3-vl-8b
```

## `[Mouser]` {#abschnitt-mouser}

Mouser-Schnittstelle (Search API v1): Suche, Preise und Bestand für Lieferantenangebote, Daten und Datenblatt bei der Neuanlage, MCP-Werkzeug `supplier_lookup`, Abgleich der Angebote. Alle Schlüssel gelten ohne Neustart. Einrichtung im Handbuch [Händler-Schnittstellen]({{< relref "haendler.md" >}}).

### `ApiKey` {#mouser-apikey}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Schlüssel der Mouser Search API
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Kommandozeile:** Umgebung `ELAGER_MOUSER_KEY` (gehen der Datei vor)
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist
- **Siehe auch:** Handbuch: [Händler-Schnittstellen – DigiKey und Mouser]({{< relref "haendler.md" >}})

Schlüssel der Mouser **Search API** (MyMouser → APIs; nicht der Schlüssel der Cart/Order API). Ohne Schlüssel bleibt die Mouser-Schnittstelle aus. Mouser erwartet ihn als Parameter in der Adresse jedes Aufrufs; ElagER schickt ihn nur an `api.mouser.com`, zeigt ihn nie an und entfernt ihn aus jeder Fehlermeldung. Land und Währung der Preise legt Mouser mit dem Schlüssel fest: Angebote übernimmt ElagER nur in Euro. Die Umgebungsvariable hat Vorrang vor der Datei.

```ini
[Mouser]
ApiKey=<Schlüssel>
```

### `Tageslimit` {#mouser-tageslimit}

- **Typ:** ganze Zahl
- **Standard:** `1000`
- **Werte:** Anzahl Abfragen je Tag, `0` bis `100000`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `Tageslimit=1000`, wenn der Schlüssel fehlt.

So viele Abfragen (Suche, Produktdetails, Verbindungstest) erlaubt sich ElagER je Tag bei Mouser; Mouser selbst erlaubt 1000 am Tag und 30 je Minute. ElagER zählt seine Abfragen, lässt zwischen zwei Abfragen gut 2 Sekunden, wartet bei einem kurzen `Retry-After` einmal und stoppt bis kurz nach Mitternacht, wenn Mouser das Tageslimit meldet. Antworten bleiben 24 Stunden gespeichert und kosten dann keine Abfrage. Der Zähler beginnt mit jedem Tag und nach einem Neustart neu.

```ini
[Mouser]
Tageslimit=800
```

### `Abgleich` {#mouser-abgleich}

- **Typ:** Schalter
- **Standard:** `0`
- **Werte:** `0` oder `1`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `Abgleich=0`, wenn der Schlüssel fehlt.
- **Siehe auch:** [`[Mouser] AbgleichStunde`](#mouser-abgleichstunde), [`[Mouser] AbgleichMax`](#mouser-abgleichmax)

Nächtlicher Abgleich der Mouser-Angebote (Lieferantenangebote mit der Adresse „Mouser“): Preis und Datum der letzten Webabfrage (`WDatum`) neu, eine Abfrage je Bestellnummer. Läuft im Server, nicht mit `--readonly`.

```ini
[Mouser]
Abgleich=1
```

### `AbgleichStunde` {#mouser-abgleichstunde}

- **Typ:** ganze Zahl
- **Standard:** `3`
- **Werte:** Stunde `0` bis `23` (Ortszeit)
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `AbgleichStunde=3`, wenn der Schlüssel fehlt.

Stunde, in der der nächtliche Abgleich ([`[Mouser] Abgleich`](#mouser-abgleich)) einmal am Tag läuft.

```ini
[Mouser]
AbgleichStunde=2
```

### `AbgleichMax` {#mouser-abgleichmax}

- **Typ:** ganze Zahl
- **Standard:** `200`
- **Werte:** Anzahl Abfragen, `0` bis `100000`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `AbgleichMax=200`, wenn der Schlüssel fehlt.

Höchstens so viele Bestellnummern fragt ein Abgleich aller Mouser-Angebote ab (nachts oder mit „Alle Mouser-Angebote abgleichen“; ein Aufruf je Nummer, eine Wiederholung nach 429 kommt hinzu). Die am längsten nicht geprüften Angebote kommen zuerst, der Rest folgt beim nächsten Mal. Er hört auch auf, wenn [`[Mouser] Tageslimit`](#mouser-tageslimit) oder das Tageslimit von Mouser erreicht ist.

```ini
[Mouser]
AbgleichMax=300
```

## `[DigiKey]` {#abschnitt-digikey}

DigiKey-Schnittstelle (Product Information API v4): Suche, Preise und Bestand für Lieferantenangebote, Daten und Datenblatt bei der Neuanlage, MCP-Werkzeug `supplier_lookup`, Abgleich der Angebote. Alle Schlüssel gelten ohne Neustart. Einrichtung im Handbuch [Händler-Schnittstellen]({{< relref "haendler.md" >}}).

### `ClientId` {#digikey-clientid}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Client-ID der App
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Kommandozeile:** Umgebung `ELAGER_DIGIKEY_CLIENT_ID` (gehen der Datei vor)
- **Siehe auch:** [`[DigiKey] ClientSecret`](#digikey-clientsecret), Handbuch: [Händler-Schnittstellen – DigiKey und Mouser]({{< relref "haendler.md" >}})

OAuth-Client-ID einer DigiKey-App (Production App mit dem Produkt „Product Information V4“). Ohne Client-ID und Client-Secret bleibt die DigiKey-Schnittstelle aus. Die Umgebungsvariable hat Vorrang vor der Datei.

```ini
[DigiKey]
ClientId=<Client-ID>
```

### `ClientSecret` {#digikey-clientsecret}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Client-Secret der App
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Kommandozeile:** Umgebung `ELAGER_DIGIKEY_CLIENT_SECRET` (gehen der Datei vor)
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist
- **Siehe auch:** [`[DigiKey] ClientId`](#digikey-clientid)

OAuth-Client-Secret zu [`[DigiKey] ClientId`](#digikey-clientid). ElagER schickt es nur an den Anmeldeendpunkt von DigiKey, zeigt es nie an und schreibt es in kein Protokoll. Die Umgebungsvariable hat Vorrang vor der Datei.

```ini
[DigiKey]
ClientSecret=<Secret>
```

### `Sandbox` {#digikey-sandbox}

- **Typ:** Schalter
- **Standard:** `0`
- **Werte:** `0` oder `1`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `Sandbox=0`, wenn der Schlüssel fehlt.

Die Sandbox von DigiKey (`sandbox-api.digikey.com`) statt der Produktiv-API (`api.digikey.com`) verwenden. Die Sandbox liefert Antworten im richtigen Aufbau, aber nicht unbedingt passende Daten; sie braucht eine eigene Sandbox-App.

```ini
[DigiKey]
Sandbox=1
```

### `Tageslimit` {#digikey-tageslimit}

- **Typ:** ganze Zahl
- **Standard:** `1000`
- **Werte:** Anzahl Abfragen je Tag, `0` bis `100000`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `Tageslimit=1000`, wenn der Schlüssel fehlt.

So viele Abfragen (Suche, Produktdetails) erlaubt sich ElagER je Tag bei DigiKey; DigiKey selbst erlaubt 1000 am Tag und 120 je Minute. ElagER zählt seine Abfragen, liest den Rest aus der Antwort (`X-RateLimit-Remaining`), wartet bei einem kurzen `Retry-After` einmal und stoppt bis zur genannten Zeit, wenn das Tageslimit erreicht ist. Antworten bleiben 24 Stunden gespeichert und kosten dann keine Abfrage. Der Zähler beginnt mit jedem Tag und nach einem Neustart neu.

```ini
[DigiKey]
Tageslimit=800
```

### `Abgleich` {#digikey-abgleich}

- **Typ:** Schalter
- **Standard:** `0`
- **Werte:** `0` oder `1`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `Abgleich=0`, wenn der Schlüssel fehlt.
- **Siehe auch:** [`[DigiKey] AbgleichStunde`](#digikey-abgleichstunde), [`[DigiKey] AbgleichMax`](#digikey-abgleichmax)

Nächtlicher Abgleich der DigiKey-Angebote (Lieferantenangebote mit der Adresse „DigiKey“): Preis und Datum der letzten Webabfrage (`WDatum`) neu, eine Abfrage je Bestellnummer. Läuft im Server, nicht mit `--readonly`.

```ini
[DigiKey]
Abgleich=1
```

### `AbgleichStunde` {#digikey-abgleichstunde}

- **Typ:** ganze Zahl
- **Standard:** `3`
- **Werte:** Stunde `0` bis `23` (Ortszeit)
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `AbgleichStunde=3`, wenn der Schlüssel fehlt.

Stunde, in der der nächtliche Abgleich ([`[DigiKey] Abgleich`](#digikey-abgleich)) einmal am Tag läuft.

```ini
[DigiKey]
AbgleichStunde=2
```

### `AbgleichMax` {#digikey-abgleichmax}

- **Typ:** ganze Zahl
- **Standard:** `200`
- **Werte:** Anzahl Abfragen, `0` bis `100000`
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** sofort: bei jeder Verwendung neu gelesen
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `AbgleichMax=200`, wenn der Schlüssel fehlt.

Höchstens so viele Bestellnummern fragt ein Abgleich aller DigiKey-Angebote ab (nachts oder mit „Alle DigiKey-Angebote abgleichen“; meist ein Aufruf je Nummer, ein erneuertes Token oder eine Wiederholung nach 429 kommen hinzu). Die am längsten nicht geprüften Angebote kommen zuerst, der Rest folgt beim nächsten Mal. Er hört auch auf, wenn [`[DigiKey] Tageslimit`](#digikey-tageslimit) oder das Tageslimit von DigiKey erreicht ist.

```ini
[DigiKey]
AbgleichMax=300
```

## `[Farnell]` {#abschnitt-farnell}

Zugangsdaten der element14 Product Search API; gespeichert, noch nicht ausgewertet.

### `ApiKey` {#farnell-apikey}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Schlüssel der element14 Product Search API
- **Liest:** niemand – nur gespeichert (Einstellungsseite), noch nicht ausgewertet
- **Wirksam:** – (wird noch nicht ausgewertet)
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist

Schlüssel der element14 Product Search API.

```ini
[Farnell]
ApiKey=<Schlüssel>
```

### `Store` {#farnell-store}

- **Typ:** Text
- **Standard:** `de.farnell.com`
- **Werte:** Shop-Domain
- **Liest:** niemand – nur gespeichert (Einstellungsseite), noch nicht ausgewertet
- **Wirksam:** – (wird noch nicht ausgewertet)
- **Schreibt ElagER:** Die Einstellungsseite schreibt beim Speichern `Store=de.farnell.com`, wenn der Schlüssel fehlt.

Farnell-Shop; bestimmt Sprache, Preise und Währung.

```ini
[Farnell]
Store=de.farnell.com
```

## `[TME]` {#abschnitt-tme}

Zugangsdaten der TME-API; gespeichert, noch nicht ausgewertet.

### `Token` {#tme-token}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Token der TME-API
- **Liest:** niemand – nur gespeichert (Einstellungsseite), noch nicht ausgewertet
- **Wirksam:** – (wird noch nicht ausgewertet)
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist
- **Siehe auch:** [`[TME] Secret`](#tme-secret)

Token der TME-API.

```ini
[TME]
Token=<Token>
```

### `Secret` {#tme-secret}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Anwendungsgeheimnis
- **Liest:** niemand – nur gespeichert (Einstellungsseite), noch nicht ausgewertet
- **Wirksam:** – (wird noch nicht ausgewertet)
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist
- **Siehe auch:** [`[TME] Token`](#tme-token)

Anwendungsgeheimnis zu [`[TME] Token`](#tme-token).

```ini
[TME]
Secret=<Secret>
```

## `[LCSC]` {#abschnitt-lcsc}

Zugangsdaten der LCSC Open API; gespeichert, noch nicht ausgewertet.

### `Key` {#lcsc-key}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Schlüssel der LCSC Open API
- **Liest:** niemand – nur gespeichert (Einstellungsseite), noch nicht ausgewertet
- **Wirksam:** – (wird noch nicht ausgewertet)
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist
- **Siehe auch:** [`[LCSC] Secret`](#lcsc-secret)

Schlüssel der LCSC Open API.

```ini
[LCSC]
Key=<Schlüssel>
```

### `Secret` {#lcsc-secret}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Geheimnis zum Schlüssel
- **Liest:** niemand – nur gespeichert (Einstellungsseite), noch nicht ausgewertet
- **Wirksam:** – (wird noch nicht ausgewertet)
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist
- **Siehe auch:** [`[LCSC] Key`](#lcsc-key)

Geheimnis zu [`[LCSC] Key`](#lcsc-key).

```ini
[LCSC]
Secret=<Secret>
```

## Von ElagER ausgewertete Schlüssel der EleLa.ini {#eleladatei}

### `[DB]` {#abschnitt-db}

Nicht in der `elager.ini`, sondern in der `EleLa.ini` (auf dem Server `/etc/elager/elela.ini`, `root:elager` 0640), die ElagER mit EleLa teilt. Von ihr wertet ElagER nur den Abschnitt `[DB]` aus, um die Datenbankverbindung zu bauen (außer mit `--db`); alle anderen EleLa-Parameter zeigt und ändert nur die Einstellungsseite. Gelesen wird sie wie die `elager.ini` (UTF-8 oder Windows-1252, erstes Vorkommen gilt).

#### `Protocol` {#db-protocol}

- **Typ:** Auswahl
- **Standard:** `sqlite-3`
- **Werte:** Werte, die mit `sqlite` beginnen: SQLite; mit `postgres`: PostgreSQL; mit `mysql` oder `mariadb`: MySQL/MariaDB
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Siehe auch:** [`[EleLa] Ini`](#elela-ini), Handbuch: [Installation und Einrichtung]({{< relref "installation.md#konfiguration" >}})

Datenbanktyp, wie EleLa (Zeos) ihn nennt. Andere Protokolle, die EleLa kennt (Firebird, MS SQL Server), lehnt ElagER ab.

```ini
[DB]
Protocol=postgresql
```

#### `HostName` {#db-hostname}

- **Typ:** Text
- **Standard:** `localhost`
- **Werte:** Hostname des Datenbankservers
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung

Datenbankserver (PostgreSQL, MySQL/MariaDB).

```ini
[DB]
HostName=db.example.org
```

#### `Port` {#db-port}

- **Typ:** Port
- **Standard:** 5432 bei PostgreSQL, 3306 bei MySQL/MariaDB
- **Werte:** 0 bis 65535
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung

Port des Datenbankservers.

```ini
[DB]
Port=5432
```

#### `Database` {#db-database}

- **Typ:** Text
- **Standard:** `EleLa.sq3`
- **Werte:** SQLite: Datei, relativ zum Ordner der `EleLa.ini`, `\` erlaubt; sonst Name der Datenbank
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung

Bei SQLite die Datenbankdatei, bei Servern der Name der Datenbank.

```ini
[DB]
Database=EleLa
```

#### `User` {#db-user}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Benutzername
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung

Benutzer beim Datenbankserver.

```ini
[DB]
User=elager
```

#### `Password` {#db-password}

- **Typ:** Text
- **Standard:** leer
- **Werte:** Passwort
- **Liest:** `elager` (Server und seine Befehle)
- **Wirksam:** nach einem Neustart von ElagER; `elager-cli server reload` meldet die Änderung
- **Geheimnis:** ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist

Passwort beim Datenbankserver. Erscheint nie in der Oberfläche oder bei der KI. Ändert sich Protokoll, Server, Port oder Benutzer, während ein Passwort gespeichert ist, verlangt die Einstellungsseite das Passwort neu – das gespeicherte geht nie an einen anderen Server.

```ini
[DB]
Password=<Passwort>
```

## Beispiel {#beispiel}

Eine `elager.ini` für einen Server hinter nginx (Vorlage des Pakets: `/usr/share/doc/elager/examples/elager-server.ini`). Token und Passwörter sind Platzhalter.

```ini
[EleLa]
Ini=elela.ini

[Server]
Bind=127.0.0.1:8484
Proxy=1
Token=<openssl rand -hex 24>
AiUser=KI-Agent
CliSitzung=10

[Dateien]
Handbuch=/var/lib/elager/datasheets
DocRoot=/var/lib/elager/manuals;/var/lib/elager/docs;/var/lib/elager/projects;/var/lib/elager/library
ProjektRoot=/var/lib/elager/projects
DavSchreibbar=/var/lib/elager/projects
Library=/var/lib/elager/library
PathMap=\\server\share\EleLa\Bauteile=/var/lib/elager/datasheets

[Mail]
KiBenutzer=anna
Antwortabruf=5

[Mail.rechnung]
Server=mail.example.org
Port=587
TLS=starttls
PasswortDatei=/etc/elager/mail-rechnung.pass

[KI]
Standard=Lokal
Suche=http://search.example.org:8080

[KI Lokal]
Url=http://ai.example.org:1234/v1
Modell1=qwen3-vl-8b
Modell1.Name=Qwen3 VL
Modell1.Kann=text,bild
Modell1.Rollen=chat,bild
```

## Dateien {#dateien}

- `/etc/elager/elager.ini` – die Datei des Server-Dienstes (`--config`), `root:elager`.
- `~/.config/elager/ElageR.ini` – die Datei eines Einzelplatzes unter Linux (macOS und Windows siehe [Speicherort](#speicherort)).
- `ElageR.ini.bak`, `elager.ini.bak` – die vorige Fassung, geschrieben von der Einstellungsseite.
- `/var/backups/elager/ini/elager.ini.<Kennung>.<UTC-Zeit>.bak` – die letzten 10 Fassungen, wenn der Dienst die Datei an Ort und Stelle schreibt (Server-Paket; Einzelplatz: `~/.local/state/elager/backup/`). Sicherungen früherer Versionen (`~/.local/state/elager/backup/<Name>.<Kennung>.bak`, beim Server-Paket also unter `/var/lib/elager`) lässt ElagER liegen: nach dem Prüfen löschen.
- `EleLa.ini`, `/etc/elager/elela.ini` – die Datenbankverbindung, siehe [`[DB] Protocol`](#db-protocol).
- `/usr/share/doc/elager/examples/elager-server.ini` – Vorlage für den Server.

## Siehe auch {#siehe-auch}

- [Installation]({{< relref "installation.md#konfiguration" >}}) – Konfiguration des Servers
- [Löschen, Sichern, Updates]({{< relref "betrieb.md" >}}) – was zur Datensicherung gehört
- [elager-cli]({{< relref "elager-cli.md" >}}) – die `elager-cli.ini` der Arbeitsplätze
- `man elager`, `man elager.ini`, `man elager-cli`

