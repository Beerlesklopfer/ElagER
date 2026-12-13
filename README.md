# ElageR

Plattformunabhängige Elektronik-Lagerverwaltung, **drop-in kompatibel zu EleLa** (MMVisual), mit moderner Web-Oberfläche und **KI-Schnittstelle (MCP)**.

ElageR arbeitet direkt auf einer bestehenden EleLa-Datenbank (SQLite, PostgreSQL, MySQL/MariaDB). EleLa kann parallel weiterlaufen: Tabellen, Spalten, IDs, `IDGUID`/`IDGUIDT`/`AendDatum` und Lagerbuchungen werden so geschrieben, wie EleLa sie erwartet.

Ein einzelnes Programm (`elager`) enthält Datenbank-Kern, REST-API, Web-GUI und MCP-Server.

Website: https://elager.bernau.family

## Screenshots

Mit einer Demo-Datenbank (erfundene Daten); mehr auf der Website.

| | |
|---|---|
| ![Übersicht mit Lagerwert, Mindestmengen und letzten Buchungen](site/static/img/screens/uebersicht.png) | ![Bauteile mit Kategoriebaum](site/static/img/screens/bauteile.png) |
| Übersicht | Bauteile |
| ![Projekt mit Stückliste und Verfügbarkeit](site/static/img/screens/projekt.png) | ![Einstellungen der KI-Schnittstelle (MCP)](site/static/img/screens/ki-mcp.png) |
| Projekt mit Stückliste | KI-Schnittstelle (MCP) |

## Schnellstart

```sh
# neben der EleLa.ini starten – Verbindung wird aus der INI übernommen
elager                      # läuft im Hintergrund, GUI auf http://127.0.0.1:8484, öffnet den Browser
elager -f                   # im Vordergrund (Strg+C beendet)

# oder mit expliziter Datenbank
elager --db sqlite:///pfad/EleLa.sq3
elager --db 'postgres://user:pass@host/EleLa'

# neue, leere EleLa-kompatible Datenbank
elager new-db Lager.sq3

# laufende Instanzen anzeigen
elager status
```

Wichtige Optionen von `elager serve`:

