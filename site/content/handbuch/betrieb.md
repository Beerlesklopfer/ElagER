---
title: "Löschen, Sichern, Aktualisieren"
linkTitle: "Löschen, Sichern, Updates"
weight: 90
kurz: "Sicherer Betrieb im Netz, Projekte in den Papierkorb legen und zurückholen, was zur Datensicherung gehört, Server und Arbeitsplätze aktualisieren."
description: "Sicherer Betrieb (LAN, VPN, HTTPS, Anmeldung), Projekte löschen und wiederherstellen (Papierkorb), Datensicherung eines ElageR-Servers, Updates mit Versionsschutz."
---

## Projekte löschen und Papierkorb

ElageR löscht Projekte nie endgültig. „Löschen“ legt ein Projekt in den Papierkorb, „Wiederherstellen“ holt es samt Dateien zurück. Der Papierkorb braucht die ElageR-Erweiterung ab Version 21.

**Löschen:** Knopf „Löschen“ im Kopf der Projektansicht. Der Dialog zeigt die Projekt-ID; zur Bestätigung tippt man den Projektnamen ein (bei einem Projekt ohne Namen die ID). Hat das Projekt Revisionen oder Firmware-Freigaben, kommt eine zweite Bestätigung dazu.

ElageR lehnt das Löschen ab, solange

- der Projektordner gesperrt ist, also jemand das Projekt gerade in KiCad bearbeitet,
- das Projekt Unterprojekte hat, die nicht im Papierkorb liegen.

**Was passiert:**

- In der Datenbank kommt eine Zeile in `elager_projekt_papierkorb` dazu (wer, wann). Die Projektzeile selbst bleibt unverändert, EleLa sieht das Projekt weiter.
- In ElageR verschwindet das Projekt aus Liste, Baum, Suche, Übersicht und den Codes `EL-P…`. Detail, Stückliste, Revisionen, Firmware, Wiki und Git antworten „liegt im Papierkorb“.
- Die Dateien werden verschoben, nicht vernichtet: Projektordner mit `.git`, Firmware-Repository und Dateien an Freigaben kommen nach `.elager-trash/<ID>-<GUID>` in derselben Ablage. Punkt-Ordner gibt ElageR nie heraus, auch nicht über WebDAV oder Git.
- Ein Ordner bleibt liegen, wenn ihn womöglich noch etwas anderes benutzt (ein anderes Projekt, ein Bauteil, eine Variante oder Adresse, deren Handbuch-Pfad dorthin zeigt). Das steht dann als Notiz beim Papierkorb-Eintrag.

**Wiederherstellen:** Knopf „Papierkorb“ über der Projektliste. Er zeigt die gelöschten Projekte mit Zeitpunkt, Benutzer und „Wiederherstellen“. Die Dateien kommen unter denselben Namen zurück; Repository-Adressen und Freigabe-Dateien gelten danach wie vorher. Ein Unterprojekt lässt sich erst nach seinem übergeordneten Projekt zurückholen. Liegt inzwischen ein gleichnamiger Ordner an der alten Stelle, lehnt ElageR ab und verschiebt nichts.

Ordner in `.elager-trash` ohne Papierkorb-Eintrag (etwa nach einem Absturz) zeigt der Papierkorb gesondert an. Zurückschieben muss man sie von Hand.

Die KI löscht mit `delete_project` und holt mit `restore_project` zurück; sie fragt vorher und nennt das Projekt (siehe [KI-Schnittstelle]({{< relref "ki-mcp.md" >}})).

## Sicherer Betrieb

ElageR enthält Lager, Projekte, Adressen und Belege eines Betriebs. Es ist für das eigene Netz gebaut, nicht als öffentlicher Internetdienst.

**Nicht direkt ins Internet stellen.** Keine Portweiterleitung am Router auf ElageR oder auf den Datenbankserver. Erreichbar sein soll ElageR nur

- auf dem eigenen Rechner (Standard: `127.0.0.1:8484`),
- im geschützten LAN, oder
- von unterwegs über ein **VPN** (etwa WireGuard oder OpenVPN) ins LAN, nie über eine offene Adresse.

Dasselbe gilt für die Datenbank selbst (PostgreSQL, MySQL/MariaDB, die SQLite-Datei auf einer Freigabe): nur im LAN, nie aus dem Internet.

**Im LAN: HTTPS und Anmeldung.** Sobald andere Rechner ElageR erreichen (`[Server] Bind` auf eine Netzadresse wie `0.0.0.0` oder hinter einem Reverse-Proxy), gehören dazu:

