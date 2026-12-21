# Planung: Onlineshop auf Basis von ElagER

Stand: 21.12.2026. Status: **Entwurf.** Kennzeichnung wie in
`docs/ANGEBOT-RECHNUNG.md`: **(Nutzer, TT.MM.JJJJ)** = Entscheidung des
Nutzers, **Vorschlag, offen** = noch nicht freigegeben. **Steuerberater
prüft** / **Anwalt prüft** = rechtliche oder steuerliche Einschätzung, keine
feststehende Aussage.

## Ziel und Rahmen

Ein kleiner Onlineshop (erster Anwender: lemgo-makers.de, Maker- und
Hobbyprojekte) verkauft Geräte, Bausätze und Bauteile, die ElagER schon
verwaltet. Der Shop ist **keine eigene Warenwirtschaft**, sondern die
Weiterführung von Projekt, Lager, Verkauf und Buchhaltung: Was im Shop
bestellt wird, landet als Auftragsbestätigung, Rechnung und Buchung in
ElagER, so als wäre es dort von Hand erfasst worden.

| Entscheidung | Stand |
| --- | --- |
| Shop als Weiterführung von Projekten und Buchhaltung in ElagER, kein fremdes Shopsystem mit eigener Warenwirtschaft | (Nutzer, 21.12.2026) |
| ElagER bleibt die Quelle der Wahrheit (Artikel, Preise, Bestand, Belege, Buchungen) | Vorschlag, offen |
| ElagER selbst ist **nicht** aus dem Internet erreichbar; ein eigener Dienst `elager-shop` auf dem vServer ist die einzige öffentliche Stelle | Vorschlag, offen |
| `elager-shop` als **eigenes Repository**, nicht als Crate im ElagER-Workspace | (Nutzer, 21.12.2026) |
| `elager-shop` in Rust (Axum, SQLx/SQLite), wie ElagER | Vorschlag, offen |
| Rechnung erst **beim Versand**; die Zahlung davor ist eine Anzahlung (Vorkasse) des Kunden | (Nutzer, 21.12.2026) |
| Shopseiten statisch (von `elager-shop` gerendert, Zola nur als Alternative, siehe Templatesystem), Warenkorb und Checkout im `elager-shop` | Vorschlag, offen |
| Anpassung je Shop über ein Templatesystem mit Themes | (Nutzer, 21.12.2026) |
| Webserver/Reverse-Proxy **nginx**, wie bei ElagER | (Nutzer, 21.12.2026) |
| **Kundenkonto mit Login** im Shop; `elager-shop` braucht dafür die Kundenstammdaten aus ElagER | (Nutzer, 21.12.2026) |
| **CRA und DSGVO** sind bei Shop, verkauften Produkten und Kundendaten zu berücksichtigen | (Nutzer, 21.12.2026) |
| Template-Engine Tera, Laden zur Laufzeit | Vorschlag, offen |
| Zahlung nur über einen Zahlungsanbieter; keine Kartendaten auf eigenen Servern | Vorschlag, offen |
| Shop-Schnittstelle in ElagER gehört zur Ausbaustufe **ERP** (Feature `erp`, `docs/AUSBAUSTUFEN.md`) | Vorschlag, offen |

Nicht im Umfang: Abos, Marktplatz-Anbindung (Etsy,
Tindie, eBay), Mehrmandantenbetrieb, mehrere Währungen.

**Steuerlicher Rahmen, der mit dem Shop wichtiger wird** (Steuerberater
prüft):

- **Kleinunternehmergrenzen (§ 19 UStG, seit 2025):** Umsatz im Vorjahr
  höchstens 25.000 € und im laufenden Jahr höchstens 100.000 €. Wird im
  laufenden Jahr 100.000 € überschritten, endet die Kleinunternehmerschaft
  **sofort** mit dem Umsatz, der die Grenze überschreitet; ab dann gilt
  Regelbesteuerung. Ein Shop kann den Umsatz über diese Grenzen heben.
  Vorschlag: ElagER zeigt den Jahresumsatz gegen beide Grenzen an und warnt
  rechtzeitig; Umstellen der Besteuerung in `elager_firma`.
- **Fernverkauf in andere EU-Staaten (§ 3c UStG):** Lieferungen an
  Privatkunden in anderen EU-Staaten über der EU-weiten Schwelle von
  10.000 € im Jahr sind im Bestimmungsland steuerbar (Meldung über das
  OSS-Verfahren). Wie das mit § 19 UStG zusammenspielt und ob Lieferungen
  ins Ausland überhaupt angeboten werden, ist offen (offener Punkt 13).

## Bestandsaufnahme: was ElagER schon kann

| Shop braucht | in ElagER vorhanden | Route |
| --- | --- | --- |
| Artikel „Gerät“ | `projekt` mit `VPreis`, `BauteilVariante_ID` (das gefertigte Gerät), Beschreibung, Fotos | `GET /api/projects/{id}`, `/photos/…` |
| Artikel „Bausatz“ | **noch keine** Route für einen verkaufbaren Bausatz; vorhanden ist die Stückliste des Projekts (offener Punkt 4). `GET /api/projects/{id}/kit` ist **nicht** der Bausatz, sondern die Vorschau, Material in die Bestückerkiste umzulagern (`domain::projectlocation::kit_plan`; `POST` bucht mit Recht `bestand`) | `GET /api/projects/{id}/summary`, `…/revisions/{vid}/positions` |
| Artikel „Bauteil“ | `bauteilvariante` mit `VPreis`, EAN | `GET /api/parts/{id}` |
| Verfügbarkeit | Bestand je Platz, Verfügbarkeit des Projekts, Reservierungen | `GET /api/projects/{id}/availability`, `/stock/…` |
| Bestellung | Kunden-Auftragsbestätigung (`elager_kundenab`, DDL v50) mit Materialanspruch | `POST /api/sales/customer-abs`, `…/{id}/confirm`, `…/{id}/reserve` |
| Rechnung | Rechnung aus AB, Ausstellen als PDF/A-3 + CII, Storno, Versand | `POST …/customer-abs/{id}/invoice`, `/sales/invoices/{id}/issue`, `…/send` |
| Zahlungseingang | Zahlung auf Rechnung, Zahlungskonten `bank`, `kasse`, `paypal`; Gebühren auf `nebenkosten_geldverkehr` | `POST /api/sales/invoices/{id}/payment` |
| Abgleich | Bankimport CAMT/MT940 und **PayPal-CSV** mit Vorschlägen | `/api/sales/bank/…` |
| Erstattung, Widerruf | Rechnungsstorno, Erstattung | `…/invoices/{id}/cancel`, `…/refund` |
| Auswertung | Journal, EÜR, DATEV, Ergebnis je Projekt | `/api/sales/journal`, `/euer`, `/project-results` |

