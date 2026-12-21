---
title: "Löschen, Sichern, Aktualisieren"
linkTitle: "Löschen, Sichern, Updates"
weight: 90
kurz: "Sicherer Betrieb im Netz, Projekte in den Papierkorb legen und zurückholen, was zur Datensicherung gehört, Server und Arbeitsplätze aktualisieren."
description: "Sicherer Betrieb (LAN, VPN, HTTPS, Anmeldung), Projekte löschen und wiederherstellen (Papierkorb), Datensicherung eines ElagER-Servers, Updates mit Versionsschutz."
---

## Projekte löschen und Papierkorb

ElagER löscht Projekte nie endgültig. „Löschen“ legt ein Projekt in den Papierkorb, „Wiederherstellen“ holt es samt Dateien zurück. Der Papierkorb braucht die ElagER-Erweiterung ab Version 21.

**Löschen:** Knopf „Löschen“ im Kopf der Projektansicht. Der Dialog zeigt die Projekt-ID; zur Bestätigung tippt man den Projektnamen ein (bei einem Projekt ohne Namen die ID). Hat das Projekt Revisionen oder Firmware-Freigaben, kommt eine zweite Bestätigung dazu.

ElagER lehnt das Löschen ab, solange

- der Projektordner gesperrt ist, also jemand das Projekt gerade in KiCad bearbeitet,
- das Projekt Unterprojekte hat, die nicht im Papierkorb liegen.

**Was passiert:**

- In der Datenbank kommt eine Zeile in `elager_projekt_papierkorb` dazu (wer, wann). Die Projektzeile selbst bleibt unverändert, EleLa sieht das Projekt weiter.
- In ElagER verschwindet das Projekt aus Liste, Baum, Suche, Übersicht und den Codes `EL-P…`. Detail, Stückliste, Revisionen, Firmware, Wiki und Git antworten „liegt im Papierkorb“.
- Die Dateien werden verschoben, nicht vernichtet: Projektordner mit `.git`, Firmware-Repository und Dateien an Freigaben kommen nach `.elager-trash/<ID>-<GUID>` in derselben Ablage. Punkt-Ordner gibt ElagER nie heraus, auch nicht über WebDAV oder Git.
- Ein Ordner bleibt liegen, wenn ihn womöglich noch etwas anderes benutzt (ein anderes Projekt, ein Bauteil, eine Variante oder Adresse, deren Handbuch-Pfad dorthin zeigt). Das steht dann als Notiz beim Papierkorb-Eintrag.

**Wiederherstellen:** Knopf „Papierkorb“ über der Projektliste. Er zeigt die gelöschten Projekte mit Zeitpunkt, Benutzer und „Wiederherstellen“. Die Dateien kommen unter denselben Namen zurück; Repository-Adressen und Freigabe-Dateien gelten danach wie vorher. Ein Unterprojekt lässt sich erst nach seinem übergeordneten Projekt zurückholen. Liegt inzwischen ein gleichnamiger Ordner an der alten Stelle, lehnt ElagER ab und verschiebt nichts.

Ordner in `.elager-trash` ohne Papierkorb-Eintrag (etwa nach einem Absturz) zeigt der Papierkorb gesondert an. Zurückschieben muss man sie von Hand.

Die KI löscht mit `delete_project` und holt mit `restore_project` zurück; sie fragt vorher und nennt das Projekt (siehe [KI-Schnittstelle]({{< relref "ki-mcp.md" >}})).

## Sicherer Betrieb

ElagER enthält Lager, Projekte, Adressen und Belege eines Betriebs. Es ist für das eigene Netz gebaut, nicht als öffentlicher Internetdienst.

**Nicht direkt ins Internet stellen.** Keine Portweiterleitung am Router auf ElagER oder auf den Datenbankserver. Erreichbar sein soll ElagER nur

- auf dem eigenen Rechner (Standard: `127.0.0.1:8484`),
- im geschützten LAN, oder
- von unterwegs über ein **VPN** (etwa WireGuard oder OpenVPN) ins LAN, nie über eine offene Adresse.

Dasselbe gilt für die Datenbank selbst (PostgreSQL, MySQL/MariaDB, die SQLite-Datei auf einer Freigabe): nur im LAN, nie aus dem Internet.

**Im LAN: HTTPS und Anmeldung.** Sobald andere Rechner ElagER erreichen (`[Server] Bind` auf eine Netzadresse wie `0.0.0.0` oder hinter einem Reverse-Proxy), gehören dazu:

