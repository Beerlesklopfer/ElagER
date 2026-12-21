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
| `elager-shop` als **eigenes Repository**, nicht als Crate im ElagER-Workspace | (Nutzer, 21.12.2026) |
| `elager-shop` in Rust (Axum, SQLx/SQLite), wie ElagER | Vorschlag, offen |
| Rechnung erst **beim Versand**; die Zahlung davor ist eine erhaltene Anzahlung | (Nutzer, 21.12.2026) |
| Shopseiten statisch (Zola), Warenkorb und Checkout im `elager-shop` | Vorschlag, offen |
| Anpassung je Shop über ein Templatesystem mit Themes | (Nutzer, 21.12.2026) |
| Webserver/Reverse-Proxy **nginx**, wie bei ElagER | (Nutzer, 21.12.2026) |
| Template-Engine Tera (wie Zola), Laden zur Laufzeit | Vorschlag, offen |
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
5. **Erhaltene Anzahlungen.** Weil die Rechnung erst beim Versand kommt
   (Nutzer, 21.12.2026), muss die Zahlung des Kunden vorher als erhaltene
   Anzahlung auf die AB gebucht und in der Rechnung verrechnet werden. Das
   ist der offene Punkt **Anzahlungsrechnung** in `PLAN.md` (§ 14 Abs. 5
   UStG, Buchung über erhaltene Anzahlungen); der Shop setzt ihn voraus.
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
   `Kunde_Bestellnr` = Shop-Bestellnummer, Anzahlung = 100 % des
   Bruttobetrags, bestätigen (reserviert Material), PDF als
   Bestellbestätigung an den Kunden.
5. **Zahlung** als erhaltene Anzahlung auf die AB buchen, auf das
   Zahlungskonto des Anbieters (Gebühr auf `nebenkosten_geldverkehr`).
   Bei Regelbesteuerung entsteht die Umsatzsteuer schon mit der Zahlung
   (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4 UStG); dann eine Anzahlungsrechnung
   nach § 14 Abs. 5 UStG. Als Kleinunternehmer entfällt die Steuer, die
   Buchung bleibt.
6. **Versand** (ab R2): Lieferschein aus der AB, Ausliefern bucht den
   Lagerabgang und löst die Reservierung auf. Danach **Rechnung** aus AB
   und Lieferschein (Leistungsdatum = Lieferdatum), die Anzahlung
   verrechnet, Restbetrag 0, ausstellen, versenden. Sendungsnummer zurück
   an den Shop für die Versandmail.
7. **Widerruf/Retoure**: Rechnungsstorno bzw. Erstattung in ElagER,
   Rücklieferschein (R2), Erstattung beim Zahlungsanbieter.

Die Rechnung kommt erst beim Versand (Nutzer, 21.12.2026). Bis dahin
steht die Zahlung als erhaltene Anzahlung auf der AB; die Buchungssätze
(SKR03/SKR04, Ist-Versteuerung, EÜR) mit der Steuerberatung abstimmen und
in `docs/BUCHHALTUNG.md` festhalten.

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
| `POST /api/shop/orders` | eine bezahlte Bestellung übernehmen: Kunde, AB, bestätigen, Zahlung als erhaltene Anzahlung; idempotent über `Shop_Nr`; alles oder nichts |
| `GET /api/shop/orders/{shop_nr}` | Stand: AB-Nummer, Rechnung, Versand, Sendungsnummer |
| `POST /api/shop/orders/{shop_nr}/cancel` | Widerruf vor Versand: AB stornieren, Anzahlung erstatten; nach Versand: Rechnungsstorno bzw. Gutschrift und Erstattung |

Die Shop-Routen rufen die vorhandene Fachlogik (`domain::customer_ab`,
`domain::invoice`) auf; keine zweite Buchungslogik.

### Oberfläche und MCP

- Reiter „Shop“ unter Verkauf: Artikel freigeben, Texte, Vorschau,
  Bestellungen mit Status.
- MCP-Werkzeuge `list_shop_articles`, `set_shop_article` (schreibend,
  `confirm`), `list_shop_orders`.
- Texte in allen fünf Sprachen, Handbuch-Abschnitt „Onlineshop“.

## `elager-shop` (eigenes Repository, Nutzer, 21.12.2026)

- Axum, SQLx mit SQLite; ein Binary, ein systemd-Dienst bzw. ein
  Container hinter nginx (siehe „Betrieb mit nginx“). Aussehen und Texte über das Templatesystem
  (nächster Abschnitt), nicht im Code.
- Warenkorb im Browser (localStorage) oder serverseitig mit Cookie; ohne
  Kundenkonto.
- Zahlungsanbieter hinter einer kleinen Schnittstelle. Vorschlag für den
  Start: **PayPal**, weil ElagER Zahlungskonto und CSV-Import schon hat;
  danach Mollie oder Stripe (braucht Lücke 6).
- Rechtstexte (Impressum, Datenschutz, AGB, Widerruf, Versand) als Dateien,
  versorgt von einem Rechtstexte-Dienst.
