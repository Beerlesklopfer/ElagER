# Planung: Onlineshop auf Basis von ElagER

Stand: 21.12.2026. Status: **Entwurf.** Kennzeichnung wie in den
Onesimus-Plänen: **(Nutzer, TT.MM.JJJJ)** = Entscheidung des Nutzers,
**Vorschlag, offen** = noch nicht freigegeben.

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
| `elager-shop` in Rust (Axum, SQLx/SQLite), wie ElagER | Vorschlag, offen |
| Shopseiten statisch (Zola), Warenkorb und Checkout im `elager-shop` | Vorschlag, offen |
| Zahlung nur über einen Zahlungsanbieter; keine Kartendaten auf eigenen Servern | Vorschlag, offen |
| Shop-Schnittstelle in ElagER gehört zur Ausbaustufe **ERP** (Feature `erp`, `docs/AUSBAUSTUFEN.md`) | Vorschlag, offen |

Nicht im Umfang: Kundenkonten mit Login, Abos, Marktplatz-Anbindung (Etsy,
Tindie, eBay), Mehrmandantenbetrieb, mehrere Währungen.

## Bestandsaufnahme: was ElagER schon kann

| Shop braucht | in ElagER vorhanden | Route |
| --- | --- | --- |
| Artikel „Gerät“ | `projekt` mit `VPreis`, `BauteilVariante_ID` (das gefertigte Gerät), Beschreibung, Fotos | `GET /api/projects/{id}`, `/photos/…` |
| Artikel „Bausatz“ | Stückliste des Projekts als Kit | `GET /api/projects/{id}/kit` |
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
   Shopverkauf kein Lager, nur die AB reserviert.
5. **Zahlungskonto für Stripe/Mollie.** Das Journal kennt `bank`, `kasse` und
   `paypal`. Ein Zahlungsanbieter mit Sammelauszahlung braucht ein eigenes
   Verrechnungskonto (wie PayPal) samt Import seiner Abrechnung.
6. **Idempotenz.** Webhooks kommen mehrfach. Anlegen von AB und Rechnung
   braucht einen Schlüssel (Shop-Bestellnummer), damit eine Bestellung nie
   doppelt angelegt wird.

## Architektur (Vorschlag, offen)

```
Internet ── vServer ───────────────────────────────────────────┐
            Caddy (TLS)                                        │
             ├─ statische Shopseiten (Zola, Katalog als JSON)  │
             └─ elager-shop (Axum)                             │
                 · Warenkorb, Checkout, Rechtstexte            │
                 · Webhook des Zahlungsanbieters               │
                 · eigene SQLite: Bestellungen, Warteschlange  │
                        │ WireGuard, Bearer (Shop-Benutzer, Rolle „shop“)
                        ▼
            ElagER (Werkstatt, intern)
```

- `elager-shop` hält **keine** Stammdaten dauerhaft, nur Bestellungen und
  die Warteschlange an ElagER. Ist ElagER nicht erreichbar, wird die
  Bestellung angenommen und später übertragen.
- Kein Browser spricht ElagER an. Der Bearer gehört einem eigenen
  ElagER-Benutzer (Arbeitsplatzsitzung wie `elager-cli login`) mit der Rolle
  `shop`, nie dem globalen `--token`.
- Der Katalog wird per Job (Zeitplan oder Knopf „Shop aktualisieren“) aus
  ElagER gezogen, gefiltert und als JSON abgelegt; Zola baut daraus die
  Seiten. Bestand im Katalog ist eine Anzeige („auf Lager“, „ca. 2 Wochen“),
  die verbindliche Prüfung passiert beim Checkout.

## Ablauf einer Bestellung

1. **Checkout** im `elager-shop`: Warenkorb gegen den aktuellen Katalog und
   die Verfügbarkeit prüfen, Adresse, Bestellübersicht, Button
   „zahlungspflichtig bestellen“ (§ 312j BGB). Shop-Bestellnummer vergeben.
2. **Zahlung** beim Anbieter. Erst der bestätigte Webhook löst die folgenden
   Schritte aus; ein abgebrochener Checkout legt in ElagER nichts an.