| Option | Bedeutung |
|---|---|
| `-f`, `--foreground` | im Vordergrund bleiben; ohne diese Option startet `serve` im Hintergrund, meldet PID und Logdatei und kehrt zurück |
| `--log DATEI` | Logdatei des Hintergrundbetriebs (Standard: Linux `~/.local/state/elager/elager.log`, macOS `~/Library/Logs/ElageR/elager.log`, Windows `%LOCALAPPDATA%\ElageR\elager.log`; daneben `elager.pid`) |
| `-m`, `--mcp` | MCP über stdin/stdout (wie `elager mcp`): reicht an die laufende Instanz der Datenbank weiter und startet sie beim eigenen Start bei Bedarf im Hintergrund |
| `--ipc-only` | `serve` ohne HTTP-Server, nur MCP über IPC für `elager --mcp` (nutzt `--mcp` selbst, wenn ohne `--bind` der eingestellte Port belegt ist) |
| `--config DATEI` | eigene Einstellungsdatei `ElageR.ini` (Standard: neben dem Programm, falls vorhanden, sonst Linux `~/.config/elager/ElageR.ini`, macOS `~/Library/Application Support/ElageR/ElageR.ini`, Windows `%APPDATA%\ElageR\ElageR.ini`) |
| `--bind 0.0.0.0:8484` | im Netz erreichbar machen (dann unbedingt `--token` setzen) |
| `--token GEHEIM` | Bearer-Token für `/api` und `/mcp` |
| `--tls-cert DATEI --tls-key DATEI` | HTTPS und WSS statt HTTP (PEM); im Netz empfohlen, sonst geht das Token im Klartext durchs Netz |
| `--user NAME` | Standard-Benutzername für Buchungen (sonst OS-Benutzer) |
| `--readonly` | Datenbank nur lesen |
| `--ai-readonly` | KI darf nur lesen |
| `--ai-user NAME` | Benutzername für KI-Änderungen (Standard `KI-Agent`) |
| `--doc-root DIR` | Verzeichnis, aus dem Projektunterlagen, PDFs, KiCad-/Gerber-Dateien und Datenblätter ausgeliefert werden dürfen (mehrfach möglich; ohne Angabe kein Dateizugriff) |
| `--path-map VON=NACH` | EleLa-Pfade übersetzen, z. B. `'\\PDC\Users=/mnt/pdc'` oder `H:=/mnt/h` (mehrfach möglich; ist das Projektverzeichnis in EleLa leer: `'($P)=/srv/projekte'`) |
| `--manual-dir DIR` | Handbuch-Ordner auf diesem Rechner, für den EleLas `($H)` steht; ElageR liefert die Handbücher daraus selbst aus, die Clients brauchen keinen Zugriff auf die Freigabe. Gilt als `--doc-root` (schaltet den Dateizugriff also auch ohne `--doc-root` ein). ElageR.ini: `[Dateien] Handbuch`. „Hochladen“ in der Bauteilansicht legt Datenblätter unter `($H)\<Typ-Pfad>\` ab, ohne etwas zu überschreiben |
| `--project-root DIR` | Projektordner-Ablage: hierhin entpackt „Projektordner hochladen (ZIP)“ (Projektansicht, `POST /api/projects/{id}/folder-zip`, MCP `upload_project_zip`) einen KiCad-Projektordner und trägt ihn als Projektordner (`projekt.Handbuch`) ein. Muss innerhalb eines `--doc-root` liegen und darf nicht versteckt sein, sonst bleibt das Hochladen mit einer Warnung im Log ausgeschaltet. ElageR.ini: `[Dateien] ProjektRoot`. Grenzen: ZIP bis 256 MiB (MCP 11 MiB, weil eine MCP-Anfrage höchstens 16 MiB groß sein darf), entpackt bis 1 GiB, höchstens 20 000 Einträge; versteckte Einträge (`.git`, `__MACOSX`), Verknüpfungen und Einstellungs-/Datenbankdateien werden übersprungen, unsichere Pfade (`..`, absolute Pfade, Laufwerksbuchstaben) lehnen das ganze ZIP ab. Ein vorhandener Ordner wird nie überschrieben (409; aktualisieren über WebDAV) |
| `--library DIR` | Ordner der eigenen KiCad-Bibliotheken; im Serverbetrieb (im Netz oder mit `--behind-proxy`) als Git-Repository unter `/git/library.git` bereitgestellt, siehe [Bibliotheken (Git)](#bibliotheken-git). ElageR.ini: `[Dateien] Library` |
| `--behind-proxy` | ElageR läuft hinter einem Reverse-Proxy (nginx): jede Anfrage gilt als aus dem Netz, auch auf 127.0.0.1 (Token nötig, Server-Werkzeuge nur mit Token, Origin muss zum weitergereichten Host passen). ElageR.ini: `[Server] Proxy=1`. Siehe „Server hinter nginx“ |

**Hintergrundbetrieb:** `elager serve` startet sich selbst losgelöst vom Terminal neu (Linux/macOS: eigene Sitzung, Windows: ohne Konsole) und wartet, bis der Server antwortet. Schlägt der Start fehl, zeigt es das Ende der Logdatei. Beenden mit `kill <PID>` bzw. `taskkill /F /PID <PID>`. Für systemd (`Type=simple`) oder zur Fehlersuche `-f` verwenden. `elager mcp`, `db` und `new-db` laufen immer im Vordergrund.

**Starter und Dienst (Linux):** Läuft ElageR desselben Benutzers schon auf dem Port, öffnet `elager serve` nur dessen Seite im Browser (Exit 0) – so arbeitet der Desktop-Starter „ElageR“ (`/usr/share/applications/elager.desktop`). Scheitert der Start ohne Terminal, erscheint eine Desktop-Benachrichtigung. Die mitgelieferte User-Unit `/usr/lib/systemd/user/elager.service` startet `elager serve --foreground --no-browser`; das Debian-Paket schaltet sie bei der Erstinstallation für alle Benutzer ein (`systemctl --global enable`, ein Upgrade ändert das nicht). Je Benutzer: `systemctl --user start elager` bzw. `systemctl --user mask --now elager`. In die Instanz eines **anderen OS-Benutzers** auf dem Port steigt ElageR nie ein: Exit 77; mehrere Benutzer brauchen je einen eigenen Port (`[Server] Bind` in der ElageR.ini). Exit 78 heißt „keine Datenbank angegeben“, Exit 79 „diese Datenbank oder dieser Port wird schon von ElageR dieses Benutzers bedient“ (etwa von einem Server, den `--mcp` gestartet hat). Diese drei Codes lösen keinen Neustart aus und lassen die Unit nicht als *failed* stehen. Exit 65 heißt „die Datenbank weist dieses ElageR ab, bis jemand eingreift“ (Erweiterung zu neu, Upgrade-Marker hängt, keine EleLa-Datenbank, SQLite-Datei nicht lesbar): kein Neustart, die Unit zeigt den Fehler. KiCad aus dem Dienst heraus braucht die Anzeige der Desktop-Sitzung (die Unit startet nach `graphical-session.target`). Ohne `--deb` installiert `deploy.sh` Unit und Starter (auch `elager-url.desktop` für den [Link-Helfer](#link-helfer-in-kicad-öffnen-vom-server)) direkt nach `/usr/lib/systemd/user` bzw. `/usr/share/applications`; diese Dateien kennt kein Paket und müssen von Hand entfernt werden.

**Eine Instanz pro Datenbank und pro Port** – andere Datenbanken auf anderen Ports sind nie betroffen. Neben einer Instanz auf PostgreSQL (Port 8484) startet zum Beispiel eine zweite auf einer Test-SQLite (Port 8490) ganz normal; `--mcp` mit `--db` verbindet sich mit der Instanz genau dieser Datenbank.

- **IPC-Kanal:** Jede Instanz meldet sich über einen lokalen IPC-Kanal an.
  - Linux/macOS: Unix-Socket `db-<hash>.sock` bzw. `port-<port>.sock` in `$RUNTIME_DIRECTORY`, sonst `$XDG_RUNTIME_DIR/elager`, sonst `/run/user/<uid>/elager`, sonst `~/.local/state/elager/run`. Nur derselbe Benutzer darf sich verbinden. Verschwindet der Socket, legt der Server ihn binnen 10 s neu an.
  - Die Erkennung gilt je OS-Benutzer: Ein Dienst, der unter einem anderen Benutzer läuft, wird von einem `--mcp` auf dem Desktop nicht gefunden. Mehrbenutzerbetrieb ist ausdrücklich nicht Ziel.
  - Windows: Named Pipe `\\.\pipe\elager-<benutzer>-db-<hash>`. Die Pipes haben noch keine eigene Zugriffsliste und keine Prüfung der Gegenseite; ein anderer lokaler Benutzer könnte die Pipe zuerst anlegen. Unter Windows ElageR daher nur für einen Benutzer je Rechner einsetzen.
  - Die besitzenden `flock`-Sperren liegen in `~/.local/state/elager/locks`.
- **SQLite-Sperre:** Eine SQLite-Datei wird zusätzlich nach Gerät und Inode gesperrt (Sperrdatei ebenfalls in `~/.local/state/elager/locks`; neben der Datenbank wird nichts angelegt). Die Sperren gelten je OS-Benutzer. Unter Windows ist der Schlüssel der kanonische Pfad: Ein Hardlink oder ein anderer Freigabepfad zählt dort als andere Datenbank.
- **Zweiter Start:** Ein zweites `elager serve` für dieselbe Datenbank meldet die laufende Instanz und öffnet deren Oberfläche (mit `-f`: Exit 79). Auf demselben Port wird es mit PID und Datenbank der laufenden Instanz abgewiesen (Exit 79).
- **`--mcp`:** Läuft beim Start des Clients keine Instanz, startet er `elager serve` im Hintergrund (höchstens zweimal; ein bleibender Fehler, erkannt am Exit-Code 65/77/78/79, wird nicht wiederholt und erzeugt keine Desktop-Benachrichtigung). Ohne `--bind` und mit belegtem eingestelltem Port – meist von der Instanz einer anderen Datenbank – läuft dieser Server ohne HTTP (`--ipc-only`, nur MCP über IPC). Endet die Instanz später, startet der Client **keine** neue: Ein gestoppter Server (`kill`, `systemctl --user stop elager`, vor `db install` oder dem Zurückspielen einer Sicherung) bleibt gestoppt. Beim geordneten Beenden verabschiedet sich der Server über IPC; offene Anfragen bekommen einen Fehler – bei einem Werkzeugaufruf „Ergebnis unbekannt – vor Wiederholung prüfen“ –, und der Client verbindet sich von selbst neu, sobald wieder eine Instanz läuft.
- **Befehle:** `elager db install`/`uninstall` verlangen, dass die Instanz vorher beendet wird. `elager status` listet die laufenden Instanzen.
- **Versionsschutz:** Ist die ElageR-Erweiterung in der Datenbank neuer, als das Programm kennt, starten `serve`, Standalone-MCP und `db install`/`uninstall` nicht. Die Meldung nennt beide Schema-Versionen und die ElageR-Version, die zuletzt aktualisiert hat, mit der Bitte, ElageR zu aktualisieren. `db info` funktioniert weiter. Geprüft wird nur beim Start: Ein schon laufendes älteres ElageR merkt ein späteres Upgrade nicht.
- **Upgrade-Marker:** Installation und Upgrade laufen unter einer Markerspalte `upgrade_v<Ziel>_<Rechner>_<ID>_<PID>` in der Hilfstabelle `elager_temp`, das Entfernen unter `uninstall_v0_…`. Die ID benennt den PID-Raum: ein Hash aus Maschinen-ID (`/etc/machine-id`, sonst eine Ersatz-ID im Zustandsordner, je OS-Benutzer) und PID-Namensraum. Die Spalte wird sofort angelegt und nach getaner Arbeit wieder gelöscht.
  - Ein gleichzeitig startendes ElageR derselben Datenbank wartet so lange, insgesamt höchstens `ELAGER_UPGRADE_WAIT` Sekunden (Standard 120). Hintergrundstart und `--mcp` warten entsprechend länger als ihre üblichen 30 s (`ELAGER_START_WAIT`).
  - Bleibt ein Marker stehen, nennt die Meldung Rechner und PID samt Befehl zum Entfernen.
  - Verwaiste Marker räumt ElageR selbst ab: gleiche ID und Prozess beendet, oder der eigene Name, ohne dass dieser Prozess den Marker gesetzt hat (PID nach Absturz neu vergeben). Mit `--readonly` werden sie nur gemeldet. Das wird nur unter Linux entschieden, wenn Maschinen-ID und PID-Namensraum bekannt sind; sonst (etwa ein nicht beschreibbarer Zustandsordner) wird nur gewartet.
  - `elager db uninstall --purge` entfernt `elager_temp` mit, außer ein anderes ElageR hat gerade einen Marker gesetzt.
- **systemd:** Für einen gehärteten Dienst `RuntimeDirectory=elager` setzen. Lässt sich gar kein IPC-Kanal anlegen, läuft ElageR mit Warnung ohne IPC weiter.

Fremde Webseiten haben keinen Zugriff: `/api` und `/mcp` lehnen Anfragen mit fremdem `Origin` ab; bei Bindung an `127.0.0.1` werden nur Loopback-Hostnamen (`localhost`, `127.x.x.x`, `[::1]`) akzeptiert. Ein Reverse-Proxy vor einem Loopback-gebundenen ElageR muss daher den Host nicht durchreichen (bei nginx kein `proxy_set_header Host $host`).

## Oberfläche

Übersicht, Bauteile (Typbaum, Varianten, Lagerplätze, Lieferanten, Bewegungen, Verwendung, Änderungsprotokoll), Lager (Kisten mit Fächer-Raster), Bestellungen (nach Lieferant gruppiert, Einlagern mit VPE und gewichtetem Einkaufspreis), Projekte (Stückliste, Verfügbarkeitsprüfung, Produktion buchen, Fehlteile bestellen, Stückliste direkt aus dem KiCad-Schaltplan oder per BOM-Export, Dokumente, Bilder, Projektordner mit PDF-/KiCad-/Gerber-Filter und ZIP-Download), Adressen, Gehäuse (mit Familienbaum aus dem Typ-Pfad, z. B. IC › DIP), Wissen. Bilder (Reiter „Bilder“ im Bauteil, je Variante, und im Gehäuse-Dialog) lassen sich per Datei, Ziehen oder Strg+V aus der Zwischenablage hinzufügen, als Hauptbild setzen und löschen.

Sprachen: Englisch (Standard), Deutsch, Französisch, Spanisch, Portugiesisch.

## KI-Schnittstelle (MCP)

ElageR spricht das Model Context Protocol – 70 Werkzeuge zum Suchen, Prüfen und (wenn erlaubt) Buchen, Bestellen und Pflegen der Stammdaten. Änderungen der KI werden unter eigenem Benutzernamen protokolliert.

**Stammdaten und Bilder:** `create_package`/`update_package` (Gehäuse), `update_part`, `update_variant` (nur übergebene Felder ändern sich, `null` leert ein Feld). `add_photo` speichert ein Bild (JPG, PNG, GIF, BMP, max. 10 MiB) zu Bauteil, Variante, Gehäuse, Kiste, Adresse, Projekt oder Kategorie: aus einer Datei auf dem Server (`path`), als Base64 (`data`) oder aus der Zwischenablage der Desktop-Sitzung des Servers (`clipboard: true`; Linux `wl-paste`/`xclip`, Windows PowerShell, macOS `pngpaste`). `list_photos`, `set_photo` (Hauptbild, auch ein Bild eines anderen Eintrags) und `delete_photo` ergänzen das. `list_datasheets` listet die Datenblätter eines Bauteils und seiner Varianten (Dateien in der Datenbank oder Verweise). `add_datasheet` legt eines an: mit `download: true` (Standard) lädt ElageR die Datei von der http(s)-Adresse (höchstens 64 MiB, 30 s, 5 Weiterleitungen) und speichert sie in der Datenbank, Webseiten statt Dateien (Download-Sperren) werden abgelehnt, im Netz ohne Token ist das Herunterladen gesperrt; mit `download: false` wird nur der Verweis eingetragen; ohne `url` sucht `search: true` das Datenblatt über die eingerichtete Suchmaschine und speichert den ersten Treffer, der sich als PDF herunterladen lässt (Sperrseiten werden übersprungen). `web_search` (nur lesend) fragt die Suchmaschine direkt, PDF-Adressen zuerst. Gehäuse-Familien stehen wie in EleLa als Pfad im Typ (`IC/DIP`): `list_package_families`, `list_packages` mit `family`, `rename_package_family`.

**Netzwerk (Streamable HTTP):** `http://<host>:8484/mcp`

