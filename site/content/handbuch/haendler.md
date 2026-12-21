---
title: "Händler-Schnittstellen – DigiKey und Mouser"
linkTitle: "Händler-Schnittstellen"
weight: 75
kurz: "DigiKey und Mouser anbinden: App bzw. Search-API-Schlüssel, Preise und Bestand für Lieferantenangebote, Daten und Datenblatt bei der Neuanlage, Abgleich, MCP-Werkzeug supplier_lookup, Grenzen."
description: "Händler-Schnittstellen von ElagER: DigiKey Product Information API v4 und Mouser Search API einrichten, Angebote mit Preisstaffeln übernehmen, neue Bauteile mit Datenblatt und Bild anlegen, Preise abgleichen, Tageslimit, Währung und Datenschutz."
---

ElagER fragt Distributoren über ihre Programmierschnittstelle nach Produktdaten, Preisen und Lagerbestand. Angebunden sind **DigiKey** (Product Information API v4) und **Mouser** (Search API v1, [eigener Abschnitt](#mouser)); TME, LCSC und Farnell folgen mit demselben Unterbau. Beide können gleichzeitig eingerichtet sein – die Knöpfe erscheinen je eingerichtetem Händler. Die Schnittstelle schreibt nie von selbst: Gesucht und angezeigt wird ohne Folgen, gespeichert wird erst auf Klick (oder im nächtlichen Abgleich, wenn er eingeschaltet ist).

Was sie kann:

- **Preise für Angebote:** im Bauteil unter **Lieferanten** „Bei DigiKey suchen“, einen Treffer wählen und als Lieferantenangebot der Variante speichern.
- **Daten bei der Neuanlage:** im Dialog **Neues Bauteil** „Von DigiKey übernehmen …“ füllt Name und Beschreibung und legt beim Speichern Variante (Hersteller, Herstellernummer, Gehäuse, SMD), Datenblatt und Produktbild an.
- **Abgleich:** Preis und Datum der DigiKey-Angebote neu holen – je Bauteil, alle auf einmal oder nachts.
- **KI-Schnittstelle:** das Werkzeug `supplier_lookup` sucht nur lesend bei DigiKey oder Mouser.

## DigiKey-App anlegen

ElagER meldet sich bei DigiKey mit einer eigenen **App** an (OAuth 2.0, „2-legged“: ohne Anmeldung eines Benutzers im Browser). So entsteht sie:

1. Auf [developer.digikey.com](https://developer.digikey.com/) mit dem DigiKey-Konto anmelden (oben rechts „Register / Login“). Ein Kundenkonto bei DigiKey genügt.
2. In der Navigation **Organizations** öffnen und eine Organisation anlegen oder die vorhandene wählen. Apps gehören immer zu einer Organisation; DigiKey empfiehlt eine Organisation je Firma (Firmenname oder Domain).
3. In der Organisation unter „Operations“ **Production Apps** wählen und **Create Production App** klicken.
4. Im Formular einen Namen vergeben (z. B. „ElagER Werkstatt“) und als **OAuth Callback** `https://localhost` eintragen. ElagER braucht den Callback nicht – die 2-legged-Anmeldung kommt ohne Rücksprung aus –, das Formular verlangt aber eine Adresse.
5. Unter den API-Produkten **Product Information V4** ankreuzen und mit **Add production app** anlegen.
6. Den Namen der App anklicken: Unter ihren Eigenschaften stehen die Zugangsdaten **Client ID** und **Client Secret**; beide kopieren. Das Secret ist ein Passwort – es gehört nur in die `elager.ini` des Servers.

Für Versuche gibt es Sandbox-Apps (gleicher Weg unter „Sandbox Apps“). Die Sandbox liefert Antworten im richtigen Aufbau, aber nicht unbedingt zum gesuchten Teil; dafür in ElagER zusätzlich `Sandbox=1` setzen.

## In ElagER eintragen

Einstellungen → Reiter **ElageR.ini** → Abschnitt `[DigiKey]`:

```ini
[DigiKey]
ClientId=<Client-ID der App>
ClientSecret=<Client-Secret der App>
```

- Speichern genügt mit dem Recht `einstellungen`; hinter einem Reverse-Proxy (Server-Paket) ist der Abschnitt im Browser änderbar. Das Secret zeigt die Seite nie wieder an; ein leeres Feld behält das gespeicherte.
- Wer das Secret nicht in der Datei haben will, setzt die Umgebungsvariablen `ELAGER_DIGIKEY_CLIENT_ID` und `ELAGER_DIGIKEY_CLIENT_SECRET` (beim Serverdienst z. B. per `systemctl edit elager-server` mit `Environment=`); sie haben Vorrang vor der Datei.
- Alle Schlüssel gelten ohne Neustart.

Danach Einstellungen → Reiter **Händler** (je Händler ein Abschnitt): Dort steht, ob DigiKey eingerichtet ist, ob ein gültiges Anmelde-Token vorliegt, wie viele Abfragen heute gemacht sind (und wie viele DigiKey laut seiner letzten Antwort noch erlaubt), der letzte Fehler und der letzte Abgleich. **Verbindung testen** holt ein neues Token und prüft damit Client-ID, Secret und das Abonnement von „Product Information V4“; es kostet keine Produktabfrage.

## Preise für Angebote

Im Bauteil, Reiter **Lieferanten**, **Bei DigiKey suchen** (nur sichtbar, wenn DigiKey eingerichtet ist, und erst, wenn das Bauteil eine Variante hat). Vorgeschlagen wird die Herstellernummer der ersten Variante, sonst Name und Gehäuse.

Jeder Treffer zeigt Herstellernummer, Hersteller, Beschreibung, Gehäuse, SMD/THT, den Bestand bei DigiKey und für die vorgeschlagene Verpackung die DigiKey-Bestellnummer mit den Preisstaffeln. Nach **Auswählen**:

- **Variante:** an welche Variante das Angebot kommt (eine Variante mit derselben Herstellernummer ist vorgewählt).
- **Verpackung:** DigiKey führt ein Teil oft mehrfach, je Verpackung mit eigener Bestellnummer, Mindestmenge und Preisen (Cut Tape, Tape & Reel, Digi-Reel, Tube …). Vorgewählt ist die mit der kleinsten Mindestmenge außerhalb des Marketplace.
- **Preisstaffel** und **Packung (VPE):** Für die meisten Teile die erste Staffel und Einzelstücke. Für **SMD-Widerstände, -Kondensatoren und -Induktivitäten** schlägt ElagER Packungen zu **100 Stück** zum Preis der Staffel ab 100 vor – so kauft man sie üblicherweise. Beides lässt sich ändern.
- **Alle Preisstaffeln als eigene Zeilen:** In EleLa ist jede Staffel eine eigene Angebotszeile. Damit legt ElagER je Staffel eine Zeile an (bei Packungen nur die Staffeln ab einer Packung).

Gespeichert wird wie ein von Hand angelegtes Angebot: Lieferant = die Adresse **DigiKey**, Bestellnummer = DigiKey-Produktnummer, **Preis je Packung** (`EPreis` = Stückpreis × Packungsgröße), Packungsgröße (`VPEMenge`), „ab Menge“ in Packungen (`EPMenge`), das Datum der Webabfrage (`WDatum`) und in der Bemerkung die Produktseite (der Pfeil ↗ neben der Bestellnummer öffnet sie). Gibt es schon ein Angebot mit derselben Adresse, Bestellnummer und Staffel, wird es aktualisiert statt verdoppelt.

Gibt es die Adresse „DigiKey“ noch nicht, fragt ElagER, ob es sie anlegen soll (Lieferant, Firma „DigiKey Electronics“, Webadresse mit `<BESTELLNR>` für den Shop-Link). Gefunden wird sie am Namen („DigiKey“, „Digi-Key“, „DigiKey Electronics“, in Bezeichnung oder Firma).

**Preise sind netto.** DigiKey nennt für digikey.de Preise in Euro ohne Mehrwertsteuer; die Umsatzsteuer kommt erst auf die Bestellsumme ([DigiKey: USt.-Berechnung](https://www.digikey.de/de/help-support/payment-and-pricing/vat-calculation)). ElagER speichert Einkaufspreise ohnehin netto.

## Daten bei der Neuanlage

Bauteile → **Neues Bauteil** → **Von DigiKey übernehmen …**: suchen, **Übernehmen** – Name (Herstellernummer, änderbar) und Beschreibung werden eingetragen. Beim **Speichern** legt ElagER das Bauteil an und dazu, je nach Häkchen:

- **Variante** mit Herstellernummer, Hersteller (Adresse gleichen Namens), Gehäuse (Gehäuse, dessen Bezeichnung, Norm- oder Herstellerbezeichnung zu DigiKeys Gehäuseangabe passt, z. B. „0603“ oder „8-PDIP“) und SMD/THT. Fehlt der Hersteller, bleibt die Variante ohne – oder ElagER legt ihn mit **Hersteller anlegen, falls er fehlt** als Adresse an. Ein nicht gefundenes Gehäuse wird gemeldet und in der Variante gewählt.
- **Datenblatt als Datei:** Die PDF wird heruntergeladen und in der Datenbank gespeichert (wie unter Datenblätter → „Von Adresse laden“); die Adresse bleibt nur als Quelle stehen.
- **Produktbild** der Variante (JPG, PNG, GIF oder BMP).

Was nicht klappt (Download-Sperre eines Herstellers, Bild in einem anderen Format, Datenblatt schon vorhanden), meldet ElagER; der Rest bleibt gespeichert. Angebote kommen danach wie oben im Reiter Lieferanten dazu.

## Abgleich

- **Im Bauteil:** Reiter Lieferanten, **Mit DigiKey abgleichen** (sichtbar, sobald ein DigiKey-Angebot da ist).
- **Alle:** Einstellungen → Händler → **Alle DigiKey-Angebote abgleichen**, höchstens [`AbgleichMax`]({{< relref "elager-ini.md#digikey-abgleichmax" >}}) Bestellnummern (Standard 200); die am längsten nicht geprüften kommen zuerst, der Rest folgt beim nächsten Mal.
- **Nachts:** mit [`Abgleich=1`]({{< relref "elager-ini.md#digikey-abgleich" >}}) einmal am Tag zur [`AbgleichStunde`]({{< relref "elager-ini.md#digikey-abgleichstunde" >}}) (Standard 3 Uhr), ebenfalls höchstens `AbgleichMax` Bestellnummern. Standard ist aus. Der Abgleich läuft im Server, nicht mit `--readonly`; im Änderungsprotokoll steht er als Benutzer „DigiKey-Abgleich“.

Je Bestellnummer fragt der Abgleich DigiKey einmal neu (ohne Zwischenspeicher) und setzt für jedes Angebot den Preis der Staffel, die zu „ab Menge“ × Packung passt, dazu `WDatum`. Den **Bestand bei DigiKey** zeigt er im Ergebnis, speichert ihn aber nicht: EleLa hat dafür keine Spalte. Eine Bestellnummer, die DigiKey nicht mehr kennt, oder ein Angebot unter DigiKeys kleinster Staffel wird als Fehler gemeldet und bleibt unverändert. Hat ein Angebot auch „E-Preis je Menge“ (`EPreisM`), zieht ElagER ihn mit.

## KI-Schnittstelle: supplier_lookup

`supplier_lookup` (nur lesend, auch mit `--ai-readonly`): `shop` wählt `digikey` (Standard) oder `mouser`; mit `query` eine Stichwortsuche (1–50 Treffer), mit `part_no` die Details einer Bestellnummer des Händlers (DigiKey-Produktnummer, Mouser-Nummer) oder einer Herstellernummer. Die Antwort enthält dieselben Angaben wie die Oberfläche samt Vorschlag für ein Angebot. Gespeichert wird mit den vorhandenen Werkzeugen (`add_supplier_offer`, `create_part`, `create_variant`, `add_datasheet`). Die Beschreibung des Werkzeugs nennt das Tageslimit, damit die KI nicht in Schleifen fragt.

## Grenzen, Zwischenspeicher, Datenschutz

- **Tageslimit:** DigiKey erlaubt je App **1000 Abfragen am Tag** und **120 je Minute**. ElagER zählt seine Abfragen (Suche und Produktdetails; das Anmelde-Token zählt nicht), hört bei [`Tageslimit`]({{< relref "elager-ini.md#digikey-tageslimit" >}}) auf (Standard 1000), liest DigiKeys Rest aus jeder Antwort, lässt zwischen zwei Abfragen mindestens 0,6 Sekunden, wartet bei einer kurzen Sperre (HTTP 429 mit `Retry-After` bis 10 Sekunden) einmal und meldet sonst, ab wann es wieder geht. Der Zähler beginnt jeden Tag neu – und nach einem Neustart von ElagER, DigiKeys eigener Rest gilt trotzdem.
- **Zwischenspeicher:** Antworten bleiben **24 Stunden** im Speicher des Servers; dieselbe Suche kostet dann keine Abfrage (die Oberfläche zeigt „aus dem Zwischenspeicher“). Der Abgleich fragt immer neu.
- **Was zu DigiKey geht:** die Client-ID, beim Anmelden das Secret, die Suchbegriffe und Bestellnummern, dazu Land DE, Sprache de, Währung EUR. Keine Lagerdaten, keine Adressen, keine Benutzernamen.
- **Verbindungen:** nur zu `api.digikey.com` (bzw. `sandbox-api.digikey.com`) und zu den Datenblatt- und Bildadressen, die DigiKey nennt. Diese Downloads gehen nie an Adressen im internen Netz und haben dieselben Größen- und Zeitgrenzen wie die übrigen Datenblatt- und Bild-Downloads.
- **Das Secret** steht nur in der `elager.ini` (nur für den Eigentümer lesbar) oder in der Umgebung, geht nur an den Anmeldeendpunkt von DigiKey und erscheint weder in der Oberfläche noch in Antworten, Protokollen oder der KI-Schnittstelle.

## Mouser {#mouser}

Mouser hat eine eigene Programmierschnittstelle, die **Search API** (Version 1). Sie braucht keine App, sondern nur einen **Schlüssel**. Alles oben Beschriebene gilt für Mouser genauso – die Knöpfe heißen „Bei Mouser suchen“, „Von Mouser übernehmen …“, „Mit Mouser abgleichen“ und „Alle Mouser-Angebote abgleichen“ –, mit den folgenden Unterschieden.

### Schlüssel der Search API beantragen

1. Auf [mouser.de](https://www.mouser.de/) mit dem **MyMouser**-Konto anmelden (ein Kundenkonto genügt; sonst „Registrieren“).
2. Die API-Seite von Mouser öffnen („API Hub“, <https://www.mouser.de/api-hub/>; im Konto unter **APIs**).
3. Bei der **Search API** auf **Registrieren / Sign up** klicken und das Formular ausfüllen. Dabei wählt man **Land, Sprache und Währung** der Antworten – für ElagER **Deutschland** bzw. ein Land mit **Euro** wählen.
4. Den **API-Schlüssel der Search API** kopieren (er steht danach auch unter MyMouser → APIs). **Nicht** den Schlüssel der **Cart/Order API** nehmen: Das ist ein anderer Schlüssel für Warenkorb und Bestellungen; mit ihm lehnt die Suche ab.

### Eintragen

Einstellungen → Reiter **ElageR.ini** → Abschnitt `[Mouser]`:

```ini
[Mouser]
ApiKey=<Schlüssel der Search API>
```

Statt der Datei geht die Umgebungsvariable `ELAGER_MOUSER_KEY` (Vorrang vor der Datei). Unter Einstellungen → **Händler** → Mouser stehen Zustand, Abfragen des Tages, der letzte Fehler und der letzte Abgleich. **Verbindung testen** macht bei Mouser eine echte Abfrage (eine Suche nach „NE555P“): Sie zählt als eine der 1000 Abfragen des Tages und meldet, in welcher **Währung** Mouser die Preise nennt.

### Was bei Mouser anders ist

- **Eine Bestellnummer je Teil:** Mouser hat für ein Teil meist **eine** Mouser-Nummer (z. B. `595-NE555P`), unter der die Verpackungen (Cut Tape, MouseReel, Reel) zusammen geführt werden. Diese Nummer wird die Bestellnummer des Angebots; als „Verpackung“ zeigt ElagER die Verpackungsarten, die Mouser nennt. Teile, die Mouser nur listet, aber nicht verkauft (Mouser-Nummer „N/A“), haben keine Preise und lassen sich nicht übernehmen.
- **Gehäuse:** Die Search API nennt meist kein Gehäuse. Nennt Mouser eines (Merkmal „Package / Case“ bzw. „Gehäuse“), sucht ElagER es wie bei DigiKey; sonst bleibt das Gehäuse der Variante bei „Von Mouser übernehmen …“ leer und wird in der Variante gewählt. **SMD/THT** liest ElagER aus Kategorie und Beschreibung („… - SMD“, „bedrahtet“, „Through Hole“); die Regel für SMD-Widerstände, -Kondensatoren und -Induktivitäten (Packung zu 100 zur Staffel ab 100) gilt wie bei DigiKey.
- **Währung:** Die Search API kennt **keinen** Parameter für Land oder Währung – Mouser antwortet in der Währung, die beim Beantragen des Schlüssels gewählt wurde, und schreibt die Preise im Format des Landes („0,123 €“). ElagER liest beides (einen mehrdeutigen Preis wie „1.234 €“ nach den übrigen Staffeln des Teils; lässt er sich nicht sicher lesen, bleibt die Staffel weg), zeigt Preise in anderer Währung an, **übernimmt Angebote aber nur in Euro**: Ein Angebot in Dollar würde in EleLa als Euro gelesen. Der Abgleich lässt solche Angebote unverändert und meldet den Grund. Abhilfe: einen Schlüssel mit Land/Währung Euro beantragen.
- **Netto:** ElagER behandelt Mouser-Preise wie die von DigiKey als Nettopreise und speichert sie so. Belegt ist das nicht: Die Beschreibung der Search API sagt nichts zur Mehrwertsteuer. Wer sichergehen will, vergleicht einmal einen Preis aus ElagER mit derselben Staffel auf mouser.de.
- **Grenzen:** Mouser erlaubt **1000 Abfragen am Tag** und **30 je Minute**. ElagER lässt zwischen zwei Abfragen gut 2 Sekunden, zählt seine Abfragen bis [`Tageslimit`]({{< relref "elager-ini.md#mouser-tageslimit" >}}), wartet bei einer kurzen Sperre (HTTP 429 mit `Retry-After` bis 10 Sekunden) einmal und hört bis kurz nach Mitternacht auf, wenn Mouser das Tageslimit meldet. Anders als DigiKey nennt Mouser keinen Rest an Abfragen. Zwischenspeicher wie bei DigiKey: 24 Stunden.
- **Der Schlüssel steht in der Adresse:** Mouser erwartet ihn als Parameter `apiKey` jeder Abfrage. ElagER schickt ihn nur an `api.mouser.com`, zeigt die Adresse nie an und ersetzt den Schlüssel in jeder Fehlermeldung durch `***` – er erscheint weder in der Oberfläche noch in Antworten, Protokollen oder der KI-Schnittstelle.
- **Was zu Mouser geht:** der Schlüssel, die Suchbegriffe und Bestellnummern. Keine Lagerdaten, keine Adressen, keine Benutzernamen.
- **Datenblatt und Bild:** kommen von den Adressen, die Mouser nennt (oft Herstellerseiten bzw. `mouser.com/images`), mit denselben Grenzen wie bei DigiKey. Lehnt ein Server automatische Downloads ab, meldet ElagER das; der Rest wird trotzdem gespeichert.
- **Adresse:** Gefunden wird „Mouser“ oder „Mouser Electronics“ (in Bezeichnung oder Firma). Fehlt sie, legt ElagER nach Rückfrage „Mouser“ an (Firma „Mouser Electronics“, Webadresse `https://www.mouser.de/c/?q=<BESTELLNR>`). Im Änderungsprotokoll steht der nächtliche Abgleich als Benutzer „Mouser-Abgleich“.

## Rechte

| Aktion | Recht |
|---|---|
| Suchen, Produktdetails, `supplier_lookup` | angemeldet (lesen) |
| Status, Verbindung testen | `einstellungen` (wie alle Verbindungstests nur lokal, mit Token oder angemeldet) |
| Angebot übernehmen, Abgleich | `bestellungen` (wie Lieferantenangebote) |
| Adresse „DigiKey“ bzw. „Mouser“ dabei anlegen | zusätzlich `teile` |
| Daten bei der Neuanlage (Variante, Datenblatt, Bild, Hersteller) | `teile` |
| Zugangsdaten in der `elager.ini` | `einstellungen` |

## Schlüssel der elager.ini

`[DigiKey]`:

| Schlüssel | Standard | Bedeutung |
|---|---|---|
| [`ClientId`]({{< relref "elager-ini.md#digikey-clientid" >}}) | – | Client-ID der App (`ELAGER_DIGIKEY_CLIENT_ID` hat Vorrang) |
| [`ClientSecret`]({{< relref "elager-ini.md#digikey-clientsecret" >}}) | – | Client-Secret der App (`ELAGER_DIGIKEY_CLIENT_SECRET` hat Vorrang) |
| [`Sandbox`]({{< relref "elager-ini.md#digikey-sandbox" >}}) | `0` | Sandbox statt Produktiv-API |
| [`Tageslimit`]({{< relref "elager-ini.md#digikey-tageslimit" >}}) | `1000` | Abfragen je Tag, die ElagER sich erlaubt |
| [`Abgleich`]({{< relref "elager-ini.md#digikey-abgleich" >}}) | `0` | nächtlicher Abgleich der Angebote |
| [`AbgleichStunde`]({{< relref "elager-ini.md#digikey-abgleichstunde" >}}) | `3` | Stunde des nächtlichen Abgleichs |
| [`AbgleichMax`]({{< relref "elager-ini.md#digikey-abgleichmax" >}}) | `200` | höchstens so viele Abfragen je Abgleich aller Angebote |

`[Mouser]`:

| Schlüssel | Standard | Bedeutung |
|---|---|---|
| [`ApiKey`]({{< relref "elager-ini.md#mouser-apikey" >}}) | – | Schlüssel der Mouser Search API (`ELAGER_MOUSER_KEY` hat Vorrang) |
| [`Tageslimit`]({{< relref "elager-ini.md#mouser-tageslimit" >}}) | `1000` | Abfragen je Tag, die ElagER sich erlaubt |
| [`Abgleich`]({{< relref "elager-ini.md#mouser-abgleich" >}}) | `0` | nächtlicher Abgleich der Angebote |
| [`AbgleichStunde`]({{< relref "elager-ini.md#mouser-abgleichstunde" >}}) | `3` | Stunde des nächtlichen Abgleichs |
| [`AbgleichMax`]({{< relref "elager-ini.md#mouser-abgleichmax" >}}) | `200` | höchstens so viele Abfragen je Abgleich aller Angebote |
