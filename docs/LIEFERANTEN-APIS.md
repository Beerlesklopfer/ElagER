# ElagER – Programmierschnittstellen der Distributoren

Stand: 2026-12-03 (recherchiert, noch nicht implementiert)

Grundlage für die geplante Anbindung: Preise, Lagerbestand und Bestellnummern
direkt beim Distributor abfragen, Datenblatt-Links übernehmen, Warenkörbe für
„Fehlteile bestellen“ vorbereiten. Die Lieferanten sind in der Tabelle `adr`
angelegt (`Lieferant = 1`).

**Schlüssel sind Geheimnisse.** Sie gehören weder in die Datenbank noch ins
Repository, sondern in die `ElageR.ini` des Benutzers (Einstellungen →
ElageR.ini, Abschnitte `[Mouser]`, `[DigiKey]`, `[Farnell]`, `[TME]`, `[LCSC]`;
nur für den Eigentümer lesbar). Gelesen werden sie erst mit der Anbindung;
die Umgebungsvariablen in der Tabelle sind dafür vorgesehen und sollen dann
Vorrang vor der ElageR.ini haben (noch nicht umgesetzt). Abfragen über die KI-Schnittstelle (MCP) dürfen die Schlüssel nie
zurückgeben.

Mit „ungeprüft“ markierte Angaben stammen aus Sekundärquellen und müssen bei
der Implementierung gegen die offizielle Dokumentation geprüft werden.

## Übersicht

| Anbieter | API | Authentifizierung | Zugang | Variablen (geplant) |
|---|---|---|---|---|
| Mouser | Search API v1/v2 (REST, JSON/XML) | API-Key als Query-Parameter | MyMouser-Konto + Antrag | `ELAGER_MOUSER_KEY` |
| DigiKey | Product Information v4 (REST, JSON) | OAuth 2.0, 2-legged (client credentials) | Developer-Portal, App anlegen | `ELAGER_DIGIKEY_CLIENT_ID`, `ELAGER_DIGIKEY_CLIENT_SECRET` |
| Farnell | element14 Product Search API (REST, JSON/XML) | API-Key als Query-Parameter | Partner-Portal | `ELAGER_FARNELL_KEY` |
| TME | TME API (REST, JSON) | Token + HMAC-SHA1-Signatur | Entwicklerkonto bei TME | `ELAGER_TME_TOKEN`, `ELAGER_TME_SECRET` |
| LCSC | LCSC Open API | Key + SHA-1-Signatur | Antrag per E-Mail, Freischaltung nötig | `ELAGER_LCSC_KEY`, `ELAGER_LCSC_SECRET` |
| Reichelt | – | – | keine öffentliche API | – |

## Mouser

- Übersicht: <https://www.mouser.com/api-hub/> bzw. <https://www.mouser.de/apihome/>,
  Referenz: <https://api.mouser.com/api/docs/ui/index>
- Schlüssel: im MyMouser-Konto unter „APIs“ beantragen. Für Suche und für
  Warenkorb/Bestellung gibt es **getrennte** Schlüssel.
- Basis: `https://api.mouser.com/api/v1/` (v2 mit Herstellerfilter)
- Aufruf: Schlüssel als `?apiKey=…`
  - `POST /search/keyword` – Body `{"SearchByKeywordRequest": {"keyword": "…", "records": 50, "startingRecord": 0}}`
  - `POST /search/partnumber` – Body `{"SearchByPartRequest": {"mouserPartNumber": "…"}}`
    (Mouser- oder Herstellernummer, mehrere mit `|` getrennt)
- Antwort enthält u. a. Mouser-Nummer, Herstellernummer, Preisstaffeln,
  Lagerbestand, Datenblatt-URL, Produkt-URL.
- Grenzen: 50 Treffer je Aufruf, 30 Aufrufe/Minute, 1000 Aufrufe/Tag.

## DigiKey

- Portal: <https://developer.digikey.com/>, Ablauf:
  <https://developer.digikey.com/documentation/oauth-20-2-legged-flow>,
  API: <https://developer.digikey.com/products/product-information-v4>
- Zugang: Konto im Developer-Portal, „Organization“ und „Production App“
  anlegen, Produkt „Product Information V4“ abonnieren → Client-ID und
  Client-Secret. Für Tests gibt es eine Sandbox (`sandbox-api.digikey.com`).
- Token: `POST https://api.digikey.com/v1/oauth2/token`
  mit `client_id`, `client_secret`, `grant_type=client_credentials`
  (form-encoded); das Token läuft nach kurzer Zeit ab und wird neu geholt.
- Aufrufe: Header `Authorization: Bearer <token>`, `X-DIGIKEY-Client-Id`,
  optional `X-DIGIKEY-Locale-Site: DE`, `X-DIGIKEY-Locale-Currency: EUR`
  - `POST /products/v4/search/keyword` – Stichwortsuche (Verb ungeprüft)
  - `GET /products/v4/search/{productNumber}/productdetails` – Details zu
    einer DigiKey- oder Herstellernummer (ungeprüft)
- Antwort u. a. Preisstaffeln je Verpackung, Lagerbestand, Datenblatt-URL.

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
