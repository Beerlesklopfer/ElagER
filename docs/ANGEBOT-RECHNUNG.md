# Planung: Angebot und Rechnung in ElagER

Stand: 15.12.2026. Status: **Entwurf.** Kennzeichnung wie in den
Onesimus-Plänen: **(Nutzer, TT.MM.JJJJ)** = Entscheidung des Nutzers,
**Vorschlag, offen** = noch nicht freigegeben.

## Ziel und Rahmen

ElagER bekommt die Funktionen, die Einzelunternehmer und kleine Firmen für den Verkauf
brauchen: **Angebot → Lieferschein → Rechnung** (plus Gutschrift/Storno), als PDF mit
eingebetteter E-Rechnung, aus denselben Adressen, Projekten und Varianten,
die ElagER schon verwaltet. Kein ERP: keine Finanzbuchhaltung, kein
Mahnwesen mit Zinsen, kein Mehrmandantenbetrieb.

| Entscheidung | Stand |
| --- | --- |
| ERPNext/Odoo statt Eigenbau | verworfen, zu groß für den Ein-Mann-Betrieb (Nutzer, 15.12.2026) |
| Umfang: nur Angebot und Rechnung | (Nutzer, 15.12.2026) |
| Umsetzung als Erweiterung von ElagER | (Nutzer, 15.12.2026) |
| Zielgruppe | Einzelunternehmer **und kleine Unternehmen**; ElagER ist ein Produkt, nicht nur für den eigenen Betrieb (Nutzer, 15.12.2026) |
| Besteuerung | Kleinunternehmer nach §19 UStG **und** Regelbesteuerung, umschaltbar je Firma (Nutzer, 15.12.2026) |
| Kunden | B2B und B2C (Nutzer, 15.12.2026) |
| Berechnet werden | gefertigte Geräte, Bauteile aus dem Lager und Arbeitszeit (Nutzer, 15.12.2026) |
| Lagerbuchung | gehört zum **Lieferschein**, der der Rechnung vorgelagert ist; die Rechnung bucht kein Lager (Nutzer, 15.12.2026) |

### Kleinunternehmer (Kennzeichen in `elager_firma` gesetzt)

- **Nie Umsatzsteuer ausweisen.** Eine Rechnung mit USt-Ausweis machte die
  Steuer nach §14c UStG geschuldet. ElagER lässt deshalb bei gesetztem
  Kleinunternehmer-Kennzeichen keinen Steuersatz > 0 zu; jede Position hat
  USt-Kategorie `E` (steuerbefreit) mit dem Befreiungsgrund
  „Kleinunternehmer gemäß § 19 UStG“, auf dem PDF als Pflichthinweis.
- **Umsatzgrenzen** (seit 01.01.2025): Vorjahr höchstens 25.000 €, laufendes
  Jahr höchstens 100.000 €. Wird 100.000 € im laufenden Jahr überschritten,
  gilt die Regelbesteuerung **ab dem Umsatz, der die Grenze überschreitet**.
  ElagER summiert die ausgestellten Rechnungen je Kalenderjahr, warnt ab
  80 % beider Grenzen und **verweigert das Ausstellen**, wenn eine Rechnung
  die 100.000-€-Grenze überschreiten würde, bis das Kennzeichen umgestellt
  ist. Der Wechsel zur Regelbesteuerung ist eine neue Version von
  `elager_firma` (gültig ab), alte Rechnungen bleiben unverändert.
- **E-Rechnung ausstellen** ist für Kleinunternehmer keine Pflicht, B2B-Kunden
  verlangen sie aber zunehmend; ZUGFeRD bleibt Vorgabe, weil es zugleich ein
  normales PDF für Privatkunden ist. **Empfangen** muss auch der
  Kleinunternehmer seit 2025 können (Phase „später“).
- B2C: keine Pflicht zur E-Rechnung; Kundenadresse ohne USt-IdNr. zulässig.

### Regelbesteuerung (Kennzeichen nicht gesetzt)

USt-Kategorien nach EN 16931 (UNCL 5305), die ein kleines Unternehmen im
Elektronikumfeld braucht; je Position gewählt, Vorgabe aus der Variante bzw.
`elager_firma`:

| Kategorie | Fall | Pflichtangaben/Prüfung |
| --- | --- | --- |
| `S` | Inland 19 % / 7 % | Steuersatz aus Tabelle `elager_ust_satz` (gültig ab/bis, damit Satzänderungen wie 2020 abbildbar sind) |
| `AE` | Reverse Charge §13b UStG (z. B. Bauleistung, Leistung an EU-Unternehmer) | Hinweis „Steuerschuldnerschaft des Leistungsempfängers“; Käufer-USt-IdNr. Pflicht |
| `K` | innergemeinschaftliche Lieferung §4 Nr. 1b UStG | USt-IdNr. von Verkäufer und Käufer Pflicht; Lieferland ≠ DE |
| `G` | Ausfuhr ins Drittland §4 Nr. 1a UStG | Lieferland außerhalb EU |
| `Z` | Nullsatz §12 Abs. 3 UStG (Photovoltaik) | nur Inland |

Weitere Fälle (OSS-Fernverkauf B2C ins EU-Ausland mit Satz des
Bestimmungslands, Differenzbesteuerung) erst nach Bedarf; ElagER verweigert
dann das Ausstellen mit Hinweis statt falsch zu rechnen.

Rundung: Steuer je Kategorie und Satz auf die Summe der Positionen, nicht je
Position (EN 16931 BR-CO-14/BR-S-09).

Nicht im Umfang: Buchhaltung, Bankabgleich, Lohn.

## Rechtliche Anforderungen (Deutschland)

Diese Punkte bestimmen das Datenmodell und sind daher von Anfang an Pflicht.

| Anforderung | Folge für ElagER |
| --- | --- |
| **§14 Abs. 4 UStG** Pflichtangaben: Name/Anschrift beider Parteien, Steuernummer oder USt-IdNr., Ausstellungsdatum, fortlaufende eindeutige Rechnungsnummer, Menge und Art der Leistung, Leistungszeitpunkt/-zeitraum, Entgelt nach Steuersätzen, Steuersatz und Steuerbetrag bzw. Hinweis auf Steuerbefreiung | Rechnungskopf und -positionen tragen alle Felder als **Schnappschuss** (Adresse, eigene Firmendaten), nicht als Verweis; spätere Adressänderungen ändern keine Rechnung |
| **Kleinunternehmer §19 UStG** (falls zutreffend) | kein USt-Ausweis, Pflichthinweis auf §19; E-Rechnung **empfangen** Pflicht, **ausstellen** nicht |
| **E-Rechnung** (Wachstumschancengesetz): Empfang seit 01.01.2025; Ausstellung im Inland-B2B ab 01.01.2027 bei Vorjahresumsatz > 800.000 €, sonst ab 01.01.2028 | Rechnung als **ZUGFeRD/Factur-X, Profil EN 16931** (PDF/A-3 mit eingebettetem CII-XML). Bei B2C bleibt PDF zulässig; dasselbe Dokument schadet dort nicht |
| **GoBD**: Unveränderbarkeit, Nachvollziehbarkeit, Vollständigkeit, Verfahrensdokumentation | ausgestellte Rechnungen sind schreibgeschützt (DB-Trigger + Anwendung); Korrektur nur über Storno/Gutschrift; Nummern ohne Lücken; Audit über `elager_audit`; erzeugte Datei mit SHA-256 festgehalten |
| **Aufbewahrung** §147 AO: Rechnungen/Buchungsbelege 8 Jahre (seit BEG IV, 2025) | PDF/XML im Ordner `invoices/` des Servers, durch das Onesimus-FileSet `ElagER-fs` (`/var/lib/elager`) bereits gesichert; Löschen in ElagER nicht möglich |

## Datenmodell

### Angebot: EleLa-Tabellen `kosten`/`kostenpos`

EleLa hat Kostenvoranschläge bereits (`kosten`: `Adr_ID`, `AdrK_ID`,
`Projekt_ID`, `Status`, `Auftrag`, `DAngebot`, `DGueltig`, `DLief`, `GPreis`,
`Rabatt`; `kostenpos`: `Menge`, `VPreis`, `VPSum`, `Art`, `BauteilVariante_ID`,
`ProjektPos_ID`; Nummernformat `param` ParNr 15). **Vorschlag, offen:** Angebote
liegen dort, damit EleLa sie weiter anzeigt. Zusätzliche Angaben, die EleLa
nicht kennt (Steuersatz je Position, Einheit, Texte vor/nach den Positionen),
stehen in `elager_angebot_ext (kosten_guid, …)` und
`elager_angebotpos_ext (kostenpos_guid, ust_satz, einheit, …)`.