Hinweis: `/api/sales/prepayments` sind **geleistete** Anzahlungen an
Lieferanten (`domain::prepayment`), keine Vorkasse von Kunden. Für den Shop
nicht verwenden.

## Lücken

1. **Rechte.** Lesen braucht in ElagER kein Recht (`auth.rs`, `api::mapped_right`):
   jeder angemeldete Zugang liest Teile, Adressen, Einkaufspreise, Lieferanten,
   Projekte und Stücklisten. `sales/*` hängt lesend wie schreibend an
   `einstellungen` (Kommentar: „no own right yet“). Ein `--token` gibt vollen
   Zugriff (`Access::Token`). Ein Shop-Zugang mit genau den nötigen Rechten
   lässt sich damit heute nicht einrichten.
2. **Freigabe für den Shop.** Es gibt keine Kennzeichnung, welche Projekte
   oder Varianten im Shop erscheinen, und keine Shop-Texte (Kurztext,
   Langtext, Bilder in Reihenfolge, Lieferzeit, Versandklasse, Gewicht).
3. **Öffentlicher Katalog.** Es gibt keinen Endpunkt, der nur öffentliche
   Felder liefert (ohne `EPreis`, Lieferanten, Lagerplätze, Kunden).
4. **Lieferschein (Phase R2, `docs/ANGEBOT-RECHNUNG.md`).** Noch nicht
   umgesetzt (`domain::delivery` ist der Wareneingang). Die Lagerbuchung
   gehört laut Entscheidung vom 15.12.2026 zum Lieferschein; bis R2 bucht ein
   Shopverkauf **kein** Lager: Die AB reserviert nur, und die Rechnung aus der
   AB löst die Reservierung auf (`customer_ab::to_invoice` → `release_tx(…,
   "berechnet")`), ohne Lagerabgang. Der Bestand liefe damit von Bestellung
   zu Bestellung auseinander. Deshalb ist S6 (Lieferschein) Voraussetzung
   für den Echtbetrieb (siehe Phasen); bis dahin nur Testbetrieb oder ein
   verpflichtender manueller Lagerabgang je Versand (Vorschlag, offen).
5. **Vorkasse des Kunden in Buchhaltung und EÜR.** Weil die Rechnung erst
   beim Versand kommt (Nutzer, 21.12.2026), zahlt der Kunde vor der
   Rechnung.
   - **Heute:** Eine AB ist kein Buchungsbeleg, auf ihr wird nichts gebucht
     (`domain::customer_ab`). Die Übergangslösung zieht die Anzahlung der AB
     in der Rechnung als Minusposition „abzüglich Anzahlung laut
     Auftragsbestätigung …“ je Steuersatz ab (`down_payment_lines` in
     `src/domain/customer_ab.rs`; `PLAN.md`, Punkt „Anzahlungsrechnung“,
     Steuerberater prüft). Bei 100 % Anzahlung, wie im Shop, hat die
     Schlussrechnung damit **null Erlös**; der Verkauf erscheint weder als
     Erlös noch in der EÜR.
   - **EÜR-Regel:** Gewinnermittlung per EÜR nach dem Zuflussprinzip
     (`docs/BUCHHALTUNG.md`, „EÜR“; § 4 Abs. 3, § 11 EStG): Die Vorkasse ist
     **Betriebseinnahme im Monat des Geldeingangs**. Die Schlussrechnung
     beim Versand verrechnet sie, ohne den Betrag ein zweites Mal als
     Einnahme zu zählen.
   - **Achtung:** „Erhaltene Anzahlungen“ als Passivkonto ist ein Begriff der
     Bilanzierung. Die EÜR von ElagER zählt nur Geld gegen Erlös- bzw.
     Forderungskonten; Geld gegen ein Konto ohne Typ Ertrag/Aufwand landet
     unter „nicht erfasst – Kontotyp prüfen“ (`docs/BUCHHALTUNG.md`). Eine
     Buchung „Bank an erhaltene Anzahlungen“ würde die Vorkasse also aus der
     EÜR fallen lassen.
   - Die Buchung muss deshalb so gebaut werden, dass die EÜR die Vorkasse
     beim Eingang zählt und die Schlussrechnung sie nicht doppelt zählt (z. B.
     Zahlung gegen ein Erlös- bzw. Anzahlungskonto mit EÜR-Typ, Auflösung in
     der Schlussrechnung ohne Geldfluss). Das ist der offene Punkt
     **Anzahlungsrechnung** in `PLAN.md`; der Shop setzt ihn voraus.
     **Steuerberater prüft** die Buchungssätze.
6. **Zahlungskonto für Stripe/Mollie.** Das Journal kennt `bank`, `kasse` und
   `paypal`. Ein Zahlungsanbieter mit Sammelauszahlung braucht ein eigenes
   Verrechnungskonto (wie PayPal) samt Import seiner Abrechnung.
7. **Idempotenz.** Webhooks kommen mehrfach. Anlegen von AB und Rechnung
   braucht einen Schlüssel (Shop-Bestellnummer), damit eine Bestellung nie
   doppelt angelegt wird.

## Architektur (Vorschlag, offen)

```
Internet ── vServer ───────────────────────────────────────────┐
            nginx (TLS, statische Seiten, Reverse-Proxy)       │
             ├─ statische Shopseiten (Katalog als JSON)        │
             └─ elager-shop (Axum)                             │
                 · Warenkorb, Checkout, Rechtstexte            │
                 · Webhook des Zahlungsanbieters               │
                 · eigene SQLite: Bestellungen, Warteschlange  │
                        │ WireGuard, Bearer (Shop-Benutzer, Rolle „shop“)
                        ▼
            ElagER (Werkstatt, intern)
```

- `elager-shop` hält Bestellungen, die Warteschlange an ElagER und die
  **Kundenkonten** (Login und eine Kopie der Kundenstammdaten, siehe
  „Kundenkonto und Kundenstammdaten“). Artikel, Preise und Bestand hält es
  nicht dauerhaft. Ist ElagER nicht erreichbar, wird die Bestellung
  angenommen und später übertragen.
- Kein Browser spricht ElagER an. Der Bearer gehört einem eigenen
  ElagER-Benutzer (Arbeitsplatzsitzung wie `elager-cli login`) mit der Rolle
  `shop`, nie dem globalen `--token`.