- Mails an den Kunden: Bestelleingang aus dem Shop; AB-PDF und Rechnung aus
  ElagER (vorhandener Versand).

### Templatesystem (Vorschlag, offen)

Jeder Shop (lemgo-makers.de und spätere Anwender) muss Aussehen, Texte und
Mails anpassen können, ohne `elager-shop` neu zu bauen. Deshalb ein
Templatesystem mit Themes:

- **Engine: Tera** (Jinja2-ähnlich, Rust). Zola nutzt Tera ebenfalls, damit
  gilt **eine** Syntax für die statischen Katalogseiten (Zola) und die
  dynamischen Seiten des Dienstes (Warenkorb, Checkout, Bestellstatus,
  Fehlerseiten) und für die Mails. Templates werden zur Laufzeit geladen,
  nicht einkompiliert (Askama scheidet deshalb aus).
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

### Betrieb mit nginx (Nutzer, 21.12.2026)

nginx wie bei ElagER (`packaging/linux/nginx-elager.conf`, Handbuch
„Betrieb“). Vorschlag für die Site `elager-shop`:

- **Statische Seiten** (Zola-Ausgabe, Bilder, Theme-`static/`) liefert nginx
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
| S1 | Recht `shop` mit beschränktem Lesen; `elager_shopartikel`; `GET /api/shop/catalog`; Reiter „Shop“ (Freigabe, Texte) | Katalog enthält nie `EPreis`, Lieferanten, Lagerplätze oder Adressen (Test über alle Felder); Rolle `shop` bekommt auf jede andere Route 403; Tabellen auf SQLite, PostgreSQL, MariaDB |
| S2 | `elager-shop` mit Templatesystem (Tera, Standard-Theme, Überschreiben, `theme check`), Katalog, Zola-Seiten, Warenkorb, Checkout ohne Zahlung (Testmodus) | Katalog-Job baut die Seiten aus der Demo-Datenbank; ein zweites Theme, das nur `theme.toml`, Logo und eine Seite überschreibt, rendert alle Seiten und Mails; fehlender Pflichtbaustein im Checkout bricht den Start ab |
| S3 | Erhaltene Anzahlung auf die AB (Punkt „Anzahlungsrechnung“ in `PLAN.md`): Zahlung buchen, Anzahlungsrechnung bei Regelbesteuerung, Verrechnung in der Schlussrechnung, Erstattung | Journal und EÜR auf den Cent für Kleinunternehmer und Regelbesteuerung, Zahlung und Rechnung in verschiedenen Monaten; Buchungssätze von der Steuerberatung bestätigt |
| S4 | `POST /api/shop/orders` (Kunde, AB, Zahlung als Anzahlung) und Anbindung PayPal | doppelter Webhook legt nichts doppelt an; abgebrochene Zahlung legt nichts an; Widerruf vor Versand storniert die AB und erstattet die Anzahlung |
| S5 | Lieferschein (R2), Versand aus dem Shop: Lagerabgang, Rechnung mit verrechneter Anzahlung, Sendungsnummer | Bestand und `bauteilbewegung` nach Versand und Retoure exakt wie erwartet; Rechnung mit Restbetrag 0 und Leistungsdatum = Lieferdatum; EÜR und Journal wie bei einem von Hand erfassten Verkauf |
| S6 | Zweiter Zahlungsanbieter (Mollie/Stripe) mit Verrechnungskonto und Abrechnungsimport | Auszahlung samt Gebühren gleicht die Einzelzahlungen auf den Cent aus |

## Offene Punkte

1. ~~Rechnung sofort nach Zahlung oder erst beim Versand?~~ Erst beim
   Versand (Nutzer, 21.12.2026). Offen bleiben die Buchungssätze der
   erhaltenen Anzahlung (Steuerberatung).
2. Ist `lemgo-makers.de` dieselbe Firma (`elager_firma`) wie die Werkstatt
   oder eine eigene? Davon hängen Nummernkreise, Besteuerung und Absender ab.
3. Recht `shop` mit beschränktem Lesen: als neues Konzept im Rechtemodell
   oder als eigener Zugang (zweiter Token nur für `/api/shop/…`)?
4. Bausatz: als eigener Artikel mit Variante (`projekt.BauteilVariante_ID`
   des Kits) oder aus der Stückliste beim Lieferschein abgebucht?
5. Versandkosten: Tabelle nach Versandklasse und Land im Shop oder in ElagER?
6. Produktsicherheit (CE, WEEE, Verpackungsregister, GPSR-Angaben am Artikel):
   welche Felder braucht `elager_shopartikel` zusätzlich?
7. ~~Ist `elager-shop` Teil dieses Repositories oder ein eigenes?~~ Eigenes
   Repository (Nutzer, 21.12.2026): es läuft öffentlich und hat einen
   anderen Lebenszyklus. Offen: Name und Lizenz (ElagER ist AGPL-3.0; ein
   Dienst, der nur über die API spricht, ist kein abgeleitetes Werk).
