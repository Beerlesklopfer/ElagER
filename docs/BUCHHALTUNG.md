# Konzept: Buchungsjournal (doppelte Buchführung) in ElagER

Stand: 17.12.2026. Status: **Entwurf.** Kennzeichnung wie in
`docs/ANGEBOT-RECHNUNG.md`: **(Nutzer, TT.MM.JJJJ)** = Entscheidung des Nutzers,
**Vorschlag, offen** = noch nicht freigegeben.

## Ziel und Rahmen

Jeder Vorgang im Verkauf erzeugt Buchungen nach dem Prinzip der doppelten
Buchführung (Soll an Haben). Aus dem Journal ergeben sich die offenen Posten:
Eine Rechnung ist offen, solange der Saldo ihrer Forderung ungleich 0 ist
(Rechnung − Zahlungen ≠ 0). Das Journal ist die Quelle für Auswertungen und
den späteren DATEV-Export.

| Entscheidung | Stand |
| --- | --- |
| Buchungsjournal mit doppelter Buchführung | (Nutzer, 15.12.2026); ersetzt „keine Finanzbuchhaltung“ in `ANGEBOT-RECHNUNG.md` |
| Offener Posten = Saldo der Forderung je Rechnung ≠ 0 | (Nutzer, 15.12.2026) |
| Umsetzung nach R1 und „Einstellungen → Betrieb“ als eigener PR | (Nutzer, 15.12.2026) |
| Kontenrahmen: eine Tabelle mit Spalte Kontenrahmen, Vorbelegung SKR03/SKR04 aus CSV | (Nutzer, 15.12.2026) |
| Bankkonten: eine Tabelle für eigenen Betrieb und Kunden | (Nutzer, 15.12.2026) |
| Preise werden netto erfasst, brutto berechnet; eigener Betrieb ist Kleinunternehmer (§ 19 UStG) | (Nutzer, 15.12.2026) |
| Gewinnermittlung per **EÜR**; eine rechtsverbindliche Bilanz liefert ElagER nicht | (Nutzer, 15.12.2026) |
| **Unverbindliche Prognosen** (auch bilanzähnliche Vorschau) sind ausdrücklich erwünscht | (Nutzer, 15.12.2026) |
| Skonto und Bankgebühren als eigene Buchungsfälle | (Nutzer, 15.12.2026) |
| Kasse (Barzahlung) als zweites Zahlungskonto neben Bank | (Nutzer, 15.12.2026) |
| Festschreibung: Art (von Hand oder automatisch nach Frist) **einmalig wählbar** | (Nutzer, 15.12.2026) |
| Debitorennummer = EleLa-Kundennummer | (Nutzer, 15.12.2026) |
| Ausgaben als **Eingangsbelege mit Buchung** (eigene Tabelle, Erfassung von Hand oder aus dem IMAP-Postfach, Buchung erst nach Freigabe) | (Nutzer, 17.12.2026) |
| Versionslinie: Finanzbuchhaltung ist **0.5**; Beginn mit J1 | (Nutzer, 17.12.2026) |

Nicht im Umfang: eine **rechtsverbindliche** Bilanz und der Jahresabschluss (Nutzer, 15.12.2026);
vorerst auch Lohn, Anlagenbuchhaltung/Abschreibung und
Umsatzsteuer-Voranmeldung (ELSTER).

Die doppelte Buchführung im Journal dient der sauberen Belegkette und den
offenen Posten. Der Gewinn wird per Einnahmen-Überschuss-Rechnung (EÜR,
§ 4 Abs. 3 EStG) nach dem Zufluss- und Abflussprinzip ermittelt: Maßgeblich
sind die Zahlungen, nicht die Forderungen.

## Grundsätze (GoBD)

- **Unveränderbar:** Eine Buchung wird nie geändert oder gelöscht. Korrektur
  nur durch Gegenbuchung (Storno) mit Verweis auf die ursprüngliche Buchung.
  Durchgesetzt per Trigger auf allen drei Datenbanken, wie bei den Rechnungen.
- **Vollständig und lückenlos:** Buchungsnummern aus einem eigenen
  Nummernkreis (`BU<Jahr>-…`), vergeben in derselben Transaktion wie die
  Buchung (`next_number`).
- **Belegprinzip:** Jede Buchung verweist auf ihren Beleg (Rechnung,
  Zahlung, Storno, Eigenbeleg mit Text).
- **Zeitgerecht:** Belegdatum und Erfassungszeitpunkt werden getrennt
  gespeichert.
- **Festschreibung:** Abgeschlossene Perioden (Monat) werden festgeschrieben;
  danach sind auch keine Buchungen mit Datum in dieser Periode mehr möglich.
  Die Art wird **einmalig** in Einstellungen → Betrieb gewählt und ist danach
  nicht mehr änderbar (Nutzer, 15.12.2026): *von Hand* (mit Warnung bei
  offenen Monaten älter als 2 Monate) oder *automatisch* nach einer ebenfalls
  einmalig festgelegten Frist (z. B. 10 Tage nach Monatsende). Umgesetzt in
  J3 (v38): nur lückenlos vorwärts und nur abgelaufene Monate, nie
  zurücknehmbar; gesperrt ist jede Buchung mit Belegdatum im festgeschriebenen
  Monat **oder davor** (siehe „Umsetzung J3“). Verspätete Belege, Zahlungen
  und Stornos mit Datum in einem festgeschriebenen Monat bucht ElagER zum
  1. des ersten offenen Monats (Nutzer, 18.12.2026).
- **Nachvollziehbar:** `elager_audit` protokolliert wie bei allen Tabellen.
- **Aufbewahrung:** Buchungen und Belege bleiben bei `db uninstall --purge`
  erhalten; Löschen nur nach Ablauf der gesetzlichen Fristen und nur per
  ausdrücklichem Verwaltungsbefehl (spätere Phase).

## Datenmodell

### `elager_buchung` (Journal, eine Zeile = ein Buchungssatz)

Format wie DATEV (Konto/Gegenkonto), damit der Export eins zu eins geht.

| Spalte | Inhalt |
| --- | --- |
| `ID`, `IDGUID`, `IDGUIDT`, `AendDatum` | wie alle ElagER-Tabellen |
| `Buchungsnr` | lückenlos, eindeutig, `BU2026-000001` |
| `Belegdatum` | Datum des Belegs (Rechnungs-, Zahlungsdatum) |
| `Erfasst_Am`, `Erfasst_Von` | Zeitpunkt und Benutzer der Erfassung |
| `Soll_Konto`, `Haben_Konto` | Kontonummern als Schnappschuss (aus der Kontenzuordnung zum Buchungszeitpunkt) |
| `Kontenrahmen` | z. B. `SKR03`, zum Zeitpunkt der Buchung |
| `Betrag` | `DECIMAL(15,2)`, immer > 0; die Richtung ergibt sich aus Soll/Haben |
| `Waehrung` | `EUR` |
| `Buchungsfall` | Schlüssel aus der Kontenzuordnung, z. B. `erloese_kleinunternehmer`, `forderungen`, `bank`, `umsatzsteuer_19` |
| `Belegart` | `Rechnung`, `Gutschrift`, `Storno`, `Zahlung`, `Zahlungsstorno`, `Eigenbeleg` |
| `Belegnr` | Nummer des Belegs (`RE2026-0001` …) |
| `Rechnung_ID` | Bezug für offene Posten (bei Rechnung, Zahlung, Storno) |
| `Adr_ID` | Personenkonto (Debitor), sonst NULL |
| `Bankkonto_ID` | bei Zahlungen: eigenes Konto; `Gegen_Bankkonto_ID`: Konto des Kunden, falls bekannt |
| `Storno_Von_ID` | bei Gegenbuchungen: die stornierte Buchung |
| `Text` | Buchungstext (max. 60 Zeichen wie DATEV) |
| `Periode` | `JJJJ-MM`, abgeleitet aus Belegdatum |

`Belegdatum` der Buchung ist das **Buchungsdatum**; bei einer verspäteten
automatischen Buchung (siehe „Perioden festschreiben“) weicht es vom Datum des
Belegs ab, das am Beleg bleibt und im Text steht („Beleg vom TT.MM.JJJJ“).
| `Projekt_ID` | (v38) Projekt einer manuellen Buchung, sonst NULL |

Trigger `elager_buchung_lock`: BEFORE UPDATE/DELETE immer verweigern;
BEFORE INSERT verweigern, wenn die Periode festgeschrieben ist oder
`Betrag ≤ 0`; dieselben REPLACE-Schutzregeln wie in R0.

### `elager_periode`

`Periode` (`JJJJ-MM`), `Festgeschrieben_Am`, `Festgeschrieben_Von`. Nur
Einfügen, nie Zurücknehmen. Ab v38 verweigert der INSERT-Trigger außerdem
jeden Monat außer dem Folgemonat der letzten Festschreibung, den laufenden
und künftige Monate und – bei der ersten Festschreibung – einen Monat, vor
dem es noch Buchungen gibt (lückenlos vorwärts).

### `elager_konto` (v38, vollständiger Kontenrahmen)

Eine Tabelle für alle Kontenrahmen (Spalte `Kontenrahmen`, keine
Zwischentabelle): `Kontenrahmen`, `Konto`, `Bezeichnung`, `Typ` (`aktiv`,
`passiv`, `ertrag`, `aufwand`), `Klasse`, `EUER_Zeile` (Bezeichnung der Zeile
der Anlage EÜR, ohne Nummer), `Quelle` (`elager`, `gnucash`, `scka`,
`zuordnung`); eindeutig je (`Kontenrahmen`, `Konto`). Die Kontenzuordnung
`elager_konto_zuordnung` bleibt, wie sie ist (Schlüssel Buchungsfall); ein
Konto, das man dort neu einträgt, kommt mit Quelle `zuordnung` dazu.
Ab v48 dazu `Aktiv`, `StB_Pruefen` und die Vorlagenstände `Vorlage_*`
(siehe „Kontenrahmen-Verwaltung“).

### Personenkonten (Debitoren)

Gebucht wird auf das Sammelkonto „Forderungen“ mit `Adr_ID` als
Personenkonto. Debitorennummer ist die **EleLa-Kundennummer** der Adresse
(Nutzer, 15.12.2026). Für den DATEV-Export muss sie numerisch sein und im
Debitorenbereich des Kontenrahmens liegen (bei 4-stelligen Sachkonten
10000–69999); fehlt sie oder passt sie nicht, verweigert der Export die
Buchung mit Hinweis auf die Adresse, statt eine Nummer zu erfinden. Beim
Ausstellen einer Rechnung warnt ElagER bereits, wenn die Kundennummer fehlt.

## Automatische Buchungen

Die Konten kommen aus der Kontenzuordnung des Betriebs (SKR03/SKR04, Tabelle
mit Spalte Kontenrahmen). Ohne vollständige Zuordnung verweigert ElagER das
Ausstellen mit Hinweis, statt falsch zu buchen.

| Vorgang | Soll | Haben | Betrag |
| --- | --- | --- | --- |
| Rechnung ausstellen, **Kleinunternehmer** | Forderungen (Debitor) | Erlöse Kleinunternehmer § 19 | Rechnungsbetrag |
| Rechnung ausstellen, **Regelbesteuerung** | Forderungen (Debitor) | Erlöse 19 % bzw. 7 % (netto, je Steuersatz) | netto je Satz |
| | Forderungen (Debitor) | Umsatzsteuer 19 % bzw. 7 % | USt je Satz |
| Zahlungseingang | Bank (eigenes Konto) | Forderungen (Debitor) | gezahlter Betrag |
| Teilzahlung | wie Zahlung | | Teilbetrag; Rechnung bleibt offen |
| Überzahlung | wie Zahlung | | Saldo der Rechnung wird negativ (Guthaben des Kunden) |
| Storno der Rechnung | Gegenbuchung aller Ausstellungsbuchungen der Rechnung (Soll/Haben getauscht) | | Zahlungen bleiben stehen (siehe unten) |
| Barzahlung | Kasse | Forderungen (Debitor) | gezahlter Betrag |
| Zahlung mit **Skonto** | Bank bzw. Kasse | Forderungen (Debitor) | gezahlter Betrag |
| | Skonto gewährt (Erlösschmälerung) | Forderungen (Debitor) | Skontobetrag; Rechnung damit ausgeglichen |
| **Bankgebühren** | Nebenkosten des Geldverkehrs | Bank | Gebühr |
| Storno einer Zahlung (`Zahlungsstorno`) | Gegenbuchung aller Buchungen dieser einen Zahlung: Forderungen an Bank bzw. Kasse, ebenso ihr Skonto und ihre Bankgebühr | | je Buchung, `Storno_Von_ID` gesetzt |
| Gutschrift/Rechnungskorrektur | wie Storno, mit eigener Belegnummer | | |

Die Status der Rechnung (`ausgestellt`, `bezahlt`) folgen aus dem Saldo:
Saldo 0 ⇒ `bezahlt`. „Bezahlt“ in der Oberfläche heißt künftig „Zahlung
erfassen“ (Betrag, Datum, eigenes Konto, optional Konto des Kunden).

Umsetzung J1 (Festlegungen):

- **Storno einer Rechnung** kehrt nur die Ausstellungsbuchungen um. Zahlungen
  bleiben stehen: Eine bezahlte, dann stornierte Rechnung zeigt das Geld als
  **Guthaben des Kunden** (negativer Saldo) unter den offenen Posten, bis es
  erstattet wird. Die Erstattung (Forderungen an Bank) ist noch nicht
  umgesetzt (offener Punkt 10).
- **Storno einer Zahlung** (`Zahlungsstorno`, Oberfläche „Zahlung stornieren“,
  MCP `cancel_payment` mit `confirm: true`): Gegenbuchung aller Buchungen genau
  dieser Zahlung (Bank bzw. Kasse an Forderungen, dazu ihr Skonto und ihre
  Bankgebühr), jede mit `Storno_Von_ID`. Eine Zahlung wird höchstens einmal
  storniert; steigt der Saldo über 0, ist die Rechnung wieder `ausgestellt`.
  Damit ist eine falsch erfasste Zahlung korrigierbar.
- **Skonto** nur für Kleinunternehmer, solange die anteilige
  Umsatzsteuer-Korrektur (offener Punkt 6) nicht entschieden ist; Skonto darf
  zusammen mit dem Zahlbetrag den offenen Betrag nicht übersteigen (kein
  Guthaben aus Skonto). Bankgebühr nur bei Zahlung auf die Bank.
- Zahlungen, Skonto und Gebühren werden im **Kontenrahmen der
  Ausstellungsbuchungen** der Rechnung gebucht, auch wenn der Betrieb den
  Kontenrahmen inzwischen gewechselt hat; fehlt dort ein Konto, wird die
  Zahlung abgewiesen.
- „Bezahlt“ (REST `/paid`, MCP `mark_invoice_paid`) bucht nur die volle Zahlung
  des offenen Betrags; jede Zahlung braucht `confirm: true`.

## Eingangsbelege (Ausgaben)

Die EÜR braucht neben den Einnahmen auch die Ausgaben: Einkäufe bei
Lieferanten (Reichelt, AliExpress, eBay, Amazon …), Porto, Software, Gebühren.
Sie werden als **Eingangsbelege** erfasst und erst nach Freigabe gebucht
(Nutzer, 17.12.2026).

### `elager_eingangsbeleg`

| Spalte | Inhalt |
| --- | --- |
| `ID`, `IDGUID`, `IDGUIDT`, `AendDatum` | wie alle ElagER-Tabellen |
| `Belegnr` | interne Nummer, lückenlos, `EB2026-0001`, vergeben bei der Erfassung |
| `Adr_ID` | Lieferant (Adresse), Schnappschuss von Name und Anschrift |
| `Fremd_Belegnr` | Rechnungsnummer des Lieferanten |
| `Belegdatum`, `Eingang_Am` | Datum der Lieferantenrechnung, Eingang in ElagER |
| `Brutto`, `Netto_19`, `USt_19`, `Netto_7`, `USt_7`, `Netto_0` | Beträge `DECIMAL(15,2)`; als Kleinunternehmer ist der Bruttobetrag die Ausgabe (keine Vorsteuer) |
| `Buchungsfall` | Aufwandskonto aus der Kontenzuordnung, z. B. `wareneingang`, `buerobedarf`, `porto`, `software`, `fremdleistung`, `nebenkosten_geldverkehr` |
| `Zahlungsart`, `Bezahlt_Am`, `Zahlungskonto_ID` | nur wenn bei der Freigabe schon bezahlt: Bank, Kasse oder PayPal (drittes Zahlungskonto, Nutzer 18.12.2026); EÜR zählt nach `Bezahlt_Am` |
| `Zahlung_Privat` | ab v37: `1` = privat bezahlt (Privateinlage); `Zahlungsart` bleibt dann leer (ihr CHECK aus v35 lässt sich auf SQLite nicht ändern), API und MCP zeigen `zahlungsart: privat` |
| `Art`, `Positionen` | ab v37: `eigenbeleg` oder `einlagebeleg` (sonst leer) und deren Positionen als JSON; ab der Erfassung fest |
| `Bestellung_ID`, `Projekt_ID` | optionaler Bezug zu Bestellschein (`BE…`) und Projekt |
| `Datei`, `Datei_Name`, `Datei_SHA256` | PDF, ZUGFeRD-PDF oder XRechnung-XML als BLOB, nach der Erfassung unveränderbar |
| `Quelle` | `manuell` oder `imap` (mit `Message_ID` und Postfach) |
| `Status` | `neu` (noch änderbar) → `freigegeben` (gebucht, gesperrt) → `storniert`; oder `neu` → `verworfen` |

Trigger wie bei den Rechnungen: Ab `freigegeben` sind Beträge, Konto, Datei
und Lieferant gesperrt; Korrektur nur per Storno-Buchung und neuem Beleg.

### Erfassung

- **Von Hand:** Datei hochladen oder fotografieren (Kamera), Felder ausfüllen.
- **Aus ZUGFeRD/XRechnung:** ElagER liest das eingebettete bzw. reine
  CII-/UBL-XML und füllt Lieferant (per USt-IdNr., IBAN oder Name),
  Rechnungsnummer, Datum und Beträge vor; der Nutzer prüft.