- Der Katalog wird per Job (Zeitplan oder Knopf „Shop aktualisieren“) aus
  ElagER gezogen, gefiltert und als JSON abgelegt; daraus entstehen die
  statischen Seiten. Bestand im Katalog ist eine Anzeige („auf Lager“,
  „ca. 2 Wochen“), die verbindliche Prüfung passiert beim Checkout.

### Richtung der Verbindung (Vorschlag, offen)

Die Skizze oben lässt den vServer ElagER aufrufen. Dann liegt ein
ElagER-Zugang (Bearer) auf dem öffentlich erreichbaren vServer; wird der
vServer übernommen, kommt der Angreifer mit diesem Zugang über WireGuard in
die Werkstatt. Das ist die schwächste Stelle des Entwurfs.

**Bevorzugter Vorschlag: umgekehrte Richtung.** ElagER (oder ein Job im
LAN neben ElagER) baut die Verbindung **nur nach außen** auf:

- **Katalog schieben:** ElagER erzeugt den gefilterten Katalog (öffentliche
  Felder, Bilder) und lädt ihn zu `elager-shop` hoch.
- **Bestellungen abholen:** ElagER holt neue Bestellungen, Kundenänderungen
  und Einträge der Warteschlange bei `elager-shop` ab, legt AB/Kunde/Zahlung
  lokal an und meldet AB-Nummer, Rechnung und Sendungsnummer zurück.
- Auf dem vServer liegt **kein** ElagER-Zugang, nur ein Schlüssel, mit dem
  sich ElagER beim Shop anmeldet (bzw. der Shop die Uploads von ElagER
  prüft). Ein übernommener vServer kann dann nur Shopdaten lesen und
  gefälschte Bestellungen einstellen, die ElagER beim Abholen prüft
  (Betrag gegen Zahlung beim Anbieter, Idempotenz über `Shop_Nr`).
- Folgen: Bestellungen kommen mit der Verzögerung des Abholintervalls an
  (Vorschlag: 1 min und sofort per Knopf); die Prüfung der Verfügbarkeit
  im Checkout stützt sich auf den zuletzt geschobenen Stand; WireGuard ist
  nur noch für die Wartung nötig.

Die Routen unter „API“ bleiben fachlich gleich; bei der umgekehrten
Richtung ruft ElagER sie intern auf, statt sie für den vServer zu öffnen.
Bleibt es bei der Richtung vServer → ElagER, gilt der Abschnitt „Rechte“
mit Default-Deny für die Rolle `shop`.

## Ablauf einer Bestellung

1. **Checkout** im `elager-shop`: Warenkorb gegen den aktuellen Katalog und
   die Verfügbarkeit prüfen, Adresse, Bestellübersicht, Button
   „zahlungspflichtig bestellen“ (§ 312j BGB). Shop-Bestellnummer vergeben.
2. **Zahlung** beim Anbieter. Erst der bestätigte Webhook löst die folgenden
   Schritte aus; ein abgebrochener Checkout legt in ElagER nichts an.
3. **Kunde**: mit Kundenkonto die verknüpfte Adresse (`Adr_ID`) samt
   abweichender Lieferadresse; als Gast anlegen (`adr`, `Kunde` = 1). Eine
   vorhandene Adresse mit gleicher E-Mail wird **nicht** automatisch
   übernommen (siehe Kundenkonto).
4. **AB**: Entwurf mit den Positionen (Gerät, Bauteil, Versand als Freitext),
   `Kunde_Bestellnr` = Shop-Bestellnummer, Anzahlung = 100 % des
   Bruttobetrags, bestätigen (reserviert Material), PDF als
   Bestellbestätigung an den Kunden.
5. **Zahlung** als Vorkasse zur AB buchen, auf das Zahlungskonto des
   Anbieters (Gebühr auf `nebenkosten_geldverkehr`); in der EÜR Einnahme im
   Monat des Eingangs (Lücke 5). Bei Regelbesteuerung entsteht die
   Umsatzsteuer schon mit der Zahlung (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4
   UStG). Eine **Anzahlungsrechnung** (§ 14 Abs. 5 UStG) ist nur Pflicht, wo
   eine Rechnungspflicht besteht, also bei Leistungen an Unternehmer
   (§ 14 Abs. 2 UStG); an Privatkunden ist sie freiwillig. Für Unternehmer
   als Kunden gelten dann die Regeln zur E-Rechnung; Kleinunternehmer sind
   vom Ausstellen von E-Rechnungen befreit (§ 34a UStDV). Als
   Kleinunternehmer entfällt die Steuer, die Buchung der Vorkasse bleibt.
   Steuerberater prüft.
6. **Versand** (ab R2): Lieferschein aus der AB, Ausliefern bucht den
   Lagerabgang und löst die Reservierung auf. Danach **Rechnung** aus AB
   und Lieferschein (Leistungsdatum = Lieferdatum), die Anzahlung
   verrechnet, Restbetrag 0, ausstellen, versenden. Sendungsnummer zurück
   an den Shop für die Versandmail.
7. **Widerruf/Retoure**: Rechnungsstorno bzw. Erstattung in ElagER,
   Rücklieferschein (R2), Erstattung beim Zahlungsanbieter.

Die Rechnung kommt erst beim Versand (Nutzer, 21.12.2026). Bis dahin
steht die Zahlung als Vorkasse zur AB; in der EÜR zählt sie im Monat des
Eingangs, die Schlussrechnung verrechnet sie ohne Doppelzählung (Lücke 5).
Die Buchungssätze (SKR03/SKR04, Ist-Versteuerung, EÜR) mit der
Steuerberatung abstimmen und in `docs/BUCHHALTUNG.md` festhalten
(Steuerberater prüft).

## Änderungen in ElagER

### Datenmodell (DDL, ERP)