3. **Kunde**: Adresse über E-Mail suchen, sonst anlegen (`adr`, `Kunde` = 1).
4. **AB**: Entwurf mit den Positionen (Gerät, Bauteil, Versand als Freitext),
   `Kunde_Bestellnr` = Shop-Bestellnummer, bestätigen (reserviert Material),
   PDF als Bestellbestätigung an den Kunden.
5. **Rechnung** aus der AB, ausstellen, Zahlung auf das Zahlungskonto des
   Anbieters buchen (Gebühr auf `nebenkosten_geldverkehr`), versenden.
6. **Versand** (ab R2): Lieferschein aus der AB, Ausliefern bucht den
   Lagerabgang und löst die Reservierung auf. Sendungsnummer zurück an den
   Shop für die Versandmail.
7. **Widerruf/Retoure**: Rechnungsstorno bzw. Erstattung in ElagER,
   Rücklieferschein (R2), Erstattung beim Zahlungsanbieter.

Offen ist, ob Schritt 5 sofort nach der Zahlung oder erst beim Versand
läuft (Leistungsdatum = Lieferdatum). Vorschlag: Rechnung beim Versand,
bis dahin ist die Zahlung eine erhaltene Anzahlung. Das braucht eine
Buchung „erhaltene Anzahlungen“, die es noch nicht gibt; die Alternative
(Rechnung sofort, Leistungsdatum = voraussichtliches Versanddatum) kommt
ohne sie aus. Mit der Steuerberatung abstimmen.

## Änderungen in ElagER

### Datenmodell (DDL, ERP)

| Tabelle | Inhalt |
| --- | --- |
| `elager_shopartikel (ID, IDGUID, IDGUIDT, AendDatum, Projekt_ID, BauteilVariante_ID, Art, Aktiv, Slug, Titel, Kurztext, Langtext, Preis, Lieferzeit_Tage, Versandklasse, Gewicht_g, Sortierung)` | genau eines von `Projekt_ID`/`BauteilVariante_ID`; `Art` `geraet`/`bausatz`/`bauteil` (CHECK); `Preis` leer = `VPreis` der Quelle; `Slug` eindeutig |
| `elager_shopbestellung (ID, IDGUID, IDGUIDT, AendDatum, Shop_Nr, KundenAB_ID, Rechnung_ID, Anbieter, Anbieter_Ref, Betrag, Eingang_Am)` | Zuordnung Shop-Bestellung → Belege; `Shop_Nr` eindeutig (Idempotenz) |

Bilder kommen aus den vorhandenen Fotos des Projekts bzw. der Variante
(Hauptbild zuerst).

### Rechte

Neues Recht **`verkauf`** (Angebote, AB, Rechnungen, Zahlungen) statt
`einstellungen` für `sales/*`; Buchhaltung (Journal, EÜR, DATEV, Bank)
bleibt bei `einstellungen`. Dazu ein Recht **`shop`**, das nur die
Shop-Routen erlaubt und **auch beim Lesen** auf diese beschränkt ist. Das
ist neu: bisher darf jede Rolle alles lesen. Vorschlag: eine Rolle, die nur
`shop` hat, wird in `api::route_right` für jede andere Route abgewiesen.

### API (`/api/shop/…`, nur ERP)

| Route | Zweck |
| --- | --- |
| `GET /api/shop/catalog` | freigegebene Artikel mit öffentlichen Feldern, Preis brutto/netto nach Besteuerung der Firma, Verfügbarkeit als Stufe, Bild-URLs |
| `GET /api/shop/images/{id}` | Bild eines freigegebenen Artikels (verkleinert) |
| `POST /api/shop/orders` | eine bezahlte Bestellung übernehmen: Kunde, AB, bestätigen, Rechnung nach Vorgabe, Zahlung; idempotent über `Shop_Nr`; alles oder nichts |
| `GET /api/shop/orders/{shop_nr}` | Stand: AB-Nummer, Rechnung, Versand, Sendungsnummer |
| `POST /api/shop/orders/{shop_nr}/cancel` | Widerruf vor Versand: AB stornieren bzw. Rechnungsstorno und Erstattung |

Die Shop-Routen rufen die vorhandene Fachlogik (`domain::customer_ab`,
`domain::invoice`) auf; keine zweite Buchungslogik.

