---
title: "KiCad: Bibliothek, Projekte und Revisionen"
linkTitle: "KiCad"
weight: 40
kurz: "Eigene Bibliotheken in Git, Abgleich durch elager-cli, „In KiCad öffnen“ mit Sperre, Revisionen als Git-Tags, Stückliste, Fertigung buchen, Lagerort und Bestückerkiste, 3D- und Gerber-Ansicht, das Lager als HTTP-Bibliothek in KiCad."
description: "KiCad mit ElagER: eigene Bibliotheken als Git-Repository, ELAGER_LIB, Projekte als Git-Repositories, In KiCad öffnen mit Sperre, Revisionen, Stückliste, Lagerort und Bestückerkiste, 3D-Ansicht, KiCad-HTTP-Bibliothek mit Lagerbestand und Lagerort."
---

Im Serverbetrieb ist ElagER das Zuhause der KiCad-Daten: der eigenen Bibliotheken und der Projektordner. Beides liegt auf dem Server unter Git. Gearbeitet wird aber immer mit einem **lokalen KiCad** auf dem Arbeitsplatz – nie direkt auf einer Netzfreigabe. Das Programm `elager-cli` holt die Dateien, startet KiCad und bringt die Änderungen danach zurück.

Dieses Kapitel beschreibt den Serverbetrieb. Auf einem Einzelplatz (ElagER auf 127.0.0.1) startet „In KiCad öffnen“ KiCad direkt mit dem Projektordner; Sperren, Git-Weg und `elager-cli` entfallen.

## Was wo liegt

{{< bild src="img/handbuch/ablage.svg" alt="Ordner auf dem Server: projects mit einem Git-Repository je Projektordner, library.git mit der Arbeitskopie library, firmware mit einem Repository je Projekt, releases für Dateien an Freigaben; auf dem Arbeitsplatz Bibliotheks-Klon und Projektkopien von elager-cli." text="Ablage auf dem Server (Pfade wie in der Vorlage `elager-server.ini`) und auf einem Linux-Arbeitsplatz." >}}

| Was | Server | Adresse | Arbeitsplatz |
|---|---|---|---|
| eigene Bibliotheken | `library.git` (Bare-Repository) und Arbeitskopie `library/` | `/git/library.git` | Klon, vom Daemon abgeglichen |
| Projekt (Hardware) | Projektordner unter `ProjektRoot`, sein `.git` darin | `/git/projects/<ID>.git` | Kopie, solange KiCad läuft |
| Firmware | `firmware/<ID>.git` (Bare-Repository) | `/git/projects/<ID>/firmware.git` | eigener Klon (siehe [Firmware]({{< relref "firmware.md" >}})) |
| Build-Ausgaben | `releases/hw/…`, `releases/fw/…` | über die Oberfläche | – |

Die Ordner `firmware/` und `releases/` legt ElagER neben dem Bibliotheks-Repository an (ohne Bibliothek neben `ProjektRoot`). Sie dürfen sich nicht mit anderen freigegebenen Ordnern überschneiden und werden nie als Datei ausgeliefert. Passt ein Ordner nicht, steht der Grund im Log und die Funktion bleibt aus; der Rest von ElagER läuft.

Ordner und Repositories müssen dem Dienstbenutzer gehören (`chown -R elager:elager`). ElagERs Git-Aufrufe lesen bewusst weder die System- noch die globale Git-Konfiguration, und Hooks laufen nie.

## Die eigene Bibliothek

In die Bibliothek gehören die **selbst angelegten** Symbole, Footprints und 3D-Modelle. Die KiCad-Standardbibliotheken gehören nicht hinein; sie kommen auf jedem Rechner aus dem KiCad-Paket (unter Debian `kicad-symbols`, `kicad-footprints`, `kicad-packages3d`).

### Auf dem Server

`[Dateien] Library=/var/lib/elager/library` (so in der Vorlage). Beim Start legt ElagER daneben das Bare-Repository `library.git` an (Zweig `main`) und macht den Ordner zu dessen Arbeitskopie. Liegen dort schon Dateien, werden sie der erste Commit. Versteckte Einträge sowie Einstellungs- und Datenbankdateien kommen nie ins Repository. ElagER löscht und überschreibt dabei nichts.

- **Klonen und holen:** jede Anmeldung. **Hochladen:** Recht `projekte`.
- Das Repository nimmt **nur Fast-Forward** an; Zweige und Tags lassen sich nicht löschen. Wer hinterherhinkt, holt zuerst.
- Nach jedem angenommenen Push zieht ElagER die Arbeitskopie `library/` nach. So sehen kicad-cli (3D-Ansicht) und WebDAV immer den aktuellen Stand. **In der Arbeitskopie nichts von Hand ändern:** Stehen lokale Änderungen im Weg, bleibt sie stehen (Fehler im Log), bis der Ordner aufgeräumt ist.
- Wer was hochgeladen hat, steht im Reflog (`git -C /var/lib/elager/library.git reflog main`) und im Log von ElagER.

### `${ELAGER_LIB}` – ein Pfad für alle Rechner

Bibliothekstabellen und 3D-Modellpfade schreibt man **relativ zur Bibliothek**, mit der KiCad-Pfadvariable `ELAGER_LIB`:

```
(lib (name "Eigene")(type "KiCad")(uri "${ELAGER_LIB}/symbols/Eigene.kicad_sym")(options "")(descr ""))
${ELAGER_LIB}/3dmodels/Eigene.3dshapes/Relais.step
```

`ELAGER_LIB` zeigt auf jedem Rechner auf die eigene Kopie der Bibliothek:

- **auf dem Server** auf die Arbeitskopie – für kicad-cli beim 3D-Export;
- **auf dem Arbeitsplatz** auf den Klon, den `elager-cli` hält. Startet `elager-cli` KiCad, setzt es `ELAGER_LIB` selbst. Für ein KiCad, das anders gestartet wird, trägt `elager-cli library setup --apply` die Variable in KiCads Einstellungen ein.

So bleibt ein Footprint mit eingebettetem 3D-Modellpfad auf allen Rechnern gültig, egal unter welchem Benutzer und Betriebssystem.

### Abgleich durch elager-cli

{{< bild src="img/handbuch/bibliothek-abgleich.svg" alt="Ablauf des Bibliotheksabgleichs: KiCad speichert, der Daemon bemerkt die Änderung, wartet 5 Sekunden, committet, holt und setzt um, lädt hoch; der Server nimmt nur Fast-Forward an und zieht die Arbeitskopie nach; andere Arbeitsplätze holen alle 180 Sekunden." text="Der Daemon gleicht die Bibliothek nach jedem Speichern ab. Zeiten sind die Standardwerte aus `elager-cli.ini`." >}}

Der Daemon hält einen Klon, unter Linux in `~/.local/share/elager-cli/library`. Fehlt er, klont der Daemon ihn selbst, sobald eine Anmeldung besteht (von Hand: `elager-cli library clone`).

1. **Speichern bemerken:** über Dateisystem-Ereignisse (unter Linux inotify) oder, wo das nicht geht, durch Nachsehen alle paar Sekunden. Auch mit Ereignissen schaut er alle 60 Sekunden zur Sicherheit nach.
2. **Ruhezeit:** Ist nach der letzten Änderung 5 Sekunden lang nichts passiert, committet er: „Bibliothek: &lt;Dateien&gt; (&lt;benutzer&gt;@&lt;arbeitsplatz&gt;)“. Autor ist der ElagER-Benutzer.
3. **Abgleichen:** Er holt den Stand des Servers, setzt die eigenen Commits darauf und lädt hoch.
4. **Holen:** Alle 180 Sekunden holt er, was andere hochgeladen haben. Der Server meldet Änderungen nicht von selbst.

**Solange KiCad die Bibliothek benutzt** – eine Sperrdatei `~*.lck` im Klon, ein Prozess mit Dateien darin offen oder überhaupt ein laufendes KiCad dieses Benutzers –, ändert der Daemon keine Datei im Klon. Eigene Änderungen werden lokal committet; Holen und Hochladen warten, bis KiCad zu ist. `elager-cli library status` sagt dann, worauf er wartet.