| Tabelle | Inhalt |
| --- | --- |
| `elager_shopartikel (ID, IDGUID, IDGUIDT, AendDatum, Projekt_ID, BauteilVariante_ID, Art, Aktiv, Slug, Titel, Kurztext, Langtext, Preis, Lieferzeit_Tage, Versandklasse, Gewicht_g, Sortierung, Digital, Support_Bis, Hersteller, Hersteller_Kontakt, Sicherheitskontakt, Konformitaet_Datei, Anleitung_Datei)` | genau eines von `Projekt_ID`/`BauteilVariante_ID`; `Art` `geraet`/`bausatz`/`bauteil` (CHECK); `Preis` leer = `VPreis` der Quelle; `Slug` eindeutig. CRA/GPSR-Felder siehe „CRA“: `Digital` = Produkt mit digitalen Elementen; dann sind `Support_Bis`, `Sicherheitskontakt` und Konformitätserklärung Pflicht für `Aktiv` |
| `elager_shopbestellung (ID, IDGUID, IDGUIDT, AendDatum, Shop_Nr, KundenAB_ID, Rechnung_ID, Anbieter, Anbieter_Ref, Betrag, Eingang_Am)` | Zuordnung Shop-Bestellung → Belege; `Shop_Nr` eindeutig (Idempotenz) |
| `elager_shopkunde (ID, IDGUID, IDGUIDT, AendDatum, Adr_ID, Shop_Kunde_ID, EMail, Erstellt_Am, Verknuepft_Am, Verknuepft_Von, Geloescht_Am)` | Verknüpfung Kundenkonto im Shop ↔ Adresse in ElagER; `Shop_Kunde_ID` und `Adr_ID` je eindeutig; kein Kennwort in ElagER |

Bilder kommen aus den vorhandenen Fotos des Projekts bzw. der Variante
(Hauptbild zuerst).

### Rechte

Neues Recht **`verkauf`** (Angebote, AB, Rechnungen, Zahlungen) statt
`einstellungen` für `sales/*`; Buchhaltung (Journal, EÜR, DATEV, Bank)
bleibt bei `einstellungen`. Dazu ein Recht **`shop`**, das nur die
Shop-Routen erlaubt und **auch beim Lesen** auf diese beschränkt ist. Das
ist neu: bisher darf jede Rolle alles lesen. `api::route_right` liefert je
Route **ein** benötigtes Recht, und die meisten `GET`-Routen brauchen gar
keins (`mapped_right` → „reading is enough“); eine Rolle `shop` dort
einzutragen reicht also nicht. Vorschlag: eine eigene **Default-Deny**-Prüfung
in der Auth-Middleware (`src/api.rs`, Prüfung von `route_right` für
`Access::Session`): Eine Sitzung, deren Rolle nur `shop` hat, darf
ausschließlich `/api/shop/…` aufrufen, alles andere wird abgewiesen,
lesend wie schreibend. Der Lese-Schlüssel für Bilder und Dateien
(`?token=`, `photo_token_ok`) bleibt für diese Rolle aus; Bilder liefert
`GET /api/shop/images/{id}`.

### API (`/api/shop/…`, nur ERP)

| Route | Zweck |
| --- | --- |
| `GET /api/shop/catalog` | freigegebene Artikel mit öffentlichen Feldern, Preis brutto/netto nach Besteuerung der Firma, Verfügbarkeit als Stufe, Bild-URLs |
| `GET /api/shop/images/{id}` | Bild eines freigegebenen Artikels (verkleinert) |
| `POST /api/shop/orders` | eine bezahlte Bestellung übernehmen: Kunde, AB, bestätigen, Zahlung als erhaltene Anzahlung; idempotent über `Shop_Nr`; alles oder nichts |
| `GET /api/shop/orders/{shop_nr}` | Stand: AB-Nummer, Rechnung, Versand, Sendungsnummer |
| `GET /api/shop/customers/{shop_kunde_id}` | Stammdaten des verknüpften Kunden: Name, Firma, Rechnungs- und Lieferadressen, USt-IdNr., E-Mail; **keine** Bankverbindung, keine internen Felder |
| `POST /api/shop/customers` | Kunde anlegen (Registrierung im Shop) oder vorhandene Adresse verknüpfen, wenn ElagER die Verknüpfung freigegeben hat |
| `PUT /api/shop/customers/{shop_kunde_id}` | Änderung durch den Kunden (Adresse, Firma, USt-IdNr.); wirkt nur auf künftige Belege, ausgestellte bleiben unverändert |
| `GET /api/shop/customers/{shop_kunde_id}/documents` | ABs und Rechnungen des Kunden (Nummer, Datum, Betrag, Status) und `…/{id}/pdf` zum Herunterladen |
| `GET /api/shop/customers/{shop_kunde_id}/export` | Auskunft nach Art. 15 DSGVO: alle Daten des Kunden in ElagER (Adresse, Belege, Versandprotokolle) als JSON; der Shop fügt seine eigenen hinzu |
| `POST /api/shop/customers/{shop_kunde_id}/delete` | Konto löschen: Verknüpfung lösen; die Adresse bleibt, solange Belege sie brauchen (Aufbewahrungsfristen) |
| `GET /api/shop/customers/changes?seit=…` | geänderte Stammdaten verknüpfter Kunden für den Abgleich |
| `POST /api/shop/orders/{shop_nr}/cancel` | Widerruf vor Versand: AB stornieren, Anzahlung erstatten; nach Versand: Rechnungsstorno bzw. Gutschrift und Erstattung |

Die Shop-Routen rufen die vorhandene Fachlogik (`domain::customer_ab`,
`domain::invoice`) auf; keine zweite Buchungslogik.

### Oberfläche und MCP

- Reiter „Shop“ unter Verkauf: Artikel freigeben, Texte, Vorschau,
  Bestellungen mit Status, Kundenkonten (Verknüpfung prüfen, freigeben,
  lösen).
- MCP-Werkzeuge `list_shop_articles`, `set_shop_article` (schreibend,
  `confirm`), `list_shop_orders`.
- Texte in allen fünf Sprachen, Handbuch-Abschnitt „Onlineshop“.

## `elager-shop` (eigenes Repository, Nutzer, 21.12.2026)

- Axum, SQLx mit SQLite; ein Binary, ein systemd-Dienst bzw. ein
  Container hinter nginx (siehe „Betrieb mit nginx“). Aussehen und Texte
  über das Templatesystem (unten), nicht im Code.
- Warenkorb serverseitig mit Cookie, nach dem Login am Konto; Bestellen
  mit Kundenkonto oder als Gast (offener Punkt 8).
- Zahlungsanbieter hinter einer kleinen Schnittstelle. Vorschlag für den
  Start: **PayPal**, weil ElagER Zahlungskonto und CSV-Import schon hat;
  danach Mollie oder Stripe (braucht Lücke 6).
- Rechtstexte (Impressum, Datenschutz, AGB, Widerruf, Versand) als Dateien,
  versorgt von einem Rechtstexte-Dienst.
- Mails an den Kunden: Bestelleingang aus dem Shop; AB-PDF und Rechnung aus
  ElagER (vorhandener Versand).

### Kundenkonto und Kundenstammdaten (Nutzer, 21.12.2026)