- **Aus dem IMAP-Postfach** (`rechnung@forgeiec.io`, Mailkonto mit Zweck
  „Eingangsrechnungen“ aus #178): ElagER holt neue Mails ab, legt je
  Anhang (PDF/XML) einen Beleg mit Status `neu` an und verschiebt die Mail in
  einen Ordner „ElageR/erfasst“. Nichts wird ohne Freigabe gebucht.

### Buchungen

| Vorgang | Soll | Haben | Betrag |
| --- | --- | --- | --- |
| Freigabe, noch nicht bezahlt | Aufwand (Buchungsfall) | Verbindlichkeiten (Kreditor) | Brutto (Kleinunternehmer) |
| Freigabe, bereits bezahlt (z. B. AliExpress, PayPal) | Aufwand (Buchungsfall) | Bank, Kasse bzw. PayPal | Brutto |
| Freigabe, privat bezahlt; Einlagebeleg | Aufwand (Buchungsfall) | Privateinlagen (`privateinlage`, SKR03 1890, SKR04 2180) | Brutto |
| Zahlung einer offenen Lieferantenrechnung | Verbindlichkeiten (Kreditor) | Bank bzw. Kasse | gezahlter Betrag |
| Storno eines Eingangsbelegs | Gegenbuchung aller Buchungen des Belegs | | |
| Einlagern einer Bestellposition mit Preis (v43) | Wareneingang (`wareneingang`) | WE/RE-Verrechnung (`we_re_verrechnung`) | Stück × Stückpreis, brutto (Kleinunternehmer) |
| Freigabe eines Belegs mit zugeordneten offenen Wareneingängen (v43) | WE/RE-Verrechnung | Verbindlichkeiten (bzw. Geld, Privateinlagen) | verrechneter Teil; der Rest wie oben auf den Aufwand |
| Wareneingang zurücknehmen (v43) | WE/RE-Verrechnung | Wareneingang | Anteil der Eingangsbuchung (`we_re_ruecknahme`) |
| WE/RE ausgleichen, keine Rechnung mehr (v43) | WE/RE-Verrechnung | Wareneingang | offener Betrag (`we_re_ausgleich`) |
| Freigabe mit Buchungsfall `anlage` (v47) | Anlagekonto (`anlage`) | Verbindlichkeiten, Bank/Kasse/PayPal bzw. Privateinlagen (wie oben) | Brutto (Kleinunternehmer); keine Betriebsausgabe, Eintrag im Anlagenverzeichnis |
| „AfA buchen“ je Geschäftsjahr (v47) | AfA (`afa`) | Anlagekonto | AfA des Jahres je Anlage, Belegart `Eigenbeleg` |

Bei Regelbesteuerung (später) zusätzlich Vorsteuer je Satz. Kreditorennummer:
eigener Nummernkreis 70000–99999, von ElagER beim ersten Eingangsbeleg eines
Lieferanten vergeben (Nutzer, 18.12.2026).

Umsetzung J2 (Festlegungen, 18.12.2026):

- **DDL v35**: `elager_eingangsbeleg` (Spalten wie oben, dazu
  `Lieferant_Name/_Anschrift/_UStIdNr/_IBAN` als Schnappschuss, `Faellig`,
  `Waehrung`, `Text`, `Datei_Typ`, `Format`, `Anhang_Nr`, `Mailkonto_ID`,
  `Bemerkung`, `Erfasst_Von`, `Freigegeben_Am/_Von`), `elager_kreditor`
  (`Adr_ID` → `Kreditor_Nr`, eine Nummer je Adresse, keine EleLa-Spalte
  geändert), `elager_eingang_mail` (je abgerufener Mail: Message-ID, Konto,
  Ziel, Status `offen`/`kopiert`/`ok`/`fehler`) und die Spalte
  `elager_buchung.Eingangsbeleg_ID`. Nummernkreis `Eingangsbeleg`, Präfix
  `EB`, Jahr = Eingangsdatum.
- **Sperren** (Trigger auf SQLite, PostgreSQL, MariaDB, auch gegen REPLACE
  und `UPDATE OR REPLACE`): ein neuer Beleg beginnt mit `neu`; Datei und
  Herkunft (Quelle, Message-ID, Anhang, Konto, Postfach) sind ab der
  Erfassung fest; ab `freigegeben` ist jede Spalte gesperrt, erlaubt ist nur
  noch `freigegeben` → `storniert`. `neu` → `freigegeben` nur, wenn eine
  Buchung des Belegs existiert (die Freigabe schreibt beides in einer
  Transaktion); `neu` → `storniert` nie (ein neuer Beleg wird verworfen). Belege werden nie gelöscht (`verworfen`
  statt löschen); TRUNCATE ist auf PostgreSQL gesperrt. Kreditorennummern
  sind weder änderbar noch löschbar und liegen per CHECK und Trigger in
  70000–99999.
- **Journal**: die Buchungen der Eingangsbelege verwenden die Belegarten von
  J1 (`Rechnung` = Freigabe, `Zahlung`, `Storno`, `Zahlungsstorno`) und tragen
  `Eingangsbeleg_ID`; `Adr_ID` ist der Kreditor. Die Belegart-Liste wurde
  nicht erweitert (ein CHECK lässt sich auf SQLite nicht ändern).
- **Freigabe** liest den Beleg unter Zeilensperre und prüft: Status `neu`, Lieferant, Belegdatum (nicht in der
  Zukunft), Brutto > 0, Euro, Buchungsfall ist ein Aufwand (`wareneingang`,
  `werkzeug`, `gwg`, `buerobedarf`, `porto`, `software`, `fremdleistung`,
  `nebenkosten_geldverkehr` oder ein eigener Fall `aufwand_…`), Netto und USt
  je Satz ergeben den Bruttobetrag (wenn angegeben), dieselbe
  Rechnungsnummer des Lieferanten ist nicht schon freigegeben, GWG höchstens
  800 € netto, bei schon bezahlt ein Zahlungsdatum. Eine Gutschrift
  (`Belegtyp` 381) bucht seit v39 umgekehrt (siehe „Erstattungen,
  Lieferantengutschriften, Überzahlung“). **Regelbesteuerung** wird
  mit Meldung abgelehnt (Vorsteuer-Buchungsfälle `vorsteuer_19`/`vorsteuer_7`
  sind nur vorbelegt). Gebucht wird im Kontenrahmen des Belegdatums; offen am
  Belegdatum, schon bezahlt am Zahlungsdatum (eine Buchung Aufwand an Bank,
  Kasse oder PayPal).
- **Zahlung** nur für einen offen freigegebenen Beleg, im Kontenrahmen der
  Freigabe, nicht in der Zukunft und **nie mehr als offen** (vorsichtigste
  Variante; seit v39 eine Überzahlung nur ausdrücklich, siehe Punkt 14).
  Seit dem FiBu-Nachzug (19.12.2026) darf das Zahlungsdatum vor dem
  Belegdatum liegen (**Vorkasse**, siehe „FiBu-Nachzug“, seit v49 über
  Geleistete Anzahlungen, siehe „Vorkasse und Zahlstatus“); ein optionaler
  Buchungstext ersetzt den Standardtext. Gebühr (Bank oder PayPal) als eigene
  Buchung `nebenkosten_geldverkehr`. Zahlungsstorno wie in J1: die ganze
  Zahlung mit ihrer Gebühr.
- **Storno des Belegs** bedeutet „falsch erfasst“: jede noch nicht
  gegengebuchte Buchung des Belegs wird gespiegelt (Freigabe als `Storno`,
  Zahlungen als `Zahlungsstorno`), Status `storniert`, Saldo 0. Erstattungen
  und Gutschriften des Lieferanten sind kein Storno (seit v39 eigene Wege).
- **Offene Verbindlichkeiten** = Saldo je Beleg auf seinem
  Verbindlichkeitenkonto (Haben +, Soll −) aus dem Journal.
- **Vorbefüllung**: ZUGFeRD/Factur-X-PDF, XRechnung CII und UBL. Das PDF
  wird **nicht** als Ganzes geladen: ElagER sucht in den Rohbytes nur die
  Ströme eingebetteter Dateien (`/EmbeddedFile` oder XML-Subtyp), entpackt
  jeden Flate-Strom mit harter Grenze und für das ganze PDF mit einem
  Gesamtbudget (höchstens 16 Kandidaten); Objektströme (`/ObjStm`) und
  XRef-Ströme werden nie entpackt (Schutz vor Kompressionsbomben). Gelesen
  wird außerhalb der async-Worker (`spawn_blocking`); XML ohne DTD (keine externen
  Entitäten), höchstens 5 MB und 200 000 Knoten; Dateien bis 20 MB.
  Lieferant per USt-IdNr., sonst IBAN (Adresse oder ihre Bankkonten), sonst
  genauer Name – nur ein eindeutiger Treffer zählt. Bestellung per
  `OrderReference` = Nummer `BE…`, Projekt nur wenn ihre Positionen genau ein
  Projekt nennen. Gutschriften (Typ 381; Hinweis auf den Bezug), fremde Währung, Sätze außer 19/7/0 %
  und abweichende Summen erscheinen als Hinweis. Der Typcode wird als
  `Belegtyp` gespeichert, die Art der Lieferantenzuordnung als `Zuordnung`
  (`ustid`, `iban`, `name`, `manuell`).
- **Warnungen vor der Freigabe** (Detail und Sicherheitsabfrage, auch für
  IMAP-Belege): Lieferant nur über den Namen zugeordnet; IBAN der Rechnung
  ist keine hinterlegte Bankverbindung des Lieferanten (Adresse oder seine
  Bankkonten) oder es ist keine hinterlegt; bei einer Gutschrift ein noch
  offener Ursprungsbeleg (keine Verrechnung, v39). Die IBAN der
  Rechnung bleibt im Schnappschuss des Belegs, die Adresse wird nie
  geändert.
- **Eingangsdatum**: nur im Jahr der Belegnummer änderbar (sonst verwerfen
  und neu erfassen).
- **IMAP**: Mailkonto aktiv, mit IMAP und Zweck „Eingangsrechnungen“ (kein
  Rückgriff auf andere Konten); Ordner `Ordner_Eingang`, sonst INBOX; die
  letzten 30 Tage, ohne \Deleted, höchstens 500 Mails je Lauf. Läuft im
  selben Lauf wie der Antwortabruf (`[Mail] Antwortabruf`) und auf Knopfdruck.
  Belege einer Mail und ihre Zeile in `elager_eingang_mail` in einer
  Transaktion; eine Mail ohne Message-ID bekommt `sha256:<Inhalt>@elager`.
  **Doppelschlüssel** (nach dem Review von #187): SHA-256 der Message-ID
  (`Mail_Key`) plus SHA-256 des Inhalts (der übernommenen Anhänge, sonst der
  ganzen Mail); je Beleg eindeutig (`Mail_Key`, `Anhang_Nr`,
  `Datei_SHA256`). Feste Schlüssellängen, damit die eindeutigen Indizes auch
  auf MariaDB passen; fehlt dort ein eindeutiger Index nach dem Upgrade,
  wird die Version nicht erhöht. Dieselbe Message-ID mit anderem Inhalt wird
  neu erfasst, mit dem Hinweis „auf Doppel prüfen“ in der Bemerkung.
  Ein Anhang, der sich nicht lesen lässt, wird trotzdem Beleg (ohne
  Vorbefüllung, Grund in der Bemerkung). Hat eine Mail passende Anhänge,
  aber keiner wird Beleg (leer, zu groß), oder schlägt die Erfassung fehl,
  wird sie als `fehler` mit Grund vermerkt, **nicht** verschoben und nicht
  von selbst erneut versucht (kein Dauerfehler); die Oberfläche zeigt sie
  unter „Mails zum Prüfen“ mit „Erneut abrufen“.
  Verschieben nach `ElageR/erfasst` (wird angelegt) oder in den
  Projektordner – diesen nur, wenn der Mail-Schalter des Projekts an ist,
  sein Ordner bereit ist und **auf demselben Konto** liegt wie die
  Eingangsrechnungen; der Abruf legt Projektordner nie an und ändert den
  Projektmail-Zustand nicht. Zweistufig wie in #184 (Kopie vermerkt als
  `kopiert`, nie zweimal kopiert), ohne UIDPLUS nie EXPUNGE, nur \Deleted.
  Scheitert das Verschieben, bleibt die Mail (`offen` mit Fehlertext) im
  Posteingang und wird beim nächsten Lauf verschoben (ohne neuen Beleg).
- **Rechte**: REST unter `/api/sales/incoming…` mit dem Recht wie die übrige
  Buchhaltung (`einstellungen`); MCP lesend frei, alles Schreibende
  (auch `update_incoming_document`) nur mit `confirm: true` und als
  zerstörend gekennzeichnet; offene Verbindlichkeiten werden vollständig
  geliefert (keine stille Kappung); der KI-Chat der
  Oberfläche bekommt keine schreibenden Werkzeuge.

Gewählte Konten (vorbelegt in `data/kontenrahmen/skr03.csv`/`skr04.csv`,
bestehende Installationen bekommen sie einmal ergänzt, ohne Änderungen des
Nutzers zu überschreiben):

| Buchungsfall | SKR03 | SKR04 | Bemerkung |
| --- | --- | --- | --- |
| `paypal` | 1210 | 1810 | eigenes Finanzkonto wie ein Bankkonto (Bestand, abstimmbar), **nicht** das Geldtransitkonto 1360/1460 (Saldo dort stets 0); **Steuerberater prüft**; SKR03 1210 fehlt in der GnuCash-Vorlage |
| `verbindlichkeiten` | 1600 | 3300 | Verbindlichkeiten aus Lieferungen und Leistungen (Kreditoren-Sammelkonto) |
| `wareneingang` | 3200 | 5200 | Wareneingang / Material |
| `werkzeug` | 4985 | 6845 | Werkzeuge und Kleingeräte |
| `gwg` | 4855 | 6260 | Sofortabschreibung GWG (bis 800 € netto) |
| `buerobedarf` | 4930 | 6815 | Bürobedarf |
| `porto` | 4910 | 6800 | Porto |
| `software` | 4964 | 6837 | SKR04 „Aufwendungen für die zeitlich befristete Überlassung von Rechten (Lizenzen)“; SKR03 4964 **Steuerberater prüft** |
| `fremdleistung` | 3100 | 5900 | Fremdleistungen; SKR03 3100 **Steuerberater prüft** |
| `vorsteuer_19` / `vorsteuer_7` | 1576 / 1571 | 1406 / 1401 | nur vorbereitet (Regelbesteuerung); SKR03 **Steuerberater prüft** |

`nebenkosten_geldverkehr` (Bank- und PayPal-Gebühren) gibt es seit J1.
SKR04-Bezeichnungen sind gegen die GnuCash-Vorlage SKR04 geprüft; die
SKR03-Vorlage von GnuCash ist nur Beta, Nummern, die dort fehlen, sind als
„Steuerberater prüft“ markiert.

### Privateinlage, Eigenbeleg und Einlagebeleg (v37, Nutzer 18.12.2026)

- **Privat bezahlt (Privateinlage):** Zahlungsart `privat` am Eingangsbeleg.
  Die Freigabe bucht **Aufwand an Privateinlagen** (neuer Buchungsfall
  `privateinlage`, SKR03 1890, SKR04 2180, „Steuerberater prüft“; bestehende
  Installationen bekommen ihn einmal ergänzt, Marker `konto_cases_v37`). Keine
  Verbindlichkeit, der Beleg gilt als bezahlt, `Bezahlt_Am` = Belegdatum oder
  das eingetragene Datum. Eine Zahlung lässt sich nicht mehr buchen; der Storno
  spiegelt die Buchung (Privateinlagen an Aufwand).
- **Eigenbeleg** (`Art` `eigenbeleg`): Ersatz für **einen** fehlenden
  Originalbeleg (verloren, Barkauf ohne Quittung). ElagER erzeugt aus Datum,
  Verkäufer/Empfänger (Adresse oder freier Name), Positionen, Summe, **Grund**
  (Pflicht), Projekt, Buchungsfall und Zahlungsart ein PDF „Eigenbeleg“ mit
  Nummer `EB…`, Erstelldatum, Ersteller und Zeile „Ort, Datum, Unterschrift“
  (Vorlage `assets/invoice/eigenbeleg.typ`, eigene Vorlage
  `vorlage/eigenbeleg.typ` im Rechnungsordner). Das PDF wird die Datei des
  Belegs (BLOB, SHA-256), Status `neu`, dann normale Freigabe. Ist eine
  Zahlungsart gewählt, gilt ohne Angabe das Belegdatum als Zahltag. Was das
  PDF zeigt, bleibt fest (Prüfung nach `check_form` gegen den gespeicherten
  Stand): Lieferant/Name, Zahlungsart, Zahltag, Buchungsfall, Projekt,
  Belegdatum, Beträge und `Bemerkung` (Grund) – sonst verwerfen und neu
  erstellen. Einzige Ausnahme: Stand beim Eigenbeleg nur ein freier Name,
  darf eine Adresse nachgetragen werden, deren Name diesem Namen entspricht
  (Groß-/Kleinschreibung und Leerzeichen egal); der Name im Beleg bleibt der
  des PDFs. Änderbar bleiben Text, Fälligkeit und Rechnungsnummer. Längen:
  Name ≤ 150, Text ≤ 250, Grund ≤ 500, Bemerkung ≤ 2000, Bezeichnung ≤ 250
  Zeichen – längere Eingaben lehnt ElagER ab, statt sie still zu kürzen. Die
  Freigabe warnt „Eigenbeleg – nur in Ausnahmefällen anerkannt“.
- **Einlagebeleg** (`Art` `einlagebeleg`, Sacheinlage): Waren, die der Inhaber
  privat gekauft hat und dem Betrieb überlässt. Positionen mit Wert =
  privater Brutto-Einkaufspreis, Verkäufer und Kaufdatum; die privaten
  Kaufbelege als **Anhänge** (`elager_eingangsbeleg_anhang`). PDF
  „Einlagebeleg“ mit Summe, Hinweis „Sacheinlage aus dem Privatvermögen“ und
  Unterschriftszeile. Immer `Zahlung_Privat`; gebucht wird bei der Freigabe
  **eine** Buchung über die Summe: Buchungsfall des Belegs (Vorgabe
  `wareneingang`) an Privateinlagen. Das ist die einfachste GoBD-saubere
  Variante: ein Beleg, eine Buchung, Belege als Anhang. Verschiedene
  Aufwandsarten sind getrennte Einlagebelege. Die Adresse des Inhabers
  (Einlegender) ist schon beim Erstellen Pflicht – sie steht im PDF und die
  Freigabe braucht sie; sie bekommt wie jeder Lieferant eine
  Kreditorennummer, auf der nie etwas offen steht.
- **Positionen aus Lagerbewegungen:** Vorschläge sind Zugänge, deren Grund
  das Wort „Einlage“ nennt (auch „Sacheinlage“, „Privateinlage“; nicht
  „Einlagerung“, „einlagern“). Mit Projekt zählt die `Projekt_ID` der
  Bewegung; nur ohne sie „Projekt <id>“ im Grund als ganze Zahl („Projekt 4“
  ist nicht 40). Dazu Entnahmen für das Projekt – aber nicht, wenn derselbe
  Teil (Variante) schon als Einlage-Zugang vorgeschlagen ist (dieselbe Ware
  nur einmal, der Zugang zuerst). Die Position merkt sich `bewegung_id`; eine
  Bewegung steckt höchstens in einem Einlagebeleg (neu oder freigegeben),
  Vorschläge zeigen ihn an. Wert, Verkäufer und Kaufdatum trägt der Nutzer
  ein (das Datum der Lagerbuchung ist nur Hinweis, kein Kaufdatum).
- **Anhänge** (`elager_eingangsbeleg_anhang`: `Eingangsbeleg_ID`, `Nr`,
  `Datei`, `Datei_Name`, `Datei_Typ`, `Datei_SHA256`, `Erfasst_Von`): nur an
  einen Beleg mit Status `neu` und mit neuer Nummer (Trigger), nie geändert
  oder gelöscht; höchstens 20 je Beleg, 20 MB je Datei, 40 MB zusammen.
- Beide fließen über `Projekt_ID` in das Ergebnis je Projekt ein. Eigen- und
  Einlagebeleg ersetzen keine Prüfung durch den Steuerberater.
- **PDF in der Schreibtransaktion:** Nummer, Beleg, PDF und Anhänge entstehen
  in einer Transaktion (alles oder nichts). Das Typst-Rendern läuft darin und
  hält den Nummernkreis so lange gesperrt (Bruchteile einer Sekunde) – bewusst
  in Kauf genommen.
- **Upgrade v35/v36 → v37:** Die neuen Spalten kommen per `ALTER TABLE`; ihre
  CHECKs (`Zahlung_Privat`, `Art`) setzt ElagER auf PostgreSQL und
  MariaDB/MySQL als benannte Constraints `elager_eingangsbeleg_privat_ck`
  bzw. `…_art_ck` nach (einmal; PostgreSQL prüft den Namen, MariaDB als
  TRY-Schritt). SQLite kann einer bestehenden Tabelle keinen CHECK geben:
  dort bleiben die Spalten nach einem Upgrade ungeprüft; ElagER schreibt nur
  gültige Werte, die Sperr-Trigger halten sie fest.

## Auswertungen

- **Offene Posten** je Kunde und Rechnung (Saldo ≠ 0), mit Fälligkeit und
  Tagen überfällig.
- **Kontoblatt** eines Kontos bzw. Personenkontos mit laufendem Saldo
  (umgesetzt in J3).
- **Summen- und Saldenliste** je Periode (umgesetzt in J3).
- **Einnahmen-Überschuss-Rechnung (EÜR)** (Nutzer, 15.12.2026; umgesetzt in J3,
  Regeln unter „Umsetzung J3“): Betriebseinnahmen und -ausgaben nach
  Zahlungsdatum aus den Buchungen auf Bank/Kasse/PayPal, je Monat und Jahr,
  gegliedert nach den Erlös- bzw. Aufwandskonten. Forderungen zählen erst, wenn
  sie bezahlt sind. Die Zuordnung der Konten zu den Zeilen der Anlage EÜR steht
  als Spalte `EUER_Zeile` im Kontenrahmen (Nutzer, 18.12.2026; Steuerberater
  prüft); das Formular selbst füllt der Steuerberater bzw. ELSTER aus.
- **Ergebnis je Projekt** (Nutzer, 18.12.2026; umgesetzt mit `feat/projekt-ergebnis`,
  `src/domain/projectresult.rs`): was ein Kundenprojekt eingebracht hat, als
  **interne Auswertung**, keine Steuerberechnung (die Gewinnermittlung kommt
  mit der EÜR in J3). Quelle ist allein das Journal; Entwürfe und Belege mit
  Status `neu` haben keine Buchungen und zählen nicht.
  - **Zuordnung:** Rechnung (`Art` Rechnung, ausgestellt) über ihr
    `Projekt_ID`; Eingangsbeleg (freigegeben oder storniert) über sein
    `Projekt_ID`, sonst über `Bestellung_ID`, wenn die Positionen der
    Bestellung genau ein Projekt nennen (`bestellen.Projekt_ID`). Nennt die
    Bestellung mehrere Projekte, wird der Beleg **nicht** gezählt und als
    „nicht eindeutig“ gemeldet (bei jedem der genannten Projekte und in der
    Übersicht); Abhilfe: Projekt am Beleg eintragen.
  - **Erlöse:** die Erlösbuchungen (`erloese_…`) der Rechnungen, mit
    Vorzeichen über das Forderungskonto (Soll Forderungen = Erlös); das Storno
    (Gegenbuchung mit `Rechnung_ID` der stornierten Rechnung) gleicht aus,
    gewährtes Skonto (`skonto_…`) mindert. Umsatzsteuerbuchungen zählen nicht:
    als Kleinunternehmer ist der Erlös brutto, bei Regelbesteuerung netto –
    die Auswertung folgt der Buchung und zeigt die Basis (`brutto`/`netto`)
    nach der Betriebs-Einstellung des Tages. **Bekannte Grenze:** Die Basis
    kommt aus der heute gültigen Firmenversion; wechselt der Betrieb die
    Besteuerung, mischt ein Zeitraum über den Wechsel brutto und netto
    gebuchte Belege unter einer Basis.
  - **Aufwand:** die Aufwandsbuchungen der Eingangsbelege (ihr Buchungsfall,
    Gebühren), Storni negativ; Zahlungen, Verbindlichkeiten und Vorsteuer
    zählen nicht. Gegliedert nach Material (`wareneingang`), Fremdleistung,
    Werkzeug/GWG und Sonstiges. Gebühren von Zahlungseingängen auf Rechnungen
    des Projekts zählen als sonstiger Aufwand.
    Wareneingänge ohne Rechnung, Rücknahmen (`we_re_ruecknahme`) und Ausgleichsbuchungen (`we_re_ausgleich`)
    zählen nicht – das Projekt trägt den Rechnungsbetrag.
  - **Ergebnis** = Erlöse − Aufwand; **Marge** = Ergebnis / Erlöse in %
    (eine Nachkommastelle, ohne Erlöse keine). Gerechnet mit `Decimal`, keine
    Gleitkommasummen.
  - **Davon bezahlt / offen:** Zahlungen im Zeitraum (Zahlung − Zahlungsstorno;
    bei schon bei der Freigabe bezahlten Belegen die Freigabe selbst) und der
    offene Saldo auf Forderungen bzw. Verbindlichkeiten **am Ende des
    Zeitraums** (alle Buchungen bis `bis`). Diese Beträge sind immer brutto;
    ein negativer offener Betrag einer Rechnung ist ein Guthaben des Kunden.
  - **Zeitraum** (optional, `von`/`bis`): Belegdatum der **Buchungen**; ein
    Beleg ohne Buchung im Zeitraum fehlt. Ein Storno in einem späteren
    Zeitraum mindert also diesen, nicht den der Rechnung (wie im Journal).
  - REST `GET /api/sales/projects/{id}/result` und
    `GET /api/sales/project-results?sort=ergebnis|erloese|aufwand|marge|projekt&aufsteigend=true`
    (Recht wie die Buchhaltung: `einstellungen`), MCP `project_result`
    (lesend). Oberfläche: Reiter „Ergebnis“ im Projekt (nur mit dem Recht)
    und „Ergebnis je Projekt“ unter Verkauf → Buchhaltung. Keine DDL-Änderung.

## Umsetzung J3 (DDL v38, `feat/fibu-j3`, 18.12.2026)

Interne Auswertungen, überall gekennzeichnet: **„Interne Auswertung – keine
Steuerberatung“**.

### Vollständiger Kontenrahmen (Nutzer, 18.12.2026)

- Quellen, lokal eingelesen (nur Nummer, Bezeichnung, Typ und Klasse):
  - **SKR04:** GnuCash-Vorlage `acctchrt_skr04` (vollständig; GnuCash,
    <https://github.com/Gnucash/gnucash>, Lizenz GPL-2.0-or-later), ergänzt um
    die SKR04-Liste von scka-de/german-accounting
    (<https://github.com/scka-de/german-accounting>, MIT, Copyright (c) 2026
    german-accounting contributors).
  - **SKR03:** Vereinigung der scka-Liste mit der GnuCash-Vorlage
    `acctchrt_skr03` (dort nur „beta“). **Auch so ist SKR03 nicht der
    vollständige DATEV-Kontenrahmen** (gut 300 statt mehrerer tausend Konten);
    fehlende Konten trägt man in der Kontenzuordnung ein, sie kommen dann mit
    Quelle `zuordnung` in den Kontenrahmen.
  - Die Konten der bisherigen Kontenzuordnung (`skr03.csv`/`skr04.csv`) haben
    immer Vorrang: Nummer und Bezeichnung bleiben (u. a. 8195/4185, 1890/2180,
    PayPal 1210/1810, alle J2-Konten).
- Dateien `data/kontenrahmen/skr03_konten.csv` und `skr04_konten.csv`
  (`Kontenrahmen;Konto;Bezeichnung;Typ;Klasse;EUER_Zeile;Quelle`); Lizenzen in
  `LICENSES/` und `REUSE.toml`.
- Einspielen beim Einrichten und bei jedem Upgrade idempotent: fehlende Konten
  werden angelegt, vorhandene nie geändert oder gelöscht. In der Oberfläche
  änderbar sind nur Typ und EÜR-Zeile (`PUT /api/sales/accounts/{id}`).
- Neuer Buchungsfall `privatentnahme`: SKR03 1800 / SKR04 2100 „Privatentnahmen
  allgemein“ (**Steuerberater prüft**). Privatentnahmen und Privateinlagen sind
  Unterkonten des Eigenkapitals und haben in beiden Rahmen den Typ `passiv`
  (Review #191; scka führte SKR03 1800 als `aktiv`). Die übrigen Privatkonten
  (z. B. SKR03 1810 ff.) behalten den Typ ihrer Quelle – Steuerberater prüft.
- Der Import einer Kontenzuordnung (CSV) und `set_account` tragen ein Konto,
  das im Kontenrahmen fehlt, mit Quelle `zuordnung` nach.

### Manuelle Buchungen (Eigenbeleg)

- Belegart `Eigenbeleg`, Belegnummer = Buchungsnummer, Pflichttext höchstens 60
  Zeichen (länger wird abgewiesen, nicht gekürzt), Betrag > 0, Belegdatum nicht
  in der Zukunft und nicht in einer festgeschriebenen Periode, optional Projekt
  (`Projekt_ID`). Konten des am Belegdatum gültigen Kontenrahmens.
- Vorlagen (Nutzer, 18.12.2026), Konten aus der Kontenzuordnung:

  | Vorlage | Soll | Haben | Buchungsfall |
  | --- | --- | --- | --- |
  | frei | Konto | Gegenkonto | `manuell` |
  | Privatentnahme | `privatentnahme` | Bank/Kasse/PayPal | `privatentnahme` |
  | Privateinlage (Geld) | Bank/Kasse/PayPal | `privateinlage` | `privateinlage` |
  | Geldtransit | nach (Bank/Kasse/PayPal) | von | `geldtransit` |
  | Nebenkosten des Geldverkehrs (J4) | `nebenkosten_geldverkehr` | Bank/Kasse/PayPal | `nebenkosten_geldverkehr` |
  | Korrekturbuchung | Konto | Gegenkonto, beide Aufwand oder beide Erlös | `korrektur` |

  Geldtransit wird direkt Konto an Konto gebucht (kein Transitkonto 1360/1460).
  Die Korrekturbuchung braucht einen Bezug (Buchungs- oder Belegnummer des
  Journals); der Text beginnt mit „Korr. <Bezug>:“. Forderungen und
  Verbindlichkeiten lassen sich nicht frei bebuchen (offene Posten laufen über
  Rechnung bzw. Eingangsbeleg). Die Kontonummern der Vorlagen: Steuerberater
  prüft.
- Unveränderbar wie jede Buchung; Korrektur nur per Storno (gespiegelte
  Buchung, Belegart `Storno`, `Storno_Von_ID`), und nur bei manuellen
  Buchungen – alle anderen storniert man über ihren Beleg.
- Recht: wie die übrige Buchhaltung `einstellungen` (alle `/api/sales/…`
  ändernden Aufrufe; ein eigenes Recht `buchhaltung` gibt es nicht – die
  mitgelieferte Rolle dieses Namens hat nur `bestellungen`).

### Kontoblatt und Summen- und Saldenliste

- **Kontoblatt:** alle Buchungen eines Kontos (optional eines Personenkontos
  über `adr_id`) im Zeitraum, mit Anfangssaldo vor `von`, laufendem Saldo
  (Soll − Haben), Summen und Endsaldo. Erfolgskonten (Ertrag/Aufwand) werden
  wie in der Summen- und Saldenliste erst ab dem 1.1. des `von`-Jahres saldiert
  (Feld `saldo_ab`, Hinweis in der Oberfläche; Review #191).
- **Summen- und Saldenliste** eines Monats oder Jahres: je Konto Anfangssaldo,
  Soll, Haben, Endsaldo. Bestandskonten tragen alles Vorherige vor;
  Erfolgskonten (Typ Ertrag/Aufwand) beginnen jedes Kalenderjahr bei 0.
- Es gibt **keinen Abschluss**: Das Ergebnis eines Jahres wird nicht auf das
  Kapitalkonto vorgetragen (für die EÜR nicht nötig); die Summe der
  Anfangssalden eines Folgejahres ist daher nicht 0.
- **Konten ohne Typ** (weder im Kontenrahmen noch über einen Buchungsfall der
  Zuordnung bekannt) zählen überall als Bestandskonten (Vortrag, in der EÜR
  „nicht erfasst“ mit Warnung). Der Typ wird bewusst nicht aus der
  Kontenklasse abgeleitet: Klassen bedeuten in SKR03 und SKR04 Verschiedenes
  und mischen teils Bestands- und Erfolgskonten (z. B. SKR04 Klasse 2/9).
  Ein vollständiger Kontenrahmen bringt den Typ mit; fehlt er, setzt man ihn in
  der Kontenliste.

### EÜR (Zuflussprinzip, § 4 Abs. 3 EStG)

Gezählt wird das Geld, das im Zeitraum geflossen ist, zum **Buchungsdatum**
(Spalte `Belegdatum` der Buchung; bei verspäteten Belegen der 1. des ersten
offenen Monats, das Datum des Belegs steht nur im Text):

- Geldkonto (Bank, Kasse, PayPal) gegen Erlöskonto = Einnahme, gegen
  Aufwandskonto = Ausgabe (z. B. bei Freigabe bezahlter Beleg, Bankgebühr).
- Geld gegen **Forderungen** (Zahlung einer Rechnung) ist Einnahme auf den
  Erlöskonten der Rechnung, anteilig nach ihren Ausstellungsbuchungen
  (centgenau). Forderungen zählen also erst bei Zahlung; Skonto bewegt kein
  Geld und zählt nicht.
- Geld gegen **Verbindlichkeiten** (Zahlung eines Eingangsbelegs) ist Ausgabe
  auf den Aufwandskonten des Belegs, ebenso anteilig.
- Geld gegen ein Steuerkonto (Vorsteuer, Umsatzsteuer) ist Ausgabe.
- **Privat bezahlt und Sacheinlage:** Aufwand gegen Privateinlagen zählt als
  Betriebsausgabe **zum Buchungsdatum (Freigabe)**. Begründung: Es fließt kein
  Geld des Betriebs, aber der Inhaber hat für den Betrieb bezahlt bzw. ihm
  Wirtschaftsgüter überlassen; der Aufwand ist im Betrieb angefallen. Ohne
  Geldfluss gibt es keinen späteren Zahlungszeitpunkt, an dem er sonst zählen
  könnte – der frühestmögliche und einzige Zeitpunkt im Journal ist die
  Buchung. Beim Einlagebeleg ist das Belegdatum der Tag der Einlage.
  (Steuerberater prüft, insbesondere die Bewertung der Sacheinlage.)
- Zwei Erlös- oder zwei Aufwandskonten gegeneinander (Korrekturbuchung)
  verschieben den Betrag zwischen den Konten.
- **Nicht erfasst** (eigens ausgewiesen): Privateinlagen und -entnahmen von
  Geld, Geldtransit, Geld gegen Konten ohne Typ Ertrag/Aufwand (Warnung:
  Kontotyp prüfen).
- Storni zählen mit umgekehrtem Vorzeichen im Monat ihres eigenen Datums.
- **WE/RE-Verrechnung (v43):** Das Einlagern (Wareneingang an WE/RE) bewegt
  kein Geld und zählt nicht. Den über WE/RE verrechneten Teil eines Belegs
  zählt die EÜR bei Zahlung als Ausgabe auf dem Konto `wareneingang`, schon
  bezahlte oder privat bezahlte Belege bei der Freigabe. Ausgleichsbuchungen
  (WE/RE an Aufwand) zählen nicht. Steuerberater prüft (siehe „Wareneingang
  ohne Rechnung“).
- **Vorkasse (v49):** Die Zahlung an den Lieferanten (Geleistete Anzahlungen
  an Bank, Kasse, PayPal bzw. Privateinlagen) ist der Abfluss: Ausgabe im
  **Monat der Zahlung**, anteilig auf den Aufwandskonten der Belege, die sie
  **bis zum Ende des Auswertungszeitraums** verrechnet haben (eine Anlage:
  unter „nicht erfasst“); der bis dahin nicht verrechnete Teil steht auf dem
  Anzahlungskonto (SKR03 1510 / SKR04 1180) mit Warnung. Eine spätere
  Verrechnung (im Folgejahr) ändert die EÜR früherer Zeiträume nicht – eine
  festgeschriebene Auswertung bleibt gleich. Eine Vorkasse **für
  Anlagevermögen** (`Anlage`) ist nie Ausgabe (unter „nicht erfasst“,
  `anlage`); die AfA zählt. Freigabe und Umbuchung (Verbindlichkeiten an
  Geleistete Anzahlungen) bewegen kein Geld und zählen nicht – ein vorab
  bezahlter Beleg zählt genau einmal. Ihr Storno mindert die Ausgabe in
  seinem Monat, aufgeteilt wie die Zahlung gezählt wurde (im Folgejahr wie
  am Ende des Zahlungsjahres). Steuerberater prüft.
- Je Monat und Jahr, gegliedert nach Konten; dazu Summen je **Zeile der Anlage
  EÜR** (Spalte `EUER_Zeile`). Die Zeilen werden **nur mit Bezeichnung, ohne
  Zeilennummer** geführt – die Nummern ändern sich von Jahr zu Jahr und waren
  aus keiner lokal vorhandenen Quelle zu belegen. Vorbelegt sind nur
  „Betriebseinnahmen als umsatzsteuerlicher Kleinunternehmer“ (8195/4185),
  „Waren, Rohstoffe und Hilfsstoffe einschließlich der Nebenkosten“
  (`wareneingang`), „Bezogene Fremdleistungen“ (`fremdleistung`) und seit
  v47 „AfA auf bewegliche Wirtschaftsgüter“ (`afa`, siehe „Anlagevermögen“); alles
  andere steht zunächst unter „ohne Zuordnung“ und wird in der Oberfläche je
  Konto zugeordnet (Hinweis in der EÜR-Ansicht). **Steuerberater prüft.**
- REST `GET /api/sales/euer?jahr=` bzw. `?von=&bis=`, CSV
  `GET /api/sales/euer.csv` (`;`, Dezimalkomma, UTF-8 mit BOM), MCP
  `euer_report`.

### Perioden festschreiben

- Art einmalig in Einstellungen → Betrieb (seit v24, durch Trigger fest).
- Nur **lückenlos vorwärts**: als Nächstes ist der Monat nach der letzten
  Festschreibung dran; die erste Festschreibung beginnt beim Monat der
  frühesten Buchung (ohne Buchungen: Vormonat). Nur abgelaufene Monate. Nie
  zurücknehmbar (Trigger auf UPDATE/DELETE, PostgreSQL auch TRUNCATE).
- Jede Buchung mit Belegdatum im festgeschriebenen Monat oder davor wird auf
  allen drei Datenbanken abgewiesen (Trigger auf `elager_buchung`, auch für
  direktes SQL).
- **Verspätete Belege (Nutzer, 18.12.2026, Review #191):** Liegt das Datum
  einer **automatischen** Buchung (Eingangsbeleg-Freigabe, Zahlungseingang und
  -ausgang, Stornos, Rechnung ausstellen) in einem festgeschriebenen Monat,
  bucht `journal::post` zentral zum **1. des ersten offenen Monats** (höchstens
  heute; nie in die Zukunft, nie in einen festgeschriebenen Monat). Das
  Belegdatum bleibt am Beleg und steht im Buchungstext („… (Beleg vom
  TT.MM.JJJJ)“, auf 60 Zeichen gekürzt). Die Freigabe-Zusammenfassung zeigt den
  Hinweis als Warnung; die Zahlungsdialoge fragen vorher nach
  (`GET /api/sales/periods/booking-date?datum=`). EÜR, Kontoblatt und Summen-
  und Saldenliste zählen das Buchungsdatum. Rechnungen werden mit heutigem
  Datum ausgestellt und sind daher nie betroffen.
- **Manuelle Buchungen** und ihr Storno mit einem Datum im festgeschriebenen
  Monat werden weiter abgewiesen – dort wählt der Nutzer das Datum selbst.
- Buchen und Festschreiben laufen nie gleichzeitig: `journal::post` nimmt
  eine gemeinsame Sperre auf die Zeilen von `elager_firma` (PostgreSQL
  `FOR SHARE`, MariaDB `LOCK IN SHARE MODE`), das Festschreiben sperrt sie
  exklusiv (`FOR UPDATE`); SQLite serialisiert Schreiber ohnehin.
- „Heute“ ist für ElagER das lokale Datum des Servers; der Trigger von
  `elager_periode` vergleicht mit dem Datum der Datenbank. Um Mitternacht am
  Monatsende können beide kurz abweichen: dann weist der Trigger ab, was ElagER
  erlaubt hätte (nie umgekehrt, solange die Datenbankuhr nicht nachgeht).
- *Von Hand:* Warnung bei offenen Monaten, die älter als zwei Monate sind.
  *Automatisch:* der Server schreibt stündlich jeden Monat fest, dessen Frist
  (Tage nach Monatsende) abgelaufen ist, der Reihe nach (Benutzer
  „ElagER (automatisch)“); von Hand festschreiben geht in beiden Arten. Die
  Automatik beginnt erst, **wenn mindestens ein Monat von Hand festgeschrieben
  wurde** (sonst tut sie nichts, die Oberfläche sagt es). Einen Monat mit
  Eingangsbelegen im Status `neu` oder Rechnungs-/Angebotsentwürfen mit Datum
  darin überspringt sie nicht, sondern **hält dort an** (lückenlos) und nennt
  den Grund in Protokoll und Oberfläche (Nutzer, 18.12.2026).
- Oberfläche (Verkauf → Buchhaltung → Perioden) mit Zusammenfassung
  (Buchungen und Summe des Monats, nicht freigegebene Eingangsbelege und
  Rechnungsentwürfe bis Monatsende) und Sicherheitsabfrage; REST
  `GET /api/sales/periods`, `GET /api/sales/periods/{JJJJ-MM}/summary`,
  `POST /api/sales/periods/lock` (`confirm: true`). **Kein MCP-Werkzeug zum
  Festschreiben**; `period_status` liest nur.

### Nachgereichte Anhänge an Eigen- und Einlagebelegen (Nutzer, 18.12.2026)

`POST /api/sales/incoming/{id}/attachments` (Multipart, Dateien `anhang`,
`confirm=true`) und MCP `add_incoming_attachments` (Base64, `confirm: true`):
nur solange der Beleg den Status `neu` hat; fortlaufend nummeriert, SHA-256 je
Anhang, höchstens 20 je Beleg und 40 MB zusammen, eine `.pdf` muss mit `%PDF`
beginnen, dieselbe Datei nicht zweimal. Das gerenderte Beleg-PDF bleibt
unverändert. Entfernen eines Anhangs gibt es bewusst nicht (der Sperr-Trigger
verbietet Löschen, und es entstünden Nummernlücken): ein falscher Beleg wird
verworfen und neu erstellt. Nach der Freigabe: Nachweise (nächster Abschnitt).

### Nachweise an freigegebenen Belegen (v53, Nutzer 21./22.12.2026)

Unterlagen, die erst nach der Buchung kommen (Originalrechnung nach einem
Eigenbeleg, unterschriebener Scan, Lieferschein), werden als **Nachweis** an
den Beleg gehängt – an jeden Eingangs-, Eigen- oder Einlagebeleg mit Status
`neu` oder `freigegeben`, nicht an `storniert` oder `verworfen`.

- **Speicherung:** in `elager_eingangsbeleg_anhang` wie die Anhänge (BLOB),
  mit `Nachweis_Nr` (laufend je Beleg, angezeigt als N1, N2 …; NULL = gewöhnlicher
  Anhang), `Nr` (Anhangnummer, Download über
  `GET /api/sales/incoming/{id}/attachments/{nr}`), `Datei_SHA256`,
  `Datei_Name`, `Datei_Typ`, `Groesse`, `Erfasst_Am`, `Erfasst_Von` und
  optional `Bemerkung` (≤ 500 Zeichen). Eindeutig je
  `Eingangsbeleg_ID`+`Nachweis_Nr`. Höchstens 20 Nachweise je Beleg, 20 MB je
  Datei, 40 MB zusammen; eine `.pdf` muss mit `%PDF` beginnen; dieselbe Datei (SHA-256) wie
  die Belegdatei, ein Anhang oder ein anderer Nachweis wird abgelehnt.
- **Nichts am Beleg ändert sich:** Status, Betrag, Buchungen, Belegdatei (auch
  das PDF eines Eigen-/Einlagebelegs) bleiben; die Zeile von
  `elager_eingangsbeleg` wird nicht angefasst.
- **Nur anfügen:** Die Sperr-Trigger (`elager_eingangsbeleg_anhang_lock_*`,
  SQLite, PostgreSQL, MySQL/MariaDB) erlauben INSERT eines gewöhnlichen
  Anhangs nur bei `neu`, eines Nachweises bei `neu` oder `freigegeben` und
  nie mit Ungültig-Vermerk; kein DELETE; kein UPDATE außer dem einmaligen
  Setzen von `Ungueltig_Am`, `Ungueltig_Von`, `Ungueltig_Grund` an einem
  Nachweis (Zeitpunkt und nicht leerer Grund Pflicht, danach fest). Es gibt
  keinen REST-Aufruf, kein MCP-Werkzeug und keinen Knopf zum Ersetzen oder
  Löschen.
- **Protokoll:** INSERT und Ungültig-Vermerk stehen in `elager_audit`
  (Tabelle, Zeile, Benutzer, Zeit; die Zeile trägt den Hash), das Server-Log
  nennt Beleg, Nummer, Dateiname, Größe und SHA-256.
- **REST:** `POST /api/sales/incoming/{id}/proofs` (Multipart: `nachweis` =
  eine Datei, `bemerkung`, `confirm=true`),
  `POST /api/sales/incoming/{id}/proofs/{n}/invalid` (`{"grund", "confirm": true}`);
  Recht `einstellungen` wie die Freigabe (über MCP wie alle Belegwerkzeuge der
  Zugang der Instanz plus Bestätigung). `GET /api/sales/incoming/{id}`
  liefert `nachweise` (Nummer, Datei, SHA-256, Größe, Zeit, Benutzer,
  Bemerkung, `gueltig`, Ungültig-Vermerk); `anhaenge` enthält nur noch die
  gewöhnlichen Anhänge.
- **MCP:** `add_receipt_proof` (eine Datei als Base64, `bemerkung`) und
  `mark_receipt_proof_invalid` (`nachweis_nr`, `grund`) – beide in
  `CONFIRM_TOOLS` (L14): ohne `confirm: true` nur Vorschau (Nummer,
  SHA-256, Größe bzw. der jetzige Nachweis), nichts geschrieben.
- **Oberfläche:** im Beleg Abschnitt „Nachweise“ mit Nummer, Datei, SHA-256
  (kurz, Kopieren), Zeit, Benutzer, Status; „Nachweis nachreichen“ (Datei,
  Bemerkung, Rückfrage) und „Als ungültig markieren“ (Grund Pflicht); ein
  ungültiger bleibt durchgestrichen mit Grund sichtbar.
- **DATEV:** Der Buchungsstapel enthält keine Belegdateien; Nachweise ändern
  ihn nicht.

### IMAP-Abruf: eigene Rechnungen (Nutzer, 18.12.2026, Review #191)

„Mails abrufen“ übernimmt keinen Anhang, der ein eigener Beleg ist:

- der **Verkäufer ist der eigene Betrieb** (gleiche USt-IdNr. wie
  `elager_firma` oder IBAN eines eigenen Bankkontos; verglichen ohne
  Leerzeichen, Bindestriche und Punkte, in Großbuchstaben), oder
- die Datei ist **dieselbe (SHA-256)** wie das PDF einer eigenen Rechnung,
  Gutschrift oder Stornorechnung, eines Angebots oder einer Bestellung.

Der Absender allein entscheidet nichts: Eine Lieferantenrechnung, die von
einer eigenen Adresse weitergeleitet wird, wird erfasst. Seit dem
FiBu-Nachzug (19.12.2026) wird außerdem die **Kopie einer eigenen
ausgehenden Mail** übersprungen – Absender ist genau die Adresse eines
eigenen Mailkontos, und die Mail ist nicht (An/Cc) an das Konto der
Eingangsrechnungen gerichtet (die BCC-Kopie einer eigenen Rechnung); sowie
eine Rechnung mit der **eigenen Steuernummer** als Verkäufer (ein
Kleinunternehmer hat keine USt-IdNr.). Hat eine Mail nur
eigene Belege, gibt es statt eines Eingangsbelegs einen Eintrag im
Abruf-Protokoll (Status `uebersprungen`); die Mail bleibt im Posteingang.
„Erneut abrufen“ geht auch für übersprungene Mails. Anlass: die eigene
Rechnung RE2026-0002 (BCC-Kopie) war als EB2026-0001 übernommen worden.

## Erstattungen, Lieferantengutschriften, Überzahlung (DDL v39, `feat/fibu-erstattungen`, 18.12.2026)

Offene Punkte 10, 11, 14 und 19. Neue Belegarten im Journal braucht es nicht:
eine Erstattung ist eine `Zahlung` in Gegenrichtung, die Freigabe einer
Lieferantengutschrift trägt die schon vorhandene Belegart `Gutschrift` (mit
`Eingangsbeleg_ID`). DDL v39 ergänzt nur `elager_eingangsbeleg.Bezug_ID`
(ursprünglicher Beleg einer Gutschrift; SQLite/MariaDB per `ALTER TABLE` mit
Prüfung danach, PostgreSQL `ADD COLUMN IF NOT EXISTS`; vor den Sperr-Triggern,
die die Spalte ab der Freigabe sperren).

| Vorgang | Soll | Haben | Belegart | Betrag |
| --- | --- | --- | --- | --- |
| Guthaben des Kunden erstatten (Punkt 10) | Forderungen (Debitor) | Bank, Kasse bzw. PayPal | `Zahlung` (Buchungsfall `bank`/`kasse`/`paypal`) | höchstens das Guthaben |
| Freigabe einer Lieferantengutschrift (Typ 381, Punkt 11) | Verbindlichkeiten (Kreditor) | Aufwand (Buchungsfall des Belegs) | `Gutschrift` | Brutto |
| Freigabe einer Gutschrift, Geld schon erhalten | Bank, Kasse bzw. PayPal | Aufwand (Buchungsfall) | `Gutschrift` | Brutto |
| Erstattung durch den Lieferanten („Erstattung erhalten“, Punkte 11 und 14) | Bank, Kasse bzw. PayPal | Verbindlichkeiten (Kreditor) | `Zahlung` | höchstens das Guthaben |
| Überzahlung an einen Lieferanten (Punkt 14) | Verbindlichkeiten (Kreditor) | Bank, Kasse bzw. PayPal | `Zahlung` | mehr als offen, nur ausdrücklich |
| Storno einer Erstattung | Gegenbuchung (`Zahlungsstorno`, `Storno_Von_ID`) | | | |

- **Guthaben erstatten** (`journal::refund`): an einer Rechnung (Art
  `Rechnung`, Status ausgestellt, bezahlt oder storniert) mit negativem Saldo;
  Betrag höchstens das Guthaben (leer: das ganze), Datum nicht in der Zukunft
  und nicht vor der letzten Buchung der Rechnung; eigenes Bankkonto und Konto
  des Kunden wie bei der Zahlung. Danach Saldo 0 (oder der Rest), offene Posten
  stimmen; eine stornierte Rechnung bleibt storniert. Storno über „Zahlung
  stornieren“ (`cancel_payment`, im Text „Storno Erstattung“).
- **Lieferantengutschrift**: Belegtyp 381 aus der E-Rechnung (ZUGFeRD,
  XRechnung erkennen ihn; dort fest) oder von Hand (380/381); optional
  `Bezug_ID` = ursprünglicher Eingangsbeleg. Der Bezug muss freigegeben, keine
  Gutschrift und vom selben Lieferanten sein; ohne Projekt übernimmt die
  Gutschrift das Projekt des Ursprungs. Die Gutschriften auf einen Beleg dürfen
  zusammen nicht mehr als sein Brutto sein; die Freigabe sperrt dazu den
  Ursprung (`FOR UPDATE`), gleichzeitige Freigaben und sein Storno laufen
  nacheinander. Mit Bezug übernimmt die Gutschrift auch dessen Bestellung,
  wenn keine angegeben ist. Ein Storno des Ursprungs storniert seine
  Gutschriften nicht (Warnung vorher und in der Antwort). Eine Gutschrift hat keinen
  Zahlungs-, nur einen Erstattungsweg. Ihr Saldo ist negativ (Guthaben beim
  Lieferanten) und steht so in den offenen Verbindlichkeiten.
- **Nicht geraten, abgewiesen:** eine Gutschrift, die selbst privat bezahlt
  ist, ein Eigen- oder Einlagebeleg ist oder sich auf einen privat bezahlten
  Beleg bzw. Eigen-/Einlagebeleg bezieht. Ob sie die Privateinlage mindert oder
  eine Privatentnahme ist, ist steuerlich nicht festgelegt (offener Punkt 20).
- **Keine Verrechnung:** Eine Gutschrift auf einen noch offenen Beleg oder eine
  spätere Rechnung desselben Kreditors wird nicht verrechnet. Eine Buchung
  Verbindlichkeiten an Verbindlichkeiten (derselbe Kreditor) verbietet der CHECK
  `Soll <> Haben`, und eine Ausweichbuchung über ein Verrechnungskonto wäre
  nicht sauber genug; der Ursprungsbeleg bleibt offen, die Gutschrift
  Guthaben, bis Zahlung und Erstattung gebucht sind. Die Oberfläche warnt vor
  der Freigabe (offener Punkt 21).
- **Überzahlung an einen Lieferanten**: `record_payment` lehnt mehr als offen
  ab, außer mit `ueberzahlung: true` (Oberfläche: Rückfrage mit dem
  Überschuss), und nur solange etwas offen ist. Der Beleg hat danach einen
  negativen Saldo und wird über „Erstattung erhalten“ ausgeglichen (nicht vor
  der letzten Buchung des Belegs). Wird eine Zahlung storniert, deren
  Überzahlung schon erstattet ist, warnt ElagER (`warnungen`; ebenso bei
  Rechnungen) – die Erstattung bleibt stehen, bis sie selbst storniert wird.
- **Festschreibung:** Erstattungen sind wie Zahlungen automatische Buchungen:
  ein Datum in einem festgeschriebenen Monat wird von `journal::post` auf den
  ersten Tag des ersten offenen Monats gelegt (die Oberfläche sagt es vorher,
  `GET /api/sales/periods/booking-date`); nur manuelle Buchungen werden
  abgewiesen. Gleiche Regel wie bei „Zahlung erfassen“ in J3.

**EÜR (Zuflussprinzip).** Eine Erstattung an den Kunden ist ein negativer
Zufluss im Monat der Erstattung und wird – wie jede Zahlung auf Forderungen in
J3 – anteilig auf die Erlöskonten der Rechnung verteilt (Freigabe- bzw.
Ausstellungsbuchungen ohne Storno). Begründung: Das Geld fließt zurück, weil
die Einnahme ganz oder teilweise entfällt (Storno, Überzahlung); die Minderung
gehört deshalb in denselben Erlöszeilen ausgewiesen wie die ursprüngliche
Zahlung, im Monat, in dem das Geld abfließt (§ 11 EStG). Spiegelbildlich
mindert eine Erstattung des Lieferanten die Ausgaben im Zahlungsmonat, verteilt
auf die Aufwandskonten des Belegs; bei einer Gutschrift sind das deren eigene
(negative) Teile. Eine Gutschrift ohne Geldfluss (Verbindlichkeiten an Aufwand)
zählt nicht; eine bei der Freigabe schon erhaltene (Bank an Aufwand) mindert
die Ausgaben im Monat der Freigabe. Eine Überzahlung zählt im Zahlungsmonat
voll als Ausgabe, ihre Erstattung mindert sie im Monat des Rückflusses.
Steuerberater prüft (offener Punkt 22).

**Ergebnis je Projekt.** Eine Lieferantengutschrift mindert den Aufwand ihres
Projekts (Gruppe nach Buchungsfall), ihre Erstattung zählt als negative
Zahlung. Manuelle Buchungen mit `Projekt_ID` (ohne Rechnung und
Eingangsbeleg) zählen je Seite nach dem Typ des Kontos (`elager_konto.Typ`):
Ertragskonten im Haben als Erlös, Aufwandskonten im Soll als Aufwand (Gruppe
nach dem ersten Buchungsfall, den das Konto in der Kontenzuordnung bedient,
sonst „sonstige“); Geld-, Privat- und andere Bestandskonten zählen nicht.
Ein Storno kehrt das Vorzeichen um. Die Belegliste zeigt sie als „Buchung“.

REST: `POST /api/sales/invoices/{id}/refund` (`confirm: true`, `am`,
`betrag`, `konto`, `bankkonto_id`, `gegen_bankkonto_id`; Antwort: die
Rechnung), `POST /api/sales/incoming/{id}/refund` (`confirm: true`, `am`,
`betrag`, `konto`, `bankkonto_id`), `POST /api/sales/incoming/{id}/payment`
mit `ueberzahlung: true`; Felder `belegtyp` und `bezug_id` beim Erfassen und
Ändern. MCP: `refund_credit` und `book_incoming_refund` (nur mit
`confirm: true`), `book_incoming_payment` mit `ueberzahlung`. Tests:
`src/domain/refund_tests.rs` auf SQLite und in der Server-Suite
(PostgreSQL, MariaDB).

## Wareneingang ohne Rechnung (WE/RE-Verrechnung, DDL v43, `feat/we-re-verrechnung`, 19.12.2026)

Nutzer, 19.12.2026: Wird Ware eingelagert, bevor die Lieferantenrechnung
vorliegt, bucht ElagER den Wareneingang sofort über ein
WE/RE-Verrechnungskonto („Wareneingang ohne Rechnung“). Das gilt für jede
Bestellposition, **mit oder ohne Bestellschein** (Nutzer, 19.12.2026: „Auch
ohne BE buchen“) – die eigenen Bestellungen sind meist einfache
EleLa-Positionen (`bestellen`) mit der Auftragsnummer des Lieferanten, z. B.
Reichelt I-189846. Umsetzung in `src/domain/we_re.rs`.

**Konten** (Buchungsfall `we_re_verrechnung`, Typ Verbindlichkeit;
**Steuerberater prüft**):

| Kontenrahmen | Konto | Bezeichnung | Quelle |
| --- | --- | --- | --- |
| SKR03 | 1792 | Sonstige Verrechnungskonten (Interimskonto) | in der lokalen SKR03-Quelle nicht enthalten, als Quelle `elager` ergänzt |
| SKR04 | 3630 | Sonstige Verrechnungskonten (Interimskonto) | GnuCash SKR04 (passiv) |

Ein eigenes Konto „Wareneingang ohne Rechnung“ kennen die mitgelieferten
Kontenrahmen nicht. Alternativen: eine freie Nummer im Bereich der sonstigen
Verbindlichkeiten (z. B. SKR04 3570–3598) oder ein vom Steuerberater
genanntes Konto (Kontenzuordnung, Handbuch „Firmendaten“, Schritt 8).

**DDL v43** (v42 ist die Datensicherung aus PR #199):

- `elager_buchung.Bewegung_ID` (die Lagerbewegung `bauteilbewegung.ID`,
  Index); ein Trigger lehnt eine zweite Eingangsbuchung derselben Bewegung ab
  (Buchungsfall `we_re_verrechnung`, `Eingangsbeleg_ID` und `Storno_Von_ID`
  leer).
- `elager_eingangsbeleg.Lieferant_Auftrag` (Auftragsnummer des Lieferanten,
  vorbelegt aus der BuyerOrderReference einer E-Rechnung) und
  `elager_eingangsbeleg.Schlussrechnung` (bei der Freigabe gesetzt).
- `elager_we_ruecknahme`: Rücknahmen von Wareneingängen (Bewegung,
  Gegenbewegung, Position, Stück, Grund), nur anfügen (Trigger).
- Buchungsfall `we_re_verrechnung` in der Kontenzuordnung (SKR03 1792,
  SKR04 3630). Die `Belegart` bleibt „Rechnung“ (die Liste der Belegarten
  ist ein CHECK, den SQLite nicht ändern kann; Gutschrift-Verrechnungen
  „Gutschrift“).

### Einlagern

`orders::receive` – Bestellungen, Wareneingangs-Assistent, Kanban-Scan, REST,
MCP `receive_order` (nur mit `confirm: true`, sonst Vorschau
`orders::receive_preview`; nennt der MCP-Client einen Benutzer, braucht ein
Einlagern mit WE/RE-Buchung dessen Recht `einstellungen` –
`orders::receive_as`, abgelehnt in `we_re::on_receipt_as` vor der ersten
Buchung, Lücke L14). Bedingungen: Journal v43, eine am Eingangstag gültige
Firmenversion, ein Lieferant und ein Preis. Dann bucht ElagER **in derselben
Transaktion** wie die Lagerbewegung je Bewegung (bei Aufteilung ins
Reservelager je Teil) einmal **Wareneingang an WE/RE-Verrechnung**:

- **Lieferant**: der des versendeten Bestellscheins `BE…`, sonst der aktive
  Lieferant der Position (`UseLief12` → `Lief1_Adr_ID`/`Lief2_Adr_ID`).
  Entwürfe zählen nicht (ihre Positionen sind noch nicht bestellt).
- **Preis**: der Positionspreis des versendeten Bestellscheins
  (Einzelpreis je VPE abzüglich Rabatt ÷ VPE), sonst der Preis der Position
  beim aktiven Lieferanten (`LiefN_EPreis` abzüglich `LiefN_Rabatt` ÷
  `LiefN_MengeVPE`, wie `receive` den Einkaufspreis rechnet).
  Kleinunternehmer brutto mit dem Regelsteuersatz des Tages (wie die
  Bestellhistorie des Projekts), Regelbesteuerung netto.
- Belegnr ist der Bestellschein, sonst die Auftragsnummer, sonst
  „Pos. <ID>“; `Adr_ID` der Lieferant; Text „WE … Lieferant“; Datum der
  Eingangstag (in einem festgeschriebenen Monat der 1. des ersten offenen
  Monats, „Beleg vom …“ im Text).
- **Nie blockierend**: Alles, was die Buchung braucht (Firmenversion,
  Lieferant, Preis, Kontenzuordnung, zwei verschiedene Konten, USt-Satz,
  gültiges Jahr), prüft ElagER vor dem ersten Schreiben. Fehlt etwas, wird
  nur eingelagert und die Antwort nennt den Grund (`warnungen`, z. B. „ohne
  Preis – keine WE/RE-Buchung“; die Oberfläche zeigt diesen Hinweis einmal je
  Sitzung). Fehlt am Eingangstag eine Firmenversion, obwohl es Firmendaten
  gibt, warnt die Antwort; ohne jede Firmenversion ist die Buchhaltung nicht
  eingerichtet und es gibt keinen Hinweis.
- **Recht**: Die automatischen Buchungen beim Einlagern laufen unter dem
  Recht „Bestand“ (Nutzer, 19.12.2026: automatisch). Sie sind die Folge der
  Einlagerung, keine frei wählbare Buchung; das Recht „Buchhaltung“ braucht
  nur, wer Belege freigibt, ausgleicht oder nachbucht.

### Zuordnungsregel bei der Freigabe

Offen je Lagerbewegung = Haben − Soll auf dem WE/RE-Konto ihrer
Eingangsbuchung über alle Buchungen mit dieser `Bewegung_ID` (nur im
Kontenrahmen der Freigabe; offene Beträge in einem anderen Kontenrahmen nennt
ein Hinweis). Eine Freigabe verrechnet nur Wareneingänge **desselben
Lieferanten**. Welche, entscheidet die erste passende Regel:

1. **Auswahl** (`bewegungen`): die Lagerbewegungen, die der Nutzer im
   Freigabedialog (oder per MCP `release_incoming_document`) gewählt hat;
   jede muss ein offener Wareneingang dieses Lieferanten sein.
2. **Bestellschein** (`Bestellung_ID` des Belegs): alle Bewegungen der
   Positionen des Bestellscheins.
3. **Auftragsnummer** (`Lieferant_Auftrag` des Belegs): die Bewegungen der
   Positionen, deren `bestellen.Auftrag` gleich ist – verglichen nur über
   Buchstaben und Ziffern, ohne Groß-/Kleinschreibung („i 189846“ =
   „I-189846“).
4. **Keine Zuordnung**: Hat der Lieferant offene Wareneingänge, bietet der
   Freigabedialog sie zur Auswahl an („Ohne Zuordnung“ bucht wie bisher den
   ganzen Betrag als Aufwand).

Dann:

- Älteste Eingangsbuchung zuerst (FIFO nach Datum, dann Nummer). Verrechnet
  wird je Bewegung höchstens ihr offener Betrag und insgesamt höchstens der
  Bruttobetrag des Belegs: **WE/RE an Verbindlichkeiten** (bzw. Bank, Kasse,
  PayPal, Privateinlagen bei „Bei Freigabe“), je Bewegung eine Buchung mit
  `Bewegung_ID` und `Eingangsbeleg_ID`.
- Der Rest des Belegs (Versand, Mehrpreis, noch nicht gelieferte Ware) geht
  wie bisher auf den Buchungsfall des Belegs. Die Verbindlichkeit ist immer
  der ganze Beleg. Der Bestätigungstext der Freigabe zeigt die Aufteilung
  (Teil gegen WE/RE, Teil auf den Aufwand).
- **Teillieferung und Teilrechnung**: Was nicht verrechnet ist, bleibt offen
  und wird von der nächsten Rechnung genommen.
- **Schlussrechnung** (`schlussrechnung: true`, die Oberfläche fragt bei
  offenem Rest): Was danach offen bleibt, wird gegen den Aufwand des Belegs
  ausgeglichen (**WE/RE an Aufwand**, `we_re_ausgleich`). Der Beleg merkt
  sich das (`Schlussrechnung`).
- **Gutschrift** (381): verrechnet Wareneingänge, die nach der Rechnung
  zurückgenommen wurden (WE/RE im Soll), **Verbindlichkeiten an WE/RE**.
- **Ware nach der Rechnung**: Wird nach der Freigabe noch Ware eingelagert,
  gleicht ElagER die neue Eingangsbuchung sofort gegen den Aufwand
  freigegebener Belege aus (Bestellschein, sonst gleicher Lieferant und
  Auftragsnummer; **WE/RE an Aufwand**, `we_re_ausgleich`, mit
  `Eingangsbeleg_ID`): höchstens, was der Beleg auf seinen Buchungsfall
  gebucht und noch keine Lieferung genommen hat. War der Beleg eine
  Schlussrechnung, wird auch der Rest der neuen Eingangsbuchung gegen dessen
  Aufwand ausgeglichen. Die Antwort des Einlagerns nennt Beleg und Betrag
  (`ausgleich`), die Oberfläche zeigt es an.
- **Storno des Belegs** spiegelt alle seine Buchungen samt `Bewegung_ID`: die
  Wareneingänge sind wieder offen.
- **Gleichzeitigkeit**: Einlagern und Rücknahme sperren den versendeten
  Bestellschein vor der Position (wie das Versenden eines Bestellscheins),
  dann Variante, Lagerplätze und zuletzt die Adresse des Lieferanten;
  Freigabe und Storno sperren Beleg → Bestellschein → Lieferant. Die Sperre
  auf den Lieferanten verhindert, dass zwei Freigaben oder eine Freigabe und
  ein Einlagern denselben offenen Betrag zweimal verrechnen.

### Wareneingang zurücknehmen

Nutzer, 19.12.2026 („Ja, mit Gegenbuchung“). REST
`POST /api/orders/receipts/{bewegung_id}/reverse` (`confirm: true`, `stueck`,
`grund`), MCP `reverse_goods_receipt` (`confirm: true`), Oberfläche
Bestellungen → Position → „Eingänge“ → „Zurücknehmen“. In einer
Transaktion:

1. Entnahme der Stückzahl (Vorgabe: der Rest des Eingangs) **vom selben
   Lagerplatz**; liegt dort weniger, lehnt ElagER ab („Nicht genug
   Bestand“).
2. Eintrag in `elager_we_ruecknahme`; die Liefermenge der Position sinkt, ihr
   Status geht auf „bestellt“ (nichts mehr geliefert) bzw. „Teillieferung“.
3. **WE/RE an Wareneingang** (`we_re_ruecknahme`) über den Anteil der
   Eingangsbuchung (Stück ÷ eingelagerte Stück; die letzte Rücknahme nimmt den
   Rest, keine Rundungsreste).
4. **Schon berechnet**: Hat eine Rechnung den Eingang schon verrechnet, wird
   trotzdem der ganze Anteil gegen den Wareneingang storniert. Das WE/RE-Konto
   steht dann für diesen Eingang im **Soll** (offen negativ = „berechnet,
   aber zurückgeschickt“, eine Forderung an den Lieferanten), die Antwort
   nennt die Differenz (`differenz`). Die Gutschrift des Lieferanten gleicht
   es aus (Freigabe mit Auftragsnummer, Bestellschein oder Auswahl:
   **Verbindlichkeiten an WE/RE**). Kommt keine Gutschrift, gleicht
   „WE/RE ausgleichen“ es gegen den Wareneingang aus. So bleibt der
   Wareneinkauf beim Rücknehmen sofort richtig, und die offene Forderung ist
   in der Liste „Wareneingang ohne Rechnung“ sichtbar. **Steuerberater
   prüft.**

### WE/RE ausgleichen

Für Eingänge, zu denen keine Rechnung (oder Gutschrift) mehr kommt
(Nutzer-Entscheidung im Review, 19.12.2026). REST
`POST /api/sales/we-re/settle` (`confirm: true`, `bewegungen` und/oder
`bestellung_id`, `grund` Pflicht, `datum`), MCP `settle_goods_receipts`,
Oberfläche „WE ohne Rechnung“ → „Ausgleichen“. Je Bewegung eine Buchung
`we_re_ausgleich` mit `Bewegung_ID`, ohne Eingangsbeleg: offen im Haben
**WE/RE an Wareneingang**, offen im Soll **Wareneingang an WE/RE**. Endgültig
(nur eine manuelle Gegenbuchung macht es rückgängig).

### Liste, Nachbuchen, Auswertungen

**Liste „Wareneingang ohne Rechnung“**: offene Bewegungen je Position, je
Bestellung und je Lieferant mit Wert, Eingangstag und Alter in Tagen, dazu die
Summe je Kontenrahmen und Konto (dieselbe zeigt die Summen- und
Saldenliste). REST `GET /api/sales/we-re?adr_id=&bestellung_id=`, MCP
`goods_received_not_invoiced` (lesend), Reiter „WE ohne Rechnung“
(`#/sales/journal?tab=wenr`).

**Nachbuchen**: Eingänge seit einem Tag ohne WE/RE-Buchung, deren Bestellung
(Bestellschein, sonst Lieferant und Auftragsnummer) keinen freigegebenen
Eingangsbeleg hat, bewertet mit dem **Preis der Bestellposition** wie beim
Einlagern (nicht mit `bauteilbewegung.EPreis`: den schreibt EleLa selbst,
seine Bedeutung ist dort nicht gesichert). Probelauf als Vorgabe. Gebucht
werden **nur ausgewählte** Eingänge (`bewegungen` oder `bestellen`), nie alle
auf einmal. Der Probelauf markiert jeden Eingang mit **„prüfen“**, wenn der
Lieferant ab dem Eingangstag freigegebene Belege (keine Gutschriften) hat:
Steckt die Ware dort schon als Aufwand, verdoppelt das Nachbuchen den Aufwand.
Solche Eingänge wählt die Oberfläche nicht vor; der Bestätigungstext warnt.
REST `POST /api/sales/we-re/backfill`, MCP `backfill_goods_receipts`.

**EÜR** (Zuflussprinzip): Das Einlagern, die Rücknahme und das Ausgleichen
bewegen kein Geld und zählen nicht. Den über WE/RE verrechneten Teil eines
Belegs zählt die EÜR bei Zahlung als Wareneinkauf (Konto `wareneingang`),
schon bezahlte oder privat bezahlte Belege bei der Freigabe; eine Gutschrift
mindert ihn bei der Erstattung. Die EÜR zeigt also den Wareneinkauf erst mit
der bezahlten Rechnung, unabhängig vom Lager. **Steuerberater prüft.**

**Projektergebnis**: Das Projekt trägt den Rechnungsbetrag; Eingangs-,
Rücknahme- und Ausgleichsbuchungen zählen nicht (siehe dort).

**DATEV**: Alle WE/RE-Buchungen gehen mit ihren Sachkonten in den
Buchungsstapel (Konto = Soll, Gegenkonto = Haben). Die Erkennung der
Kreditoren-Sammelkonten (Haben-Konto freigegebener Belege) nimmt das
WE/RE-Konto nie: Es steht bei Belegbuchungen nur im Soll, und die
Ausgleichsbuchungen eines Belegs haben ein Aufwandskonto im Haben, das kein
Sammelkonto wird.

## FiBu-Nachzug (`feat/fibu-nachzug`, 19.12.2026, ohne DDL-Änderung)

Acht Nachzügler aus dem Betrieb (Nutzer, 18./19.12.2026). Alle Status sind
**abgeleitet** und werden nie gespeichert – eine stornierte Zahlung nimmt
sie zurück, EleLas Spalten sehen keinen neuen Wert.

1. **Vorkasse.** Die Zahlung eines Eingangsbelegs (REST
   `/sales/incoming/{id}/payment`, MCP `book_incoming_payment`, Dialog
   „Zahlung erfassen“) darf vor dem Belegdatum liegen – etwa die
   Reichelt-Rechnung vom 17.12.2026, per PayPal bezahlt am 09.12.2026. Sie
   wird an ihrem Tag gebucht (Verbindlichkeiten an PayPal; das Kreditorenkonto
   ist bis zur Rechnung kurz im Soll); nicht in der Zukunft; ein
   festgeschriebener Monat bucht wie jede automatische Buchung zum 1. des
   ersten offenen Monats („Beleg vom …“ im Text). Optionales Feld `text`
   (höchstens 60 Zeichen, länger wird abgewiesen) ersetzt den Standardtext
   „Zahlung <Belegnr> <Lieferant> <Rechnungsnr>“. **Seit v49** bucht ElagER
   so eine Zahlung als Vorkasse: Geleistete Anzahlungen an Geld am
   Zahlungstag und sofort Verbindlichkeiten an Geleistete Anzahlungen zum
   Datum der Freigabebuchung (siehe „Vorkasse und Zahlstatus“). Der Bankabgleich nennt bei
   der Zahlung eines Eingangsbelegs keinen Vorauszahlungs-Hinweis mehr und
   schlägt auch Sammelzahlungen mehrerer Eingangsbelege vor, die nach dem
   Buchungstag datiert sind (nach dem Review von #212).
2. **Wie und wann bezahlt.** `Zahlungsart`/`Bezahlt_Am` bleiben, was sie
   sind: „bei der Freigabe schon bezahlt“ (die Freigabe bucht dann gegen Bank,
   Kasse, PayPal oder Privateinlage, eine spätere Zahlung ist nicht möglich).
   Neu sind die abgeleiteten Felder `letzte_zahlung_am` und
   `letzte_zahlung_konto` (bank, kasse, paypal, privat): die Zahlung bei der
   Freigabe oder die jüngste nicht stornierte Zahlungsbuchung
   (Verbindlichkeiten an Geld; Erstattungen zählen nicht). Das Datum ist der
   Zahlungstag: wurde die Zahlung aus einem festgeschriebenen Monat zum 1. des
   ersten offenen verschoben, gilt das Datum aus „(Beleg vom …)“ am Ende des
   Buchungstexts, nicht der Buchungstag. Eine Lieferantengutschrift zeigt
   keine letzte Zahlung – was dort bei der Freigabe oder später floss, ist
   eine Erstattung. Die Oberfläche zeigt sie im Kopf des Belegs und statt des
   leeren „Bezahlt am“.
3. **USt-IdNr. aus der Adresse.** Erfassen und Ändern mit `adr_id` füllen ein
   leeres `Lieferant_UStIdNr` aus `adr.UsSTID` – auch wenn der Aufrufer den
   Namen selbst schickt oder die Adresse gleich bleibt. Ein ausdrücklich
   mitgegebener Wert bleibt (auch beim Wechsel der Adresse); ein leerer
   Text `""` leert das Feld bewusst, auch mit Adresse; `null` oder kein Feld
   lässt die Adresse füllen.
4. **Freigabedialog:** die WE/RE-Hinweise (etwa „… Schlussrechnung wählen“)
   stehen auch in den Warnungen des Plans; der Dialog zeigt sie nur einmal
   (ℹ), die übrigen Warnungen mit ⚠.
5. **IMAP-Abruf:** übersprungen werden auch Kopien eigener ausgehender Mails
   (Absender genau die Absenderadresse des abgerufenen
   Eingangsrechnungs-Kontos selbst, Groß-/Kleinschreibung egal – nicht die
   anderer eigener Mailkonten und nicht nur dieselbe Domain; die Mail ist
   nicht an dieses Konto adressiert – die BCC-Kopie einer eigenen Rechnung,
   Fall RE2026-0002). Mails anderer eigener Adressen (Weiterleitung aus einem
   persönlichen Postfach mit dem Konto in Bcc, Aliase und Verteiler, der
   Bürokopierer) werden erfasst. Adresskopfzeilen werden mit Anzeigenamen
   gelesen: `"rechnung@… via Portal" <noreply@portal>` ist noreply@portal.
   „Erneut abrufen“ markiert die Zeile mit Status `erneut`; der nächste Lauf
   liest die Mail neu und überspringt sie **nicht** mehr als eigene Kopie
   (PDF- und Verkäuferprüfung gelten weiter). Ebenso übersprungen werden
   Rechnungen mit der eigenen Steuernummer als
   Verkäufer (CII `schemeID="FC"`, UBL `PartyTaxScheme` ≠ VAT; verglichen
   werden die Ziffern, mindestens 10). Ein Scan vom Bürokopierer, der an das
   Eingangsrechnungs-Konto geschickt wird, wird erfasst – auch wenn er mit
   einer eigenen Adresse als Absender kommt; ein Scan hat keinen Text, die
   Verkäuferprüfung greift dort nicht. Status `uebersprungen` mit Grund wie
   bisher, „Erneut abrufen“ geht.
6. **Zahlstatus der Eingangsbelege** (`zahlstatus`, nur freigegeben): `offen`
   (nichts bezahlt), `teilweise_bezahlt` (0 < bezahlt, Saldo > 0), `bezahlt`
   (Saldo 0, auch bei der Freigabe bezahlt), `guthaben` (Saldo < 0:
   Gutschrift oder Überzahlung). Aus Saldo und Bezahlt der Buchungen, also
   nach einem Zahlungsstorno wieder `teilweise_bezahlt` bzw. `offen`. In
   `list_incoming_documents`/`get_incoming_document`, REST und der Liste
   „Eingangsbelege“; Filter `status` = `teilweise_bezahlt`, `bezahlt` oder
   `guthaben`; `offen` heißt seit dem Review von #212 „noch zu zahlen“
   (Saldo > 0, also `zahlstatus` `offen` oder `teilweise_bezahlt`), ein
   Guthaben gehört nicht mehr dazu. Die offenen Posten (`open_payables`)
   zeigen Guthaben weiter. Plakette und Filter heißen beide „offen“.
7. **Bestellung „abgeschlossen“** (`anzeige_status`): eine Bestellposition
   mit EleLa-Status 3 (eingelagert), deren Lieferantenrechnungen alle
   freigegeben und bezahlt sind. Zur Position gehören die Eingangsbelege, die
   ihre Wareneingänge auf WE/RE verrechnet haben (`elager_buchung.Bewegung_ID`
   → `bauteilbewegung.Bestellen_ID`), die auf ihrem Bestellschein stehen
   (`Bestellung_ID`) oder ihre Auftragsnummer beim selben Lieferanten nennen
   (`Lieferant_Auftrag`, verglichen wie bei WE/RE mit `norm_order`: nur
   Buchstaben und Ziffern, groß – in Rust, kein Kollationsmix zwischen EleLa-
   und ElagER-Spalten); verworfene und stornierte zählen nicht, mindestens
   eine Rechnung (nicht nur Gutschriften) muss dabei sein, jede mit
   `zahlstatus` `bezahlt`. **Und die Position selbst ist abgerechnet**
   (Review von #212): ihre eigenen Wareneingänge haben auf WE/RE nichts mehr
   offen (mindestens eine WE/RE-Buchung, jede Bewegung offen = 0) oder unter
   ihren Belegen ist eine freigegebene Schlussrechnung. Eine bezahlte
   Teilrechnung des Bestellscheins für Position A schließt Position B ohne
   Rechnung nicht ab; eine Position ohne WE/RE-Buchung (EleLa, vor v43)
   braucht eine Schlussrechnung. Die EleLa-Spalte bleibt 3.
8. **Bestellung „AB erhalten“:** EleLa-Status 1 (bestellt) und eine
   Auftragsbestätigung (v44) mit Status `neu` oder `uebernommen` ist der
   Position zugeordnet (`elager_auftragsbestaetigung_pos.Bestellen_ID`) oder
   beantwortet ihren Bestellschein (`Bestellung_ID`); abgelehnte und
   ignorierte zählen nicht. Die EleLa-Spalte bleibt 1.

Anzeigereihenfolge der Bestellungen (Liste und Filter): offen → bestellt →
AB erhalten → geliefert / Teillieferung → eingelagert → abgeschlossen;
später und storniert unverändert. REST `GET /api/orders?anzeige=ab_erhalten,abgeschlossen`,
MCP `list_orders` mit `display_status`; jede Zeile trägt `anzeige_status`.

## Kontenrahmen-Verwaltung (DDL v48, `feat/kontenrahmen-verwaltung`, 20.12.2026)

Nutzer (20.12.2026): „Die Kontenrahmen müssen eine Verwaltung bekommen!“
(Phase J7). Maske **Einstellungen → Kontenrahmen** (Recht `einstellungen`),
REST unter `/api/sales/accounts`, MCP `list_accounts`, `update_account`,
`create_account`, `deactivate_account`, `delete_account`, `sync_chart`,
`export_chart`, `import_chart` (jedes schreibende Werkzeug nur mit
`confirm: true`; `set_account` und `import_accounts` ohne `dry_run` jetzt
ebenso).

- **Liste und Filter:** alle Konten des gewählten Kontenrahmens mit Suche
  (Nummer, Bezeichnung) und Filtern Typ, Klasse, EÜR-Zeile (auch „ohne“),
  Herkunft (`scka`, `gnucash`, `elager`, `zuordnung`, `eigen`), bebucht
  ja/nein, aktiv/deaktiviert, „Steuerberater prüft“. Ein Konto ist bebucht,
  wenn es im Journal als Soll- oder Habenkonto steht.
- **Ändern:** Bezeichnung, Typ, EÜR-Zeile, Kennzeichen „Steuerberater prüft“.
  Das Journal speichert nur Kontonummern, eine Umbenennung ändert keine
  Buchung; Kontoblatt, EÜR und DATEV zeigen den neuen Namen. Der Typ eines
  bebuchten Kontos ändert sich nur mit ausdrücklicher Bestätigung
  (`typ_bestaetigt`), weil er Saldenrichtung und EÜR früherer Perioden
  verschiebt (Steuerberater prüft). Ein Typ, der nicht zu einem zugeordneten
  Buchungsfall passt, wird abgelehnt.
- **Eigene Konten:** Herkunft `eigen`, Klasse = erste Ziffer. Die Nummer muss
  so lang sein wie die meisten Konten des Rahmens (SKR03/SKR04: 4 Stellen),
  nicht nur aus Nullen bestehen und darf nicht vorhanden sein.
- **Deaktivieren statt löschen:** `Aktiv = 0`. Ein deaktiviertes Konto ist für
  neue manuelle Buchungen und Zuordnungen gesperrt, bleibt aber in Kontoblatt,
  Summen- und Saldenliste, EÜR und DATEV. Deaktivieren lehnt ab, solange ein
  Buchungsfall auf das Konto zeigt oder eine aktive Anlage es nutzt.
  **Löschen** nur für eigene, nie bebuchte, nicht zugeordnete Konten ohne
  Anlage; Vorlagenkonten werden nie gelöscht.
- **Zuordnung der Buchungsfälle** in derselben Maske (vorher Einstellungen →
  Betrieb). Abgelehnt: deaktiviertes Konto, Konto mit anderem Typ, als der
  Buchungsfall verlangt (auch beim CSV-Import der Zuordnung, auch in der
  Vorschau).
- **„Steuerberater prüft“** ist die Spalte `StB_Pruefen`. Das Upgrade auf v48
  verschiebt nur den exakten Zusatz „ (Steuerberater prüft)“ am Ende der
  Bezeichnung in die Spalte (einmal, Marke `konto_pruefen_v48`; auf MariaDB
  binär verglichen). Die Vorlagen-CSV haben dafür die Spalte `StB_Pruefen`.
- **Abgleich mit der Vorlage** (`data/kontenrahmen/*_konten.csv`): ElagER
  merkt sich je Konto den zuletzt übernommenen Vorlagenstand
  (`Vorlage_Bezeichnung`, `Vorlage_Typ`, `Vorlage_EUER_Zeile`,
  `Vorlage_Pruefen`, `Vorlage_Stand`). Der Abgleich zeigt zuerst eine
  Vorschau: neue Konten, Felder, die die Vorlage geändert hat und der Nutzer
  nicht (werden übernommen), Felder, die der Nutzer geändert hat (bleiben,
  einzeln übernehmbar), und Typänderungen bebuchter Konten (nur mit
  Bestätigung). Ein Typ aus der Vorlage, der nicht zu einem zugeordneten
  Buchungsfall passt, wird nie geschrieben (Vorschau: „Abgelehnt“), auch
  nicht mit „übernehmen“. Installationen vor v48 kennen den alten Vorlagenstand nicht;
  abweichende Felder bleiben dort beim ersten Abgleich stehen.
- **CSV-Export und -Import:** Spalten `Kontenrahmen;Konto;Bezeichnung;Typ;
  Klasse;EUER_Zeile;Quelle;StB_Pruefen;Aktiv` (Semikolon, UTF-8). Der Import
  zeigt erst eine Vorschau (neu, geändert, abgelehnt je Zeile) und schreibt
  erst nach Bestätigung, in einer Transaktion. Er vergleicht nur die Spalten,
  die die Datei hat, und ändert den Typ eines bebuchten Kontos nie ohne
  `typ_bestaetigt`. Steht ein Konto mehrfach in der Datei, wird jede weitere
  Zeile abgelehnt. Zellen, die eine Tabellenkalkulation als Formel lesen
  würde (Anfang `=`, `+`, `-`, `@`), exportiert ElagER mit vorangestelltem
  `'`; der Import nimmt genau dieses `'` wieder weg.
- **Steuerzeichen** (Zeilenumbruch, Tabulator …) in Bezeichnung und
  EÜR-Zeile werden abgelehnt (Maske, REST, MCP, Import je Zeile).
- **GoBD:** Jede Änderung schreibt über die Trigger von `elager_konto` und
  `elager_konto_zuordnung` eine Zeile in `elager_audit`. Festgeschriebene
  Perioden und Buchungen bleiben unverändert.

## Anlagevermögen (DDL v47, `feat/anlagevermoegen`, 20.12.2026)

Entscheidungen des Nutzers (20.12.2026): ein Buchungsfall für abnutzbares
Anlagevermögen mit Anlagenverzeichnis; **nur eine AfA-Art**, „Digitales
Wirtschaftsgut, Nutzungsdauer 1 Jahr“; die AfA bucht ein Knopf „AfA buchen“
je Geschäftsjahr; Abgänge (Verkauf, Verschrottung, Entnahme) später.
**Interne Auswertung – Steuerberater prüft** (Methode, Konten, EÜR-Zeile).

- **Buchungsfall `anlage`** („Anlagevermögen (abnutzbar, Abschreibung)“):
  wählbar an Eingangsbelegen, Eigenbelegen und Einlagebelegen wie ein
  Aufwand. Die Freigabe bucht **kein Aufwand**, sondern **Anlagekonto an**
  die Gegenseite, die sie sonst auch nähme: Verbindlichkeiten (offen),
  Bank/Kasse/PayPal (schon bezahlt) bzw. Privateinlagen (privat bezahlt,
  Einlagebeleg = Sacheinlage aus dem Privatvermögen). Betrag wie bei jedem
  Beleg der Bruttobetrag (Kleinunternehmer: keine Vorsteuer, also sind die
  Anschaffungskosten brutto); Regelbesteuerung lehnt die Freigabe weiter ab.
  Zahlung, Zahlungsstorno und offene Verbindlichkeiten wie bei jedem Beleg.
- **Anlagenverzeichnis** (`elager_anlage`): in derselben Transaktion wie die
  Freigabe genau eine Zeile je Beleg (eindeutiger Index auf
  `Eingangsbeleg_ID`): `Bezeichnung` (Vorgabe der Text des Belegs, beim Eigen-
  oder Einlagebeleg die erste Position, sonst Lieferant und Rechnungsnummer;
  bei der Freigabe änderbar, `anlage_bezeichnung`), `Anschaffungsdatum` =
  Belegdatum (beim Einlagebeleg der Tag der Einlage), `Anschaffungskosten` =
  gebuchter Betrag, `Kontenrahmen`, `Konto` (das bebuchte Anlagekonto),
  `AfA_Methode`, `Nutzungsdauer_Monate`, `Status` (`aktiv`; `storniert`, wenn
  der Beleg storniert wird; `abgegangen` mit `Abgang_Am` seit v51, siehe
  „Anlagenabgänge“). Der **Restbuchwert** wird nie gespeichert: Anschaffungskosten
  minus die nicht stornierten AfA-Buchungen.
- **AfA-Methode `digital_1j`** (BMF-Schreiben vom 26.02.2021 und 22.02.2022
  zur Nutzungsdauer von Computerhardware und Software): Nutzungsdauer ein
  Jahr, **AfA im Jahr der Anschaffung in voller Höhe, nicht zeitanteilig**.
  Nur für Computerhardware, Peripherie und Software – die Oberfläche sagt
  es; ob ein Gut darunter fällt, entscheidet der Nutzer mit dem
  Steuerberater. Die Methode ist eine Spalte (ohne CHECK, SQLite könnte ihn
  nicht ändern), lineare AfA und Sammelposten kommen später.
- **GWG:** Ein Beleg mit Buchungsfall `gwg` über 800 € netto wird weiter
  abgewiesen; die Meldung verweist jetzt auf den Buchungsfall `anlage` und
  „AfA buchen“.
- **„AfA buchen“** (Verkauf → Buchhaltung → Anlagen; REST
  `GET /api/sales/assets/depreciation?jahr=` Vorschau, `POST …` mit
  `confirm: true`; MCP `book_depreciation`, ohne `confirm: true` nur
  Vorschau): je Geschäftsjahr, nur für abgelaufene Jahre und das laufende.
  Die Vorschau nennt je Anlage Anschaffungskosten, AfA des Jahres, Konten und
  Restbuchwert danach, dazu schon gebuchte Anlagen des Jahres und Hinweise.
  Gebucht wird je Anlage **AfA an Anlagekonto**, Belegart `Eigenbeleg`
  (Belegnummer = Buchungsnummer), Text „AfA <Jahr> <Belegnr> <Bezeichnung>“,
  Datum 31.12. des Jahres, im laufenden Jahr heute (nie in der Zukunft).
  Digitales Wirtschaftsgut: die ganze AfA im Jahr der **Buchung auf das
  Anlagekonto** (`elager_anlage.Buchungsdatum` = Journaldatum der Freigabe:
  Belegdatum, Zahlungstag bei „schon bezahlt“/privat, bzw. der 1. des ersten
  offenen Monats, wenn die Freigabe aus einer festgeschriebenen Periode
  verschoben wurde) – nie vor der Anlagebuchung, sonst stünde das
  Anlagekonto im Vorjahr negativ. Das `Anschaffungsdatum` (Belegdatum) bleibt
  fürs Verzeichnis. Fehlt die AfA in einem späteren Lauf und ist ihr Jahr
  noch offen, bucht ElagER sie nicht dort, sondern nennt die Anlage („zuerst
  AfA buchen für <Jahr>“). Liegt das Buchungsdatum eines Laufs in einer
  festgeschriebenen Periode, lehnt ElagER den Lauf ab; die AfA einer Anlage,
  deren Jahr festgeschrieben ist, bucht der Lauf des **ersten offenen
  Jahres** danach mit Hinweis („nachgeholt“, Steuerberater prüft) – keine
  Sackgasse.
  Konto des Aufwands: Buchungsfall `afa` des Kontenrahmens der Anlage. Nie
  automatisch.
- **Idempotent:** Jede AfA-Buchung steht mit Anlage und Jahr in
  `elager_anlage_afa` (eindeutig je `Buchung_ID`); der Lauf sperrt die
  Anlagen (`FOR UPDATE`) und bucht für eine Anlage kein Jahr zweimal. Eine
  stornierte AfA-Buchung zählt nicht mehr: der nächste Lauf bucht sie neu.
- **Storno** der AfA über den vorhandenen Weg der manuellen Buchungen
  (Journal → Storno, REST `POST /api/sales/journal/{id}/cancel`, MCP
  `cancel_manual_booking`). Ein Beleg mit gebuchter, nicht stornierter AfA
  lässt sich nicht stornieren (Meldung nennt die Buchungen); ohne AfA setzt
  sein Storno die Anlage auf `storniert`. Eine Lieferantengutschrift mit
  Buchungsfall `anlage` (Minderung der Anschaffungskosten oder Abgang) lehnt
  die Freigabe ab; eine Anlage verrechnet keine Wareneingänge (WE/RE): stehen
  zur Bestellung offene Eingänge, lehnt die Freigabe ab.
- **EÜR:** Der Kauf ist keine Betriebsausgabe – Geld gegen das Anlagekonto
  (bei der Freigabe bezahlt oder Zahlung der Verbindlichkeit) steht unter
  „nicht erfasst“ (`anlage`, „Anlagenkauf“), Anlagekonto gegen Privateinlagen
  zählt nicht. Die **AfA** (AfA an Anlagekonto) ist Betriebsausgabe zum
  Buchungsdatum, ihr Storno mindert sie. Zeile der Anlage EÜR des AfA-Kontos:
  „AfA auf bewegliche Wirtschaftsgüter“ (nur Bezeichnung, offener Punkt 16;
  Steuerberater prüft). **Ergebnis je Projekt:** die Freigabe einer Anlage
  zählt nicht als Aufwand des Projekts (bezahlt/offen wie sonst); die AfA hat
  kein Projekt.
- **Konten** (vorbelegt in `skr03.csv`/`skr04.csv`, bestehende Installationen
  bekommen die Fälle einmal ergänzt, Marker `konto_cases_v47`, ohne
  Änderungen des Nutzers zu überschreiben; die EÜR-Zeile des AfA-Kontos wird
  einmal gesetzt, nur wo keine steht, Marker `konto_afa_euer_v47`):

  | Buchungsfall | SKR03 | SKR04 | Bemerkung |
  | --- | --- | --- | --- |
  | `anlage` | 0490 | 0690 | „Sonstige Betriebs- und Geschäftsausstattung“; SKR04 gegen die GnuCash-Vorlage geprüft. SKR03 0490 nach der DATEV-Systematik – die lokale Quelle (scka) nennt 0490 „Geleistete Anzahlungen und Anlagen im Bau“; **Steuerberater prüft** |
  | `afa` | 4830 | 6220 | SKR04 „Abschreibungen auf das Anlagevermögen“ (GnuCash); SKR03 4830 „Abschreibungen auf Sachanlagen“ nach DATEV-Systematik – scka nennt 4830 „außerplanmäßig“ und 4822 „Abschreibungen auf Sachanlagen“; **Steuerberater prüft** |

  In `skr03_konten.csv`/`skr04_konten.csv` tragen 0490/4830 bzw. 0690/6220
  (Quelle `elager`, Vorrang der Kontenzuordnung) Bezeichnung, Typ (`aktiv`
  bzw. `aufwand`) und beim AfA-Konto die EÜR-Zeile. Bestehende Installationen
  behalten die Bezeichnung ihres Kontenrahmens (vorhandene Konten werden nie
  geändert). Ohne Kontenrahmen-Typ ergibt sich der Typ aus dem Buchungsfall
  (`anlage` aktiv, `afa` Aufwand).
- **Abgänge** (Verkauf, Verschrottung, Verlust/Defekt, Entnahme ins
  Privatvermögen): seit v51, siehe „Anlagenabgänge“.
- Oberfläche: Buchungsfall im Beleg wählbar, bei `anlage` die AfA-Methode
  (nur die eine) und ein Hinweis; die Freigabe nennt den Eintrag ins
  Anlagenverzeichnis. Reiter **Anlagen** (`#/sales/journal?tab=anlagen`):
  Anlagenverzeichnis (Bezeichnung, Anschaffung, Beleg, Konto,
  Anschaffungskosten, AfA bisher, Restbuchwert, Status) und „AfA buchen“ mit
  Vorschau und Sicherheitsabfrage. REST `GET /api/sales/assets`; MCP
  `list_fixed_assets` (lesend), `release_incoming_document` mit
  `anlage_bezeichnung` und `afa_methode`.

## Vorkasse und Zahlstatus (DDL v49, `feat/vorkasse`, 20.12.2026)

Entscheidungen des Nutzers (20.12.2026): Eine Zahlung an einen Lieferanten
vor seiner Rechnung ist eine **geleistete Anzahlung**; sie darf auch an einer
Bestellung ohne Beleg hängen. v48 ist die Kontenrahmen-Verwaltung (eigener
PR); v49 setzt auf v47 auf und wird nach ihr gemergt.

### Konten (Steuerberater prüft)

Neuer Buchungsfall `anzahlung` „Geleistete Anzahlungen auf Vorräte“:
**SKR03 1510, SKR04 1180** (Aktivkonto). Gewählt sind die Konten **ohne**
Vorsteuer: Kleinunternehmer (§ 19 UStG) ziehen keine Vorsteuer, die
Varianten „… 19 % Vorsteuer“ (SKR03 1518, SKR04 1186) passen nicht. Quelle
SKR04: GnuCash-Kontenrahmen (1180 „Geleistete Anzahlungen auf Vorräte“).
SKR03 1510 heißt in der lokalen scka-Quelle „Forderungen gegen Personal“;
nach DATEV-Systematik ist 1510 „Geleistete Anzahlungen auf Vorräte“ – ElagER
benennt die Zeile einmal um (Marker `konto_names_v49`), nur solange sie noch
den alten mitgelieferten Namen trägt. Der Buchungsfall kommt in
`data/kontenrahmen/skr03.csv`/`skr04.csv` und einmal in bestehende
Kontenzuordnungen (Marker `konto_cases_v49`; vom Nutzer Gelöschtes kommt
nicht wieder). **Steuerberater prüft** Kontonummer und Bezeichnung.

### Tabellen `elager_vorkasse` und `elager_vorkasse_verrechnung`

`elager_vorkasse` – eine Zeile je Vorkasse: Lieferant (`Adr_ID`), Bezug
(`Lieferant_Auftrag` = Auftragsnummer des Lieferanten, `Bestellung_ID` =
Bestellschein `BE…`, `Bestellen_ID` = EleLa-Bestellposition,
`Eingangsbeleg_ID` = Zuordnung zu einem noch nicht freigegebenen Beleg),
`Am`, `Betrag`, `Konto` (bank, kasse, paypal, privat), `Bankkonto_ID`,
`Kontenrahmen`, `Anlage` (für Anlagevermögen, fest), die Buchungen
`Buchung_ID` (eindeutig), `Gebuehr_ID`, `Storno_ID`, `Text`.

`elager_vorkasse_verrechnung` – eine Zeile je Verwendung durch einen
freigegebenen Beleg: `Vorkasse_ID`, `Eingangsbeleg_ID`, die Umbuchung
`Buchung_ID` (eindeutig), `Betrag` (ein Teil der Vorkasse) und `Storno_ID`
(die Verwendung ist zurückgenommen).

Der **Status** – offen, teilweise (verrechnet, Rest offen), verrechnet,
storniert – folgt aus diesen Zeilen und wird nie gespeichert; `verrechnet`
und `rest` ebenso. Sperr-Trigger: Betrag, Tag, Konto, Lieferant, `Anlage`
und Buchung sind ab dem Insert fest; nur Zuordnung und Storno ändern sich,
eine stornierte Zeile gar nicht; eine Verrechnung ändert nur einmal ihr
`Storno_ID`; kein DELETE, PostgreSQL ohne TRUNCATE. Ein neuer Datensatz
braucht seine Buchung im Journal, eine Verrechnung zudem eine nicht
stornierte Vorkasse.

**Invariante:** Keine offene Vorkasse zeigt auf einen freigegebenen Beleg –
die Freigabe beendet jede Zuordnung zu ihrem Beleg (verrechnet oder mit
Warnung „nicht mehr zugeordnet“), ebenso der Wechsel des Lieferanten am
neuen Beleg (Hinweis, die Vorkasse bleibt offen).

### Buchungen

1. **Vorkasse** (REST `POST /api/sales/prepayments`, MCP `book_prepayment`,
   Bankabgleich, Dialog „Vorkasse erfassen“; immer `confirm: true`):
   **Geleistete Anzahlungen an Bank/Kasse/PayPal** bzw. – privat bezahlt –
   **an Privateinlagen**, am Zahlungstag (nicht in der Zukunft; ein
   festgeschriebener Monat bucht zum 1. des ersten offenen), `Belegart`
   `Zahlung`, Buchungsfall des Geldkontos bzw. `privateinlage`, `Adr_ID` des
   Lieferanten, **ohne** `Eingangsbeleg_ID`. Gebühr optional (Bank, PayPal)
   als eigene Buchung `nebenkosten_geldverkehr`. Bezug Pflicht: Bestellposition,
   Bestellschein, Auftragsnummer mit Lieferant oder Eingangsbeleg (Status
   `neu`, oder freigegeben mit späterem Belegdatum). Der Lieferant folgt aus
   dem Bezug; widersprechen sich Angaben, lehnt ElagER ab. Standardtext
   „Vorkasse <Bezug> <Lieferant>“, höchstens 60 Zeichen.
2. **Verrechnung bei der Freigabe**: **Verbindlichkeiten an Geleistete
   Anzahlungen**, datiert wie die Freigabebuchung (nie vor der Zahlung),
   `Belegart` `Zahlung`, Buchungsfall `anzahlung`, mit `Eingangsbeleg_ID` –
   so gleicht sie die Verbindlichkeit aus und zählt im Zahlstatus mit
   (`letzte_zahlung_am`/`_konto` = Tag und Konto der Vorkasse); eine Zeile
   in `elager_vorkasse_verrechnung`. Ein Beleg nimmt **höchstens seinen
   Bruttobetrag**: Vorkassen in der Reihenfolge ihrer Zahlung, jede bis zu
   ihrem Rest. Was von einer Vorkasse übrig bleibt, bleibt **offen für
   weitere Belege** des Lieferanten (**Teilrechnungen**: 1.000 € Vorkasse,
   Rechnungen über 300 € und 700 € – beide bezahlt, die Vorkasse danach ganz
   verrechnet). Weniger Vorkasse als der Beleg lässt den Rest des Belegs
   offen. Eine Vorkasse ergibt so kein Guthaben auf den Verbindlichkeiten;
   ihr Rest steht auf dem Anzahlungskonto (Erstattung eines Rests:
   Steuerberater prüft, offener Punkt 45).
3. **Welche Vorkasse eine Freigabe verwendet** (`plan_release`, im Plan
   `vorkasse` mit `anzahlungen` – je `betrag` (jetzt) und `offen` (vorher) –,
   `summe`, `offen_nachher`, `weitere`, `freigegeben`, `hinweise`):
   ausdrücklich gewählte (`anzahlungen`, leere Liste = keine; die Oberfläche
   fragt mit Häkchen, weitere offene des Lieferanten wählbar), sonst die
   offenen Vorkassen desselben Lieferanten, die dem Beleg zugeordnet sind
   (`beleg`), seinen Bestellschein nennen (`bestellung`) oder seine
   Auftragsnummer (`auftrag`, verglichen nur nach Buchstaben und Ziffern wie
   WE/RE). Eine Vorkasse in einem anderen Kontenrahmen oder eine
   Anlage-Vorkasse zu einem Beleg ohne Buchungsfall Anlage wird nicht
   verrechnet (Hinweis; gewählt: abgelehnt). Eine nicht als Anlage gebuchte
   Vorkasse aus einem früheren Jahr an einem Anlagebeleg: Hinweis
   (Steuerberater prüft – in der EÜR des Zahlungsjahres als Ausgabe
   gezählt). Eine dem Beleg zugeordnete, nicht verwendete Vorkasse
   (`freigegeben`) ist nach der Freigabe nicht mehr zugeordnet (Warnung).
   Eine Lieferantengutschrift und ein „bei der Freigabe bezahlter“ Beleg
   verrechnen keine Vorkasse; ist dem Beleg eine zugeordnet, lehnt die
   Freigabe „bei der Freigabe bezahlt“ ab (sonst doppelt bezahlt).
4. **Zahlung eines freigegebenen Belegs vor seinem Belegdatum** (REST
   `…/payment`, MCP `book_incoming_payment`, Bankabgleich mit Art
   `eingangsbeleg`): Vorkasse und Verrechnung sofort in einem Zug (Punkt 1
   und 2), verrechnet höchstens der offene Betrag; mehr nur mit
   `ueberzahlung`, der Rest bleibt offene Vorkasse.
5. **Storno der Vorkasse** (REST `POST /api/sales/prepayments/{id}/cancel`,
   MCP `cancel_prepayment`, auch `cancel_incoming_payment` mit ihrer
   Zahlungs- oder Gebührenbuchung, „Lösen“ im Bankabgleich): alle noch
   gültigen Verrechnungen, Zahlung und Gebühr werden je gespiegelt
   (`Zahlungsstorno`), nicht vor Zahlung bzw. letzter Verrechnung; die
   Belege sind um ihren Betrag wieder offen. Höchstens einmal.
   **Eine Verrechnung allein** zurücknehmen: `cancel_incoming_payment` bzw.
   „Zahlung stornieren“ mit ihrer Umbuchung – die Vorkasse bleibt gebucht
   und ist um den Betrag wieder offen.
6. **Storno bzw. Verwerfen des Belegs**: die Verrechnung wird mit den übrigen
   Buchungen des Belegs gespiegelt und als storniert vermerkt; die Vorkasse
   ist um den Betrag **wieder offen** und keinem Beleg mehr zugeordnet
   (Hinweis), sodass der korrigierte Beleg sie übernimmt.

### EÜR

Siehe „EÜR (Zuflussprinzip)“: Ausgabe im Monat der Zahlung, auf den
Aufwandskonten der Belege, die sie bis zum Ende des Auswertungszeitraums
verrechnet haben, der Rest auf dem Anzahlungskonto mit Warnung; eine
spätere Verrechnung ändert frühere Zeiträume nicht. Vorkasse für
Anlagevermögen: keine Ausgabe, nur AfA. **Steuerberater prüft**,
insbesondere ob eine am Jahresende noch nicht verrechnete Vorkasse als
Betriebsausgabe des Zahlungsjahres gilt (§ 11 Abs. 2 EStG).

### Bankabgleich

Vorschlag „Vorkasse zu Bestellung/Auftragsnummer …“ bei Abbuchungen, deren
Verwendungszweck die Nummer eines versendeten Bestellscheins ohne
freigegebenen Beleg bzw. die Auftragsnummer einer Bestellposition nennt, zu
der noch kein Beleg freigegeben ist – nur noch **offene** Bestellungen: eine
eingelagerte oder stornierte Position zählt nicht, ein Bestellschein nur mit
mindestens einer offenen Position (oder ohne verknüpfte). Die Bestellsumme
(netto, Preise laut Angebot) wird immer als **Brutto** verglichen, auch als
Kleinunternehmer (der Lieferant berechnet ihm trotzdem Umsatzsteuer): je
Position mit Preis netto × (1 + Steuersatz), auf Cent gerundet, summiert;
Treffer (Konfidenz 75) bei höchstens 1 Cent Abweichung. Weder die Position
des Bestellscheins noch das Lieferantenangebot speichert einen Steuersatz:
jede Position nimmt den Regelsatz am Datum des Bestellscheins
(`elager_ust_satz`), sonst 19 %. Bestätigen mit dem Teil
`{art: "vorkasse", …Bezug}` (gespeichert als Teil der Art `vorlage` mit
Vorlage `vorkasse`, weil die Art-Prüfung der Teile-Tabelle auf SQLite nicht
änderbar ist) oder über „Mit Vorlage buchen“ → Vorkasse (Lieferant und
Auftragsnummer; Tag und Konto kommen vom Umsatz). „Lösen“ storniert die
Vorkasse ganz.

### Bestellungen

Die Bestellliste (`GET /api/orders`, MCP `list_orders`) trägt je Position
`vorkasse` (Summe der nicht stornierten Vorkassen; jede Vorkasse zählt nur
an **einer** Position: an ihrer eigenen, sonst an der ersten Position ihres
Bestellscheins bzw. mit Lieferant und Auftragsnummer – nicht an jeder Position
der Bestellung); die Oberfläche zeigt
„Vorkasse …“ an der Bestellung und bietet „Vorkasse erfassen“. Die
Statuskette offen → bestellt → AB erhalten → geliefert/Teillieferung →
eingelagert → abgeschlossen (mit Filter) gibt es seit dem FiBu-Nachzug;
„abgeschlossen“ zählt eine durch Vorkasse ausgeglichene Rechnung als bezahlt.

### Kleine Punkte im selben PR

- **Zahlstatus** (bezahlt, teilweise bezahlt, Guthaben, Filter) ist seit dem
  FiBu-Nachzug abgeleitet; die Verrechnung einer Vorkasse zählt jetzt als
  Zahlung. `Zahlungsart`/`Bezahlt_Am` werden nach einer Zahlung bewusst
  **nicht** gefüllt: sie bedeuten „bei der Freigabe bezahlt“ und sind nach
  der Freigabe gesperrt; Tag und Konto der letzten Zahlung stehen in den
  abgeleiteten Feldern `letzte_zahlung_am`/`letzte_zahlung_konto`.
- **Buchungstext höchstens 60 Zeichen:** ElagER kürzte schon immer auf 60
  Zeichen. „value too long for type character varying(60)“ bei der Freigabe
  mit „Amazon EU S.à r.l., Niederlassung Deutschland“ entsteht auf einer
  PostgreSQL-Datenbank mit `server_encoding` **SQL_ASCII**: dort zählt
  `VARCHAR(60)` Bytes, das „à“ zwei. ElagER erkennt das beim Laden des
  Schemas (`Schema::byte_text`) und kürzt dann auf 60 Bytes, ohne ein Zeichen
  zu zerteilen (Journaltext, Text und Auftragsnummer der Vorkasse). Tests:
  60 Zeichen mit „à“ auf SQLite und im Server-Job (PostgreSQL/MariaDB in
  UTF-8); die Byte-Kürzung als Unit-Test.
- **USt-IdNr. aus der Adresse** und der **einmalige Schlussrechnungs-Hinweis**
  im Freigabedialog: seit dem FiBu-Nachzug vorhanden (Tests
  `vat_id_from_the_address` bzw. Oberfläche); Vorkasse-Hinweise erscheinen im
  Freigabedialog ebenfalls nur einmal (als ℹ).

## Auftragsbestätigungen an Kunden (DDL v50, `feat/kunden-ab`, 20.12.2026)

Eine Auftragsbestätigung (`elager_kundenab`, Nummer `AB<Jahr>-<NNNN>`) ist
**kein Buchungsbeleg**: Bestätigen, Senden, Stornieren und die
Materialreservierung buchen nichts – weder im Journal noch im Lager. Erst die
Rechnung aus der AB („Bezug: Auftragsbestätigung AB…“) bucht wie jede
Rechnung beim Ausstellen. Eine Anzahlungsrechnung (§ 14 Abs. 5 UStG) mit
Buchung über erhaltene Anzahlungen ist geplant (PLAN.md). **Übergangslösung:**
Die Rechnung aus der AB zieht die Anzahlung als Minusposition „abzüglich
Anzahlung laut Auftragsbestätigung AB…“ ab, je Steuersatz anteilig (netto =
brutto / (1 + Satz)); die Rechnung bucht damit nur den Restbetrag als
Forderung und Erlös. Eine vorab erhaltene Anzahlung wird bis dahin als
Zahlung auf diese Rechnung bzw. nach Rücksprache erfasst. **Steuerberater
prüft** (insbesondere die Umsatzsteuer der Anzahlung bei Zufluss, § 13 Abs. 1
Nr. 1 a Satz 4 UStG). Die AB-PDFs liegen unter
`auftragsbestaetigungen/<Jahr>/` im Rechnungsordner (Handelsbrief,
Aufbewahrung 6 Jahre nach § 257 HGB).

## Anlagenabgänge (DDL v51, `feat/anlagenabgang`, 21.12.2026)

Entscheidungen des Nutzers (21.12.2026): Abgänge von Anlagen als
**Verkauf**, **Verschrottung**, **Verlust/Defekt** (Diebstahl, Verlust,
Defekt: außerplanmäßige Abschreibung) und **Entnahme ins Privatvermögen**
(Teilwert, den der Nutzer eingibt). Ein Verkauf geht auf beiden Wegen: über
eine Position der Ausgangsrechnung oder direkt („Abgang“). Konten und
EÜR-Zeilen: Steuerberater prüft (offene Punkte 46–51).

### Tabelle `elager_anlage_abgang`

Je Abgang eine Zeile: `Anlage_ID`, `Art` (`verkauf`, `verschrottung`,
`verlust`, `entnahme`; CHECK), `Am`, `Betrag` (Erlös bzw. Teilwert, ≥ 0),
`Entschaedigung` (Verlust: Versicherung, ≥ 0), `Restbuchwert` (der
ausgebuchte Wert nach der mitgebuchten AfA), `Grund` (bei `verlust` Pflicht),
`Konto`/`Bankkonto_ID` (Zahlungskonto des Geldes; `forderung` beim Verkauf per
Rechnung), `Rechnung_ID`/`Rechnungpos_ID`, `Belegnr`, die Journalzeilen
`Abgang_Buchung_ID` (Ausbuchung des Restbuchwerts), `Gegen_Buchung_ID`
(Erlös, Entnahme oder Entschädigung) und `AfA_Buchung_ID` (mitgebuchte AfA
des Abgangsjahres), der optionale Beleg (`Datei` als BLOB, `Datei_Name`,
`Datei_Typ`, `Datei_SHA256`), `Erfasst_Am`/`Erfasst_Von` und
`Storno_Am`/`Storno_Von`. Sperr-Trigger: nur `Storno_Am`/`Storno_Von` sind
änderbar, und das nur einmal; kein Löschen. `elager_rechnungpos` bekommt
`Anlage_ID` (Position verkauft diese Anlage). Die Anlage selbst steht auf
`abgegangen` mit `Abgang_Am`; der Storno setzt sie auf `aktiv` zurück.

### Buchungen

Alle als Eigenbeleg (Belegnummer = erste Buchungsnummer), Datum = Tag des
Abgangs (nicht in der Zukunft, nicht in einer festgeschriebenen Periode).

| Art | Buchungen |
| --- | --- |
| Verkauf (direkt) | Bank/Kasse/PayPal an `anlage_erloes` (Erlös); `anlage_abgang` an Anlagekonto (Restbuchwert) |
| Verkauf (Rechnung) | Ausstellen: die Position geht statt auf die Umsatzerlöse auf `anlage_erloes` (Forderungen an `anlage_erloes`, kein doppelter Erlös); dazu `anlage_abgang` an Anlagekonto |
| Verschrottung | `anlage_abgang` an Anlagekonto (Restbuchwert) |
| Verlust/Defekt | `anlage_afaa` an Anlagekonto (Restbuchwert); Entschädigung gesondert: Bank/Kasse/PayPal an `anlage_entschaedigung`, gebucht am Tag des Zahlungseingangs (`entschaedigung_am`, Vorgabe der Tag des Abgangs; nicht davor, nicht in der Zukunft, nicht in einer festgeschriebenen Periode) |
| Entnahme | Privatentnahmen an `entnahme_gegenstand` (Teilwert); `anlage_abgang` an Anlagekonto (Restbuchwert) |

Restbuchwert 0 € und kein Geld: keine Buchung, der Abgang wird nur vermerkt.
Kleinunternehmer: ohne Umsatzsteuer; bei Regelbesteuerung lehnt ElagER
Verkauf und Entnahme mit Betrag ab (offener Punkt 49).

**AfA:** Die AfA früherer Jahre muss gebucht sein, sonst Ablehnung („zuerst
AfA buchen für <Jahr>“). Ist für ein früheres Jahr schon AfA gebucht (auch
nur teilweise, etwa von Hand), gilt es als gebucht – kein Hinweis „AfA fehlt“. Die fällige AfA des Abgangsjahres (bei
`digital_1j` die volle AfA im Jahr der Anlagebuchung) bucht der Abgang mit,
zum Tag des Abgangs, und nennt sie in der Vorschau; der Restbuchwert danach
wird ausgebucht. „AfA buchen“ übergeht abgegangene Anlagen.

**Verkauf per Rechnung:** Eine Position nennt `anlage_id` (nur aktive
Anlagen, nur Kleinunternehmer, Menge 1). Das Ausstellen bucht die Rechnung
mit dem Nettobetrag dieser Positionen auf `anlage_erloes` und schreibt den
Abgang (Art `verkauf`, `Konto` `forderung`) in derselben Transaktion. Der
**Storno der Rechnung** storniert die Abgangsbuchungen (nicht die AfA) und
setzt die Anlage auf `aktiv`. Der Erlös zählt in der EÜR mit der Zahlung
der Rechnung (Zuflussprinzip, Aufteilung wie bei jeder Rechnung). Ist die
Anlage in einem anderen Kontenrahmen gebucht als dem, den die Firma am
Rechnungstag führt (Kontenrahmen gewechselt), lehnt das Ausstellen ab: den
Abgang dann direkt buchen.

**Kleinunternehmergrenze (§ 19 UStG):** Positionen mit Anlagegut zählen
nicht zum Umsatz der Grenzprüfung (Gesamtumsatz nach § 19 Abs. 2 UStG ohne
die Umsätze von Wirtschaftsgütern des Anlagevermögens) – weder beim
Ausstellen noch in der Summe des Jahres; der Storno einer solchen Rechnung
(seine Positionen tragen kein `Anlage_ID`) wird über `Bezug_ID` ebenso
herausgerechnet. Steuerberater prüft (offener Punkt 51).

**Gleichzeitige Zugriffe:** Abgang und Storno lesen die Anlage mit
Sperre (`FOR UPDATE`); der Status kommt aus dieser sperrenden Lesung
(MySQL/MariaDB lesen sonst aus dem Schnappschuss der Transaktion), die
AfA-Zeilen werden auf MySQL/MariaDB sperrend gegengeprüft. Das Setzen auf
`abgegangen` bzw. zurück auf `aktiv` muss genau eine Zeile treffen, sonst
Ablehnung („inzwischen abgegangen“) und die ganze Transaktion wird
zurückgerollt – zwei gleichzeitig ausgestellte Rechnungen verkaufen dieselbe
Anlage also nicht zweimal.

**Storno des Eingangsbelegs:** Ein Beleg, dessen Anlage abgegangen ist,
lässt sich erst nach dem Storno des Abgangs stornieren (Meldung nennt den
Weg).

**Vorschau und Bestätigung:** REST `POST /api/sales/assets/{id}/disposal/preview`
(JSON) zeigt die Buchungen, gebucht wird nur über
`POST /api/sales/assets/{id}/disposal` (multipart: `felder` = JSON mit
`confirm: true`, optional `datei`); MCP `dispose_asset` (ohne `confirm: true`
nur Vorschau, Datei als `datei_name` + `datei_base64`). Ein zweiter Abgang
derselben Anlage wird abgelehnt.

**Storno eines direkten Abgangs:** `POST /api/sales/assets/disposals/{id}/cancel`
(`confirm: true`, optional `am`), MCP `cancel_asset_disposal`, oder Storno
einer seiner Buchungen im Journal (`cancel_manual_booking`): alle Buchungen
des Abgangs werden gespiegelt, die mitgebuchte AfA bleibt (eigener Storno im
Journal), die Anlage ist wieder `aktiv`. Ein Abgang per Rechnung wird nur
über den Storno der Rechnung zurückgenommen. Den Beleg liefert
`GET /api/sales/assets/disposals/{id}/file`.

### Konten (Steuerberater prüft)

Neue Buchungsfälle in `skr03.csv`/`skr04.csv`; bestehende Installationen
bekommen sie einmal ergänzt (Marker `konto_cases_v51`), einmal werden die
zugeordneten Konten mit „Steuerberater prüft“ markiert und eine leere
EÜR-Zeile gefüllt (Marker `konto_abgang_v51`), ohne Änderungen des Nutzers zu
überschreiben.

| Buchungsfall | SKR03 | SKR04 | EÜR-Zeile (Bezeichnung) |
| --- | --- | --- | --- |
| `anlage_erloes` | 8829 | 4849 | Veräußerung oder Entnahme von Anlagevermögen |
| `anlage_abgang` | 2310 | 6895 | Restbuchwert der ausgeschiedenen Anlagegüter |
| `anlage_afaa` | 4840 | 6230 | AfA auf bewegliche Wirtschaftsgüter |
| `entnahme_gegenstand` | 8905 | 4605 | Veräußerung oder Entnahme von Anlagevermögen |
| `anlage_entschaedigung` | 2742 | 4970 | Sonstige Betriebseinnahmen |

SKR04 aus der GnuCash-Vorlage (Bezeichnungen dort; EÜR-Zeile und
Prüfkennzeichen ergänzt). SKR03 nach der DATEV-Systematik in
`skr03_konten.csv` (Quelle `elager`), **lokal nicht belegt**. Der Typ folgt
dem Buchungsfall (`anlage_erloes`, `entnahme_gegenstand`,
`anlage_entschaedigung` Ertrag; `anlage_abgang`, `anlage_afaa` Aufwand).

### EÜR

Ohne neue Regeln: Erlös und Entschädigung (Geld gegen Ertrag) sind
Betriebseinnahmen, die Entnahme (Privatentnahme gegen Ertrag) ist
Betriebseinnahme, Restbuchwert und AfaA (Aufwand gegen Anlagekonto) sind
Betriebsausgaben zum Buchungsdatum, Stornos mindern sie.

### Oberfläche

Anlagenverzeichnis: je aktiver Anlage **Abgang** (Dialog: Art, Datum,
Erlös/Teilwert, Entschädigung, Zahlungskonto mit eigenem Bankkonto, Grund,
Beleg; Vorschau, dann Sicherheitsabfrage), in der Statusspalte der Abgang
(Art, Datum, Betrag, Rechnung oder Belegnummer, Beleg, Grund) und für direkte
Abgänge **Abgang stornieren**. Rechnungseditor (Kleinunternehmer): je
Position optional **Anlagegut** (aktive Anlagen mit Restbuchwert).

## Unverbindliche Prognosen

Rechtsverbindlich ist nur, was der Steuerberater bzw. das Finanzamt
feststellt. Prognosen aus dem Journal helfen aber bei Entscheidungen
(Nutzer, 15.12.2026). Jede Prognose ist in Oberfläche, PDF und MCP-Ausgabe
sichtbar als **„Unverbindliche Prognose – keine Steuer- oder
Rechtsberatung“** gekennzeichnet, mit Stichtag und den getroffenen Annahmen.

| Prognose | Grundlage |
| --- | --- |
| **Kleinunternehmer-Grenzen** 25.000 € (Vorjahr) / 100.000 € (laufendes Jahr): voraussichtliches Erreichen | Umsatz bisher + offene Rechnungen + Hochrechnung nach Monatsverlauf; Warnung ab 80 % (wie in `ANGEBOT-RECHNUNG.md`) |
| **Jahresergebnis EÜR** (voraussichtlicher Gewinn) | Einnahmen/Ausgaben bisher, Hochrechnung auf das Jahr; wahlweise linear oder nach Vorjahresverlauf |
| **Liquiditätsvorschau** (4–12 Wochen) | Bankbestand + fällige offene Posten (nach Zahlungsziel, mit bisherigem Zahlungsverhalten des Kunden) − bekannte Ausgaben (offene Bestellungen) |
| **Bilanzähnliche Vorschau** | Bank, Kasse, Forderungen, Lagerwert (aus dem Bestand, `stock_value`), offene Verbindlichkeiten; ausdrücklich keine Bilanz im Rechtssinn |
| **Steuerschätzung** | grobe Einkommensteuer-Rücklage auf den prognostizierten Gewinn mit einem vom Nutzer eingestellten Prozentsatz (kein Steuerrechner) |
| **Umsatz je Kunde/Projekt** | Rechnungen und Zahlungen; Trend je Quartal |

Die Annahmen (Hochrechnungsart, Rücklagensatz, Zeitraum) stellt der Nutzer
ein; ElagER speichert keine Prognose als Beleg und bucht nichts aufgrund
einer Prognose.

## Bankabgleich (Phase J4)

Import von Kontoauszügen (CAMT.053). Zuordnung: IBAN des Zahlers →
Kundenadresse (Tabelle Bankkonten) → offene Rechnungen; Verwendungszweck mit
Rechnungsnummer hat Vorrang. Vorschläge werden bestätigt, nicht automatisch
gebucht.

### Umsetzung J4 (DDL v41, `feat/fibu-bankabgleich`, 19.12.2026)

Entscheidungen des Nutzers: Formate CAMT.053 (Tagesauszug), CAMT.052
(Umsätze untertags), MT940 und PayPal-CSV; nicht zuordenbare Umsätze „mit
Vorlage buchen“; Saldenabgleich „mit Warnung“ (kein Fehler). Nach dem
ersten Stand (19.12.2026): Sammelzahlung im selben PR, je eigenem Bankkonto
ein eigenes Sachkonto, Eröffnungsbuchung je Zahlungskonto.

- **Tabellen** (`src/db/ddl_bank.rs`, SQLite, PostgreSQL, MariaDB):
  `elager_kontoauszug` – eine Zeile je importierter Datei mit der Datei selbst
  (BLOB) und ihrem SHA-256 (eindeutig), Format, Zahlungskonto (`bank`,
  `paypal`), eigenem Bankkonto, IBAN bzw. BLZ/Konto laut Datei,
  Auszugsnummer, Zeitraum, Anfangs- und Endsaldo, Zahl der Umsätze in der
  Datei und der neu übernommenen, Hinweisen des Imports. Trigger verbieten
  jedes UPDATE und DELETE (GoBD: die Originaldatei bleibt unverändert).
  `elager_bankumsatz` – je Umsatz Buchungstag, Valuta, Betrag mit Vorzeichen
  (Eingang positiv), Währung, Gegenname, Gegen-IBAN/BIC,
  Verwendungszweck, Buchungstext, Bank-Referenz, End-to-End-ID, Saldo danach
  (PayPal), Dedupe-Schlüssel (eindeutig), Status `offen` | `zugeordnet` |
  `ignoriert`, Buchung, Rechnung bzw. Eingangsbeleg, Vorlage, Grund. Die
  Bankdaten sind unveränderlich; änderbar sind nur Status und Zuordnung
  (Trigger), `zugeordnet` nur mit vorhandener Buchung, `ignoriert` nur mit
  Grund. Gelöscht wird nichts.
  `elager_bankumsatz_teil` – die Buchungen, mit denen ein Umsatz erledigt
  ist: je Teil Art (`rechnung`, `eingangsbeleg`, `vorlage`), Kopfbuchung,
  Beleg bzw. Vorlage, Betrag (ohne Vorzeichen) und `Fremdbuchung` (1: nur mit
  einer vom anderen Konto aus gebuchten Umbuchung verknüpft). Beim Lösen wird
  jeder Teil einmal als gelöst markiert (`Geloest_Am`, `Geloest_Von`); sonst
  ist der Teil unveränderlich und wird nie gelöscht (Trigger). Die Spalten
  `Buchung_ID`, `Rechnung_ID`, `Eingangsbeleg_ID`, `Vorlage` des Umsatzes
  nennen den ersten Teil.
- **Formate** (`src/domain/bankimport.rs`, reine Parser): CAMT.053/.052 in
  den Versionen .001.02 bis .001.08 (nur gebuchte Einträge `BOOK`; vorgemerkte
  werden übersprungen und genannt; Sammelbuchungen mit Beträgen je
  Einzelposten werden nur aufgeteilt, wenn die Einzelbeträge zusammen genau
  den Betrag des Eintrags in seiner Währung ergeben – sonst bleibt der
  Eintrag ein Umsatz, mit Hinweis; Endsaldo `CLBD` bzw. `ITBD`), MT940
  (`:20:` `:25:` `:28C:` `:60F:` `:61:` `:86:` `:62F:`, deutsche Unterfelder
  ?00 Buchungstext, ?20–?29/?60–?63 Verwendungszweck mit `SVWZ+`/`EREF+`,
  ?30 BIC, ?31 IBAN/Konto, ?32/?33 Name; UTF-8 oder Windows-1252), PayPal-CSV
  (deutscher oder englischer Export, `;` oder `,`, Spalten nach Kopfzeile,
  Dezimalkomma oder -punkt; nur abgeschlossene Zahlungen in Euro, Gebühr als
  eigener Umsatz mit Referenz `<Transaktionscode>-GEBUEHR`, Endsaldo aus der
  Spalte „Guthaben“). Höchstens 20 MB je Datei.
- **Import**: Vorschau ohne Speichern (Format, Konto laut Datei, Zeitraum,
  Summen, schon bekannte Umsätze, Vorschlag für das Zahlungskonto: das eigene
  Bankkonto mit der IBAN des Auszugs bzw. mit BLZ/Kontonummer aus MT940
  `:25:`). CAMT und MT940 nur zum Zahlungskonto Bank, PayPal-CSV nur zu PayPal,
  nie zur Kasse; eine IBAN, die nicht zum gewählten Bankkonto passt, wird
  abgewiesen. Dieselbe Datei (SHA-256) wird abgewiesen; überlappende Auszüge
  übernehmen nur neue Umsätze. Dedupe-Schlüssel = SHA-256 aus Zahlungskonto,
  Bankkonto, Bank-Referenz, Buchungstag, Betrag und laufender Nummer gleicher
  Umsätze in der Datei (eine Bank kann eine Referenz an einem anderen Tag
  wieder vergeben; dieselbe Referenz zweimal in einer Datei bricht den Import
  nicht ab), ohne Referenz aus Buchungstag, Betrag, Gegen-IBAN,
  Verwendungszweck und laufender Nummer. **Mögliche Duplikate**: ein neuer
  Umsatz mit gleichem Zahlungs- und Bankkonto, Tag, Betrag und Gegen-IBAN wie
  ein gespeicherter mit anderem Schlüssel (erst CAMT.052, dann CAMT.053; MT940
  und CAMT desselben Kontos) wird in der Vorschau genannt; der Nutzer hakt ihn
  zum Überspringen an (`ueberspringen`) oder übernimmt ihn (Hinweis am
  Auszug).
- **Vorschläge** (nur Vorschläge, nie automatisch gebucht), je offenem Umsatz
  höchstens fünf mit Konfidenz 0–100 und Grund:
  1. ElagER-Nummer im Verwendungszweck (Rechnung, Storno-/Gutschriftsnummer,
     Eingangsbeleg `EB…`) als eigenes Wort – kein Buchstabe und keine Ziffer
     direkt davor oder dahinter, Leerzeichen und Satzzeichen zwischen ihren
     Zeichen erlaubt (Zeilenumbrüche der Bank): 100 bei gleichem Betrag, 92
     Teilbetrag, 90 mehr als offen;
  2. Rechnungsnummer des Lieferanten (`Fremd_Belegnr`) als eigenes Wort: 95/88/86;
  3. IBAN der Gegenseite gehört zur Adresse (Tabelle Bankkonten) bzw. zum
     Eingangsbeleg (`Lieferant_IBAN`): 80 bei gleichem Betrag, 50 als einziger
     offener Posten dieser Adresse, sonst 30;
  4. nur Eingangsbelege: Name der Gegenseite passt zum Lieferanten: 60/25;
  5. **Sammelzahlung** (Art `kombination` mit den Teilen): mehrere Nummern im
     Verwendungszweck, deren offene Beträge zusammen genau den Umsatz ergeben
     (98) bzw. mehr (70, der letzte Beleg teilweise); sonst die offenen Posten
     derselben Adresse (IBAN), von denen 2–5 (aus den ältesten zwölf) genau auf
     den Cent den Betrag ergeben (75);
  6. **Geldtransit** (Art `geldtransit`): eine nicht stornierte
     Geldtransit-Buchung über denselben Betrag, mit dem Sachkonto dieses
     Kontos auf der richtigen Seite, höchstens 5 Tage entfernt und noch nicht
     von diesem Konto aus verknüpft (85) – verknüpfen statt doppelt buchen.

  Liegt der Buchungstag vor dem Rechnungsdatum (bzw. bei einer Erstattung
  vor dem Belegdatum), trägt der Vorschlag einen Hinweis: eine
  **Vorauszahlung** bucht ElagER dort nicht (`record_payment` weist eine
  Zahlung vor dem Rechnungsdatum ab); Datum des Belegs prüfen oder den Umsatz
  anders buchen bzw. ignorieren. Die Zahlung eines **Eingangsbelegs** vor
  seinem Belegdatum ist seit dem FiBu-Nachzug erlaubt (Vorkasse) und hat
  keinen Hinweis mehr. Seit v49 schlägt ElagER bei einer Abbuchung, deren
  Verwendungszweck eine noch nicht berechnete Bestellung nennt
  (Bestellnummer `BE…` eines versendeten Bestellscheins oder die
  Auftragsnummer des Lieferanten einer Bestellposition), **„Vorkasse zu …“**
  vor (Konfidenz 75 bei passender Bestellsumme, sonst 65); bestätigt als Teil
  `{art: vorkasse, adr_id, lieferant_auftrag | bestellung_id | bestellen_id |
  eingangsbeleg_id}` bzw. mit der Vorlage `vorkasse`.

  Die Richtung entscheidet: Geldeingang → Zahlung einer Rechnung oder
  Erstattung eines Lieferanten-Guthabens; Geldausgang → Zahlung eines
  Eingangsbelegs oder Erstattung eines Kunden-Guthabens (nur bis zur Höhe des
  Guthabens).
- **Bestätigen** ruft die vorhandenen Funktionen auf –
  `journal::record_payment` / `refund` bzw. `incoming::record_payment` /
  `record_refund` (als `_tx`-Varianten, damit Buchung und Zuordnung in einer
  Transaktion stehen) – mit Buchungstag, Betrag, Zahlungskonto und Bankkonto
  des Umsatzes; Teilzahlungen wie dort. Überzahlung nur ausdrücklich
  (`ueberzahlung: true`): bei Eingangsbelegen wie in `incoming`, bei
  Rechnungen prüft der Bankabgleich vorher (eine bezahlte Rechnung oder ein
  Betrag über dem offenen wird sonst abgewiesen; die Zahlung von Hand erlaubt
  die Überzahlung weiterhin). Ein festgeschriebener Monat verschiebt die
  Buchung wie bei jeder automatischen Buchung auf den 1. des ersten offenen
  Monats. Vorher zeigt ein Probelauf (`plan`), was gebucht würde.
- **Sammelzahlung**: statt eines Belegs `teile` – je Teil Rechnung,
  Eingangsbeleg oder Vorlage (für den Rest) mit Betrag; die Summe muss genau
  den Umsatz ergeben, jeder Beleg höchstens einmal, höchstens 20 Teile. Jeder
  Teil bucht über dieselben Funktionen, alles in einer Transaktion (ein
  abgewiesener Teil verwirft alle). Liegt der Buchungstag in einem
  festgeschriebenen Monat, buchen alle Teile zum 1. des ersten offenen Monats
  (`journal::shifted_date`, wie Zahlungen und verspätete Belege) – auch ein
  Vorlagen-Teil (z. B. Nebenkosten des Geldverkehrs); dessen Text endet dann
  auf „(Umsatz vom TT.MM.JJJJ)“. Der Probelauf zeigt das verschobene Datum
  (Inhaber, 19.12.2026). Eine einzelne Vorlagenbuchung („Mit Vorlage buchen“)
  bleibt eine manuelle Buchung: dort wählt der Nutzer ein offenes Datum.
- **Vorlagen** für Umsätze ohne Beleg über `ledger::post_manual`:
  Nebenkosten des Geldverkehrs (neue Vorlage `nebenkosten`, Buchungsfall
  `nebenkosten_geldverkehr` an Bank/PayPal; nur Abbuchungen), Privatentnahme
  (Abbuchungen), Privateinlage (Gutschriften), Geldtransit zu bzw. von einem
  anderen Zahlungskonto – auch einem anderen eigenen Bankkonto
  (`gegen_bankkonto_id`). Text vorgegeben aus Vorlage und Verwendungszweck
  (höchstens 60 Zeichen). Eine manuelle Buchung im festgeschriebenen Monat
  wird wie immer abgewiesen; der Nutzer wählt ein Datum im offenen Monat.
  **Geldtransit nie doppelt**: gibt es schon eine passende Geldtransit-Buchung
  (gleicher Betrag, dieselben zwei Sachkonten, ±5 Tage), weist ElagER eine
  zweite ab und nennt sie; der Umsatz der Gegenseite wird mit ihr nur
  verknüpft (`buchung_id`, Teil mit `Fremdbuchung = 1`, nichts gebucht).
  Doppelt buchen nur ausdrücklich (`doppelt: true`).
- **Ignorieren** nur mit Grund (nichts gebucht). **Lösen**: ignoriert →
  offen; zugeordnet → Storno der Buchungen aller Teile mit `cancel_payment`
  (Rechnung bzw. Eingangsbeleg) bzw. `cancel_manual` (Vorlage) in einer
  Transaktion (Gegenbuchung, nie Löschen), Teile als gelöst markiert, dann
  offen. Wurde eine Buchung schon anderswo storniert, wird nur ihre Zuordnung
  gelöst (Warnung). Ein nur verknüpfter Geldtransit wird nicht storniert (er
  gehört zum anderen Konto). Löst der Nutzer den Umsatz, der den Geldtransit
  gebucht hat, storniert ElagER ihn und löst in derselben Transaktion auch die
  Verknüpfung des Umsatzes der Gegenseite (der wieder offen ist; die Meldung
  nennt ihn). Wird die Buchung anders storniert (Journal), bleibt die
  Verknüpfung, und die Warnung nennt den Umsatz.
- **Sachkonto je Bankkonto**: jedes eigene Bankkonto bekommt ein eigenes
  Sachkonto über den Buchungsfall `bank_<ID>` der Kontenzuordnung
  (`journal::bank_case`); ohne Zuordnung gilt das Konto von `bank` (SKR03
  1200, SKR04 1800). Zahlungen (Rechnung, Eingangsbeleg, Erstattungen, auch
  von Hand), Freigaben mit Zahlung und Vorlagen mit Bankkonto buchen auf das
  Sachkonto ihres Bankkontos; Stornos kehren die Konten der Originalbuchung
  um. Die Liste unter Bankabgleich → „Sachkonten und Eröffnungsbuchung“
  schlägt für ein weiteres Konto die nächste freie Nummer nach dem Konto von
  `bank` im selben Hunderterbereich vor (ein Aktivkonto des Kontenrahmens
  bevorzugt); der Nutzer bestätigt. Abgewiesen wird eine Nummer, die schon
  einem anderen Buchungsfall gehört, oder ein Konto, das im Kontenrahmen kein
  Aktivkonto ist. PayPal bleibt beim Buchungsfall `paypal` (SKR03 1210 / SKR04
  1810), die Kasse bei `kasse`. EÜR, DATEV und Projektergebnis zählen die
  `bank_<ID>`-Konten zu den Geldkonten – und zusätzlich jedes Konto, auf das
  das Journal mit den Buchungsfällen `bank`, `bank_<ID>`, `kasse`, `paypal`,
  `geldtransit` oder `eroeffnung` gebucht hat (ohne Forderungen,
  Verbindlichkeiten, Erfolgskonten und Konten anderer Buchungsfälle): ändert
  der Nutzer die Zuordnung von `bank`, bleibt das alte Bankkonto ein Geldkonto
  für EÜR, DATEV-Export und Projektergebnis.
  **Einmal gebucht, bleibt die Zuordnung:** gibt es Buchungen dieses
  Bankkontos (`Bankkonto_ID`) oder auf seinem Sachkonto, lässt sich ein
  zugeordnetes `bank_<ID>` nicht mehr ändern, lösen oder löschen (auch nicht
  über die Kontenzuordnung oder deren CSV-Import). Die erste Zuordnung ist
  erlaubt; frühere Buchungen bleiben auf dem Konto von `bank`, der
  Saldenabgleich warnt dann („hat früher auf das Sachkonto … gebucht“).
- **Eröffnungsbuchung** (Vorlage `eroeffnung` in `ledger::post_manual`): einmal
  je Sachkonto (Bankkonten ohne eigenes Sachkonto teilen sich die von `bank`)
  zum Stichtag, nie nach einer anderen Buchung dieses Sachkontos (stornierte
  Paare zählen nicht); die Zeilen der Kontenzuordnung des Sachkontos werden
  vor der Prüfung gesperrt, zwei gleichzeitige Eröffnungsbuchungen gehen so
  nicht beide durch; Anfangsbestand Konto an
  Saldenvorträge (Buchungsfall `saldenvortrag`, SKR03/SKR04 9000 – Steuerberater
  prüft) oder an Privateinlage; ein negativer Bestand (Überziehung)
  Saldenvorträge an Konto, nie als Privateinlage. Vorschlag aus dem
  Anfangssaldo des ersten Kontoauszugs des Kontos. Als manuelle Buchung im
  festgeschriebenen Monat abgewiesen. Eine zweite wird abgewiesen, solange die
  erste nicht storniert ist (Korrektur: im Journal stornieren, neu buchen).
  Der Buchungsfall `saldenvortrag` kommt mit v41 in schon angelegte
  Kontenrahmen.
- **Saldenabgleich**: Endsaldo des Auszugs (CAMT/MT940 Endsaldo, PayPal
  letztes „Guthaben“) gegen den Saldo des Sachkontos dieses Bankkontos (bzw.
  von PayPal) im Journal am selben Tag. Gezählt werden die offenen Umsätze
  dieses Bankkontos. Eine Differenz ist eine Warnung mit Hinweis auf noch
  offene Umsätze, eine fehlende Eröffnungsbuchung oder verschobene
  Buchungen; buchen weitere eigene Bankkonten auf dasselbe Sachkonto (keine
  eigene Zuordnung), sagt eine Warnung, dass der Journalsaldo alle umfasst.
- Recht `einstellungen` wie die übrige Buchhaltung (alle `/api/sales/…`).

## DATEV-Export (Phase R4 = J5)

Buchungsstapel im DATEV-Format (EXTF) direkt aus dem Journal: Umsatz,
Soll/Haben-Kennzeichen, Konto, Gegenkonto, Belegdatum, Belegfeld 1
(Belegnr), Buchungstext; dazu Debitoren- und Kreditoren-Stammdaten.
Festgeschriebene Perioden werden als festgeschrieben exportiert.

### Umsetzung J5 (DDL v40, `feat/fibu-datev`, 18.12.2026)

- **Einstellungen** (Einstellungen → Betrieb → DATEV-Export): Beraternummer,
  Mandantennummer (trägt der Nutzer ein; ohne beide kein Export, Meldung
  „Beraternummer fehlt …“), Sachkontenlänge (Vorgabe 4, erlaubt 4–8),
  Beginn des Wirtschaftsjahres (Vorgabe 01.01.; immer der 1. eines Monats).
  **Ablage:** eigene Tabelle `elager_datev` mit genau einer Zeile
  (`Schluessel` = `datev`, eindeutig), nicht in `elager_firma`. Begründung:
  `elager_firma` ist nach `Gueltig_Ab` versioniert, und eine Version, die eine
  ausgestellte Rechnung nennt, wird nie geändert – die DATEV-Angaben stehen
  auf keinem Beleg und gelten ab dem Speichern für jeden Export (neuer
  Steuerberater = neue Nummern für alle Jahre); eine Versionierung würde nur
  neue Firmenversionen erzwingen. Bereiche nur in Rust geprüft (kein CHECK,
  SQLite kann ihn nachträglich nicht ändern). DDL **v40** (v39 belegt
  `feat/fibu-erstattungen`); Upgrade idempotent, Stempel-/Audit-Trigger wie
  die übrigen Verkaufstabellen.
- **Zeitraum:** `von`/`bis` innerhalb **eines** Wirtschaftsjahres (sonst
  Ablehnung mit Nennung des Wirtschaftsjahres); ohne Angabe das
  Wirtschaftsjahr von heute. Ein Stapel je Wirtschaftsjahr; Buchungsdatum
  (`Belegdatum` der Buchung) zählt, wie in EÜR und Kontoblatt.
- **Zeilen:** eine je Buchung: Umsatz (immer > 0, Dezimalkomma, ohne
  Tausenderpunkt), `S`, `EUR`, Konto = Soll-Konto, Gegenkonto = Haben-Konto,
  kein BU-Schlüssel (Kleinunternehmer), Belegdatum `TTMM`, Belegfeld 1 =
  Belegnummer (sonst Buchungsnummer; Zeichen außer `A–Z a–z 0–9 $&%*+-/`
  werden `-`, höchstens 36, mit Hinweis), Buchungstext (≤ 60),
  Festschreibung 1 für Buchungen in festgeschriebenen Monaten
  (`Periode` ≤ letzte Festschreibung), sonst 0. Stornos gehen so hinaus, wie
  sie im Journal stehen (gespiegelte Buchung, positiver Betrag), ohne
  Generalumkehr-Kennzeichen.
- **Personenkonten:** steht auf einer Seite das Sammelkonto `forderungen`
  der Kontenzuordnung und hat die Buchung eine Adresse, steht dort die
  **Kundennummer der Adresse** (`adr.KundNr`), die numerisch und im
  Debitorenbereich 10^L … 7·10^L − 1 liegen muss (L = Sachkontenlänge;
  10000–69999); bei `verbindlichkeiten` die **Kreditorennummer** aus
  `elager_kreditor` (70000–99999, also nur bei Sachkontenlänge 4). Fehlt eine
  Nummer, passt sie nicht oder gehört dieselbe Nummer zu zwei Adressen,
  verweigert der Export mit Nennung der Adresse (nie eine erfundene Nummer).
  Sachkonten müssen genau L Ziffern haben; mehrere Kontenrahmen im Zeitraum
  werden abgewiesen (ein Stapel kennt einen SKR).
- **Sammelkonten erkennen (Review #193):** Die Kontenzuordnung
  `forderungen`/`verbindlichkeiten` lässt sich auch nach Buchungen ändern
  (`set_account` prüft das nicht). Deshalb gilt als Sammelkonto nicht nur die
  heutige Zuordnung, sondern auch jedes Konto, das das Journal selbst als
  solches benutzt hat – nur aus eindeutigen Buchungen: Soll-Konto der
  Rechnungsbuchung (`Rechnung_ID`, kein Storno) = Forderungen; Haben-Konto
  der Freigabe eines Eingangsbelegs ohne Sofort-/Privatzahlung und ohne
  Belegtyp 381 sowie Soll-Konto seiner Zahlung (Belegart `Zahlung`, Haben ein
  Geldkonto, Soll keines) = Verbindlichkeiten. Erstattungen, Gutschriften,
  Überzahlungen und Stornos zählen nie; ein Konto, das die heutige Zuordnung
  für einen anderen Buchungsfall nutzt (Bank, Kasse, Aufwand …) oder dessen
  Typ Ertrag/Aufwand ist, gilt nie als Sammelkonto. Buchungen
  auf dem früheren Sammelkonto gehen so weiter auf das Personenkonto; die
  Vorschau warnt („Kontenzuordnung … wurde geändert“). Steht ein Konto in
  beiden Mengen, verweigert der Export.
- **Warnungen zum Debitor (Review #193):** `adr.KundNr` ist bei Lieferanten
  „unsere Kundennummer beim Lieferanten“; Debitorennummer bleibt dennoch die
  EleLa-Kundennummer (Nutzer, 15.12.2026). Die Vorschau (und MCP) warnt,
  wenn eine als Debitor exportierte Adresse auch Lieferant ist bzw. eine
  Kreditorennummer hat, und wenn ihre heutige Kundennummer von der
  `Kunde_Nr` auf ihren Rechnungen im Zeitraum abweicht (exportiert wird die
  heutige). Warnungen zu gekürzten Belegfeldern stehen zusammengefasst
  (Anzahl und die ersten fünf).
- **Stammdaten (Debitoren/Kreditoren):** nur die im Zeitraum bebuchten
  Personenkonten: Kontonummer, Name (Firma → Adressatentyp Unternehmen, sonst
  „keine Angabe“), Kurzbezeichnung, USt-IdNr. (Land und Nummer getrennt),
  Anschrift (Adressart `STR`, Land als ISO-Code), erste aktive
  Bankverbindung **der Adresse** aus `elager_bankkonto` (nie das alte
  `adr.IBAN`) mit IBAN, BIC, Bank, Kontoinhaber. Die IBAN steht vollständig
  in der Datei (für den Steuerberater), wird aber nirgends protokolliert und
  nie über MCP geliefert.
- **Datei:** Windows-1252, CR LF, `;`, Texte in `"` mit verdoppeltem `"`,
  Zeilenumbrüche im Text werden Leerzeichen; Zeichen, die Windows-1252 nicht
  kennt, werden `?` (Hinweis mit Anzahl). Dateinamen
  `EXTF_Buchungsstapel_<JJJJMMTT>_<JJJJMMTT>.csv` und
  `EXTF_Stammdaten_Debitoren_Kreditoren_<JJJJMMTT>_<JJJJMMTT>.csv`
  (`Content-Disposition: attachment`, `Cache-Control: no-store`).
- **REST** (Recht wie die Buchhaltung, `einstellungen`):
  `GET/PUT /api/sales/datev/settings`, `GET /api/sales/datev/preview?von=&bis=`,
  `GET /api/sales/datev/buchungsstapel.csv`, `GET /api/sales/datev/stammdaten.csv`.
  **MCP** `datev_export_summary` (lesend): Anzahl, Summen Soll/Haben,
  Zeitraum, Wirtschaftsjahr, festgeschriebene Buchungen, offene Monate,
  Anzahl Debitoren/Kreditoren, Fehler und Warnungen – keine Datei, keine
  Anschrift, keine IBAN. Oberfläche: Reiter „DATEV-Export“ unter Verkauf →
  Buchhaltung (Zeitraum, Vorschau, zwei Downloads).

**Annahmen zum DATEV-Format** (keine lokale Quelle der Spezifikation
vorhanden – **mit dem DATEV-Prüfprogramm bzw. vom Steuerberater prüfen**;
im Code mit `ASSUMPTION` markiert, Feldlisten als Konstanten in
`src/domain/datev.rs`):

1. Kopfzeile Formatversion 700 mit 31 Feldern in der Reihenfolge
   `"EXTF";700;Kategorie;Formatname;Formatversion;Erzeugt am
   (JJJJMMTTHHMMSSmmm);Importiert;Herkunft "RE";Exportiert von;Importiert
   von;Berater;Mandant;WJ-Beginn;Sachkontenlänge;Datum vom;Datum bis;
   Bezeichnung;Diktatkürzel;Buchungstyp 1;Rechnungslegungszweck 0;
   Festschreibung;WKZ;reserviert;Derivatskennzeichen;reserviert;reserviert;
   SKR;Branchenlösungs-ID;reserviert;reserviert;Anwendungsinformation`.
2. Buchungsstapel: Kategorie 21, Formatversion **13**, 125 Spalten;
   Festschreibung ist Spalte 114. Kopf-Festschreibung = 1 nur, wenn **alle**
   Zeilen in festgeschriebenen Monaten liegen, sonst 0 (die Zeile trägt ihr
   eigenes Kennzeichen).
3. Debitoren/Kreditoren: Kategorie 16, Formatversion **5**; ElagER schreibt
   die ersten 51 Spalten (bis zur ersten Bankverbindung) und lässt die
   übrigen weg – angenommen, der Import nimmt fehlende Spalten am Ende als
   leer. Im Kopf bleiben Datum vom/bis, Buchungstyp, Rechnungslegungszweck,
   Festschreibung und WKZ leer. Adressatentyp `2` = Unternehmen, `0` = keine
   Angabe; Adressart `STR`; EU-Land/EU-UStID getrennt.
4. Bereiche: Beraternummer 1001–9999999, Mandantennummer 1–99999,
   Sachkontenlänge 4–8, Personenkonten L+1 Stellen (Debitoren 10000–69999,
   Kreditoren 70000–99999 bei L = 4). Ein kürzeres Sachkonto wird nicht
   aufgefüllt, sondern abgewiesen.
5. Konto = Soll, Gegenkonto = Haben, Kennzeichen immer `S`; Storno ohne
   Generalumkehr; Länge Belegfeld 1 ≤ 36 mit eingeschränktem Zeichensatz;
   „Exportiert von“ ≤ 25 Zeichen, Bezeichnung ≤ 30.
6. Zeichensatz Windows-1252 („ANSI“), Zeilenende CR LF. Zahlen und
   Kennzeichen (Umsatz, Konten, Festschreibung, Adressatentyp,
   Hauptbankverbindung …) stehen ohne Anführungszeichen, Texte in `"`.
7. Nicht belegt: Buchungs-GUID, Leistungsdatum, Beleglink, KOST,
   Zahlungsbedingungen und weitere Bankverbindungen.

## Oberfläche und MCP

- Reiter „Buchhaltung“: Journal (filterbar), offene Posten, Kontoblatt,
  Summen und Salden, EÜR, Perioden festschreiben (J3).
- Manuelle Buchung (Eigenbeleg) mit Pflichttext; Recht wie die übrige
  Buchhaltung (`einstellungen`, siehe „Umsetzung J3“).
- Reiter „Eingangsbelege“ und „Offene Verbindlichkeiten“ (J2): Liste,
  Erfassen per Upload mit Vorschau der Vorbefüllung oder von Hand, Freigeben
  mit Zusammenfassung und Sicherheitsabfrage, Zahlung erfassen (Bank, Kasse,
  PayPal), Zahlung und Beleg stornieren, PDF ansehen, Mails abrufen.
- MCP (J2): `list_incoming_documents`, `get_incoming_document`,
  `open_payables`, `prefill_incoming_document` lesend;
  `create_incoming_document`, `discard_incoming_document`,
  `release_incoming_document`, `book_incoming_payment`,
  `book_incoming_refund` (v39), `cancel_incoming_payment`, `cancel_incoming_document`,
  `fetch_incoming_mail` nur mit `confirm: true`; `update_incoming_document`
  nur für neue Belege. Ab v37 `create_own_receipt` (Eigenbeleg) und
  `create_deposit_receipt` (Einlagebeleg, Anhänge als Base64) nur mit
  `confirm: true`, `deposit_suggestions` lesend; REST
  `POST /api/sales/incoming/own` (Multipart `felder` + `anhang`),
  `GET /api/sales/incoming/deposit-suggestions`,
  `GET /api/sales/incoming/{id}/attachments/{nr}`.
- Reiter „Bankabgleich“ (J4, `#/sales/journal?tab=bank`): Datei wählen,
  Vorschau mit Zahlungskonto und Bankkonto, Import; Umsätze nach Status und
  Auszug, Vorschläge als Chips (Konfidenz, Grund), Bestätigen nach Probelauf,
  offenen Posten von Hand zuordnen, mit Vorlage buchen, ignorieren, lösen;
  Saldo-Banner; Originaldatei herunterladen. MCP: `bank_statements`,
  `bank_open_lines` (mit Vorschlägen, Gegen-IBAN gekürzt) lesend,
  `bank_confirm_line` ohne `confirm: true` nur Probelauf. Importieren, Vorlagen,
  Ignorieren und Lösen nur in der Oberfläche bzw. per REST.
- Reiter „Ergebnis je Projekt“ (Verkauf → Buchhaltung) und „Ergebnis“ im
  Projekt: siehe Auswertungen.
- MCP: `list_bookings`, `open_items`, `account_balance`, `project_result`,
  (J3) `account_sheet`, `trial_balance`, `euer_report`, `list_accounts`,
  `period_status`, (J5) `datev_export_summary` (nur Kennzahlen) lesend; `book_payment`, `refund_credit` (v39), (J3) `post_manual_booking`,
  `cancel_manual_booking`, `add_incoming_attachments`, `add_receipt_proof`
  und `mark_receipt_proof_invalid` (v53) nur mit
  ausdrücklicher Bestätigung (`confirm: true`); kein MCP-Werkzeug zum
  Festschreiben. Bankdaten von Kunden per MCP nur gekürzt.
- REST (J3): `GET /api/sales/accounts`, `PUT /api/sales/accounts/{id}`,
  `POST /api/sales/journal/manual`, `POST /api/sales/journal/{id}/cancel`,
  `GET /api/sales/journal/sheet`, `GET /api/sales/journal/trial-balance`,
  `GET /api/sales/euer`, `GET /api/sales/euer.csv`, `GET /api/sales/periods`,
  `GET /api/sales/periods/{periode}/summary`, `POST /api/sales/periods/lock`,
  `GET /api/sales/periods/booking-date?datum=` (wohin eine automatische
  Buchung dieses Datums fällt). J5: `GET/PUT /api/sales/datev/settings`,
  `GET /api/sales/datev/preview`, `GET /api/sales/datev/buchungsstapel.csv`,
  `GET /api/sales/datev/stammdaten.csv`. J4: `POST /api/sales/bank/preview`
  und `POST /api/sales/bank/import` (Multipart `datei`, `konto`,
  `bankkonto_id`), `GET /api/sales/bank/statements`, `…/statements/{id}`,
  `…/statements/{id}/balance`, `…/statements/{id}/file`,
  `GET /api/sales/bank/lines?status=&auszug_id=&konto=&von=&bis=&vorschlaege=true`,
  `GET …/lines/{id}`, `GET …/lines/{id}/suggestions`, `POST …/lines/{id}/plan`,
  `POST …/lines/{id}/confirm`, `…/book`, `…/unlink` (je `confirm: true`),
  `POST …/lines/{id}/ignore` (`grund`).

- Anlagevermögen (v47): Reiter „Anlagen“ mit Anlagenverzeichnis und „AfA
  buchen“ (Vorschau, Sicherheitsabfrage); MCP `list_fixed_assets` lesend,
  `book_depreciation` ohne `confirm: true` nur Vorschau; REST
  `GET /api/sales/assets`, `GET|POST /api/sales/assets/depreciation`.
- Wareneingang ohne Rechnung (v43): Reiter „WE ohne Rechnung“ mit Ausgleichen
  und Nachbuchen (Auswahl); Freigabe ordnet über Bestellschein,
  Auftragsnummer oder Auswahl zu und fragt nach der Schlussrechnung;
  Bestellungen → „Eingänge“ → „Zurücknehmen“; MCP
  `goods_received_not_invoiced` lesend, `backfill_goods_receipts`
  (Probelauf als Vorgabe), `settle_goods_receipts`, `reverse_goods_receipt`,
  `release_incoming_document` mit `schlussrechnung` und `bewegungen`.
- Vorkasse (v49): MCP `list_prepayments` lesend, `book_prepayment` und
  `cancel_prepayment` nur mit `confirm: true`, `release_incoming_document`
  mit `anzahlungen`; REST `GET/POST /api/sales/prepayments`,
  `POST /api/sales/prepayments/{id}/cancel`, `anzahlungen` am Freigabeplan
  und an der Freigabe; Oberfläche: „Vorkasse erfassen“ am neuen Beleg und an
  der Bestellung (Häkchen „Für Anlagevermögen“), Abschnitt „Vorkasse“ im
  Beleg mit Verrechnungen, Rest und Storno, Auswahl der Vorkasse mit Häkchen
  vor der Freigabe, Kennzeichen „Vorkasse …“ in der Bestellliste.

## Phasen

| Phase | Inhalt | Exitkriterium |
| --- | --- | --- |
| J1 | `elager_buchung`, Sperr-Trigger, Nummernkreis `BU`, automatische Buchungen bei Ausstellen/Zahlung/Storno, Nachbuchen bereits ausgestellter Rechnungen, offene Posten, „Zahlung erfassen“ statt „Bezahlt“ | Tests auf allen drei DBs: Journal unveränderbar (auch per REPLACE), Saldo je Rechnung korrekt bei Voll-/Teil-/Überzahlung und Storno, Nachbuchen idempotent |
| J2 | Eingangsbelege: Tabelle, Erfassung von Hand und aus ZUGFeRD/XRechnung, Freigabe mit Buchung, Zahlung, offene Verbindlichkeiten; Abholen aus dem IMAP-Postfach | Testbelege (PDF, ZUGFeRD, XRechnung) werden richtig vorbefüllt; vor der Freigabe keine Buchung; IMAP-Abruf legt jeden Anhang genau einmal an |
| J3 | Manuelle Buchungen, Kontoblatt, Summen- und Saldenliste, EÜR-Auswertung nach Zahlungsdatum, Perioden festschreiben; vollständiger Kontenrahmen. **Umgesetzt** (`feat/fibu-j3`, DDL v38) | Buchung in festgeschriebener Periode wird abgewiesen; EÜR aus Testdaten stimmt – beides getestet auf SQLite, PostgreSQL und MariaDB (`ledger_tests.rs`) |
| J4 | Bankabgleich: CAMT.053/.052, MT940, PayPal-CSV, Vorschläge, Bestätigen über die Zahlungsfunktionen, Sammelzahlung, Vorlagen, Geldtransit verknüpfen, Sachkonto je Bankkonto, Eröffnungsbuchung, Saldenabgleich. **Umgesetzt** (`feat/fibu-bankabgleich`, DDL v41); Annahmen unter „Umsetzung J4“ | Testauszug ordnet Zahlungen per IBAN und Rechnungsnummer richtig zu – getestet auf SQLite, PostgreSQL und MariaDB (`bank_tests.rs`, Parser in `bankimport_tests.rs`) |
| J5 | DATEV-Export (= R4), Debitoren- und Kreditoren-Stammdaten. **Umgesetzt** (`feat/fibu-datev`, DDL v40); Format ohne lokale Spezifikation, Annahmen unter „Umsetzung J5“ | Import in einem Prüfwerkzeug ohne Fehler – **steht noch aus** (DATEV-Prüfprogramm/Steuerberater); getestet sind Aufbau, Kodierung und Inhalt auf SQLite, PostgreSQL und MariaDB (`datev_tests.rs`) |
| J6 | Unverbindliche Prognosen (Kleinunternehmer-Grenzen, EÜR-Hochrechnung, Liquidität, bilanzähnliche Vorschau, Steuerrücklage) | Prognosen mit festen Testdaten reproduzierbar; Kennzeichnung „unverbindlich“ überall vorhanden |

Die IMAP-Ablage gesendeter Mails im Ordner „Gesendet“ ist mit #178 schon
umgesetzt. Mit den Mailordnern je Projekt (`feat/mail-projektordner`, DDL
v33) legt ElagER Kopien von Rechnungen, Angeboten und Bestellungen mit
Projekt in `Projekte/<Name>` ab, merkt sich ihre Message-ID
(`elager_mail_ablage`) und verschiebt Antworten darauf aus dem Posteingang
in den Projektordner (`src/projectmail.rs`, Abruf alle `[Mail] Antwortabruf`
Minuten). J2 hängt den Abruf der Eingangsrechnungen an denselben Lauf
(`projectmail::poll_replies`): Eingangsrechnungen zu Bestellungen eines
Projekts gehen dann ebenfalls in dessen Ordner (umgesetzt mit J2,
`src/incomingmail.rs`). Antworten an der Rechnung oder Bestellung selbst
anzeigen ist noch offen.

## Offene Punkte

1. ~~Debitorennummern~~: EleLa-Kundennummer (Nutzer, 15.12.2026).
2. ~~Festschreibung~~: Art einmalig wählbar, von Hand oder automatisch nach Frist (Nutzer, 15.12.2026).
3. ~~EÜR oder Bilanzierung~~: EÜR; Bilanzierung nicht im Umfang (Nutzer, 15.12.2026).
4. ~~Skonto und Bankgebühren~~: eigene Buchungsfälle (Nutzer, 15.12.2026).
5. ~~Kasse~~: zweites Zahlungskonto (Nutzer, 15.12.2026).
6. Skonto bei Regelbesteuerung: Umsatzsteuer anteilig korrigieren (Buchungsfall
   je Steuersatz); beim Kleinunternehmer entfällt das. Bis dahin lehnt ElagER
   Skonto bei Regelbesteuerung ab.
7. ~~PayPal~~: drittes Zahlungskonto, eigenes Finanzkonto SKR03 1210 / SKR04 1810 (Nutzer, 18.12.2026; Kontonummer: Steuerberater prüft).
8. ~~Kreditorennummer~~: eigener Nummernkreis 70000–99999, vergeben beim ersten Eingangsbeleg (Nutzer, 18.12.2026).
9. ~~Aufwandskonten~~: Wareneingang/Material, Werkzeug, GWG, Bürobedarf, Porto, Software, Fremdleistung, Nebenkosten des Geldverkehrs, dazu Verbindlichkeiten (Nutzer, 18.12.2026; Tabelle unter „Umsetzung J2“).
10. ~~Erstattung eines Guthabens~~: „Guthaben erstatten“, Forderungen an Bank, Kasse bzw. PayPal (v39, siehe „Erstattungen, Lieferantengutschriften, Überzahlung“).
11. ~~Gutschrift oder Erstattung eines Lieferanten~~ (Typ 381): Freigabe Verbindlichkeiten an Aufwand, optional mit Bezug; „Erstattung erhalten“ (v39).
12. Werkzeug und GWG als zwei Buchungsfälle (`werkzeug` = Werkzeuge und Kleingeräte, `gwg` = Sofortabschreibung bis 800 € netto); Abgrenzung und die Nummern SKR03 1210, 3100, 4964, 1571, 1576: Steuerberater prüft. Anlagen über 800 € netto lehnt die Freigabe als GWG ab und verweist auf den Buchungsfall `anlage` (v47, siehe „Anlagevermögen“).
13. Vorsteuer bei Regelbesteuerung buchen (Aufwand netto + Vorsteuer je Satz an Verbindlichkeiten); bis dahin lehnt die Freigabe ab.
14. ~~Überzahlung an einen Lieferanten~~: nur ausdrücklich (`ueberzahlung`), Guthaben negativ in den offenen Verbindlichkeiten, Ausgleich per „Erstattung erhalten“ (v39). Verrechnung siehe 21.
15. ~~Kontenrahmen vollständig~~: GnuCash SKR04 + scka, SKR03 aus scka + GnuCash-Beta (Nutzer, 18.12.2026). SKR03 bleibt unvollständig gegenüber DATEV.
16. Zeilennummern der Anlage EÜR: bewusst nicht geführt (keine belastbare lokale Quelle, jährlich wechselnd); Zuordnung nur nach Bezeichnung, Steuerberater prüft. Offen, ob eine Nummer je Formularjahr nachgetragen werden soll.
17. Kontonummern der neuen Vorlagen (`privatentnahme` SKR03 1800 / SKR04 2100) und die Typen der Konten aus den Quellen: Steuerberater prüft.
18. Bewertung der Sacheinlage (Einlagebeleg) und ihr Zeitpunkt als Betriebsausgabe zur Freigabe: Steuerberater prüft.
19. ~~Manuelle Buchungen mit Projekt im Ergebnis je Projekt~~: Ertrags- und Aufwandskonten nach Kontotyp, Geld- und Privatkonten nicht (v39).
20. Lieferantengutschrift zu einem privat bezahlten Beleg bzw. Eigen- oder Einlagebeleg: mindert sie die Privateinlage oder ist sie eine Privatentnahme? Bis zur Antwort des Steuerberaters lehnt die Freigabe ab.
21. Verrechnung einer Gutschrift oder eines Lieferantenguthabens mit einem offenen oder späteren Beleg desselben Kreditors: nicht umgesetzt (Verbindlichkeiten an Verbindlichkeiten verbietet der CHECK `Soll <> Haben`; ein Verrechnungskonto bräuchte eine Festlegung). Bis dahin Zahlung und Erstattung getrennt buchen.
22. EÜR-Behandlung von Erstattungen und Überzahlungen (anteilig auf die Erlös- bzw. Aufwandskonten im Monat des Geldflusses): Steuerberater prüft. Gebühren einer Erstattung werden nicht erfasst.
20. Nachgereichte Anhänge lassen sich nicht entfernen (Trigger, Nummernlücken); Abhilfe: Beleg verwerfen und neu erstellen.
21. ~~Verspäteter Beleg in festgeschriebenem Monat~~: automatische Buchungen zum 1. des ersten offenen Monats, Belegdatum im Text; manuelle weiter abgewiesen (Nutzer, 18.12.2026).
22. ~~Automatische Festschreibung~~: erst nach der ersten Festschreibung von Hand; hält an Monaten mit neuen Eingangsbelegen oder Entwürfen an (Nutzer, 18.12.2026).
23. Kein Jahresabschluss: kein Vortrag des Ergebnisses auf das Kapitalkonto (für die EÜR nicht nötig). Offen, ob ein Abschluss je Jahr gewünscht ist.
24. DATEV-Format (Feldfolge von Kopf, Buchungsstapel und Debitoren/Kreditoren, Formatversionen 13 und 5, Festschreibung im Kopf, Adressatentyp, gekürzte Stammdaten mit 51 Spalten): ohne lokale Spezifikation umgesetzt – mit dem DATEV-Prüfprogramm bzw. vom Steuerberater prüfen (Annahmen unter „Umsetzung J5“).
25. Abweichende Sachkontenlänge (≠ 4): Kreditorennummern von ElagER sind fünfstellig und passen dann nicht; der Export lehnt ab. Offen, ob Konten mit Nullen aufgefüllt werden sollen.
26. Eigene Debitorennummer analog `elager_kreditor` (vergeben bei der ersten Rechnung, unveränderlich) statt `adr.KundNr`, das bei Lieferanten die eigene Kundennummer beim Lieferanten ist und änderbar bleibt: Nutzer entscheidet; bis dahin warnt der Export (Review #193).
27. ~~Bankabgleich: Sammelzahlung~~: ein Umsatz in Teilen auf mehrere Rechnungen und Eingangsbelege, Rest mit Vorlage (Nutzer, 19.12.2026; „Umsetzung J4“).
28. ~~Bankabgleich: Sachkonto je Bankkonto~~: Buchungsfall `bank_<ID>`, Vorschlag der nächsten freien Nummer, Nutzer bestätigt (Nutzer, 19.12.2026). Die Nummern der weiteren Bankkonten: Steuerberater prüft.
29. Bankabgleich: Fremdwährungsumsätze (PayPal in USD u. a.) werden übersprungen und genannt; ebenso vorgemerkte CAMT-Einträge. Konto der Nebenkosten des Geldverkehrs (aus der Kontenzuordnung, Buchungsfall `nebenkosten_geldverkehr`) und Buchung von PayPal-Gebühren als eigene Umsätze: Steuerberater prüft.
30. ~~Bankabgleich: Eröffnungsbuchung~~: einmal je Sachkonto gegen Saldenvorträge (SKR03/SKR04 9000) oder Privateinlage (Nutzer, 19.12.2026). Konto 9000 und die Behandlung in der EÜR (kein Erfolgskonto): Steuerberater prüft.
31. Bankabgleich: eine Zahlung vor dem Rechnungsdatum (Vorauszahlung, Anzahlung eines Kunden) bucht ElagER nicht (erhaltene Anzahlungen von Kunden bleiben offen). ~~Geleistete Anzahlungen an Lieferanten~~: seit v49 über „Geleistete Anzahlungen“ (siehe „Vorkasse und Zahlstatus“). Bisher: – der Vorschlag sagt es. Offen, ob Anzahlungen (erhaltene/geleistete Anzahlungen) gebucht werden sollen (Steuerberater). ~~Vorkasse an Lieferanten~~: die Zahlung eines Eingangsbelegs darf vor seinem Belegdatum liegen und wird an ihrem Tag gebucht (Nutzer, 19.12.2026); ob sie bis zur Rechnung als geleistete Anzahlung zu führen wäre: Steuerberater prüft.
32. Bankabgleich: ein nur verknüpfter Geldtransit hängt an der Buchung der Gegenseite. Löst der Nutzer den buchenden Umsatz, löst ElagER die Verknüpfung mit (Review, 19.12.2026); wird die Buchung direkt im Journal storniert, bleibt sie (Warnung nennt den Umsatz). Offen, ob ElagER auch dann selbst lösen soll.
33. ~~Bankabgleich: Vorlagen-Teil einer Sammelzahlung im festgeschriebenen Monat~~: wandert wie die Zahlungsteile zum 1. des ersten offenen Monats, Text „Umsatz vom …“, alles in einer Transaktion (Inhaber, 19.12.2026).
34. WE/RE-Verrechnungskonto SKR03 1792 / SKR04 3630 („Sonstige Verrechnungskonten“; SKR03 1792 nicht in der lokalen Quelle): Steuerberater prüft (Nutzer, 19.12.2026: WE/RE-Verrechnung buchen).
35. EÜR-Behandlung der WE/RE-Buchungen (Ausgabe erst bei Zahlung der Rechnung, Einlagern zählt nicht): Steuerberater prüft.
36. ~~Bestellpositionen ohne Bestellschein~~: buchen WE/RE unter dem aktiven Lieferanten der Position; die Freigabe ordnet über die Auftragsnummer des Lieferanten oder die Auswahl zu (Nutzer, 19.12.2026: „Auch ohne BE buchen“).
37. ~~Ware nach der Rechnung~~: automatisch ausgeglichen, Antwort und Oberfläche nennen Beleg und Betrag (Nutzer, 19.12.2026: „Automatisch, im Hinweis zeigen“).
38. ~~Rücknahme einer Einlagerung~~: „Wareneingang zurücknehmen“ mit Gegenbuchung (Nutzer, 19.12.2026). Rücknahme nach der Rechnung lässt WE/RE im Soll, bis eine Gutschrift oder „WE/RE ausgleichen“ es ausgleicht: Steuerberater prüft.
39. Nachbuchen alter Wareneingänge: nur ausgewählte, „prüfen“ bei freigegebenen Belegen des Lieferanten ab dem Eingangstag. Ob Eingänge vor Einführung der Buchhaltung überhaupt nachgebucht werden sollen (Aufwand schon über die Rechnung gebucht): Nutzer und Steuerberater entscheiden je Fall.
40. ~~Anlagevermögen~~: Buchungsfall `anlage`, Anlagenverzeichnis, „AfA buchen“ je Jahr, nur „Digitales Wirtschaftsgut, Nutzungsdauer 1 Jahr“ (Nutzer, 20.12.2026; v47). Steuerberater prüft: die Methode (BMF 26.02.2021/22.02.2022, volle AfA im Anschaffungsjahr), welche Güter darunter fallen, die Konten SKR03 0490/4830 (lokale Quelle nennt sie anders) und SKR04 0690/6220, die EÜR-Zeile „AfA auf bewegliche Wirtschaftsgüter“, die Bewertung einer Sacheinlage als Anlage (privater Kaufpreis, bei Einlage binnen drei Jahren nach Anschaffung ggf. fortgeführte Kosten, § 6 Abs. 1 Nr. 5 EStG).
41. ~~Abgänge von Anlagen~~ (Verkauf, Verschrottung, Verlust/Defekt, Entnahme ins Privatvermögen): seit v51 (Nutzer, 21.12.2026; offene Punkte 46–51). Weiter offen: Lieferantengutschrift zu einer Anlage (Minderung der Anschaffungskosten), lineare AfA und Sammelposten: nicht umgesetzt (Nutzer, 20.12.2026: später). Bis dahin lehnt die Freigabe eine Gutschrift mit Buchungsfall `anlage` ab, ebenso eine Gutschrift (gleich welcher Fall), deren ursprünglicher Beleg als Anlage gebucht ist („Gutschrift zu Anlagevermögen noch nicht unterstützt, siehe PLAN.md“).
42. AfA in einem festgeschriebenen Jahr: der Lauf dieses Jahres wird abgelehnt; die AfA bucht der Lauf des ersten offenen Jahres danach (Hinweis „nachgeholt“). Ob eine so nachgeholte AfA steuerlich in diesem Jahr anzusetzen ist: Steuerberater prüft. Die AfA folgt dem Jahr der Anlagebuchung (Journaldatum), nicht dem Belegdatum – bei Rechnung im Dezember und Zahlung bzw. verschobener Freigabe im Januar also dem Folgejahr; ob das zum Zeitpunkt der Anschaffung (Lieferung) passt: Steuerberater prüft.
43. Vorkasse (v49): Konten SKR03 1510 / SKR04 1180 „Geleistete Anzahlungen auf Vorräte“ (ohne Vorsteuer, Kleinunternehmer), Ausgabe in der EÜR im Monat der Zahlung auch ohne verrechneten Beleg (Stand am Ende des Auswertungszeitraums), Vorkasse für ein Anlagegut nur mit Kennzeichen `Anlage` keine Ausgabe (ohne Kennzeichen im Vorjahr gezahlt und im Folgejahr als Anlage verrechnet: Ausgabe im Zahlungsjahr und AfA – Hinweis), Zählen im Ergebnis je Projekt zum Verrechnungstag: Steuerberater prüft.
44. Erhaltene Anzahlungen von Kunden (Vorauszahlung auf eine eigene Rechnung): weiter nicht gebucht.
45. Vorkasse: Erstattet der Lieferant den nicht verbrauchten Rest einer Vorkasse, gibt es noch keine Buchung dafür (nur Storno der ganzen Vorkasse); die Bank-Vorschläge vergleichen die Bestellsumme brutto mit dem Regelsatz je Position, weil weder Bestellposition noch Lieferantenangebot einen Steuersatz speichern (eine 7-%-Position, z. B. Bücher, trifft nicht genau): Steuerberater prüft.
46. Anlagenabgänge (v51): alle SKR03-Konten (8829 Erlöse aus Anlagenverkäufen, 2310 Anlagenabgänge/Restbuchwert, 4840 außerplanmäßige Abschreibung, 8905 Entnahme von Gegenständen, 2742 Versicherungsentschädigungen) sind nach der DATEV-Systematik gewählt und lokal nicht belegt (scka nennt 8700/8800 anders, GnuCash SKR03 hat sie nicht); SKR04 4849/6895/6230/4605/4970 aus der GnuCash-Vorlage, für die AfaA käme auch 6233 in Frage. Buchgewinn und Buchverlust trennt ElagER nicht (DATEV-Konten für Erlöse bei Buchgewinn/-verlust): Steuerberater prüft.
47. Anlagenabgänge: EÜR-Zeilen „Veräußerung oder Entnahme von Anlagevermögen“ (Erlös, Teilwert), „Restbuchwert der ausgeschiedenen Anlagegüter“ (Restbuchwert), die AfaA auf der Zeile der AfA, die Versicherungsentschädigung unter „Sonstige Betriebseinnahmen“ (nur Bezeichnung, Zuordnung änderbar): Steuerberater prüft.
48. Anlagenabgänge: volle AfA im Abgangsjahr bei `digital_1j` – **auch bei einem Abgang im Anschaffungsjahr bucht ElagER die AfA des ganzen Jahres** (nicht zeitanteilig, der Restbuchwert ist dann 0 €; bei Verkauf zählt der ganze Erlös als Einnahme), Bewertung der Entnahme mit dem eingegebenen Teilwert (§ 6 Abs. 1 Nr. 4 EStG) ohne Umsatzsteuer als Kleinunternehmer: Steuerberater prüft.
49. Anlagenabgänge bei Regelbesteuerung: Verkauf und Entnahme mit Betrag werden abgelehnt (Umsatzsteuer, § 3 Abs. 1b UStG bei der Entnahme, bucht ElagER nicht). Ein direkter Verkauf bucht nur gegen Geld (Bank/Kasse/PayPal); auf Ziel verkauft wird über die Rechnung.
50. `elager_rechnungpos.Anlage_ID` steht nicht in der Sperrliste der Rechnungspositionen; verbindlich ist die Zeile in `elager_anlage_abgang` (gesperrt). Offen, ob die Spalte bei einer Erweiterung der Sperr-Trigger mit aufgenommen wird.
51. Kleinunternehmergrenze (§ 19 UStG): Verkäufe von Anlagegütern per Rechnung zählen nicht zum Umsatz der Grenzprüfung (§ 19 Abs. 2 UStG, Gesamtumsatz ohne Umsätze von Wirtschaftsgütern des Anlagevermögens); direkte Verkäufe und Entnahmen sind ohnehin keine Rechnungen und zählen nicht. Steuerberater prüft, ob die Grenze so richtig berechnet ist.