- **HTTPS** über einen Reverse-Proxy (siehe [nginx]({{< relref "installation.md#nginx" >}})) oder direkt mit `--tls-cert`/`--tls-key`. Ohne HTTPS gehen Kennwörter, Token und Daten unverschlüsselt durchs Netz.
- **Anmeldung eingeschaltet:** mindestens einen Benutzer anlegen (`elager user add <name> --role admin`, siehe [Benutzer und Token]({{< relref "installation.md#benutzer-und-token" >}})). Ohne Benutzer und ohne Token kann jeder im Netz lesen und buchen. ElagER meldet das beim Start im Log und zeigt in der Oberfläche einen Warnhinweis.
- ElagER hinter einem Proxy nur an `127.0.0.1` binden, damit niemand am Proxy vorbei zugreift, **und `[Server] Proxy=1` setzen** (bzw. `--behind-proxy`). Ohne diese Einstellung hält ElagER alle Anfragen über den Proxy für lokale Anfragen vom Server selbst: jeder im LAN hätte dann ohne Anmeldung vollen Zugriff, und es erscheint keine Warnung. Das mitgelieferte `elager-server.ini` setzt `Proxy=1` bereits.

**MCP-Token wie ein Kennwort behandeln.** Der Token aus `[Server] Token` öffnet die ganze KI-Schnittstelle:

- lang und zufällig wählen (etwa `openssl rand -hex 32`), nicht in Git, Tickets oder Chats ablegen,
- in einer `.mcp.json` im Projekt nur als `${ELAGER_TOKEN}` eintragen, den Wert in der Umgebung des Arbeitsplatzes,
- die `elager.ini` nur für den Dienst lesbar halten,
- bei Verdacht oder wenn jemand ausscheidet: neuen Token setzen, Dienst neu starten, Clients umstellen.