Kunden melden sich im Shop an, sehen ihre Adressen, Bestellungen, ABs und
Rechnungen und bestellen, ohne die Adresse erneut einzugeben. Dafür braucht
`elager-shop` die Kundenstammdaten aus ElagER.

- **Wer führt was:** ElagER bleibt führend für die Stammdaten (`adr`,
  Rechnungs- und Lieferadresse, USt-IdNr.), weil Belege daraus entstehen.
  `elager-shop` führt nur den **Login** (E-Mail, Kennwort-Hash argon2id wie
  ElagER, Bestätigung der E-Mail, Sitzungen) und eine **Kopie** der
  Stammdaten für Anzeige und Checkout, auch wenn ElagER gerade nicht
  erreichbar ist.
- **Kunden sind keine ElagER-Benutzer.** `elager_benutzer`/`elager_rolle`
  bleiben für die Werkstatt; Kunden bekommen nie einen Zugang zu ElagER.
- **Abgleich:** Änderungen des Kunden im Shop gehen per
  `PUT /api/shop/customers/…` an ElagER (über die Warteschlange); Änderungen
  in ElagER holt der Shop über `…/customers/changes` (Zeitplan und vor
  jedem Checkout für den einen Kunden). Bei Konflikt gewinnt ElagER; der
  Kunde sieht die geänderte Adresse vor dem Bestellen.
- **Bestandskunden verknüpfen:** Registriert sich jemand mit einer E-Mail,
  die in ElagER schon zu einer Adresse gehört, wird **nicht** automatisch
  verknüpft (sonst könnte jeder mit fremder E-Mail fremde Rechnungen
  sehen). Erst nach bestätigter E-Mail **und** Freigabe in ElagER (Reiter
  „Shop“ → Kundenkonten) oder über einen Einladungslink aus ElagER.
- **Was der Shop sieht:** nur die Felder aus `GET /api/shop/customers/…`
  und nur verknüpfte Kunden; keine Bankverbindungen (in ElagER ohnehin
  hinter `einstellungen`), keine Notizen, keine anderen Adressen.
- **Login-Sicherheit:** Bestätigung der E-Mail, Kennwort zurücksetzen per
  Mail-Link mit kurzer Gültigkeit, Sperre nach Fehlversuchen (wie ElagER,
  dazu `limit_req` in nginx), Sitzungs-Cookie `HttpOnly`, `Secure`,
  `SameSite=Lax`, CSRF-Schutz für Formulare. Später optional Passkeys.
- **Datenschutz (DSGVO):** Konto löschen jederzeit; die Adresse in ElagER
  bleibt, solange Belege sie brauchen (Aufbewahrung vor allem nach § 147 AO;
  HGB nur für Kaufleute), nur die
  Verknüpfung und die Kopie im Shop verschwinden. Auskunft über die Daten
  im Konto. Inaktive Konten nach einer festen Frist löschen (Vorschlag:
  3 Jahre ohne Login, mit Ankündigung per Mail).

### Templatesystem (Vorschlag, offen)

Jeder Shop (lemgo-makers.de und spätere Anwender) muss Aussehen, Texte und
Mails anpassen können, ohne `elager-shop` neu zu bauen. Deshalb ein
Templatesystem mit Themes:

- **Engine: Tera** (Jinja2-ähnlich, Rust) für die dynamischen Seiten des
  Dienstes (Warenkorb, Checkout, Bestellstatus, Fehlerseiten) und die Mails.
  Templates werden zur Laufzeit geladen, nicht einkompiliert (Askama
  scheidet deshalb aus). Für die statischen Katalogseiten zwei Wege:
  `elager-shop` rendert sie selbst mit denselben Tera-Templates (keine
  zweite Syntax, kein weiteres Werkzeug), oder Zola, das ebenfalls Tera
  nutzt. Achtung: Die Projektseite von ElagER baut mit **Hugo**
  (`site/hugo.toml`); Zola wäre ein **neues** Werkzeug, das gebaut,
  aktualisiert und betrieben werden muss. Vorschlag: zuerst ohne Zola.
- **Theme als Verzeichnis:**

  ```
  themes/<name>/
    theme.toml        Name, Version, Theme-API-Version, Farben, Schriften, Logo
    templates/        base.html, katalog/*.html, artikel.html, warenkorb.html,
                      checkout.html, bestellung.html, mail/*.txt, mail/*.html
    static/           CSS, Bilder, Schriften
    i18n/<sprache>.toml  Texte der Oberfläche (DE zuerst; EN/FR/ES/PT wie ElagER)
  ```

- **Überschreiben statt kopieren:** Gesucht wird in der Reihenfolge
  Installation (`/etc/elager-shop/site/…`) → gewähltes Theme →
  eingebautes Standard-Theme (per `rust-embed` im Binary, wie das Frontend
  von ElagER). Wer nur Logo und Farben ändern will, legt nur `theme.toml`
  und `static/logo.svg` an; wer eine Seite anders braucht, überschreibt nur
  diese eine Datei.
- **Festgelegter Kontext (Theme-API):** Jede Seite bekommt dokumentierte,
  versionierte Variablen (`shop`, `firma`, `artikel`, `katalog`,
  `warenkorb`, `bestellung`, `rechtstexte`, `t` für Übersetzungen). Ein
  Theme nennt die Theme-API-Version, mit der es gebaut ist; der Dienst
  meldet beim Start, wenn es nicht passt, statt Seiten kaputt
  auszuliefern.
- **Sicherheit:** Autoescape für HTML immer an; Templates kommen vom
  Betreiber, nicht von Kunden, haben keinen Zugriff auf Dateien oder Netz
  und sehen nur den Kontext. Pflichtteile (Button „zahlungspflichtig
  bestellen“, Preisangaben inkl. USt bzw. Kleinunternehmerhinweis, Links
  auf Rechtstexte) kommen als fertige Bausteine (`{% include "pflicht/…" %}`
  bzw. Makros) aus dem Standard-Theme; der Dienst prüft beim Start, dass
  `checkout.html` sie enthält.
- **Entwicklung:** `elager-shop theme check` (Templates parsen, Kontext
  gegen Beispieldaten rendern) und ein Modus mit Neuladen bei Änderungen.
- **Abgrenzung:** AB, Rechnung und deren Mails entstehen in ElagER mit den
  vorhandenen Typst-Vorlagen (`assets/invoice/*.typ`) und Mail-Vorlagen;
  ihr Aussehen wird dort angepasst, nicht im Shop-Theme.

### CRA und DSGVO (Nutzer, 21.12.2026)

