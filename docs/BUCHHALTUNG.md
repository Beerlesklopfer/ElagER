# Konzept: Buchungsjournal (doppelte Buchführung) in ElageR

Stand: 15.12.2026. Status: **Entwurf.** Kennzeichnung wie in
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
| Gewinnermittlung per **EÜR**; für Bilanzierung ist ElageR nicht gedacht | (Nutzer, 15.12.2026) |

Nicht im Umfang: **Bilanzierung** und Jahresabschluss (Nutzer, 15.12.2026);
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
  **Vorschlag, offen:** Festschreibung von Hand, Warnung bei offenen Monaten
  älter als 2 Monate.
- **Nachvollziehbar:** `elager_audit` protokolliert wie bei allen Tabellen.
- **Aufbewahrung:** Buchungen und Belege bleiben bei `db uninstall --purge`
  erhalten; Löschen nur nach Ablauf der gesetzlichen Fristen und nur per
  ausdrücklichem Verwaltungsbefehl (spätere Phase).

## Datenmodell

### `elager_buchung` (Journal, eine Zeile = ein Buchungssatz)

Format wie DATEV (Konto/Gegenkonto), damit der Export eins zu eins geht.

| Spalte | Inhalt |
| --- | --- |
| `ID`, `IDGUID`, `IDGUIDT`, `AendDatum` | wie alle ElageR-Tabellen |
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

Trigger `elager_buchung_lock`: BEFORE UPDATE/DELETE immer verweigern;
BEFORE INSERT verweigern, wenn die Periode festgeschrieben ist oder
`Betrag ≤ 0`; dieselben REPLACE-Schutzregeln wie in R0.

### `elager_periode`

`Periode` (`JJJJ-MM`), `Festgeschrieben_Am`, `Festgeschrieben_Von`. Nur
Einfügen, nie Zurücknehmen.

### Personenkonten (Debitoren)

**Vorschlag, offen:** Gebucht wird auf das Sammelkonto „Forderungen“ mit
`Adr_ID` als Personenkonto. Für den DATEV-Export bekommt jede Kundenadresse
eine Debitorennummer (10000–69999), vergeben beim ersten Buchen und an der
Adresse gespeichert. Alternative: Debitorennummer = EleLa-Kundennummer, falls
gepflegt.

## Automatische Buchungen

Die Konten kommen aus der Kontenzuordnung des Betriebs (SKR03/SKR04, Tabelle
mit Spalte Kontenrahmen). Ohne vollständige Zuordnung verweigert ElageR das
Ausstellen mit Hinweis, statt falsch zu buchen.

| Vorgang | Soll | Haben | Betrag |
| --- | --- | --- | --- |
| Rechnung ausstellen, **Kleinunternehmer** | Forderungen (Debitor) | Erlöse Kleinunternehmer § 19 | Rechnungsbetrag |
| Rechnung ausstellen, **Regelbesteuerung** | Forderungen (Debitor) | Erlöse 19 % bzw. 7 % (netto, je Steuersatz) | netto je Satz |
| | Forderungen (Debitor) | Umsatzsteuer 19 % bzw. 7 % | USt je Satz |
| Zahlungseingang | Bank (eigenes Konto) | Forderungen (Debitor) | gezahlter Betrag |
| Teilzahlung | wie Zahlung | | Teilbetrag; Rechnung bleibt offen |
| Überzahlung | wie Zahlung | | Saldo der Rechnung wird negativ (Guthaben des Kunden) |
| Storno der Rechnung | Gegenbuchung aller Buchungen der Rechnung (Soll/Haben getauscht) | | |
| Storno einer Zahlung | Forderungen (Debitor) | Bank | Betrag |
| Gutschrift/Rechnungskorrektur | wie Storno, mit eigener Belegnummer | | |

Die Status der Rechnung (`ausgestellt`, `bezahlt`) folgen aus dem Saldo:
Saldo 0 ⇒ `bezahlt`. „Bezahlt“ in der Oberfläche heißt künftig „Zahlung
erfassen“ (Betrag, Datum, eigenes Konto, optional Konto des Kunden).