```sh
claude mcp add --transport http elager http://127.0.0.1:8484/mcp
```

**WebSocket:** `ws://<host>:8484/mcp/ws` (mit `--tls-cert`: `wss://`), eine JSON-RPC-Nachricht je Textrahmen, Token als `Authorization: Bearer` der Upgrade-Anfrage.

**Fernsteuerung der Oberfläche:** Jeder offene Browser-Tab hält einen WebSocket zur Instanz (`/api/ui/ws`) und meldet, welche Seite er zeigt. Mit `ui_status`, `ui_navigate`, `ui_open`, `ui_search` und `ui_notify` zeigt die KI eine Seite, öffnet ein Bauteil, Projekt, eine Kiste oder Adresse, tippt in die Suche und zeigt Meldungen an, standardmäßig im zuletzt benutzten Tab des eigenen Benutzers (`--user` des MCP-Clients, sonst der Benutzer der Instanz; `user` wählt einen anderen, `"*"` jeden, `client_id` genau einen Tab). Daten ändern diese Werkzeuge nicht; eine Seite mit ungespeicherten Eingaben oder offenem Dialog wird nicht verlassen (das Kamera-Popup schließt die KI vorher). Was ein Tab zurückmeldet, erreicht die KI nur als bekannte Felder mit kurzen Texten. Abschaltbar je Browser in den Einstellungen; im Netz nur mit Token.

**Kamera:** Mit `camera_snapshot` holt die KI ein Bild von jeder Kamera, die am Arbeitsplatz über den Kamera-Knopf oben rechts eingeschaltet ist (z. B. ein USB-Mikroskop), um Bauteile zu erkennen. Nur die KI des Benutzers, dem der Tab gehört, bekommt Bilder (nach der Benutzerangabe der Clients; das schützt vor Versehen, nicht vor jemandem, der den Token hat). Der Browser nimmt sie nur auf Anfrage auf; ElageR speichert sie nicht, der KI-Client behält sie aber im Gesprächsverlauf. Solange ein ElageR-Tab offen ist, bleibt die gewählte Kamera eingeschaltet (Kamera-LED an); die Auswahl gilt für alle Tabs dieses Browsers. Voraussetzung sind die Fernsteuerung und https:// oder localhost. Im Kamera-Popup lässt sich die KI auch direkt fragen ("KI fragen"): Die Frage wartet in ElageR, bis die KI sie mit `ui_requests` abholt. Die KI fragt dafür regelmäßig nach, z. B. mit `/loop`, und antwortet mit `ui_notify`; Fragen und Antworten bleiben als Verlauf im Kamerafenster stehen (auch nach dem Neuladen, „Verlauf leeren“ löscht ihn). Der Verlauf liegt 24 Stunden im Speicher des Servers unter dem Benutzernamen des Tabs (nicht in der Datenbank, weg nach einem Neustart); wer sich mit demselben Benutzernamen verbindet, sieht ihn – ohne Anmeldung gilt dafür dasselbe Vertrauen wie für die Kamerabilder. Mit `camera_read_code` liest die KI QR-Codes, Data Matrix und Barcodes im aktuellen Kamerabild (z. B. LCSC-Tütenetiketten beim Einsortieren) direkt auf dem Server; läuft gerade das Livebild, nimmt sie dessen neuestes Bild. Das Werkzeug liest nur und legt nichts an.