> **Keine Rechtsberatung**, wie in `docs/CRA.md`. Vor dem Start des Shops
> anwaltlich bzw. von der Datenschutzberatung prüfen lassen.

#### CRA (Verordnung (EU) 2024/2847)

Der Shop berührt den CRA an drei Stellen:

1. **Die verkauften Geräte.** Ein Gerät oder Bausatz mit Mikrocontroller
   und Firmware, das lemgo-makers.de verkauft, ist ein **Produkt mit
   digitalen Elementen**, das im Rahmen einer Geschäftstätigkeit in Verkehr
   gebracht wird; lemgo-makers.de ist dafür **Hersteller**. Das ist die
   wichtigste Folge des Shops, unabhängig davon, wie ElagER selbst
   eingeordnet wird.
   - **Schon heute, vor dem CRA:** Wer ein elektronisches Gerät in Verkehr
     bringt, braucht schon jetzt **CE-Kennzeichnung** samt
     EU-Konformitätserklärung und technischer Dokumentation nach der
     EMV-Richtlinie 2014/30/EU und der RoHS-Richtlinie 2011/65/EU. Geräte
     mit Funk (ESP32, WLAN, Bluetooth, Thread/Matter) fallen unter die
     Funkanlagenrichtlinie **RED 2014/53/EU**; deren delegierter Rechtsakt
     (EU) 2022/30 zur Cybersicherheit (harmonisierte Normen EN 18031) gilt
     seit **01.08.2025**. Das betrifft die Geräte von lemgo-makers.de also
     ab dem ersten Verkauf, nicht erst ab 2027. Ob und wie das für
     **Bausätze** gilt (Bausatz ohne Gehäuse, Selbstbau durch den Kunden),
     ist offen: **Anwalt prüft**.
   - **Meldepflichten nach CRA gelten ab 11.09.2026:** aktiv ausgenutzte
     Schwachstellen und schwere Vorfälle an das koordinierende CSIRT (in
     Deutschland das BSI) über die einheitliche Meldeplattform der ENISA:
     Frühwarnung binnen 24 h, Meldung binnen 72 h, Abschlussbericht bei
     Schwachstellen spätestens 14 Tage nach Bereitstellen einer
     Korrekturmaßnahme, bei schweren Vorfällen binnen eines Monats nach der
     Meldung (dazwischen auf Anfrage Zwischenberichte). Dafür braucht es
     einen Meldeweg (wie `SECURITY.md`) je Produkt und eine Liste, welches
     Gerät mit welcher Firmware an wen ging. Anwalt prüft.
   - **Ab 11.12.2027 alle Pflichten des CRA:** Sicherheit durch Gestaltung
     und Voreinstellung (keine Standardkennwörter, Updates möglich),
     Risikobewertung, technische Dokumentation, SBOM, kostenlose
     Sicherheitsupdates im Supportzeitraum, Konformitätsbewertung,
     EU-Konformitätserklärung, CE-Kennzeichnung auch nach CRA. Modul A
     (interne Kontrolle) ist **nicht automatisch** erlaubt: Einige
     Smart-Home-Produkte (z. B. Smart-Home-Geräte mit Sicherheitsfunktion
     wie Schlösser oder Kameras, vernetzte Spielzeuge) stehen als
     „wichtige Produkte“ in Anhang III; je Produkt die Einstufung prüfen
     (Anwalt prüft).
   - **Was der Shop anzeigen muss:** das **Ende des Supportzeitraums**
     (mindestens Monat und Jahr) beim Kauf, Hersteller mit Anschrift und
     Kontakt, Kontaktstelle für Schwachstellen, Anleitung und
     Konformitätserklärung (bzw. Link darauf). Ohne diese Angaben kann ein
     Artikel mit `Digital` nicht aktiv werden (Prüfung in ElagER).
   - **ElagER hilft:** Firmware-Releases je Projekt und Revision gibt es
     schon (`/api/projects/{id}/firmware…`). Vorschlag: SBOM je
     Firmware-Release ablegen, und der Lieferschein (R2) hält fest, welche
     Seriennummer mit welcher Firmware an welchen Kunden ging
     (`projekteinzel`). Damit lassen sich betroffene Kunden bei einer
     Schwachstelle finden und benachrichtigen.
   - Reine **Bauteile** ohne Software sind keine Produkte mit digitalen
     Elementen (für EMV/RoHS/CE gilt eine eigene Einordnung, Anwalt
     prüft). Bei zugekauften Geräten mit Software ist lemgo-makers.de
     **Händler** (Art. 20): CE-Kennzeichnung und Unterlagen des Herstellers
     prüfen, nichts verkaufen, was offensichtlich nicht konform ist.
2. **`elager-shop` als Software.** Wird es als freie Software ohne
   Geschäftstätigkeit veröffentlicht, gilt dieselbe Einschätzung wie in
   `docs/CRA.md` (voraussichtlich nicht erfasst). Der Betrieb des Shops als
   Website ist kein Produkt im Sinne des CRA. **Aber:** Betreibt jemand
   `elager-shop` oder ElagER gegen Entgelt für einen anderen (z. B. für
   lemgo-makers.de, wenn das eine eigene Firma ist), greift ein Auslöser
   aus `docs/CRA.md` („Hosting für Kunden“, „bezahlte Einrichtung“). Hängt
   an offenem Punkt 2.
3. **Gute Praxis wie bei ElagER**, auch ohne Pflicht: `cargo deny`
   (RustSec, Lizenzen) in der CI, SBOM (CycloneDX) und `SHA256SUMS` an
   jedem Release, signierte Herkunftsnachweise, `SECURITY.md`, festgelegte
   Updates der Abhängigkeiten.

`docs/CRA.md` bekommt einen Abschnitt „Onlineshop“ mit dieser Einordnung,
sobald der Plan freigegeben ist.

#### DSGVO

Verantwortlicher ist der Betreiber des Shops (lemgo-makers.de). Vorschlag:

- **Rechtsgrundlagen:** Bestellung, Kundenkonto, Rechnung: Vertrag
  (Art. 6 Abs. 1 lit. b); Aufbewahrung der Belege: rechtliche Pflicht
  (lit. c, vor allem § 147 AO; HGB nur, wenn der Betreiber Kaufmann ist); Sicherheit, Logs, Betrugsabwehr: berechtigtes
  Interesse (lit. f); alles andere nur mit Einwilligung (lit. a). Zusätzlich
  gilt § 25 TDDDG für jeden Zugriff auf das Endgerät (Cookies, Local
  Storage, Fingerprinting): nur mit Einwilligung, außer wenn er für den
  gewünschten Dienst unbedingt erforderlich ist (Sitzung, Warenkorb).
