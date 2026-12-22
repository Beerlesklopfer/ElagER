# Verfahrensdokumentation nach GoBD – Vorlage für Betriebe mit ElagER

> **Vorlage, keine Steuer- oder Rechtsberatung.** Diese Vorlage beschreibt,
> was ElagER technisch tut, und lässt Platz für das, was nur Sie selbst
> beschreiben können. Ob Ihre fertige Verfahrensdokumentation für Ihren
> Betrieb ausreicht, klären Sie bitte mit Ihrer Steuerberatung. Die Vorlage
> ist kein Zertifikat und keine Bestätigung der GoBD-Konformität.

Stand der Vorlage: 22.12.2026, beschreibt ElagER 0.5 (Release 0.5.0 vom
21.12.2026 und Entwicklungszweig `development` bis 22.12.2026,
Datenbank-Erweiterung DDL v53). Was sich gegenüber der Fassung vom
19.12.2026 (DDL v45) geändert hat, steht in
[„Was seit der letzten Fassung dazukam“](#was-seit-der-letzten-fassung-dazukam).
Rechtsstand: siehe [Abschnitt 9 „Quellen“](#9-quellen).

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
22.12.2026 (DDL v53). Ältere Versionen haben manche Funktionen noch nicht
(z. B. Bankabgleich, WE/RE-Verrechnung, `elager db backup`, Anlagenverzeichnis,
Vorkasse, Auftragsbestätigungen an Kunden); das Release 0.5.0 vom 21.12.2026
hat noch keine Händler-Schnittstellen und kein Exportprotokoll der
Inventurliste (DDL v51). Mit `elager --version`, `elager db info` und
`Changelog.md` prüfen und die Absätze anpassen.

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

### Was seit der letzten Fassung dazukam

Für Betriebe, die ihre Verfahrensdokumentation aus der Fassung vom
19.12.2026 erstellt haben: diese Abschnitte sind neu oder geändert. Jede
Zeile, die Sie nutzen, gehört als eigene Zeile in Ihre
[Änderungshistorie](#änderungshistorie).

| Vorlage vom | DDL | Abschnitt | Änderung |
| --- | --- | --- | --- |
| 19.12.2026 | v45 | alle | Erstfassung |
| 22.12.2026 | v48 | 2.1, 3.3, 3.4 | Kontenrahmen-Verwaltung: Konten umbenennen, eigene Konten, deaktivieren statt löschen, Abgleich mit der Vorlage, CSV-Export und -Import, Kennzeichen „Steuerberater prüft“ |
| 22.12.2026 | v49 | 1.5, 2.5.1, 3.3, 3.4, 5 | Vorkasse an Lieferanten als geleistete Anzahlung, Verrechnung bei der Freigabe, Storno |
| 22.12.2026 | v50 | 1.5, 2.2, 2.4.1, 3.3–3.5, 5, L23 | Auftragsbestätigungen an Kunden (`AB…`) mit PDF, Versandprotokoll und Materialreservierung |
| 22.12.2026 | v47, v51 | 1.1, 1.5, 2.12, 3.3–3.5, 5, L13, A15 | Anlagenverzeichnis, AfA („digitales Wirtschaftsgut, 1 Jahr“), Anlagenabgänge (Verkauf, Verschrottung, Verlust/Defekt, Entnahme) |
| 22.12.2026 | v52 | 1.5, 2.13, 3.3, 3.5, 3.6, 4.4, 4.6, 5, L24, A16 | Inventurliste als Nachweis (CSV, XLSX, PDF, JSON) mit Exportprotokoll und SHA-256 |
| 22.12.2026 | – | 4.4 | Sicherungskopien der `elager.ini` außerhalb der DocRoot |
| 22.12.2026 | – | 1.6, 2.6, 3.7, 3.8, 5, L20, L21, A17 | KI: „KI fragen“ im Kamerafenster (auch Claude API von Anthropic), Chatverlauf in eigener Datei, „Belege per KI lesen“ auch über Claude |
| 22.12.2026 | – | 1.6, 3.8, L22 | Händler-Schnittstellen DigiKey und Mouser (Preis- und Produktabfrage) |
| 22.12.2026 | – | 3.7, L7, L14 | Lücken nachgeführt: Sicherung ohne Ablage, KI-Werkzeuge ohne Bestätigung |
| 22.12.2026 | v53 | 2.6, 2.6.4, 2.7, 3.3–3.7, 4.6, 5 | Nachweise an freigegebenen Belegen nachreichen (N1, N2 … mit SHA-256, nur anfügen, nie ersetzen oder löschen, falsche nur als ungültig markieren) |
| 22.12.2026 | – | 2.6.3, 3.7, 4.2, 5, L14 | Lücke L14 geschlossen: KI schreibt Entwürfe, Betriebsdaten, eigene Bankkonten, Adressen, Lieferantenangebote und das Einlagern nur mit Bestätigung (sonst Vorschau); Einlagern mit WE/RE-Buchung über die KI braucht bei genanntem Benutzer das Recht `einstellungen` |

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
| 1.0 | [[TT.MM.JJJJ]] | [[Name]] | alle | Erstfassung aus der ElagER-Vorlage vom 22.12.2026 | Einführung ElagER |
| [[1.1]] | [[…]] | [[…]] | [[…]] | [[z. B. Update auf ElagER x.y, neue Rolle, neuer Sicherungsort]] | [[…]] |

---

## 1. Allgemeine Beschreibung

### 1.1 Zweck und Geltungsbereich

**Was zu beschreiben ist:** Welche Bücher und Aufzeichnungen diese
Dokumentation abdeckt, ab wann, und was ausdrücklich nicht.

**ElagER:** Diese Verfahrensdokumentation beschreibt die Erstellung von
Auftragsbestätigungen und Ausgangsrechnungen, die Erfassung von
Eingangsbelegen und Vorkasse, das Buchungsjournal, das Anlagenverzeichnis mit
AfA und Abgängen, die Einnahmen-Überschuss-Rechnung, die Inventurliste als
Nachweis, die Aufbewahrung der Belege und die Übergabe an die Steuerberatung
mit der Software ElagER. ElagER ist freie
Software (AGPL-3.0) für Lager, Projekte, Verkauf und Finanzbuchhaltung
kleiner Betriebe; Quelltext und Änderungsprotokoll sind öffentlich
(<https://github.com/Beerlesklopfer/ElageR>).

Nicht von ElagER abgedeckt und daher **nicht** Gegenstand der
ElagER-Abschnitte (siehe [Abschnitt 6](#6-lücken-und-organisatorische-regelungen)):
Bilanz und Jahresabschluss, Lohn, Anlagenbuchhaltung über das einfache
Anlagenverzeichnis hinaus (ElagER kennt nur die AfA-Art „digitales
Wirtschaftsgut, Nutzungsdauer 1 Jahr“, keine lineare AfA),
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
Verkauf:  Angebot AN… ─► Auftragsbestätigung AB… (bucht nichts, reserviert
          Material) ─► Rechnung aus der AB

Ausgang:  Entwurf ─► Ausstellen (Nummer RE…, PDF/A-3 + XML, SHA-256, Buchung)
          ─► Versand per E-Mail (Protokoll) ─► Zahlung erfassen (Buchung)
          ─► ggf. Stornorechnung GS… (Gegenbuchung)

Eingang:  E-Mail-Anhang (IMAP) / Upload / Foto / E-Rechnung
          ─► Eingangsbeleg EB… Status „neu“ (Datei + SHA-256 in der Datenbank)
          ─► Prüfung ─► Freigabe (Buchung, Beleg gesperrt)
          ─► Zahlung erfassen (Buchung) ─► ggf. Storno (Gegenbuchung)

Vorkasse: Zahlung vor der Rechnung ─► Buchung Geleistete Anzahlungen an Bank
          ─► Freigabe der Lieferantenrechnung verrechnet die Anzahlung

Lager:    Einlagern einer Bestellung ─► Buchung Wareneingang an WE/RE
          ─► Freigabe der Lieferantenrechnung verrechnet WE/RE
          Inventurliste (CSV/XLSX/PDF/JSON) ─► Exportprotokoll mit SHA-256

Anlagen:  Freigabe eines Belegs als „Anlagevermögen“ ─► Anlagenverzeichnis
          ─► „AfA buchen“ je Geschäftsjahr ─► ggf. Abgang (Buchung)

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
| KI-Server (*optional*) | [[lokaler Server … / Claude API (Anthropic) / keiner]] | „KI fragen“, „Belege per KI lesen“, siehe 3.8 | [[eigenes Netz / Anbieter …]] |
| Händler-Schnittstellen (*optional*) | [[DigiKey / Mouser / keine]] | Preis- und Produktabfrage, siehe 3.8 | extern |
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
  DATEV-Kontenrahmen. Konten werden beim Einrichten angelegt.
- **Kontenrahmen-Verwaltung** (Einstellungen → Kontenrahmen, Recht
  `einstellungen`): Bezeichnung, Typ, EÜR-Zeile und das Kennzeichen
  „Steuerberater prüft“ eines Kontos sind änderbar; Buchungen speichern nur
  die Kontonummer und bleiben unverändert. Den Typ eines bebuchten Kontos
  ändert ElagER nur nach Rückfrage. Eigene Konten (Herkunft „eigen“) lassen
  sich anlegen. Konten werden **deaktiviert statt gelöscht** (gesperrt für
  neue Buchungen und Zuordnungen, in Auswertungen weiter sichtbar); löschen
  lässt sich nur ein eigenes, nie bebuchtes Konto. Ein Abgleich mit der
  mitgelieferten Vorlage zeigt erst eine Vorschau und behält eigene
  Änderungen; CSV-Export und -Import (mit Vorschau) sind möglich. Jede
  Änderung steht im Änderungsprotokoll.
- **Kontenzuordnung** (`elager_konto_zuordnung`, Einstellungen →
  Kontenrahmen): welcher Buchungsfall auf
  welches Konto bucht (Erlöse, Forderungen, Bank, Kasse, PayPal, Aufwandsarten,
  Privat, Anlagevermögen, AfA, geleistete Anzahlungen …). Jede Buchung
  speichert die Kontonummern als Schnappschuss; eine spätere Änderung der
  Zuordnung ändert keine bestehende Buchung. Eine Zuordnung auf ein
  deaktiviertes Konto oder eines mit unpassendem Typ wird abgelehnt.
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
- Eigene Konten und Änderungen gegenüber der Vorlage: [[keine / Liste bzw.
  CSV-Export vom …, abgestimmt mit …]]; wer den Kontenrahmen ändern darf:
  [[…]]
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
| `AB` | Auftragsbestätigung an Kunden | Bestätigen (Entwürfe haben keine Nummer) | `AB2026-0001` |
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

#### 2.4.1 Auftragsbestätigungen an Kunden

**ElagER:** Verkauf → Auftragsbestätigungen. Eine Auftragsbestätigung (AB)
an einen Kunden entsteht frei, aus einem Projekt oder mit einem Klick aus
einem abgeschlossenen Angebot. Der **Entwurf** ist änderbar und hat keine
Nummer. **Bestätigen** vergibt die Nummer `AB…` aus dem lückenlosen
Nummernkreis, übernimmt die heutigen Steuersätze und den Sachbearbeiter,
erzeugt das PDF unter `auftragsbestaetigungen/<Jahr>/<Nummer>.pdf` mit
SHA-256 und setzt ein offenes Angebot auf „angenommen“. Danach ist die AB
gesperrt, auch per direktem SQL; ein geänderter Auftrag ist eine neue AB.
Abweichungen vom Angebot (Menge, Preis, Ersatzartikel, neue oder entfallene
Positionen) markiert ElagER in Oberfläche und PDF. Versand per E-Mail mit
Versandprotokoll wie bei Angeboten (`elager_kundenab_versand`).

Eine AB **bucht nichts** im Journal. Sie reserviert beim Bestätigen das
Material in einer eigenen Tabelle (keine Lagerbuchung); Rechnung und Storno
lösen die Reservierung. Aus der AB entsteht ein Rechnungsentwurf mit Bezug
„Auftragsbestätigung AB…“; die AB steht dann auf „berechnet“. Eine auf der
AB genannte **Anzahlung** wird derzeit nicht gesondert berechnet: die
Schlussrechnung zieht sie als Minusposition ab (Übergangslösung bis zur
Anzahlungsrechnung, **Lücke L23**; Behandlung: **vom Steuerberater prüfen**).

**Ihre Angaben:** Werden Auftragsbestätigungen geschrieben: [[ja / nein]];
wer bestätigt: [[…]]; Anzahlungen von Kunden: [[keine / wie berechnet und
gebucht …]]

### 2.5 Zahlungseingänge und Zahlungsausgänge

**ElagER:** „Zahlung erfassen“ (Datum nicht in der Zukunft, Betrag, eigenes
Konto: Bank, Kasse oder PayPal; optional Skonto und Gebühr) erzeugt
Buchungen im Journal. Teil- und Überzahlungen sind möglich; eine falsche
Zahlung wird durch „Zahlung stornieren“ gegengebucht, nie geändert.
Erstattungen von Guthaben sind eigene Zahlungsbuchungen. Der Status einer
Rechnung bzw. eines Eingangsbelegs (offen, teilweise bezahlt, bezahlt,
Guthaben) ergibt sich aus dem Saldo der Buchungen. Die Zahlung eines
Eingangsbelegs darf vor dessen Belegdatum liegen (Vorkasse, siehe 2.5.1).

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

#### 2.5.1 Vorkasse an Lieferanten (geleistete Anzahlungen)

**ElagER:** Eine Zahlung an einen Lieferanten **vor** dessen Rechnung wird
als geleistete Anzahlung erfasst (an der Bestellung, am neuen Eingangsbeleg,
im Bankabgleich oder über die KI-Schnittstelle mit Bestätigung). Sie bucht am
Zahltag *Geleistete Anzahlungen an Bank/Kasse/PayPal* bzw. *an
Privateinlagen* (Buchungsfall `anzahlung`, Vorgabe SKR03 1510 / SKR04 1180;
**vom Steuerberater prüfen**) und steht in `elager_vorkasse` mit Bezug auf
Bestellung, Bestellschein `BE…`, Auftragsnummer des Lieferanten oder
Eingangsbeleg. Betrag, Tag, Konto und Lieferant sind ab der Erfassung durch
Trigger gesperrt; gelöscht wird nichts.

- **Verrechnung:** Die Freigabe einer Rechnung desselben Lieferanten, die
  die Bestellung oder Auftragsnummer nennt, bucht *Verbindlichkeiten an
  Geleistete Anzahlungen* zum Freigabedatum (`elager_vorkasse_verrechnung`).
  Freigabeplan und Sicherheitsabfrage zeigen das; welche Vorkasse verrechnet
  wird, wählt der Mensch. Ein Beleg nimmt höchstens seinen Bruttobetrag, der
  Rest bleibt offen. Der Status (offen, teilweise, verrechnet, storniert)
  wird aus den Zeilen abgeleitet, nie gespeichert.
- **Storno:** Vorkasse stornieren spiegelt Verrechnung, Zahlung und Gebühr;
  Storno oder Verwerfen des Belegs macht die Vorkasse wieder offen.
- **EÜR:** Die Vorkasse zählt im Monat der Zahlung; die Verrechnung zählt
  nicht noch einmal. Eine Vorkasse für Anlagevermögen ist keine Ausgabe
  (siehe 2.12). **Vom Steuerberater prüfen.**

**Ihre Angaben:** Durchsicht offener Vorkassen: [[wer, wie oft]]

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
  KI-Server (z. B. ein lokales Bild-Modell oder die Claude API von
  Anthropic) die Felder vorbefüllen. Der Beleg bleibt „neu“, gebucht oder
  freigegeben wird nichts; die Bemerkung nennt Server, Modell und was zu
  prüfen ist. Der Scan geht dabei an diesen Server – bei einem Cloud-Dienst
  also aus dem Haus (Datenschutz, siehe 3.8 und L20).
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
- **Nachweise nachreichen** (ab DDL v53): auch an einen freigegebenen Beleg
  lassen sich weitere Dateien anfügen, ohne ihn zu ändern (siehe 2.6.4).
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

In der Oberfläche (und über die REST-API) entstehen diese Buchungen beim
Einlagern unter dem Recht `bestand`, nicht unter dem Buchhaltungsrecht
`einstellungen`: Einlagern ist Lagerarbeit, die Buchung folgt ihr
zwangsläufig. Über die KI-Schnittstelle lagert ElagER nur mit ausdrücklicher
Bestätigung ein (vorher zeigt die Vorschau die WE/RE-Buchung); nennt das
KI-Programm einen Benutzer, braucht ein Einlagern mit WE/RE-Buchung dessen
Recht `einstellungen` (siehe 3.7, 4.2, L14).

**Ihre Angaben:** Wer lagert ein: [[…]]; Durchsicht „WE ohne Rechnung“:
[[wer, wie oft]]

#### 2.6.4 Nachweise nachreichen

**Was zu beschreiben ist:** Wie Unterlagen, die erst nach der Buchung
eintreffen, dem Beleg zugeordnet werden, ohne den gebuchten Beleg zu
verändern.

**ElagER** (ab DDL v53):

- An einen Eingangs-, Eigen- oder Einlagebeleg mit Status „neu“ **oder
  „freigegeben“** lassen sich **Nachweise** anfügen – z. B. die
  Originalrechnung, die erst nach einem Eigenbeleg kam, ein unterschriebener
  Scan, ein Lieferschein. Knopf „Nachweis nachreichen“ im Beleg, REST
  `POST /api/sales/incoming/{id}/proofs`, KI-Werkzeug `add_receipt_proof`
  (nur mit Bestätigung, vorher Vorschau mit Nummer und SHA-256).
- Jeder Nachweis bekommt eine **laufende Nummer je Beleg** (N1, N2 …), den
  **SHA-256** der Datei, Dateiname, Dateityp, Größe, Zeitpunkt, Benutzer und
  eine optionale Bemerkung (z. B. „Datum auf Rechnung 16.03., Beleg 13.03.“).
  Die Datei liegt als BLOB in der Datenbank (`elager_eingangsbeleg_anhang`),
  das Anfügen steht im Änderungsprotokoll `elager_audit` (Zeile mit dem
  unveränderlichen Hash) und im Server-Log mit dem Hash.
- **Buchung, Betrag, Status und Datei des Belegs** (auch das erzeugte PDF
  eines Eigen- oder Einlagebelegs) **bleiben unverändert**; es wird nichts
  gebucht oder umgebucht.
- **Nur anfügen, nie austauschen:** Kein Nachweis und kein Anhang eines
  Belegs lässt sich ersetzen, ändern oder löschen – weder in der Oberfläche
  noch über REST oder die KI; die Datenbank-Trigger lehnen es auf allen drei
  Datenbanken ab (siehe 3.4). Ein **falscher Nachweis** wird nur mit Grund
  **als ungültig markiert** (einmal, mit Zeitpunkt und Benutzer, im
  Änderungsprotokoll); die Datei bleibt und wird durchgestrichen mit dem
  Grund angezeigt.
- An einen **stornierten** oder **verworfenen** Beleg nimmt ElagER keine
  Nachweise mehr an.
- Recht: in Oberfläche und REST wie das Freigeben `einstellungen` (Buchhaltung); über die KI gilt wie bei allen Belegwerkzeugen der Zugang der Instanz, geschützt durch die Bestätigung (siehe 3.7).

**Ihre Angaben:**

- Welche Unterlagen nachgereicht werden: [[z. B. Originalrechnung nach
  Eigenbeleg, unterschriebener Eigenbeleg, Lieferschein]]
- Wer nachreicht und wer einen Nachweis als ungültig markieren darf: [[…]]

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
- Kommt nach der Freigabe der Originalbeleg doch noch (oder der
  unterschriebene Eigenbeleg), wird er als **Nachweis** nachgereicht
  (siehe 2.6.4); der Eigenbeleg und seine Buchung bleiben, wie sie sind.

**Ihre Angaben:**

- Eigenbelege werden ausgedruckt, unterschrieben und [[im Ordner … abgelegt /
  unterschrieben eingescannt und als Nachweis nachgereicht]].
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

### 2.12 Anlagevermögen, AfA und Anlagenabgänge

**Was zu beschreiben ist:** Wie abnutzbare Wirtschaftsgüter erfasst,
abgeschrieben und beim Ausscheiden gebucht werden, und wo das
Anlagenverzeichnis geführt wird.

**ElagER:**

- **Erfassung:** Ein Eingangs-, Eigen- oder Einlagebeleg mit dem
  Buchungsfall „Anlagevermögen“ bucht bei der Freigabe kein Aufwand, sondern
  *Anlagekonto an* Verbindlichkeiten, Bank/Kasse/PayPal bzw. Privateinlagen
  und legt in derselben Transaktion einen Eintrag im **Anlagenverzeichnis**
  an (`elager_anlage`: Bezeichnung, Anschaffungsdatum, Buchungsdatum,
  Anschaffungskosten, Konto, AfA-Methode, Nutzungsdauer, Status). Der
  Restbuchwert wird nie gespeichert, sondern aus Anschaffungskosten und den
  nicht stornierten AfA-Buchungen errechnet. Geringwertige Wirtschaftsgüter
  über 800 € netto lehnt die Freigabe als Aufwand ab und verweist auf diesen
  Buchungsfall.
- **AfA:** Es gibt **eine** AfA-Art: „Digitales Wirtschaftsgut,
  Nutzungsdauer 1 Jahr“ (volle AfA, nach den BMF-Schreiben vom 26.02.2021
  und 22.02.2022). Das AfA-Jahr ist das Jahr der **Anlagebuchung** im
  Journal (Zahltag bzw. Freigabe, bei festgeschriebenem Monat der erste
  offene), nicht unbedingt das Jahr des Belegdatums; beides kann bei der EÜR
  auseinanderfallen (**vom Steuerberater prüfen**). Lineare AfA fehlt (**Lücke
  L13**). „AfA buchen“ (Buchhaltung → Anlagen) bucht je Geschäftsjahr nach
  Vorschau und Bestätigung *AfA an Anlagekonto* als Eigenbeleg; nie
  automatisch, nie zweimal für dasselbe Jahr (`elager_anlage_afa`), nicht in
  festgeschriebene Jahre. AfA eines festgeschriebenen Jahres holt der Lauf
  im ersten offenen Jahr nach, mit Hinweis (**vom Steuerberater prüfen**).
  Storno über das Journal.
- **Abgang** (Anlagenverzeichnis → Abgang, nach Vorschau und
  Sicherheitsabfrage, optional mit Beleg als Datei mit SHA-256):
  - *Verkauf* direkt (*Bank/Kasse/PayPal an Erlöse aus Anlagenverkäufen*)
    oder per Rechnung (Position „Anlagegut“ im Rechnungseditor, das
    Ausstellen bucht den Abgang mit; Storno der Rechnung nimmt ihn zurück);
  - *Verschrottung*;
  - *Verlust/Defekt* (Diebstahl, Verlust, Defekt; außerplanmäßige
    Abschreibung, Grund Pflicht, Versicherungsentschädigung gesondert mit
    eigenem Datum);
  - *Entnahme* ins Privatvermögen zum Teilwert, den der Mensch eingibt.

  Der Restbuchwert geht *Anlagenabgang an Anlagekonto* aus; die fällige AfA
  des Abgangsjahres bucht der Abgang mit, die AfA früherer Jahre muss vorher
  gebucht sein. Die Anlage steht danach auf „abgegangen“ (`elager_anlage_abgang`,
  ab Erfassung gesperrt, nur der Storno wird einmal eingetragen). Ein
  zweiter Abgang wird abgelehnt. Bei Regelbesteuerung lehnt ElagER Abgänge
  ab (Umsatzsteuer auf Verkauf und Entnahme ist nicht umgesetzt, L12). Kontennummern und EÜR-Zeilen der neuen
  Buchungsfälle tragen das Kennzeichen „Steuerberater prüft“.
- **EÜR:** Der Kauf einer Anlage ist keine Ausgabe; die AfA zählt auf der
  Zeile „AfA auf bewegliche Wirtschaftsgüter“, Veräußerung, Entnahme und
  Restbuchwert auf ihren Zeilen. **Vom Steuerberater prüfen.**

**Ihre Angaben:**

- Weitere Anlagegüter außerhalb von ElagER (z. B. Fahrzeuge, lineare AfA):
  [[keine / Anlagenverzeichnis bei … / Steuerberatung]]
- „AfA buchen“ zum Jahresende durch: [[…]]; Anlagenverzeichnis zum
  Jahresende ausgedruckt bzw. exportiert (Anlage A15)

### 2.13 Inventurliste als Nachweis

**Was zu beschreiben ist:** Ob und wie der Lagerbestand zu einem Stichtag
festgehalten wird (z. B. für Versicherung, Steuerberatung oder Bank).

**ElagER:** Die Ansicht Inventur liefert die Inventurliste als **CSV, XLSX,
PDF oder JSON**. Stichtag ist der Zeitpunkt der Erstellung – wer eine Liste
zum 31.12. braucht, lädt sie an diesem Tag herunter. Die Liste hat einen
Kopf (Stichtag, Betrieb, Benutzer, Abdeckung, Bewertungsregel im Wortlaut,
Umfang) und je Lagerplatz Menge, Wert nach der Bewertungsregel und zwei
Vergleichswerte: Wiederbeschaffungswert (Menge × günstigstes aktuelles
Lieferantenangebot) und Einkaufswert (Menge × gewichteter Einkaufspreis der
Variante), mit Bestellnummer und Preisstand des verwendeten Angebots. Das PDF hat Ort, Datum und eine
Unterschriftszeile. Jeder Download (GET) steht im **Exportprotokoll**
`elager_inventur_export` mit Zeit, Benutzer, Format, Dateiname, Größe,
**SHA-256** der gelieferten Datei, Umfang und Wert; das Protokoll ist nur
anfügbar (Trigger gegen Ändern und Löschen, bleibt auch bei
`db uninstall --purge`). Mit dem Hash lässt sich später zeigen, dass eine
abgelegte Liste die von ElagER erzeugte ist. Die Datei selbst speichert
ElagER **nicht**; sie legt der Betrieb ab. Bei schreibgeschützter Datenbank
oder einer Erweiterung älter als v52 wird ohne Protokoll ausgeliefert
(Warnung im Log).

Die Werte sind Vergleichswerte aus Angeboten und Einkaufspreisen, **keine
steuerliche Bewertung** des Vorratsvermögens. Ein Angebot mit der Bemerkung
„Vergleichstyp für Bewertung“ liefert den Preis eines vergleichbaren Teils;
die Liste markiert solche Plätze mit „VT“. Lieferantenangebote können auch
ohne Bestätigung über die KI-Schnittstelle oder den nächtlichen
Händler-Abgleich geändert werden (3.7, 3.8). Ob und wie eine Inventur für
Ihren Betrieb nötig ist: **vom Steuerberater prüfen**.

**Ihre Angaben:** Inventur zum Stichtag [[31.12. / keine]], Format [[PDF
unterschrieben / XLSX]], Ablage der Datei [[…]] (Anlage A16)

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
| [[TT.MM.JJJJ]] | | [[0.5.x]] | [[52]] | [[…]] | [[…]] |

### 3.3 Datenhaltung (buchhaltungsrelevante Tabellen)

**ElagER:**

| Tabelle | Inhalt |
| --- | --- |
| `elager_firma` | Betriebsdaten, versioniert nach „gültig ab“ |
| `elager_nummernkreis` | Nummernkreise je Art und Jahr |
| `elager_rechnung`, `elager_rechnungpos` | Ausgangsrechnungen und Stornorechnungen, Dateipfad und SHA-256 |
| `elager_rechnung_versand` | Versandprotokoll der Rechnungen |
| `elager_angebot…`, `kosten`, `kostenpos` | Angebote (EleLa-Tabellen plus Erweiterung) |
| `elager_kundenab`, `elager_kundenabpos`, `elager_kundenab_versand` | Auftragsbestätigungen an Kunden mit Dateipfad und SHA-256, Versandprotokoll |
| `elager_kundenab_vorgabe`, `elager_kundenab_reservierung`, `elager_kundenab_rechnung` | Vorgaben, Materialreservierung, Bezug AB → Rechnung |
| `elager_bestellung`, `elager_bestellungpos`, `elager_bestellung_versand` | Bestellungen an Lieferanten |
| `elager_auftragsbestaetigung` (`_pos`, `_anhang`) | Auftragsbestätigungen von Lieferanten mit PDF (BLOB) und SHA-256 |
| `elager_beleg_bearbeiter` | Sachbearbeiter eines Belegs als unveränderliche Momentaufnahme |
| `elager_eingangsbeleg`, `elager_eingangsbeleg_anhang` | Eingangs-, Eigen- und Einlagebelege mit Datei (BLOB) und SHA-256; Anhänge und nachgereichte Nachweise (N1, N2 …, ab v53) mit SHA-256, Größe, Zeitpunkt, Benutzer, Bemerkung und Ungültig-Vermerk |
| `elager_eingang_mail` | Abrufprotokoll der Eingangsrechnungs-Mails |
| `elager_kreditor` | Kreditorennummern |
| `elager_buchung` | Buchungsjournal (mit Verweis auf die Lagerbewegung bei Wareneingängen) |
| `elager_we_ruecknahme` | zurückgenommene Wareneingänge |
| `elager_vorkasse`, `elager_vorkasse_verrechnung` | Vorkasse an Lieferanten (geleistete Anzahlungen) und ihre Verrechnung |
| `elager_anlage`, `elager_anlage_afa`, `elager_anlage_abgang` | Anlagenverzeichnis, gebuchte AfA je Anlage und Jahr, Anlagenabgänge (Beleg als BLOB mit SHA-256) |
| `elager_inventur_export` | Exportprotokoll der Inventurlisten mit SHA-256 |
| `elager_kontoauszug`, `elager_bankumsatz`, `elager_bankumsatz_teil` | eingelesene Kontoauszüge (Datei mit SHA-256), Umsätze und ihre Zuordnung |
| `elager_periode` | festgeschriebene Monate |
| `elager_konto`, `elager_konto_zuordnung` | Kontenrahmen (mit Aktiv, „Steuerberater prüft“, Stand der Vorlage) und Kontenzuordnung |
| `elager_bankkonto` | eigene Bankkonten und Bankverbindungen von Adressen |
| `elager_datev` | DATEV-Einstellungen |
| `elager_benutzer`, `elager_rolle` | Benutzer und Rollen der Anmeldung |
| `elager_audit` | Änderungsprotokoll aller Tabellen der Erweiterung |
| `adr` | Adressen (EleLa) |

Nicht in der Datenbank, sondern in einer eigenen SQLite-Datei liegt der
Chatverlauf der KI (siehe 3.8).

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
| Nachweise zu Eingangsbelegen (ab v53) | an neue und freigegebene Belege (nicht an stornierte oder verworfene), nur anfügen; nie ersetzen, ändern oder löschen; einzige Änderung: einmal als ungültig markieren, nur mit Zeitpunkt und Grund |
| Versandprotokolle | nur anhängen |
| Kontoauszug (`elager_kontoauszug`) | Datei nie ändern oder löschen, nicht zweimal einlesen |
| Wareneingangsbuchung | je Lagerbewegung höchstens eine; Rücknahmen nur anfügen |
| Sachbearbeiter-Momentaufnahme | nie ändern oder löschen |
| Kreditorennummer | weder änderbar noch löschbar |
| Festschreibungsart | einmal gewählt, nicht mehr änderbar |
| Bestätigte Auftragsbestätigung an Kunden | keine Änderung der Inhalte, kein Löschen; nur Status (bestätigt, berechnet, storniert – „berechnet“ geht zurück auf „bestätigt“, wenn der Rechnungsentwurf gelöscht wird), Statusdatum und Stornogrund |
| Vorkasse (`elager_vorkasse`) | Betrag, Tag, Konto, Lieferant und Buchung fest; nur Zuordnung und Storno änderbar; nie löschen |
| Verrechnung einer Vorkasse | nur der Storno wird einmal eingetragen; nie löschen |
| Anlagenabgang (`elager_anlage_abgang`) | ab Erfassung fest, nur der Storno wird einmal eingetragen; nie löschen |
| Exportprotokoll der Inventurliste | nur anfügen |
| Konto im Kontenrahmen | bebuchte Konten nicht löschbar, nur deaktivierbar – **Prüfung im Programm, kein Trigger**: am Programm vorbei per SQL wäre ein Löschen möglich |

Beim Entfernen der Erweiterung (`elager db uninstall`, auch mit `--purge`)
bleiben die Buchhaltungstabellen **und ihre Sperr-Trigger** erhalten; entfernt
werden nur Stempel- und Protokoll-Trigger.

Das Anlagenverzeichnis selbst (`elager_anlage`) hat keine eigenen
Sperr-Trigger: Die Oberfläche ändert seine Werte nicht, maßgeblich sind die
gesperrten Buchungen und Abgänge; eine Änderung am Programm vorbei stünde
nur im Änderungsprotokoll (ohne alte Werte, siehe 3.6).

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
- **Auftragsbestätigungen an Kunden:** PDF unter
  `auftragsbestaetigungen/<Jahr>/<Nummer>.pdf`, SHA-256 in `elager_kundenab`.
- **Eingangsbelege, Anhänge und nachgereichte Nachweise, Kontoauszüge,
  Auftragsbestätigungen von Lieferanten, Belege zu Anlagenabgängen:** in der
  Datenbank (BLOB) mit SHA-256. Der Beleg zeigt bei jedem Nachweis den
  SHA-256 (kurz, mit Knopf zum Kopieren).
- **Inventurlisten:** ElagER speichert nur den SHA-256 der gelieferten Datei
  im Exportprotokoll; die Datei legt der Betrieb ab.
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
- **Fachliche Protokolle:** Versandprotokolle (Rechnungen, Angebote,
  Bestellungen, Auftragsbestätigungen an Kunden), Abrufprotokoll der
  Eingangsmails, Erfassungs- und Freigabe-Zeitpunkt und -Benutzer am Beleg,
  Festschreibung mit Zeitpunkt und Benutzer, Exportprotokoll der
  Inventurlisten (`elager_inventur_export`, mit SHA-256), nachgereichte
  Nachweise mit Zeitpunkt, Benutzer, SHA-256 und gegebenenfalls
  Ungültig-Vermerk (Zeitpunkt, Benutzer, Grund).
- **Kein Buchführungsprotokoll** ist der Chatverlauf der KI (eigene Datei,
  wird nach der eingestellten Zahl von Tagen gelöscht, siehe 3.8).
- **Server-Log** (Pfad mit `--log`, sonst je Betriebssystem, unter Linux
  `~/.local/state/elager/`; beim Systemdienst zusätzlich das Journal des
  Dienstes): Start, Fehler, automatische Festschreibung, Mail-Abruf.

**Ihre Angaben:** Aufbewahrung des Server-Logs: [[…]]

### 3.7 Schnittstellen

**ElagER:**

- **Web-Oberfläche und REST-API** – Rechte wie in 4.2.
- **KI-Schnittstelle (MCP)** für externe KI-Programme: lesende Werkzeuge
  frei; Werkzeuge, die ausstellen, bestätigen, versenden, freigeben, buchen
  oder stornieren, nur mit ausdrücklicher Bestätigung (`confirm: true`) –
  auch Vorkasse (`book_prepayment`), AfA (`book_depreciation`),
  Anlagenabgang (`dispose_asset`), Auftragsbestätigung (`confirm_customer_ab`)
  und die Änderungen am Kontenrahmen. Kein Werkzeug zum Festschreiben.
  **Seit 22.12.2026 ebenfalls nur mit Bestätigung** (Lücke L14
  geschlossen): Entwürfe von Rechnungen (`create_invoice`,
  `update_invoice_draft`, `delete_invoice_draft`), Angeboten
  (`create_offer`, `update_offer_draft`), Auftragsbestätigungen an Kunden
  (`create_customer_ab`, `update_customer_ab_draft`) und Bestellungen
  (`create_purchase_order`, vergibt die Nummer `BE…`), die Betriebsdaten
  (`set_company`), eigene Bankkonten (`set_bank_account`), Adressen
  (`create_address`, `update_address`), Lieferantenangebote
  (`add_supplier_offer`, `update_supplier_offer`, `delete_supplier_offer`)
  und das Einlagern (`receive_order`, bucht den Wareneingang an WE/RE,
  siehe 2.6.3); ab DDL v53 auch das Nachreichen von Nachweisen
  (`add_receipt_proof`) und ihre Ungültig-Markierung
  (`mark_receipt_proof_invalid`, siehe 2.6.4). Ein Werkzeug, das Anhänge
  oder Nachweise ersetzt oder löscht, gibt es nicht. Ohne Bestätigung schreiben diese Werkzeuge nichts und
  liefern eine Vorschau dessen, was sie täten – beim Einlagern mit der
  WE/RE-Buchung, die entstünde. Nennt das KI-Programm einen Benutzer
  (`--user`) und ist die Anmeldung eingeschaltet, braucht ein Einlagern mit
  WE/RE-Buchung zusätzlich dessen Recht `einstellungen`; ohne genannten
  Benutzer gilt der Zugang der Instanz (Token oder dieser Rechner). Der
  Benutzername ist eine Angabe des KI-Programms, keine Anmeldung, und
  geprüft wird er nur bei `receive_order` – die übrigen buchenden
  Werkzeuge schützt die Bestätigung, nicht ein Benutzerrecht.
  **Weiter ohne Bestätigung** schreiben nur Werkzeuge, die nichts im
  Journal buchen: Lager und Bauteile (`book_stock`, `transfer_stock`,
  `set_stock_count`, `create_part`, `create_variant`,
  `create_storage_place` u. a.), Bestellpositionen (`create_order`,
  `update_order`, `set_order_status`), Projekte, Etiketten, Drucker und
  Wissen. Mit `--ai-readonly`
  (bzw. `[Server] AiReadonly`) darf die KI nur lesen. Änderungen über die KI
  laufen unter einem eigenen Benutzernamen (Vorgabe „KI-Agent“). Was ein
  externes KI-Programm über diese Schnittstelle liest – auch Rechnungen,
  Journal und Adressen –, geht an dieses Programm und gegebenenfalls an
  dessen Anbieter (siehe 3.8).
- **E-Mail:** SMTP für den Versand, IMAP für Eingangsrechnungen und
  Auftragsbestätigungen. Passwörter stehen in der `elager.ini`, nie in der
  Datenbank.
- **KI-Server** (nur wenn eingerichtet): „KI fragen“ im Kamerafenster und
  „Belege per KI lesen“, siehe 3.8.
- **Händler-Schnittstellen** DigiKey und Mouser (nur wenn eingerichtet),
  siehe 3.8.
- **Kontoauszüge:** Datei-Upload (CAMT, MT940, PayPal-CSV), keine
  Verbindung zur Bank.
- **DATEV-Export** (Datei-Download).
- **EleLa:** ElagER teilt die Datenbank mit dem Programm EleLa. EleLa kennt
  die Buchhaltungstabellen nicht; sie sind durch Trigger geschützt.

**Ihre Angaben:** genutzte Schnittstellen und wer sie nutzt: [[…]]

### 3.8 Externe Dienste: KI und Händler-Schnittstellen

**Was zu beschreiben ist:** Welche Daten das System an Dienste außerhalb des
Betriebs schickt, wer das entscheidet und wo es eingestellt ist – aus Sicht
der GoBD (wer bucht, was bleibt nachvollziehbar) und des Datenschutzes
(welche Daten verlassen das Haus).

**ElagER – „KI fragen“ (KI-Chat im Kamerafenster, *optional*):**

- **Wohin:** an einen KI-Server, den der Betrieb unter Einstellungen → KI
  einträgt (Abschnitte `[KI <Name>]` der `elager.ini`, Recht
  `einstellungen`): entweder ein OpenAI-kompatibler Server – etwa ein
  lokaler im eigenen Netz – oder die **Claude API von Anthropic**
  (`Typ=Anthropic`, Cloud-Dienst; Vorgabeadresse `https://api.anthropic.com`).
  Der API-Schlüssel steht in der `elager.ini`, nie in der Oberfläche oder
  im Log. Ohne eingetragenen Server gibt es keinen KI-Chat.
- **Wer entscheidet:** Welche Server zur Wahl stehen, legt fest, wer das
  Recht `einstellungen` hat. Den Server und das Modell wählt der Benutzer je
  Frage in der Liste über dem Chat; unter dem Eingabefeld steht, wohin die
  Frage geht. Fragen braucht kein eigenes Recht: jeder, der ElagER bedienen
  darf, kann den Chat nutzen.
- **Was das Haus verlässt:** der eingegebene Text, der bisherige
  Gesprächsverlauf, das **Kamerabild** („Kamerabild mitsenden“, ab Werk an),
  gegebenenfalls von ElagER gelesene Codes und die Ergebnisse der lesenden
  **Lagerwerkzeuge**, die das Modell aufruft (Bauteile, Kisten, Gehäuse,
  Datenblätter, Wissensseiten). Dazu gehören die Suche, die auch **Adressen
  und Projekte** findet (Namen von Kunden und Lieferanten, auch
  Privatpersonen), und die Bauteildetails mit Lieferantenangeboten und
  Preisen, letzten Lagerbewegungen, Projekten und offenen Bestellungen. So
  können personenbezogene Daten den Betrieb verlassen, ohne dass jemand sie
  eintippt. Buchhaltungswerkzeuge (Rechnungen, Journal) bekommt der Chat
  nicht; was der Benutzer selbst eintippt, geht aber mit. Eine Websuche
  läuft, falls eingerichtet, über die eingestellte SearXNG-Adresse.
- **Wer bucht:** Die KI schlägt nur vor (Karten „Einlagern“ und
  „Umlagern“). Gebucht wird erst, wenn der Benutzer auf den Knopf klickt –
  unter seinem Namen und mit seinen Rechten (Recht `bestand`, neue Teile
  zusätzlich `teile`), in einer Transaktion, jede Karte nur einmal. Die
  Lagerbewegung steht im Lagerjournal; das Buchungsjournal der Buchhaltung
  berührt der Chat nicht.
- **Chatverlauf:** in einer **eigenen SQLite-Datei**, nie in der
  Datenbank (beim Serverdienst `/var/cache/elager/chat.sqlite`, außerhalb
  der DocRoot; `[KI] ChatDatei`). Gespeichert werden Text, Werkzeugschritte
  und Kartenstände, **nie Kamerabilder**. Jeder angemeldete Benutzer sieht
  nur seine eigenen Gespräche. **Ohne Anmeldung** teilen sich alle Nutzer
  eines Zugangswegs (dieser Rechner, Token, offenes Netz) einen Verlauf –
  und können den KI-Server mit dem Schlüssel des Betriebs nutzen.
  Gespräche, die seit `[KI] ChatTage` Tagen (Vorgabe 30, Einstellungen → KI
  → Chatverlauf) nicht geändert wurden, löscht der Server selbst; dazu
  gelten Obergrenzen (200 Gespräche je Benutzer, 200 MB je Datei).
  ElagER behandelt den Chatverlauf nicht als Buchführungsunterlage; ob er
  für Ihren Betrieb aufzubewahren ist: **vom Steuerberater prüfen**.
- **„Belege per KI lesen“** (2.6) nutzt dieselben Server: Scans von
  Eingangsbelegen gehen an den dort gewählten Server.

**ElagER – Händler-Schnittstellen DigiKey und Mouser (*optional*):**

- Nur **Preis- und Produktabfrage** (Suche, Bestellnummer, Preisstaffeln,
  Bestand, Datenblatt und Foto); ElagER bestellt darüber nicht. Eingerichtet
  in der `elager.ini` (`[DigiKey]`, `[Mouser]`) bzw. über
  Umgebungsvariablen; Schlüssel und Secret gehen nie an den Browser und
  stehen in keinem Log.
- **Was das Haus verlässt:** Suchbegriffe und Bestell- bzw.
  Herstellernummern, dazu die Zugangsdaten an `api.digikey.com` bzw.
  `api.mouser.com`; keine Kunden-, Rechnungs- oder Buchhaltungsdaten.
  „Als Angebot übernehmen“ bzw. „Übernehmen“ lädt Datenblatt und Foto von
  den Adressen, die der Händler nennt (auch Server Dritter). Auch ein
  externes KI-Programm kann über MCP (`supplier_lookup`) Abfragen auslösen.
- **Wer schreibt:** Ein Lieferantenangebot entsteht oder ändert sich erst,
  wenn der Benutzer „Als Angebot übernehmen“ oder „Abgleichen“ klickt (Recht
  `bestellungen`; neues Bauteil `teile`). Nur der **nächtliche Abgleich**
  (`Abgleich`, ab Werk aus) aktualisiert Preis und Abfragedatum vorhandener
  Händler-Angebote ohne Klick, unter dem Benutzernamen „`<Händler>`-Abgleich“. Übernommen werden nur Preise in Euro.
  Angebotspreise buchen nichts, fließen aber in die Bewertung der
  Inventurliste (2.13).

Offene Punkte dazu: L20, L21 (KI) und L22 (Händler) in Abschnitt 6.

**Ihre Angaben:**

- KI-Server: [[keiner / lokal: …, Standort … / Claude API (Anthropic)]];
  Kamerabild mitsenden: [[an / aus]]; Chatverlauf [[30]] Tage
- Datenschutz bei Cloud-Diensten: [[Vertrag zur Auftragsverarbeitung mit …
  vom …; Übermittlung in Drittländer geprüft am … durch …]] (Anlage A17;
  **vom Datenschutzbeauftragten bzw. Berater prüfen**)
- Regel für Benutzer: [[z. B. „keine Kundendaten oder Belege in den KI-Chat
  tippen“]]
- Händler-Schnittstellen: [[keine / DigiKey / Mouser]]; nächtlicher Abgleich
  [[an / aus]]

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
- **Buchhaltung und Verkauf** (Rechnungen, Auftragsbestätigungen an
  Kunden, Eingangsbelege, Vorkasse, Bankabgleich, Journal, Kontenrahmen,
  Anlagenverzeichnis und AfA, EÜR, DATEV) brauchen das Recht
  `einstellungen` – zum Lesen **und** zum Schreiben. Ausnahme: Einlagern und
  Zurücknehmen eines Wareneingangs in der Oberfläche (Recht `bestand`)
  buchen WE/RE im Journal (siehe 2.6.3). Über die KI-Schnittstelle braucht
  ein Einlagern, das WE/RE bucht, bei genanntem Benutzer das Recht
  `einstellungen` (siehe 3.7; der Name ist eine Angabe des KI-Programms,
  keine Anmeldung). Wer die KI-Schnittstelle erreicht (Token oder dieser
  Rechner), hat sonst die Rechte der Instanz.
- Die Inventurliste herunterladen darf, wer das Lager sehen darf; das
  Exportprotokoll lesen nur `einstellungen`. Den KI-Chat nutzen braucht kein
  eigenes Recht, seine Karten buchen mit `bestand` (siehe 3.8);
  Händler-Angebote übernehmen braucht `bestellungen`.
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
Bildschirmsperre, Verschlüsselung der Datenträger; welche Verbindungen nach
außen erlaubt sind (KI-Server, Händler, Mail)]]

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
„Sicherung mit Bareos / Onesimus“). Eine Sicherung über die Oberfläche, die
Datenbank und Ablage zusammen herunterlädt, ist geplant, aber noch nicht
vorhanden.

**Sicherungskopien der `elager.ini`:** Speichert ElagER seine
Einstellungsdatei und ist ihr Ordner schreibbar, bleibt die vorige Fassung
als `<Name>.bak` daneben. Ist nur die Datei, nicht ihr Ordner schreibbar –
so beim Server-Paket mit `/etc/elager` –, schreibt ElagER an Ort und Stelle
und legt die vorige Fassung mit Zeitstempel in einen Sicherungsordner, je
Datei die letzten 10; beim Server-Paket ist das `/var/backups/elager/ini`
(Eigentümer `elager`, nur für ihn lesbar), **außerhalb der DocRoot**. Beim
Eintragen eines Passworts entsteht keine Kopie; liegt der Sicherungsordner in einem freigegebenen
Ordner, lehnt ElagER das Speichern ab. Die Kopien enthalten Zugangsdaten
(Mail, KI, Händler) und ersetzen keine Sicherung der Konfiguration.
Sicherungen aus älteren Versionen unter
`/var/lib/elager/.local/state/elager/backup` löscht ElagER nicht; sie sind
nach Prüfung von Hand zu entfernen.

Den Chatverlauf der KI (`/var/cache/elager/chat.sqlite`) sichert ElagER
nicht mit; ob er aufzubewahren und zu sichern ist, siehe 3.8 (**vom
Steuerberater prüfen**).

**Ihre Angaben:**

| Was | Wie | Wie oft | Wohin | Aufbewahrung der Sicherungen | Verantwortlich |
| --- | --- | --- | --- | --- | --- |
| Datenbank | [[pg_dump / Kopie der SQLite-Datei / elager db backup]] | [[täglich]] | [[NAS …, Cloud …]] | [[…]] | [[…]] |
| Rechnungsordner, Ablage | [[…]] | [[…]] | [[…]] | [[…]] | [[…]] |
| Konfiguration (`elager.ini`, `elela.ini`) | [[…]] | [[…]] | [[…]] | [[…]] | [[…]] |
| Abgelegte Inventurlisten | [[…]] | [[…]] | [[…]] | [[…]] | [[…]] |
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
  (Rechnungs-PDF mit XML, Eingangsbeleg im Empfangsformat, Anhänge und
  nachgereichte Nachweise, eingelesener Kontoauszug, Beleg eines
  Anlagenabgangs). Zu jedem Eingangsbeleg listet ElagER Anhänge und
  Nachweise mit Nummer, Dateiname, Größe und SHA-256 (Oberfläche, REST
  `GET /api/sales/incoming/{id}`, KI `get_incoming_document`), ungültig
  markierte mit Grund. Der DATEV-Export enthält keine Belegdateien.
  Inventurlisten gibt es als
  XLSX, CSV und JSON. `elager db backup` liefert alle Tabellen als CSV mit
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
| KI nur mit Bestätigung | buchende, ausstellende, freigebende und versendende KI-Werkzeuge nur mit `confirm: true`, nie Festschreiben; seit 22.12.2026 auch Entwürfe, Betriebsdaten, eigene Bankkonten, Adressen, Lieferantenangebote und Einlagern (`receive_order`, mit Vorschau der WE/RE-Buchung; nennt das KI-Programm einen Benutzer, nur mit dessen Recht `einstellungen` – der Name ist nicht angemeldet) – ohne Bestätigung nur Vorschau, nichts geschrieben (L14 geschlossen) |
| Bankabgleich | Kontoauszug nicht doppelt einlesbar, Duplikate gemeldet, Buchung nur nach Bestätigung, Saldenabgleich gegen das Journal |
| WE/RE-Verrechnung | Wareneingang ohne Rechnung bleibt sichtbar offen (Liste mit Alter), doppelte Buchung je Lagerbewegung abgewiesen |
| Kontenrahmen | bebuchte Konten nur deaktivierbar; Typwechsel bebuchter Konten nur nach Rückfrage; Zuordnung auf deaktivierte oder unpassende Konten abgewiesen; Import und Abgleich erst mit Vorschau; Schutz vor Formeln in CSV-Dateien |
| Vorkasse | Verrechnung je Beleg höchstens bis zu seinem Bruttobetrag, Auswahl durch den Menschen; offene Vorkassen bleiben sichtbar |
| Anlagen | AfA je Anlage und Jahr nur einmal, nie automatisch; zweiter Abgang abgewiesen; Beleg mit gebuchter AfA erst nach deren Storno stornierbar |
| Auftragsbestätigung | Abweichungen vom Angebot markiert; nach dem Bestätigen gesperrt |
| Inventurliste | jeder Download mit SHA-256 protokolliert, Protokoll nur anfügbar |
| Nachweise nachreichen | an freigegebene Belege nur anfügen (Nummer N…, SHA-256, Zeitpunkt, Benutzer); nie ersetzen oder löschen (Trigger); falsche nur mit Grund als ungültig markieren; Buchung und Beleg bleiben unverändert; über die KI nur mit Bestätigung |
| KI-Chat | KI schlägt nur vor; Buchung erst nach Klick des Benutzers mit seinen Rechten, jede Karte nur einmal |
| Händler-Schnittstellen | nur Euro-Preise, mehrdeutige Preisangaben werden verworfen statt geraten |

**Organisatorische Kontrollen des Betriebs**

| Kontrolle | Wer | Wie oft | Nachweis |
| --- | --- | --- | --- |
| Postfach „Mails zum Prüfen“ abarbeiten | [[…]] | [[wöchentlich]] | [[…]] |
| Eingangsbelege im Status „neu“ prüfen und freigeben | [[…]] | [[…]] | [[…]] |
| Kontoauszüge einlesen, offene Umsätze abarbeiten, Saldenabgleich (je Monatsende) | [[…]] | [[monatlich]] | [[Saldenabgleich ohne Differenz, abgezeichnet]] |
| Liste „WE ohne Rechnung“ durchsehen | [[…]] | [[monatlich]] | [[…]] |
| Offene Vorkassen durchsehen | [[…]] | [[monatlich]] | [[…]] |
| „AfA buchen“ und Anlagenverzeichnis durchsehen | [[…]] | [[jährlich zum Jahresende]] | [[Anlagenverzeichnis, Anlage A15]] |
| Inventurliste zum Stichtag ablegen (falls genutzt) | [[…]] | [[jährlich]] | [[Datei + SHA-256 aus dem Exportprotokoll, Anlage A16]] |
| Einstellungen KI und Händler durchsehen (Server, Bild mitsenden, Aufbewahrung) | [[…]] | [[jährlich]] | [[Anlage A17]] |
| Abstimmung PayPal, Kasse | [[…]] | [[…]] | [[…]] |
| Offene Posten und Verbindlichkeiten durchsehen | [[…]] | [[…]] | [[…]] |
| Festschreiben | [[…]] | [[…]] | Liste der Perioden in ElagER |
| Benutzer und Rollen überprüfen | [[…]] | [[jährlich]] | [[Ausgabe `elager user list`]] |
| Rücksicherungstest | [[…]] | [[vierteljährlich]] | Protokoll (Anlage A6) |
| Stichprobe Rechnungs-PDF öffnen (Prüfsumme) | [[…]] | [[…]] | [[…]] |
| Verfahrensdokumentation durchsehen | [[…]] | [[jährlich und bei jedem Update]] | Änderungshistorie |

---

## 6. Lücken und organisatorische Regelungen

Was ElagER (Stand 22.12.2026, `development`, DDL v53) nicht oder nicht vollständig
leistet. Jede Zeile braucht eine Regelung des Betriebs.

| Nr. | Lücke | Regelung des Betriebs |
| --- | --- | --- |
| L1 | Keine Rolle, die die Buchhaltung nur lesen darf; Lesen und Schreiben brauchen beide `einstellungen` | [[z. B. Prüferzugang auf `--readonly`-Kopie, 4.6]] |
| L2 | Kein Export nach dem Beschreibungsstandard (`index.xml`), kein Gesamtexport aller Belege | [[Prüferpaket mit Steuerberatung]] |
| L3 | Kein Kassenbuch mit täglicher Kassenführung, keine TSE | [[keine Bargeschäfte / Kassenbuch in …]] |
| L4 | `elager_audit` ohne alte/neue Werte, selbst nicht gesperrt, entfällt bei `db uninstall --purge` | [[Sicherungen aufbewahren; Erweiterung nicht entfernen]] |
| L5 | Datenbank-Administrator kann Trigger entfernen | [[Admin-Zugang beschränken, unveränderbare Sicherungen]] |
| L6 | Rechnungs-PDFs liegen als Dateien außerhalb der Datenbank; keine regelmäßige Gesamtprüfung der Prüfsummen | [[gemeinsame Sicherung, Stichproben]] |
| L7 | `elager db backup` sichert nur die Datenbank, nicht Rechnungsordner/Ablage (Rechnungs-, Bestell- und AB-PDFs) und Konfiguration; eine Sicherung von Datenbank und Ablage über die Oberfläche ist geplant, aber noch nicht vorhanden; Aufbewahrung und Schutz der Sicherungen regelt ElagER nicht | [[Sicherungskonzept 4.4]] |
| L8 | E-Mails selbst (Text, Kopfzeilen) werden nicht in ElagER archiviert, nur Anhänge als Belege | [[Mailarchiv/Postfach aufbewahren]] |
| L9 | Keine Sichtdarstellung reiner XRechnung-XML | [[Viewer bereithalten]] |
| L10 | Ersetzendes Scannen: Scanvorgang und Vernichtung der Papierbelege nicht geregelt | [[Original aufbewahren oder Scan-Verfahrensdokumentation]] |
| L11 | Keine Löschfunktion nach Fristablauf | [[Löschkonzept, frühestens nach Fristende]] |
| L12 | Regelbesteuerung: keine Vorsteuerbuchung (Eingangsbelege werden abgewiesen), keine USt-Voranmeldung | [[entfällt bei § 19 UStG / anderes Verfahren]] |
| L13 | Keine Bilanz, kein Jahresabschluss, kein Lohn; Anlagenverzeichnis nur mit der AfA-Art „digitales Wirtschaftsgut, 1 Jahr“ (keine lineare AfA); Anlagenverzeichnis ohne eigene Sperr-Trigger (3.4) | [[Steuerberatung / andere Software; Anlagen mit linearer AfA bei …]] |
| L14 | **Geschlossen ab 22.12.2026** (ElagER nach 0.5.1): Über die KI-Schnittstelle (MCP) schreiben Entwürfe von Rechnungen, Angeboten, Auftragsbestätigungen und Bestellungen, Betriebsdaten, eigene Bankkonten, Adressen, Lieferantenangebote und das Einlagern nur noch mit `confirm: true` (sonst Vorschau, siehe 3.7). Es bleibt: Lager-, Bauteil- und Bestellpositions-Werkzeuge schreiben ohne Bestätigung (sie buchen nichts im Journal); Einlagern in der Oberfläche bucht WE/RE unter dem Recht `bestand`; über die KI gilt der Zugang der Instanz (Token, dieser Rechner); der vom KI-Programm genannte Benutzer ist nicht angemeldet und wird nur bei `receive_order` auf `einstellungen` geprüft | [[ältere ElagER-Version: `--ai-readonly` / KI nur unter Aufsicht; wer einlagern darf; Durchsicht „WE ohne Rechnung“, 5]] |
| L15 | DATEV-Format ohne Spezifikation umgesetzt, Import noch nicht geprüft | [[Prüfung durch Steuerberatung, Anlage A9]] |
| L16 | Zeilen der Anlage EÜR nur nach Bezeichnung; Kontennummern einzelner Buchungsfälle „Steuerberater prüft“ | [[Abstimmung mit Steuerberatung, Anlage A3]] |
| L17 | Zeitstempel kommen von der Uhr von Server und Datenbank | [[Zeitsynchronisation (NTP) auf beiden]] |
| L18 | Direkter Zugriff auf die Datenbank (EleLa, Datenbankwerkzeuge) umgeht die Rechteprüfung von ElagER (die Sperr-Trigger gelten weiter) | [[Datenbank-Zugangsdaten nur für …]] |
| L19 | Keine Ausstellung von XRechnung für öffentliche Auftraggeber | [[entfällt / anderes Verfahren]] |
| L20 | „Belege per KI lesen“ (falls eingeschaltet) schickt Scans an einen KI-Server, bei der Claude API an Anthropic (Cloud); dessen Ergebnis ist nur ein Vorschlag | [[ausgeschaltet / nur lokaler Server …; Belege werden immer vom Menschen geprüft]] |
| L21 | „KI fragen“ schickt Text, Kamerabild und gelesene Lagerdaten – über die Suche auch Namen von Kunden und Lieferanten – an den gewählten KI-Server, bei der Claude API an Anthropic (Cloud); ElagER kann nicht verhindern, dass Benutzer personenbezogene Daten eintippen; ohne Anmeldung teilen sich alle Nutzer eines Zugangswegs Chatverlauf und KI-Zugang | [[nur lokaler Server / Auftragsverarbeitung mit …; Regel für Benutzer; Anlage A17]] |
| L22 | Händler-Schnittstellen senden Suchbegriffe und Bestellnummern an DigiKey bzw. Mouser; der nächtliche Abgleich (falls an) ändert Angebotspreise ohne Klick | [[aus / an, Durchsicht …]] |
| L23 | Keine Anzahlungsrechnung an Kunden: eine Anzahlung aus der Auftragsbestätigung wird nur als Minusposition der Schlussrechnung abgezogen | [[Anzahlungen nicht vereinbaren / Rechnung und Buchung nach Absprache mit Steuerberatung]] |
| L24 | Inventurliste: ElagER speichert nur den Hash, nicht die Datei; die Werte sind Vergleichswerte aus Angeboten und Einkaufspreisen, keine steuerliche Bewertung | [[Ablage der Datei; Bewertung mit Steuerberatung]] |

---

## 7. Mitgeltende Unterlagen – Anlagen-Checkliste

| Nr. | Anlage | Vorhanden | Stand |
| --- | --- | --- | --- |
| A1 | Systemskizze (Server, Datenbank, Netz, Arbeitsplätze) | [[ ]] | [[…]] |
| A2 | Bildschirmfotos Einstellungen → Betrieb (Betriebsdaten, aktuelle Version, Kleinunternehmer, Festschreibungsart) | [[ ]] | [[…]] |
| A3 | Kontenzuordnung und Kontenrahmen (Bildschirmfoto oder CSV-Export aus Einstellungen → Kontenrahmen), abgestimmt mit der Steuerberatung | [[ ]] | [[…]] |
| A4 | Benutzer- und Rollenliste (`elager user list`, Rollen mit Rechten) | [[ ]] | [[…]] |
| A5 | Nachweis der Datensicherung (Sicherungsplan, Protokoll der letzten Läufe) | [[ ]] | [[…]] |
| A6 | Protokoll des letzten Rücksicherungstests (Datum, Sicherung, Stichproben, Ergebnis, Unterschrift) | [[ ]] | [[…]] |
| A7 | Versionsnachweis: `elager --version`, `elager db info` | [[ ]] | [[…]] |
| A8 | Scan-Verfahrensdokumentation (nur bei ersetzendem Scannen) | [[ ]] | [[…]] |
| A9 | Prüfergebnis des ersten DATEV-Imports | [[ ]] | [[…]] |
| A10 | Bildschirmfoto Mailkonto „Eingangsrechnungen“ (ohne Passwort) | [[ ]] | [[…]] |
| A11 | Liste der festgeschriebenen Perioden (Verkauf → Buchhaltung → Perioden) | [[ ]] | [[…]] |
| A12 | Kassenbuch-Regelung (falls Bargeschäfte) | [[ ]] | [[…]] |
| A13 | ElagER-Dokumentation der eingesetzten Version: `docs/BUCHHALTUNG.md`, `docs/ANGEBOT-RECHNUNG.md`, `Changelog.md`, Handbuch | [[ ]] | [[…]] |
| A14 | Saldenabgleich der Bankkonten zum Jahresende (Bankabgleich) | [[ ]] | [[…]] |
| A15 | Anlagenverzeichnis zum Jahresende (Buchhaltung → Anlagen), mit gebuchter AfA und Abgängen | [[ ]] | [[…]] |
| A16 | Inventurliste zum Stichtag (Datei) und Auszug aus dem Exportprotokoll mit SHA-256 | [[ ]] | [[…]] |
| A17 | Einstellungen KI und Händler (Bildschirmfoto ohne Schlüssel), Vertrag zur Auftragsverarbeitung mit Cloud-Anbietern | [[ ]] | [[…]] |

Vorlage für das Rücksicherungsprotokoll (A6):

| Datum | Durchgeführt von | Sicherung vom | Zielrechner | Stichproben (Rechnung + PDF, Journal, EÜR, Eingangsbeleg) | Ergebnis | Unterschrift |
| --- | --- | --- | --- | --- | --- | --- |
| [[…]] | [[…]] | [[…]] | [[…]] | [[…]] | [[in Ordnung / Mängel: …]] | |

---

## 8. Glossar

| Begriff | Bedeutung |
| --- | --- |
| AfA | Absetzung für Abnutzung (Abschreibung) eines Anlageguts |
| Anlagenverzeichnis | Liste der abnutzbaren Wirtschaftsgüter mit Anschaffung, AfA, Restbuchwert und Abgang |
| Auftragsbestätigung (AB) | Bestätigung eines Kundenauftrags zwischen Angebot und Rechnung; bucht nichts |
| Belegdatum | Datum des Belegs; bei verspäteten automatischen Buchungen weicht das Buchungsdatum davon ab |
| DDL-Version | Stand der Datenbank-Erweiterung von ElagER |
| Eigenbeleg | vom Betrieb selbst erstellter Ersatzbeleg für einen fehlenden Originalbeleg |
| Einlagebeleg | Beleg über eine Sacheinlage aus dem Privatvermögen |
| EÜR | Einnahmen-Überschuss-Rechnung nach § 4 Abs. 3 EStG |
| Festschreibung | endgültiger Abschluss eines Monats; danach keine Buchungen mit Datum darin |
| Geleistete Anzahlung / Vorkasse | Zahlung an einen Lieferanten vor dessen Rechnung, die bei der Freigabe der Rechnung verrechnet wird |
| GoBD | Grundsätze zur ordnungsmäßigen Führung und Aufbewahrung von Büchern, Aufzeichnungen und Unterlagen in elektronischer Form sowie zum Datenzugriff |
| IKS | internes Kontrollsystem |
| Inventurliste | Aufstellung des Lagerbestands zu einem Stichtag mit Mengen und Werten |
| KI-Server | Rechner oder Cloud-Dienst mit einem Sprachmodell, an den ElagER Fragen und Bilder schickt |
| Restbuchwert | Anschaffungskosten abzüglich der gebuchten AfA |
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
    `docs/DATENMODELL.md`, `docs/LIEFERANTEN-APIS.md`, Handbuch unter
    `site/content/handbuch/`.
15. BMF-Schreiben vom 26.02.2021 und vom 22.02.2022 zur Nutzungsdauer von
    Computerhardware und Software (Grundlage der AfA-Art „digitales
    Wirtschaftsgut, 1 Jahr“ in ElagER; Anwendung im Einzelfall: **vom
    Steuerberater prüfen**).

---

## 10. Freigabe

Diese Verfahrensdokumentation wurde erstellt und geprüft. Sie gilt ab dem
unten genannten Datum bis zur nächsten Fassung.

| Rolle | Name | Datum | Unterschrift |
| --- | --- | --- | --- |
| Inhaber / Geschäftsführung | [[…]] | [[…]] | |
| Erstellt von | [[…]] | [[…]] | |
| Zur Kenntnis: Steuerberatung | [[…]] | [[…]] | |