- **HTTPS** über einen Reverse-Proxy (siehe [nginx]({{< relref "installation.md#nginx" >}})) oder direkt mit `--tls-cert`/`--tls-key`. Ohne HTTPS gehen Kennwörter, Token und Daten unverschlüsselt durchs Netz.
- **Anmeldung eingeschaltet:** mindestens einen Benutzer anlegen (`elager user add <name> --role admin`, siehe [Benutzer und Token]({{< relref "installation.md#benutzer-und-token" >}})). Ohne Benutzer und ohne Token kann jeder im Netz lesen und buchen. ElageR meldet das beim Start im Log und zeigt in der Oberfläche einen Warnhinweis.
- ElageR hinter einem Proxy nur an `127.0.0.1` binden, damit niemand am Proxy vorbei zugreift, **und `[Server] Proxy=1` setzen** (bzw. `--behind-proxy`). Ohne diese Einstellung hält ElageR alle Anfragen über den Proxy für lokale Anfragen vom Server selbst: jeder im LAN hätte dann ohne Anmeldung vollen Zugriff, und es erscheint keine Warnung. Das mitgelieferte `elager-server.ini` setzt `Proxy=1` bereits.

**MCP-Token wie ein Kennwort behandeln.** Der Token aus `[Server] Token` öffnet die ganze KI-Schnittstelle:

- lang und zufällig wählen (etwa `openssl rand -hex 32`), nicht in Git, Tickets oder Chats ablegen,
- in einer `.mcp.json` im Projekt nur als `${ELAGER_TOKEN}` eintragen, den Wert in der Umgebung des Arbeitsplatzes,
- die `elager.ini` nur für den Dienst lesbar halten,
- bei Verdacht oder wenn jemand ausscheidet: neuen Token setzen, Dienst neu starten, Clients umstellen.