- **Datensparsamkeit (Art. 5, 25):** der Shop speichert nur, was Login und
  Checkout brauchen; die Kopie der Stammdaten enthält keine Bankdaten,
  keine Notizen, keine Belege (die holt der Shop bei Bedarf aus ElagER).
  Geburtsdatum, Telefon nur, wenn der Versand es braucht, und optional.
- **Kein Tracking ohne Einwilligung.** Wie auf elager.bernau.family: keine
  Cookies außer Sitzung und Warenkorb (technisch nötig), Statistik
  (Matomo) erst nach „Zustimmen“; Schriften, Skripte und Bilder vom
  eigenen Server, keine Einbindungen Dritter (Google Fonts, CDNs).
  Das Standard-Theme hält sich daran; `theme check` warnt bei externen
  Quellen.
- **Auftragsverarbeitung (Art. 28):** AV-Vertrag mit dem Hoster des
  vServers (EU-Rechenzentrum) und dem Mail-Versand. Zahlungsanbieter
  (PayPal, Mollie, Stripe): ob eigener Verantwortlicher oder
  Auftragsverarbeiter, hängt vom Dienst und Vertrag ab (bei Stripe und
  Mollie je nach Leistung teils beides) – je Anbieter **prüfen** und
  danach AV-Vertrag schließen oder in der Datenschutzerklärung als eigenen
  Verantwortlichen nennen; Datenübermittlung in Drittländer prüfen. Versanddienstleister: E-Mail/Telefon für die Paketankündigung
  nur mit Einwilligung im Checkout.
- **Betroffenenrechte:** Auskunft (Art. 15) über `…/export` aus Shop und
  ElagER zusammen; Berichtigung im Kundenkonto; Löschung (Art. 17) des
  Kontos sofort, der Belegdaten erst nach Ablauf der Aufbewahrungsfrist
  (bis dahin Einschränkung der Verarbeitung, Art. 18); Datenübertragbarkeit
  (Art. 20) mit demselben JSON-Export.
- **Löschkonzept:** abgebrochene Checkouts nach 30 Tagen, Warenkörbe ohne
  Konto nach 30 Tagen, nginx- und Anwendungslogs nach 14 Tagen (ohne
  Query-String, IP gekürzt wo möglich), inaktive Konten nach 3 Jahren mit
  Ankündigung; Belege in ElagER nach den Fristen der Verfahrensdokumentation
  (`docs/verfahrensdokumentation/VORLAGE.md`).
- **Sicherheit (Art. 32):** TLS, WireGuard zwischen vServer und ElagER,
  Kennwörter argon2id, verschlüsselte Sicherungen (restic), Updates,
  `limit_req`, Rechte `shop` nur für die Shop-Routen. Die Maßnahmen gehören
  in die Verfahrensdokumentation.
- **Dokumentation:** Verzeichnis von Verarbeitungstätigkeiten (Art. 30)
  mit den Einträgen Shop, Kundenkonto, Zahlung, Versand, Newsletter (falls
  je); Datenschutzerklärung als Rechtstext im Theme; Ablauf für
  Datenpannen (Meldung binnen 72 h, Art. 33), der zugleich die CRA-Meldung
  prüft, wenn ein verkauftes Gerät betroffen ist.

### Betrieb mit nginx (Nutzer, 21.12.2026)

nginx wie bei ElagER (`packaging/linux/nginx-elager.conf`, Handbuch
„Betrieb“). Vorschlag für die Site `elager-shop`:

- **Statische Seiten** (gerenderter Katalog, Bilder, Theme-`static/`) liefert nginx
  selbst aus (`root`, lange `Cache-Control` für Dateien mit Hash im Namen);
  nur Warenkorb, Checkout, Bestellstatus und Webhook gehen per
  `proxy_pass` an `elager-shop` (`upstream` auf `127.0.0.1`).
- **TLS** mit Let's Encrypt (certbot), HTTP → HTTPS, HSTS.
- **Log ohne Query-String** wie bei ElagER (`log_format … $uri`), weil
  Bestellnummern und Rückgabe-Parameter des Zahlungsanbieters in der URL
  stehen können.
- **`limit_req`** für Checkout und Webhook; `client_max_body_size` klein
  (der Shop nimmt keine Uploads an).
- Sicherheits-Header (`Content-Security-Policy`, `X-Content-Type-Options`,
  `Referrer-Policy`) in der Site, damit Themes sie nicht vergessen können.
- Das Paket bringt die Site als **Vorlage** mit
  (`/usr/share/elager-shop/nginx/elager-shop.conf`) und legt sie nur bei der
  Erstinstallation an; Updates ändern sie nicht, wie bei ElagER.
- ElagER selbst bleibt hinter seinem eigenen nginx in der Werkstatt; der
  vServer erreicht es nur über WireGuard.

## Phasen