**Regelmäßig sichern und die Rücksicherung üben.** Siehe [Datensicherung](#datensicherung). Eine Sicherung, die nie zurückgespielt wurde, ist ungeprüft.

## Datensicherung

Gesichert werden muss (die Datenbank sichert `elager db backup`, siehe [unten](#sicherung-mit-elager-db-backup)):

| Was | Wo (Server-Paket) | Inhalt |
|---|---|---|
| Datenbank | je nach Dialekt: SQLite-Datei, PostgreSQL- oder MySQL-Datenbank | Lager, Projekte, Bestellungen, Datenblätter und Bilder (als BLOB), ElagER-Tabellen mit Benutzern, Wissen, Freigaben, Betriebsdaten, Rechnungen, Bestellbelegen und Versandprotokollen |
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

Auf einem Einzelplatz ohne Server-Paket gehören statt `/var/lib/elager` die Ordner dazu, die in der `elager.ini` unter `[Dateien]` stehen (`ProjektRoot`, `Library`, `Rechnungen`, `Handbuch`, `DocRoot`, siehe [elager.ini – Referenz]({{< relref "elager-ini.md#abschnitt-dateien" >}})), dazu `elager.ini` und `EleLa.ini`. Datenblätter und Bilder, die ElagER in der Datenbank speichert, sind mit der Datenbanksicherung erfasst.

`/var/backups/elager/ini` enthält die letzten Fassungen der `elager.ini`, die der Dienst beim Speichern der Einstellungen ablegt (nur für den Dienstbenutzer lesbar, sie enthalten Zugangsdaten); `/etc/elager` im Archiv genügt für die Rücksicherung. Ältere ElagER-Versionen legten diese Kopien unter `/var/lib/elager/.local/state/elager/backup` ab; sie werden nicht verschoben – nach dem Prüfen löschen: `sudo rm -r /var/lib/elager/.local/state/elager/backup`.

Die Sicherung gehört auf ein anderes Gerät, mindestens eine Kopie außer Haus.

**Rücksicherung prüfen**, etwa einmal im Quartal: die Sicherung auf einem Testrechner zurückspielen (SQLite-Datei kopieren, `pg_restore`, `mysql < …`, Archiv entpacken), ElagER dort mit `--readonly` starten (Rechner nur im LAN, Port nach Wahl) und Stichproben ansehen: Lagerwert, ein Projekt mit Revisionen, eine Rechnung mit PDF. `elager db info` zeigt dabei EleLa-Version und Stand der Erweiterung.

Nicht anfassen:

- die Arbeitskopie der Bibliothek auf dem Server. ElagER hält sie selbst als Checkout von `library.git`; Änderungen gehören über `elager-cli` in den Klon am Arbeitsplatz.
- die Hilfstabelle `elager_temp` mit Upgrade-Markern, solange ein ElagER läuft.

Auf den Arbeitsplätzen liegt nichts, was nur dort existiert, solange alle Projektkopien hochgeladen sind. `elager-cli projects status` zeigt, ob noch etwas offen ist.

### Sicherung mit `elager db backup`

`elager db backup <ordner>` schreibt die ganze Datenbank in einen Ordner: je Tabelle eine CSV-Datei, dazu das Schema und ein Manifest. Der Befehl liest nur, aus einem einzigen Schnappschuss der Datenbank, und läuft auch, während ElagER und EleLa arbeiten – der Dienst muss dafür nicht angehalten werden. Gleichbedeutend ist `elager --backup <ordner>`. Ohne Ordner gilt `[Backup] Ordner` aus der `elager.ini` (Einstellungen → ElagER, Abschnitt Sicherung). Der Ordner muss leer sein; `--replace` löscht vorher eine frühere Sicherung darin (nur deren Dateien; liegt dort etwas anderes, bricht der Befehl ab). Geht etwas schief, endet der Befehl mit einem Rückgabewert ungleich 0 und einer Meldung, was fehlt.

| Datenbank | Wer schreibt | Wo liegt der Ordner |
|---|---|---|
| PostgreSQL | die Funktion `elager_backup` in der Datenbank (`SELECT elager_backup('<ordner>')`) | auf dem **Datenbankserver** |
| MySQL/MariaDB | die Prozedur `elager_backup` (`CALL elager_backup('<ordner>')`) | auf dem **Datenbankserver** |
| SQLite | `elager db backup` selbst | auf dem Rechner, auf dem der Befehl läuft |

Funktion und Prozedur gehören zur ElagER-Erweiterung (ab v42): `elager db install` und das Upgrade beim Start legen sie an, `elager db uninstall` entfernt sie. Sie schreiben mit den Rechten des Aufrufers, verschaffen also niemandem zusätzliche Rechte. Aufrufen sollte sie ein **eigener Sicherungsbenutzer** (`<sicherung>`, in `elager db backup` mit `--db` angegeben), nicht der Datenbankbenutzer von ElagER: das Recht, Serverdateien zu schreiben, erlaubt beliebige Dateien mit den Rechten des Datenbankdienstes, und das soll nicht das Konto haben, mit dem ElagER ständig arbeitet. Die genauen Befehle stehen auf der Seite [Sicherung mit Bareos / Onesimus]({{< relref "backup-bareos.md#vorbereitung-auf-dem-datenbankserver" >}}). Nötig sind:

- **PostgreSQL:** `<sicherung>` bekommt `pg_write_server_files`, `SELECT` auf alle Tabellen und Sequenzen und `EXECUTE` auf `elager_backup(text)`; `PUBLIC` hat weiterhin kein Ausführungsrecht. Aufgerufen wird die Funktion in einer Transaktion `REPEATABLE READ` (so macht es `elager db backup`). Der Ordner muss existieren und dem Dienstbenutzer `postgres` gehören: `sudo install -d -o postgres -g postgres -m 0750 <ordner>`. Bricht ein Lauf ab, steht im Ordner ein `MANIFEST` mit `complete=0`, nie eines mit `complete=1` von einem früheren Lauf.
- **MySQL/MariaDB:** `<sicherung>` bekommt `FILE`, auf die Datenbank `SELECT`, `SHOW VIEW`, `TRIGGER`, `CREATE TEMPORARY TABLES` und `EXECUTE` sowie das Recht, Definitionen von Prozeduren zu lesen (MariaDB `SELECT` auf `mysql.proc`, MySQL 8 `SHOW_ROUTINE`). `secure_file_priv` muss genau auf den Sicherungsordner zeigen (`SELECT @@secure_file_priv;` – ein Ordner: nur dort; leer hieße überall, das nicht so lassen; `NULL`: gar nicht). Der Ordner muss existieren und dem Dienstbenutzer `mysql` gehören. MySQL/MariaDB überschreibt keine Dateien: vor jeder Sicherung muss der Ordner leer sein. Die Prozedur bricht ab, statt eine unvollständige Sicherung zu schreiben, wenn eine Zeile länger als `max_allowed_packet` würde (die Meldung nennt Tabelle und Schlüssel; dann den Wert in der Serverkonfiguration erhöhen) oder wenn der Aufrufer nicht alle Trigger und Prozeduren lesen darf.
- **SQLite:** Schreibrecht im Ordner; `elager db backup` legt ihn an (nur für den eigenen Benutzer lesbar).

Inhalt des Ordners, für alle drei Datenbanken gleich:

| Datei | Inhalt |
|---|---|
| `<tabelle>.csv` | je Tabelle (alle EleLa-Tabellen und alle `elager_*`-Tabellen außer `elager_temp`): UTF-8, erste Zeile die Spaltennamen, jeder Wert in Anführungszeichen, ein leeres Feld ohne Anführungszeichen ist `NULL` (anders als der leere Text `""`), Binärdaten (Bilder, Datenblätter) als `"\x<hex>"`, sortiert nach Primärschlüssel |
| `schema.txt` | Tabellen, Schlüssel, Indizes, Fremdschlüssel, Trigger, Funktionen und der Stand der Sequenzen bzw. `AUTO_INCREMENT`, eine Anweisung je Zeile |
| `MANIFEST` | Formatversion, Datenbankart, Version der ElagER-Erweiterung, EleLa-Version, Zeitpunkt, je Tabelle die Zeilenzahl; als **letzte** Datei geschrieben und mit `complete=1` abgeschlossen. Fehlt sie oder diese Zeile, ist die Sicherung unvollständig |
| `SHA256SUMS` | Prüfsummen aller Dateien (`sha256sum -c SHA256SUMS`). Schreibt `elager db backup`, wenn der Ordner auf seinem Rechner lesbar ist – bei PostgreSQL und MySQL/MariaDB also, wenn der Befehl auf dem Datenbankserver läuft. Sonst steht in der Ausgabe, wie man sie dort nachholt |
| `datenbank.sq3` | nur SQLite: eine vollständige Kopie der Datenbankdatei, die man auch einfach zurückkopieren kann |

Grenzen: Die Sicherung gibt einen Stand der Datenbank wieder; PostgreSQL liest dazu in einer Transaktion `REPEATABLE READ` (von Hand also `BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY; SELECT elager_backup('<ordner>'); COMMIT;`; ohne Transaktion sperrt sie die Tabellen kurz gegen Schreiben, was ein reiner Sicherungsbenutzer nicht darf), MySQL/MariaDB mit `START TRANSACTION WITH CONSISTENT SNAPSHOT` – das gilt nur für InnoDB-Tabellen. Rechte (`GRANT`) werden nicht gesichert. Zurückgespielt wird nur in dieselbe Datenbankart (PostgreSQL nach PostgreSQL usw.).

**Mit Ablage und Konfiguration in ein Archiv** (Beispiel für einen Server, auf dem auch die Datenbank läuft):

```sh
sudo elager --config /etc/elager/elager.ini db backup --replace /var/backups/elager/db
sudo tar -C / -czf /sicherung/elager-$(date +%F).tar.gz var/backups/elager/db var/lib/elager etc/elager
```

Das Archiv enthält dann alles aus der Tabelle oben: Datenbank, Ablage (Projekte, Bibliothek, Rechnungen, Uploads) und Konfiguration. `elager db backup` selbst braucht keinen angehaltenen Dienst. Zwischen dem Schnappschuss der Datenbank und dem Archiv der Ablage vergehen aber einige Sekunden; wer beides genau zum selben Zeitpunkt haben will (siehe „Datenbank und Ablage gehören zusammen“ oben), hält den Dienst wie dort beschrieben für beide Befehle kurz an. Wer mit Bareos oder Onesimus sichert, findet FileSet, Job, Zeitplan und Rücksicherung auf der Seite [Sicherung mit Bareos / Onesimus]({{< relref "backup-bareos.md" >}}).

**Zurückspielen** geht nur in eine **leere** Datenbank derselben Art: eine neu angelegte PostgreSQL- oder MySQL/MariaDB-Datenbank bzw. eine neue SQLite-Datei. Für diese Datenbank darf kein ElagER laufen.

```sh
# PostgreSQL: leere Datenbank anlegen
sudo -u postgres createdb -O <benutzer> <db>
# MySQL/MariaDB
mysql -h <server> -u root -p -e "CREATE DATABASE <db> CHARACTER SET utf8mb4"

elager --db 'postgres://<benutzer>@<server>/<db>' db restore /pfad/zur/sicherung
```

`db restore` liest die Dateien auf dem Rechner, auf dem es läuft (die Daten gehen über die normale Datenbankverbindung, kein Dateizugriff auf dem Server nötig), Datei für Datei und Zeile für Zeile, also auch bei großen Sicherungen mit wenig Speicher. Ordner und Dateien müssen dem aufrufenden Benutzer oder root gehören, dürfen für niemanden sonst beschreibbar und keine symbolischen Links sein (sonst bricht es ab; nach einer Rücksicherung mit Bareos also erst `chown -R` und `chmod -R go-w`). Es prüft zuerst die Prüfsummen, legt dann Tabellen an, lädt die Daten, vergleicht die Zeilenzahl jeder Tabelle mit dem Manifest und legt danach Schlüssel, Indizes und Trigger an (so lösen die Trigger beim Laden nichts aus). Existiert eine Tabelle der Sicherung schon, bricht es ab, bevor es etwas ändert. PostgreSQL und SQLite spielen alles in einer Transaktion zurück, auch der Vergleich der Zeilenzahlen liegt davor: stimmt etwas nicht, bleibt die Datenbank leer. Bei MySQL/MariaDB werden angelegte Tabellen sofort übernommen; nach einem Fehler (auch einer falschen Zeilenzahl) bleibt ein Teil stehen – dann die Datenbank löschen, neu anlegen und den Befehl wiederholen.

**Rücksicherung testen:** auf einem Testrechner eine leere Datenbank anlegen, `elager db restore` ausführen, ElagER mit `--readonly` starten und Stichproben ansehen (Lagerwert, ein Projekt mit Revisionen, eine Rechnung mit PDF); `elager db info` zeigt EleLa-Version und Stand der Erweiterung. Bei SQLite kann man statt `db restore` auch `datenbank.sq3` als Datenbankdatei verwenden.

## Updates

### Server

Der übliche Weg sind die Paketquellen: ElagER kommt mit den normalen Updates (`apt upgrade`, `dnf upgrade`). Das Paket startet den Dienst `elager-server` danach neu, wenn er lief.

Die nginx-Site `/etc/nginx/sites-available/elager.conf` gehört dem Admin. Das Debian-Paket bringt nur die Vorlage `/usr/share/elager/nginx/elager.conf` mit und legt die Site einmal bei der Erstinstallation an; ein Update ändert sie nicht, fragt nicht nach und benennt sie nicht um. Das gilt auch beim Update von älteren Paketen, die die Site noch als Konfigurationsdatei mitbrachten: dpkg lässt sie als nicht mehr verwendete Konfigurationsdatei unverändert liegen; nur `apt purge elager` löscht sie dann mit (vorher sichern). Eine Site, die das Paket bei der Erstinstallation selbst angelegt hat, entfernt `apt purge elager` nur, solange sie unverändert ist (Prüfsumme aus der Installation in `/etc/elager/.nginx-template.sha256`), samt dem Verweis in `sites-enabled`, wenn er genau auf diese Datei zeigt; eine geänderte Site bleibt. Im RPM bleibt sie eine Konfigurationsdatei, die rpm nie ersetzt, wenn sie geändert ist (die neue Fassung landet in `elager.conf.rpmnew`). Neue Blöcke aus der Vorlage übernimmt man von Hand.

**Nur `.deb`, nur selbst gebaut:** `elager-install-deb` ist für Admins gedacht, die das Server-Paket `elager` selbst bauen und signieren. Es installiert nur ein Paket namens `elager` mit gültiger Signatur `<datei>.deb.asc` eines Schlüssels aus `/etc/elager/deb-signing.gpg`. Die Pakete der GitHub-Releases haben keine `.asc`-Datei; es gibt das Werkzeug nicht im RPM, und für `elager-cli` gilt es nicht. Über die mitgelieferten sudo-Regeln darf es die Gruppe `elager-admin` aufrufen:

```sh
sudo elager-install-deb elager_<version>_amd64.deb
```

Beim Start bringt ElagER die eigene Erweiterung in der Datenbank selbst auf den neuen Stand, wenn sie installiert ist. Startet gleichzeitig ein zweites ElagER derselben Datenbank, wartet es, bis das Upgrade fertig ist (höchstens `ELAGER_UPGRADE_WAIT` Sekunden, Standard 120).

**Versionsschutz:** Ist die Erweiterung in der Datenbank neuer, als das Programm kennt, startet ElagER nicht (Rückgabewert 65). Die Meldung nennt beide Schema-Versionen und bittet, ElagER zu aktualisieren. `elager db info` funktioniert weiter. Ein älteres ElagER auf einem anderen Rechner, das schon läuft, merkt ein späteres Upgrade nicht – deshalb nur ein ElagER je Datenbank betreiben.

Die Struktur der EleLa-Tabellen ändert ein Update nicht: Die Erweiterung besteht aus eigenen `elager_*`-Tabellen und Triggern.

### Arbeitsplätze

`elager-cli` aktualisiert man wie installiert: unter Linux mit dem Paket-Repository, unter Windows mit dem neuen Installationsprogramm, unter macOS durch Austauschen des Programms (siehe [Installation]({{< relref "installation.md#arbeitsplätze-elager-cli" >}})). Vorher sollten alle Projekte in KiCad geschlossen und hochgeladen sein.
