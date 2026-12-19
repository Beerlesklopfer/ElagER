---
title: "Sicherung mit Bareos / Onesimus"
linkTitle: "Sicherung mit Bareos"
weight: 95
kurz: "Datenbank, Ablage und Konfiguration mit Bareos oder Onesimus sichern: FileSet, Job, Zeitplan, Pools, Rücksicherung und Test."
description: "ElagER mit Bareos oder Onesimus sichern: elager db backup vor dem Job, FileSet für CSV-Ordner, Ablage und Konfiguration, Zeitplan mit Voll- und inkrementellen Sicherungen, Aufbewahrung, Rücksicherung mit elager db restore."
---

Diese Seite baut auf dem Abschnitt [Datensicherung]({{< relref "betrieb.md#datensicherung" >}}) auf: Dort steht, was `elager db backup` schreibt, welche Rechte die Datenbank braucht und wie `elager db restore` arbeitet. Hier geht es darum, das mit [Bareos](https://www.bareos.com/) regelmäßig zu sichern. Onesimus ist eine Oberfläche für den Bareos-Director; die Ressourcen unten sind dieselben, ob man sie in die Konfigurationsdateien des Directors schreibt oder in Onesimus anlegt.

Das Prinzip: Bareos ruft vor jedem Lauf auf dem gesicherten Rechner `elager db backup` auf. Das schreibt einen in sich stimmigen Stand der Datenbank als CSV-Dateien in einen Ordner. Danach sichert Bareos diesen Ordner zusammen mit der Ablage und der Konfiguration wie gewöhnliche Dateien. Eine laufende Datenbank direkt aus ihren Dateien zu sichern, ergibt dagegen keinen brauchbaren Stand.

Die Beispiele gehen von einem Rechner aus, auf dem ElagER, die Datenbank und der Bareos-Client (`bareos-fd`) laufen. Wo die Datenbank auf einem anderen Rechner liegt, steht [weiter unten](#datenbank-auf-einem-anderen-rechner).

## Eigene Werte

Die Beispiele enthalten Platzhalter in spitzen Klammern, etwa &lt;prefix&gt;, &lt;db&gt; oder &lt;ordner&gt;; die Tabelle darunter erklärt sie. Mit eingeschaltetem JavaScript erscheinen hier Eingabefelder; die Werte daraus stehen dann in allen Beispielen der Seite, und „Kopieren“ übernimmt sie. Die Auswahl der Datenbankart blendet die Blöcke für die anderen Arten aus. Die Werte verlassen den Browser nicht; nur wer „merken“ ankreuzt, legt sie im Speicher dieses Browsers ab.

{{< backup-parameter >}}

| Platzhalter | Bedeutung | Vorschlag |
|---|---|---|
| `<prefix>` | Vorsatz für die Namen der Bareos-Ressourcen; der Client heißt `<prefix>-fd` | `elager` |
| `<db>`, `<benutzer>`, `<server>` | Datenbank, Datenbankbenutzer von ElagER, Datenbankserver | `elela`, `elager`, `localhost` |
| `<sicherung>` | eigener Datenbankbenutzer nur für die Sicherung (PostgreSQL, MySQL/MariaDB) | `elager_sicherung` |
| `<passwort>` | Passwort von `<sicherung>`; dafür gibt es bewusst kein Eingabefeld, es wird nur im Terminal eingesetzt | – |
| `<ordner>` | Ordner für die CSV-Dateien, auf dem Datenbankserver | `/var/backups/elager/db` |
| `<daten>` | Datenordner von ElagER (Projekte, Bibliothek, Rechnungen, Uploads, Datenblätter) | `/var/lib/elager` |
| `<konfig>` | Konfigurationsordner | `/etc/elager` |
| `<storage>` | Storage-Ressource des Directors | `File` |
| `<aufbewahrung-full>`, `<aufbewahrung-incr>`, `<aufbewahrung-archiv>` | Aufbewahrung der Volumes je Pool | `60 days`, `14 days`, `10 years` |
| `<tag-full>`, `<zeit-full>` | Wochentag und Uhrzeit der Vollsicherung | `sun`, `23:05` |
| `<tage-incr>`, `<zeit-incr>` | Tage und Uhrzeit der inkrementellen Sicherungen | `mon-sat`, `23:05` |
| `<ziel>` | Ordner, in den Bareos zurücksichert (nicht unter `/tmp` und nicht in einem gesicherten Ordner) | `/var/backups/elager/rueck` |

## Vorbereitung auf dem Datenbankserver

Die ElagER-Erweiterung muss mindestens Version 42 haben (`elager db info`); das Upgrade macht ElagER beim Start selbst. Dann einmal einen eigenen Datenbankbenutzer `<sicherung>` für die Sicherung anlegen und den Ordner anlegen. Ein eigener Benutzer, weil das Recht zum Schreiben von Serverdateien (`pg_write_server_files` bzw. `FILE`) beliebige Dateien mit den Rechten des Datenbankdienstes schreiben lässt – das soll nicht das Konto haben, mit dem ElagER ständig arbeitet und dessen Zugangsdaten in der `elager.ini` stehen. `<sicherung>` darf nur lesen und Dateien schreiben.

{{< nur-db "pg" >}}
```sh
sudo -u postgres psql -d <db> <<'SQL'
CREATE ROLE <sicherung> LOGIN PASSWORD '<passwort>';
-- Dateien auf dem Server schreiben (gilt für den ganzen Cluster)
GRANT pg_write_server_files TO <sicherung>;
-- alles lesen, auch Tabellen, die ElagER später anlegt
GRANT CONNECT ON DATABASE <db> TO <sicherung>;
GRANT USAGE ON SCHEMA public TO <sicherung>;
GRANT SELECT ON ALL TABLES IN SCHEMA public TO <sicherung>;
GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO <sicherung>;
ALTER DEFAULT PRIVILEGES FOR ROLE <benutzer> IN SCHEMA public GRANT SELECT ON TABLES TO <sicherung>;
ALTER DEFAULT PRIVILEGES FOR ROLE <benutzer> IN SCHEMA public GRANT SELECT ON SEQUENCES TO <sicherung>;
-- die Sicherungsfunktion aufrufen; PUBLIC bleibt ausgeschlossen
GRANT EXECUTE ON FUNCTION elager_backup(text) TO <sicherung>;
SQL
# Ordner gehört dem Dienstbenutzer postgres
sudo install -d -o postgres -g postgres -m 0750 <ordner>
```

`<sicherung>` hat nur Leserechte; die Funktion muss deshalb in einer Transaktion `REPEATABLE READ` laufen (so ruft `elager db backup` sie auf). Ohne diese Transaktion würde sie die Tabellen sperren, und dafür fehlt ihr das Recht.
{{< /nur-db >}}

{{< nur-db "my" >}}
```sh
# der Rechnerteil des Kontos ist der Rechner, von dem die Sicherung sich
# verbindet – hier derselbe Rechner
sudo mysql <<'SQL'
CREATE USER '<sicherung>'@'localhost' IDENTIFIED BY '<passwort>';
GRANT FILE ON *.* TO '<sicherung>'@'localhost';
-- lesen, Trigger sehen (TRIGGER), Hilfstabellen der Prozedur, Prozedur aufrufen
GRANT SELECT, SHOW VIEW, TRIGGER, CREATE TEMPORARY TABLES, EXECUTE ON `<db>`.* TO '<sicherung>'@'localhost';
-- Definitionen der Prozeduren und Funktionen lesen: MariaDB
GRANT SELECT ON mysql.proc TO '<sicherung>'@'localhost';
-- MySQL 8 statt der Zeile davor: GRANT SHOW_ROUTINE ON *.* TO '<sicherung>'@'localhost';
SQL
# Ordner gehört dem Dienstbenutzer mysql
sudo install -d -o mysql -g mysql -m 0750 <ordner>
sudo mysql -e "SELECT @@secure_file_priv;"
```

`secure_file_priv` muss auf genau diesen Ordner zeigen: ein Pfad heißt nur darunter, leer hieße überall (dann könnte `<sicherung>` überall schreiben, wo der Dienst es darf – nicht so lassen), `NULL` heißt gar nicht. Ändern lässt es sich nur in der Konfiguration des Servers (bei Debian zum Beispiel `/etc/mysql/mariadb.conf.d/50-server.cnf`, Abschnitt `[mysqld]`, Zeile `secure_file_priv = <ordner>`) und mit einem Neustart des Datenbankdienstes. Ordner unter `/home` gehen oft nicht, weil der Dienst sie nicht sehen darf.

Fehlt `<sicherung>` ein Recht zum Lesen der Trigger oder Prozeduren, bricht die Sicherung mit einer Meldung ab, statt sie stillschweigend auszulassen.
{{< /nur-db >}}

{{< nur-db "sqlite" >}}
Bei SQLite sind keine Rechte nötig: `elager db backup` liest die Datenbankdatei selbst und legt `<ordner>` an.
{{< /nur-db >}}

Ein erster Lauf von Hand zeigt, ob alles passt:

{{< nur-db "pg" >}}
```sh
sudo elager --config <konfig>/elager.ini --db 'postgres://<sicherung>:<passwort>@<server>/<db>' db backup --replace <ordner>
```
{{< /nur-db >}}

{{< nur-db "my" >}}
```sh
sudo elager --config <konfig>/elager.ini --db 'mysql://<sicherung>:<passwort>@<server>/<db>' db backup --replace <ordner>
```
{{< /nur-db >}}

{{< nur-db "sqlite" >}}
```sh
sudo elager --config <konfig>/elager.ini db backup --replace <ordner>
```
{{< /nur-db >}}

Die Ausgabe nennt die Tabellen und Zeilenzahlen; ein Rückgabewert ungleich 0 heißt, dass die Sicherung nicht vollständig ist, und die Meldung sagt, woran es lag (fehlendes Recht, Ordner nicht beschreibbar, Erweiterung zu alt, eine Zeile länger als `max_allowed_packet`). `<passwort>` ist das Passwort von `<sicherung>`; es steht nur in diesem Befehl und im Skript unten, nicht in der `elager.ini`.

## Skripte vor und nach dem Job

Bareos führt die Befehle aus `Client Run Before Job` und `Client Run After Job` ohne Shell aus. Mit zwei kleinen Skripten bleibt die Job-Ressource frei von Anführungszeichen und Umleitungen.

`/usr/local/sbin/elager-bareos-vorher` (mit dem eigenen Sicherungsbenutzer; bei SQLite ohne `--db`):

{{< nur-db "pg" >}}
```sh
#!/bin/sh
# Bareos: Datenbank vor der Sicherung nach <ordner> schreiben.
# Ein Fehler hier bricht den Job ab, es wird also kein halber Stand gesichert.
set -eu
exec elager --config <konfig>/elager.ini --db 'postgres://<sicherung>:<passwort>@<server>/<db>' db backup --replace <ordner>
```
{{< /nur-db >}}

{{< nur-db "my" >}}
```sh
#!/bin/sh
# Bareos: Datenbank vor der Sicherung nach <ordner> schreiben.
# Ein Fehler hier bricht den Job ab, es wird also kein halber Stand gesichert.
set -eu
exec elager --config <konfig>/elager.ini --db 'mysql://<sicherung>:<passwort>@<server>/<db>' db backup --replace <ordner>
```
{{< /nur-db >}}

{{< nur-db "sqlite" >}}
```sh
#!/bin/sh
# Bareos: Datenbank vor der Sicherung nach <ordner> schreiben.
# Ein Fehler hier bricht den Job ab, es wird also kein halber Stand gesichert.
set -eu
exec elager --config <konfig>/elager.ini db backup --replace <ordner>
```
{{< /nur-db >}}

`/usr/local/sbin/elager-bareos-nachher`:

```sh
#!/bin/sh
# Bareos: nach einer erfolgreichen Sicherung.
# LOESCHEN=0 (Vorgabe): die letzte Sicherung bleibt in <ordner> liegen.
# LOESCHEN=1: auch die letzte Sicherung löschen, wenn Platz knapp ist.
set -eu
LOESCHEN=0
if [ "$LOESCHEN" = 1 ]; then
  find <ordner> -mindepth 1 -maxdepth 1 -type f -delete
fi
```

**Vorgabe: die letzte Sicherung bleibt auf dem Rechner.** In `<ordner>` liegt immer genau der Stand des letzten Laufs. Ältere Stände gibt es dort nicht, denn `--replace` ersetzt sie beim nächsten Lauf; sie stehen nur noch in Bareos. So lässt sich der letzte Stand ohne Bareos sofort zurückspielen. Wer den Platz auf dem Server sparen will, setzt im Skript `LOESCHEN=1`; dann löscht es nach jedem erfolgreichen Job die Dateien, und zurückgespielt wird immer aus Bareos.

```sh
# nur root: das Skript davor enthält das Passwort von <sicherung>
sudo chown root:root /usr/local/sbin/elager-bareos-vorher /usr/local/sbin/elager-bareos-nachher
sudo chmod 0700 /usr/local/sbin/elager-bareos-vorher /usr/local/sbin/elager-bareos-nachher
```

`bareos-fd` läuft üblicherweise als root und darf damit die Konfiguration lesen und im Ordner löschen. `--replace` löscht nur die Dateien, die im `MANIFEST` der früheren Sicherung stehen (dazu `MANIFEST`, `schema.txt`, `SHA256SUMS`); liegt etwas anderes im Ordner, etwa Reste eines abgebrochenen Laufs ohne `MANIFEST`, bricht es ab, ohne etwas zu löschen. Solche Reste dann von Hand entfernen.

## Ressourcen im Director

Die folgenden Ressourcen kommen in die Konfiguration des Directors (bei Bareos üblicherweise je Ressource eine Datei unter `/etc/bareos/bareos-dir.d/`, also `fileset/`, `job/`, `schedule/`, `pool/`) oder werden in Onesimus angelegt. Der Client `<prefix>-fd` muss im Director schon bekannt sein. `Messages = Standard` und `Storage = <storage>` beziehen sich auf Ressourcen, die eine übliche Bareos-Installation mitbringt; die eigenen Namen stehen in `show storages` und `show messages` in bconsole.

### FileSet

```text
FileSet {
  Name = "<prefix>-fileset"
  Include {
    Options {
      Signature = XXH128
      Compression = GZIP
    }
    File = <ordner>
    File = <daten>
    File = <konfig>
  }
}
```

Ältere Bareos-Versionen kennen `XXH128` noch nicht, dort `Signature = MD5` eintragen. `<daten>` enthält Projekte (mit ihren Git-Repositories), die Bibliothek, Rechnungen, Uploads und Datenblätter; was davon bei Ihnen woanders liegt (`--doc-root`, `--project-root`, `--library`, `--invoice-dir`), kommt als weitere `File`-Zeile dazu.

{{< nur-db "sqlite" >}}
Liegt die SQLite-Datei unter `<daten>`, sichert Bareos sie zwar mit, aber während ElagER läuft, ist diese Kopie nicht verlässlich. Zurückgespielt wird deshalb immer aus `<ordner>` (CSV-Dateien oder `datenbank.sq3`). Wer Platz sparen will, nimmt die Datei mit einem `Exclude { File = … }` aus.
{{< /nur-db >}}

### Job

```text
Job {
  Name = "<prefix>-backup"
  Type = Backup
  Level = Incremental
  Client = "<prefix>-fd"
  FileSet = "<prefix>-fileset"
  Schedule = "<prefix>-zeitplan"
  Storage = <storage>
  Messages = Standard
  Pool = "<prefix>-incr"
  Full Backup Pool = "<prefix>-full"
  Incremental Backup Pool = "<prefix>-incr"
  Accurate = yes
  Write Bootstrap = "/var/lib/bareos/%c.bsr"
  Client Run Before Job = "/usr/local/sbin/elager-bareos-vorher"
  Client Run After Job = "/usr/local/sbin/elager-bareos-nachher"
}
```

- `Client Run Before Job` läuft auf dem Client; endet das Skript mit einem Fehler, bricht Bareos den Job ab. `Client Run After Job` läuft nur nach einem erfolgreichen Job. Bareos schreibt die Namen auch zusammen (`ClientRunBeforeJob`); beides ist gleichbedeutend.
- `Accurate = yes` sorgt dafür, dass eine Rücksicherung des neuesten Stands genau die Dateien des letzten Laufs liefert und keine längst ersetzten CSV-Dateien aus älteren Läufen dazumischt.
- Die CSV-Dateien entstehen bei jedem Lauf neu, deshalb sichert auch jede inkrementelle Sicherung den Ordner `<ordner>` vollständig. Bei `<daten>` und `<konfig>` kommen nur die Änderungen dazu.

### Zeitplan

Wöchentlich eine Vollsicherung, an den anderen Tagen eine inkrementelle; die erste Vollsicherung im Monat geht zusätzlich in den Archiv-Pool:

```text
Schedule {
  Name = "<prefix>-zeitplan"
  Run = Level=Full Pool=<prefix>-archiv 1st <tag-full> at <zeit-full>
  Run = Level=Full 2nd-5th <tag-full> at <zeit-full>
  Run = Level=Incremental <tage-incr> at <zeit-incr>
}
```

`<tage-incr>` darf den Tag der Vollsicherung nicht enthalten, sonst laufen an dem Tag zwei Jobs. Wer kein Archiv will, schreibt die ersten beiden `Run`-Zeilen zu einer zusammen: `Run = Level=Full <tag-full> at <zeit-full>`.

### Pools und Aufbewahrung

```text
Pool {
  Name = "<prefix>-full"
  Pool Type = Backup
  Recycle = yes
  Auto Prune = yes
  Volume Retention = <aufbewahrung-full>
  Maximum Volume Bytes = 50G
  Label Format = "<prefix>-full-"
}

Pool {
  Name = "<prefix>-incr"
  Pool Type = Backup
  Recycle = yes
  Auto Prune = yes
  Volume Retention = <aufbewahrung-incr>
  Maximum Volume Bytes = 10G
  Label Format = "<prefix>-incr-"
}

Pool {
  Name = "<prefix>-archiv"
  Pool Type = Backup
  Recycle = yes
  Auto Prune = yes
  Volume Retention = <aufbewahrung-archiv>
  Job Retention = <aufbewahrung-archiv>
  File Retention = <aufbewahrung-archiv>
  Maximum Volume Bytes = 50G
  Label Format = "<prefix>-archiv-"
}
```

- Eine inkrementelle Sicherung ist nur zusammen mit der Vollsicherung davor brauchbar. `<aufbewahrung-full>` muss deshalb mindestens um eine Woche länger sein als `<aufbewahrung-incr>`.
- `Volume Retention` bestimmt, wann Bareos ein Volume wieder überschreiben darf. Die Einträge im Katalog (welche Datei in welchem Job steckt) räumt Bareos nach `Job Retention` und `File Retention` des Clients ab (Vorgabe meist 180 bzw. 60 Tage); im Archiv-Pool stehen sie deshalb auf derselben Dauer wie die Volumes. Sonst liegen die Daten zwar noch auf dem Volume, für eine Rücksicherung muss man sie aber erst mit `bscan` wieder in den Katalog holen.
- `Label Format` setzt voraus, dass das Storage-Gerät Volumes selbst beschriften darf (`Label Media = yes`, bei Datei-Storage üblich). Die Größen sind Beispiele.

**Aufbewahrungspflichten (Hinweis, keine Rechtsberatung):** Rechnungen, Buchungsbelege und Buchungen müssen in Deutschland in der Regel zehn Jahre aufbewahrt werden (§ 147 AO, GoBD); bei anderen Unterlagen sind es sechs oder acht Jahre. ElagER löscht ausgestellte Rechnungen nicht; sie bleiben in der Datenbank und als PDF/XML unter `<daten>`. Das Archiv sichert diese Stände zusätzlich gegen Verlust und versehentliches Ändern ab. Ob das für den eigenen Betrieb reicht und wie lange welche Daten aufzubewahren sind, klären Sie mit Ihrer Steuerberatung.

Nach dem Anlegen der Ressourcen in bconsole `reload` eingeben (oder in Onesimus neu laden) und einen ersten Lauf von Hand starten:

```text
run job=<prefix>-backup level=Full yes
wait
messages
```

## Rücksicherung

### Dateien mit Bareos zurückholen

In bconsole den neuesten Stand des Clients wählen, nur den Datenbankordner markieren und nach `<ziel>` zurücksichern:

```text
restore client=<prefix>-fd fileset=<prefix>-fileset where=<ziel> select current
cd <ordner>
mark *
done
yes
```

In Onesimus geht es genauso: Client `<prefix>-fd` und FileSet `<prefix>-fileset` wählen, den neuesten Stand nehmen, den Ordner `<ordner>` markieren und als Ziel `<ziel>` angeben. Für einen älteren Stand statt `current` einen Zeitpunkt wählen (`before="2026-12-01 00:00:00"`) oder den Job aus der Liste nehmen.

Bareos legt die Dateien unter ihrem vollen Pfad unterhalb von `<ziel>` ab, die Sicherung liegt danach also in `<ziel><ordner>`. Ablage und Konfiguration holt man auf dieselbe Weise zurück (`<daten>`, `<konfig>`); wer sie direkt an ihren alten Platz schreiben will, setzt `where=/`, aber nur bei angehaltenem ElagER.

Bareos stellt auch Eigentümer und Rechte wieder her; die Dateien gehören danach meist dem Datenbankdienst. `elager db restore` liest aber nur einen Ordner und Dateien, die dem aufrufenden Benutzer oder root gehören, für niemanden sonst beschreibbar sind und keine symbolischen Links sind – sonst könnte ein anderer Benutzer dort Daten unterschieben. Deshalb vor dem Zurückspielen:

```sh
sudo chown -R "$(id -un)" <ziel><ordner>
chmod -R go-w <ziel><ordner>
```

### Prüfen

```sh
cd <ziel><ordner>
grep '^complete=1$' MANIFEST
sha256sum -c SHA256SUMS
```

Fehlt `complete=1`, ist die Sicherung unvollständig und taugt nicht zum Zurückspielen. `elager db restore` prüft beides noch einmal selbst.

### In eine leere Datenbank zurückspielen

`elager db restore` spielt nur in eine **leere** Datenbank derselben Art zurück und bricht ab, sobald eine Tabelle der Sicherung dort schon existiert. Für diese Datenbank darf kein ElagER laufen.

{{< nur-db "pg" >}}
```sh
sudo -u postgres createdb -O <benutzer> <db>_rueck
elager --db 'postgres://<benutzer>@<server>/<db>_rueck' db restore <ziel><ordner>
```
{{< /nur-db >}}

{{< nur-db "my" >}}
```sh
sudo mysql -e "CREATE DATABASE <db>_rueck CHARACTER SET utf8mb4; GRANT ALL PRIVILEGES ON <db>_rueck.* TO '<benutzer>'@'localhost';"
elager --db 'mysql://<benutzer>@<server>/<db>_rueck' db restore <ziel><ordner>
```
{{< /nur-db >}}

{{< nur-db "sqlite" >}}
```sh
elager --db 'sqlite://<ziel>/rueck.sq3' db restore <ziel><ordner>
```

Oder ohne `db restore`: `<ziel><ordner>/datenbank.sq3` ist eine vollständige Kopie der Datenbankdatei.
{{< /nur-db >}}

Das Passwort des Datenbankbenutzers gehört wie sonst auch in die Adresse oder in die `EleLa.ini`. Am Ende steht eine Zusammenfassung mit den Zeilenzahlen je Tabelle; ein Rückgabewert ungleich 0 heißt, dass etwas nicht gestimmt hat.

### Testen

Eine Sicherung, die nie zurückgespielt wurde, ist nur eine Vermutung. Mindestens nach jeder Änderung an Job oder FileSet und danach in festen Abständen:

```sh
elager --db '<adresse der zurückgespielten Datenbank>' db info
elager --db '<adresse der zurückgespielten Datenbank>' --readonly --bind 127.0.0.1:8099
```

Mit `--readonly` ändert ElagER nichts an der zurückgespielten Datenbank. Im Browser unter `http://127.0.0.1:8099` Stichproben ansehen: Lagerwert, ein Projekt mit Revisionen, eine Rechnung mit PDF. Danach die Testdatenbank wieder löschen.

Läuft die echte Datenbank auf demselben Server, steht die zurückgespielte daneben unter dem Namen `<db>_rueck`. Soll sie die echte ersetzen: ElagER anhalten, die alte Datenbank umbenennen oder löschen, `elager db restore` in eine neu angelegte Datenbank `<db>` und ElagER wieder starten.

## Datenbank auf einem anderen Rechner

Läuft die Datenbank (PostgreSQL oder MySQL/MariaDB) nicht auf dem ElagER-Server, schreibt `elager_backup` die CSV-Dateien auf den **Datenbankserver**. Dann gibt es zwei Bareos-Clients und zwei Jobs:

- **Datenbankserver:** ein Job mit `Client Run Before Job` und einem FileSet nur mit `<ordner>`. Ist ElagER dort nicht installiert, ruft das Skript die Prozedur direkt auf, als `<sicherung>`: PostgreSQL `psql -h <server> -U <sicherung> -d <db> -c "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY; SELECT elager_backup('<ordner>'); COMMIT;"` (ein Stand ohne Tabellensperren; `<sicherung>` dürfte die Tabellen gar nicht sperren), MySQL/MariaDB vorher den Ordner leeren und dann `mysql -h <server> -u <sicherung> <db> -e "CALL elager_backup('<ordner>')"`. Das Passwort gehört dabei in `~/.pgpass` bzw. `~/.my.cnf` des Benutzers, unter dem das Skript läuft (nur für ihn lesbar). Die Datei `SHA256SUMS` fehlt dann; `cd <ordner> && sha256sum MANIFEST schema.txt *.csv > SHA256SUMS` im Skript holt sie nach (als root, der Ordner gehört dem Datenbankdienst).
- **ElagER-Server:** ein Job ohne Skripte mit einem FileSet aus `<daten>` und `<konfig>`.

Beide Jobs zur selben Zeit laufen lassen, damit Datenbank und Ablage zueinander passen.
