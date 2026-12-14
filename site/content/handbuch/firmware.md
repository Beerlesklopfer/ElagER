---
title: "Firmware"
linkTitle: "Firmware"
weight: 50
kurz: "Ein eigenes Git-Repository je Projekt, Freigaben als fw-Tags, welche Firmware zu welcher Hardware-Revision passt, was ins Repository gehört."
description: "Firmware mit ElageR: Firmware-Repository je Projekt, fw-Tags, Firmware freigeben, Zuordnung zu Hardware-Revisionen, Dateien an Freigaben."
---

Jedes Projekt hat neben dem Hardware-Repository (dem Projektordner, siehe [Kapitel 4]({{< relref "kicad.md#projekte-als-git-repositories" >}})) ein eigenes **Firmware-Repository**. Hardware und Firmware haben so jede ihre eigene Geschichte und ihre eigenen Versionsnummern. Was zusammenpasst, hält ElageR bei jeder Firmware-Freigabe fest.

{{< bild src="img/handbuch/hardware-firmware.svg" alt="Zwei Zeitstrahlen: oben Hardware-Revisionen v1.0-A, v1.0-B, v2.0-A; unten Firmware-Freigaben fw-1.0.0, fw-1.1.0, fw-2.0.0; Linien zeigen, welche Firmware zu welcher Hardware-Revision passt." text="Hardware-Revisionen und Firmware-Freigaben eines Projekts. Eine Firmware kann zu mehreren Hardware-Revisionen passen." >}}

| | Hardware | Firmware |
|---|---|---|
| Repository | Projektordner unter `ProjektRoot` | Bare-Repository `firmware/<ID>.git` |
| Adresse | `/git/projects/<ID>.git` | `/git/projects/<ID>/firmware.git` |
| Freigabe | „Revision freigeben“ | „Firmware freigeben“ |
| Tag | `v<Version>-<Revision>`, z. B. `v1.0-A` | `fw-<x.y.z>`, z. B. `fw-1.2.0` |
| Datenbank | EleLa-Tabelle `projektversion` | ElageR-Tabelle `elager_firmware_release` |
| Hochladen | nur mit der Sperre des Projekts | ohne Sperre |
| Werkzeug am Arbeitsplatz | `elager-cli` (sperrt, holt, lädt hoch) | normales `git` |

## Repository anlegen

Ein Firmware-Repository entsteht nur auf Wunsch: in der Projektansicht im Abschnitt „Firmware“ (bei den Revisionen) mit **„Firmware-Repository anlegen“** (Recht `projekte`). ElageR legt den Zweig `main` an, mit einer `.gitignore` für die Build-Ausgaben der üblichen Werkzeuge (PlatformIO, CMake, Arduino, STM32CubeIDE, Keil, IAR, Zephyr): `build/`, `.pio/`, `cmake-build-*/`, `*.o`, `*.elf`, `*.bin`, `*.hex`, `*.uf2`, `*.map` und andere. Klonen und Hochladen legen nie etwas an; ohne Repository antwortet der Server 404.

Danach zeigt die Projektansicht die Zeile zum Klonen:

```sh
git clone https://elager.example.org/git/projects/42/firmware.git
```

## Klonen und hochladen

Das Firmware-Repository benutzt man mit dem normalen `git`. Eine Unterstützung in `elager-cli` gibt es für die Firmware noch nicht.

- **Anmeldung:** ElageR-Benutzername und Kennwort (HTTP Basic, nur über HTTPS). git fragt danach; wer es nicht jedes Mal eintippen will, benutzt den Credential-Helfer seines Systems.
- **Klonen:** jede Anmeldung.
- **Hochladen:** ein ElageR-Benutzer mit dem Recht `projekte`. Der Token wird abgelehnt: Er gehört keinem Benutzer.
- **Keine Sperre:** Anders als bei der Hardware braucht ein Push keine Sperre, und eingefrorene Hardware-Revisionen spielen keine Rolle.
- **Zweige:** Eigene Zweige dürfen angelegt, umgeschrieben und gelöscht werden. `main` nur per Fast-Forward und nie löschen.
- **Tags:** lehnt der Server ab. Die `fw-*`-Tags setzt nur ElageR beim Freigeben.

Jeder neue Commit wird geprüft, nicht nur der letzte Stand. Abgelehnt werden:

- symbolische Links und Submodule,
- Geheimnisse und Schlüssel: `.env`, `*.pem`, `.ssh/`, `.gnupg/`,
- Einstellungs- und Datenbankdateien: `*.ini`, `*.ini.bak`, `*.db`, SQLite-Dateien.

Erlaubt sind `platformio.ini` (genau dieser Name, in jedem Ordner) sowie versteckte Ordner wie `.vscode/` und `.github/`. Eine Ablehnung zeigt git als `! [remote rejected] … (<Grund>)`; im Repository ändert sich dann nichts.

## Was ins Repository gehört