## Auswertungen

- **Offene Posten** je Kunde und Rechnung (Saldo ≠ 0), mit Fälligkeit und
  Tagen überfällig.
- **Kontoblatt** eines Kontos bzw. Personenkontos mit laufendem Saldo.
- **Summen- und Saldenliste** je Periode.
- **Einnahmen-Überschuss-Rechnung (EÜR)** (Nutzer, 15.12.2026): Betriebseinnahmen
  und -ausgaben nach Zahlungsdatum aus den Buchungen auf Bank/Kasse, je Monat und
  Jahr, gegliedert nach den Erlös- bzw. Aufwandskonten. Forderungen zählen erst,
  wenn sie bezahlt sind. **Vorschlag, offen:** Zuordnung der Konten zu den Zeilen
  der Anlage EÜR als weitere Spalte in der Kontenzuordnung; das Formular selbst
  füllt der Steuerberater bzw. ELSTER aus.

## Bankabgleich (spätere Phase)

Import von Kontoauszügen (CAMT.053). Zuordnung: IBAN des Zahlers →
Kundenadresse (Tabelle Bankkonten) → offene Rechnungen; Verwendungszweck mit
Rechnungsnummer hat Vorrang. Vorschläge werden bestätigt, nicht automatisch
gebucht.

## DATEV-Export (Phase R4)

Buchungsstapel im DATEV-Format (EXTF) direkt aus dem Journal: Umsatz,
Soll/Haben-Kennzeichen, Konto, Gegenkonto, Belegdatum, Belegfeld 1
(Belegnr), Buchungstext; dazu Debitoren-Stammdaten. Festgeschriebene
Perioden werden als festgeschrieben exportiert.

## Oberfläche und MCP

- Reiter „Buchhaltung“: Journal (filterbar), offene Posten, Kontoblatt,
  Perioden festschreiben.
- Manuelle Buchung (Eigenbeleg) mit Pflichttext, nur mit Recht `buchhaltung`.
- MCP: `list_bookings`, `open_items`, `account_balance` lesend;
  `book_payment` und `post_manual_booking` nur mit ausdrücklicher Bestätigung
  (`confirm: true`); kein MCP-Werkzeug zum Festschreiben. Bankdaten von
  Kunden per MCP nur gekürzt.

## Phasen

| Phase | Inhalt | Exitkriterium |
| --- | --- | --- |
| J1 | `elager_buchung`, Sperr-Trigger, Nummernkreis `BU`, automatische Buchungen bei Ausstellen/Zahlung/Storno, Nachbuchen bereits ausgestellter Rechnungen, offene Posten | Tests auf allen drei DBs: Journal unveränderbar (auch per REPLACE), Saldo je Rechnung korrekt bei Voll-/Teil-/Überzahlung und Storno, Nachbuchen idempotent |
| J2 | Manuelle Buchungen, Kontoblatt, Summen- und Saldenliste, EÜR-Auswertung nach Zahlungsdatum, Perioden festschreiben | Buchung in festgeschriebener Periode wird abgewiesen |
| J3 | Bankabgleich CAMT.053 | Testauszug ordnet Zahlungen per IBAN und Rechnungsnummer richtig zu |
| J4 | DATEV-Export (= R4), Debitoren-Stammdaten | Import in einem Prüfwerkzeug ohne Fehler |

## Offene Punkte

1. Debitorennummern: eigener Nummernkreis oder EleLa-Kundennummer?
2. Festschreibung: von Hand je Monat oder automatisch nach Frist?
3. ~~EÜR oder Bilanzierung~~: EÜR; Bilanzierung nicht im Umfang (Nutzer, 15.12.2026).
4. Skonto und Bankgebühren als eigene Buchungsfälle in der Kontenzuordnung?
5. Kasse (Barzahlung) als zweites Zahlungskonto?