| Phase | Inhalt | Exitkriterium |
| --- | --- | --- |
| S0 | Recht `verkauf` ersetzt `einstellungen` für Angebot/AB/Rechnung/Zahlung | Tests: Rolle mit nur `verkauf` kann AB und Rechnung, aber weder Journal noch Bank noch Einstellungen |
| S1 | Recht `shop` mit beschränktem Lesen; `elager_shopartikel` mit CRA/GPSR-Feldern; `GET /api/shop/catalog`; Reiter „Shop“ (Freigabe, Texte) | Katalog enthält nie `EPreis`, Lieferanten, Lagerplätze oder Adressen (Test über alle Felder); Artikel mit `Digital` ohne Supportzeitraum, Sicherheitskontakt oder Konformitätserklärung lässt sich nicht aktivieren; Rolle `shop` bekommt auf jede andere Route 403, auch bei `GET` und ohne Lese-Schlüssel `?token=`; Tabellen auf SQLite, PostgreSQL, MariaDB |
| S2 | `elager-shop` mit Templatesystem (Tera, Standard-Theme, Überschreiben, `theme check`), Katalog, statische Katalogseiten, Warenkorb, Checkout ohne Zahlung (Testmodus) | Katalog-Job baut die Seiten aus der Demo-Datenbank; ein zweites Theme, das nur `theme.toml`, Logo und eine Seite überschreibt, rendert alle Seiten und Mails; fehlender Pflichtbaustein im Checkout bricht den Start ab |
| S3 | Vorkasse zur AB (Punkt „Anzahlungsrechnung“ in `PLAN.md`): Zahlung buchen, Anzahlungsrechnung wo Pflicht (B2B) bzw. gewünscht, Verrechnung in der Schlussrechnung, Erstattung; Übergangslösung mit Minusposition ablösen | Journal und EÜR auf den Cent für Kleinunternehmer und Regelbesteuerung, Zahlung und Rechnung in verschiedenen Monaten: Einnahme im Monat der Zahlung, Schlussrechnung mit 100 % Vorkasse zählt nicht noch einmal, nichts unter „nicht erfasst“; Buchungssätze von der Steuerberatung bestätigt |
| S4 | Kundenkonto: Registrierung, Login, E-Mail-Bestätigung, Kennwort zurücksetzen, `elager_shopkunde`, `/api/shop/customers/…`, Abgleich, Freigabe der Verknüpfung in ElagER, Konto löschen, Export nach Art. 15/20, Löschfristen | Export enthält alle Daten aus Shop und ElagER zum Kunden und nichts anderer Kunden; Löschjobs entfernen Checkouts, Warenkörbe und Logs nach Frist; Registrierung mit der E-Mail eines Bestandskunden zeigt ohne Freigabe keine fremden Daten; Änderung in ElagER kommt im Shop an und umgekehrt; gelöschtes Konto: Verknüpfung weg, Belege unverändert; Sperre nach Fehlversuchen |
| S5 | `POST /api/shop/orders` (Kunde aus Konto oder Gast, AB, Zahlung als Vorkasse) und Anbindung PayPal | doppelter Webhook legt nichts doppelt an; abgebrochene Zahlung legt nichts an; Widerruf vor Versand storniert die AB und erstattet die Anzahlung; nur Testbetrieb bis S6 (oder manueller Lagerabgang je Versand, Lücke 4) |
| S6 | Lieferschein (R2), Versand aus dem Shop: Lagerabgang, Rechnung mit verrechneter Anzahlung, Sendungsnummer. **Voraussetzung für den Echtbetrieb** | Bestand und `bauteilbewegung` nach Versand und Retoure exakt wie erwartet; Rechnung mit Restbetrag 0 und Leistungsdatum = Lieferdatum; EÜR und Journal wie bei einem von Hand erfassten Verkauf |
| S7 | Zweiter Zahlungsanbieter (Mollie/Stripe) mit Verrechnungskonto und Abrechnungsimport | Auszahlung samt Gebühren gleicht die Einzelzahlungen auf den Cent aus |

## Offene Punkte

1. ~~Rechnung sofort nach Zahlung oder erst beim Versand?~~ Erst beim
   Versand (Nutzer, 21.12.2026). Offen bleiben die Buchungssätze der
   Vorkasse in Journal und EÜR (Lücke 5, Steuerberater prüft).
2. Ist `lemgo-makers.de` dieselbe Firma (`elager_firma`) wie die Werkstatt
   oder eine eigene? Davon hängen Nummernkreise, Besteuerung und Absender ab.
3. Recht `shop` mit beschränktem Lesen: als neues Konzept im Rechtemodell
   oder als eigener Zugang (zweiter Token nur für `/api/shop/…`)? Entfällt
   weitgehend, wenn die Verbindung umgekehrt läuft (ElagER schiebt und holt
   ab, siehe „Richtung der Verbindung“, bevorzugter Vorschlag).
4. Bausatz: als eigener Artikel mit Variante (`projekt.BauteilVariante_ID`
   des Kits) oder aus der Stückliste beim Lieferschein abgebucht?
5. Versandkosten: Tabelle nach Versandklasse und Land im Shop oder in ElagER?
6. Produktsicherheit über den CRA hinaus (CE nach EMV/RoHS/RED schon heute,
   siehe „CRA“; GPSR, WEEE, Verpackungsregister
   LUCID, Batteriegesetz): die Felder für Hersteller, Kontakt und Unterlagen
   stehen in `elager_shopartikel`; fehlen Warnhinweise, Registriernummern
   (WEEE-Reg.-Nr.) und Angaben zur Rücknahme?
7. ~~Ist `elager-shop` Teil dieses Repositories oder ein eigenes?~~ Eigenes
   Repository (Nutzer, 21.12.2026): es läuft öffentlich und hat einen
   anderen Lebenszyklus. Offen: Name und Lizenz (ElagER ist AGPL-3.0).
   Einschätzung: Ein Dienst, der nur über die API spricht und keinen Code
   von ElagER übernimmt, ist voraussichtlich kein abgeleitetes Werk –
   **Anwalt prüft**, vor allem, falls Code oder Templates aus ElagER
   übernommen werden.
8. Gastbestellung zusätzlich zum Kundenkonto erlauben? Vorschlag: ja, viele
   Käufer brechen bei Pflicht-Registrierung ab; ein Gast kann nach der
   Bestellung ein Konto anlegen.
9. Mehrere Lieferadressen je Kunde: EleLa/`adr` kennt eine Adresse je
   Datensatz. Lieferadressen als eigene Adressen mit Verweis oder nur im
   Shop und als Freitext in der AB?
10. CRA für die eigenen Geräte: welche Artikel von lemgo-makers.de haben
    Firmware (`Digital`), welcher Supportzeitraum je Produkt, und wer
    übernimmt Meldung und Updates? Vor dem **ersten Verkauf** je Gerät
    CE nach EMV/RoHS und bei Funk nach RED samt EN 18031; vor dem
    11.12.2027 je Produkt Einstufung (Anhang III?), Risikobewertung und
    Konformitätserklärung nach CRA. Anwalt prüft.
11. Soll ElagER eine SBOM je Firmware-Release und die Zuordnung
    Seriennummer → Firmware → Kunde führen (Grundlage für CRA-Meldungen und
    Kundeninformation)? Vorschlag: ja, als eigener Plan.
12. Datenschutz: wer erstellt Verzeichnis von Verarbeitungstätigkeiten und
    Datenschutzerklärung, und braucht lemgo-makers.de einen
    Datenschutzbeauftragten (§ 38 BDSG: in der Regel mindestens 20
    Personen, die **ständig** mit der automatisierten Verarbeitung
    personenbezogener Daten beschäftigt sind)?
13. Lieferländer und Besteuerung: nur Deutschland oder auch EU/Ausland?
    Fernverkauf (§ 3c UStG, 10.000-€-Schwelle, OSS) und sein Zusammenspiel
    mit § 19 UStG; Ablauf, wenn eine Grenze überschritten wird (Umstellung
    der Besteuerung in `elager_firma`, Preise brutto/netto im Katalog,
    Rechnungsangaben ab dem Stichtag). Steuerberater prüft.