ElageR prüft nur die Dateien oben. Was darüber hinaus ins Repository gehört, entscheidet das Projekt. Eine Empfehlung, die zu den Regeln des Servers passt:

**Ins Repository:** Quelltext, Build-Beschreibung (`platformio.ini`, `CMakeLists.txt`, Makefiles), Partitionstabellen, Linker-Skripte, Dokumentation. Bei ESP-IDF die Vorgaben in `sdkconfig.defaults` statt der erzeugten `sdkconfig`: Die erzeugte Datei hängt von der Werkzeugversion ab und kann Zugangsdaten enthalten, wenn man sie über `menuconfig` eingetragen hat. ElageR erkennt eine `sdkconfig` nicht als Geheimnis – darauf muss man selbst achten.

**Nie ins Repository:**

- Build-Ausgaben: Firmware-Images, `.elf`, `.map`. Sie gehören als Datei an die Freigabe (siehe unten).
- Geräteschlüssel, Zertifikate, Werks- und Kalibrierdaten einzelner Geräte (etwa NVS- oder Factory-Partitionen als `.bin`). `*.pem` lehnt der Server ab; ein `.bin` schließt nur die `.gitignore` aus, ein `git add -f` käme durch.
- WLAN-Kennwörter und API-Schlüssel in Quelltextdateien.

## Firmware freigeben

„Firmware freigeben“ in der Projektansicht (Recht `projekte`) fragt:

- **Version** nach SemVer, ohne führende Nullen, z. B. `1.2.0`. Daraus wird der Tag `fw-1.2.0`.
- **Commit oder Zweig** – Standard ist die Spitze von `main`. Der Commit muss auf einem Zweig liegen.
- **Notiz.**
- **Hardware-Revisionen,** zu denen diese Firmware passt: ein Häkchen je Revision des Projekts.
- **Dateien** (optional): Firmware-Images, die gleich an die Freigabe gehängt werden.

ElageR setzt den annotierten Tag `fw-1.2.0` und trägt die Freigabe in `elager_firmware_release` ein: Projekt, Tag, Version, Commit, Notiz, wer, wann und die passenden Hardware-Revisionen. Ein schon vorhandener Tag wird abgelehnt, ebenso Revisionen eines anderen Projekts. Bricht der Browser ab, läuft die Freigabe trotzdem zu Ende.

## Welche Firmware passt zu welcher Hardware?

Die Zuordnung entsteht beim Freigeben der Firmware, nicht beim Freigeben der Hardware: Wer `fw-1.1.0` freigibt, hakt die Revisionen `v1.0-A` und `v1.0-B` an. So kann eine Firmware zu mehreren Hardware-Revisionen passen und eine Hardware-Revision zu mehreren Firmware-Ständen.

- Die **Revisionsliste** zeigt je Hardware-Revision die passenden Firmware-Tags.
- Der Abschnitt **Firmware** listet alle Freigaben mit Tag, Datum, passenden Hardware-Revisionen, Notiz und Bearbeiter.
- Über die Schnittstellen: `GET /api/projects/<ID>/revisions/<Versions-ID>/firmware` bzw. das MCP-Werkzeug `firmware_releases` mit `version_id`.

**Schutz vor fremden Daten.** Repository und Freigaben merken sich die `IDGUID` des Projekts. Löscht jemand ein Projekt in EleLa und bekommt ein neues Projekt dieselbe ID, antworten Git, REST und MCP mit 409, statt ihm die fremde Firmware zu zeigen.

## Dateien an Freigaben

Build-Ausgaben kommen nie in ein Repository. Sie hängen an einer Freigabe – an einer Hardware-Revision (Gerber, Bestückungsdaten, Stückliste, PDF) oder an einer Firmware-Freigabe (Images wie `.bin`, `.hex`, `.elf`, `.uf2`).

- **Anhängen:** Spalte „Dateien“ → „Anhängen“ in der Revisionsliste bzw. bei den Firmware-Freigaben, oder gleich im Freigabe-Dialog. Recht `projekte`.
- **Grenzen:** je Datei 256 MiB, je Freigabe zusammen 1 GiB und 100 Dateien. Hinter nginx gilt das nur mit dem Block für diese Adressen aus der mitgelieferten `nginx-elager.conf`; ohne ihn lässt nginx höchstens 80 MB je Hochladen durch. Ein Dateiname ist je Freigabe eindeutig; ein vorhandener wird abgelehnt, nie ersetzt.
- **Herunterladen:** jede Anmeldung, einzeln oder alle als ZIP. ElageR liefert die SHA-256 jeder Datei mit.
- **Löschen:** mit dem Recht `projekte`; es steht mit Benutzer, Name, Größe und Prüfsumme im Protokoll.

Auf dem Server liegen die Dateien unter `releases/hw/…` bzw. `releases/fw/…`, sortiert nach den GUIDs von Projekt und Freigabe, und in der Tabelle `elager_release_file`.
