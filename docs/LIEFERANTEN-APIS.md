# ElagER – Programmierschnittstellen der Distributoren

Stand: 2026-12-21 (recherchiert; DigiKey und Mouser umgesetzt, die übrigen noch nicht)

Grundlage für die geplante Anbindung: Preise, Lagerbestand und Bestellnummern
direkt beim Distributor abfragen, Datenblatt-Links übernehmen, Warenkörbe für
„Fehlteile bestellen“ vorbereiten. Die Lieferanten sind in der Tabelle `adr`
angelegt (`Lieferant = 1`).

**Schlüssel sind Geheimnisse.** Sie gehören weder in die Datenbank noch ins
Repository, sondern in die `ElageR.ini` des Benutzers (Einstellungen →
ElageR.ini, Abschnitte `[Mouser]`, `[DigiKey]`, `[Farnell]`, `[TME]`, `[LCSC]`;
nur für den Eigentümer lesbar). Gelesen werden sie erst mit der Anbindung
(bisher DigiKey und Mouser); die Umgebungsvariablen in der Tabelle haben dann
Vorrang vor der ElageR.ini (umgesetzt für DigiKey und Mouser). Abfragen über die KI-Schnittstelle (MCP) dürfen die Schlüssel nie
zurückgeben.

Mit „ungeprüft“ markierte Angaben stammen aus Sekundärquellen und müssen bei
der Implementierung gegen die offizielle Dokumentation geprüft werden.

## Übersicht

| Anbieter | API | Authentifizierung | Zugang | Variablen |
|---|---|---|---|---|
| Mouser | Search API v1/v2 (REST, JSON/XML) | API-Key als Query-Parameter | MyMouser-Konto + Antrag | `ELAGER_MOUSER_KEY` |
| DigiKey | Product Information v4 (REST, JSON) | OAuth 2.0, 2-legged (client credentials) | Developer-Portal, App anlegen | `ELAGER_DIGIKEY_CLIENT_ID`, `ELAGER_DIGIKEY_CLIENT_SECRET` |
| Farnell | element14 Product Search API (REST, JSON/XML) | API-Key als Query-Parameter | Partner-Portal | `ELAGER_FARNELL_KEY` |
| TME | TME API (REST, JSON) | Token + HMAC-SHA1-Signatur | Entwicklerkonto bei TME | `ELAGER_TME_TOKEN`, `ELAGER_TME_SECRET` |
| LCSC | LCSC Open API | Key + SHA-1-Signatur | Antrag per E-Mail, Freischaltung nötig | `ELAGER_LCSC_KEY`, `ELAGER_LCSC_SECRET` |
| Reichelt | – | – | keine öffentliche API | – |

## Mouser

**Umgesetzt** in `src/shops/mouser.rs` (Tests gegen einen lokalen Nachbau:
`src/shops/mouser_tests.rs`; Handbuch „Händler-Schnittstellen“, Abschnitt
Mouser). Geprüft am 2026-12-21:

- Schnittstellenbeschreibung (Swagger 2.0, maschinenlesbar):
  <https://api.mouser.com/api/docs/v1> und <https://api.mouser.com/api/docs/v2>;
  Oberfläche dazu: <https://api.mouser.com/api/docs/ui/index>. Übersicht:
  <https://www.mouser.de/api-hub/> (für automatische Abrufe gesperrt, Inhalt
  daher nur über Sekundärquellen, s. u.).
