# Verfahrensdokumentation nach GoBD – Vorlage für Betriebe mit ElagER

> **Vorlage, keine Steuer- oder Rechtsberatung.** Diese Vorlage beschreibt,
> was ElagER technisch tut, und lässt Platz für das, was nur Sie selbst
> beschreiben können. Ob Ihre fertige Verfahrensdokumentation für Ihren
> Betrieb ausreicht, klären Sie bitte mit Ihrer Steuerberatung. Die Vorlage
> ist kein Zertifikat und keine Bestätigung der GoBD-Konformität.

Stand der Vorlage: 19.12.2026, beschreibt ElagER 0.5 (Datenbank-Erweiterung
DDL v45, Entwicklungszweig `development`). Rechtsstand: siehe
[Abschnitt 9 „Quellen“](#9-quellen).

---

## 0. So benutzen Sie diese Vorlage

**Was eine Verfahrensdokumentation ist.** Wer Bücher und Aufzeichnungen mit
einem DV-System führt, muss beschreiben, wie Belege entstehen, erfasst,
gebucht, aufbewahrt und wiedergefunden werden. Die GoBD (BMF-Schreiben vom
28.11.2019, Rz. 151–155) nennen dafür vier Teile: eine allgemeine
Beschreibung, eine Anwenderdokumentation, eine technische
Systemdokumentation und eine Betriebsdokumentation; dazu kommt die
Beschreibung des internen Kontrollsystems (Rz. 100–102). Diese Vorlage folgt
dieser Gliederung und ergänzt sie um Elemente der Muster von AWV
(Belegablage, 2015) und BStBK/DStV (ersetzendes Scannen, 2019):
Änderungshistorie, mitgeltende Unterlagen, Glossar.

**Aufbau jedes Abschnitts**

- **Was zu beschreiben ist** – was der Abschnitt nach GoBD abdecken soll.
- **ElagER** – vorbefüllter Text, wie ElagER sich verhält. Prüfen Sie ihn
  gegen Ihre Installation (Version, Einstellungen) und streichen Sie, was Sie
  nicht nutzen.
- **Ihre Angaben** – Platzhalter `[[…]]` für Ihren Betrieb. Jeder Platzhalter
  muss ersetzt oder mit „entfällt, weil …“ beantwortet werden.

**Kennzeichnungen**

- `[[…]]` – vom Betrieb auszufüllen.
- **Vom Steuerberater prüfen** – rechtliche Angabe, die wir nach bestem
  Wissen zusammengefasst, aber nicht abschließend geprüft haben (z. B. eine
  Randnummer der geänderten GoBD). Vor der Freigabe klären.
- **Lücke** – ElagER deckt das nicht (vollständig) ab; der Betrieb regelt es
  organisatorisch. Alle Lücken stehen gesammelt in
  [Abschnitt 6](#6-lücken-und-organisatorische-regelungen).
- *Optional* – Funktion, die ab Werk ausgeschaltet ist (z. B. „Belege per
  KI lesen“). Nutzen Sie sie nicht, streichen Sie den Absatz.

**Versionsstand.** Die Vorlage beschreibt den Entwicklungsstand vom
19.12.2026. Ältere Versionen haben manche Funktionen noch nicht (z. B.
Bankabgleich, WE/RE-Verrechnung, `elager db backup`). Mit
`elager --version` und `Changelog.md` prüfen und die Absätze anpassen.

**Pflege.** Die Verfahrensdokumentation ist selbst eine aufbewahrungspflichtige
Organisationsunterlage (§ 147 Abs. 1 Nr. 1 AO, 10 Jahre). Jede Änderung –
neue ElagER-Version, neuer Ablauf, neue Person – bekommt eine Zeile in der
[Änderungshistorie](#änderungshistorie); alte Fassungen werden nicht
überschrieben, sondern aufbewahrt (GoBD Rz. 154).

**Umfang.** Ein Einzelunternehmen mit wenigen Belegen braucht keine
fünfzig Seiten. Nach GoBD Rz. 155 ist eine fehlende oder unvollständige
Verfahrensdokumentation für sich kein Grund, die Buchführung zu verwerfen,
solange die Nachvollziehbarkeit nicht leidet – aber sie ist die einfachste
Art, diese Nachvollziehbarkeit zu zeigen.

---

## Dokumentenkopf

| Angabe | Inhalt |
| --- | --- |
| Unternehmen | [[Name, Rechtsform]] |
| Anschrift | [[Straße, PLZ Ort]] |
| Steuernummer / USt-IdNr. | [[Steuernummer]] / [[USt-IdNr. oder „keine“]] |
| Besteuerung | [[Kleinunternehmer nach § 19 UStG / Regelbesteuerung]] |
| Gewinnermittlung | [[Einnahmen-Überschuss-Rechnung nach § 4 Abs. 3 EStG]] |
| Wirtschaftsjahr | [[Kalenderjahr / abweichend: …]] |
| Verantwortlich für dieses Dokument | [[Name, Funktion]] |
| Steuerberatung | [[Kanzlei, Ansprechpartner; „keine“]] |
| Fassung / Stand | [[1.0]] / [[TT.MM.JJJJ]] |
| Gültig ab | [[TT.MM.JJJJ]] |
| Eingesetzte ElagER-Version | [[Ausgabe von `elager --version`]], Datenbank-Erweiterung [[DDL-Version aus `elager db info`]] |

## Änderungshistorie

| Fassung | Datum | Geändert von | Abschnitt | Änderung | Anlass |
| --- | --- | --- | --- | --- | --- |
| 1.0 | [[TT.MM.JJJJ]] | [[Name]] | alle | Erstfassung aus der ElagER-Vorlage vom 19.12.2026 | Einführung ElagER |
| [[1.1]] | [[…]] | [[…]] | [[…]] | [[z. B. Update auf ElagER x.y, neue Rolle, neuer Sicherungsort]] | [[…]] |

---

## 1. Allgemeine Beschreibung

### 1.1 Zweck und Geltungsbereich

**Was zu beschreiben ist:** Welche Bücher und Aufzeichnungen diese
Dokumentation abdeckt, ab wann, und was ausdrücklich nicht.

**ElagER:** Diese Verfahrensdokumentation beschreibt die Erstellung von
Ausgangsrechnungen, die Erfassung von Eingangsbelegen, das Buchungsjournal,
die Einnahmen-Überschuss-Rechnung, die Aufbewahrung der Belege und die
Übergabe an die Steuerberatung mit der Software ElagER. ElagER ist freie
Software (AGPL-3.0) für Lager, Projekte, Verkauf und Finanzbuchhaltung
kleiner Betriebe; Quelltext und Änderungsprotokoll sind öffentlich
(<https://github.com/Beerlesklopfer/ElageR>).

Nicht von ElagER abgedeckt und daher **nicht** Gegenstand der
ElagER-Abschnitte (siehe [Abschnitt 6](#6-lücken-und-organisatorische-regelungen)):
Bilanz und Jahresabschluss, Lohn, Anlagenbuchhaltung und Abschreibung,
Umsatzsteuer-Voranmeldung (ELSTER), Vorsteuerabzug bei Regelbesteuerung,
Kassenbuch im Sinne einer täglichen Kassenführung, elektronische
Aufzeichnungssysteme mit TSE.

**Ihre Angaben:**

- Gilt ab: [[Datum der ersten Buchung in ElagER]]
- Vorher genutztes Verfahren und Übergang: [[z. B. „bis 31.12.2025
  Tabellenkalkulation, Belege im Ordner …; Eröffnungsbuchungen in ElagER am …“]]
- Weitere Verfahren außerhalb von ElagER: [[Lohn über …, Kasse über …,
  Fahrtenbuch …, Anlagenverzeichnis …]]

### 1.2 Unternehmen und Tätigkeit

**Was zu beschreiben ist:** Art des Betriebs, Größe, Umsatzarten,
Kundenkreis, ob Bargeschäfte vorkommen.

**Ihre Angaben:**

- Tätigkeit: [[z. B. „Entwicklung und Fertigung elektronischer Baugruppen,
  Dienstleistung nach Stunden“]]
- Kunden: [[B2B / B2C / öffentliche Auftraggeber]]
- Zahlungswege: [[Überweisung / PayPal / bar – Anteil bar ca. … %]]
- Belegaufkommen pro Jahr (geschätzt): [[… Ausgangsrechnungen, … Eingangsbelege]]
- Beschäftigte mit Zugriff auf die Buchhaltung: [[Anzahl, Namen in 1.4]]

### 1.3 Rechtliche Grundlagen

**Was zu beschreiben ist:** Welche Vorschriften der Betrieb einhalten muss.

**ElagER (Zusammenfassung, Stand 12/2026 – mit der Steuerberatung abgleichen):**

- **§ 146 AO** – Buchungen einzeln, vollständig, richtig, zeitgerecht und
  geordnet; eine Buchung darf nicht so verändert werden, dass der
  ursprüngliche Inhalt nicht mehr feststellbar ist (Abs. 4).
- **§ 147 AO** – Aufbewahrung und Datenzugriff der Finanzverwaltung
  (Abs. 6: unmittelbarer Zugriff Z1, mittelbarer Zugriff Z2,
  Datenüberlassung Z3).
- **Aufbewahrungsfristen** nach § 147 Abs. 3 AO in der Fassung des
  Vierten Bürokratieentlastungsgesetzes (BGBl. 2024 I Nr. 323):
  - 10 Jahre: Bücher und Aufzeichnungen (Journal, Kontenblätter), Inventare,
    Jahresabschlüsse bzw. EÜR, Arbeitsanweisungen und Organisationsunterlagen
    – also auch diese Verfahrensdokumentation;
  - 8 Jahre: Buchungsbelege (Ausgangs- und Eingangsrechnungen, Eigenbelege,
    Kontoauszüge); für Rechnungen ebenso § 14b UStG. Die kürzere Frist gilt
    nach Art. 97 § 19a EGAO für alle Unterlagen, deren alte Frist am
    1.1.2025 noch nicht abgelaufen war (Ausnahmen für Banken, Versicherungen
    und Wertpapierinstitute);
  - 6 Jahre: empfangene und abgesandte Handels- und Geschäftsbriefe
    (Angebote, Bestellungen, Schriftverkehr), sonstige Unterlagen.
  - Die Frist beginnt mit dem Ende des Kalenderjahres, in dem die Unterlage
    entstanden ist (§ 147 Abs. 4 AO), und läuft nicht ab, soweit und solange
    die Unterlagen für Steuern von Bedeutung sind, deren Festsetzungsfrist
    noch nicht abgelaufen ist (§ 147 Abs. 3 AO).
  - Die Zuordnung einzelner Unterlagen zu 8 oder 10 Jahren (z. B.
    Kontoauszüge als Buchungsbeleg, EÜR wie ein Jahresabschluss) und die
    Übergangsregel: **vom Steuerberater prüfen**.
- **GoBD** – BMF-Schreiben vom 28.11.2019, geändert am 11.03.2024
  (Datenzugriff, „Datenüberlassung“ statt „Datenträgerüberlassung“) und am
  14.07.2025 (Aufbewahrung von E-Rechnungen: bei einer E-Rechnung genügt der
  strukturierte Teil; eingehende elektronische Unterlagen sind im
  Empfangsformat aufzubewahren). Die in dieser Vorlage genannten
  Randnummern der geänderten Fassungen: **vom Steuerberater prüfen**.
- **E-Rechnung** – seit 1.1.2025 müssen inländische Unternehmen
  E-Rechnungen empfangen können; die Pflicht zum Ausstellen im Inland-B2B
  folgt mit Übergangsfristen bis Ende 2027; Kleinunternehmer sind vom
  Ausstellen ausgenommen (BMF-Schreiben vom 15.10.2024 und 15.10.2025).
- **Kleinunternehmer** – § 19 UStG (falls zutreffend).

**Ihre Angaben:** [[weitere für Sie geltende Vorschriften, z. B.
berufsrechtliche Aufbewahrung, Förderbedingungen]]

### 1.4 Organisation und Verantwortlichkeiten

**Was zu beschreiben ist:** Wer was tut und wer wen vertritt. Auch im
Ein-Personen-Betrieb: wer im Krankheitsfall Zugriff bekommt.

**Ihre Angaben:**

| Aufgabe | Verantwortlich | Vertretung |
| --- | --- | --- |
| Gesamtverantwortung Buchführung | [[Name]] | [[Name]] |
| Ausgangsrechnungen ausstellen | [[…]] | [[…]] |
| Posteingang, Eingangsbelege erfassen | [[…]] | [[…]] |
| Eingangsbelege freigeben | [[…]] | [[…]] |
| Zahlungen erfassen, Bankabstimmung | [[…]] | [[…]] |
| Perioden festschreiben | [[…]] | [[…]] |
| Übergabe an Steuerberatung (DATEV-Export) | [[…]] | [[…]] |
| ElagER-Administration (Benutzer, Updates) | [[…]] | [[…]] |
| Datensicherung und Rücksicherungstest | [[…]] | [[…]] |
| Pflege dieser Verfahrensdokumentation | [[…]] | [[…]] |

### 1.5 Überblick über den Belegfluss

**Was zu beschreiben ist:** Der Weg eines Belegs vom Entstehen bis zur
Ablage, als Übersicht.

**ElagER:**

```text
Ausgang:  Entwurf ─► Ausstellen (Nummer RE…, PDF/A-3 + XML, SHA-256, Buchung)
          ─► Versand per E-Mail (Protokoll) ─► Zahlung erfassen (Buchung)
          ─► ggf. Stornorechnung GS… (Gegenbuchung)

Eingang:  E-Mail-Anhang (IMAP) / Upload / Foto / E-Rechnung
          ─► Eingangsbeleg EB… Status „neu“ (Datei + SHA-256 in der Datenbank)
          ─► Prüfung ─► Freigabe (Buchung, Beleg gesperrt)
          ─► Zahlung erfassen (Buchung) ─► ggf. Storno (Gegenbuchung)

Lager:    Einlagern einer Bestellung ─► Buchung Wareneingang an WE/RE
          ─► Freigabe der Lieferantenrechnung verrechnet WE/RE

Bank:     Kontoauszug (CAMT/MT940, PayPal-CSV) einlesen (Datei + SHA-256)
          ─► Vorschläge ─► Bestätigen durch den Menschen (Buchung)

Journal:  Buchungen BU… (unveränderbar) ─► Monatsabschluss: Festschreiben
          ─► Auswertungen (Kontoblatt, Summen und Salden, EÜR)
          ─► DATEV-Export an die Steuerberatung
```

**Ihre Angaben:** [[Abweichungen und zusätzliche Schritte, z. B. „Papierbelege
werden montags gescannt“; „Kontoauszüge holt … monatlich als PDF“]]

### 1.6 Eingesetzte Hard- und Software

**Was zu beschreiben ist:** Alle DV-Systeme, die steuerlich relevante Daten
erzeugen, verarbeiten oder speichern, mit Version und Zweck.

**ElagER:** ElagER ist ein Programm (`elager`) mit Datenbank-Kern,
REST-Schnittstelle, Web-Oberfläche und KI-Schnittstelle (MCP). Es arbeitet
auf einer EleLa-kompatiblen Datenbank (SQLite, PostgreSQL oder
MySQL/MariaDB) und legt seine Buchhaltungstabellen (`elager_…`) dort mit ab.
Ausgestellte Rechnungen liegen zusätzlich als PDF-Datei im Rechnungsordner
(siehe 3.6).

**Ihre Angaben:**

| System | Version | Zweck | Standort / Betreiber |
| --- | --- | --- | --- |
| ElagER (Server) | [[…]] | Rechnungen, Eingangsbelege, Journal, EÜR | [[eigener Rechner / Server im Büro / …]] |
| Datenbank | [[SQLite / PostgreSQL x / MariaDB x]] | Datenhaltung | [[…]] |
| Betriebssystem des Servers | [[…]] | | |
| Arbeitsplätze und Browser | [[…]] | Bedienung | |
| E-Mail-Postfach (IMAP/SMTP) | [[Anbieter]] | Rechnungsversand, Eingangsrechnungen | [[…]] |
| Online-Banking | [[Bank]] | Kontoauszüge | |
| Scanner / Kamera / Smartphone | [[…]] | Papierbelege digitalisieren | |
| Steuerberatungssoftware | [[z. B. DATEV beim Steuerberater]] | Weiterverarbeitung | extern |
| Sicherung | [[…]] | siehe 4.4 | |
| Weitere | [[Kasse, Lohn, ELSTER, …]] | | |

---

## 2. Anwenderdokumentation (Abläufe)

### 2.1 Stammdaten und Grundeinstellungen

**Was zu beschreiben ist:** Welche Stammdaten Buchungen beeinflussen, wer sie
pflegt und wie Änderungen nachvollziehbar bleiben.

**ElagER:**

- **Betriebsdaten** (Einstellungen → Betrieb, Tabelle `elager_firma`):
  Name, Anschrift, Steuernummer, USt-IdNr., Kleinunternehmer ja/nein,
  Bankverbindungen. Die Daten sind **nach „gültig ab“ versioniert**: Eine
  Version, auf die sich eine ausgestellte Rechnung stützt, wird nicht mehr
  geändert (nur die E-Mail-Vorlagentexte bleiben änderbar); Änderungen
  ergeben eine neue Version. Ein Wechsel zur Regelbesteuerung ist eine neue
  Version; alte Rechnungen bleiben unverändert.
- **Kontenrahmen** SKR03 oder SKR04 (`elager_konto`), mitgeliefert aus
  öffentlichen Vorlagen; SKR03 ist dabei nicht der vollständige
  DATEV-Kontenrahmen. Konten werden beim Einrichten angelegt, nie gelöscht.
- **Kontenzuordnung** (`elager_konto_zuordnung`): welcher Buchungsfall auf
  welches Konto bucht (Erlöse, Forderungen, Bank, Kasse, PayPal, Aufwandsarten,
  Privat …). Jede Buchung speichert die Kontonummern als Schnappschuss; eine
  spätere Änderung der Zuordnung ändert keine bestehende Buchung.
- **Festschreibungsart** (von Hand oder automatisch nach Frist) – einmalig
  gewählt, danach durch Datenbank-Trigger nicht mehr änderbar (siehe 2.9).
- **Adressen** (Kunden, Lieferanten): Rechnungen und Eingangsbelege speichern
  Name und Anschrift als Schnappschuss; eine spätere Adressänderung ändert
  keinen Beleg. Debitorennummer ist die Kundennummer der Adresse;
  Kreditorennummern (70000–99999) vergibt ElagER beim ersten Eingangsbeleg
  eines Lieferanten, sie sind danach weder änderbar noch löschbar.
- **DATEV-Einstellungen** (Berater-, Mandantennummer, Sachkontenlänge,
  Beginn des Wirtschaftsjahres).
- Jede Änderung an diesen Tabellen schreibt eine Zeile in das
  Änderungsprotokoll `elager_audit` (siehe 3.7).

**Ihre Angaben:**

- Kontenrahmen: [[SKR03 / SKR04]]; Kontenzuordnung mit der Steuerberatung
  abgestimmt am [[Datum]] (Anlage A3).
- Festschreibungsart: [[von Hand / automatisch, Frist … Tage nach Monatsende]],
  gewählt am [[Datum]].
- Wer Stammdaten ändern darf: [[Rolle/Person]].

### 2.2 Nummernkreise

**Was zu beschreiben ist:** Wie Belegnummern vergeben werden und wie
Lückenlosigkeit gesichert ist.

**ElagER:** Nummern kommen aus der Tabelle `elager_nummernkreis`, je Art und
Jahr, vergeben in derselben Datenbank-Transaktion wie der Beleg selbst und
unter Zeilensperre (keine Lücke, keine Doppelung). Scheitert ein Vorgang,
wird die Nummer nicht verbraucht.

| Präfix (Vorgabe) | Art | Vergeben bei | Format |
| --- | --- | --- | --- |
| `RE` | Rechnung | Ausstellen (Entwürfe haben keine Nummer) | `RE2026-0001` |
| `GS` | Stornorechnung (und spätere Gutschriften) | Stornieren | `GS2026-0001` |
| `AN` | Angebot | Abschließen | `AN2026-0001`, Fassungen `-2` … |
| `BE` | Bestellung an Lieferanten | Anlegen des Entwurfs; nie gelöscht, nur storniert | `BE2026-0001` |
| `EB` | Eingangsbeleg, Eigenbeleg, Einlagebeleg | Erfassen; nie gelöscht, nur „verworfen“ | `EB2026-0001` |
| `BU` | Buchung im Journal | Buchen | `BU2026-000001` |
| `LS` | Lieferschein | reserviert (Lieferscheine sind noch nicht umgesetzt) | – |

Eine manuelle Buchung hat keine eigene Belegnummer; Belegnummer ist ihre
Buchungsnummer.

**Ihre Angaben:** [[abweichende Präfixe, falls eingestellt; Nummernkreise vor
ElagER und ihr letzter Stand]]

### 2.3 Ausgangsrechnungen

**Was zu beschreiben ist:** Erstellung, Pflichtangaben, Ausstellung,
Versand, Korrektur.

**ElagER:**

1. **Entwurf** (frei, aus einem Projekt oder aus einem Angebot). Entwürfe sind
   änderbar und löschbar, haben keine Nummer und buchen nichts.
2. **Ausstellen** nach Sicherheitsabfrage (Haken „geprüft“). In einer
   Transaktion: Nummer `RE…`; Rechnungsdatum = Tag des Ausstellens (kein
   Rück- oder Vordatieren); Betriebsdaten der gültigen Version und Kundendaten
   als Schnappschuss; Summen nach EN 16931; PDF/A-3 mit eingebetteter
   E-Rechnung (ZUGFeRD/Factur-X, Profil EN 16931, `factur-x.xml`); Ablage
   des PDFs schreibgeschützt als `<Rechnungsordner>/<Jahr>/<Nummer>.pdf`;
   SHA-256 der Datei in der Datenbank; automatische Buchung im Journal
   (Forderungen an Erlöse, bei Regelbesteuerung zusätzlich Umsatzsteuer). Eine
   vorhandene Datei gleichen Namens wird nie überschrieben.
3. **Kleinunternehmer:** ElagER lässt keinen Steuersatz über 0 % zu, druckt den
   Hinweis auf § 19 UStG und warnt ab 80 % der Umsatzgrenzen; eine Rechnung,
   die die Grenze des laufenden Jahres überschreiten würde, stellt es nicht aus.
4. **Danach gesperrt:** Datenbank-Trigger verweigern jede Änderung und jedes
   Löschen der Rechnung und ihrer Positionen, auch per direktem SQL. Erlaubt
   bleiben nur Statuswechsel (bezahlt, storniert) und Zahlungsangaben.
5. **Anzeigen/Herunterladen** prüft die SHA-256 und meldet, wenn die Datei
   verändert wurde.
6. **Versand per E-Mail:** Anhang ist immer das gespeicherte PDF (Prüfsumme
   geprüft). Jeder Versuch – auch fehlgeschlagene – steht mit dem sendenden
   Mailkonto im Versandprotokoll `elager_rechnung_versand` (nur anhängen,
   Trigger gegen Ändern/Löschen). Gesendet wird über das persönliche Postfach
   des handelnden Benutzers, falls eingerichtet – dann immer mit einer
   BCC-Kopie an das Postfach des Betriebs –, sonst über das Postfach des
   Betriebs. Den Sachbearbeiter (Name, Funktion, Kontakt) speichert ElagER
   beim Ausstellen als unveränderliche Momentaufnahme
   (`elager_beleg_bearbeiter`).
7. **Korrektur:** nur durch **Stornorechnung** (`GS…`, negative Positionen,
   Verweis auf das Original, in der E-Rechnung Typ 381) und gegebenenfalls
   eine neue Rechnung. Das Original bleibt erhalten und wird „storniert“;
   im Journal werden die Ausstellungsbuchungen gegengebucht.

**Ihre Angaben:**

- Wer prüft eine Rechnung vor dem Ausstellen: [[…]]
- Versandweg: [[E-Mail aus ElagER / Post (Ausdruck des gespeicherten PDFs) / Portal]]
- Rechnungen an öffentliche Auftraggeber (XRechnung, Leitweg-ID): [[keine /
  über …]] – ElagER unterstützt das derzeit nicht.
- Eigene Rechnungsvorlage (`vorlage/rechnung.typ`): [[nein / ja, Stand …, Anlage …]]

### 2.4 Angebote, Bestellungen und Schriftverkehr

**Was zu beschreiben ist:** Handels- und Geschäftsbriefe (6 Jahre).

**ElagER:** Angebote (`AN…`) und Bestellungen an Lieferanten (`BE…`) erzeugt
ElagER als PDF; versendete Bestellungen werden als Datei mit SHA-256
gespeichert, Angebote dürfen neu erzeugt werden. Versand und Protokoll wie bei
Rechnungen (`elager_angebot_versand`, `elager_bestellung_versand`).
Auftragsbestätigungen von Lieferanten kann ElagER aus einem Postfach abholen
(`elager_auftragsbestaetigung`, PDF-Anhänge als BLOB mit SHA-256); sie werden
der Bestellung zugeordnet, buchen aber nichts. E-Mails selbst liegen im
Postfach des Mailanbieters; ElagER legt Kopien
versendeter Belege auf Wunsch im IMAP-Ordner des Projekts und gesendete Mails
im Ordner „Gesendet“ ab, archiviert aber keine Mails in der eigenen Datenbank
(**Lücke**, siehe 6).

**Ihre Angaben:** Aufbewahrung des E-Mail-Postfachs: [[Mailarchiv / Export
jährlich nach … / Aufbewahrung beim Anbieter, Kündigungsfolgen bedacht]]

### 2.5 Zahlungseingänge und Zahlungsausgänge

**ElagER:** „Zahlung erfassen“ (Datum nicht in der Zukunft, Betrag, eigenes
Konto: Bank, Kasse oder PayPal; optional Skonto und Gebühr) erzeugt
Buchungen im Journal. Teil- und Überzahlungen sind möglich; eine falsche
Zahlung wird durch „Zahlung stornieren“ gegengebucht, nie geändert.
Erstattungen von Guthaben sind eigene Zahlungsbuchungen. Der Status einer
Rechnung bzw. eines Eingangsbelegs (offen, teilweise bezahlt, bezahlt,
Guthaben) ergibt sich aus dem Saldo der Buchungen. Die Zahlung eines
Eingangsbelegs darf vor dessen Belegdatum liegen (Vorkasse).

**Bankabgleich** (Verkauf → Buchhaltung → Bankabgleich): ElagER liest
Kontoauszüge im Format CAMT.053/CAMT.052 und MT940 sowie den
PayPal-Aktivitätenexport (CSV). Die Datei wird unverändert mit SHA-256
gespeichert (`elager_kontoauszug`, Trigger gegen Ändern und Löschen) und
kann nicht zweimal eingelesen werden; überlappende Auszüge übernehmen nur neue
Umsätze, mögliche Duplikate zeigt die Vorschau. Zu jedem Umsatz schlägt
ElagER Rechnungen und Eingangsbelege vor (Belegnummer im Verwendungszweck,
IBAN, Name) – **gebucht wird nie automatisch**, sondern erst nach Bestätigen
durch einen Menschen, über dieselben Zahlungsfunktionen wie oben. Umsätze
ohne Beleg werden mit einer Vorlage gebucht (Nebenkosten des Geldverkehrs,
Privatentnahme, Privateinlage, Geldtransit) oder mit Grund ignoriert;
„Lösen“ storniert die Buchungen eines Umsatzes (Gegenbuchung). Der
**Saldenabgleich** vergleicht den Endsaldo des Auszugs mit dem Journalsaldo
des Bankkontos; eine Differenz ist nur eine Warnung.

**Ihre Angaben:**

- Kontoauszüge: [[Format (CAMT/MT940/PDF), Abruf, wie oft eingelesen;
  ggf. zusätzliche Ablage der PDF-Auszüge im Ordner …]]
- Abstimmung Bank ↔ Journal: [[wer, wie oft, Nachweis – z. B. Saldenabgleich
  ohne Differenz je Monatsende, abgezeichnet]]
- PayPal: [[Aktivitätenexport als CSV einlesen, wie oft]]

### 2.6 Eingangsbelege (Ausgaben)

**Was zu beschreiben ist:** Eingang, Digitalisierung, Prüfung, Freigabe,
Ablage der Originale.

**ElagER:**

- **Erfassung von Hand:** Datei hochladen (PDF, ZUGFeRD-/Factur-X-PDF,
  XRechnung-XML) oder fotografieren; Felder ausfüllen. Bei E-Rechnungen liest
  ElagER das XML und füllt Lieferant, Rechnungsnummer, Datum und Beträge vor;
  der Mensch prüft.
- **Erfassung aus dem Postfach (IMAP):** Für ein Mailkonto mit Zweck
  „Eingangsrechnungen“ holt ElagER neue Mails (letzte 30 Tage) und legt je
  PDF-/XML-Anhang genau einen Beleg mit Status „neu“ an; die Mail wird danach
  in den Ordner `ElageR/erfasst` (oder den Projektordner) verschoben. Jede
  abgerufene Mail steht im Abrufprotokoll `elager_eingang_mail`; Mails, aus
  denen kein Beleg wurde, erscheinen unter „Mails zum Prüfen“. Eigene
  Rechnungen (z. B. die BCC-Kopie) übernimmt ElagER nicht (Status
  „übersprungen“ mit Grund, auf Wunsch erneut abrufbar).
- **Belege per KI lesen** (*optional*, ab Werk aus; Einstellungen → KI):
  Für Scans und Fotos ohne Textebene kann ein vom Betrieb eingerichteter
  KI-Server (z. B. ein lokales Bild-Modell) die Felder vorbefüllen. Der
  Beleg bleibt „neu“, gebucht oder freigegeben wird nichts; die Bemerkung
  nennt Server, Modell und was zu prüfen ist. Der Scan geht dabei an diesen
  Server (Datenschutz, siehe 6).
- **Speicherung:** Die Datei wird im **Empfangsformat** (PDF bzw. XML) als
  BLOB in der Datenbank gespeichert, mit Dateiname und SHA-256, und ist ab
  der Erfassung unveränderbar (Trigger). Der Beleg bekommt die Nummer `EB…`.
- **Freigabe** nach Prüfung und Sicherheitsabfrage, mit Warnungen (Lieferant
  nur über den Namen erkannt, abweichende IBAN, dieselbe Rechnungsnummer schon
  freigegeben). Erst die Freigabe bucht; danach ist jede Spalte gesperrt.
  Gibt es zum Lieferanten offene Wareneingänge, verrechnet die Freigabe sie
  (siehe 2.6.3).
- **Fehler:** ein noch nicht freigegebener Beleg wird „verworfen“ (bleibt mit
  Nummer erhalten); ein freigegebener wird storniert (Gegenbuchung, Status
  „storniert“), nie gelöscht.
- **Regelbesteuerung:** Die Freigabe lehnt Eingangsbelege derzeit ab, weil
  ElagER noch keine Vorsteuer bucht (**Lücke**).

**Ihre Angaben:**

- Eingangskanäle: [[E-Mail an …@…, Post, Portal-Downloads (Amazon, …), Kassenbons]]
- Wer erfasst, wer gibt frei: [[…]] (Vier-Augen-Prinzip [[ja/nein, ab Betrag …]])
- Zeitrahmen: [[z. B. „Erfassung wöchentlich, spätestens 10 Tage nach Eingang“]]
- Lieferantenportale: [[wer lädt die Rechnungen herunter, wie oft]]

#### 2.6.1 Papierbelege und Scannen

**Was zu beschreiben ist:** Ob Papierbelege nach dem Scannen aufbewahrt oder
vernichtet werden. Wer Papier vernichten will („ersetzendes Scannen“),
braucht eine eigene, genaue Beschreibung des Scanvorgangs – Muster dafür:
BStBK/DStV, „Muster-Verfahrensdokumentation zum ersetzenden Scannen“,
Version 2.0 (Abschnitt 9).

**ElagER:** ElagER speichert Scan oder Foto unveränderbar mit SHA-256 und
Erfassungszeitpunkt. Den Scanvorgang selbst (Vollständigkeit, Lesbarkeit,
Abgleich mit dem Original, Vernichtung) regelt ElagER nicht
(**Lücke / organisatorisch**).

**Ihre Angaben:**

- [[Variante A: „Papierbelege werden gescannt und zusätzlich im Original
  im Ordner … nach Belegnummer `EB…` abgelegt und 8 Jahre aufbewahrt.“]]
- [[Variante B: „Ersetzendes Scannen nach der Anlage ‚Scanverfahren‘
  (auf Grundlage des BStBK/DStV-Musters). Vernichtung frühestens …“]]
- Scangerät, Auflösung, Farbe, Dateiformat: [[…]]
- Kennzeichnung auf dem Papier: [[z. B. Belegnummer `EB…` handschriftlich]]

#### 2.6.2 E-Rechnungen

**ElagER:** E-Rechnungen werden im Empfangsformat gespeichert: eine
XRechnung als XML, eine ZUGFeRD-/Factur-X-Rechnung als PDF mit eingebettetem
XML. Nach GoBD Rz. 119 (Fassung 14.07.2025) genügt bei einer E-Rechnung die
Aufbewahrung des strukturierten Teils (Randnummer: **vom Steuerberater
prüfen**); ElagER behält die ganze Datei.
ElagER zeigt die gelesenen Felder im Beleg an und liefert die
Originaldatei zum Herunterladen, bietet aber keine eigene
Sichtdarstellung einer reinen XRechnung-XML (**Lücke**: für Prüfung und
Prüfer einen Viewer bereithalten).

**Ihre Angaben:** Viewer für XRechnung: [[Programm, Version]]

#### 2.6.3 Wareneingang und WE/RE-Verrechnung

**ElagER:** Wird eine Bestellposition mit Lieferant und Preis eingelagert,
bucht ElagER in derselben Transaktion wie die Lagerbewegung **Wareneingang an
WE/RE-Verrechnung** (SKR03 1792 bzw. SKR04 3630; je Lagerbewegung genau eine
Buchung, per Trigger gesichert). Ohne Preis oder Firmendaten wird nur
eingelagert, mit Hinweis. Die Freigabe der Lieferantenrechnung verrechnet
die offenen Wareneingänge (**WE/RE an Verbindlichkeiten**), der Rest geht
auf den Aufwand; Teil- und Schlussrechnungen werden unterschieden. Ein
Wareneingang wird nur durch „Zurücknehmen“ (Gegenbuchung,
`elager_we_ruecknahme`, nur anfügen) oder „Ausgleichen“ mit Grund
aufgehoben. Die Liste „WE ohne Rechnung“ zeigt offene Eingänge mit Alter.
In der EÜR zählt erst die Zahlung. Kontenwahl und EÜR-Behandlung: **vom
Steuerberater prüfen**.

Diese Buchungen entstehen beim Einlagern unter dem Recht `bestand`, nicht
unter dem Buchhaltungsrecht `einstellungen` (siehe 4.2, L14).

**Ihre Angaben:** Wer lagert ein: [[…]]; Durchsicht „WE ohne Rechnung“:
[[wer, wie oft]]

### 2.7 Eigenbeleg, Einlagebeleg, privat bezahlte Ausgaben

**ElagER:**

- **Privat bezahlt:** Eingangsbeleg mit Zahlungsart „privat“; die Freigabe
  bucht Aufwand an Privateinlagen.
- **Eigenbeleg:** nur, wenn zu **einer** Ausgabe der Originalbeleg fehlt.
  Grund ist Pflicht. ElagER erzeugt ein PDF „Eigenbeleg“ mit Nummer `EB…`,
  Erstelldatum, Ersteller und Unterschriftszeile; die Freigabe warnt
  „Eigenbeleg – nur in Ausnahmefällen anerkannt“.
- **Einlagebeleg** (Sacheinlage): privat gekaufte Waren, die der Betrieb
  übernimmt; private Kaufbelege als Anhänge (je SHA-256, nie änderbar oder
  löschbar); eine Buchung Aufwand an Privateinlagen.
- Was das PDF zeigt, bleibt fest; bei einem Fehler wird der Beleg verworfen
  und neu erstellt.

**Ihre Angaben:**

- Eigenbelege werden ausgedruckt, unterschrieben und [[im Ordner … abgelegt /
  unterschrieben eingescannt und als Anhang nachgereicht]].
- Bewertung von Sacheinlagen: [[mit Steuerberatung abgestimmt am …]]

### 2.8 Manuelle Buchungen, Korrekturen und Storno

**ElagER:** Manuelle Buchungen (Privatentnahme, Privateinlage in Geld,
Geldtransit, Korrekturbuchung, frei) brauchen einen Text (höchstens 60
Zeichen), ein Belegdatum (nicht in der Zukunft, nicht in einem
festgeschriebenen Monat) und eine Bestätigung. Forderungen und
Verbindlichkeiten lassen sich nicht frei bebuchen. Eine Korrekturbuchung
braucht einen Bezug auf die korrigierte Buchung. Jede Buchung ist
unveränderbar; korrigiert wird nur durch Storno (gespiegelte Buchung mit
Verweis `Storno_Von_ID`). Buchungen aus Rechnungen und Eingangsbelegen
storniert man über ihren Beleg.

**Ihre Angaben:** Wer darf manuell buchen: [[…]]; Belege zu manuellen
Buchungen (z. B. Kontoauszug zur Privatentnahme) liegen [[…]].

### 2.9 Zeitgerechte Erfassung und Festschreibung

**Was zu beschreiben ist:** Wann Vorgänge erfasst werden und ab wann sie
endgültig sind. Die GoBD halten die Erfassung unbarer Vorgänge innerhalb von
zehn Tagen für unbedenklich (Rz. 47); Kasseneinnahmen und -ausgaben sind
täglich aufzuzeichnen (§ 146 Abs. 1 AO).

**ElagER:**

- Jede Buchung trägt **Belegdatum** und getrennt davon **Erfassungszeitpunkt
  und Benutzer** (`Erfasst_Am`, `Erfasst_Von`).
- **Festschreiben** je Monat (`elager_periode`): nur lückenlos vorwärts, nur
  abgelaufene Monate, nie zurücknehmbar (Trigger gegen Ändern und Löschen).
  Danach weist die Datenbank jede Buchung mit Datum in diesem Monat oder davor
  ab, auch per direktem SQL.
- **Art** einmalig: *von Hand* (Warnung bei offenen Monaten älter als zwei
  Monate) oder *automatisch* (der Server schreibt stündlich jeden Monat fest,
  dessen Frist abgelaufen ist, als Benutzer „ElageR (automatisch)“). Die
  Automatik beginnt erst nach der ersten Festschreibung von Hand und hält an
  einem Monat an, in dem noch Eingangsbelege im Status „neu“ oder
  Rechnungs-/Angebotsentwürfe liegen; den Grund zeigt die Oberfläche.
- **Verspätete Belege:** Automatische Buchungen (Freigabe, Zahlung, Storno,
  Wareneingang, bestätigter Bankumsatz)
  mit Datum in einem festgeschriebenen Monat bucht ElagER zum 1. des ersten
  offenen Monats; das Belegdatum bleibt am Beleg.
  Manuelle Buchungen in festgeschriebene Monate werden abgewiesen.
- Vor dem Festschreiben zeigt ElagER eine Zusammenfassung (Buchungen, Summe,
  offene Entwürfe und Belege). Über die KI-Schnittstelle kann nicht
  festgeschrieben werden.

**Ihre Angaben:**

- Erfassungsrhythmus: [[z. B. „Eingangsbelege wöchentlich, Zahlungen nach
  Kontoauszug spätestens am 10. des Folgemonats“]]
- Festschreibung: [[„monatlich bis zum … des Folgemonats“ / automatisch nach
  … Tagen]]
- Wer schreibt fest: [[…]]

### 2.10 Kasse

**ElagER:** „Kasse“ ist ein Zahlungskonto für Barzahlungen. ElagER führt
**kein Kassenbuch** mit täglichem Kassenbestand und Kassensturz und ist kein
elektronisches Aufzeichnungssystem mit TSE (**Lücke**).

**Ihre Angaben:** [[„Keine Bargeschäfte“ / „Barzahlungen selten; Kassenbuch
wird geführt in …; tägliche Aufzeichnung durch …“]]

### 2.11 Auswertungen und Übergabe an die Steuerberatung

**ElagER:**

- Journal, offene Posten, offene Verbindlichkeiten, Kontoblatt, Summen- und
  Saldenliste, EÜR nach Zuflussprinzip (als CSV herunterladbar), Ergebnis je
  Projekt. Alle sind als **interne Auswertung, keine Steuerberatung**
  gekennzeichnet. Die Zeilen der Anlage EÜR werden nur mit Bezeichnung
  geführt; die Zuordnung prüft die Steuerberatung.
- **DATEV-Export:** Buchungsstapel (EXTF) und Debitoren/Kreditoren je
  Wirtschaftsjahr; Buchungen in festgeschriebenen Monaten mit
  Festschreibekennzeichen 1. Das Format ist ohne vorliegende Spezifikation
  umgesetzt und muss vor der ersten Übergabe mit dem DATEV-Prüfprogramm bzw.
  von der Steuerberatung geprüft werden (**Lücke**, siehe 6).

**Ihre Angaben:**

- Übergabe an die Steuerberatung: [[monatlich / quartalsweise / jährlich;
  Weg: verschlüsselte Mail / Portal / USB-Stick]]
- Was übergeben wird: [[DATEV-Stapel, Stammdaten, EÜR-CSV, Belegdateien]]
- Erste DATEV-Übergabe geprüft am [[Datum]], Ergebnis [[…]] (Anlage A9)

---

## 3. Technische Systemdokumentation

### 3.1 Systemaufbau

**ElagER:** Ein Prozess `elager serve` stellt Web-Oberfläche, REST-API und
MCP-Schnittstelle bereit (Vorgabe nur `127.0.0.1:8484`; im Netz hinter einem
Reverse-Proxy mit HTTPS). Je Datenbank und Port läuft genau eine Instanz.
Arbeitsplätze greifen per Browser zu; das Programm `elager-cli` auf
Arbeitsplätzen hat keinen eigenen Datenbankzugang.

**Ihre Angaben:** [[Skizze oder Beschreibung: Server, Datenbank, Netz,
VPN, Proxy, Arbeitsplätze]] (Anlage A1)

### 3.2 Programmidentität und Änderungen an der Software

**Was zu beschreiben ist:** Welche Programmversion wann im Einsatz war
(GoBD Rz. 154).

**ElagER:** `elager --version` zeigt die Programmversion,
`elager db info` den Stand der Datenbank-Erweiterung (DDL-Version).
Jede Änderung der Software ist im öffentlichen Git-Repository und in
`Changelog.md` beschrieben; Releases sind mit `SHA256SUMS` versehen. Die
Datenbank-Erweiterung wird bei Updates nur nach vorn gehoben, nie
zurückgestuft.

**Ihre Angaben:** Versionsverlauf im Betrieb:

| Von | Bis | ElagER-Version | DDL | Installiert von | Bemerkung |
| --- | --- | --- | --- | --- | --- |
| [[TT.MM.JJJJ]] | | [[0.5.0]] | [[45]] | [[…]] | [[…]] |

### 3.3 Datenhaltung (buchhaltungsrelevante Tabellen)

**ElagER:**

| Tabelle | Inhalt |
| --- | --- |
| `elager_firma` | Betriebsdaten, versioniert nach „gültig ab“ |
| `elager_nummernkreis` | Nummernkreise je Art und Jahr |
| `elager_rechnung`, `elager_rechnungpos` | Ausgangsrechnungen und Stornorechnungen, Dateipfad und SHA-256 |
| `elager_rechnung_versand` | Versandprotokoll der Rechnungen |
| `elager_angebot…`, `kosten`, `kostenpos` | Angebote (EleLa-Tabellen plus Erweiterung) |
| `elager_bestellung`, `elager_bestellungpos`, `elager_bestellung_versand` | Bestellungen an Lieferanten |
| `elager_auftragsbestaetigung` (`_pos`, `_anhang`) | Auftragsbestätigungen von Lieferanten mit PDF (BLOB) und SHA-256 |
| `elager_beleg_bearbeiter` | Sachbearbeiter eines Belegs als unveränderliche Momentaufnahme |
| `elager_eingangsbeleg`, `elager_eingangsbeleg_anhang` | Eingangs-, Eigen- und Einlagebelege mit Datei (BLOB) und SHA-256 |
| `elager_eingang_mail` | Abrufprotokoll der Eingangsrechnungs-Mails |
| `elager_kreditor` | Kreditorennummern |
| `elager_buchung` | Buchungsjournal (mit Verweis auf die Lagerbewegung bei Wareneingängen) |
| `elager_we_ruecknahme` | zurückgenommene Wareneingänge |
| `elager_kontoauszug`, `elager_bankumsatz`, `elager_bankumsatz_teil` | eingelesene Kontoauszüge (Datei mit SHA-256), Umsätze und ihre Zuordnung |
| `elager_periode` | festgeschriebene Monate |
| `elager_konto`, `elager_konto_zuordnung` | Kontenrahmen und Kontenzuordnung |
| `elager_bankkonto` | eigene Bankkonten und Bankverbindungen von Adressen |
| `elager_datev` | DATEV-Einstellungen |
| `elager_benutzer`, `elager_rolle` | Benutzer und Rollen der Anmeldung |
| `elager_audit` | Änderungsprotokoll aller Tabellen der Erweiterung |
| `adr` | Adressen (EleLa) |

Beträge sind `DECIMAL(15,2)`, nie Gleitkomma. Ausführlich:
`docs/BUCHHALTUNG.md`, `docs/ANGEBOT-RECHNUNG.md`, `docs/DATENMODELL.md` im
Repository.

**Ihre Angaben:** Datenbankart und -ort: [[…]]

### 3.4 Unveränderbarkeit

**ElagER:** Die Sperren sind als Trigger in der Datenbank umgesetzt (auf
SQLite, PostgreSQL und MySQL/MariaDB, auch gegen `REPLACE` und, bei
PostgreSQL, `TRUNCATE`). Sie gelten also auch für Zugriffe am Programm vorbei.

| Objekt | Regel |
| --- | --- |
| Ausgestellte Rechnung und Positionen | keine Änderung, kein Löschen; nur Statuswechsel und Zahlungsangaben |
| Buchung (`elager_buchung`) | nie ändern, nie löschen; keine Buchung in festgeschriebene Monate; Betrag > 0 |
| Festschreibung (`elager_periode`) | nur einfügen, lückenlos vorwärts; nie zurücknehmen |
| Eingangsbeleg | Datei und Herkunft ab Erfassung fest; ab Freigabe alles fest; nie löschen |
| Anhänge zu Eigen-/Einlagebelegen | nur an neue Belege, nie ändern oder löschen |
| Versandprotokolle | nur anhängen |
| Kontoauszug (`elager_kontoauszug`) | Datei nie ändern oder löschen, nicht zweimal einlesen |
| Wareneingangsbuchung | je Lagerbewegung höchstens eine; Rücknahmen nur anfügen |
| Sachbearbeiter-Momentaufnahme | nie ändern oder löschen |
| Kreditorennummer | weder änderbar noch löschbar |
| Festschreibungsart | einmal gewählt, nicht mehr änderbar |

Beim Entfernen der Erweiterung (`elager db uninstall`, auch mit `--purge`)
bleiben die Buchhaltungstabellen **und ihre Sperr-Trigger** erhalten; entfernt
werden nur Stempel- und Protokoll-Trigger.

**Grenze (Lücke):** Wer Administratorrechte an der Datenbank hat, kann
Trigger technisch entfernen. Das lässt sich in keiner Datenbank-Anwendung
ausschließen; es ist organisatorisch zu regeln (wenige Personen mit
Datenbank-Administratorzugang, Sicherungen, die nicht nachträglich geändert
werden können, siehe 4.4).

**Ihre Angaben:** Wer hat Administratorzugang zur Datenbank: [[…]]

### 3.5 Dateien und Prüfsummen

**ElagER:**

- **Ausgangsrechnungen:** PDF/A-3 im Rechnungsordner (`[Dateien]
  Rechnungen` bzw. beim Server-Paket `invoices/` in der Ablage), Datei
  schreibgeschützt, SHA-256 in `elager_rechnung`. Geprüft wird die Prüfsumme
  beim Anzeigen, Herunterladen und Versenden.
- **Versendete Bestellungen:** ebenso unter `bestellungen/<Jahr>/`.
- **Eingangsbelege und Anhänge, Kontoauszüge, Auftragsbestätigungen:** in
  der Datenbank (BLOB) mit SHA-256.
- **Lücke:** Eine regelmäßige Gesamtprüfung aller Rechnungsdateien gegen ihre
  Prüfsummen gibt es nicht; Rechnungsordner und Datenbank müssen gemeinsam
  gesichert und zurückgespielt werden.

**Ihre Angaben:** Pfad des Rechnungsordners: [[…]]

### 3.6 Protokollierung

**ElagER:**

- **`elager_audit`:** jede Einfüge-, Änderungs- und Löschoperation auf den
  Tabellen mit installierter Erweiterung, mit Zeitpunkt, Benutzer, Tabelle,
  Zeilen-ID, Art der Operation und GUID der Zeile. Benutzer ist der in der
  Sitzung gesetzte Name (ElagER-Benutzer, bei Änderungen über die
  KI-Schnittstelle der eingestellte KI-Benutzer, sonst „extern“).
- **Lücke:** `elager_audit` speichert **nicht** die alten und neuen Werte,
  sondern nur, dass und wann sich eine Zeile geändert hat. Die Tabelle ist
  selbst nicht durch Trigger gesperrt und wird mit `db uninstall --purge`
  entfernt. Für die Buchhaltung ist das vertretbar, weil Rechnungen, Buchungen
  und freigegebene Belege ohnehin nicht geändert werden können; bei
  Stammdaten (Adressen, Kontenzuordnung) ist der frühere Stand nur aus der
  Datensicherung zu ermitteln.
- **Fachliche Protokolle:** Versandprotokolle, Abrufprotokoll der
  Eingangsmails, Erfassungs- und Freigabe-Zeitpunkt und -Benutzer am Beleg,
  Festschreibung mit Zeitpunkt und Benutzer.
- **Server-Log** (Pfad mit `--log`, sonst je Betriebssystem, unter Linux
  `~/.local/state/elager/`; beim Systemdienst zusätzlich das Journal des
  Dienstes): Start, Fehler, automatische Festschreibung, Mail-Abruf.

**Ihre Angaben:** Aufbewahrung des Server-Logs: [[…]]

### 3.7 Schnittstellen

**ElagER:**

- **Web-Oberfläche und REST-API** – Rechte wie in 4.2.
- **KI-Schnittstelle (MCP):** lesende Werkzeuge frei; Werkzeuge, die
  ausstellen, versenden, freigeben, buchen oder stornieren, nur mit
  ausdrücklicher Bestätigung (`confirm: true`), kein Werkzeug zum
  Festschreiben. Ohne Bestätigung laufen dagegen Entwürfe (Rechnung,
  Angebot, Bestellung), Stammdaten (Betrieb, Bankkonten, Adressen,
  Kontenimport) und das Einlagern (`receive_order`, bucht den Wareneingang,
  siehe 2.6.3). Mit `--ai-readonly`
  (bzw. `[Server] AiReadonly`) darf die KI nur lesen. Änderungen über die KI
  laufen unter einem eigenen Benutzernamen (Vorgabe „KI-Agent“).
- **E-Mail:** SMTP für den Versand, IMAP für Eingangsrechnungen und
  Auftragsbestätigungen. Passwörter stehen in der `elager.ini`, nie in der
  Datenbank.
- **KI-Server** (nur wenn eingerichtet): „Belege per KI lesen“ schickt Scans
  an den in Einstellungen → KI gewählten Server.
- **Kontoauszüge:** Datei-Upload (CAMT, MT940, PayPal-CSV), keine
  Verbindung zur Bank.
- **DATEV-Export** (Datei-Download).
- **EleLa:** ElagER teilt die Datenbank mit dem Programm EleLa. EleLa kennt
  die Buchhaltungstabellen nicht; sie sind durch Trigger geschützt.

**Ihre Angaben:** genutzte Schnittstellen und wer sie nutzt: [[…]]

---

## 4. Betriebsdokumentation

### 4.1 Installation, Updates, Änderungsmanagement

**ElagER:** Installation per Paket (deb/rpm, Windows-Installer) oder Archiv.
Updates heben die Datenbank-Erweiterung an; Releases tragen `SHA256SUMS`.
Vor jedem Update ist eine Datensicherung zu machen.

**Ihre Angaben:**

- Wer installiert Updates, nach welcher Prüfung: [[z. B. „Changelog lesen,
  Sicherung, Update, Stichprobe: Rechnung öffnen, Journal, EÜR“]]
- Testsystem: [[ja/nein]]
- Jedes Update wird in 3.2 eingetragen.

### 4.2 Benutzer, Rollen und Rechte

**ElagER:**

- Anmeldung mit eigenen Benutzern (`elager user add|passwd|list|disable|enable`
  oder Einstellungen → Benutzer); Kennwörter als argon2id-Hash; Sitzungen
  enden nach 12 Stunden ohne Anfrage, spätestens nach 7 Tagen.
- Rechte: `bestand`, `teile`, `bestellungen`, `projekte`, `drucken`,
  `einstellungen`, `benutzer`, `mail`. Lesen darf jede Rolle. Mitgelieferte
  Rollen: `admin`, `lager`, `entwickler`, `buchhaltung` (nur Bestellungen),
  `lesen`.
- **Buchhaltung und Verkauf** (Rechnungen, Eingangsbelege, Bankabgleich,
  Journal, EÜR, DATEV) brauchen das Recht `einstellungen` – zum Lesen **und**
  zum Schreiben. Ausnahme: Einlagern und Zurücknehmen eines Wareneingangs
  (Recht `bestand`) buchen WE/RE im Journal (siehe 2.6.3).
  **Lücke:** Es gibt keine Rolle, die die Buchhaltung nur lesen darf (z. B.
  für Steuerberatung oder Außenprüfung). Abhilfe siehe 4.6.
- Benutzer werden gesperrt, nicht gelöscht; ein gesperrter Benutzer verliert
  seine Sitzungen sofort.
- Ohne Benutzer und ohne Token im Netz kann jeder lesen und buchen; ElagER
  warnt im Log und in der Oberfläche. Für die Buchhaltung ist die Anmeldung
  Pflicht.

**Ihre Angaben:** Benutzerliste (Ausgabe von `elager user list`, Anlage A4):

| Benutzer | Person | Rolle | Seit | Gesperrt am |
| --- | --- | --- | --- | --- |
| [[…]] | [[…]] | [[…]] | [[…]] | |

Überprüfung der Berechtigungen: [[jährlich durch …]]

### 4.3 Zugriffsschutz und Netz

**ElagER:** ElagER ist für das eigene Netz gebaut: nicht direkt ins
Internet, im LAN mit HTTPS und Anmeldung, unterwegs per VPN. Token der
KI-Schnittstelle wie ein Kennwort behandeln. Einzelheiten: Handbuch,
Kapitel „Sicherer Betrieb“.

**Ihre Angaben:** [[Netz, Firewall, VPN, HTTPS-Zertifikat, Virenschutz,
Bildschirmsperre, Verschlüsselung der Datenträger]]

### 4.4 Datensicherung und Wiederherstellung

**Was zu beschreiben ist:** Was, wie oft, wohin, wie lange gesichert wird
und wie die Wiederherstellung geprüft ist (GoBD Rz. 103–106).

**ElagER:** Zu sichern sind **zum selben Zeitpunkt**: die Datenbank, der
Rechnungsordner (bzw. die ganze Ablage) und die Konfiguration (`elager.ini`,
`elela.ini`). Die Sicherung gehört auf ein anderes Gerät, eine Kopie außer
Haus. Die Rücksicherung ist regelmäßig zu üben: auf einem Testrechner
zurückspielen, ElagER mit `--readonly` starten, Stichproben (Rechnung mit PDF,
Journal, EÜR). Beispiele für SQLite, PostgreSQL und MySQL/MariaDB: Handbuch,
Kapitel „Löschen, Sichern, Updates“ → „Datensicherung“.

**Eingebaute Sicherung:** `elager db backup [<ordner>]` schreibt je Tabelle
eine CSV-Datei, das Schema, ein `MANIFEST` und `SHA256SUMS`, im laufenden
Betrieb und nur lesend; `elager db restore <ordner>` spielt sie in eine
**leere** Datenbank derselben Art zurück und prüft dabei Prüfsummen und
Zeilenzahlen. Die Sicherung umfasst nur die Datenbank: Rechnungsordner bzw.
Ablage und Konfiguration sind zusätzlich zu sichern (**Lücke L7**). Wohin
die Sicherung kommt, wie lange sie aufbewahrt und wie sie vor Änderung
geschützt wird, regelt der Betrieb (Beispiel mit Bareos: Handbuch, Seite
„Sicherung mit Bareos / Onesimus“).

**Ihre Angaben:**

| Was | Wie | Wie oft | Wohin | Aufbewahrung der Sicherungen | Verantwortlich |
| --- | --- | --- | --- | --- | --- |
| Datenbank | [[pg_dump / Kopie der SQLite-Datei / elager db backup]] | [[täglich]] | [[NAS …, Cloud …]] | [[…]] | [[…]] |
| Rechnungsordner, Ablage | [[…]] | [[…]] | [[…]] | [[…]] | [[…]] |
| Konfiguration | [[…]] | [[…]] | [[…]] | [[…]] | [[…]] |
| E-Mail-Postfach | [[…]] | [[…]] | [[…]] | [[…]] | [[…]] |

- Schutz der Sicherungen vor nachträglicher Änderung: [[z. B. Band/WORM,
  unveränderliche Snapshots, Offline-Kopie]]
- Rücksicherungstest: [[vierteljährlich]], Protokoll (Anlage A6)

### 4.5 Aufbewahrung und Löschung

**ElagER:** ElagER löscht keine Rechnungen, Buchungen oder Eingangsbelege;
auch `db uninstall --purge` lässt sie stehen. Eine Löschfunktion nach Ablauf
der Fristen gibt es nicht (**Lücke**: Löschung nach Fristablauf, etwa aus
Datenschutzgründen, ist bisher nicht vorgesehen; vor Ablauf der Fristen darf
ohnehin nicht gelöscht werden).

Die Daten müssen während der ganzen Frist **lesbar und maschinell
auswertbar** bleiben – auch nach einem Wechsel der Software. Bei einem
Systemwechsel sind ElagER (in der zuletzt genutzten Version) und die
Datenbank so aufzubewahren, dass sie sich wieder starten lassen, oder die
Daten vollständig in ein Nachfolgesystem zu übernehmen.

**Ihre Angaben:**

- Aufbewahrungsorte: elektronisch [[…]], Papier [[…]]
- Fristenübersicht für den Betrieb: [[Tabelle oder Verweis auf Anlage]]
- Vorgehen bei Systemwechsel oder Betriebsaufgabe: [[…]]

### 4.6 Datenzugriff der Finanzverwaltung (Z1, Z2, Z3)

**Was zu beschreiben ist:** Wie der Betrieb einer Außenprüfung Zugriff
gewährt (§ 147 Abs. 6 AO, GoBD Rz. 158 ff.).

**ElagER:**

- **Z1 (unmittelbarer Zugriff, nur lesend):** Die Prüferin bzw. der Prüfer
  sieht Journal, Kontoblätter, EÜR, Rechnungen und Belege in der
  Oberfläche. **Lücke:** Es gibt keine Rolle „nur Buchhaltung lesen“ (siehe
  4.2). Abhilfen: (a) eine Kopie aus der Datensicherung auf einem eigenen
  Rechner zurückspielen und ElagER dort mit `--readonly` starten – dann ist
  jedes Schreiben gesperrt; oder (b) Zugriff nur unter Aufsicht einer
  berechtigten Person.
- **Z2 (mittelbarer Zugriff):** Auswertungen nach Vorgabe der Prüfung durch
  den Betrieb in ElagER (Filter im Journal, Kontoblatt, Summen und Salden,
  EÜR). Umfang und Form des mittelbaren Zugriffs nach den geänderten GoBD:
  **vom Steuerberater prüfen**.
- **Z3 (Datenüberlassung):** ElagER liefert den DATEV-Buchungsstapel, die
  Debitoren/Kreditoren, die EÜR als CSV und jede Beleg-Datei einzeln
  (Rechnungs-PDF mit XML, Eingangsbeleg im Empfangsformat, eingelesener
  Kontoauszug). `elager db backup` liefert alle Tabellen als CSV mit
  Schema.
  **Lücke:** Einen Export nach dem „Beschreibungsstandard für die
  Datenüberlassung“ (mit `index.xml`) und einen Gesamtexport aller Belege
  mit Verzeichnis gibt es nicht; das Paket stellt der Betrieb (mit der
  Steuerberatung) zusammen.

**Ihre Angaben:** Ansprechpartner bei einer Prüfung: [[…]]; vorbereitetes
Prüferpaket: [[ja/nein, Inhalt, Ablage]]

### 4.7 Störungen und Notfall

**Ihre Angaben:** [[Was tun bei Ausfall von Server, Datenbank, Postfach;
wer wird informiert; wie werden in der Zwischenzeit Belege gesammelt;
Rücksicherung nach 4.4]]

---

## 5. Internes Kontrollsystem (IKS)

**Was zu beschreiben ist:** Kontrollen, die Vollständigkeit, Richtigkeit,
Zeitgerechtheit und Unveränderbarkeit sichern, und wie ihre Durchführung
nachgewiesen wird (GoBD Rz. 100–102).

**In ElagER eingebaute Kontrollen**

| Kontrolle | Wirkung |
| --- | --- |
| Pflichtangaben-Prüfung beim Ausstellen | keine Rechnung ohne vollständige Angaben und vollständige Kontenzuordnung |
| Kleinunternehmer-Grenzen | Warnung ab 80 %, kein Ausstellen über der Grenze des laufenden Jahres |
| Prüfziffern von USt-IdNr. und IBAN | Tippfehler werden abgewiesen |
| Sicherheitsabfragen | Ausstellen, Freigeben, Zahlungen, Storno, Festschreiben nur nach Bestätigung |
| Doppelte Lieferantenrechnung | dieselbe Rechnungsnummer eines Lieferanten wird nicht zweimal freigegeben |
| IBAN-Abgleich bei Eingangsbelegen | Warnung, wenn die IBAN der Rechnung nicht die hinterlegte des Lieferanten ist (Schutz vor gefälschten Rechnungen) |
| Summenprüfung | Netto und Steuer je Satz müssen den Bruttobetrag ergeben |
| Lückenlose Nummernkreise | Nummer in derselben Transaktion wie der Beleg |
| Unveränderbarkeit per Trigger | siehe 3.4 |
| SHA-256 der Dateien | Veränderung von Rechnungs-PDFs wird beim Abruf erkannt |
| Festschreibung | keine Buchung in abgeschlossene Monate |
| Rechte und Anmeldung | Buchhaltung nur mit Recht `einstellungen` (Ausnahme Wareneingang, siehe 4.2) |
| KI nur mit Bestätigung | buchende, ausstellende, freigebende und versendende KI-Werkzeuge nur mit `confirm: true`, nie Festschreiben |
| Bankabgleich | Kontoauszug nicht doppelt einlesbar, Duplikate gemeldet, Buchung nur nach Bestätigung, Saldenabgleich gegen das Journal |
| WE/RE-Verrechnung | Wareneingang ohne Rechnung bleibt sichtbar offen (Liste mit Alter), doppelte Buchung je Lagerbewegung abgewiesen |

**Organisatorische Kontrollen des Betriebs**

| Kontrolle | Wer | Wie oft | Nachweis |
| --- | --- | --- | --- |
| Postfach „Mails zum Prüfen“ abarbeiten | [[…]] | [[wöchentlich]] | [[…]] |
| Eingangsbelege im Status „neu“ prüfen und freigeben | [[…]] | [[…]] | [[…]] |
| Kontoauszüge einlesen, offene Umsätze abarbeiten, Saldenabgleich (je Monatsende) | [[…]] | [[monatlich]] | [[Saldenabgleich ohne Differenz, abgezeichnet]] |
| Liste „WE ohne Rechnung“ durchsehen | [[…]] | [[monatlich]] | [[…]] |
| Abstimmung PayPal, Kasse | [[…]] | [[…]] | [[…]] |
| Offene Posten und Verbindlichkeiten durchsehen | [[…]] | [[…]] | [[…]] |
| Festschreiben | [[…]] | [[…]] | Liste der Perioden in ElagER |
| Benutzer und Rollen überprüfen | [[…]] | [[jährlich]] | [[Ausgabe `elager user list`]] |
| Rücksicherungstest | [[…]] | [[vierteljährlich]] | Protokoll (Anlage A6) |
| Stichprobe Rechnungs-PDF öffnen (Prüfsumme) | [[…]] | [[…]] | [[…]] |
| Verfahrensdokumentation durchsehen | [[…]] | [[jährlich und bei jedem Update]] | Änderungshistorie |

---

## 6. Lücken und organisatorische Regelungen

Was ElagER (Stand 19.12.2026, `development`) nicht oder nicht vollständig
leistet. Jede Zeile braucht eine Regelung des Betriebs.

| Nr. | Lücke | Regelung des Betriebs |
| --- | --- | --- |
| L1 | Keine Rolle, die die Buchhaltung nur lesen darf; Lesen und Schreiben brauchen beide `einstellungen` | [[z. B. Prüferzugang auf `--readonly`-Kopie, 4.6]] |
| L2 | Kein Export nach dem Beschreibungsstandard (`index.xml`), kein Gesamtexport aller Belege | [[Prüferpaket mit Steuerberatung]] |
| L3 | Kein Kassenbuch mit täglicher Kassenführung, keine TSE | [[keine Bargeschäfte / Kassenbuch in …]] |
| L4 | `elager_audit` ohne alte/neue Werte, selbst nicht gesperrt, entfällt bei `db uninstall --purge` | [[Sicherungen aufbewahren; Erweiterung nicht entfernen]] |
| L5 | Datenbank-Administrator kann Trigger entfernen | [[Admin-Zugang beschränken, unveränderbare Sicherungen]] |
| L6 | Rechnungs-PDFs liegen als Dateien außerhalb der Datenbank; keine regelmäßige Gesamtprüfung der Prüfsummen | [[gemeinsame Sicherung, Stichproben]] |
| L7 | `elager db backup` sichert nur die Datenbank, nicht Rechnungsordner/Ablage und Konfiguration; Aufbewahrung und Schutz der Sicherungen regelt ElagER nicht | [[Sicherungskonzept 4.4]] |
| L8 | E-Mails selbst (Text, Kopfzeilen) werden nicht in ElagER archiviert, nur Anhänge als Belege | [[Mailarchiv/Postfach aufbewahren]] |
| L9 | Keine Sichtdarstellung reiner XRechnung-XML | [[Viewer bereithalten]] |
| L10 | Ersetzendes Scannen: Scanvorgang und Vernichtung der Papierbelege nicht geregelt | [[Original aufbewahren oder Scan-Verfahrensdokumentation]] |
| L11 | Keine Löschfunktion nach Fristablauf | [[Löschkonzept, frühestens nach Fristende]] |
| L12 | Regelbesteuerung: keine Vorsteuerbuchung (Eingangsbelege werden abgewiesen), keine USt-Voranmeldung | [[entfällt bei § 19 UStG / anderes Verfahren]] |
| L13 | Keine Bilanz, kein Jahresabschluss, keine Anlagenbuchhaltung/AfA, kein Lohn | [[Steuerberatung / andere Software]] |
| L14 | Einlagern (Recht `bestand`) bucht Wareneingang an WE/RE im Journal, ohne Buchhaltungsrecht und über die KI ohne Bestätigung | [[wer einlagern darf; Durchsicht „WE ohne Rechnung“, 5]] |
| L15 | DATEV-Format ohne Spezifikation umgesetzt, Import noch nicht geprüft | [[Prüfung durch Steuerberatung, Anlage A9]] |
| L16 | Zeilen der Anlage EÜR nur nach Bezeichnung; Kontennummern einzelner Buchungsfälle „Steuerberater prüft“ | [[Abstimmung mit Steuerberatung, Anlage A3]] |
| L17 | Zeitstempel kommen von der Uhr von Server und Datenbank | [[Zeitsynchronisation (NTP) auf beiden]] |
| L18 | Direkter Zugriff auf die Datenbank (EleLa, Datenbankwerkzeuge) umgeht die Rechteprüfung von ElagER (die Sperr-Trigger gelten weiter) | [[Datenbank-Zugangsdaten nur für …]] |
| L19 | Keine Ausstellung von XRechnung für öffentliche Auftraggeber | [[entfällt / anderes Verfahren]] |
| L20 | „Belege per KI lesen“ (falls eingeschaltet) schickt Scans an einen KI-Server; dessen Ergebnis ist nur ein Vorschlag | [[ausgeschaltet / nur lokaler Server …; Belege werden immer vom Menschen geprüft]] |

---

## 7. Mitgeltende Unterlagen – Anlagen-Checkliste

| Nr. | Anlage | Vorhanden | Stand |
| --- | --- | --- | --- |
| A1 | Systemskizze (Server, Datenbank, Netz, Arbeitsplätze) | [[ ]] | [[…]] |
| A2 | Bildschirmfotos Einstellungen → Betrieb (Betriebsdaten, aktuelle Version, Kleinunternehmer, Festschreibungsart) | [[ ]] | [[…]] |
| A3 | Kontenzuordnung (Bildschirmfoto oder CSV), abgestimmt mit der Steuerberatung | [[ ]] | [[…]] |
| A4 | Benutzer- und Rollenliste (`elager user list`, Rollen mit Rechten) | [[ ]] | [[…]] |
| A5 | Nachweis der Datensicherung (Sicherungsplan, Protokoll der letzten Läufe) | [[ ]] | [[…]] |
| A6 | Protokoll des letzten Rücksicherungstests (Datum, Sicherung, Stichproben, Ergebnis, Unterschrift) | [[ ]] | [[…]] |
| A7 | Versionsnachweis: `elager --version`, `elager db info` | [[ ]] | [[…]] |
| A8 | Scan-Verfahrensdokumentation (nur bei ersetzendem Scannen) | [[ ]] | [[…]] |
| A9 | Prüfergebnis des ersten DATEV-Imports | [[ ]] | [[…]] |
| A10 | Bildschirmfoto Mailkonto „Eingangsrechnungen“ (ohne Passwort) | [[ ]] | [[…]] |
| A11 | Liste der festgeschriebenen Perioden (Verkauf → Buchhaltung → Perioden) | [[ ]] | [[…]] |
| A14 | Saldenabgleich der Bankkonten zum Jahresende (Bankabgleich) | [[ ]] | [[…]] |
| A12 | Kassenbuch-Regelung (falls Bargeschäfte) | [[ ]] | [[…]] |
| A13 | ElagER-Dokumentation der eingesetzten Version: `docs/BUCHHALTUNG.md`, `docs/ANGEBOT-RECHNUNG.md`, `Changelog.md`, Handbuch | [[ ]] | [[…]] |

Vorlage für das Rücksicherungsprotokoll (A6):

| Datum | Durchgeführt von | Sicherung vom | Zielrechner | Stichproben (Rechnung + PDF, Journal, EÜR, Eingangsbeleg) | Ergebnis | Unterschrift |
| --- | --- | --- | --- | --- | --- | --- |
| [[…]] | [[…]] | [[…]] | [[…]] | [[…]] | [[in Ordnung / Mängel: …]] | |

---

## 8. Glossar

| Begriff | Bedeutung |
| --- | --- |
| Belegdatum | Datum des Belegs; bei verspäteten automatischen Buchungen weicht das Buchungsdatum davon ab |
| DDL-Version | Stand der Datenbank-Erweiterung von ElagER |
| Eigenbeleg | vom Betrieb selbst erstellter Ersatzbeleg für einen fehlenden Originalbeleg |
| Einlagebeleg | Beleg über eine Sacheinlage aus dem Privatvermögen |
| EÜR | Einnahmen-Überschuss-Rechnung nach § 4 Abs. 3 EStG |
| Festschreibung | endgültiger Abschluss eines Monats; danach keine Buchungen mit Datum darin |
| GoBD | Grundsätze zur ordnungsmäßigen Führung und Aufbewahrung von Büchern, Aufzeichnungen und Unterlagen in elektronischer Form sowie zum Datenzugriff |
| IKS | internes Kontrollsystem |
| SHA-256 | Prüfsumme; ändert sich, sobald sich ein Byte der Datei ändert |
| Storno | Gegenbuchung bzw. Stornorechnung, die einen Vorgang aufhebt, ohne ihn zu löschen |
| Trigger | Regel in der Datenbank, die bei jedem Schreibzugriff greift, auch am Programm vorbei |
| WE/RE-Verrechnung | Zwischenkonto für Ware, die eingelagert, aber noch nicht berechnet ist |
| Z1/Z2/Z3 | unmittelbarer Zugriff, mittelbarer Zugriff, Datenüberlassung (§ 147 Abs. 6 AO) |
| ZUGFeRD / Factur-X / XRechnung | Formate der E-Rechnung nach EN 16931 |

---

## 9. Quellen

Abgerufen im Dezember 2026. Wörtliche Zitate sind gekennzeichnet; alles
andere ist zusammengefasst.

1. BMF-Schreiben vom 28.11.2019, GoBD, IV A 4 – S 0316/19/10003 :001;
   Abschrift des Bayerischen Landesamts für Steuern:
   <https://www.lfst.bayern.de/fileadmin/RESSOURCEN/INFORMATIONEN/Steuerinfos/Weitere_Themen/Aussenpruefung/2019-11-28-GoBD-1.pdf>.
   Rz. 153: die Verfahrensdokumentation „besteht in der Regel aus einer
   allgemeinen Beschreibung, einer Anwenderdokumentation, einer technischen
   Systemdokumentation und einer Betriebsdokumentation“.
2. BMF-Schreiben vom 11.03.2024, erste Änderung der GoBD (Datenzugriff,
   anzuwenden ab 01.04.2024):
   <https://www.lfst.bayern.de/fileadmin/RESSOURCEN/INFORMATIONEN/Steuerinfos/Weitere_Themen/Aussenpruefung/2024-03-11-aenderung-gobd.pdf>;
   Zusammenfassung bei DATEV:
   <https://www.datev.de/web/de/berufsgruppenuebergreifend/gesetzliche-themen/gobd/aenderung-vom-11-maerz-2024>.
3. BMF-Schreiben vom 14.07.2025, zweite Änderung der GoBD (E-Rechnungen):
   <https://www.bundesfinanzministerium.de/Content/DE/Downloads/BMF_Schreiben/Weitere_Steuerthemen/Abgabenordnung/2025-07-14-GoBD-2-aenderung.html>;
   Zusammenfassung bei KPMG (07/2025):
   <https://kpmg.com/de/de/themen/2025/07/bmf-gobd-zweite-aenderung.html>.
   Rz. 131: eingehende elektronische Unterlagen müssen „in dem Format
   aufbewahrt werden, in dem sie empfangen wurden“ (Randnummer und Wortlaut:
   **vom Steuerberater prüfen**).
4. § 146 AO: <https://www.gesetze-im-internet.de/ao_1977/__146.html> –
   Abs. 4: Aufzeichnungen dürfen „nicht in einer Weise verändert werden,
   dass der ursprüngliche Inhalt nicht mehr feststellbar ist“.
5. § 147 AO: <https://www.gesetze-im-internet.de/ao_1977/__147.html>.
6. Art. 97 § 19a EGAO (Übergang der Aufbewahrungsfristen):
   <https://www.gesetze-im-internet.de/aoeg_1977/art_97__19a.html>.
7. § 14b UStG: <https://www.gesetze-im-internet.de/ustg_1980/__14b.html>.
8. Viertes Bürokratieentlastungsgesetz, BGBl. 2024 I Nr. 323 vom
   29.10.2024; Überblick bei Haufe:
   <https://www.haufe.de/steuern/gesetzgebung-politik/viertes-buerokratieentlastungsgesetz_168_613390.html>.
9. BStBK und DStV, „Muster-Verfahrensdokumentation zum ersetzenden
   Scannen“, Version 2.0, Stand 29.11.2019:
   <https://dstv.de/download/zu-tb-140-15-we-musterverfahrensdokumentation-geschuetzt>.
10. AWV, „Muster-Verfahrensdokumentation zur Belegablage“, Version 1.0,
    Stand 19.10.2015: <https://www.awv-net.de/cms/front_content.php?idcat=286>.
11. AWV, „GoBD – Ein Praxisleitfaden“, Version 2.2, Dezember 2023:
    <https://awv-net.de/fileadmin/user_upload/Publikationen/34231-w_GoBD_Praxisleitfaden/34231-w_GoBD-Praxisleitfaden_2.2.pdf>.
12. E-Rechnung: BMF-Schreiben vom 15.10.2024 und vom 15.10.2025; Überblick
    bei der IHK Region Stuttgart:
    <https://www.ihk.de/stuttgart/fuer-unternehmen/recht-und-steuern/steuerrecht/steuermeldungen/e-rechnungen>
    und beim ZDH:
    <https://www.zdh.de/ueber-uns/fachbereich-steuern-und-finanzen/umsatzsteuer/zweites-bmf-schreiben-zur-verpflichtenden-e-rechnung/>.
13. BMF, „Ergänzende Informationen zur Datenträgerüberlassung“, Stand
    28.11.2019 (Beschreibungsstandard, Verweis aus GoBD Rz. 178).
14. ElagER-Dokumentation: `docs/BUCHHALTUNG.md`, `docs/ANGEBOT-RECHNUNG.md`,
    `docs/DATENMODELL.md`, Handbuch unter `site/content/handbuch/`.

---

## 10. Freigabe

Diese Verfahrensdokumentation wurde erstellt und geprüft. Sie gilt ab dem
unten genannten Datum bis zur nächsten Fassung.

| Rolle | Name | Datum | Unterschrift |
| --- | --- | --- | --- |
| Inhaber / Geschäftsführung | [[…]] | [[…]] | |
| Erstellt von | [[…]] | [[…]] | |
| Zur Kenntnis: Steuerberatung | [[…]] | [[…]] | |