### Oberfläche und MCP

- Reiter „Shop“ unter Verkauf: Artikel freigeben, Texte, Vorschau,
  Bestellungen mit Status.
- MCP-Werkzeuge `list_shop_articles`, `set_shop_article` (schreibend,
  `confirm`), `list_shop_orders`.
- Texte in allen fünf Sprachen, Handbuch-Abschnitt „Onlineshop“.

## `elager-shop` (eigenes Repository, Vorschlag)

- Axum, SQLx mit SQLite, Askama oder Zola-Templates; ein Binary, ein
  systemd-Dienst bzw. ein Container hinter Caddy.
- Warenkorb im Browser (localStorage) oder serverseitig mit Cookie; ohne
  Kundenkonto.
- Zahlungsanbieter hinter einer kleinen Schnittstelle. Vorschlag für den
  Start: **PayPal**, weil ElagER Zahlungskonto und CSV-Import schon hat;
  danach Mollie oder Stripe (braucht Lücke 5).
- Rechtstexte (Impressum, Datenschutz, AGB, Widerruf, Versand) als Dateien,
  versorgt von einem Rechtstexte-Dienst.
- Mails an den Kunden: Bestelleingang aus dem Shop; AB-PDF und Rechnung aus
  ElagER (vorhandener Versand).

## Phasen

| Phase | Inhalt | Exitkriterium |
| --- | --- | --- |
| S0 | Recht `verkauf` ersetzt `einstellungen` für Angebot/AB/Rechnung/Zahlung | Tests: Rolle mit nur `verkauf` kann AB und Rechnung, aber weder Journal noch Bank noch Einstellungen |
| S1 | Recht `shop` mit beschränktem Lesen; `elager_shopartikel`; `GET /api/shop/catalog`; Reiter „Shop“ (Freigabe, Texte) | Katalog enthält nie `EPreis`, Lieferanten, Lagerplätze oder Adressen (Test über alle Felder); Rolle `shop` bekommt auf jede andere Route 403; Tabellen auf SQLite, PostgreSQL, MariaDB |
| S2 | `elager-shop` mit Katalog, Zola-Seiten, Warenkorb, Checkout ohne Zahlung (Testmodus) | Katalog-Job baut die Seiten aus der Demo-Datenbank |
| S3 | `POST /api/shop/orders` (Kunde, AB, Rechnung, Zahlung) und Anbindung PayPal | doppelter Webhook legt nichts doppelt an; abgebrochene Zahlung legt nichts an; EÜR und Journal zeigen den Verkauf wie eine von Hand erfasste Rechnung |
| S4 | Lieferschein (R2) und Versand aus dem Shop: Lagerabgang, Sendungsnummer | Bestand und `bauteilbewegung` nach Versand und Retoure exakt wie erwartet |
| S5 | Zweiter Zahlungsanbieter (Mollie/Stripe) mit Verrechnungskonto und Abrechnungsimport | Auszahlung samt Gebühren gleicht die Einzelzahlungen auf den Cent aus |

## Offene Punkte

1. Rechnung sofort nach Zahlung oder erst beim Versand (siehe Ablauf)?
   Mit der Steuerberatung klären.
2. Ist `lemgo-makers.de` dieselbe Firma (`elager_firma`) wie die Werkstatt
   oder eine eigene? Davon hängen Nummernkreise, Besteuerung und Absender ab.
3. Recht `shop` mit beschränktem Lesen: als neues Konzept im Rechtemodell
   oder als eigener Zugang (zweiter Token nur für `/api/shop/…`)?
4. Bausatz: als eigener Artikel mit Variante (`projekt.BauteilVariante_ID`
   des Kits) oder aus der Stückliste beim Lieferschein abgebucht?
5. Versandkosten: Tabelle nach Versandklasse und Land im Shop oder in ElagER?
6. Produktsicherheit (CE, WEEE, Verpackungsregister, GPSR-Angaben am Artikel):
   welche Felder braucht `elager_shopartikel` zusätzlich?
7. Ist `elager-shop` Teil dieses Repositories (Crate im Workspace) oder ein
   eigenes Repository? Vorschlag: eigenes, weil es öffentlich läuft und einen
   anderen Lebenszyklus hat.