Nie committet werden KiCad-Sperrdateien, Sicherungen (`*-backups`, `*.bak`, `*~`, `_autosave-*`), versteckte und Einstellungsdateien.

### Konflikte

Haben zwei Leute dieselbe Stelle geändert, bricht der Daemon das Umsetzen ab. Die Dateien bleiben genau so, wie sie gespeichert wurden, der lokale Commit bleibt, nichts wird überschrieben oder erzwungen hochgeladen. Der Abgleich hält an, eine Desktop-Benachrichtigung sagt Bescheid, und `elager-cli status` und `elager-cli library status` zeigen die Anleitung (Rückgabewert 1). Lösen:

```sh
cd ~/.local/share/elager-cli/library
git rebase origin/main          # der Stand des Servers ist schon geholt, geht ohne Netz
# Konflikte in den Dateien bereinigen, dann je Datei:
git add <Datei>
git rebase --continue
elager-cli library sync         # lädt hoch und hebt den Stopp auf
```

### Vorhandene Bibliothek übernehmen

```sh
elager-cli library import ~/kicad/eigene
```

kopiert eine vorhandene Bibliothek in den Klon (ohne versteckte, Sperr-, Sicherungs- und Einstellungsdateien, ohne Symlinks) und lädt sie hoch. Gibt es eine Datei im Klon schon mit anderem Inhalt, kopiert der Befehl nichts und nennt sie. Danach die Pfade in den Bibliothekstabellen und Footprints auf `${ELAGER_LIB}/…` umstellen.

### KiCad auf die Bibliothek einrichten

```sh
elager-cli library setup            # Probelauf: zeigt, was sich ändern würde
elager-cli library setup --apply    # schreibt (alle KiCad-Programme vorher schließen)
```

`--apply` setzt `ELAGER_LIB` in KiCads `kicad_common.json` auf den Klon und trägt jede Bibliothek des Klons – `*.kicad_sym`-Dateien und `*.pretty`-Ordner – mit `${ELAGER_LIB}/<Pfad>` in die globalen Tabellen `sym-lib-table` und `fp-lib-table` ein. Der Spitzname ist der Dateiname ohne Endung.

- Ein Eintrag mit gleichem Spitznamen und gleicher Adresse bleibt. Einen mit gleichem Spitznamen und anderer Adresse meldet der Befehl („!“) und überschreibt ihn nie.
- Einträge mit `${ELAGER_LIB}/…`, deren Bibliothek es im Klon nicht mehr gibt, entfernt `--apply` („-“); `--keep-stale` lässt sie stehen. Wurde eine Bibliothek im Klon verschoben, ändert er nur die Adresse („~“). Einträge ohne `${ELAGER_LIB}` fasst er nie an.
- Vor jeder Änderung legt er eine Sicherung `<Datei>.elager-backup-<Zeit>` daneben. Es wird ganz oder gar nicht geschrieben.
- Solange ein KiCad-Programm läuft, verweigert `--apply` (KiCad schreibt diese Dateien beim Schließen neu).
- Der Einstellungsordner ist der der installierten KiCad-Version (`kicad-cli version`, sonst der neueste Ordner, oder `--kicad-version 9.0`). KiCad muss dort einmal gestartet worden sein.

Kommen später neue Bibliotheken in den Klon, weisen Daemon und Befehle auf `library setup` hin. Eingetragen wird nur auf Befehl.

Von Hand geht es auch: KiCad → Einstellungen → Pfade konfigurieren → `ELAGER_LIB` = Ordner des Klons.

## Projekte als Git-Repositories

Jeder Projektordner, der **direkt unter `ProjektRoot`** liegt, ist im Serverbetrieb ein Git-Repository. Das Repository ist der Projektordner selbst (sein `.git`). Die Adresse folgt der Projekt-ID: `https://elager.example.org/git/projects/42.git`. Sie bleibt über Revisionen gleich und auch, wenn der Ordner umbenannt wird. Die Projektansicht zeigt sie, `GET /api/projects/<ID>` liefert sie als `git_url`.

**Wie ein Projektordner auf den Server kommt:**

- Ein neues Projekt auf oberster Ebene (ohne übergeordnetes Projekt) ohne eingetragenen Projektordner bekommt beim Anlegen automatisch einen leeren Ordner direkt unter `ProjektRoot`, benannt nach dem Projekt (höchstens 100 Zeichen; Rechte 750). Unterprojekte und Geräte bekommen keinen eigenen Ordner. Gibt es dort schon einen Ordner dieses Namens oder gehört er einem anderen Projekt (auch einem im Papierkorb), wird er nie übernommen: Das Projekt entsteht trotzdem, mit einem Hinweis, und der Ordner wird von Hand eingetragen. Ohne `ProjektRoot` passiert nichts. Solange dieser Ordner leer ist, entpackt „Projektordner hochladen (ZIP)“ direkt hinein, ohne nach „Verknüpfung ersetzen“ zu fragen; ein leerer Ordner an anderer Stelle (etwa der Einhängepunkt einer nicht eingehängten Freigabe) zählt weiter als vorhandener Projektordner.
- Ein Projekt, das schon vorher angelegt wurde und noch keinen Projektordner hat, bekommt ihn nachträglich mit „Projektordner anlegen“ (Reiter „Projektordner“ der Projektansicht, neben „Projektordner hochladen (ZIP)“; Recht `projekte`; REST `POST /api/projects/{id}/folder`, KI-Werkzeug `create_project_folder`). Der Knopf erscheint nur bei einem Projekt der obersten Ebene ohne Projektordner, wenn `ProjektRoot` eingerichtet ist; die Rückfrage nennt den Ordner. Es gelten dieselben Regeln wie beim Anlegen: ein vorhandener Ordner dieses Namens oder einer, der einem anderen Projekt gehört (auch im Papierkorb), wird nie übernommen. Ein eingefrorenes Projekt bekommt erst nach „Neue Revision beginnen“ einen Ordner.
- „Projektordner hochladen (ZIP)“ in der Projektansicht entpackt einen KiCad-Projektordner (bis 256 MiB) in einen neuen Ordner unter `ProjektRoot` und trägt ihn als Projektordner ein. Ein vorhandener Ordner wird nie überschrieben.
- Oder der Ordner liegt schon dort, etwa aus der alten EleLa-Freigabe, und ist im Projekt eingetragen (`PathMap` übersetzt alte Pfade).

**Das Repository entsteht** beim ersten Sperren eines Projekts mit dem Recht `projekte`, über „Repository anlegen“ in der Projektansicht oder beim ersten Push des Sperrinhabers: Zweig `main`, eine KiCad-`.gitignore`, alle Dateien als erster Commit. Lesen legt nie etwas an.

**Was ein Push darf.** Hochladen braucht das Recht `projekte` **und die Sperre des Projekts**, gehalten vom selben Benutzer am selben Arbeitsplatz. Ohne Sperre antwortet der Server 409, bei fremder Sperre oder vom falschen Arbeitsplatz 423; git zeigt die deutsche Meldung als `remote: …`. Außerdem:

- nur der ausgecheckte Zweig, nur per Fast-Forward; Tags, andere Zweige und Löschen lehnt der Server ab (die Tags setzt ElagER selbst bei Revisionen). Ausnahme sind [Varianten](#varianten): Ihr Zweig `variante/<Name>` hat eine eigene Adresse und eine eigene Sperre;
- kein geänderter Pfad darf zu dem gehören, was ElagER nie herausgibt: versteckte Einträge wie `.env` oder `.ssh/`, Einstellungs- und Datenbankdateien (`*.ini`, `*.db` …), KiCad-Sperrdateien, `*-backups`, `*.bak`, `_autosave-*`;
- ein eingefrorenes Projekt nimmt keinen Push an.

**Ein Push ändert den Ordner nie von selbst.** git liefert ihn in ein Zwischen-Repository; ElagER prüft unter der Sperre des Ordners und übernimmt den Stand erst danach mit `git merge --ff-only`. Stünden lokale Änderungen im Weg, wird der Push abgelehnt (`! [remote rejected] main -> main (<Grund>)`), und der Ordner bleibt, wie er war. Danach sehen WebDAV, 3D- und Gerber-Ansicht den neuen Stand.

Der Token gehört keinem Benutzer und lädt deshalb nie in ein Projekt hoch.

## „In KiCad öffnen“

Der Knopf „In KiCad öffnen“ steht im Reiter „Revisionen“ der Projektansicht in der Kopfzeile jedes Branches (Hauptlinie und jede [Variante](#varianten), siehe [Branches](#branches-in-der-revisionsansicht)) und öffnet genau diesen Branch. Auf einem Server erzeugt er einen Link

```
elager://kicad?url=<WebDAV-Adresse der .kicad_pro>&project=<Projekt-ID>
```

Der Browser fragt beim ersten Mal, ob er `elager`-Links mit dem Link-Helfer öffnen darf. Danach übernimmt `elager-cli`:

{{< bild src="img/handbuch/kicad-oeffnen.svg" alt="Sequenzdiagramm: Browser übergibt den Link an elager-cli; der Daemon sperrt beim Server, klont oder holt das Projekt, startet KiCad und erneuert die Sperre; nach dem Schließen committet er, lädt hoch, der Server prüft und übernimmt; dann gibt der Daemon die Sperre frei und löscht die Kopie." text="„In KiCad öffnen“ mit `elager-cli`. Der Link-Helfer endet nach Schritt 1, den Rest macht der Daemon – der Ablauf überlebt so das Schließen des Browsers." >}}

1. **Link prüfen.** Jede Webseite kann einen `elager://`-Link bauen. Der Link-Helfer nimmt deshalb nur `elager://kicad` mit genau einem `url` (https, Pfad unter `/dav/`, Datei `.kicad_pro`, `.kicad_sch` oder `.kicad_pcb`) und höchstens einem `project` an, dazu optional `variant=<Name>` für eine [Variante](#varianten) (ohne `variant` gilt die Hauptlinie, wie bei älteren Links). Der Server muss der der Anmeldung sein oder unter `[KiCad] Server` in der `elager-cli.ini` stehen. Das Sitzungsgeheimnis geht nur an den Server der Anmeldung.
2. **Sperren.** Der Daemon nimmt die Sperre des Projekts für den Benutzer, den Arbeitsplatz und eine Client-Kennung. Hält jemand anderes sie, öffnet er nichts und meldet „Projekt „…“ ist gesperrt von &lt;Benutzer&gt; am Arbeitsplatz &lt;…&gt; seit &lt;…&gt;“ – mit dem Hinweis, wie es nur lesend geht.
3. **Holen.** Klon in den dauerhaften Zwischenspeicher `~/.cache/elager-cli/projects/<Server>/<ID>` (nie `/tmp`: eine nicht hochgeladene Kopie muss einen Neustart überstehen). Eine liegengebliebene Kopie desselben Projekts nimmt er wieder und holt nur nach.
4. **KiCad starten** mit der Projektdatei aus der Kopie und `ELAGER_LIB` auf dem Bibliotheks-Klon. KiCad läuft in einem eigenen Bereich: Ein Neustart des Daemons beendet es nicht.
5. **Sperre erneuern,** alle 120 Sekunden, solange KiCad läuft. Geht das nicht (abgemeldet, Sperre gehört nicht mehr diesem Arbeitsplatz), kommt eine Benachrichtigung.
6. **Nach KiCad** committet der Daemon die Änderungen („Projekt &lt;Name&gt;: &lt;Dateien&gt; (&lt;benutzer&gt;@&lt;arbeitsplatz&gt;)“), lädt hoch, gibt die Sperre frei und löscht die Kopie. Ohne Änderungen gibt er nur frei und löscht.

**Wann ist KiCad zu Ende?** Das gestartete Programm kann sofort enden, etwa wenn ein laufendes KiCad das Projekt übernimmt. Deshalb gilt KiCad als offen, solange ein Prozess des Benutzers Dateien in der Kopie offen hat, oder solange eine KiCad-Sperrdatei in der Kopie liegt und ein KiCad-Prozess läuft. Eine Sperrdatei ohne passenden Prozess stammt von einem Absturz und hält nichts auf.

**Nichts geht verloren.** Bleibt nach dem Hochladen etwas in der Kopie, das der Server nicht hat – nicht hochgeladene Commits oder Dateien, die git nicht mitgenommen hat (ignorierte, versteckte, `git stash`) –, löscht der Daemon die Kopie nicht. Er legt sie als `<ID>.rescued-<Zeit>` beiseite und nennt die Dateien. Nicht zählt, was KiCad selbst ohne Arbeit erzeugt: `*.kicad_prl`, `*-backups/`, `.history/`, Sperrdateien, `fp-info-cache`, Autosicherungen. Beiseitegelegte Kopien werden nie automatisch hochgeladen oder gelöscht; `elager-cli projects status` zeigt sie mit Anleitung.

**Hochladen gescheitert** (Netz weg, Server lehnt ab, Sitzung abgelaufen): Kopie und Sperre bleiben, eine Benachrichtigung sagt Bescheid. Der Daemon versucht es alle 300 Sekunden, bei seinem nächsten Start und nach einer neuen Anmeldung erneut. Von Hand:

```sh
elager-cli projects status          # Zustand und Fehler der Kopien
elager-cli projects push 42         # hochladen, freigeben, Kopie löschen
elager-cli projects discard 42      # Sperre freigeben, Kopie samt Änderungen verwerfen (fragt nach)
```

Beide verweigern, solange KiCad das Projekt noch offen hat.

### Nur lesen

Ist ein Projekt gesperrt, zeigt die Projektansicht „Gesperrt von …“ mit Benutzer und Arbeitsplatz; in der Kopfzeile des gesperrten Branches im Reiter „Revisionen“ steht neben „In KiCad öffnen“ dann „Nur lesen öffnen“. Ein eingefrorener Branch öffnet dort nur lesend („In KiCad öffnen (nur lesen)“), sofern ElagER auf einem Server mit Projekt-Repositories und WebDAV läuft; bearbeiten lässt er sich erst nach „Neue Revision beginnen“. Läuft ElagER auf demselben Rechner, öffnet der Knopf den Projektordner wie bisher. Dann holt der Daemon das Projekt **ohne Sperre** in eine eigene Kopie `<ID>.ro`, nimmt den Dateien das Schreibrecht und startet KiCad. Nach KiCad wird die Kopie gelöscht – nie committet, nie hochgeladen. Sind darin neue Dateien entstanden (Plots, Gerber, „Speichern unter“), wird sie nach `<ID>.ro-<Zeit>` gelegt und nie automatisch gelöscht. Im Terminal geht dasselbe mit `elager-cli open-url --read-only '<Link>'`.

Aus dem Browser öffnet ein Link ohne `readonly=1` nie stillschweigend nur lesend.

### Sperren aufheben

Eine Sperre läuft nicht ab. Aufheben können sie der Inhaber, ein Administrator (Recht `benutzer`), der Token und ein ElagER auf demselben Rechner:

- in der Oberfläche mit „Sperre aufheben“ in der Projektansicht,
- mit `elager-cli server unlock 42` (eine an einem anderen Arbeitsplatz genommene Sperre nur mit `--force`),
- über MCP mit `release_project_lock`.

Dabei löscht ElagER auch liegengebliebene KiCad-Sperrdateien `~*.lck` im Ordner. Solange ein Projekt gesperrt ist, lehnt der Server auch Schreiben über WebDAV, das ZIP-Hochladen, „Repository anlegen“, Revisionen und Änderungen am Projekt-Wiki durch andere ab (423).

### Der ältere Weg über WebDAV

Links ohne `project=` (älterer Server, Projektordner nicht direkt unter `ProjektRoot`) öffnet `elager-cli` wie früher über WebDAV: Es bindet `/dav/` des Servers mit gvfs ein und startet KiCad mit der Datei aus der Einbindung. Das geht nur unter Linux und braucht das gespeicherte Kennwort im Schlüsselbund. Die Sperre nimmt dann KiCad selbst über seine `~*.lck`-Dateien. Die WebDAV-Adresse eines Projektordners zeigt die Projektansicht unter „Projektordner“; einbinden lässt sie sich auch von Hand, unter Windows als Netzlaufwerk `\\elager.example.org@SSL\dav\projects\Netzteil`, unter macOS im Finder mit `https://elager.example.org/dav/projects/`. Schreiben braucht das Recht `projekte` und einen Ordner unter `DavSchreibbar`.

## Revisionen

Eine **Revision** hält einen freigegebenen Stand fest: als annotierter Git-Tag `v<Version>-<Revision>` im Projektordner (z. B. `v1.0-A`) und als Zeile in der EleLa-Tabelle `projektversion`.

1. **Repository anlegen** (einmal, falls noch keines da ist).
2. **Revision freigeben** in der Projektansicht (Reiter „Revisionen“, Recht `projekte`). Das verlangt einen sauberen Arbeitsbaum: Alles muss committet sein, und KiCad muss das Projekt geschlossen haben. ElagER schreibt die KiCad-Textvariablen der Revision (siehe unten), setzt den Tag, legt die Zeile in `projektversion` an und **friert Projekt und Stückliste ein**. Scheitert der Datenbankschritt, entfernt ElagER den Tag und den Commit mit den Textvariablen wieder. Projekte ohne Projektordner werden ohne Tag eingefroren.
3. **Neue Revision beginnen** macht ein eingefrorenes Projekt wieder bearbeitbar (in EleLa „Version ändern“). Der freigegebene Stand bleibt als Version erhalten; das Projekt behält seine ID.

### Revision auf der Platine: KiCad-Textvariablen

Beim Freigeben schreibt ElagER die Angaben der Revision als **Textvariablen des KiCad-Projekts** in jede `.kicad_pro` der Linie (Schlüssel `text_variables`, wie *Datei → Projekteinstellungen → Textvariablen* in KiCad):

| Variable | Inhalt | Beispiel |
|---|---|---|
| `${ELAGER_VERSION}` | Version | `1.0` |
| `${ELAGER_REV}` | Revision | `A` |
| `${ELAGER_TAG}` | Git-Tag der Revision | `v1.0-A` (Variante: `v1.0-RPI-A`) |
| `${ELAGER_DATE}` | Datum der Freigabe | `2026-12-20` |
| `${ELAGER_CODE}` | Code des Projekts (wie auf dem Projektetikett) | `EL-P42` |

Einmal einen Text wie `${ELAGER_TAG} ${ELAGER_DATE}` oder `Rev. ${ELAGER_REV}` auf **B.SilkS** setzen (oder ins Schriftfeld des Schaltplans) – Im Stand einer freigegebenen Revision setzt KiCad beim Anzeigen, Drucken und Plotten (Gerber) deren Werte ein. Vor der ersten Freigabe zeigt KiCad dort den Variablennamen.

- **Reihenfolge:** ElagER schreibt die Werte, checkt sie als eigenen Commit „ElagER: Textvariablen für v1.0-A“ ein und setzt **erst dann** den Tag auf diesen Commit. Der Projektordner rückt mit. Der getaggte Stand enthält also die Werte.
- **Nur diese Variablen:** Andere Textvariablen und alle übrigen Einstellungen der `.kicad_pro` bleiben unverändert. `.kicad_pcb` und `.kicad_sch` fasst ElagER nicht an. Stehen die Werte schon so in der Datei, entsteht kein Commit.
- **Welche Werte:** immer die der Revision, die gerade freigegeben wird, auf ihrer Linie. Bei einer Variante landen die Werte auf ihrem Zweig `variante/<Name>` (Tag `v<Version>-<Name>-<Revision>`); der Code ist der des Projekts, Varianten haben keinen eigenen. Ein Unterprojekt mit eigenem Projektordner schreibt seinen eigenen Code.
- **Erst KiCad schließen:** Solange KiCad das Projekt offen hat, lehnt ElagER die Freigabe ab („Projekt in KiCad schließen, dann freigeben“). KiCad würde beim nächsten Speichern die alten Werte zurückschreiben. Als „offen“ gelten KiCad-Sperrdateien `~*.lck` im Projektordner und eine Sperre der Linie (elager-cli oder WebDAV) – auch die eigene. KiCad schließen, mit elager-cli hochladen (`elager-cli projects push`), dann freigeben.
- **Schlägt etwas fehl** (Datei kein gültiges JSON, Tag, Datenbank), nimmt ElagER Commit und Tag zurück; nichts wird eingefroren.
- „Ohne Tag einfrieren“ und Projekte ohne Projektordner schreiben keine Variablen.

Status einer Revision wie in EleLa: nicht freigegeben, Freigabe aktiv, freigegeben, Prototyp, storniert, gesperrt.

**Angaben einer Revision nachträglich ändern.** Bezeichnung, Beschreibung, Status und Bearbeiter einer schon angelegten Revision lassen sich korrigieren – auch bei freigegebenen Revisionen und eingefrorenen Projekten, denn es sind Angaben zur Version, nicht der Projektinhalt. Version, Revision, Tag und Commit bleiben unverändert, das Repository wird nicht angefasst. Im Reiter „Revisionen“ öffnet **✎ Bearbeiten** in der Zeile der Revision den Dialog dafür (Recht „Projekte“); über die KI geht es mit dem MCP-Werkzeug `update_project_revision` (die KI fragt vorher). Bezeichnung höchstens 100, Bearbeiter höchstens 50 Zeichen, jeweils einzeilig.

**Eingefrorenes Projekt umbenennen.** Name, Untertitel (Info) und Beschreibung eines eingefrorenen Projekts lassen sich ändern – wie Verschieben und Lagerort sind sie Organisation, nicht Inhalt der Version. In der Projektansicht steht dafür neben dem gesperrten „Bearbeiten“ der Knopf **Umbenennen** (Recht „Projekte“); über die REST-API geht es mit `PUT /api/projects/<ID>`, solange der Body nur `bezeichnung`, `info` und `beschreibung` enthält. Es gelten dieselben Regeln wie sonst: Der Name darf nicht leer sein. Alles andere bleibt gesperrt (Stückliste, Positionen, Kunde, Termin, Auftrag, Projektordner, Version, Tags, Dateien); ein Body mit weiteren Feldern wird ganz abgelehnt. Eine ältere Versionszeile und ein Projekt im Papierkorb lassen sich nicht umbenennen. Die Änderung steht im Änderungsprotokoll.

Am Namen hängt nichts auf der Platte: Der Projektordner (Feld „Projektordner“), das Git-Repository, seine Tags und Zweige, die freigegebenen Dateien und die Pfade unter `releases/hw/` behalten ihre Namen; Ordner und Repository heißen nach dem, was beim Anlegen bzw. Hochladen angegeben wurde. Neu erzeugt werden nur Dinge, die den Namen zur Laufzeit lesen: der Mailordner des Projekts wird umbenannt (siehe Mails eines Projekts), Etiketten, Gerber-ZIP und Commit-Meldungen von elager-cli zeigen den neuen Namen. Die Versionszeile, die „Neue Revision beginnen“ später anlegt, trägt den Namen von diesem Zeitpunkt; der frühere Name steht im Änderungsprotokoll.

**Stornierte Revisionen** (Status „storniert“) werden nicht gelöscht: Sie bleiben in der Datenbank, ihr Git-Tag bleibt erhalten. Die Revisionsliste und die Auswahl „Version“ im Projektkopf blenden sie aus; **Stornierte zeigen (n)** über der Liste blendet sie ein (der Browser merkt sich die Wahl). Wird die Revision storniert, auf der ein Projekt oder eine Variante eingefroren ist, springt „eingefroren“ auf die letzte nicht stornierte Revision derselben Linie zurück; gibt es keine, ist die Linie nicht mehr eingefroren. Nur die Datenbank ändert sich – Tags, Commits, Stückliste und Dateien bleiben, wie sie sind. Wird der Status später wieder geändert, bleibt „eingefroren“, wo es ist. Steht eine Linie noch aus der Zeit vor dieser Regel auf einer stornierten Revision, zeigt der Reiter einen Hinweis mit **Zurück auf letzte gültige Revision**.

Die Auswahl **Version** in der Projektansicht zeigt wahlweise den Arbeitsstand oder eine freigegebene Revision: „In KiCad öffnen“, 3D-Ansicht, Gerber, Projektordner und Wiki zeigen dann den Stand des Tags (nur lesen). Die Dateien einer Revision gibt es als ZIP. Die Tags holt `elager-cli` beim Klonen mit.

**Dateien an einer Revision.** Gerber-ZIP, Bohr- und Bestückungsdaten, Stücklisten-Export, Schaltplan-PDF gehören nicht ins Repository. Sie hängen an der Revision: in der Revisionsliste Spalte „Dateien“ → „Anhängen“, oder gleich im Dialog „Revision freigeben“. Je Datei bis 256 MiB, je Freigabe bis 1 GiB und 100 Dateien. Hinter nginx gilt das nur mit dem Block für diese Adressen aus der mitgelieferten `nginx-elager.conf`; ohne ihn lässt nginx höchstens 80 MB je Hochladen durch. Eine eingefrorene Revision nimmt Dateien an – genau dafür ist es da: die Gerber genau dieser Revision. Ersetzen gibt es nicht; eine falsche Datei wird gelöscht und neu angehängt. Auf dem Server liegen sie unter `releases/hw/<Projekt-GUID>/<Revisions-GUID>/`.

## Varianten

Manchmal entwickeln sich aus einem Projekt zwei Linien, die nebeneinander weiterleben sollen – etwa eine Platine für den Raspberry Pi (Rev. A) und eine für den Banana Pi (Rev. B). Statt eines zweiten Projekts bekommt das Projekt dann eine **Variante**: einen eigenen Git-Zweig neben `main`.

- **Hauptlinie:** Zweig `main` mit den Tags `v<Version>-<Revision>` wie bisher. Vorhandene Tags und Revisionen bleiben unverändert. Die Hauptlinie kann einen **Anzeigenamen** bekommen (z. B. „BPI“). Ändern lässt er sich mit dem Stift ✎ in der Kopfzeile der Linie in der Revisionsliste oder mit **Anzeigename ändern** oben rechts (wirkt auf die gewählte Linie).
- **Variante:** ein Name aus Buchstaben, Ziffern, `-` und `_` (höchstens 32 Zeichen, nicht `main` und kein Windows-Gerätename wie `CON`, `NUL`, `COM1`, je Projekt eindeutig ohne Rücksicht auf Groß-/Kleinschreibung), Zweig `variante/<Name>`, Tags `v<Version>-<Name>-<Revision>` (z. B. `v1.0-RPI-A`). Die Revisionen zählen je Variante für sich.

**Anlegen.** Reiter „Revisionen“ → **Branch anlegen** (oben) oder **Branch abzweigen** in der Zeile einer Revision (siehe unten): Name, Ausgangsstand (eine freigegebene Revision wie `v1.0-A` oder der aktuelle Stand einer Linie) und optional ein Anzeigename. ElagER legt nur den Zweig im Repository auf dem Server an; kopiert wird nichts.

**Arbeiten.** Hat ein Projekt Varianten, steht in der Projektansicht die Auswahl **Linie**. „In KiCad öffnen“ steht je Linie in ihrer Kopfzeile im Reiter „Revisionen“ und öffnet genau diese Linie: Der Link trägt `&variant=<Name>`, `elager-cli` klont den Zweig in eine eigene Kopie `<ID>@<Name>` neben `<ID>` (nur lesend: `<ID>@<Name>.ro`) und lädt nach KiCad auf diesen Zweig hoch. Ohne HTTPS (kein Link an `elager-cli`) bietet der Dialog für eine Variante keine WebDAV-Adresse an – sie wäre der Ordner der Hauptlinie. **Jede Linie hat ihre eigene Sperre:** RPI und BPI lassen sich gleichzeitig an verschiedenen Arbeitsplätzen bearbeiten. Im Terminal: `elager-cli projects push 24 --variant RPI`, `elager-cli projects discard 24 --variant RPI`; `elager-cli projects status` nennt die Variante.

**Ansehen.** Die gewählte Linie gilt für die ganze Projektansicht und steht in der Adresse (`#/projects/24?line=RPI`):

- **3D, Gerber, Projektordner** zeigen bei einer Variante den Kopf ihres Zweigs `variante/<Name>`: ElagER liest ihn aus Git in eine schreibgeschützte Kopie im Zwischenspeicher (eine je Commit); der Projektordner auf dem Server bleibt auf der Hauptlinie, dort wird nichts umgeschaltet. Ein Hinweis über der Ansicht nennt Variante und Commit. „Gerber als ZIP“ und „Gerber neu erzeugen“ arbeiten ebenfalls auf der gewählten Linie.
- **Version:** Die Auswahl „Version“ bietet nur die freigegebenen Revisionen der gewählten Linie an (z. B. `v1.0-RPI-A`).
- **WebDAV:** Eine Variante ist unter `/dav/@varianten/<Projekt-ID>/<Name>/` nur lesbar erreichbar (Reiter „Projektordner“ → WebDAV-Adresse). Ändern lässt sie sich nur über elager-cli und ihren Zweig.

**Freigeben.** „Revision freigeben“ wirkt auf die gewählte Linie: Für RPI schreibt ElagER die KiCad-Textvariablen auf den Zweig `variante/RPI`, setzt den Tag `v1.0-RPI-A` auf diesen Stand und friert nur diese Linie ein; Hauptlinie und andere Varianten bleiben bearbeitbar. „Neue Revision beginnen“ gibt die Linie wieder frei – oben für die gewählte Linie oder in der Kopfzeile der eingefrorenen Linie selbst. Die Revisionsliste zeigt die Revisionen aller Linien mit dem Branch-Graphen (siehe unten).

**Stückliste je Variante.** Ist eine Variante gewählt, zeigt der Reiter „Stückliste“ ihre eigene Stückliste. „Stückliste importieren“ liest sie aus dem Schaltplan im Kopf ihres Zweigs (Auswahl wie bei der Hauptlinie, aus der schreibgeschützten Kopie), aus einem hochgeladenen Schaltplan oder einer CSV-Datei. Positionen lassen sich Lagervarianten zuordnen und einzeln löschen; neue Positionen von Hand gibt es nur in der Hauptlinie – ein neuer Import („vorhandene ersetzen“) bringt den Stand des Schaltplans. Prüfen, Fehlteile bestellen, Fertigung buchen und die Summenstückliste rechnen mit der Stückliste der gewählten Linie. Ist die Variante eingefroren, bleibt ihre Stückliste, wie sie ist; eine Revision hält aber keinen eigenen Stücklistenstand fest (die Stückliste der Hauptlinie bleibt EleLas `projektpos`). Beim Löschen der Variante geht ihre Stückliste mit.

**Löschen** geht nur, solange die Variante keine Revisionen (gelöschte zählen nicht), keine eigenen Tags und keine Sperre hat, und nur, wenn das Repository des Projektordners erreichbar ist. Die Sperre einer inzwischen gelöschten Variante lässt sich weiter aufheben. Der Stand des Zweigs geht dabei nicht verloren: ElagER legt ihn unter `refs/elager/varianten-geloescht/<Name>-<Zeit>` im Repository ab (nicht mehr angeboten, aber mit git wiederherstellbar); der Name ist danach wieder frei.

### Branches in der Revisionsansicht

Im Reiter „Revisionen“ heißen die Linien **Branches** – so, wie Git sie nennt. Die Liste zeigt alle Branches und alle Revisionen gemeinsam:

- **Kopfzeilen:** Oben steht je Branch eine Zeile mit Titel (Hauptlinie oder Variante mit Anzeigename), Git-Zweig (`main`, `variante/<Name>`), dem Stand `HEAD` als kurzem Commit, dem Ausgangsstand („aus v1.1-B“), dem Zustand (eingefroren als … oder in Bearbeitung) und einer Sperre („Gesperrt von …“). Rechts stehen die Aktionen dieses Branches: **In KiCad öffnen** (genau dieser Branch; auf einem Server mit Projekt-Repositories und WebDAV eingefroren nur lesend, gesperrt zusätzlich „Nur lesen öffnen“; lokal nur die Hauptlinie) und, wenn er eingefroren ist, **Neue Revision beginnen**. Ein Klick auf den Titel wählt den Branch für die übrige Projektansicht (wie die Auswahl „Linie“). Hat ein Projekt keine Linien (eine ältere Versionszeile) oder ist die Übersicht nicht lesbar, steht dort trotzdem eine Zeile bzw. ein Hinweis mit „In KiCad öffnen“ für die Hauptlinie.
- **Branch-Graph:** Links neben den Spalten läuft für jeden Branch eine senkrechte Spur in eigener Farbe. Jede Revision ist ein Punkt auf der Spur ihres Branches, die neueste oben; der Ring ganz oben ist der aktuelle Stand (`HEAD`), ein Punkt im Ring heißt „eingefroren“. Der Punkt der Revision, auf der eine Linie eingefroren ist, ist größer und umrandet. Eine Variante zweigt mit einem Bogen von der Revision ab, aus der sie entstand (Ausgangs-Tag oder -Commit; entstand sie aus dem Stand einer Linie, von der letzten Revision dieser Linie vor ihrem Anlegen). Stornierte Revisionen erscheinen blass, und nur mit „Stornierte zeigen“. Jeder Punkt nennt beim Darüberfahren Version, Tag und Status.
- **Branch abzweigen:** In der Zeile jeder Revision mit Tag (auch stornierter, wenn eingeblendet) öffnet **Branch abzweigen** den Dialog „Branch anlegen“ mit dieser Revision als Ausgangsstand, z. B. `v1.1-B`. Name und Anzeigename eintragen, speichern – der neue Branch `variante/<Name>` erscheint sofort mit eigener Kopfzeile und eigenem „In KiCad öffnen“. So lässt sich eine freigegebene Revision (etwa Rev. B) weiterbearbeiten, ohne die Hauptlinie anzufassen.
- **Freigegebenen Stand ansehen:** Jede Revision mit vorhandenem Tag hat **In KiCad öffnen (nur lesen)**: ElagER legt eine schreibgeschützte Kopie dieses Stands an (wie die Auswahl „Version“ im Projektkopf) und öffnet sie – lokal direkt, auf dem Server über ihre WebDAV-Adresse und `elager-cli` (ohne Sperre, ohne Hochladen).

Rechte: **Branch abzweigen**, **Neue Revision beginnen** in den Kopfzeilen und der Stift ✎ erscheinen nur mit dem Recht `projekte`; der Stift fehlt außerdem, solange das Projekt kein Repository hat. Sperren gelten wie beim Öffnen beschrieben: Hält jemand anderes die Sperre eines Branches, öffnet `elager-cli` ihn nicht schreibend (siehe oben unter „In KiCad öffnen“, Schritt 2).

Wiki und Firmware-Repository gelten für das ganze Projekt, nicht je Variante. Über die KI: `project_revisions` (Feld `lines`), `create_project_variant`, `update_project_variant`, `delete_project_variant` und der Parameter `variant` bei `release_project_revision`, `start_new_revision` und `release_project_lock`, außerdem bei `import_bom`, `project_availability`, `project_summary`, `produce_project`, `order_missing` (Stückliste der Variante) und `project_files` (Dateien im Kopf des Variantenzweigs).

## Stückliste, Verfügbarkeit, Fertigung

{{< bild src="img/screens/projekt.png" alt="Projektansicht mit Stückliste, zugeordneten Varianten und Verfügbarkeit" text="Ein Projekt mit Stückliste und Verfügbarkeit (Demo-Datenbank)." >}}

**Stückliste importieren.** ElagER liest die Stückliste direkt aus dem KiCad-Schaltplan (`.kicad_sch`, KiCad 6 bis 10), mit allen hierarchischen Unterplänen – ein CSV-Export aus KiCad ist nicht nötig, geht aber auch (CSV/TSV). Referenzen werden wie in KiCad über den Blattpfad aufgelöst; mehrteilige Bauteile (U1A/U1B) zählen einmal, Versorgungssymbole fallen weg. „Nicht bestücken“ und nicht annotierte Bauteile meldet der Import als Hinweis.

**Zuordnen.** Der Import sucht passende Varianten im Lager: nach Herstellernummer, nach elektrischem Wert (33k = „R 33 KOhm“, 3p3, 10 uF) oder Teilenummer, dazu nach Gehäuse. Fehlt nur das Gehäuse im Lager, wird die Position dem Bauteil ohne Variante zugeordnet. Mehrdeutiges bleibt offen und lässt sich in der Stückliste zuweisen, auch für viele Positionen auf einmal. Gleiche Bauteile werden zusammengefasst.

**Verfügbarkeit** für N Platinen: Bedarf gegen Bestand je Variante, einschließlich austauschbarer (verwandter) Varianten. Die **Summenstückliste** zeigt je Variante Menge pro Platine und gesamt, Bestand, Fehlmenge und das günstigste Lieferantenangebot mit Kosten; Export als CSV.

**Fertigung buchen** bucht nach einer Rückfrage alle Teile für N Platinen aus dem Lager – ganz oder gar nicht: Fehlt etwas, ändert sich nichts. Rückgängig geht das nur durch Zurückbuchen von Hand. **Fehlteile bestellen** legt Bestellpositionen für alles an, was für N Platinen fehlt.

## Lagerort und Bestückerkiste

Ein Projekt hat zwei Lagerorte, beide im Kopf des Projekts unter dem Namen und über „Lagerort ändern“ zu ändern (auch bei einem eingefrorenen Projekt – der Lagerort ist Organisation, nicht Inhalt der Version):

- **Lagerort (Projektkiste):** wo das Projekt liegt – Platinen, Muster, Gehäuse, Material. Eine Kiste und auf Wunsch ein Fach darin. Die Kiste steht in EleLas Spalte `projekt.Kiste_ID`, das Fach in der ElagER-Tabelle `elager_projekt_lagerort` (Erweiterung ab Version 46); eine andere Kiste leert das Fach.
- **Bestückerkiste:** wo das Material zum Bauen gesammelt wird (EleLa `projekt.BKiste_ID`). Den **Status** der Bestückerkiste aus EleLa (`BKisteStatus`) zeigt ElagER in Klammern an, ändert ihn aber nie – seine Werte sind von EleLa nicht beschrieben.

**Unterprojekte erben.** Hat ein Unterprojekt (z. B. die Anzeigeplatine unter dem Fräslift) keinen eigenen Lagerort oder keine eigene Bestückerkiste, gilt der Wert des nächsten übergeordneten Projekts, das einen hat – je Art getrennt. Geerbte Werte stehen grau mit „über <Projekt>“. Ein eigener Wert geht immer vor.

**Kiste und Suche.** Die Seite einer Kiste nennt die Projekte, die sie als Lagerort oder Bestückerkiste eingetragen haben (mit Fach, Status und wie viele Unterprojekte erben). Die Suche findet ein Projekt auch über seine Kiste: der gescannte Kisten-Code `EL-K<Nr>` zeigt Kiste und Projekte, der Name der Kiste die Projekte darin.

**Etikett.** Das Projektetikett hat eine zusätzliche Zeile „Lagerort“, vorbelegt mit dem gültigen Lagerort („Lagerort: Projektregal 1 Fach 3“); leer bleibt sie weg.

**Material in Bestückerkiste umlagern.** Im Bereich „Verfügbarkeit“ (Hauptlinie, Recht „Bestand“) legt „In Bestückerkiste umlagern“ das Material der Stückliste für N Platinen in die Bestückerkiste (die eigene oder die geerbte):

1. **Vorschau – es wird nichts gebucht.** Je Variante: Bedarf, was schon in der Bestückerkiste liegt, wie viel von welchem Lagerplatz kommt und was fehlt. Genommen wird nur verfügbarer Bestand wie bei der Verfügbarkeit (nicht aus gesperrten Lagerplätzen, nicht aus Projektkisten mit EleLa-Status, nicht aus der Bestückerkiste eines Projekts – dort liegt schon gesammeltes Material), der vollste Platz zuerst. **Fehlmengen bleiben stehen**, ElagER erfindet keinen Bestand.
2. **Buchen nach Bestätigung.** ElagER rechnet mit dem aktuellen Bestand neu und bucht jede Bewegung als gewöhnliche **Umlagerung** mit zwei Journalzeilen („Umlagerung nach …“ / „Umlagerung von …“). Fehlt der Variante noch ein Platz in der Bestückerkiste, wird er angelegt und dem Projekt zugeordnet (`bauteilkiste.Projekt_ID`); ein vorhandener Platz ohne Projekt wird ebenfalls dem Projekt zugeordnet.

Ein zweiter Lauf lagert nur noch um, was zu den schon gesammelten Teilen fehlt. Hat eine Variante in der Bestückerkiste schon einen Platz für ein **anderes** Projekt oder liegt sie dort mehrfach im selben Fach, ist der Zielplatz unklar: die Zeile wird übersprungen und genannt, sie lässt sich von Hand umlagern. Positionen ohne zugeordnete Variante werden ebenfalls genannt.

Für die KI: `get_project` liefert beide Lagerorte (`lagerort`, je mit `eigen`, `wirksam`, `ueber`), `set_project_location` setzt oder leert sie, `kit_project` zeigt die Vorschau und bucht erst mit `confirm: true`.

## Mails eines Projekts

Der Reiter **Mails** eines Projekts hat den Schalter **Mail** (Standard: aus). Eingeschaltet führt ElagER im Mailkonto für Projektordner den IMAP-Ordner `Projekte/<Projektname>`: Kopien der versendeten Rechnungen, Angebote und Bestellungen des Projekts und die Antworten darauf landen dort, dazu alles, was man selbst hineinzieht. Der Reiter listet die Mails und zeigt eine Mail nur als Text (nie HTML, keine nachgeladenen Inhalte), Anhänge zum Herunterladen. Umbenennen des Projekts benennt den Ordner um; Ausschalten oder Löschen des Projekts lässt den Ordner stehen. Einzelheiten: [Mailordner je Projekt]({{< relref "firmendaten.md#mailordner-je-projekt" >}}).

## 3D- und Gerber-Ansicht

**3D-Ansicht** (Reiter im Projekt): ElagER exportiert die Platine mit `kicad-cli pcb export glb` auf dem Server und zeigt sie im Browser zum Drehen, Verschieben und Zoomen. Dafür braucht der Server **KiCad 9 oder neuer** (`kicad-cli` im `PATH` oder über `ELAGER_KICAD_CLI`) und die 3D-Modelle: die Standardmodelle aus dem KiCad-Paket (`kicad-packages3d`) und die eigenen über `${ELAGER_LIB}`, das ElagER auf die Arbeitskopie der Bibliothek setzt.

- Der Export liegt im Zwischenspeicher, bis sich die Platine ändert. Fehlten Modelle, versucht ElagER es neu, sobald sich die Modellordner ändern. Bauteile ohne 3D-Modell stehen unter der Ansicht.
- „Neu erzeugen“ exportiert am Zwischenspeicher vorbei (Recht `projekte`), etwa wenn auf dem Server ein Modell ersetzt wurde.
- „Bild erzeugen“ rendert die aktuelle Ansicht im Browser als PNG (1600 Pixel breit). „Als Projektbild verwenden“ macht es zum Bild des Projekts; das bisherige bleibt unter „Bilder“.

**Gerber-Ansicht** (Reiter „Gerber“): zeichnet die Fertigungsdateien des Projektordners im Browser, alle Lagen übereinander wie in GerbView, jede in eigener Farbe, dazu eine Ansicht von Ober- und Unterseite. Den Gerber-Ordner gibt es mit einem Klick als ZIP für den Leiterplattenfertiger. Im ZIP liegen alle Gerber- und Bohrdateien flach, ohne Unterordner, wie JLCPCB es erwartet. Nur wenn zwei Dateien gleich heißen (Groß- und Kleinschreibung zählt nicht), steht der Ordner vorn im Namen (`a/b/x.gbr` → `a_b_x.gbr`); ist auch dieser Name schon vergeben, kommt eine Nummer dazu (`a_b_x-2.gbr`). Alle Namen im ZIP und der Name des ZIPs selbst sind reines ASCII: Umlaute werden ausgeschrieben (`Fräslift-F_Cu.gbr` → `Fraeslift-F_Cu.gbr`, ß → ss), andere Sonderzeichen werden zu `_`. Die Dateien im Projekt behalten ihren Namen. Die Auftragsdatei von KiCad (`.gbrjob`) nennt dann die neuen Namen.

- **„Gerber neu erzeugen“** (nur im „Arbeitsstand“, Recht `projekte`): ElagER erzeugt Gerber- und Bohrdateien aus der Platine (`.kicad_pcb`) im Kopf der gewählten Linie mit `kicad-cli` auf dem Server und checkt sie in deren Zweig ein (`main` bzw. `variante/<Name>`, Commit „Gerber neu erzeugt aus <Commit7>“, Autor ist der angemeldete Benutzer). Gelesen wird der eingecheckte Stand, nie eine Arbeitskopie.
- Einstellungen wie in KiCad: Hat die Platine Plot-Einstellungen gespeichert (Dialog „Plotten“), gelten deren Lagen, Endungen und Format (`--board-plot-params`); sonst übliche Vorgaben der Leiterplattenfertiger (Kupfer, Paste, Bestückungsdruck, Lötstopp, Umriss; Protel-Endungen). Die Bohrdaten richten sich nach den vorhandenen Bohrdateien der Linie im gewählten Ordner (eine Datei oder PTH/NPTH getrennt, mm oder Zoll), sonst Excellon, mm, PTH/NPTH getrennt; ihr Nullpunkt folgt den Gerber-Dateien.
- Die Dateien landen dort, wo die Gerber-Dateien der Linie schon liegen; liegen welche in mehreren Ordnern, im Ausgabeordner der Plot-Einstellungen (ist er keiner davon, lehnt ElagER ab und nennt die Ordner). Gibt es noch keine, im Ausgabeordner der Plot-Einstellungen, sonst in `gerber/`. Alle Dateien, die `kicad-cli` schreibt, werden eingecheckt; Gerber- und Bohrdateien in diesem Ordner, die nicht neu entstehen, werden entfernt. Ist alles bytegleich, gibt es keinen Commit.
- Abgelehnt, solange die Linie gesperrt ist (KiCad offen, elager-cli-Arbeitskopie, KiCad-Sperrdateien `~*.lck` im Projektordner), sie eingefroren ist oder das Projekt kein Git-Repository hat; für die Hauptlinie auch, wenn im Projektordner nicht `main` (bzw. `master`) ausgecheckt ist oder die KiCad-Dateien dort nicht eingecheckte Änderungen haben, für eine Variante, wenn ihr Zweig im Projektordner ausgecheckt ist. Danach zeigen Gerber-Ansicht und „Gerber als ZIP“ den neuen Stand. Wer die Linie danach in KiCad öffnet, holt den Commit mit.

**Projektordner** (Reiter): Dateien durchblättern mit Filter PDF, KiCad, Gerber, Bilder, 3D-CAD, Dokumente; Ordner als ZIP herunterladen.

## CAD-Daten an Varianten

ElagER liest, was EleLa an KiCad-Daten speichert: das Schaltplansymbol an der Variante (`Library:Symbol`), die Footprints am Gehäuse (`F1`, `F2` … als `Bibliothek:Footprint`), die 3D-Modelle aus den Footprint-Dateien. Dazu lassen sich CAD-Dateien (STEP, GLB, STL, WRL …) direkt an eine Variante hängen. Die Bauteilansicht zeigt das alles unter „CAD“ im Variantenbaum, mit dem Hinweis, ob ein Symbol, Footprint oder Modell gefunden wurde oder fehlt.

## Das Lager in KiCad (HTTP-Bibliothek)

Ab KiCad 8 kann KiCad Bauteile aus einer **HTTP-Bibliothek** holen. ElagER stellt das Lager so bereit: Im Symbol-Wähler von KiCad erscheint eine Bibliothek „ElagER“ mit den Kategorien von ElagER (Typ-Baum, z. B. „Transistor / Bipolar“). Wer ein Bauteil daraus setzt, bekommt Symbol, Footprint, Datenblatt, Hersteller und Artikelnummer – auf Wunsch auch, was im Lager steht.

**Was erscheint.** Ein Eintrag in KiCad ist eine **Variante**, nicht das Bauteil: Symbol, Gehäuse (Footprint), Hersteller, Artikelnummer und Bestand hängen in ElagER an der Variante. Aufgeführt wird nur, was ein vollständiges Symbol hat (`Bibliothek:Symbol`, siehe [CAD-Daten an Varianten](#cad-daten-an-varianten)); hat die Variante keins, zählt das Symbol des Bauteils. Varianten ohne Symbol fehlen (das Log nennt ihre Zahl auf Stufe *debug*), ebenso in EleLa gelöschte und solche mit dem Status „verschrottet“ oder „gesperrt“. Der Name in KiCad ist „Variante Gehäuse (EL-V*Nummer*)“ – der Code macht ihn eindeutig und ist derselbe wie auf den Kanban-Karten.

**Felder.** KiCad kopiert die Felder beim Setzen eines Symbols **dauerhaft in den Schaltplan** – und damit in jede Datei, die man weitergibt (Kunde, Fertiger, öffentliches Repository). Deshalb gehen standardmäßig nur Angaben hinaus, die das Bauteil beschreiben; Interna des eigenen Lagers bleiben aus:

| Feld | Inhalt | Standard |
|---|---|---|
| Value | Name des Bauteils (sichtbar) | ja |
| Footprint | erster Footprint des Gehäuses (`F1`) | ja |
| Datasheet | Web-Adresse des Datenblatts (Hersteller-Link oder die Quelle eines gespeicherten Datenblatts) | ja |
| Description | Beschreibung des Bauteils | ja |
| Hersteller, Artikelnummer | von der Variante, falls eingetragen | ja |
| ElagER | der Code `EL-V<Nummer>` (ohne Serveradresse) | ja |
| Lagerbestand | Stück über alle Lagerplätze | nur intern |
| Lagerort | Kiste/Fach der Plätze mit Bestand (z. B. „Reserve, Sorter 5/27h“), höchstens fünf; ohne Bestand alle Plätze der Variante | nur intern |
| Lieferant, Bestellnummer | das erste Lieferantenangebot mit Bestellnummer, falls vorhanden | nur intern |
| ElagER-Link | Link auf das Bauteil in ElagER, mit Serveradresse | nur intern |
| Datasheet (intern) | das in ElagER gespeicherte Datenblatt (`/api/datasheets/<ID>/file`) statt des Web-Links | nur intern |

Die internen Felder schaltet `HttpIntern=1` im Abschnitt `[KiCad]` der ElageR.ini ein (Einstellungen → ElagER, im Serverbetrieb per `sudoedit /etc/elager/elager.ini`). Der Schalter gilt sofort, ohne Neustart, und für alle, die die Bibliothek nutzen. Sinnvoll ist er nur, wenn die Schaltpläne im Haus bleiben. Der Abschnitt „KiCad-HTTP-Bibliothek“ in den Einstellungen sagt nach dem Herunterladen, ob er an ist.

Bis auf „Value“ sind alle Felder im Schaltplan ausgeblendet. Lagerbestand und Lagerort sind der Stand beim Setzen des Symbols; „Symbole aus Bibliothek aktualisieren“ in KiCad holt den aktuellen Stand. Die Stückliste aus KiCad trägt die Felder mit. Einmal übernommene Felder entfernt das Ausschalten nicht aus vorhandenen Schaltplänen.

### Einrichten

1. **Datei holen.** In ElagER unter *Einstellungen → Allgemein* auf „ElagER.kicad_httplib herunterladen“ klicken. Die Datei enthält die Adresse des Servers, wie der Browser ihn erreicht, und einen Schlüssel (siehe unten). Auf einem Arbeitsplatz mit `elager-cli` geht es auch ohne Browser:

   ```sh
   elager-cli library httplib            # Probelauf: zeigt, was sich ändern würde
   elager-cli library httplib --apply    # holt die Datei und trägt sie ein (KiCad vorher schließen)
   ```

   `--apply` legt die Datei unter `~/.local/share/elager-cli/kicad/ElagER.kicad_httplib` ab (nur für den eigenen Benutzer lesbar; nie in den Bibliotheksklon, denn der wird über Git geteilt) und trägt sie als Bibliothek „ElagER“ vom Typ *HTTP* in die globale `sym-lib-table` ein – mit Sicherung und denselben Schutzregeln wie `library setup`. Gibt es schon einen Eintrag „ElagER“ mit anderem Pfad, trägt der Befehl nichts ein, schreibt auch die Datei nicht, sagt, wie man den Eintrag in KiCad entfernt, und endet mit Rückgabewert 1.

2. **Von Hand in KiCad eintragen** (ohne `elager-cli`): KiCad → *Einstellungen → Symbolbibliotheken verwalten…* → Reiter *Global* → Ordnersymbol „Vorhandene Bibliothek hinzufügen“ → die Datei `ElagER.kicad_httplib` wählen. KiCad erkennt den Typ *HTTP* an der Endung; Spitzname z. B. `ElagER`.

3. **Ausprobieren:** Symbol hinzufügen (`A`) → Bibliothek „ElagER“ aufklappen → Kategorie wählen. Die Kategorienliste hält KiCad zehn Minuten, ein Bauteil eine Minute; neue Bauteile erscheinen danach oder nach einem Neustart von KiCad.

Die Symbole und Footprints selbst kommen weiter aus den Bibliotheken, die KiCad kennt (KiCad-Standardbibliotheken, die eigene Bibliothek über `${ELAGER_LIB}`). Fehlt dem Rechner die Bibliothek eines Symbols, zeigt KiCad ein leeres Symbol mit Hinweis.

### Schlüssel und Rechte

KiCad kann sich nicht anmelden; es schickt bei jeder Anfrage den Schlüssel aus der Datei (`Authorization: Token …`). Dieser **KiCad-Schlüssel** öffnet nur die Bibliothek unter `/kicad/v1/` – lesend, nichts sonst in ElagER. Welcher in der Datei steht, hängt davon ab, wie man sie holt:

- **angemeldet** (Browser oder `elager-cli`): der eigene Schlüssel des Benutzers. Er gilt nicht mehr, sobald das Passwort geändert oder der Zugang gesperrt wird – dann die Datei neu holen. Abmelden macht ihn nicht ungültig.
- **mit dem Server-Token**: ein aus dem Token abgeleiteter Schlüssel (nie der Token selbst, der auch schreiben dürfte). Er gilt, bis der Token geändert wird.
- **ElagER auf diesem Rechner** (127.0.0.1 ohne Token) oder **offener Netzbetrieb**: kein Schlüssel; die Bibliothek ist dort so offen wie der Rest von ElagER.

Gespeichert wird dafür nichts: Der Schlüssel wird bei jeder Anfrage aus Passwort-Hash bzw. Token nachgerechnet (HMAC-SHA256). Die Datei nicht weitergeben – wer sie hat, kann das Lager lesen, bis der Schlüssel ungültig wird. Fremde Webseiten (Origin) lehnt `/kicad/` ab wie `/api`. Falsche Schlüssel zählt ElagER je Adresse wie fehlgeschlagene Anmeldungen, sofern die Anfrage nicht ohnehin hereindarf (ein veralteter Schlüssel auf diesem Rechner zählt nicht): Nach 20 in 15 Minuten antwortet `/kicad/` dieser Adresse auf Schlüssel mit 429, bis die Frist um ist. Die heruntergeladene Datei schickt ElagER mit `Cache-Control: no-store`.

Die Datei braucht die volle Adresse des Servers. Lässt sie sich aus der Anfrage nicht bestimmen (keine brauchbare Host-Kopfzeile), liefert ElagER keine Datei (422) und die Oberfläche zeigt einen Hinweis statt eines unbrauchbaren Downloads.

Der Datenblatt-Link öffnet sich im Browser; hinter einer Anmeldung muss der Browser dafür in ElagER angemeldet sein.