Offen: Bedeutung von `kosten.Status` (gegen EleLa prüfen, wie Backlog #4).

### Lieferschein und Rechnung: neue Tabellen (ElagER-Erweiterung, DDL v23)

EleLa hat keine Rechnungen. Beträge als `DECIMAL(15,2)` bzw. Mengen
`DECIMAL(15,4)` (in Rust `rust_decimal`), nie `DOUBLE`.

| Objekt | Zweck |
| --- | --- |
| `elager_firma` | Stammdaten der eigenen Firma (eine Firma je Datenbank, kein Mehrmandantenbetrieb), die auf die Rechnung kommen: Name, Anschrift, Steuernummer, USt-IdNr., Bank (IBAN/BIC), Kleinunternehmer ja/nein, Zahlungsziel-Vorgabe, Logo-Pfad; versioniert (gültig ab), damit alte Rechnungen ihre damaligen Daten behalten |
| `elager_nummernkreis (art, jahr, praefix, letzte_nr)` | Rechnungs- und Gutschriftnummern, vergeben in derselben Transaktion wie das Ausstellen, unter Zeilensperre: keine Lücke, keine Doppelung |
| `elager_rechnung` | Kopf: `IDGUID`, `Nummer` (eindeutig, erst beim Ausstellen), `Art` (Rechnung, Gutschrift, Storno), `Status` (Entwurf, ausgestellt, bezahlt, storniert), `Datum`, `Leistung_Von/Bis`, `Faellig`, Kunde als Schnappschuss (Name, Anschrift, USt-IdNr.) plus `Adr_ID` als Verweis, `Kosten_ID` (Herkunftsangebot), `Bezug_ID` (Storno → Original); die berechneten Lieferscheine über die Positionen, Summen netto/USt/brutto je Steuersatz, `Datei`, `Sha256`, `Ausgestellt_Von/Am` |
| `elager_rechnungpos` | Positionen (mit `LieferscheinPos_ID`, wenn aus einem Lieferschein übernommen): `Nr`, `Bezeichnung`, `Beschreibung`, `Menge`, `Einheit` (UN/ECE-Rec-20-Code, z. B. `C62` Stück, `HUR` Stunde), `Einzelpreis`, `Rabatt`, `USt_Satz`, `USt_Kategorie` (S, E, AE …), `Netto`; Verweise `BauteilVariante_ID`, `ProjektPos_ID` nur informativ |
| `elager_lieferschein` | Kopf: `IDGUID`, `Nummer` (eigener Nummernkreis, beim Ausliefern), `Status` (Entwurf, ausgeliefert, berechnet, storniert), `Datum` (= Liefer-/Leistungsdatum), Kunde und Lieferanschrift als Schnappschuss, `Adr_ID`, `Kosten_ID`, `Rechnung_ID` (sobald berechnet), `Datei`, `Sha256` |
| `elager_lieferscheinpos` | Positionen: `Nr`, Art (Gerät, Bauteil, Arbeitszeit, Freitext), `Bezeichnung`, `Menge`, `Einheit`, `BauteilVariante_ID`, `BauteilKiste_ID` (Lagerplatz), `ProjektEinzel_ID` (Seriennummer), `Bewegung_GUID` (die erzeugte `bauteilbewegung`), Preisvorschlag für die Rechnung |
| Trigger `elager_rechnung_lock` | BEFORE UPDATE/DELETE auf Rechnung und Positionen: verweigert jede Änderung, sobald `Status` ≠ Entwurf; ebenso für ausgelieferte Lieferscheine (außer Statuswechsel → berechnet/storniert). Erlaubt bleiben nur die Statuswechsel ausgestellt → bezahlt und → storniert sowie das Zahlungsdatum |

`elager_audit` protokolliert alle Tabellen wie bisher. Die Tabellen bleiben bei
`db uninstall --purge` erhalten (Benutzerdaten).

## Ablauf

1. **Angebot** anlegen: Kunde (`adr` mit `Kunde` = 1), Positionen frei oder aus
   Projekt (Gerät zum `projekt.VPreis`, Stückliste, Arbeitszeit `Art` = 1)
   oder aus Variante (`VPreis`). PDF zum Versand.
2. **Lieferschein** aus dem Angebot (ganz oder teilweise) oder frei anlegen,
   Lagerplätze und Seriennummern wählen. **Ausliefern** bucht in einer
   Transaktion: Nummer vergeben, Lagerabgänge in `bauteilbewegung`,
   Einzelgeräte dem Kunden zuordnen, PDF erzeugen (ohne Preise; mit Preisen
   als Option), sperren. Reicht der Bestand nicht, wird nicht ausgeliefert;
   die Meldung nennt Variante, Platz und Fehlmenge.
3. **Rechnung** aus einem oder mehreren ausgelieferten, noch nicht
   berechneten Lieferscheinen desselben Kunden (Sammelrechnung), ergänzt um
   Positionen ohne Lagerbezug (Arbeitszeit, Versand, Pauschale). Rechnungen
   ganz ohne Lieferschein (reine Dienstleistung) bleiben möglich.
   Leistungsdatum = Lieferdatum bzw. Zeitraum der Lieferscheine.
4. **Ausstellen**: prüft die Pflichtangaben, vergibt die Nummer, erzeugt
   PDF/A-3 + CII-XML, validiert das XML, speichert Datei und SHA-256, sperrt;
   die Lieferscheine werden `berechnet`. Keine Lagerbuchung.
5. **Bezahlt** setzen (Datum, Betrag); Liste offener Posten.
6. **Storno einer Rechnung**: Stornorechnung mit eigener Nummer und negativen
   Beträgen, Verweis auf das Original; das Original wird `storniert`, seine
   Lieferscheine wieder `ausgeliefert` (neu berechenbar). Lager unberührt.
   Nummer (R1): aus dem Nummernkreis der Gutschriften (`GS…`), damit der
   Rechnungskreis `RE…` lückenlos nur Rechnungen zählt; `Art` = `Storno`,
   `Bezug_ID` → Original, gleiche Steuerbehandlung und gleicher
   Leistungszeitraum wie das Original. Der Beleg heißt „Stornorechnung“, nie
   „Gutschrift“ (das Wort bedeutet nach § 14 Abs. 2 UStG eine
   Abrechnungsgutschrift des Leistungsempfängers). In der E-Rechnung ist er
   Typ 381 (Gutschrift/Credit Note) mit positiven Beträgen und dem Verweis
   auf die Originalrechnung (BG-3).
7. **Storno eines Lieferscheins** (nur solange nicht berechnet): Gegenbuchung
   auf dieselben Plätze, Status `storniert`. **Rückware** nach der Rechnung:
   Rücklieferschein (Zugang) plus Gutschrift.

### Positionsarten

| Art | Quelle | Preis | auf dem Lieferschein |
| --- | --- | --- | --- |
| Gerät | `projekt` (gefertigtes Gerät, `projekt.BauteilVariante_ID`), optional Einzelgerät `projekteinzel` mit Seriennummer | `projekt.VPreis` | ja: Abgang der Geräte-Variante; mit Seriennummer `projekteinzel.Adr_ID` = Kunde |
| Bauteil | `bauteilvariante` | `bauteilvariante.VPreis`, sonst Einkaufspreis + Aufschlag aus `elager_firma` | ja: Abgang vom gewählten Platz (`bauteilkiste`), wie `book_stock` mit Verweis auf den Lieferschein |
| Arbeitszeit | frei oder `Art` = 1 aus Projekt/Variante; Einheit `HUR` (Stunde) | Stundensatz aus `elager_firma` | optional als Leistungsnachweis, ohne Buchung |
| Freitext | frei (Versand, Pauschale) | frei | optional, ohne Buchung |

Den Lagerplatz wählt der Nutzer im Lieferschein-Entwurf; gibt es genau einen
Platz mit Bestand, wird er vorgeschlagen (wie beim Einlagern).

## Dokumente

| Thema | Vorschlag, offen |
| --- | --- |
| PDF-Erzeugung | **Typst** als eingebettete Bibliothek: Vorlage als `.typ`-Datei, vom Nutzer anpassbar (Logo, Fußzeile), PDF/A-3b und Dateianhang (das CII-XML mit `AFRelationship=Alternative`) direkt aus Typst. Alternative: `krilla` (dieselbe PDF-Engine, ohne Vorlagensprache, Layout im Code) |
| CII-XML | eigene Erzeugung (Profil EN 16931, `urn:cen.eu:en16931:2017`), Struktur aus Rust-Typen, keine Vorlage mit Textersetzung |
| Validierung | in den Tests gegen den **KoSIT-Validator** mit dem XRechnung-/EN-16931-Szenario und gegen **Mustang** (`--action validate`) für PDF/A-3 + ZUGFeRD; zur Laufzeit Schema- und Rechenprüfung in Rust (Summen, Rundung je Steuersatz) |
| Ablage | `invoices/<Jahr>/<Nummer>.pdf` im Datenverzeichnis des Servers, schreibgeschützt; Lieferscheine `delivery/<Jahr>/<Nummer>.pdf` ebenso; Angebote `offers/<Jahr>/<Nummer>.pdf` (dürfen neu erzeugt werden) |

## Oberfläche, API, MCP

- GUI: Reiter „Verkauf“ mit Angeboten, Lieferscheinen, Rechnungen, offenen Posten; Kunde
  zeigt seine Belege.
- REST unter `/api/sales/...`, CLI `elager-cli sales ...`.
- MCP: `list_offers`, `create_offer`, `create_delivery_note`, `invoice_delivery_notes`, `list_invoices`,
  `open_items`; **`deliver`, `issue_invoice` und `cancel_*` nur mit ausdrücklicher
  Bestätigung** und nie mit `--ai-readonly`. Die KI darf Entwürfe anlegen,
  nicht ausstellen, ohne dass der Nutzer zugestimmt hat.
- Export (Phase 3): Rechnungsausgangsbuch als CSV, DATEV-Buchungsstapel
  (EXTF) für den Steuerberater.

## Rechnung per E-Mail (`feat/rechnung-versand`, DDL v25)

- **SMTP direkt vom Server** (`src/mail.rs`, lettre mit rustls/ring, ohne Pool, unabhängig von Rechnungen; Bestellungen folgen): Einstellungen nur in `[Mail]` der `elager.ini` (`Server`, `Port`, `Sicherheit` = starttls|tls|none, `Benutzer`, `Passwort` oder `PasswortDatei`, `Absender`, `Antwort_An`), bei jedem Versand gelesen. Ohne `Server`: lokales Relay `localhost`, Port 25 (oder `Port`), ohne TLS und ohne Anmeldung (`Benutzer`/`Passwort` ohne `Server` abgelehnt); Absender aus `[Mail] Absender`, sonst die E-Mail der heute gültigen Firmendaten; fehlen beide, ist Versand nicht eingerichtet. `mail.relay` in Status und `/api/info`. Das Passwort liegt nie in der Datenbank und geht in keine Antwort; `/api/info` meldet nur `mail.configured` und den Absender. `POST /api/settings/mail/test` (Recht `einstellungen`) meldet sich an, ohne zu senden.
- **Anhang** ist immer das gespeicherte PDF/A-3 (`invoice::pdf`, SHA-256 gegen den Wert beim Ausstellen), Name `<Nummer>.pdf`; Entwürfe nie, stornierte Rechnungen nicht mehr.
- **Empfänger:** `elager_adr_email` (eine Tabelle, `Zweck` als Code: rechnung, mahnung, bestellung, angebot, lieferschein, allgemein; mehrere je Zweck; Liste der Zwecke in `domain::address_emails::PURPOSES`, ohne CHECK). Rechnung: rechnung → allgemein → `adr.EMail`; Erinnerung: mahnung → rechnung → allgemein → `adr.EMail`. `adr` bleibt unverändert, Zeilen verschwinden mit der Adresse (Trigger). Ab DDL v26 je Zeile Ansprechpartner `Anrede` (frau|herr|neutral|NULL), `Vorname`, `Nachname`, `Du` (0/1) für den Platzhalter `{{anrede}}` (`invoice_mail::salutation`, aus der ersten aufgelösten Zeile; Quelle `adr.EMail` oder ohne Name: „Sehr geehrte Damen und Herren,“). Nur im Text, nie im Betreff.
- **BCC an mich** (`elager_firma.Email`), nur im Umschlag, nie im Kopf.
- **Vorlagen** je Version in `elager_firma.Mail_Betreff_Rechnung`, `Mail_Text_Rechnung`, `Mail_Betreff_Erinnerung`, `Mail_Text_Erinnerung` mit Platzhaltern (`{{nummer}}`, `{{art}}`, `{{datum}}`, `{{faellig}}`, `{{betrag}}`, `{{kunde}}`, `{{kundennummer}}`, `{{projekt}}`, `{{firma}}`, `{{bezug}}`; eine Ersetzung in einem Durchgang, `{{ name }}` mit Leerzeichen erlaubt, die ältere Form `{name}` gilt weiter, Werte werden nicht erneut ersetzt); leer: Standardtexte in `domain::invoice_mail`. Nicht GoBD-relevant (nicht auf der Rechnung): an einer gesperrten Version bleiben nur diese vier Spalten änderbar.
- **Zahlungserinnerung** (`Art` = Erinnerung): nur ausgestellt, unbezahlt, Fälligkeit verstrichen, Art Rechnung; ohne Gebühren und Stufen.
- **Versandprotokoll** `elager_rechnung_versand` (Rechnung_ID, Art, Zeit, An, Bcc, Absender, Betreff, Message_ID, Benutzer, Ok, Fehler), nur anhängen (Trigger gegen UPDATE/DELETE); jeder Versuch ab PDF-Prüfung wird geschrieben, auch Fehler. `elager_rechnung` wird nicht angefasst. Erneutes Senden derselben Art nur mit `erneut: true` (GUI: eigener Pflicht-Haken). Scheitert nach erfolgreichem SMTP-Versand nur die Protokollzeile: Erfolg mit `warnung`, Eintrag im Server-Log, Merker im Speicher (gilt bis zum Neustart als versendet). Im offenen Netzbetrieb (ohne Token, ohne Benutzer) ist Versand per REST und MCP gesperrt.
- **Absender und Sachbearbeiter (v45, `domain::clerk`, `domain::mail_footer`, `db::ddl_sender`):** Die handelnde Person ist `Actor::person`: eine Sitzung ihr Benutzer, jeder andere Zugriff (MCP, Token, dieser Rechner) nur `[Mail] KiBenutzer` (`api::person_of`, nie `X-ElageR-User`). Gesendet wird über deren aktives persönliches Postfach (`elager_mailkonto.Benutzer_ID`, eindeutig; `api::mail_choice`), wenn es senden kann, mit BCC an das Konto des Zwecks (`Config::bcc_archive`: nie durch die Gesendet-Kopie ersetzt); sonst `mail_accounts::pick` nach Zweck (nie ein persönliches Postfach), sonst `[Mail]`. Persönliche Postfächer haben keine Zwecke, sind nie Standard und nie Abrufkonto; ändern/löschen/testen nur mit Recht `benutzer`, der Besitzer selbst nur Anzeigename, Ordner und Passwort. Der Sachbearbeiter (Profil in `elager_benutzer`: `Anzeigename`, `Email`, `Telefon`, `Funktion`) wird mit dem endgültigen PDF in `elager_beleg_bearbeiter` festgehalten (Ausstellen/Abschließen: `clerk::ensure_tx`; Bestellung nach erfolgreichem Versand oder behaltenem Entwurf: `clerk::keep`; nur anhängen, Trigger) und steht im PDF (`data.ansprechpartner`), in der CII als `SellerTradeParty/DefinedTradeContact` (BT-41/42/43), als `Reply-To` (wenn ≠ Absender) und in den Platzhaltern `{{sachbearbeiter*}}`. Die Fußzeile der Organisation (`elager_mail_vorlage`, Name `fusszeile`; leer = `mail_footer::DEFAULT`) ersetzt die Signatur je Konto und steht unter jeder Mail (`mail_footer::ensure`: nie doppelt, über einem Zitat). Die Versandprotokolle haben die Spalte `Konto`.
- **REST:** `GET /api/sales/invoices/{id}/mail?art=Rechnung|Erinnerung` (vorbefüllt), `POST /api/sales/invoices/{id}/send` (`confirm: true`), `GET/PUT /api/addresses/{id}/emails`. Recht wie das Ausstellen (`einstellungen`), E-Mail-Adressen schreiben `teile`. **MCP:** `invoice_send_log`, `send_invoice_email` (nur `confirm: true`, Beschreibung verlangt Rückfrage), `list_addresses`/`create_address`/`update_address` mit `emails`.

## Bestellung an Lieferanten per E-Mail (`feat/bestellung-mail`, DDL v27)

- **Beleg** `elager_bestellung` + `elager_bestellungpos` über offene `bestellen`-Zeilen (Status 0) **eines** Lieferanten (der Lieferant, bei dem die Zeile bestellt wird: `UseLief12` = 2 → Lieferant 2, sonst 1). EleLas `bestellen` bleibt im Schema unverändert. Nummer `BE<Jahr>-<NNNN>` aus `elager_nummernkreis` (Art `Bestellung`), schon beim Anlegen des Entwurfs vergeben; Entwürfe werden nie gelöscht, nur storniert – so bleibt jede Nummer belegt und nachvollziehbar. Eine Zeile steht in höchstens einem Entwurf.
- **PDF** mit der Typst-Pipeline der Rechnung (`assets/invoice/bestellung.typ`, eigene Vorlage `vorlage/bestellung.typ` im Rechnungsordner), DIN 5008 Form B, Fußzeile mit Firma und Bankkonten, schlichtes PDF (kein PDF/A-3, kein XML). Inhalt: Bestellnummer, Datum, unsere Kundennummer (`adr.KundNr` des Lieferanten, nur wenn die Adresse nicht als Kunde markiert ist), Lieferanschrift = Firmendaten, Positionen (Art.-Nr. aus `LiefN_BestellNr`, sonst Angebot, sonst Artikelnummer der Variante; Menge in VPE mit Stück je VPE; „Preis laut Angebot“ je VPE, Rabatt, Gesamt), Summe ohne Steuerangaben (Einkaufspreise netto, eigener Betrieb §19 UStG), Bemerkung. Vorschau des Entwurfs mit Wasserzeichen ENTWURF; beim ersten Versand wird das PDF unter `bestellungen/<Jahr>/<Nummer>.pdf` gespeichert (SHA-256 im Beleg).
- **Versand** wie die Rechnung (`src/mail.rs`, Stub-Transport in Tests): Empfänger `elager_adr_email` Zweck bestellung → allgemein → `adr.EMail`, `{{anrede}}` aus der ersten aufgelösten Zeile, BCC an die E-Mail des Betriebs, Vorlagen `elager_firma.Mail_Betreff_Bestellung`/`Mail_Text_Bestellung` (an gesperrten Versionen änderbar) mit `{{nummer}}`, `{{datum}}`, `{{lieferant}}`, `{{kundennummer}}`, `{{anrede}}`, `{{firma}}`, `{{positionen}}` (Text-Tabelle der Positionen), `{{summe}}`. Protokoll `elager_bestellung_versand` (nur anhängen, auch Fehler); offener Netzbetrieb gesperrt; Sperre gegen gleichzeitiges Senden; Merker gegen Doppelversand, wenn nach dem Versand die Protokollzeile scheitert.
- **Nach dem ersten erfolgreichen Versand**, in einer Transaktion: Beleg `versendet` (gesperrt, Schnappschuss der Positionen samt Kleingedrucktem), Zeilen unter Zeilensperre nur dann `bestellen.Status` = 1 (bestellt) mit `SDatum` = Versanddatum, wenn sie noch offen, nicht archiviert und beim selben Lieferanten sind (sonst ausgelassen, Warnung). `Auftrag` = Bestellnummer nur, wenn leer – eine vorhandene Nummer (Lieferanten-Auftragsnummer, vom Wareneingang genutzt) bleibt, der Entwurf zeigt sie als Hinweis. Während des Versands (Sperre im Speicher) kein Ändern/Stornieren. Wiederaufnahme: Entwurf mit erfolgreicher Protokollzeile (`abschluss_offen`) → `finish` setzt ihn mit dem gespeicherten PDF auf versendet, ohne erneuten Versand; Senden/Stornieren verweisen darauf. Ein PDF ohne erfolgreichen Versand (abgebrochener Versuch) wird beim nächsten Versand umbenannt (`.verworfen-<Zeit>`). Einzelpreise mit 2–4 Nachkommastellen (`einvoice::de_price`), Summen mit 2. Erneutes Senden nur mit `erneut: true` (GUI: eigener Pflicht-Haken), immer mit dem gespeicherten PDF (Prüfsumme geprüft).
- **REST:** `GET/POST /api/purchase-orders`, `GET /api/purchase-orders/open[?lieferant_id=]`, `GET/PUT /api/purchase-orders/{id}`, `POST …/{id}/cancel` (`confirm: true`), `GET …/{id}/preview`, `GET …/{id}/pdf`, `GET …/{id}/mail`, `POST …/{id}/send` (`confirm: true`), `POST …/{id}/finish` (`confirm: true`). Recht wie das Bearbeiten von Bestellungen, auch für die GETs `pdf`, `preview`, `mail`. **MCP:** `list_purchase_orders`, `create_purchase_order`, `purchase_order_pdf`, `send_purchase_order_email` (nur `confirm: true`, Beschreibung verlangt Rückfrage).

## Phasen

| Phase | Inhalt | Exitkriterium |
| --- | --- | --- |
| R0 | Firmenstammdaten, USt-Sätze, Nummernkreise (Rechnung, Lieferschein), Tabellen für Lieferschein und Rechnung mit Sperr-Triggern (SQLite, PostgreSQL, MariaDB) | Tests: Nummernvergabe parallel ohne Lücke/Doppelung; UPDATE/DELETE eines ausgestellten Belegs schlägt auf allen drei DBs fehl, auch per direktem SQL |
| R1 | Rechnung ohne Lieferschein: Entwurf, Ausstellen, PDF/A-3 + CII, Storno, bezahlt | KoSIT- und Mustang-Validierung grün für Fixtures: Kleinunternehmer B2B und B2C; Regelbesteuerung 19 %/7 % gemischt; `AE`, `K`, `G`, `Z`; Storno je Fall; dazu ein Test, dass ein Steuersatz > 0 bei Kleinunternehmer abgewiesen wird, und die Grenzprüfung 25.000/100.000 €; Summenrundung je Steuersatz nach EN 16931 |
| R1 – Stand | **umgesetzt** (`feat/rechnung-r1`): Entwurf (frei, aus Projekt: Gerät oder Stückliste), Ausstellen, PDF/A-3 + CII (Typst, Vorlage `assets/invoice/rechnung.typ`, DIN 5008 Form B), Storno (`GS…`), bezahlt; GUI-Reiter „Verkauf“ und MCP-Werkzeuge schon hier (aus R4 vorgezogen) | Mustang (veraPDF + EN-16931-Schematron) in CI grün für Kleinunternehmer B2C, B2B, Storno, Regelbesteuerung 19 %/7 % und deren Storno. Rechnungstests auch auf PostgreSQL und MariaDB (CI-Job „Verkaufstabellen“). Seit dem Review auf DDL v24: Bankkonten aus `elager_bankkonto`, Prüfziffern von USt-IdNr. und IBAN, Teilzahlungen gesperrt bis zum Journal. **Offen:** `AE`, `K`, `G`, `Z` (ElagER weist sie beim Ausstellen ab); KoSIT (die offizielle Konfiguration kennt nur XRechnung-Szenarien); Rabatt je Position; Teilzahlungen (Journal) |
| R2 | Lieferschein: Ausliefern mit Lagerabgang und Seriennummern, Storno mit Gegenbuchung, Rücklieferschein; Rechnung aus Lieferscheinen (Sammelrechnung) | Bestand und `bauteilbewegung` nach Ausliefern/Storno exakt wie erwartet; Fehlbestand bricht ohne jede Buchung ab; Rechnungsstorno lässt das Lager unberührt und gibt die Lieferscheine frei |
| R3 | Angebote auf `kosten`/`kostenpos`, Angebot → Lieferschein/Rechnung, Positionen aus Projekt/Variante | EleLa zeigt ein von ElagER angelegtes Angebot korrekt an (Rundreise mit der Demo-DB) |
| R3 – Stand | **umgesetzt** (`feat/angebote`, DDL v31): Angebote auf `kosten`/`kostenpos` mit Erweiterung `elager_angebot*`, Entwurf (frei oder aus Projekt), Abschließen mit `AN<Jahr>-<NNNN>`, PDF (Vorlage `assets/invoice/angebot.typ`, ohne XML), Versand per E-Mail, Status, Fassungen `AN…-2`, Angebot → Rechnungsentwurf (`Kosten_ID`, „Bezug: Angebot …“ im PDF), GUI, MCP | Tests auf SQLite, PostgreSQL und MariaDB (Stub-Transport). **Offen:** Angebot → Lieferschein (kommt mit R2); Rundreise mit EleLa selbst (EleLas `kosten.Status`/`Art` werden nicht gesetzt, Bedeutung weiter offen, Punkt 4) |
| R4 | GUI-Reiter „Verkauf“, MCP-Werkzeuge, CSV/DATEV-Export, Verfahrensdokumentation (Vorlage); DATEV-Export umgesetzt als J5 (`docs/BUCHHALTUNG.md`, „Umsetzung J5“) | DATEV-Import beim Steuerberater bzw. in einem Prüfwerkzeug ohne Fehler (steht noch aus) |
| Versand – Stand | **umgesetzt** (`feat/rechnung-versand`, DDL v25): Rechnung und Zahlungserinnerung per E-Mail (SMTP), Versandprotokoll, E-Mail-Adressen je Zweck, Mail-Vorlagen | Tests mit lettres Stub-Transport (kein Netz), Versand und Tabellen auch auf PostgreSQL und MariaDB |
| Bestellung – Stand | **umgesetzt** (`feat/bestellung-mail`, DDL v27): Bestellbeleg `BE…`, PDF, Versand per E-Mail, Zeilen danach „bestellt“ | Tests mit Stub-Transport, Belege, Sperren und Versand auch auf PostgreSQL und MariaDB |
| später | Abschlags-/Teilrechnungen, E-Rechnung empfangen (Eingangsrechnungen an `bestellen`), Mahnung mit Stufen und Gebühren | je eigener Plan |

## Offene Punkte

1. ~~Besteuerung~~: Kleinunternehmer und Regelbesteuerung, weil ElagER auch
   für kleine Unternehmen gebaut wird (Nutzer, 15.12.2026).
2. ~~Kunden~~: B2B und B2C (Nutzer, 15.12.2026). Öffentliche Auftraggeber
   (XRechnung, Leitweg-ID) vorerst nicht.
3. ~~Was wird berechnet~~: Geräte, Bauteile und Arbeitszeit; Lagerabgang
   über den vorgelagerten Lieferschein (Nutzer, 15.12.2026).
4. Bedeutung von `kosten.Status` in EleLa (lesend gegen die echte DB prüfen).
5. ~~Typst als Abhängigkeit~~: Typst 0.15 als Bibliothek (Apache-2.0), R1.
   Schrift Liberation Sans (SIL OFL 1.1) als Paketabhängigkeit, nicht im
   Programm.
6. Verfahrensdokumentation: ElagER liefert eine Vorlage, der Nutzer ergänzt
   seinen Ablauf.