- Schlüssel: im MyMouser-Konto auf der API-Seite für die **Search API**
  beantragen. Für Warenkorb/Bestellung (Cart/Order API) gibt es einen
  **getrennten** Schlüssel; die Suche braucht den Search-Schlüssel.
  Beim Beantragen wählt man Land, Sprache und Währung der Antworten
  (Part-DB-Dokumentation: <https://docs.part-db.de/usage/information_provider_system.html>).
- Aufruf (v1, Swagger): Schlüssel als Query-Parameter `apiKey`, Body JSON
  - `POST /api/v1/search/keyword` – `{"SearchByKeywordRequest": {"keyword",
    "records", "startingRecord", "searchOptions" (None|Rohs|InStock|RohsAndInStock),
    "searchWithYourSignUpLanguage", "mouserPaysCustomsAndDuties"}}`; höchstens 50 Teile.
  - `POST /api/v1/search/partnumber` – `{"SearchByPartRequest":
    {"mouserPartNumber", "partSearchOptions" (None|Exact)}}`; bis zu 10
    Nummern mit `|`, je 3–40 Zeichen (ElagER schickt genau eine, `Exact`).
  - v2 ergänzt nur Suchen mit Herstellerfilter (`keywordandmanufacturer`,
    `partnumberandmanufacturer`, `manufacturerlist`); ElagER braucht sie nicht.
- Antwort `SearchResponseRoot`: `Errors[]` (`Code`, `Message`, …) und
  `SearchResults` mit `NumberOfResult` und `Parts[]` (`MouserPart`):
  `MouserPartNumber`, `ManufacturerPartNumber`, `Manufacturer`,
  `Description`, `Category`, `DataSheetUrl`, `ImagePath`, `ProductDetailUrl`,
  `Availability` (Text), `AvailabilityInStock` (Text), `Min`, `Mult`,
  `LifecycleStatus`, `IsDiscontinued`, `ProductAttributes[]`
  (`AttributeName`, `AttributeValue`), `PriceBreaks[]` mit `Quantity`
  (Zahl), `Price` (**Text**), `RawPrice` (Zahl) und `Currency`.
- **Währung:** Die Suchaufrufe haben **keinen** Parameter für Land oder
  Währung (anders als Cart/Order mit `countryCode`/`currencyCode`). `Price`
  ist im Format des Kontos geschrieben, für ein deutsches Konto z. B.
  `"6,85 €"` mit `"Currency": "EUR"`, und `RawPrice` fehlt dort in der
  Praxis (Fehlerbericht mit echter Antwort:
  <https://github.com/oaslananka/kicad-mcp-pro/issues/905>). ElagER nimmt
  `RawPrice`, sonst den Text (Dezimaltrenner nach dem Text selbst, bei
  „1.234 €“ nach den übrigen Staffeln, sonst bleibt die Staffel weg),
  behält die Währung und übernimmt bzw. gleicht Angebote **nur in EUR** ab;
  andere Währungen werden angezeigt, nicht umgerechnet.
- **Netto/brutto: nicht belegt.** Weder die Schnittstellenbeschreibung noch
  eine erreichbare Mouser-Seite sagt, ob die Preise Mehrwertsteuer enthalten.
  ElagER behandelt sie wie DigiKeys als netto; das ist beim ersten echten
  Schlüssel gegen mouser.de zu prüfen.
- Grenzen: 50 Treffer je Aufruf (Swagger), **30 Aufrufe je Minute, 1000 je
  Tag** (Mouser-Seite der Search API, z. B. <https://www.mouser.in/api-search/>,
  nur über Suchergebnis lesbar). Mouser schickt keine Zähler-Header;
  ElagER zählt selbst (`[Mouser] Tageslimit`), hält ≥ 2,1 s Abstand und
  sperrt bis kurz nach Mitternacht, wenn eine Antwort das Tageslimit meldet. Wie
  Mouser Überschreitungen meldet (HTTP 429 oder 200 mit `Errors`), ist
  nicht dokumentiert; ElagER behandelt beides.
- Nicht dokumentiert und daher nur vorsichtig ausgewertet: die Texte der
  Fehlermeldungen (ungültiger Schlüssel u. a. „Invalid unique
  identifier“), die Namen der `ProductAttributes` (Verpackung, „Standard
  Pack Qty“; ein Gehäuse nennt die Suche meist nicht).

## DigiKey

**Umgesetzt** in `src/shops/digikey.rs` (Rahmen für alle Händler:
`src/shops/mod.rs`, Handbuch „Händler-Schnittstellen – DigiKey“). Geprüft
gegen die öffentliche Dokumentation am 2026-12-21:

- Portal: <https://developer.digikey.com/>; Ablauf und Grenzen:
  <https://developer.digikey.com/documentation>; Schnittstellenbeschreibung
  (OpenAPI 2.0) der Product Information v4:
  <https://developer.digikey.com/node/2357/oas-download>
- Zugang: Konto im Developer-Portal, „Organization“ anlegen, dort
  „Production Apps“ → „Create Production App“ → „Add production app“
  (<https://developer.digikey.com/tutorials-and-resources/organization-and-production>);
  ein Klick auf den Namen der App zeigt Client-ID und Client-Secret.
  Sandbox: `sandbox-api.digikey.com` (Daten passen laut FAQ nicht immer zur
  Anfrage).
- Token (2-legged): `POST https://api.digikey.com/v1/oauth2/token`,
  form-encoded `client_id`, `client_secret`, `grant_type=client_credentials`;
  Antwort `access_token`, `expires_in` (Beispiel 599), `token_type`. Gültig
  etwa 10 Minuten; ElagER hält es bis kurz vor Ablauf und holt es nach einem
  401 einmal neu.
- Aufrufe (Basis `/products/v4`): Header `Authorization: Bearer <token>`,
  `X-DIGIKEY-Client-Id` (Pflicht), `X-DIGIKEY-Locale-Site: DE`,
  `X-DIGIKEY-Locale-Language: de`, `X-DIGIKEY-Locale-Currency: EUR`
  - `POST /products/v4/search/keyword` – Body `{"Keywords": "…" (≤ 250
    Zeichen), "Limit": 1–50, "Offset": 0}`; Antwort `Products`,
    `ProductsCount`, `ExactMatches`, `SearchLocaleUsed`. Nur
    `StandardPricing`.
  - `GET /products/v4/search/{productNumber}/productdetails` – Antwort
    `{"Product": …, "SearchLocaleUsed": …}`; am besten mit einer
    DigiKey-Nummer.
- Produkt: `ManufacturerProductNumber`, `Manufacturer.Name`,
  `Description.ProductDescription`/`DetailedDescription`, `DatasheetUrl`,
  `PhotoUrl`, `ProductUrl`, `QuantityAvailable`, `ProductStatus.Status`,
  `Parameters[]` (`ParameterText`, `ValueText`), `Category`,
  `ProductVariations[]` mit `DigiKeyProductNumber`, `PackageType.Name`,
  `StandardPricing[]` (`BreakQuantity`, `UnitPrice`, `TotalPrice`),
  `MinimumOrderQuantity`, `StandardPackage`, `MarketPlace`.
- Grenzen der Product Information API: 120 Aufrufe je Minute, 1000 je Tag;
  Header `X-RateLimit-Limit/-Remaining/-Reset`, `X-BurstLimit-*`,
  `Retry-After`; 429 mit `ErrorMessage` „BurstLimit exceeded“ bzw. „Daily
  Ratelimit exceeded“.
- Preise auf digikey.de sind netto: „Die Mehrwertsteuer ist nicht im Preis
  der Komponenten enthalten.“
  (<https://www.digikey.de/de/help-support/payment-and-pricing/vat-calculation>)
- Nicht aus der Dokumentation belegt: die Kennungen der Parameter (ElagER
  liest Gehäuse und Bauform am Parameternamen) und ob die App eine
  Callback-Adresse braucht (für 2-legged nicht genutzt).

## Farnell (element14)

- Portal und Dokumentation: <https://partner.element14.com/docs>
- Schlüssel: Registrierung im Partner-Portal.
- Aufruf: `GET https://api.element14.com/catalog/products` mit
  - `callInfo.apiKey=…`
  - `callInfo.responseDataFormat=JSON`
  - `term=any:<stichwort>` | `term=manuPartNum:<herstellernummer>` | `term=id:<farnell-nr>`
  - `storeInfo.id=de.farnell.com` (Shop bestimmt Sprache, Preise, Währung; ungeprüft)
  - `resultsSettings.offset`, `resultsSettings.numberOfResults`
  - `resultsSettings.responseGroup=large` (Preise, Lager, Datenblätter)
- Daneben gibt es eine Order-API (Bestellungen), die gesondert freigeschaltet wird.

## TME (Transfer Multisort Elektronik)

- Dokumentation: <https://developers.tme.eu/> (ungeprüft; Signaturverfahren
  aus Sekundärquelle <https://3v4l.org/lQ8Sr>)
- Zugang: Anwendung im TME-Entwicklerkonto anlegen → Token (öffentlich) und
  App-Secret.
- Aufruf: `POST https://api.tme.eu/<Action>.json`, form-encoded, z. B.
  `Products/Search`, `Products/GetProducts`, `Products/GetPrices`,
  `Products/GetStocks`, `Products/GetProductsFiles` (Datenblätter).
  Parameter u. a. `Token`, `Country=DE`, `Language=DE`, `Currency=EUR`,
  `SymbolList[0]=…` bzw. `SearchPlain=…`.
- Signatur: Parameter nach Namen sortieren und URL-kodieren; signiert wird
  `POST&<url-kodierte URL>&<url-kodierte Parameterzeichenkette>` per
  HMAC-SHA1 mit dem App-Secret; das Ergebnis Base64-kodiert als
  `ApiSignature` mitschicken.

## LCSC

- Dokumentation: <https://www.lcsc.com/docs/index.html>,
  Hinweise: <https://www.lcsc.com/agent>
- Zugang: offizielle API nur nach Antrag bei LCSC (support@lcsc.com); neue
  Schlüssel laufen zunächst im Testmodus.
- Basis: `https://ips.lcsc.com`
- Signatur: SHA-1 über `key`, `nonce`, `secret` und `timestamp`; mitgeschickt
  werden `key`, `nonce`, `timestamp`, `signature` (genaue Reihenfolge ungeprüft).
- Endpunkte: „Keyword Search List API“ (Stichwortsuche) und
  „Item Details API“ (Details zu einer LCSC-Nummer `Cxxxxx`).

## Reichelt

Keine offizielle, öffentlich dokumentierte API
(Diskussion: <https://www.mikrocontroller.net/topic/480379>). Bestellnummern
und Preise bleiben manuell gepflegt; ein Warenkorb lässt sich höchstens über
Reichelts Merkzettel-/CSV-Import vorbereiten.

## Bezug zu EleLa

EleLa kennt selbst Einstellungen für Farnell und Mouser (`param`, `ParNr 40`).
ElagER liest diese nicht als Schlüsselquelle, damit Geheimnisse nicht über
die gemeinsame Datenbank verteilt werden.

## Geplante Nutzung in ElagER

1. Bestellnummer je Lieferant (`bauteiladr.BestellNr`) anhand der
   Herstellernummer (`bauteilvariante.ArtikelNr`) suchen und vorschlagen.
2. Preise (`EPreis`, Staffeln) und Lagerbestand des Distributors anzeigen.
3. Datenblatt-Link übernehmen.
4. „Fehlteile bestellen“: Warenkorb bzw. CSV je Lieferant erzeugen.
5. MCP-Werkzeug für Abfragen, ohne die Schlüssel preiszugeben.