**Regelmäßig sichern und die Rücksicherung üben.** Siehe [Datensicherung](#datensicherung). Eine Sicherung, die nie zurückgespielt wurde, ist ungeprüft.

## Datensicherung

ElageR hat keine eigene Sicherungsfunktion. Gesichert werden muss:

| Was | Wo (Server-Paket) | Inhalt |
|---|---|---|
| Datenbank | je nach Dialekt: SQLite-Datei, PostgreSQL- oder MySQL-Datenbank | Lager, Projekte, Bestellungen, Datenblätter und Bilder (als BLOB), ElageR-Tabellen mit Benutzern, Wissen, Freigaben, Betriebsdaten, Rechnungen, Bestellbelegen und Versandprotokollen |
| Konfiguration | `/etc/elager` | `elager.ini` (auch `[Mail]`), `elela.ini`, eine `PasswortDatei` für den Mailserver, Signaturschlüssel für Updates |
| Ablage | `/var/lib/elager` | Projektordner mit ihren `.git`, Bibliothek (`library.git` und Arbeitskopie), Firmware-Repositories, Dateien an Freigaben, `.elager-trash`, Rechnungsordner `invoices` mit den PDFs der Rechnungen und unter `bestellungen/` der Bestellungen |
| nginx | Site-Datei, Zertifikat | |

Datenbank und Ablage gehören zusammen: Revisionen, Firmware-Freigaben und der Papierkorb verweisen von der Datenbank auf Git-Tags und Ordner, ausgestellte Rechnungen und versendete Bestellungen auf ihre PDF-Datei samt Prüfsumme. **Rechnungen müssen gesetzlich aufbewahrt werden** (Frist mit der Steuerberatung klären): Datenbank und Rechnungsordner gehören in jede Sicherung, und man sichert und spielt sie zum selben Zeitpunkt zurück. Wir empfehlen, den Dienst dafür kurz anzuhalten (`sudo systemctl stop elager-server.service`, genau so erlauben es auch die mitgelieferten sudo-Regeln); ein gestoppter Server bleibt gestoppt, bis man ihn wieder startet.

**So sichern** (Beispiele; `<server>`, `<db>`, `<benutzer>` und Ziele anpassen):

```sh
# Dienst anhalten, EleLa auf allen Rechnern schließen
sudo systemctl stop elager-server.service

# SQLite: die Datei kopieren, solange niemand sie offen hat
cp /pfad/zur/EleLa.db /sicherung/EleLa-$(date +%F).db

# PostgreSQL
pg_dump -h <server> -U <benutzer> -Fc <db> > /sicherung/elela-$(date +%F).dump

# MySQL/MariaDB
mysqldump -h <server> -u <benutzer> -p --single-transaction --routines --triggers <db> > /sicherung/elela-$(date +%F).sql

# Ablage und Konfiguration
sudo tar -C / -czf /sicherung/elager-daten-$(date +%F).tar.gz var/lib/elager etc/elager

sudo systemctl start elager-server.service
```

Auf einem Einzelplatz ohne Server-Paket gehören statt `/var/lib/elager` die Ordner dazu, die in der `elager.ini` unter `[Dateien]` stehen (`ProjektRoot`, `Library`, `Rechnungen`, `Handbuch`, `DocRoot`), dazu `elager.ini` und `EleLa.ini`. Datenblätter und Bilder, die ElageR in der Datenbank speichert, sind mit der Datenbanksicherung erfasst.

Die Sicherung gehört auf ein anderes Gerät, mindestens eine Kopie außer Haus.

**Rücksicherung prüfen**, etwa einmal im Quartal: die Sicherung auf einem Testrechner zurückspielen (SQLite-Datei kopieren, `pg_restore`, `mysql < …`, Archiv entpacken), ElageR dort mit `--readonly` starten (Rechner nur im LAN, Port nach Wahl) und Stichproben ansehen: Lagerwert, ein Projekt mit Revisionen, eine Rechnung mit PDF. `elager db info` zeigt dabei EleLa-Version und Stand der Erweiterung.

Nicht anfassen:

- die Arbeitskopie der Bibliothek auf dem Server. ElageR hält sie selbst als Checkout von `library.git`; Änderungen gehören über `elager-cli` in den Klon am Arbeitsplatz.
- die Hilfstabelle `elager_temp` mit Upgrade-Markern, solange ein ElageR läuft.

Auf den Arbeitsplätzen liegt nichts, was nur dort existiert, solange alle Projektkopien hochgeladen sind. `elager-cli projects status` zeigt, ob noch etwas offen ist.

## Updates

### Server

Der übliche Weg sind die Paketquellen: ElageR kommt mit den normalen Updates (`apt upgrade`, `dnf upgrade`). Das Paket startet den Dienst `elager-server` danach neu, wenn er lief.

Die nginx-Site `/etc/nginx/sites-available/elager.conf` gehört dem Admin. Das Debian-Paket bringt nur die Vorlage `/usr/share/elager/nginx/elager.conf` mit und legt die Site einmal bei der Erstinstallation an; ein Update ändert sie nicht, fragt nicht nach und benennt sie nicht um. Das gilt auch beim Update von älteren Paketen, die die Site noch als Konfigurationsdatei mitbrachten: dpkg lässt sie als nicht mehr verwendete Konfigurationsdatei unverändert liegen; nur `apt purge elager` löscht sie dann mit (vorher sichern). Eine Site, die das Paket bei der Erstinstallation selbst angelegt hat, entfernt `apt purge elager` nur, solange sie unverändert ist (Prüfsumme aus der Installation in `/etc/elager/.nginx-template.sha256`), samt dem Verweis in `sites-enabled`, wenn er genau auf diese Datei zeigt; eine geänderte Site bleibt. Im RPM bleibt sie eine Konfigurationsdatei, die rpm nie ersetzt, wenn sie geändert ist (die neue Fassung landet in `elager.conf.rpmnew`). Neue Blöcke aus der Vorlage übernimmt man von Hand.

**Nur `.deb`, nur selbst gebaut:** `elager-install-deb` ist für Admins gedacht, die das Server-Paket `elager` selbst bauen und signieren. Es installiert nur ein Paket namens `elager` mit gültiger Signatur `<datei>.deb.asc` eines Schlüssels aus `/etc/elager/deb-signing.gpg`. Die Pakete der GitHub-Releases haben keine `.asc`-Datei; es gibt das Werkzeug nicht im RPM, und für `elager-cli` gilt es nicht. Über die mitgelieferten sudo-Regeln darf es die Gruppe `elager-admin` aufrufen:

```sh
sudo elager-install-deb elager_<version>_amd64.deb
```

Beim Start bringt ElageR die eigene Erweiterung in der Datenbank selbst auf den neuen Stand, wenn sie installiert ist. Startet gleichzeitig ein zweites ElageR derselben Datenbank, wartet es, bis das Upgrade fertig ist (höchstens `ELAGER_UPGRADE_WAIT` Sekunden, Standard 120).

**Versionsschutz:** Ist die Erweiterung in der Datenbank neuer, als das Programm kennt, startet ElageR nicht (Rückgabewert 65). Die Meldung nennt beide Schema-Versionen und bittet, ElageR zu aktualisieren. `elager db info` funktioniert weiter. Ein älteres ElageR auf einem anderen Rechner, das schon läuft, merkt ein späteres Upgrade nicht – deshalb nur ein ElageR je Datenbank betreiben.

Die Struktur der EleLa-Tabellen ändert ein Update nicht: Die Erweiterung besteht aus eigenen `elager_*`-Tabellen und Triggern.

### Arbeitsplätze

`elager-cli` aktualisiert man wie installiert: unter Linux mit dem Paket-Repository, unter Windows mit dem neuen Installationsprogramm, unter macOS durch Austauschen des Programms (siehe [Installation]({{< relref "installation.md#arbeitsplätze-elager-cli" >}})). Vorher sollten alle Projekte in KiCad geschlossen und hochgeladen sein.