**KI-Chat (lokale KI):** Im Kamera-Fenster fragt ElageR selbst ein Sprachmodell über eine OpenAI-kompatible Schnittstelle (z. B. [Eliezer](https://eliezer.bernau.family/) oder LM Studio auf Port 1234). Die Server richtet man in den Einstellungen unter „KI → KI-Chat (lokale KI)“ ein (Name, Adresse, Modell aus der Liste des Servers, API-Schlüssel, optional CA-Datei, Standard-Server, SearXNG-Adresse); gespeichert wird in der ElageR.ini als `[KI <Name>]`. Der API-Schlüssel wird nie angezeigt. Die Befehle zum Einrichten der MCP-Clients stehen unter „KI → KI-Schnittstelle (MCP)“.

**Lokal (stdio)**, z. B. Claude Code oder Claude Desktop. `-m`/`--mcp` öffnet die Datenbank nicht selbst, sondern reicht stdin/stdout an die laufende ElageR-Instanz dieser Datenbank weiter (IPC). Läuft keine, startet es `elager serve` im Hintergrund (ohne Browser, nur mit den neutralen Optionen `--config`, `--ini`, `--db`, `--doc-root`, `--path-map`, `--manual-dir`, `--project-root`, `--bind`, `--log`, `--user`, `--token`, `--ai-user`) und verbindet sich dann; die Instanz läuft danach weiter. `--readonly`/`--ai-readonly` am Client schränken nur dessen Sitzung ein. Endet die Instanz, bekommen offene Anfragen einen JSON-RPC-Fehler (bei Werkzeugaufrufen „Ergebnis unbekannt – vor Wiederholung prüfen“); der Client startet dann selbst keine Instanz, sondern verbindet sich neu, sobald wieder eine läuft, und wiederholt den MCP-Handshake (Einzelheiten oben unter „Eine Instanz pro Datenbank und pro Port“). (`ELAGER_MCP_STANDALONE=1` stellt das alte Verhalten mit eigener Datenbankverbindung her – nur für Tests.)

```sh
claude mcp add --scope user elager -- /usr/bin/elager --mcp --ini /pfad/EleLa.ini
```

```json
{ "mcpServers": { "elager": { "command": "/usr/bin/elager", "args": ["--mcp", "--ini", "/pfad/EleLa.ini"] } } }
```

## Datenbank-Erweiterung (optional)

```sh
elager db info        # Verbindung, EleLa-Version, Erweiterung
elager db ddl         # DDL anzeigen
elager db install     # Trigger für Zeitstempel/Benutzer + Audit-Tabelle elager_audit
elager db uninstall [--purge]
```

Die Trigger stempeln `AendDatum`/`IDGUID`/`IDGUIDT` auch bei Änderungen durch EleLa oder andere Programme und schreiben ein Änderungsprotokoll mit Benutzer. Die EleLa-Tabellen selbst werden nicht verändert.

## Bauen und installieren

`deploy.sh` (bash) und `deploy.fish` (fish) tun dasselbe: Oberfläche bauen (`npm ci`, `npm run build`), Programm bauen (`cargo build --release`), Pakete nach `dist/` legen und nach `/usr/bin/elager` installieren (fragt nach dem sudo-Passwort).

```sh
./deploy.sh                    # bauen, Pakete erzeugen, mit sudo install nach /usr/bin/elager
./deploy.sh --no-install       # nur bauen und Pakete erzeugen
./deploy.sh --install-only     # nicht bauen, vorhandenes target/release/elager installieren
./deploy.sh --deb              # über das Debian-Paket installieren (sudo dpkg -i)
./deploy.sh --rerun            # danach laufende Server neu starten (gleiche Argumente)
./deploy.sh --run -- --ini /opt/EleLa/EleLa.ini   # danach im Hintergrund starten
fish deploy.fish --no-install  # dasselbe mit fish
```

In `dist/` entstehen `elager-<version>-linux-x86_64.tar.gz` (Programm, README, LICENSE, Changelog, Handbuchseiten aus `man/`), `elager_<version>_amd64.deb` (nur wenn `dpkg-deb` vorhanden ist; `/usr/bin/elager`, Handbuchseiten unter `/usr/share/man`) und `SHA256SUMS`. Ohne `--deb` werden die Handbuchseiten ebenfalls nach `/usr/share/man` installiert. Ohne `--run`/`--rerun` wird ein laufender Server nicht angehalten: ihn danach selbst neu starten (PID mit `ss -ltnp | grep elager` oder aus `~/.local/state/elager/elager.pid`). `--rerun` beendet die laufenden Server aus `/usr/bin/elager` (nur solche, die auf einem Port lauschen – MCP-Instanzen über stdio bleiben unberührt) per PID und startet sie mit denselben Argumenten, im selben Arbeitsordner und mit denselben `ELAGER_*`-Variablen im Hintergrund neu; Argumente nach `--` ersetzen die bisherigen. Das Skript selbst nie mit `sudo` starten. Der in Claude Code eingetragene MCP-Server nutzt `/usr/bin/elager`.

### CI, Releases und Website

- **CI** (`.github/workflows/ci.yml`): Jeder Pull Request und jeder Push auf `development` baut die Oberfläche und führt `cargo test` aus.
- **Releases** (`.github/workflows/release.yml`): Ein Tag `v<version>` (muss zur Version in `Cargo.toml` passen) baut `elager-<version>-linux-x86_64.tar.gz`, `elager_<version>_amd64.deb` (über `./deploy.sh --no-install`), `elager-<version>-1.x86_64.rpm` (`packaging/rpm/build-rpm.sh`, aus dem Debian-Paket), `elager-<version>-windows-x86_64-setup.exe` (Inno Setup, `packaging/windows/elager.iss`) und `elager-<version>-windows-x86_64.zip` samt `SHA256SUMS` und legt das GitHub-Release an (Text aus dem Abschnitt `## [<version>]` des Changelogs; über 120 000 Zeichen wird er an einem Zeilenende gekürzt und verweist auf den Changelog, weil GitHub längere Texte ablehnt). Ein Push auf `main` baut Pakete der Version `<version>+git<N>.<hash>` (N Commits seit dem Tag; Dateinamen mit `.git<N>.<hash>`, weil GitHub `+` in Dateinamen ersetzt) und hängt sie mit eigener `SHA256SUMS-main` an das bestehende Release `v<version>`; ältere main-Builds dieses Releases werden entfernt, die Dateien des Tags bleiben. Diese Programme sind also neuer als der Tag, an dem sie hängen; `elager --version` zeigt die Version mit Zusatz (`ELAGER_VERSION_SUFFIX` beim Bauen, auch für `deploy.sh`). dpkg und rpm sortieren sie nach der Version und vor der nächsten. Gibt es das Release noch nicht, bricht der Lauf ab. Signiert (`.asc` für `elager-install-deb`) wird in der CI nicht.
- **Website und Paketquellen** (`.github/workflows/pages.yml`): Hugo baut `site/` für https://elager.bernau.family; dazu kommen eine apt-Quelle (`/apt`) und eine dnf-Quelle (`/rpm`) mit den Paketen aller veröffentlichten Releases (`packaging/repo/build-repos.sh`), signiert mit dem Schlüssel aus dem Secret `ELAGER_REPO_GPG_PRIVATE_KEY`. Fehlt das Secret oder hat noch kein Release Pakete, erscheint die Website ohne Paketquellen und mit Warnung – unsigniert oder leer wird nichts veröffentlicht. Die Download-Tabelle verlinkt die Dateien des neuesten Release direkt; die Version holt der Workflow mit `gh release view` (`HUGO_PARAMS_VERSION`), ohne Release verweist die Seite auf die Release-Liste. Vorschau: `hugo server --source site`, mit Links z. B. `HUGO_PARAMS_VERSION=0.2.0 hugo server --source site`.

## Server hinter nginx

Für einen zentralen Server (z. B. den PDC) bringt das Debian-Paket alles mit, eingeschaltet wird nichts davon automatisch:

- `/usr/lib/systemd/system/elager-server.service`: System-Dienst unter dem Benutzer `elager` (angelegt über `/usr/lib/sysusers.d/elager.conf`), startet `elager serve --behind-proxy --config /etc/elager/elager.ini` auf 127.0.0.1:8484. Ein Paket-Update startet den laufenden Dienst neu.
- `/etc/elager`: Konfiguration des Dienstes, `elager.ini` und `elela.ini` (Datenbankverbindung). Beide gehören `root:elager` mit Modus 0640: Der Dienst liest sie, ändern kann er sie nicht (die Einstellungsseite zeigt sie gesperrt). Geändert wird per `sudoedit`, danach den Dienst neu starten. Sollen Einstellungen wie die KI-Server im Browser änderbar sein, nur `elager.ini` für die Gruppe beschreibbar machen (`sudo chmod 0660 /etc/elager/elager.ini`); der Dienst darf genau diese Datei schreiben (`ReadWritePaths`) und schreibt sie an Ort und Stelle (Sicherung der vorigen Fassung unter `/var/lib/elager/.local/state/elager/backup/`). Hinter nginx lassen sich im Browser nur KI-Server, Websuche und Shop-Zugänge ändern; `[Server]`, `[Dateien]` und `[EleLa]` bleiben `sudoedit` vorbehalten. Wer die Datei auf andere Weise ersetzt (z. B. `install`, `sed -i`), startet den Dienst danach neu, sonst schreibt er in die alte Fassung. Den Ordner nicht freigeben, er bleibt `root:root` 0755: Im selben Ordner liegt der Signaturschlüssel von `elager-install-deb`, mit dem Root Pakete installiert.
- `/var/lib/elager`: Daten des Dienstes: Zwischenspeicher und die Ordner der alten EleLa-Freigabe mit englischen Namen: `datasheets` (Bauteile), `pictures` (Bilder), `docs` (Doku), `devices` (Geräte), `manuals` (Handbuch), `library` (Library), `projects` (Projekte), `templates` (Vorlagen). systemd legt sie beim Start an.
- `/etc/nginx/sites-available/elager.conf`: nginx-Site (HTTPS, Weiterleitung von HTTP, WebSocket für Oberfläche und MCP, `proxy_buffering off`, 660 s Zeitgrenze für den KI-Chat, Uploads bis 80 MB, Zugriffslog ohne Query-Strings, damit kein Lese-Schlüssel darin landet). Konfigurationsdatei des Pakets: eigene Änderungen bleiben bei Updates erhalten.
- `/usr/sbin/elager-install-deb`: installiert nur ElageR-Pakete mit gültiger Signatur (`<paket>.deb.asc`) von einem Schlüssel in `/etc/elager/deb-signing.gpg`. Geprüft und installiert wird eine Kopie, die nur Root gehört.
- `/usr/share/doc/elager/examples/elager-server.ini`: Vorlage für `/etc/elager/elager.ini` mit `Proxy=1`, Handbuch-Ordner, Dateiordnern und Pfad-Zuordnungen für die alten `\\PDC\…`-Pfade.
- `/usr/share/doc/elager/examples/sudoers-elager`: sudo-Rechte für die Gruppe `elager-admin`, kein `ALL`: Dienst starten/stoppen/einschalten, `nginx -t` und nginx neu laden, signierte Pakete über `elager-install-deb` installieren, `sudoedit` der beiden Ini-Dateien. Nicht enthalten sind die nginx-Site (nginx schreibt Logs als Root, wer eine Site bearbeitet, kann so jede Datei als Root schreiben), `dpkg`/`apt` direkt, `journalctl` und `systemctl status` (Shell über den Pager; beide gehen ohne sudo).

Einrichten (als Root bzw. mit `sudo`):

```sh
sudo install -m 0640 -o root -g elager /usr/share/doc/elager/examples/elager-server.ini /etc/elager/elager.ini
sudo install -m 0640 -o root -g elager /dev/null /etc/elager/elela.ini
sudoedit /etc/elager/elela.ini                 # Datenbankverbindung (wie EleLa.ini)
sudoedit /etc/elager/elager.ini                # Token setzen
# Dateien der alten Freigabe kopieren, danach dem Dienst übergeben:
sudo rsync -a /pfad/zur/freigabe/Bauteile/ /var/lib/elager/datasheets/
sudo chown -R elager:elager /var/lib/elager
sudo systemctl enable --now elager-server.service
sudoedit /etc/nginx/sites-available/elager.conf # server_name und Zertifikat
sudo ln -s /etc/nginx/sites-available/elager.conf /etc/nginx/sites-enabled/
sudo nginx -t && sudo systemctl reload nginx.service
# sudo-Rechte für die Gruppe elager-admin
sudo groupadd --system elager-admin && sudo usermod -aG elager-admin <benutzer>
sudo install -m 0440 -o root -g root /usr/share/doc/elager/examples/sudoers-elager /etc/sudoers.d/elager
sudo visudo -cf /etc/sudoers.d/elager
# Signaturschlüssel für Updates hinterlegen (öffentlicher Schlüssel, binär)
sudo install -d -m 755 /etc/elager
gpg --export <schlüssel-id> | sudo tee /etc/elager/deb-signing.gpg >/dev/null
sudo chmod 644 /etc/elager/deb-signing.gpg
```

Updates: auf dem Build-Rechner mit `ELAGER_SIGN_KEY=<schlüssel-id> ./deploy.sh --no-install` bauen (legt `dist/elager_<version>_amd64.deb.asc` dazu), beide Dateien auf den Server kopieren, dort `sudo elager-install-deb elager_<version>_amd64.deb`.

Hinweise: ElageR prüft, dass die Origin eines Browsers zum Host passt. Deshalb ElageR unter einem eigenen Hostnamen ausliefern, nicht unter einem Unterpfad, und ohne ausdrücklichen Port aufrufen (`https://elager.lan/`). `listen … http2` in der Site funktioniert auch vor nginx 1.25.1; neuere Versionen warnen und bevorzugen `http2 on;`. USB-Etikettendrucker am Server gehen mit dem abgeschotteten Dienst nicht (kein Gerätezugriff), Netzwerkdrucker und CUPS schon; für USB per `systemctl edit elager-server` `PrivateDevices=no`, `DeviceAllow=char-usb_device rw` und `SupplementaryGroups=lp` setzen. Es darf nur ein ElageR je Datenbank laufen: die Instanzen auf den Arbeitsplätzen beenden (`systemctl --user mask --now elager`) und auf dem Server den Benutzerdienst für Anmeldungen abschalten (`sudo systemctl --global disable elager`). Ohne `[Server] Token` und ohne angelegte Benutzer kann jeder, den nginx durchlässt, lesen und buchen: vor dem Freischalten den ersten Administrator anlegen (siehe „Anmeldung und Rollen“).

## Anmeldung und Rollen

Browser melden sich mit eigenen ElageR-Benutzern an (Tabelle `elager_benutzer`, ab ElageR-Erweiterung v14; mit EleLas `storeuser` hat sie nichts zu tun). MCP-Clients und Skripte behalten den Token (`[Server] Token`, `Authorization: Bearer …`).

- **Wann eine Anmeldung nötig ist:** Ein Server auf 127.0.0.1 ohne `--behind-proxy` und ohne Token bleibt offen wie bisher (dieser Rechner). Im Netz bzw. hinter nginx gilt: gültiger Token **oder** Sitzungs-Cookie einer Anmeldung. Solange es keinen Benutzer gibt, bleibt ein Server ohne Token offen wie bisher (mit Warnung im Log); sobald es einen gibt (auch einen gesperrten), zeigt die Oberfläche ohne Token die Anmeldeseite, und das bleibt so – auch wenn die Datenbank beim Prüfen nicht antwortet. `/mcp` nimmt nie ein Sitzungs-Cookie, nur den Token.
- **Sitzung:** `POST /api/login` mit Name und Kennwort setzt ein Cookie (`HttpOnly`, `SameSite=Strict`, `Path=/`, `Secure` bei HTTPS bzw. hinter dem Proxy), `POST /api/logout` beendet es, `GET /api/me` sagt, wer angemeldet ist. Sitzungen liegen im Speicher des Servers (32 zufällige Bytes): Sie enden nach 12 Stunden ohne Anfrage, spätestens nach 7 Tagen und mit jedem Neustart. Ein gesperrter Benutzer oder ein neues Kennwort beendet die offenen Sitzungen sofort, eine geänderte Rolle gilt spätestens nach einer Minute. Für eine Anmeldung schreibt die Oberfläche `X-ElageR-User` nicht mehr vor: Gebucht wird unter dem angemeldeten Namen.
- **Kennwörter:** argon2id, mindestens 8 Zeichen. Der Hash verlässt den Server nie (keine Ausgabe in API, MCP oder Änderungsprotokoll). Unbekannter Name, falsches Kennwort und gesperrter Benutzer bekommen dieselbe Meldung. Nach 5 Fehlversuchen je Name und Adresse bzw. 20 je Adresse in 15 Minuten wird die Anmeldung von dieser Adresse für den Rest dieser Zeit abgelehnt (von anderswo kann niemand einen Benutzer aussperren); die Adresse kommt hinter dem Proxy aus `X-Forwarded-For` (letzter Eintrag, nur wenn der Proxy auf diesem Rechner läuft), sonst von der Verbindung. Dazu bremst jedes Konto für sich, über alle Adressen zusammen: Nach 3 Fehlversuchen wartet der nächste Versuch 1 s, dann 2, 4, 8 … Sekunden (a·xⁿ, höchstens 15 Minuten) nach dem letzten Fehlversuch; eine gelungene Anmeldung beendet die Bremse, nach 24 Stunden ohne Fehlversuch ist sie vergessen. Von einer Adresse, von der sich der Benutzer in den letzten 30 Tagen angemeldet hat, wird nicht gebremst: Wer anderswo rät, sperrt den Besitzer nicht aus. Das eigene Kennwort beim Ändern wird nicht gebremst (nur gezählt). Verteiltes Raten über viele Adressen wird so langsam. Höchstens 3 Kennwortprüfungen laufen gleichzeitig; bei Andrang antwortet der Server mit 429.
- **Proxy und `Secure`:** Hinter dem Proxy setzt ElageR das Cookie mit `Secure`, außer der Proxy meldet `X-Forwarded-Proto: http`. Der Proxy muss deshalb `X-Forwarded-Proto` senden (die mitgelieferte `nginx-elager.conf` tut es); ohne HTTPS hält der Browser ein `Secure`-Cookie sonst nicht.
- **Schutz vor fremden Seiten:** Ändernde Anfragen mit Cookie brauchen eine passende `Origin` (wie die bestehende Origin-Prüfung), sonst 403.
- **Rollen und Rechte** (Tabelle `elager_rolle`, frei anlegbar): Lesen darf jede Rolle. Darüber hinaus gibt es die Rechte `bestand` (buchen, Lagerplätze, Umlagern, Kisten), `teile` (Bauteile, Varianten, Gehäuse, Adressen, Datenblätter, Bilder), `bestellungen` (Bestellungen, Lieferantenangebote, Preise), `projekte` (Projekte, Stücklisten-Import, Revisionen, CAD-Dateien), `drucken` (Etiketten, Kanban), `einstellungen` (Einstellungen, Drucker) und `benutzer` (Benutzer und Rollen). Mitgeliefert: `admin` (alles), `lager` (bestand, teile, drucken), `entwickler` (projekte, teile, drucken), `buchhaltung` (bestellungen; den Lagerwert liest jede Rolle) und `lesen` (nur lesen). Der Server prüft jede ändernde Anfrage gegen eine Tabelle Endpunkt → Recht; was dort fehlt, braucht `einstellungen`. Fehlt ein Recht, kommt 403 mit Meldung. Es muss immer einen aktiven Benutzer mit dem Recht `benutzer` geben: Der erste Benutzer braucht so eine Rolle, der letzte lässt sich weder sperren noch herabstufen, und keine Rolle verliert dieses Recht, solange sie die letzte damit ist.
- **`einstellungen` und `benutzer`:** `einstellungen` erlaubt Drucker, Etikettenmedien und in den Einstellungen die Shop-Schlüssel (DigiKey, Farnell, LCSC, Mouser, TME). Alles, was einer Übernahme des Servers gleichkäme, braucht `benutzer` (also praktisch `admin`): `[Server]` mit dem Token, `[EleLa]` und die EleLa.ini mit der Datenbankverbindung, der Datenbank-Verbindungstest, alles, womit der Server eine frei gewählte Adresse anspricht (KI-Verbindungstest, Modellabfrage und Bildtest, Druckerstatus und Druckersuche, Status oder Prüfung eines nicht eingerichteten Druckers, Anschluss und Adresse eines Druckers anlegen oder ändern, Datenblätter von Adressen im internen Netz herunterladen – öffentliche Adressen genügt `teile`; den Status eingerichteter Drucker und ihre übrigen Felder bearbeitet `einstellungen`), `[Dateien]` (welche Ordner lesbar sind) und `[KI …]` (wohin die gespeicherten KI-Schlüssel gehen). Die Ordnerauswahl zeigt ohne `einstellungen` nur die freigegebenen Ordner. Den Lese-Schlüssel für Bild-Links bekommen nur Token-Clients.
- **Benutzer und Rollen verwalten:** über die REST-Schnittstelle (`/api/users`, `/api/roles`; mit Recht `benutzer`, lokal oder mit Token), die Oberfläche (Einstellungen → Benutzer) oder die Kommandozeile.

Erster Administrator per Kommandozeile (Kennwort wird ohne Echo abgefragt, nie als Argument übergeben; ohne Terminal gilt die erste Zeile der Standardeingabe):

```sh
elager user add anna               # der erste Benutzer wird admin, weitere lesen (--role …)
elager user list
elager user passwd anna
elager user disable bob          # enable hebt die Sperre auf
# beim System-Dienst als dessen Benutzer:
sudo -u elager elager --config /var/lib/elager/ElageR.ini user add anna --role admin
```

Läuft für die Datenbank eine ElageR-Instanz (desselben OS-Benutzers), führt sie den Befehl über IPC aus (es bleibt bei einem Prozess je Datenbank); sonst öffnet der Befehl die Datenbank selbst wie `db install` und hebt eine ältere Erweiterung vorher auf v15. Das Kennwort wird schon im Befehl verschlüsselt.

## Projektordner über WebDAV (KiCad)

Damit KiCad auf den Arbeitsplätzen die Projektordner auf dem Server öffnen und speichern kann, bietet ElageR die freigegebenen Ordner (`--doc-root` bzw. `[Dateien] DocRoot`) unter `/dav/` per WebDAV an, lesend und schreibend. Jeder freigegebene Ordner ist ein Ordner unter `/dav/` (sein letzter Namensteil, bei Gleichheit mit `-2`, `-3` …); ohne freigegebenen Ordner antwortet `/dav/` mit 404. Im Projekt unter „Projektordner“ zeigt „WebDAV-Adresse für KiCad“ die Adresse des Projektordners zum Kopieren.

- **Einbinden:** Linux (GNOME Dateien → Andere Orte → Mit Server verbinden, oder davfs2): `davs://elager.lan/dav/projects/Mein Projekt/`. Windows (Explorer → Netzlaufwerk verbinden): `\\elager.lan@SSL\dav\projects\Mein Projekt`. macOS (Finder → Gehe zu → Mit Server verbinden): `https://elager.lan/dav/projects/`. Anmeldung mit ElageR-Benutzername und Kennwort.
- **Anmeldung:** Benutzername und Kennwort (HTTP Basic) gegen die ElageR-Benutzer, mit derselben Sperre bei Fehlversuchen wie die Anmeldeseite; eine gelungene Prüfung merkt sich der Server 5 Minuten (oder bis Benutzer oder Rollen sich ändern). Basic nimmt ElageR nur über HTTPS an (eigenes TLS, oder hinter dem Proxy, der `X-Forwarded-Proto: https` meldet – fehlt der Kopf, gilt die Verbindung als unverschlüsselt) oder vom selben Rechner; über unverschlüsseltes HTTP aus dem Netz kommt 403 mit Hinweis. Ein Sitzungs-Cookie der Oberfläche und der Token (`Authorization: Bearer`) gelten ebenfalls.
- **Rechte:** Lesen darf jede Rolle, Schreiben (PUT, DELETE, MKCOL, COPY, MOVE, LOCK, PROPPATCH) braucht das Recht `projekte` – und nur unterhalb der Ordner aus `[Dateien] DavSchreibbar` (`--dav-writable`, Liste wie `DocRoot`, z. B. `DavSchreibbar=/var/lib/elager/projects`). Ohne Eintrag ist WebDAV nur lesbar; ein Eintrag außerhalb der freigegebenen Ordner oder in einem versteckten Ordner wird beim Start mit Warnung ignoriert. Geprüft wird der echte Pfad, bei MOVE Quelle (sie wird gelöscht) und Ziel, bei COPY das Ziel; einen beschreibbaren Ordner selbst löscht oder verschiebt WebDAV nicht. Die Oberfläche sagt bei der WebDAV-Adresse, wenn ein Projektordner nur lesbar ist. Ein Server auf 127.0.0.1 ohne Proxy schreibt (in diesen Ordnern) wie die übrige Oberfläche ohne Anmeldung; ein Server im Netz ohne Benutzer und ohne Token liest offen, schreibt über WebDAV aber nie anonym. Jede Änderung steht mit Benutzer im Log (`WebDAV PUT … von anna`), denn Dateien stehen nicht im Änderungsprotokoll der Datenbank.
- **Herkunft:** Wie bei `/api` prüft `/dav/` Host und Origin: Ein Server auf 127.0.0.1 nimmt nur Anfragen an einen Loopback-Namen an (Schutz vor DNS-Rebinding), und jede ändernde Anfrage mit fremder `Origin` wird abgelehnt, egal wie angemeldet. Mit dem Sitzungs-Cookie der Oberfläche braucht eine Änderung die eigene Seite als `Origin`.
- **Grenzen:** Jeder Pfad bleibt in seinem Ordner, auch über Symlinks und beim Ziel von MOVE/COPY. Versteckte Einträge (alles mit `.` am Anfang: `.git` mit den freigegebenen Revisionen, `.local`, `.ssh` …) sowie Einstellungs- und Datenbankdateien (`.ini`, `.db`, `.env`, `.pem` …) fehlen in jeder Auflistung, lesen sich als 404 und lassen sich nicht schreiben (403) – auch `._*` und `.DS_Store` vom Mac nicht, der Finder kommt damit zurecht. Ein Ordner mit Git-Repository lässt sich über WebDAV weder löschen noch verschieben oder überschreiben, der freigegebene Ordner selbst auch nicht. Enthält ein Ordner versteckte Dateien (z. B. `.DS_Store`), lehnt WebDAV Löschen und Überschreiben mit 409 ab, statt ihn halb zu löschen. Symlinks, die aus dem Ordner führen, fehlen in Auflistungen. Auf einem Windows-Server gelten zusätzlich die Regeln der Oberfläche (versteckte und Systemdateien, `AppData`), und Namen mit `:`, mit `.` oder Leerzeichen am Ende oder Kurznamen wie `PROGRA~1` sind gesperrt. Dateien bis 256 MiB; sie werden in eine temporäre Datei im Zielordner geschrieben und erst vollständig umbenannt (Rechte einer ersetzten Datei bleiben). WebDAV-Sperren (LOCK) sind nur vorgetäuscht, wie bei den meisten Datei-Servern; vor zwei Leuten am selben Projekt schützt die Sperre des Projektordners (unten), die KiCad über seine `~….lck`-Dateien selbst setzt.
- **Freigegebene Ordner:** Nie das Heimatverzeichnis des Dienstes als Ganzes freigeben oder beschreibbar machen (beim System-Dienst `/var/lib/elager` mit `.local/state/elager/backup`), sondern Unterordner wie `/var/lib/elager/projects` (so in der Vorlage `elager-server.ini`, dort auch `DavSchreibbar`). Versteckte Ordner bleiben zwar gesperrt, ein Unterordner ist trotzdem die sichere Wahl.
- **Sperre eines Projektordners:** Ein Projektordner (der oberste Ordner unter einem `DavSchreibbar`-Ordner, mit allem darin) lässt sich für einen Benutzer sperren. Das tut KiCad selbst: Öffnet jemand das Projekt aus dem eingebundenen Ordner (gvfs, rclone, davfs2, Windows-Netzlaufwerk), legt KiCad seine Sperrdateien an (`~<Datei>.lck`, z. B. `~Netzteil.kicad_pro.lck` beim Öffnen des Projekts, `~Netzteil.kicad_pcb.lck` und `~Netzteil.kicad_sch.lck` in den Editoren). Legt ein angemeldeter Benutzer so eine Datei über WebDAV an (PUT, LOCK, Ziel von MOVE/COPY), sperrt ElageR den Projektordner für ihn – vor dem Schreiben der Datei, so bekommt von zwei Leuten nur einer die Sperre, beim anderen scheitert schon die Sperrdatei mit 423 und KiCad meldet das Projekt als nicht beschreibbar. Inhaber ist der angemeldete ElageR-Benutzer, nicht der Inhalt der Datei (KiCad schreibt Rechner- und OS-Benutzernamen hinein). Löscht der Inhaber die letzte Sperrdatei im Projektordner (DELETE oder MOVE weg, KiCad schließt das Projekt), ist der Ordner wieder frei. Sperrdateien vom Token oder von „diesem Rechner“ sperren nichts (kein Benutzer); Sperrdateien eines eingebetteten `DavSchreibbar`-Projektordners zählen nur für diesen. Verschwindet die letzte Sperrdatei auf anderem Weg (Unterordner gelöscht, direkt auf dem Server), bleibt die Sperre, bis sie in ElageR aufgehoben wird; umgekehrt gibt das Schließen von KiCad auch eine von Hand gesetzte Sperre desselben Benutzers frei. Solange er gesperrt ist, lehnt WebDAV jedes Schreiben anderer in diesen Ordner mit **423 Locked** ab (PUT, DELETE, MKCOL, PROPPATCH, LOCK, MOVE als Quelle und Ziel, COPY als Ziel) und nennt Inhaber und Zeitpunkt; auch der Token und „dieser Rechner“ schreiben dann nicht hinein. Das ZIP-Hochladen eines Projektordners, „Repository anlegen“ und das Freigeben einer Revision mit Tag werden ebenso abgelehnt; geprüft wird beim Beginn des Schreibens, eine währenddessen gesetzte Sperre hält ein laufendes Hochladen nicht mehr auf. Lesen bleibt offen. Die Sperre läuft nicht ab; aufheben können sie der Inhaber, ein Administrator (Recht `benutzer`), der Token und dieser Rechner – in der Oberfläche über „Sperre aufheben“ in der Projektansicht, per MCP mit `release_project_lock`. Dabei löscht ElageR auch die KiCad-Sperrdateien `~*.lck`, die noch im Ordner liegen (abgestürztes oder vergessenes KiCad), damit das nächste KiCad den Ordner nicht für belegt hält. Gespeichert wird sie in der Tabelle `elager_ordnersperre` (ElageR-Erweiterung v15).
  - `GET /api/folder-lock?path=/dav/projects/Mein%20Projekt/` – Zustand (`locked`, `lock` mit `user`, `since`, `path`, `project_id`, dazu `mine`, `may_release`); ein Pfad innerhalb des Projektordners zählt für den Ordner.
  - `POST /api/folder-lock?path=…` – sperrt ausdrücklich, ohne KiCad (z. B. vor größeren Arbeiten mit anderen Programmen), für den angemeldeten Benutzer (Recht `projekte`; Token und dieser Rechner haben keinen Benutzer und sperren nicht). Erneut durch den Inhaber: 200 mit `new: false`; hält ein anderer die Sperre: 423 mit `error` und `lock`.
  - `DELETE /api/folder-lock?path=…` – hebt sie auf (`released: true`, ohne Sperre `false`); andere als Inhaber und Administratoren bekommen 403.
  - Angemeldet wird wie bei `/dav`: HTTP Basic mit ElageR-Benutzer (nur über HTTPS oder vom selben Rechner, mit der Fehlversuchs-Sperre), Sitzungs-Cookie (Änderungen nur mit der eigenen Seite als `Origin`) oder Token. Antworten sind JSON. `GET /api/folder-locks` listet alle Sperren. Echte WebDAV-Sperren (LOCK/UNLOCK) bleiben vorgetäuscht, weil Windows und macOS beim Einbinden jede Datei sperren.
- **nginx davor:** Die mitgelieferte `nginx-elager.conf` hat dafür `location /dav` mit `client_max_body_size 260m`, `proxy_request_buffering off` und ohne `limit_except`: nginx muss alle WebDAV-Methoden durchlassen und darf die Dateigröße nicht unter 256 MiB begrenzen. Wer die Site schon angepasst hat, übernimmt den Block von Hand.

### Link-Helfer: „In KiCad öffnen“ vom Server

Läuft ElageR auf einem Server, darf „In KiCad öffnen“ dort kein KiCad starten. Stattdessen übergibt der Browser einen Link `elager://kicad?url=<https-WebDAV-Adresse der .kicad_pro>` an den Arbeitsplatz; dort öffnet ihn der Link-Helfer `elager open-url`, bindet `/dav/` des Servers mit gvfs ein und startet das lokale KiCad mit der Datei aus der Einbindung. Läuft ElageR auf demselben Rechner wie der Browser (127.0.0.1 ohne Proxy), startet der Knopf KiCad wie bisher direkt. Den Knopf zeigt die Oberfläche nur, wenn der Projektordner unter `/dav/` liegt und eine KiCad-Datei enthält (`GET /api/files/dav` liefert dafür neben `path` auch `project`). Nach dem Klick erklärt ein kleiner Dialog, was zu tun ist, wenn nichts passiert, mit der WebDAV-Adresse zum Kopieren und dem Link zum erneuten Anklicken – ob ein Link-Helfer installiert ist, kann die Seite nicht sehen. Über unverschlüsseltes HTTP übergibt die Seite keinen Link (der Helfer nimmt nur https an), der Dialog weist dann auf https:// hin.

- **Einrichten (Linux-Arbeitsplatz):** Das ElageR-Paket installieren (Debian/RPM, oder `deploy.sh`): Es bringt `/usr/share/applications/elager-url.desktop` (`Exec=elager open-url -- %u`, `MimeType=x-scheme-handler/elager`, nicht im Menü) mit; das Paket aktualisiert die Datenbank der Desktop-Dateien. Dann in der eigenen ElageR.ini (`~/.config/elager/ElageR.ini`) den Server freigeben:
  ```ini
  [KiCad]
  Server=elager.example.org
  ```
  Mehrere Server mit `;` getrennt, ein anderer Port als 443 als `name:port`. Der Eintrag lässt sich auch auf der Einstellungsseite einer lokalen ElageR-Instanz unter „KiCad“ setzen. Einmal den Projektordner in „Dateien“ → Andere Orte → Mit Server verbinden (`davs://elager.example.org/dav/`) mit ElageR-Benutzer und Kennwort öffnen und **„Passwort dauerhaft speichern“** wählen: Der Link-Helfer fragt selbst nie nach Kennwörtern, gvfs holt sie aus dem Schlüsselbund. Beim ersten Klick fragt der Browser, ob er `elager`-Links mit „ElageR-Link-Helfer“ öffnen darf.
- **Ablauf:** Liegt die Datei schon in einer gvfs-Einbindung, nimmt der Helfer deren Pfad (zuerst gefragt bei `gio info`, Zeile `local path:`, sonst durch Suchen in `$XDG_RUNTIME_DIR/gvfs` nach einem Verzeichnis `dav:host=<Server>[,port=<Port>],ssl=true[,user=…][,prefix=<Pfad>]`, dessen Präfix die Datei umfasst – die längste passende Einbindung gewinnt, auch eine von Hand eingebundene). Sonst bindet er mit `gio mount davs://<Server>/dav/` den ganzen WebDAV-Bereich ein (bis zu zwei Minuten, ohne Eingabe) und sucht erneut. Die Frage an `gio info` und jeder Zugriff auf die Einbindung haben 15 Sekunden Zeit; antwortet der Server nicht, meldet der Helfer das, statt hängen zu bleiben. Derselbe Link innerhalb von 5 Sekunden ein zweites Mal (Doppelklick, eine Seite, die ihn wiederholt auslöst) wird übersprungen (Stempel `$XDG_RUNTIME_DIR/elager-open-url.stamp`). Gezählt werden nur Pfade innerhalb des eigenen gvfs-Verzeichnisses. KiCad startet über dieselbe Suche wie sonst (`ELAGER_KICAD`, PATH, AppImage, Flatpak) und bekommt nur die Datei, keine weiteren Argumente; eine Shell ist nie beteiligt. Weder Datenbank noch laufender ElageR-Server sind nötig.
- **Sicherheit:** Jede Webseite kann einen `elager://`-Link erzeugen, deshalb prüft der Helfer streng und lehnt alles andere ab: nur Schema `elager` mit der Aktion `kicad` und genau einem Parameter `url`; die innere Adresse ist `https` ohne Benutzername, Abfrage oder Sprungmarke, ihr Server steht in `[KiCad] Server` (Name und Port müssen genau passen, keine Platzhalter), ihr Pfad liegt unter `/dav/` und nennt eine Datei `.kicad_pro`, `.kicad_sch` oder `.kicad_pcb`. Abgelehnt werden `.`/`..`-Abschnitte, leere Abschnitte, versteckte Namen (`.git`), Backslashes, kodierte Punkte und Schrägstriche (`%2e`, `%2f`, `%5c`), `%00`, Steuer- und unsichtbare Formatzeichen (Nullbreite, Bidi-Umkehr wie U+202E, BOM), und jede Adresse, die der URL-Parser anders normalisieren würde, als sie geschrieben ist. Prozentzeichen (`%25`) in Datei- und Ordnernamen werden nicht unterstützt. Ein Server mit Punkt am Ende (`elager.lan.`) ist ein anderer Eintrag als `elager.lan`. Bewusst in Kauf genommen: Hat man im Browser „immer erlauben“ gewählt, kann jede Webseite den Arbeitsplatz eine beliebige `.kicad_*`-Datei unter `/dav/` eines freigegebenen Servers in KiCad öffnen lassen – nur das, nichts anderes, und nicht öfter als einmal in 5 Sekunden je Datei.
- **Fehlersuche:** Fehler erscheinen als Desktop-Benachrichtigung („ElageR: KiCad-Link nicht geöffnet“) mit Grund, Exit-Status 1; Text aus dem Link wird dort als reiner Text gezeigt. „Link von nicht freigegebenem Server abgelehnt“: Eintrag unter `[KiCad] Server` fehlt oder passt nicht (Port!). Die Benachrichtigung nennt den Server absichtlich nicht als fertige Zeile zum Kopieren, denn den Link kann jede Seite gebaut haben; welcher Server es war und welche ElageR.ini gelesen wurde, steht auf stderr (`elager open-url '<link>'` im Terminal), die Form des Eintrags oben bzw. in `man elager.ini`. „Der Server … antwortet nicht“: Netz oder Server hängen. „… lässt sich nicht einbinden“: Kennwort nicht im Schlüsselbund (siehe Einrichten) oder Server nicht erreichbar. „… ist dort nicht zu finden“: Datei fehlt, ist nicht freigegeben oder `gvfsd-fuse` läuft nicht (Paket `gvfs-fuse`). KiCad als **Flatpak** sieht die gvfs-Einbindung nur mit `flatpak override --user --filesystem=xdg-run/gvfs org.kicad.KiCad`. Passiert beim Klick gar nichts: `xdg-mime query default x-scheme-handler/elager` muss `elager-url.desktop` nennen. Von Hand testen: `elager open-url 'elager://kicad?url=https%3A%2F%2Felager.example.org%2Fdav%2Fprojects%2FNetzteil%2FNetzteil.kicad_pro'`.
- **Windows und macOS:** Der Helfer lehnt dort bisher mit Hinweis ab; die WebDAV-Adresse lässt sich wie oben von Hand einbinden.

## Bibliotheken (Git)

Die **eigenen** KiCad-Bibliotheken (Symbole, Footprints, 3D-Modelle, eigene `sym-lib-table`/`fp-lib-table`-Ausschnitte) liegen auf dem Server unter Versionsverwaltung; ElageR ist ihr Zuhause. Die KiCad-**Standard**bibliotheken gehören nicht hinein: Sie kommen auf jedem Rechner aus dem KiCad-Paket (Debian: `kicad-symbols`, `kicad-footprints`, `kicad-packages3d`).

- **Einrichten:** `[Dateien] Library=/var/lib/elager/library` (`--library`, so in der Vorlage `elager-server.ini`). Nur im Serverbetrieb (im Netz oder mit `--behind-proxy`); auf einem Arbeitsplatz-ElageR auf 127.0.0.1 passiert nichts und `/git/…` antwortet 404. Beim Start legt ElageR daneben das bare Repository `/var/lib/elager/library.git` an (Zweig `main`) und macht den Bibliotheksordner zu seiner Arbeitskopie. Liegen dort schon Dateien, werden sie der erste Commit (Autor „ElageR“, dazu eine `.gitignore`, falls keine da ist). ElageR löscht und überschreibt dabei nichts: Ist das Repository schon da und fehlt nur die Arbeitskopie (z. B. nach einer Rücksicherung ohne `.git`), übernimmt sie dessen Stand, vorhandene Dateien bleiben wie sie sind, nur fehlende werden ergänzt. Scheitert die Einrichtung (z. B. kein `git` installiert), steht der Grund im Log und die Bibliothek bleibt aus; der Rest von ElageR läuft.
- **Klonen:** `git clone https://elager.lan/git/library.git` – Anmeldung mit ElageR-Benutzername und Kennwort (HTTP Basic, nur über HTTPS bzw. vom selben Rechner, mit der Fehlversuchs-Sperre wie bei `/dav`) oder mit dem Token (`git -c http.extraHeader="Authorization: Bearer <token>" clone …`). `GET /api/info` liefert die Adresse als `library_git_url` (ohne Bibliothek `null`).
- **Rechte:** Klonen und Holen braucht eine Anmeldung (jede Rolle), Hochladen (`git push`) das Recht `projekte`. Ein Server ohne Benutzer und ohne Token gibt die Bibliothek nicht heraus. Das Repository nimmt nur Fast-Forward an (`receive.denyNonFastForwards`), Zweige und Tags lassen sich nicht löschen (`receive.denyDeletes`); wer hinterherhinkt, holt erst (`git pull --rebase`). Wer was hochgeladen hat, steht im Reflog des Repositorys (`git -C /var/lib/elager/library.git reflog main`) und im Log von ElageR.
- **Arbeitskopie auf dem Server:** Nach jedem angenommenen Push zieht ElageR den Bibliotheksordner per Fast-Forward nach, bevor der Push beim Client als fertig gilt. So sehen kicad-cli (3D-Ansicht) und WebDAV (`/dav/library/`, nur lesbar, solange der Ordner nicht unter `DavSchreibbar` steht) immer den aktuellen Stand. Im Ordner selbst nichts von Hand ändern: Stehen lokale Änderungen dem neuen Stand im Weg, bleibt die Arbeitskopie stehen (Warnung im Log), das Repository hat den Push trotzdem.
- **`${ELAGER_LIB}`:** Bibliothekstabellen und 3D-Modellpfade schreibt man relativ zur Bibliothek, z. B. `(uri "${ELAGER_LIB}/symbols/Eigene.kicad_sym")` oder `${ELAGER_LIB}/3dmodels/Eigene.3dshapes/X.step`. Auf dem Server setzt ElageR `ELAGER_LIB` auf die Arbeitskopie (für kicad-cli beim 3D-Export und für die Auflösung von Symbolen und Footprints); auf den Arbeitsplätzen zeigt die gleichnamige Pfadvariable in KiCad (Einstellungen → Pfade konfigurieren) auf den eigenen Klon.
- **Technik und Grenzen:** ElageR reicht nur die Smart-HTTP-Endpunkte an `git http-backend` weiter (`info/refs?service=git-upload-pack|git-receive-pack`, `git-upload-pack`, `git-receive-pack`); jeder andere Pfad (Dumb-HTTP, `config`, `HEAD`, `..`) antwortet 404, nichts außerhalb des Repositorys ist erreichbar. Hooks laufen nicht. Anfragen bis 512 MiB (gzip-komprimierte Anfragen entpackt git selbst), eine Anfrage höchstens eine Stunde. Hinter nginx braucht es einen `location /git/`-Block mit `client_max_body_size 520m` und `proxy_request_buffering off` (in der mitgelieferten `nginx-elager.conf`; wer die Site angepasst hat, übernimmt ihn von Hand).

## Entwicklung

```sh
cd frontend && npm install && npm run build   # GUI nach frontend/dist
cargo build --release                          # bettet frontend/dist ein
cd frontend && npm run dev                     # GUI-Entwicklung, Proxy auf :8484
```

### Einstellungen

Unter **Einstellungen** lassen sich beide INI-Dateien bearbeiten:

- **EleLa.ini** – die Datei, mit der ElageR läuft (dieselbe, die EleLa liest). Alle in der EleLa-Hilfe dokumentierten Parameter erscheinen als Formularfelder, unbekannte Einträge als einfache Zeilen. Kommentare, Reihenfolge, Zeichensatz (UTF-8/ANSI) und Zeilenenden bleiben erhalten, die vorige Fassung liegt als `EleLa.ini.bak` daneben. „Verbindung testen“ prüft die Datenbankangaben, ohne zu speichern.
- **ElageR.ini** – eigene Einstellungen: Pfad zur EleLa.ini, Server (Adresse, Benutzer, Token, Nur-Lesen), freigegebene Dokumentordner, Pfadübersetzung und die Zugangsdaten der Distributoren. `[KI] Suche` ist die Adresse einer SearXNG-Instanz mit JSON-Ausgabe (z. B. `Suche=https://search.example.org`; ab Werk leer, im Programm steht keine Adresse). ElageR fragt dort `GET <Adresse>/search?q=…&format=json` (15 s Zeitlimit, höchstens 20 Treffer); genutzt vom KI-Chat, von „Datenblatt suchen“ beim Bauteil (`GET /api/datasheets/search?q=…` bzw. `?part_id=…`, der Knopf erscheint nur mit Adresse) und vom MCP-Werkzeug `web_search`. Ohne Eintrag melden diese „Keine Suchmaschine eingerichtet“. Der Eintrag wirkt sofort, ohne Neustart. Kommandozeile und Umgebungsvariablen haben Vorrang; Änderungen wirken nach einem Neustart. Die Datei wird nur für das eigene Benutzerkonto lesbar angelegt.

Passwörter, Token und API-Schlüssel werden nie an den Browser geschickt, nur ersetzt oder entfernt. Jedes Verzeichnis- und Dateifeld hat einen Auswahlknopf, der die Ordner des Rechners zeigt, auf dem ElageR läuft. Mit `--readonly` beim Start sind die Einstellungen nur lesbar; `Readonly=1` in der ElageR.ini schützt nur die Datenbank, damit es sich auf der Einstellungsseite wieder abschalten lässt.

Einzelheiten:

- `--doc-root` bzw. `--path-map` auf der Kommandozeile ersetzen die Listen `DocRoot`/`PathMap` der ElageR.ini vollständig (keine Zusammenführung), `--manual-dir` den Eintrag `Handbuch`, `--project-root` den Eintrag `ProjektRoot`, `--library` den Eintrag `Library`.
- ElageR.ini und Log beachten `$XDG_CONFIG_HOME` bzw. `$XDG_STATE_HOME`. Ist nur die Datei, nicht ihr Ordner beschreibbar, liegt die Sicherung unter `~/.local/state/elager/backup/` (unabhängig von `--log`).
- Server- und KI-Optionen (`--bind`, `--token`, `--user`, `--ai-user`, `--ai-readonly`, `--no-browser`) und ihre Umgebungsvariablen gelten auch ohne Unterbefehl, also für `elager` und `elager --mcp`.

Datenmodell: [docs/DATENMODELL.md](docs/DATENMODELL.md) · Distributor-APIs: [docs/LIEFERANTEN-APIS.md](docs/LIEFERANTEN-APIS.md) · Offene Punkte: [BACKLOG.md](BACKLOG.md) · Änderungen: [Changelog.md](Changelog.md)

**Nie gegen die Produktivdatenbank entwickeln** – immer auf einer Kopie testen.

## Lizenz

ElageR steht unter der [GNU Affero General Public License v3.0](LICENSE) (AGPL-3.0-only). KiCad-Dateien werden mit `konnect-sexp` aus [Konnect](https://github.com/mixelpixx/Konnect) gelesen (ebenfalls AGPL-3.0). Der 3D-Viewer liefert [occt-import-js](https://github.com/kovacsv/occt-import-js) mit, das OpenCascade (Open CASCADE Technology) als WebAssembly enthält. Beides steht unter der GNU Lesser General Public License 2.1 ([LICENSES/LGPL-2.1-only.txt](LICENSES/LGPL-2.1-only.txt)). Die Datei `occt-import-js-*.wasm` liegt unverändert als eigene Datei in der Oberfläche und lässt sich durch einen Neubau mit einer anderen Version ersetzen. Den Quelltext gibt es beim Projekt auf GitHub. Der visuelle Editor des Wissens ist [TinyMCE](https://github.com/tinymce/tinymce) (GNU General Public License 2.0 oder später, mit AGPL-3.0 verträglich), selbst gehostet ohne Tiny Cloud; Markdown erzeugt [Turndown](https://github.com/mixmark-io/turndown) (MIT). Etiketten setzt der Server in den eingebetteten Schriften [DejaVu Sans](https://dejavu-fonts.github.io/) (Bitstream-Vera- und Arev-Lizenz, [assets/fonts/LICENSE](assets/fonts/LICENSE)). Wer ElageR verändert und Anderen über ein Netzwerk zur Verfügung stellt, muss ihnen den Quelltext anbieten.
