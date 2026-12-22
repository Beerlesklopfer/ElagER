# ElagER – Datenmodell (EleLa-kompatibel)

Stand: 2026-12-19

ElagER arbeitet direkt auf dem **unveränderten** Datenbankschema von EleLa V4.2 (Datenbankversion V4.2.23xxx, 27 Tabellen). EleLa und ElagER können dieselbe Datenbank gleichzeitig nutzen. ElagER ergänzt nur eigene Objekte mit dem Präfix `elager_` (Audit-Tabelle, Trigger), siehe [ElagER-Erweiterung](#elager-erweiterung-ddl).

Quellen: Schema der EleLa-Demodatenbank (`reference/elela_v4_schema_sqlite.sql`), die EleLa-Hilfe (`EleLa.chm`), die Sprachdateien (`Lang_DE_Waren.txt`) und die SQL-Anweisungen im EleLa-Programm selbst.

---

## Überblick

### Unterstützte Datenbanken

| Datenbank | EleLa (Zeos) | ElagER | ID-Vergabe |
| --- | --- | --- | --- |
| SQLite 3 | ja | ja | `INTEGER PRIMARY KEY` (rowid) |
| PostgreSQL | ja | ja | `SERIAL` |
| MySQL / MariaDB | ja | ja | `AUTO_INCREMENT` |
| MS SQL Server | ja | nein | `IDENTITY` |
| Firebird | ja | nein | Generator |

ElagER liest die Verbindung direkt aus der `EleLa.ini` (`[DB] Protocol/HostName/Port/Database/User/Password`) oder aus einer URL (`sqlite://…`, `postgres://…`, `mysql://…`).

### Konventionen, die für jede Tabelle gelten

| Spalte | Typ | Bedeutung |
| --- | --- | --- |
| `ID` | Integer | Primärschlüssel, von der Datenbank vergeben |
| `<Tabelle>_ID` | Integer | Fremdschlüssel, z. B. `Bauteil_ID` → `bauteil.ID`; Ausnahme: `tree_typ_ID` |
| `ID_ID` | Integer | Elternverweis in Baumstrukturen (Typ, Projekt, Adresse, Kiste) bzw. Datensatzbezug bei `foto` |
| `Foto_ID` | Integer | Hauptbild in `foto` |
| `IDGUID` | CHAR(38) | Delphi-GUID `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`, Großbuchstaben, global eindeutig |
| `IDGUIDT` | Double | Zeitpunkt der letzten Änderung als Delphi-`TDateTime`: Tage seit 30.12.1899, Bruchteil = Uhrzeit (44228,75885 = 01.02.2021 18:12:44) |
| `AendDatum` | DATETIME | Zeitpunkt der letzten Änderung, Lokalzeit, `YYYY-MM-DD HH:MM:SS.zzz` |
| `Geloescht` | Integer | Löschkennzeichen für Abgleich; meist NULL, EleLa löscht physisch |
| `Handbuch` | VARCHAR(250) | Pfad oder URL zu Datenblatt/Dokument; `($P)` = Projektverzeichnis, `($H)` = Handbuch-Ordner (`--manual-dir`) |
| `Info`, `Bemerkung`, `Kennz`, `OptA/B/C` | – | Freitext, frei nutzbare Zahl, frei nutzbare Optionen |
| `TecData` | JSON | Technische Daten (Felddefinition in `param`, ParNr 23) |

Bezeichner werden unquotiert angelegt: PostgreSQL faltet sie auf Kleinbuchstaben (`bauteil_id`), SQLite und MySQL unterscheiden Groß-/Kleinschreibung nicht. ElagER liefert in REST-API und MCP alle Spaltennamen klein geschrieben.

Fremdschlüssel-Constraints legt EleLa V4 nur auf Wunsch an (Konfiguration → „Erzeuge Foreign Keys“). Die Konsistenz sichert die Anwendung. EleLa aktiviert in SQLite keine FK-Prüfung und nutzt das klassische Rollback-Journal; ElagER übernimmt beides, damit beide Programme parallel auf derselben Datei arbeiten.

---

## ER-Diagramm (Kern)

```mermaid
erDiagram
    tree_typ ||--o{ tree_typ : "ID_ID (Untertyp)"
    tree_typ ||--o{ bauteil : "tree_typ_ID (NOT NULL)"
    bauteil ||--o{ bauteilvariante : Bauteil_ID
    gehause ||--o{ bauteilvariante : Gehause_ID
    adr ||--o{ bauteilvariante : "Adr_ID (Hersteller)"
    bauteilverwandt ||--o{ bauteilvariante : BauteilVerwandt_ID
    bauteilvariante ||--o{ bauteiladr : BauteilVariante_ID
    adr ||--o{ bauteiladr : "Adr_ID (Lieferant)"
    bauteilvariante ||--o{ bauteilkiste : BauteilVariante_ID
    kiste ||--o{ bauteilkiste : Kiste_ID
    bauteilkiste ||--o{ bauteilbewegung : BauteilKiste_ID
    bauteilvariante ||--o{ bauteilbewegung : BauteilVariante_ID
    bauteilvariante ||--o{ bestellen : BauteilVariante_ID
    adr ||--o{ bestellen : "Lief1_Adr_ID / Lief2_Adr_ID"
    bauteiladr ||--o{ bestellen : "Lief1_BauteilAdr_ID / Lief2_BauteilAdr_ID"
    bestellen ||--o{ bauteilbewegung : Bestellen_ID
    projekt ||--o{ projekt : "ID_ID (Unterprojekt)"
    projekt ||--o{ projektpos : Projekt_ID
    bauteilvariante ||--o{ projektpos : BauteilVariante_ID
    projektpos ||--o{ bauteilbewegung : ProjektPos_ID
    projekt ||--o{ projektversion : Projekt_ID
    projekt ||--o{ projekteinzel : Projekt_ID
    projekt ||--o{ kosten : Projekt_ID
    kosten ||--o{ kostenpos : Kosten_ID
    projekt ||--o{ historie : Projekt_ID
    projekt ||--o{ projektdoku : Projekt_ID
    doku ||--o{ projektdoku : Doku_ID
    adr ||--o{ adr : "ID_ID (Ansprechpartner)"
```

`bauteilkiste`, `bauteilbewegung`, `bauteiladr`, `bestellen` und `projektpos` tragen zusätzlich `Bauteil_ID` (redundant zur Variante, für schnelle Abfragen). Bilder hängen polymorph über `foto.Tabelle` + `foto.ID_ID` an fast jeder Tabelle.

---

## Stammdaten

Ein **Bauteil** ist der Oberbegriff („R 10 Ohm“). Erst die **Variante** beschreibt das konkrete Teil mit Gehäuse, Hersteller und Artikelnummer. Bestand, Lieferanten und Bestellungen hängen immer an der Variante.

| Tabelle | Zweck | Wichtige Spalten | Eindeutig |
| --- | --- | --- | --- |
| `tree_typ` | Kategoriebaum (Typ-F8), z. B. Transistor > N-Mosfet; jedes Bauteil braucht einen Typ, deshalb startet `elager new-db` mit EleLas Typ-Baum (100 Einträge aus `EleLa.sq3`, `reference/elela_v4_tree_typ.sql`) | `ID_ID` (Elternteil), `Bezeichnung`, `BarFormat`, `VLibrary`, `VInfo`, `VBezKurz` (Vorgaben für Varianten) | `(ID_ID, Bezeichnung)` |
| `bauteil` | Bauteil, Oberbegriff | `tree_typ_ID` (**NOT NULL**, Pflicht beim Anlegen: Verweis auf `tree_typ.ID`), `Bezeichnung`, `Beschreibung`, `Library`, `LibraryRef` (CAD-Symbol) | `Bezeichnung` |
| `bauteilvariante` | Konkrete Ausführung (Gehäuse/Variante) | `Bauteil_ID`, `Gehause_ID`, `Adr_ID` (Hersteller), `ArtikelNr`, `ArtikelNr2`, `EAN`, `Barcode`, `SMD`, `SMD_Text` (Marking-Code, `;`-getrennt), `EPreis` (Einkauf je Stück), `VPreis`, `BWare`, `RoHS`, `Art`, `Status`, `Einheit`, `MengeBestellen` (Vorgabe Bestellmenge), `BauteilVerwandt_ID`, `VerwandtPrio`, `BezKurz`, `Library`, `LibraryRef`, `Pinout`, Zolldaten `ZNummer`/`ZHersteller`/`ZULand`/`ZURegion`, `TecData` | – |
| `bauteilverwandt` | Gruppe austauschbarer Varianten (pin-/funktionskompatibel) | `Bezeichnung` | `Bezeichnung` |
| `gehause` | Gehäuse/Footprint | `Typ`, `Normbez`, `Herstellerbez`, `Pins`, `Raster`, `SMD`, `Gewicht`, `Library`, `LibraryRef` (JSON, mehrere Footprints als `{"F1": "Bibliothek:Footprint", …}`; ElagER ändert beim Speichern nur die `F<n>`-Schlüssel und lässt andere stehen), Bestückungsversatz `VersatzX/Y/Z/RZ`, `Status` | `Bezeichnung` |
| `adr` | Adressen: Lieferanten, Hersteller, Kunden, Kontakte | `ID_ID` (Firma → Ansprechpartner), `Firma`, Anschrift, Kontaktdaten, `KundNr`, `Login`/`Passwort` (Lieferantenportal), `Lieferant`, `Hersteller`, `Kunde`, `Privat`, `Gesperrt`, `Rabatt` (%), `Internet` (Platzhalter `<BESTELLNR>`), `Bewertung` | `(ID_ID, Bezeichnung)` |
| `bauteiladr` | Lieferantenangebot je Variante inkl. Preisstaffel | `Bauteil_ID`, `BauteilVariante_ID`, `Adr_ID`, `BestellNr`, `EPreis` (Preis je VPE-Einheit), `EPreisM` („E-Preis je Menge“) + `MengeEP` („Menge je E-Preis“), `EPMenge` („Ab Menge“, Preisstaffel), `VPEMenge` (Packungsgröße), `DivMenge` (Stückelung), `Rabatt` (%), `WDatum` (letzte Webabfrage) | – |

**Regeln aus EleLa**

- Eine Preisstaffel ist je „ab Menge“ eine eigene Zeile in `bauteiladr` (gleiche Adresse, Variante, Bestellnummer).
- `EPreis = EPreisM / MengeEP`, wenn beide gesetzt sind. `VPEMenge`, `EPMenge`, `MengeEP`, `DivMenge` ≤ 0 werden auf 1 korrigiert.
- „Ab Menge“ zählt in Bestelleinheiten (VPE) wie `EPreis` und `bestellen.Menge`; Lieferanten werden über den Stückpreis `EPreis × (1 − Rabatt) / VPEMenge` verglichen.
- Die Zuordnung `EPMenge` = „Ab Menge“ ist am EleLa-Lieferantenreiter und an den Demodaten belegt (Staffel 1/100/1000 in `EPMenge`, `MengeEP` überall 1).
- Rabatt der Zeile hat Vorrang vor dem Rabatt der Adresse. Eingetragen wird der Listenpreis.
- Varianten mit `Status` = 7 (gesperrt) erscheinen nicht in der Bauteilauswahl und werden nicht bestellt.
- Wird `Library` geändert, wird `LibraryRef` geleert (KiCad-Symbolbibliothek).
- Hinweis: `adr.Passwort` und `adr.WLanPasswort` enthalten Klartext. ElagER gibt sie über die KI-Schnittstelle (MCP) nicht heraus.

---

## Lager

Bestand wird **pro Variante und Lagerplatz** in `bauteilkiste` geführt. Jede Mengenänderung erzeugt eine Zeile in `bauteilbewegung`.

| Tabelle | Zweck | Wichtige Spalten |
| --- | --- | --- |
| `kiste` | Lagerort: Sortimentskasten, Schrank, Magazin, Projekt- oder Bestückerkiste | `Bezeichnung` (eindeutig), `ID_ID`, `Nummer`, `Lagerort`, `Groesse`, `PosX`/`PosY` (Raster), `Barcode`, `ParEtikett`, `Status` |
| `bauteilkiste` | Bestand einer Variante an einem Platz | `Bauteil_ID`, `BauteilVariante_ID`, `Kiste_ID`, `Lagernr` (Fach), `LagerPosX/Y/Z` (Schublade im Magazin), `Menge`, `MengeMin`, `MengeRes`, `MengeV`, `Status`, `BWare`, `Haltbar`, `ReserviertD`, `Projekt_ID`, `Barcode`, `Einzel` |
| `bauteilbewegung` | Buchungsjournal | `Bauteil_ID`, `BauteilVariante_ID`, `BauteilKiste_ID`, `Bestellen_ID`, `Projekt_ID`, `ProjektPos_ID`, `UserName`, `ComputerName`, `Grund`, `PMMenge`, `Menge`, `EPreis`, `Fracht`, `Datum` |

**Buchungsregeln**

1. `bauteilkiste.Menge` wird um die Buchungsmenge geändert. Entnahmen sind auf 0 begrenzt (ElagER verweigert Unterdeckung mit einer Fehlermeldung).
2. Danach wird eine Zeile `bauteilbewegung` geschrieben: `PMMenge` = Buchungsmenge (Spaltentitel in EleLa „P/M Menge“, ± Vorzeichen), `Menge` = Bestand nach der Buchung, `Datum` = jetzt, `UserName`/`ComputerName` = wer gebucht hat. Die Spaltenreihenfolge entspricht EleLas eigenem `INSERT INTO bauteilbewegung (Bauteil_ID, BauteilVariante_ID, BauteilKiste_ID, Bestellen_ID, Projekt_ID, ProjektPos_ID, UserName, ComputerName, PMMenge, Menge, EPreis, Datum, AendDatum, IDGUID, IDGUIDT, Fracht, Grund)`.
3. Gibt es für die Variante noch keinen Lagereintrag, wird einer angelegt. Bei mehreren Lagereinträgen muss der Platz gewählt werden.
4. Neue Variante mit Menge > 0 erzeugt sofort Lagereintrag und Bewegung.
5. Bewegungen werden nur mitgelöscht, wenn Bauteil oder Variante gelöscht werden.

**Verfügbarer Bestand** (wie EleLa ihn für Projekte rechnet): Summe `bauteilkiste.Menge` ohne Einträge mit `bauteilkiste.Status IN (1,4)` und ohne Kisten mit `kiste.Status IN (5,6,7,8)` (Projekt- und Bestückerkisten).

**Mindestmenge unterschritten**: je Lagereintrag `MengeMin > 0 AND MengeMin >= Menge`.

---

## Bestellwesen

`bestellen` ist zugleich Bestellvorschlagsliste, offene Bestellung und Archiv.

| Spaltengruppe | Spalten |
| --- | --- |
| Artikel | `Bauteil_ID`, `BauteilVariante_ID`, `BauteilKiste_ID` (Zielplatz), `Projekt_ID`, `Bezeichnung`, `Info` (aus Variante übernommen) |
| Status | `Status`, `SDatum` (Datum der letzten Statusänderung), `Termin1` (Wunsch), `Termin2` (bestätigt), `Archiv`, `Prio`, `Kennz`, `Auftrag` (Auftragsnummer, Format in `param` ParNr 11) |
| Mengen | `Menge` (bestellt, in VPE), `Lief_MengeVPE`, `Lief_MengeVPESum`, `Lager_MengeVPESum` (bereits eingelagert, VPE) |
| Lieferant 1 / 2 | `LiefN_Adr_ID`, `LiefN_BauteilAdr_ID`, `LiefN_BestellNr`, `LiefN_MengeVPE`, `LiefN_EPreis`, `LiefN_GPreis`, `LiefN_Rabatt`; `UseLief12` wählt den Lieferanten |
| Sonstiges | `Fracht`, `Bemerkung`, `Handbuch`, `OptA/B/C` |

**Einlagern („In Lager buchen“)**

1. Gebuchte Stückzahl = gelieferte Menge × VPE-Menge des Lieferanten.
2. Der Zielplatz kommt aus `BauteilKiste_ID`; fehlt er und gibt es genau einen Platz, wird dieser genommen; gibt es keinen, wird einer angelegt.
3. `Lager_MengeVPESum` wird erhöht. Ist sie ≥ `Menge`, wird `Status` = 3 (eingelagert), sonst 5 (Teillieferung).
4. Einkaufspreis der Variante als gewichteter Mittelwert:
   `EPreis = (Menge_Lager × EPreis_alt + Menge_geliefert × EPreis_Bestellung) / (Menge_Lager + Menge_geliefert)`; war `EPreis` leer, wird der Bestellpreis übernommen.
5. Jede Statusänderung setzt `SDatum` auf heute.

**Offene Bestellungen** (EleLa-SQL): `Status IN (0,1,2,5) AND (Archiv = 0 OR Archiv IS NULL)`.

---

## Projekte

| Tabelle | Zweck | Wichtige Spalten |
| --- | --- | --- |
| `projekt` | Projekt oder Gerät, als Baum | `ID_ID`, `Bezeichnung`, `Beschreibung`, `Bauteil_ID`/`BauteilVariante_ID` (das gefertigte Gerät als Bauteil), `Adr_ID` (Kunde), `MengeFertig`, `MengeOffen` (noch zu fertigen), `VPreis`, `Termin`, `Typ`, `Kiste_ID` (Projektkiste), `BKiste_ID` + `BKisteStatus` (Bestückerkiste), `ProjektVersion_ID`, `ID_ID_Version`, `Status` |
| `projektpos` | Stückliste (BOM), eine Zeile je Bestückungsposition | `Projekt_ID`, `Bauteil_ID`, `BauteilVariante_ID`, `Symbol` (Referenz, z. B. C1), `Wert`, `Gehause`, `Menge`, `EPreis`, `GPreis`, `Rabatt`, `Art`, `Status`, `Verwandt` (verwandtes Teil erlaubt, Vorgabe 1), Bestückungsdaten `PosX/PosY/PosZ/PosR`, `Top`, `SMD`, `Variante`, `ProjektVersion_ID`, `Projekt_Pos_ID` |
| `projektversion` | Versionen/Revisionen eines Projekts mit Prüfung und Freigabe | `Version`, `Revision`, `Bearbeiter`, `Pruefer`(`D`), `Freigeber`(`D`), `Status` |
| `projekteinzel` | Einzelgeräte mit Seriennummer | `SNr`, `GNr`, `FDatum`, `FVersion`, `Service`, `ServiceD`, `Adr_ID`, `Kosten_ID`, `Kiste_ID` |
| `kosten`, `kostenpos` | Kostenvoranschläge und ihre Positionen | `Status`, `Auftrag`, `DAngebot`, `DGueltig`, `DLief`, `GPreis`, `Rabatt`; Pos.: `Menge`, `VPreis`, `VPSum`, `Art` |
| `historie` | Projekt-/Reparaturhistorie | `Datum`, `Kennz`, `Aufwand`, `Status`, `RepNr`, `RepFehler`, `KundeBes`, `RepBes`, `Abrechnung` |
| `projektdoku`, `doku` | Dokumente zum Projekt bzw. allgemeine Dokumente | `Thema`, `Version`, `Revision`, `Handbuch`, `HandbuchPDF`, `Status` |
| `opl` | Offene-Punkte-Liste | `Nummer`, `Termin`, `BStatus`, `BFortschritt`, `Bearbeiter` |

**Versionierung** (EleLa-Hilfe „Projekt Version“; ElagER seit PR `feat/projekt-revisionen`)

- Einfrieren: neue Zeile in `projektversion`, deren ID in `projekt.ProjektVersion_ID`; Positionen mit `ProjektVersion_ID IS NULL` bekommen sie. Ein eingefrorenes Projekt und seine Positionen sind nicht änderbar.
- „Version ändern“: Die Projektzeile wird kopiert (Kopie: `ID_ID_Version` = Original-ID), im Original wird `ProjektVersion_ID` NULL. Das Original ist immer die Zeile mit `ID_ID_Version IS NULL`.
- Positionen werden erst beim Ändern kopiert: Die Kopie behält die alte `ProjektVersion_ID` und bekommt `ID_ID_Version` = Original-ID, das Original die Änderung und `ProjektVersion_ID` NULL. Löschen setzt `Geloescht` = 1 (nie versionierte Positionen ohne Kopien werden wirklich gelöscht). `projektpos.Projekt_ID` zeigt immer auf das Original.
- Aktuelle Positionen: `ID_ID_Version IS NULL AND COALESCE(Geloescht, 0) = 0`. Stand der Version V: je Kette `COALESCE(ID_ID_Version, ID)` die Zeile mit der größten `ProjektVersion_ID` ≤ V, sofern nicht gelöscht.
- ElagER setzt beim Freigeben zusätzlich den Git-Tag `v<Version>-<Revision>` im Repository des Projektordners und schreibt `git <Tag> <Commit>` in `projektversion.Info`.
- Projekt löschen (ElagER, Papierkorb): nicht über `projekt.Geloescht` (EleLas Synchronisations-Grabstein), sondern über eine Zeile in `elager_projekt_papierkorb` (siehe ElagER-Erweiterung). Ältere Versionsstände gelten mit ihrem Projekt als gelöscht.
- `projektversion.Status`: 0 NF nicht freigegeben, 1 FA Freigabe aktiv, 2 F Freigabe erteilt, 3 P Prototyp, 4 S storniert, 5 G gesperrt (Reihenfolge der Schaltflächen, noch gegen eine echte EleLa-Datenbank zu prüfen).

**Lagerort** (ElagER seit PR `feat/projekt-lagerort`)

- Projektkiste = `projekt.Kiste_ID` (wo das Projekt liegt), ihr Fach in `elager_projekt_lagerort`; eine andere oder geleerte Kiste leert das Fach. Bestückerkiste = `projekt.BKiste_ID` (wo das Material zum Bauen gesammelt wird). `BKisteStatus` gehört EleLa: ElagER zeigt ihn an und schreibt ihn nie (die Werte sind nicht beschrieben).
- Vererbung je Art: Ohne eigenen Wert (`NULL` oder ≤ 0) gilt der Wert des nächsten übergeordneten Projekts (`ID_ID`) mit Wert. Ein älterer Versionsstand (`ID_ID_Version`) steht für sein Original. Der Lagerort ist Organisation: änderbar auch bei eingefrorenem Projekt.
- Bestückerkiste füllen: je Variante der Stückliste Bedarf × Anzahl abzüglich dessen, was der Platz des Projekts in der Bestückerkiste schon hält; Quelle nur verfügbarer Bestand (siehe Lager), nie die Bestückerkiste selbst. Jede Bewegung ist eine gewöhnliche Umlagerung (zwei Zeilen `bauteilbewegung`, ohne `Projekt_ID`). Ein fehlender Zielplatz wird in der Bestückerkiste mit `bauteilkiste.Projekt_ID` = Projekt angelegt, ein vorhandener Platz ohne Projekt bekommt sie beim Buchen. Nie Quelle: die Bestückerkiste irgendeines Projekts (`projekt.BKiste_ID`).

**Bedarfsrechnung** (EleLa „Prüfe Menge für Produktion“)

- Bedarf je Variante = Σ `projektpos.Menge` × Anzahl Geräte, ohne Positionen mit `Status IN (3,5,6)`.
- Offener Gesamtbedarf aller Projekte = Σ `projektpos.Menge × projekt.MengeOffen`.
- Verfügbar = verfügbarer Bestand (siehe Lager). Bei `Verwandt = 1` zählt der Bestand verwandter Varianten (`BauteilVerwandt_ID` gleich) als Alternative.
- Fehlmengen können in `bestellen` übernommen werden (mit `Projekt_ID`), dabei wird auf ganze VPE aufgerundet.

---

## Sonstige Tabellen

| Tabelle | Zweck |
| --- | --- |
| `foto` | Bilder (BLOB `Bild`, `BildTyp` JPG/PNG) oder Verweis `BildDatei`. Polymorph: `Tabelle` ∈ {`bauteil`, `bvari` (= Variante), `gehause`, `kiste`, `adr`, `projekt`, `projektpos`, `tree_Typ`, …}, `ID_ID` = Datensatz. `PosX0/Y0/X1/Y1`, `PosXFak/YFak` = Fachraster für Magazinbilder |
| `wissen` | Wissensdatenbank (`Thema`, `Beschreibung`, `TecData`) |
| `param` | Globale Parameter. `ParNr` 1 = DB-Version, 5 = Fenstertitel, 10 = Barcodeformat, 11/13/15/16 = Nummernformate (Bestellung, RMA, KV, Projekt), 20 = Statistik-SQL, 23 = TecData-Definition, 40 = Webshop-Lieferanten |
| `translate` | Übersetzungen (DE/EN/ES/FR/IT/NL/PL/RU) |
| `storeuser`, `storeteile` | EleLa-Tauschbörse (Online-Store) |

---

## Kodierungen

EleLa speichert Auswahllisten als Position (0, 1, 2 …). Quelle: Sprachdatei und SQL im EleLa-Programm.

| Feld | Codes |
| --- | --- |
| `bauteilvariante.Status` | 0 Lager · 1 Freigabe · 2 Leerlauf · 3 Ende · 4 teuer · 5 Wunsch · 6 verschrottet · 7 gesperrt |
| `bestellen.Status` | 0 offen · 1 bestellt · 2 geliefert · 3 eingelagert · 4 später · 5 Teillieferung · 6 storniert (*) |
| `BWare` | 0 Neu · 1 2. Wahl · 2 gebraucht · 3 unbrauchbar · 4 defekt · 5 nicht lieferbar · 6 abgekündigt |
| `RoHS` | 0 ja · 1 ja-x · 2 nein · 3 nicht relevant |
| `Art` (Variante, Projektposition) | 0 Artikel · 1 Arbeitszeit · 2 Kleinmaterial · 3 Messpunkt |
| Boolesche Felder (`SMD`, `Lieferant`, `Archiv` …) | 0/NULL = nein, 1 (teils −1) = ja |

(*) aus Kontext erschlossen, gegen eine produktive Datenbank zu bestätigen.

---

## ElagER-Erweiterung (DDL)

Die Erweiterung wird nur auf ausdrücklichen Befehl installiert (`elager db install`) und ist vollständig entfernbar (`elager db uninstall [--purge]`). Sie verändert keine EleLa-Spalten. Das DDL-Skript zeigt `elager db ddl`.

| Objekt | Zweck |
| --- | --- |
| `elager_meta (name, val, txt)` | Version der Erweiterung (`ddl_version`) und ElagER-Programmversion, die zuletzt installiert/aktualisiert hat (`elager_version`, in `txt`) |
| `elager_temp (id PRIMARY KEY, upgrade_v…)` | Upgrade-Marker: Während einer Installation oder eines Upgrades trägt sie die Spalte `upgrade_v<Ziel>_<Rechner>_<ID>_<PID>` (ID: Hash aus Maschinen-ID und PID-Namensraum), beim Entfernen `uninstall_v0_…`; sonst ohne Marker-Spalten. `db uninstall --purge` löscht sie mit, wenn kein fremder Marker steht |
| `elager_audit (ID, ts, username, tabelle, row_id, op, idguid)` | Änderungsprotokoll: wer hat wann welchen Datensatz angelegt (I), geändert (U), gelöscht (D) |
| `elager_session (username)` | nur SQLite: Benutzer der laufenden ElagER-Transaktion |
| `elager_cad (ID, variante_guid, path, path_hash, kind, bemerkung, ts, username)` | ab v2: CAD-Dateien (STEP, SolidCraft, GLB …) direkt an einer Variante, verknüpft über deren `IDGUID`. Ab v3 eindeutig je (`variante_guid`, `path_hash`). `path_hash` ist SHA-256 (hex) des normalisierten Pfads und wird von ElagER berechnet, auf allen Datenbanken gleich: Windows-Pfade (Laufwerk, UNC, `\`, `($…)`) ohne Groß-/Kleinschreibung und mit beliebigem Schrägstrich, andere Pfade exakt. Unter MySQL also kein Präfix-Index auf `path` mehr; die Tabelle ist `utf8mb4`. `ts`/`username` und Audit (`idguid` = Varianten-GUID) per Trigger. Bleibt bei `--purge` erhalten (Benutzerdaten) |
| Trigger `elager_cad_cleanup` auf `bauteilvariante` (ab v3) | AFTER DELETE: entfernt die Zuordnungen der gelöschten Variante, auch wenn EleLa oder ein anderes Programm löscht. Unter MySQL ist das ein zweiter AFTER-DELETE-Trigger neben dem Audit (MySQL ab 5.7.2, MariaDB ab 10.2.3) |
| `elager_firmware_release (ID, IDGUID, IDGUIDT, AendDatum, Projekt_ID, Projekt_GUID, Tag, Version, Commit_Sha, Notiz, Erstellt_Von, Erstellt_Am, Hardware)` | ab v18: Firmware-Freigaben eines Projekts. `Projekt_ID` ist das aktuelle Projekt (`ID_ID_Version` NULL, Schlüssel des Firmware-Repositorys `/git/projects/<ID>/firmware.git`), `Projekt_GUID` seine `IDGUID` (eine nach dem Löschen neu vergebene ID erbt nichts; das Repository hält sie als `elager.projectGuid`), `Tag` der annotierte Tag `fw-<x.y.z>` im Firmware-Repository (eindeutig je Projekt), `Commit_Sha` der getaggte Commit, `Hardware` die passenden Hardware-Revisionen als `projektversion`-IDs desselben Projekts, durch Kommas getrennt. Ohne Stempel-/Audit-Trigger; bleibt bei `--purge` erhalten (Benutzerdaten) |
| `elager_release_file (ID, IDGUID, IDGUIDT, AendDatum, Art, Projekt_ID, Projekt_GUID, Ref_ID, Ref_GUID, Dateiname, Groesse, Sha256, Mime, Notiz, Erstellt_Von, Erstellt_Am)` | ab v19: Dateien an Freigaben (Build-Ausgaben wie Gerber, Bohrdaten, Firmware-Images – nie im Repository). `Art` `hw` (Hardware-Revision: `Ref_ID` = `projektversion.ID`) oder `fw` (Firmware-Freigabe: `Ref_ID` = `elager_firmware_release.ID`), `Projekt_ID` das aktuelle Projekt (`ID_ID_Version` NULL), `Projekt_GUID`/`Ref_GUID` die `IDGUID`s von Projekt und Freigabe (eine neu vergebene ID erbt nichts, 409). `Dateiname` je Freigabe eindeutig (ohne Groß-/Kleinschreibung, von ElagER geprüft), `Groesse` in Bytes, `Sha256` hex. Der Inhalt liegt nicht in der Datenbank, sondern im Ordner `releases` des Servers (`releases/<Art>/<Projekt-GUID>/<Freigabe-GUID>/<Dateiname>`). Index auf (`Art`, `Projekt_ID`, `Ref_ID`); ohne Stempel-/Audit-Trigger; bleibt bei `--purge` erhalten (Benutzerdaten) |
| `elager_projekt_papierkorb (ID, Projekt_ID, Projekt_GUID, Bezeichnung, Schluessel, Geloescht_Am, Geloescht_Von, Notiz)` | ab v21: Projekte im Papierkorb. Ein Projekt (Originalzeile, `ID_ID_Version` NULL) liegt im Papierkorb, solange eine Zeile mit seiner `ID` und `IDGUID` (getrimmt) steht; Projektzeile und `projekt.Geloescht` bleiben unberührt, ältere Versionsstände folgen ihrem Projekt. `Schluessel` ist der Ordnername `<ID>-<GUID>` unter `.elager-trash` der Ablagen (Projektordner, Firmware-Repository, Freigabe-Dateien), `Notiz` die Hinweise zu liegengebliebenen Ordnern. Index auf `Projekt_ID`; ohne Stempel-/Audit-Trigger; bleibt bei `--purge` erhalten (Benutzerdaten) |
| `elager_lagerplatz (ID, Bauteilkiste_ID, Bauteilkiste_GUID, Hoechstmenge, Stammplatz_ID, Stammplatz_GUID)` | ab v22: Zusatzdaten eines Lagerplatzes (`bauteilkiste`): Höchstmenge für das Aufteilen beim Einbuchen und – bei einem Reserveplatz – der Stammplatz, den er nachfüllt. Gilt nur, solange `ID` und `IDGUID` (getrimmt) der Zeilen noch passen; Löschen eines Lagerplatzes über ElagER entfernt die Zeile, von EleLa gelöschte Plätze werden ignoriert. Eindeutiger Index auf `Bauteilkiste_ID`; ohne Stempel-/Audit-Trigger; bleibt bei `--purge` erhalten |
| `elager_reservekiste (ID, Kiste_ID, Kiste_GUID)` | ab v22: Kisten, die als Reservelager (Massenlager) markiert sind; GUID-Abgleich wie oben, eindeutiger Index auf `Kiste_ID`, bleibt bei `--purge` erhalten |
| `elager_firma (ID, IDGUID, IDGUIDT, AendDatum, Gueltig_Ab, Name, Zusatz, Strasse, PLZ, Ort, Land, Telefon, Email, Web, Steuernummer, UStIdNr, Bank, Kontoinhaber, IBAN, BIC, Kleinunternehmer, Zahlungsziel_Tage, Stundensatz, Aufschlag, Logo)` | ab v23: Stammdaten der eigenen Firma für Rechnungen, eine Firma je Datenbank, versioniert über `Gueltig_Ab` (eindeutig): eine Änderung ist eine neue Zeile. `Kleinunternehmer` = 1: §19 UStG. Stempel-/Audit-Trigger wie an den EleLa-Tabellen; bleibt bei `--purge` erhalten (gilt für alle Verkaufstabellen) |
| `elager_ust_satz (ID, IDGUID, IDGUIDT, AendDatum, Kategorie, Stufe, Satz, Gueltig_Ab, Gueltig_Bis, Bezeichnung)` | ab v23: USt-Sätze, `Kategorie` nach UNCL 5305 (`S`, `E`, `AE` …), `Stufe` `normal` oder `ermaessigt`, `Satz` in Prozent (`DECIMAL(5,2)`). Zeiträume derselben Kategorie und Stufe dürfen sich nicht überschneiden (Trigger); ein neuer Satz ist eine neue Zeile, die alte bekommt `Gueltig_Bis`. Ist ein Satz in einer Rechnungsposition verwendet (`UstSatz_ID`), sind nur noch `Gueltig_Bis` und `Bezeichnung` änderbar, Löschen nicht. Einmalig angelegt: `S`/`normal` 19 % ab 01.01.2007 und `S`/`ermaessigt` 7 % ab 01.07.1983 (Marker `ust_satz_seeded` in `elager_meta`; spätere Upgrades legen nichts erneut an). Kein Satz steht im Programmcode |
| `elager_nummernkreis (ID, IDGUID, IDGUIDT, AendDatum, Art, Jahr, Praefix, Letzte_Nr)` | ab v23: Nummernkreise je `Art` (`Rechnung`, `Gutschrift`, `Lieferschein`, ab v27 `Bestellung` mit Präfix `BE`) und Jahr (eindeutig), Vergabe lückenlos unter Zeilensperre in der Transaktion des Belegs; Nummer = Präfix + Jahr + `-` + laufende Nummer (mind. vierstellig), z. B. `RE2026-0001`. Ein neues Jahr übernimmt das Präfix des letzten Jahres, sonst `RE`/`GS`/`LS` |
| `elager_rechnung (ID, IDGUID, IDGUIDT, AendDatum, Nummer, Art, Status, Datum, Leistung_Von, Leistung_Bis, Faellig, Waehrung, Adr_ID, Kunde_…, Firma_ID, Firma_…, Kleinunternehmer, Kosten_ID, Bezug_ID, Summe_Netto, Summe_USt, Summe_Brutto, Datei, Sha256, Ausgestellt_Von, Ausgestellt_Am, Bezahlt_Am, Bezahlt_Betrag)` | ab v23: Rechnungskopf, `Art` `Rechnung`/`Gutschrift`/`Storno`, `Status` `Entwurf`/`ausgestellt`/`bezahlt`/`storniert`; Kunde und eigene Firma als Schnappschuss. `Nummer` eindeutig, ab `ausgestellt` Pflicht. Beträge `DECIMAL(15,2)` |
| `elager_rechnungpos (ID, IDGUID, IDGUIDT, AendDatum, Rechnung_ID, Nr, LieferscheinPos_ID, Bezeichnung, Beschreibung, Menge, Einheit, Einzelpreis, Rabatt, USt_Satz, USt_Kategorie, UstSatz_ID, Netto, BauteilVariante_ID, ProjektPos_ID, Anlage_ID)` | ab v23: Rechnungspositionen; `Menge` und `Einzelpreis` `DECIMAL(15,4)`, `USt_Satz` ist der angewandte Satz als Schnappschuss, `Einheit` nach UN/ECE Rec 20 (`C62`, `HUR` …). Ab v51 `Anlage_ID` = `elager_anlage.ID`: die Position verkauft diese Anlage (nur aktive Anlage, Menge 1, Kleinunternehmer); das Ausstellen bucht sie auf Erlöse aus Anlagenverkäufen und schreibt den Abgang |
| `elager_lieferschein (ID, IDGUID, IDGUIDT, AendDatum, Nummer, Art, Status, Datum, Adr_ID, Kunde_…, Liefer_…, Kosten_ID, Rechnung_ID, Datei, Sha256, Ausgeliefert_Von, Ausgeliefert_Am)` | ab v23: Lieferscheinkopf, `Art` `Lieferung`/`Ruecklieferung`, `Status` `Entwurf`/`ausgeliefert`/`berechnet`/`storniert`; `Rechnung_ID` genau dann gesetzt, wenn `berechnet` |
| `elager_lieferscheinpos (ID, IDGUID, IDGUIDT, AendDatum, Lieferschein_ID, Nr, Art, Bezeichnung, Menge, Einheit, BauteilVariante_ID, BauteilKiste_ID, ProjektEinzel_ID, Bewegung_GUID, Preis)` | ab v23: Lieferscheinpositionen, `Art` `Geraet`/`Bauteil`/`Arbeitszeit`/`Freitext` |
| `elager_bestellung (ID, IDGUID, IDGUIDT, AendDatum, Nummer, Status, Datum, Adr_ID, Lieferant_Name, Kunde_Nr, Bemerkung, Summe, Datei, Sha256, Erstellt_Von, Versendet_Von, Versendet_Am)` | ab v27: Bestellung an einen Lieferanten (Beleg über offene `bestellen`-Zeilen eines Lieferanten), `Nummer` `BE<Jahr>-<NNNN>` aus `elager_nummernkreis` (Art `Bestellung`, eindeutig, schon im Entwurf vergeben), `Status` `Entwurf`/`versendet`/`storniert`. Ab `versendet` gesperrt (Trigger, auch für direktes SQL), `Datei`/`Sha256` Pflicht; Löschen nie (storniert statt gelöscht, Nummern lückenlos). PDF unter `bestellungen/<Jahr>/<Nummer>.pdf` im Rechnungsordner |
| `elager_bestellungpos (ID, IDGUID, IDGUIDT, AendDatum, Bestellung_ID, Nr, Bestellen_ID, Bezeichnung, Beschreibung, ArtikelNr, Menge, VPE, Einheit, Einzelpreis, Rabatt, Gesamt)` | ab v27: Positionen einer Bestellung, `Bestellen_ID` = `bestellen.ID`; beim Versand Schnappschuss der Zeilen. Gesperrt wie der Kopf |
| `elager_bestellung_versand (ID, Bestellung_ID, Zeit, An, Bcc, Absender, Betreff, Message_ID, Benutzer, Ok, Fehler)` | ab v27: Versandprotokoll der Bestellungen, nur anhängen (Trigger gegen UPDATE/DELETE), auch Fehlversuche. `elager_firma` bekommt `Mail_Betreff_Bestellung`, `Mail_Text_Bestellung` |
| `elager_angebot (ID, IDGUID, IDGUIDT, AendDatum, Kosten_ID, Bezeichnung, Status, Nummer, Stamm_Nummer, Fassung, Vorgaenger_ID, Datum, Gueltig_Bis, Adr_ID, Projekt_ID, Kunde_…, Einleitung, Schluss, Kleinunternehmer, Firma_ID, Summe_Netto, Summe_USt, Summe_Brutto, Datei, Sha256, Erstellt_Von, Abgeschlossen_Von, Abgeschlossen_Am, Status_Am)` | ab v31: ElagER-Teil eines Angebots, 1:1 zu EleLas `kosten` (`Kosten_ID` eindeutig, = öffentliche Angebots-ID). `Status` `Entwurf`/`offen`/`angenommen`/`abgelehnt` (abgelaufen wird aus `Gueltig_Bis` abgeleitet). `Nummer` `AN<Jahr>-<NNNN>` aus `elager_nummernkreis` (Art `Angebot`), eine neue Fassung `<Stamm_Nummer>-<Fassung>`. Ab `offen` gesperrt (Trigger): nur `Status`/`Status_Am`, nie zurück zu `Entwurf`, kein Löschen; `Datei`/`Sha256` Pflicht. PDF unter `angebote/<Jahr>/<Nummer>.pdf` im Rechnungsordner. `Bezeichnung`: Titel, beim Abschließen aus `kosten.Bezeichnung` festgehalten (abgeschlossene Angebote zeigen ihn, Entwürfe `kosten.Bezeichnung`); `kosten` wird per LEFT JOIN gelesen. Eindeutig: `Kosten_ID`, `Nummer`, (`Stamm_Nummer`, `Fassung`). In `kosten` schreibt ElagER nur `Bezeichnung`, `Adr_ID`, `Projekt_ID`, `DAngebot`, `DGueltig`, `GPreis` (netto) |
| `elager_angebotpos (ID, IDGUID, IDGUIDT, AendDatum, Angebot_ID, Kostenpos_ID, Nr, Bezeichnung, Beschreibung, Menge, Einheit, Einzelpreis, USt_Kategorie, USt_Stufe, USt_Satz, UstSatz_ID, Netto, BauteilVariante_ID, ProjektPos_ID)` | ab v31: Positionen; Spiegel in EleLas `kostenpos` (`Kosten_ID`, `Projekt_ID`, `ProjektPos_ID`, `BauteilVariante_ID`, `Nr`, `Bezeichnung` auf 100 Zeichen, `Beschreibung`, `Menge`, `VPreis`, `VPSum`). Gesperrt wie der Kopf |
| `elager_angebot_versand (ID, Angebot_ID, Zeit, An, Bcc, Absender, Betreff, Message_ID, Benutzer, Ok, Fehler)` | ab v31: Versandprotokoll der Angebote, nur anhängen |
| `elager_angebot_vorgabe (ID, IDGUID, IDGUIDT, AendDatum, Gueltig_Tage, Einleitung, Schluss, Mail_Betreff, Mail_Text)` | ab v31: Vorgaben neuer Angebote (eine Zeile), Einstellungen → Betrieb → Angebote |
| `elager_buchung (ID, IDGUID, IDGUIDT, AendDatum, Buchungsnr, Belegdatum, Erfasst_Am, Erfasst_Von, Soll_Konto, Haben_Konto, Kontenrahmen, Betrag, Waehrung, Buchungsfall, Belegart, Belegnr, Rechnung_ID, Eingangsbeleg_ID, Adr_ID, Bankkonto_ID, Gegen_Bankkonto_ID, Storno_Von_ID, Text, Periode, Projekt_ID)` | ab v32 (`Eingangsbeleg_ID` ab v35, `Projekt_ID` ab v38 für manuelle Buchungen): Buchungsjournal, eine Zeile = eine Buchung (Soll an Haben, `Betrag` > 0). `Buchungsnr` `BU<Jahr>-<NNNNNN>` aus `elager_nummernkreis` (Art `Buchung`, lückenlos, in derselben Transaktion), `Periode` = `JJJJ-MM` des Belegdatums. Automatisch beim Ausstellen (Forderungen an Erlöse bzw. Erlöse + Umsatzsteuer je Satz), bei Zahlungen (Bank/Kasse, Skonto, Bankgebühr; im Kontenrahmen der Ausstellung), beim Storno (Gegenbuchung der Ausstellungsbuchungen mit `Storno_Von_ID`, eindeutig) und beim Zahlungsstorno (`Belegart` `Zahlungsstorno`, alle Buchungen einer Zahlung). Sperr-Trigger `elager_buchung_lock_*`: kein UPDATE (nur das Stempeln), kein DELETE (damit auch kein REPLACE), INSERT nur mit freier Nummer und ID und nicht für eine schon stornierte Buchung (deckt SQLites `INSERT OR REPLACE` auf jedem eindeutigen Schlüssel ab), `Betrag` > 0, passender `Periode`, nicht in festgeschriebene Perioden; eine Gegenbuchung muss die stornierte Buchung spiegeln |
| `elager_periode (ID, IDGUID, IDGUIDT, AendDatum, Periode, Festgeschrieben_Am, Festgeschrieben_Von)` | ab v32: festgeschriebene Monate (`JJJJ-MM`, eindeutig); eine Zeile ist endgültig (kein Ändern, kein Löschen). Ab v38 nur lückenlos vorwärts (Folgemonat der letzten Festschreibung, nur abgelaufene Monate; die erste nicht nach einem Monat mit Buchungen), Buchungen mit Datum im festgeschriebenen Monat oder davor verweigert; Oberfläche unter Verkauf → Buchhaltung → Perioden; PostgreSQL verweigert zusätzlich `TRUNCATE` beider Tabellen |
| `elager_konto (ID, IDGUID, IDGUIDT, AendDatum, Kontenrahmen, Konto, Bezeichnung, Typ, Klasse, EUER_Zeile, Quelle, Aktiv, StB_Pruefen, Vorlage_Stand, Vorlage_Bezeichnung, Vorlage_Typ, Vorlage_EUER_Zeile, Vorlage_Pruefen)` | ab v38: vollständiger Kontenrahmen (SKR03/SKR04 in einer Tabelle), eindeutig je `Kontenrahmen`+`Konto`; `Typ` `aktiv`/`passiv`/`ertrag`/`aufwand`, `EUER_Zeile` = Bezeichnung der Zeile der Anlage EÜR (ohne Nummer), `Quelle` `elager`/`gnucash`/`scka`/`zuordnung`. Aus `data/kontenrahmen/*_konten.csv` bei jedem Einrichten/Upgrade ergänzt, vorhandene Zeilen nie geändert. Ab v48 (Kontenrahmen-Verwaltung): `Bezeichnung`, `Typ`, `EUER_Zeile` änderbar; `Quelle` auch `eigen` (vom Nutzer angelegt, löschbar solange nie bebucht); `Aktiv` (`SMALLINT`, 1/0, deaktiviert = für neue Buchungen und Zuordnungen gesperrt, bleibt in Auswertungen); `StB_Pruefen` (1 = „Steuerberater prüft“, vorher Zusatz in der Bezeichnung, einmal verschoben, Marke `konto_pruefen_v48`); `Vorlage_*` = zuletzt übernommener Stand der Vorlage für den Abgleich (`Vorlage_Stand` 1 = bekannt). Zeitstempel- und Audit-Trigger wie v38 |
| `elager_projekt_mail (ID, IDGUID, IDGUIDT, AendDatum, Projekt_ID, Projekt_GUID, Aktiv, Ordner, Postfach, Konto, Status, Fehler, Geprueft)` | ab v33: Mailordner je Projekt, höchstens eine Zeile je Projekt (`Projekt_ID` eindeutig, `Projekt_GUID` = IDGUID des Projekts). `Aktiv` ist der Schalter „Mail“ (ohne Zeile: aus). `Ordner` ist der angezeigte Ordnername (`Projekte/<Name>`), `Postfach` der Name auf dem Server (Trennzeichen des Servers, modifiziertes UTF-7), `Konto` das Mailkonto (Kurzname); `Status` (`ok`, `fehler`, `kein_konto`), `Fehler` und `Geprueft` zeigen den letzten Ordnerschritt. Keine Trigger, bleibt bei `db uninstall` |
| `elager_mail_ablage (ID, IDGUID, IDGUIDT, AendDatum, Projekt_ID, Art, Message_ID, Bezug, Beleg, Beleg_ID, Betreff, Von, Zeit, Status, Fehler)` | ab v33: was ElagER in Projektordner abgelegt hat: `Art` `gesendet` (Kopie einer versendeten Rechnung, eines Angebots oder einer Bestellung, `Beleg`/`Beleg_ID`) oder `antwort` (aus dem Posteingang verschobene Antwort, `Bezug` = Message-ID der beantworteten Mail). Eindeutig je (`Art`, `Message_ID`, `Projekt_ID`): eine Antwort wird höchstens einmal verschoben. Keine Trigger, bleibt bei `db uninstall` |
| `elager_mail_link (ID, IDGUID, IDGUIDT, AendDatum, Konto_ID, Konto, Ordner, Uid, Uidvalidity, Message_ID, Betreff, Absender, Datum, Ziel_Art, Ziel_ID, Erstellt_Von)` | ab v34: Zuordnung einer Mail (über ihre Message-ID, dazu Konto, Ordner, UID und UIDVALIDITY zum Wiederfinden) zu einem Projekt, einer Rechnung oder einer Bestellung (`Ziel_Art` `projekt`/`rechnung`/`bestellung`, `Ziel_ID`); eindeutig je Konto, Message-ID und Ziel. Die Mail selbst bleibt auf dem Mailserver. Mit v34 bekommt die Rolle `admin` einmalig das Recht `mail` (Marker `rolle_admin_mail_v34` in `elager_meta`) |
| `elager_eingangsbeleg (ID, IDGUID, IDGUIDT, AendDatum, Belegnr, Status, Adr_ID, Lieferant_Name, Lieferant_Anschrift, Lieferant_UStIdNr, Lieferant_IBAN, Fremd_Belegnr, Belegdatum, Eingang_Am, Faellig, Waehrung, Brutto, Netto_19, USt_19, Netto_7, USt_7, Netto_0, Buchungsfall, Text, Zahlungsart, Bezahlt_Am, Zahlungskonto_ID, Bestellung_ID, Projekt_ID, Datei, Datei_Name, Datei_Typ, Datei_SHA256, Format, Quelle, Message_ID, Mail_Key, Anhang_Nr, Mailkonto_ID, Postfach, Bemerkung, Erfasst_Von, Freigegeben_Am, Freigegeben_Von, Belegtyp, Zuordnung, Zahlung_Privat, Art, Positionen, Bezug_ID)` | ab v35: Eingangsbelege (Lieferantenrechnungen, Quittungen). `Belegnr` `EB<Jahr>-<NNNN>` aus `elager_nummernkreis` (Art `Eingangsbeleg`, lückenlos, Jahr = Eingangsdatum), `Status` `neu` → `freigegeben` → `storniert` oder `neu` → `verworfen`; `Datei` als BLOB (`BYTEA`/`LONGBLOB`) mit SHA-256, `Quelle` `manuell` oder `imap` (`Mail_Key` = SHA-256 der Message-ID; eindeutig je `Mail_Key`, `Anhang_Nr` und `Datei_SHA256`), `Belegtyp` = Typcode der E-Rechnung (380, 381 …), `Zuordnung` = wie der Lieferant gefunden wurde (`ustid`, `iban`, `name`, `manuell`). Sperr-Trigger `elager_eingangsbeleg_lock_*`: neu nur mit Status `neu`, Datei und Herkunft ab der Erfassung fest, `neu` → `freigegeben` nur mit Buchung des Belegs, `neu` → `storniert` nie, ab `freigegeben` jede Spalte gesperrt (nur noch → `storniert`), kein DELETE (damit kein REPLACE), PostgreSQL ohne TRUNCATE. Gebucht wird erst bei der Freigabe (`elager_buchung.Eingangsbeleg_ID`). Ab v37: `Zahlung_Privat` = 1 privat bezahlt (Privateinlage, `Zahlungsart` dann NULL), `Art` `eigenbeleg`/`einlagebeleg` mit `Positionen` (JSON), beide ab der Erfassung fest. Ab v39: `Bezug_ID` = ursprünglicher Eingangsbeleg einer Lieferantengutschrift (`Belegtyp` 381; freigegeben, selber Lieferant, keine Gutschrift), ab der Freigabe gesperrt |
| `elager_eingangsbeleg_anhang (ID, IDGUID, IDGUIDT, AendDatum, Eingangsbeleg_ID, Nr, Datei, Datei_Name, Datei_Typ, Datei_SHA256, Erfasst_Von, Nachweis_Nr, Groesse, Erfasst_Am, Bemerkung, Ungueltig_Am, Ungueltig_Von, Ungueltig_Grund)` | ab v37: weitere Dateien eines Eingangsbelegs (private Kaufbelege eines Einlagebelegs), eindeutig je `Eingangsbeleg_ID`+`Nr`; ab v53 nachgereichte Nachweise (`Nachweis_Nr` N1, N2 … je Beleg, eindeutig je `Eingangsbeleg_ID`+`Nachweis_Nr`; NULL = gewöhnlicher Anhang) mit Größe, Zeitpunkt, Bemerkung und Ungültig-Vermerk. Trigger `elager_eingangsbeleg_anhang_lock_*`: INSERT eines Anhangs nur zu einem Beleg mit Status `neu`, eines Nachweises auch zu `freigegeben`, nie mit Vermerk; kein UPDATE der Inhalte außer dem einmaligen Ungültig-Vermerk eines Nachweises (Zeitpunkt und Grund Pflicht), kein DELETE (PostgreSQL ohne TRUNCATE) |
| `elager_kreditor (ID, IDGUID, IDGUIDT, AendDatum, Adr_ID, Kreditor_Nr, Vergeben_Am, Vergeben_Von)` | ab v35: Kreditorennummer einer Adresse (70000–99999, eindeutig je Adresse und Nummer), vergeben beim ersten Eingangsbeleg; weder änderbar noch löschbar |
| `elager_datev (ID, IDGUID, IDGUIDT, AendDatum, Schluessel, Beraternummer, Mandantennummer, Sachkontenlaenge, WJ_Beginn_Monat)` | ab v40: Einstellungen des DATEV-Exports, genau eine Zeile (`Schluessel` = `datev`, eindeutig); Beraternummer und Mandantennummer trägt der Nutzer ein (ohne sie kein Export), `Sachkontenlaenge` Vorgabe 4 (4–8), `WJ_Beginn_Monat` Vorgabe 1. Nicht versioniert wie `elager_firma` (steht auf keinem Beleg); Bereiche prüft Rust |
| `elager_kontoauszug (ID, IDGUID, IDGUIDT, AendDatum, Format, Konto, Bankkonto_ID, Datei, Datei_Name, Datei_SHA256, Auszug_IBAN, Auszug_Nr, Von, Bis, Waehrung, Anfangssaldo, Endsaldo, Endsaldo_Datum, Zeilen, Neu, Hinweise, Importiert_Von, Importiert_Am)` | ab v41: importierte Kontoauszüge (Bankabgleich J4): `Format` `camt.053`/`camt.052`/`mt940`/`paypal`, `Konto` = Zahlungskonto `bank`/`paypal`, `Bankkonto_ID` = eigenes Bankkonto (`elager_bankkonto`), die Datei unverändert als BLOB mit SHA-256 (eindeutig: dieselbe Datei nie zweimal), IBAN bzw. BLZ/Konto laut Datei, Zeitraum, Anfangs- und Endsaldo, Zahl der Umsätze in der Datei (`Zeilen`) und der neu übernommenen (`Neu`). Trigger verbieten UPDATE und DELETE (GoBD) |
| `elager_bankumsatz (ID, IDGUID, IDGUIDT, AendDatum, Auszug_ID, Konto, Bankkonto_ID, Format, Buchungstag, Valuta, Betrag, Waehrung, Gegen_Name, Gegen_IBAN, Gegen_BIC, Verwendungszweck, Buchungstext, Referenz, End_To_End_ID, Saldo_Nach, Dedupe_Key, Status, Buchung_ID, Rechnung_ID, Eingangsbeleg_ID, Vorlage, Grund, Erledigt_Am, Erledigt_Von)` | ab v41: Umsätze der Kontoauszüge, `Betrag` mit Vorzeichen (Eingang positiv, nie 0), `Dedupe_Key` eindeutig (SHA-256 aus Zahlungskonto, Bankkonto, Bank-Referenz, Tag, Betrag und laufender Nummer gleicher Umsätze der Datei, ohne Referenz aus Tag, Betrag, Gegen-IBAN, Zweck und laufender Nummer – überlappende Auszüge legen keinen Umsatz doppelt an). `Buchung_ID`, `Rechnung_ID`, `Eingangsbeleg_ID`, `Vorlage` nennen den ersten Teil (`elager_bankumsatz_teil`). `Status` `offen`/`zugeordnet`/`ignoriert`; `zugeordnet` nur mit `Buchung_ID` einer vorhandenen Journalbuchung (bestätigte Zahlung oder Vorlagenbuchung), `ignoriert` nur mit `Grund`. Neue Zeilen nur `offen`; änderbar sind nur Status und Zuordnung, die Bankdaten nicht; kein DELETE |
| `elager_bankumsatz_teil (ID, IDGUID, IDGUIDT, AendDatum, Umsatz_ID, Nr, Art, Buchung_ID, Rechnung_ID, Eingangsbeleg_ID, Vorlage, Betrag, Fremdbuchung, Erfasst_Am, Erfasst_Von, Geloest_Am, Geloest_Von)` | ab v41: die Buchungen, mit denen ein Umsatz erledigt ist (Sammelzahlung: mehrere Teile): `Art` `rechnung`/`eingangsbeleg`/`vorlage`, `Buchung_ID` = Kopfbuchung des Teils (muss existieren), `Betrag` > 0 ohne Vorzeichen (Summe = Umsatz), `Fremdbuchung` 1 = nur mit einem vom anderen eigenen Konto aus gebuchten Geldtransit verknüpft (Lösen storniert ihn nicht). Lösen setzt `Geloest_Am`/`Geloest_Von` einmal; sonst kein UPDATE, kein DELETE. Mit v41 kommt der Buchungsfall `saldenvortrag` (SKR03/SKR04 9000, Eröffnungsbuchung) einmalig in `elager_konto_zuordnung` (Marker `konto_cases_v41`); das Sachkonto eines weiteren eigenen Bankkontos steht dort als Buchungsfall `bank_<ID>` (ohne Zeile gilt `bank`) |
| `elager_eingang_mail (ID, IDGUID, IDGUIDT, AendDatum, Message_ID, Mail_Key, Inhalt_SHA256, Konto_ID, Konto, Ordner, Betreff, Von, Belege, Ziel, Projekt_ID, Status, Fehler, Zeit)` | ab v35: je per IMAP abgerufener Eingangsrechnung (eindeutig je `Mail_Key` = SHA-256 der Message-ID und `Inhalt_SHA256` = SHA-256 der übernommenen Anhänge bzw. der Mail): wie viele Belege, wohin die Mail verschoben wurde, `Status` `offen`/`kopiert`/`ok`/`fehler` (eine Kopie wird nie zweimal angelegt; `fehler` = kein Beleg erfasst, Mail bleibt im Posteingang, bis der Nutzer „Erneut abrufen“ wählt). Auf MariaDB wird die Version nur erhöht, wenn die eindeutigen Indizes wirklich angelegt sind. Mit v35 kommen die Buchungsfälle `paypal`, `verbindlichkeiten`, `wareneingang`, `werkzeug`, `gwg`, `buerobedarf`, `porto`, `software`, `fremdleistung`, `vorsteuer_19`, `vorsteuer_7` einmalig in `elager_konto_zuordnung` (Marker `konto_cases_v35`) |
| `elager_beleg_entwurf (ID, IDGUID, IDGUIDT, AendDatum, Beleg, Beleg_ID, Art, Token, Zeit, Konto_ID, Konto, Ordner, An, Bcc, Absender, Betreff, Message_ID, Benutzer, Datum, Datei, Sha256, Stand, Versendet, Versand_Message_ID)` | ab v36: eine Belegmail (`Beleg` `rechnung`/`angebot`/`bestellung`, `Beleg_ID`, bei Rechnungen `Art` `Rechnung`/`Erinnerung`), die der Versanddialog als Entwurf in den Entwürfe-Ordner des Absenderkontos gelegt hat. `Token` (eindeutig, zufällig) steht in der Kopfzeile `X-ElageR-Beleg` des Entwurfs; sendet die Mail-App ihn, schreibt ElagER das Versandprotokoll des Belegs und setzt `Versendet`/`Versand_Message_ID`. Bei einer Bestellung im Entwurf: `Datum`, `Datei`, `Sha256` des mit dem Entwurf gespeicherten PDFs und `Stand` (Fingerabdruck der Positionen). Ebenfalls ab v36: `elager_mailkonto.Signatur` (Text mit Platzhaltern des Betriebs) |
| `elager_projekt_lagerort (ID, IDGUID, IDGUIDT, AendDatum, Projekt_ID, Projekt_GUID, Fach)` | ab v46: Fach der Projektkiste eines Projekts (die Kiste selbst steht in EleLas `projekt.Kiste_ID`, das Fach hat EleLa nicht), eine Zeile je Projekt (eindeutiger Index auf `Projekt_ID`); gilt nur, solange `Projekt_GUID` = `projekt.IDGUID`. `Fach` höchstens 40 Zeichen wie `bauteilkiste.Lagernr`. Zeitstempel- und Audit-Trigger wie die Verkaufstabellen; `db uninstall` entfernt die Trigger, die Tabelle bleibt (auch mit `--purge`) |
| `elager_anlage (ID, IDGUID, IDGUIDT, AendDatum, Bezeichnung, Anschaffungsdatum, Buchungsdatum, Anschaffungskosten, Eingangsbeleg_ID, Kontenrahmen, Konto, AfA_Methode, Nutzungsdauer_Monate, Status, Abgang_Am)` | ab v47: Anlagenverzeichnis. Eine Zeile je Eingangsbeleg mit Buchungsfall `anlage` (eindeutiger Index auf `Eingangsbeleg_ID`), geschrieben in der Transaktion der Freigabe: `Anschaffungsdatum` = Belegdatum, `Buchungsdatum` = Journaldatum der Anlagebuchung (Zahlungstag bzw. erster offener Monat; das AfA-Jahr folgt ihm), `Anschaffungskosten` = gebuchter Betrag (`DECIMAL(15,2)`, > 0; Kleinunternehmer brutto), `Konto` = bebuchtes Anlagekonto im `Kontenrahmen`, `AfA_Methode` `digital_1j` (digitales Wirtschaftsgut, Nutzungsdauer 1 Jahr; ohne CHECK, weitere Methoden folgen), `Nutzungsdauer_Monate` > 0, `Status` `aktiv`/`storniert` (Beleg storniert)/`abgegangen` (ab v51 mit `Abgang_Am`, siehe `elager_anlage_abgang`; der Storno des Abgangs setzt `aktiv` zurück). Der Restbuchwert wird nicht gespeichert (Anschaffungskosten minus nicht stornierte AfA). Zeitstempel- und Audit-Trigger wie die Verkaufstabellen; `db uninstall` entfernt die Trigger, die Tabelle bleibt |
| `elager_anlage_afa (ID, IDGUID, IDGUIDT, AendDatum, Anlage_ID, Jahr, Betrag, Buchung_ID)` | ab v47: je AfA-Buchung (`elager_buchung.ID`, eindeutig) Anlage, Geschäftsjahr und Betrag (> 0) – die Marke, die „AfA buchen“ je Anlage und Jahr nur einmal buchen lässt; eine im Journal stornierte Buchung zählt nicht mehr. Index auf (`Anlage_ID`, `Jahr`). Trigger wie `elager_anlage` |
| `elager_anlage_abgang (ID, IDGUID, IDGUIDT, AendDatum, Anlage_ID, Art, Am, Betrag, Entschaedigung, Restbuchwert, Grund, Konto, Bankkonto_ID, Rechnung_ID, Rechnungpos_ID, Belegnr, Abgang_Buchung_ID, Gegen_Buchung_ID, AfA_Buchung_ID, Datei, Datei_Name, Datei_Typ, Datei_SHA256, Erfasst_Am, Erfasst_Von, Storno_Am, Storno_Von)` | ab v51: Abgang einer Anlage. `Art` `verkauf`/`verschrottung`/`verlust` (Verlust/Defekt, außerplanmäßige Abschreibung; `Grund` Pflicht)/`entnahme` (CHECK); `Betrag` = Erlös bzw. Teilwert, `Entschaedigung` = Versicherung bei Verlust (beide ≥ 0), `Restbuchwert` = ausgebuchter Wert; `Konto` `bank`/`kasse`/`paypal`/`forderung` (Verkauf per Rechnung, mit `Rechnung_ID`/`Rechnungpos_ID`); die Journalzeilen der Ausbuchung (`Abgang_Buchung_ID`), der Gegenseite (`Gegen_Buchung_ID`: Erlös, Entnahme, Entschädigung) und der mitgebuchten AfA (`AfA_Buchung_ID`); optional der Beleg als BLOB mit SHA-256. Indizes auf `Anlage_ID`, `Rechnung_ID`, `Abgang_Buchung_ID`, `Gegen_Buchung_ID`. Sperr-Trigger: nur `Storno_Am`/`Storno_Von` einmal setzbar, kein Löschen |
| `elager_inventur_export (ID, IDGUID, IDGUIDT, AendDatum, Zeit, Benutzer, Format, Dateiname, Groesse, Sha256, Umfang, Plaetze, Wert)` | ab v52: Protokoll der Inventurlisten-Downloads (`csv`, `xlsx`, `pdf`, `json`): `Zeit` = Stichtag der Liste, `Sha256` der ausgelieferten Datei, `Umfang` = Kisten und Filter im Wortlaut (höchstens 250 Zeichen), `Wert` = Lagerwert der Liste. Index auf `Zeit`. Zeitstempel- und Audit-Trigger wie die Verkaufstabellen; Sperr-Trigger: kein Ändern, kein Löschen; `db uninstall` entfernt die Zeitstempel-/Audit-Trigger, die Tabelle bleibt (auch mit `--purge`) |
| `elager_vorkasse (ID, IDGUID, IDGUIDT, AendDatum, Adr_ID, Lieferant_Auftrag, Bestellung_ID, Bestellen_ID, Eingangsbeleg_ID, Am, Betrag, Konto, Bankkonto_ID, Kontenrahmen, Anlage, Buchung_ID, Gebuehr_ID, Storno_ID, Text, Erfasst_Am, Erfasst_Von)` | ab v49: Vorkasse an Lieferanten (geleistete Anzahlung, Buchungsfall `anzahlung`, SKR03 1510 / SKR04 1180): Lieferant, Bezug (Auftragsnummer des Lieferanten, Bestellschein, EleLa-Bestellposition oder ein noch nicht freigegebener Eingangsbeleg – die Zuordnung endet mit dessen Freigabe), Tag, Betrag (> 0), Zahlungskonto `bank`/`kasse`/`paypal`/`privat`, `Anlage` (für Anlagevermögen: keine Ausgabe in der EÜR) und die Journalzeilen: Zahlung (`Buchung_ID`, eindeutig), Gebühr und Storno. Status offen/teilweise/verrechnet/storniert wird aus den Verrechnungen abgeleitet. Sperr-Trigger: nur Zuordnung und Storno änderbar, stornierte Zeile gar nicht, kein Löschen; neue Zeile nur mit ihrer Buchung. |
| `elager_vorkasse_verrechnung (ID, IDGUID, IDGUIDT, AendDatum, Vorkasse_ID, Eingangsbeleg_ID, Buchung_ID, Betrag, Storno_ID, Erfasst_Am, Erfasst_Von)` | ab v49: je Verwendung einer Vorkasse durch einen freigegebenen Beleg die Umbuchung *Verbindlichkeiten an Geleistete Anzahlungen* (`Buchung_ID`, eindeutig) und ihr Betrag (ein Beleg nimmt höchstens seinen Bruttobetrag, der Rest der Vorkasse bleibt offen); `Storno_ID`: die Verrechnung ist zurückgenommen (Beleg storniert, Verrechnung oder Vorkasse storniert). Sperr-Trigger: nur `Storno_ID` einmal eintragbar, kein Löschen; neue Zeile nur mit Buchung und nicht stornierter Vorkasse. Marker `konto_cases_v49`, `konto_names_v49` in `elager_meta` (`docs/BUCHHALTUNG.md`, „Vorkasse und Zahlstatus“) |
| `elager_kundenab (ID, IDGUID, IDGUIDT, AendDatum, Bezeichnung, Status, Nummer, Datum, Angebot_ID, Adr_ID, Projekt_ID, Kunde_…, Kunde_Nr, Kunde_Bestellnr, Kunde_Bestelldatum, Liefertermin, Anzahlung_Art, Anzahlung_Wert, Anzahlung_Betrag, Fertigung_Menge, Einleitung, Schluss, Kleinunternehmer, Firma_ID, Summe_Netto, Summe_USt, Summe_Brutto, Datei, Sha256, Bearbeiter_ID, Bearbeiter, Bearbeiter_Name, Bearbeiter_Funktion, Bearbeiter_Telefon, Bearbeiter_Email, Erstellt_Von, Abgeschlossen_Von, Abgeschlossen_Am, Status_Am, Storno_Grund)` | ab v50: Auftragsbestätigung **an einen Kunden** (nicht die von Lieferanten, `elager_ab`). `Status` `Entwurf`/`bestaetigt`/`berechnet`/`storniert` („versendet“ folgt aus dem Versandprotokoll). `Nummer` `AB<Jahr>-<NNNN>` aus `elager_nummernkreis` (Art `Auftragsbestätigung`). `Angebot_ID` = `kosten.ID` des Angebots (Vergleich der Positionen, Bezug im PDF). `Anzahlung_Art` `betrag`/`prozent` mit `Anzahlung_Wert`, `Anzahlung_Betrag` brutto beim Bestätigen festgehalten. `Fertigung_Menge`: Geräte aus der Stückliste des Projekts (Materialbedarf). Sachbearbeiter als Schnappschuss in `Bearbeiter_*` (nicht in `elager_beleg_bearbeiter`). Ab `bestaetigt` gesperrt (Trigger): nur `Status`, `Status_Am`, `Storno_Grund`; nie zurück zu `Entwurf`, `storniert` endgültig, kein Löschen; `Nummer`/`Datei`/`Sha256` Pflicht. PDF unter `auftragsbestaetigungen/<Jahr>/<Nummer>.pdf` im Rechnungsordner. Bucht nichts |
| `elager_kundenabpos (ID, IDGUID, IDGUIDT, AendDatum, KundenAB_ID, Nr, Bezeichnung, Beschreibung, Menge, Einheit, Einzelpreis, USt_Kategorie, USt_Stufe, USt_Satz, UstSatz_ID, Netto, BauteilVariante_ID, ProjektPos_ID, Angebotpos_ID, Liefertermin)` | ab v50: Positionen; `Angebotpos_ID` = `elager_angebotpos.ID` der übernommenen Angebotsposition (Abweichungen Menge/Preis/Artikel/neu/entfallen werden beim Lesen verglichen, nicht gespeichert), `Liefertermin` je Position. Gesperrt wie der Kopf |
| `elager_kundenab_versand (ID, KundenAB_ID, Zeit, An, Bcc, Absender, Betreff, Message_ID, Benutzer, Ok, Fehler, Konto)` | ab v50: Versandprotokoll, nur anhängen |
| `elager_kundenab_vorgabe (ID, IDGUID, IDGUIDT, AendDatum, Einleitung, Schluss, Mail_Betreff, Mail_Text)` | ab v50: Vorgaben (eine Zeile), Einstellungen → Betrieb → Auftragsbestätigungen |
| `elager_kundenab_reservierung (ID, IDGUID, IDGUIDT, AendDatum, KundenAB_ID, BauteilVariante_ID, Menge, Quelle, Status, Erstellt_Am, Aufgeloest_Am, Grund)` | ab v50: Materialanspruch einer bestätigten AB je Variante (`Quelle` `position`/`stueckliste`, Menge in Stück). Keine Lagerbuchung, EleLas `bauteilkiste.MengeRes` bleibt unberührt; verfügbar = Bestand − frühere offene Ansprüche (Reihenfolge nach `ID`). Offen = Menge − Entnahmen für das Projekt der AB seit `Erstellt_Am` (netto aus `bauteilbewegung.PMMenge` mit `Projekt_ID`, auf die Ansprüche des Projekts der Reihe nach verteilt; berechnet, nicht gespeichert). `Status` nur `aktiv` → `aufgeloest` (`Grund` `berechnet`, `storniert`, `manuell`), sonst unveränderlich, kein Löschen |
| `elager_kundenab_rechnung (ID, IDGUID, IDGUIDT, AendDatum, KundenAB_ID, Rechnung_ID)` | ab v50: Rechnung aus einer AB (`Rechnung_ID` eindeutig); trägt den Bezug „Auftragsbestätigung AB…“ im Rechnungs-PDF. Wird der Rechnungsentwurf gelöscht, entfällt die Zeile und die AB ist wieder `bestaetigt` |
| Sperr-Trigger `elager_rechnung_lock_*`, `elager_rechnungpos_lock_*`, `elager_lieferschein_lock_*`, `elager_lieferscheinpos_lock_*`, `elager_ust_satz_lock_*`, `elager_nummernkreis_lock_*` | ab v23, BEFORE INSERT/UPDATE/DELETE, gelten auch für direktes SQL: Eine Rechnung mit `Status` ≠ `Entwurf` ist nicht löschbar; änderbar sind nur `Status` (ausgestellt → bezahlt/storniert, bezahlt → storniert, ab v32 bezahlt → ausgestellt nach einem Zahlungsstorno) und, solange ausgestellt oder bezahlt, `Bezahlt_Am`/`Bezahlt_Betrag`. Ein Lieferschein mit `Status` ≠ `Entwurf` ist nicht löschbar; erlaubt sind nur ausgeliefert → berechnet (mit `Rechnung_ID` einer bestehenden Rechnung im Entwurf oder ausgestellt), ausgeliefert → storniert und berechnet → ausgeliefert (solange die Rechnung storniert, Entwurf oder gelöscht ist). Positionen eines solchen Belegs sind weder einfüg-, änder- noch löschbar; der Kopf wird dabei mit Lesesperre gelesen (PostgreSQL `FOR SHARE`, MySQL/MariaDB `LOCK IN SHARE MODE`). Neue Belege beginnen als Entwurf, ein Entwurf mit Positionen ist nicht löschbar. Kein INSERT/UPDATE darf ID oder Nummer eines gesperrten Belegs (bzw. die ID einer gesperrten Position, eines USt-Satzes oder eines Nummernkreises) übernehmen – sonst löschte SQLites `INSERT OR REPLACE`/`UPDATE OR REPLACE` die Zeile ohne DELETE-Trigger. Ein benutzter Nummernkreis (`Letzte_Nr` > 0) wird nie kleiner, behält Art, Jahr und ID und ist nicht löschbar; Rechnung und Gutschrift haben im selben Jahr verschiedene Präfixe. MySQL/MariaDB: die Trigger vergleichen byteweise (Groß-/Kleinschreibung, Akzente und Leerzeichen am Ende zählen als Änderung); nötig sind MySQL ≥ 8.0.16 bzw. MariaDB ≥ 10.2.3 (CHECK, mehrere Trigger je Ereignis). SQLite: `Gueltig_Ab`/`Gueltig_Bis` müssen echte Daten sein (`CHECK (x = date(x))`). Bleiben bei `db uninstall` (auch `--purge`) erhalten; nur die Stempel-/Audit-Trigger der Verkaufstabellen werden entfernt |
| Funktion `elager_backup(dir text) RETURNS text` (PostgreSQL), Prozedur `elager_backup(IN dir VARCHAR(500))` (MySQL/MariaDB, `SQL SECURITY INVOKER`) | ab v42: Datensicherung auf dem Datenbankserver nach `dir` (absoluter Pfad, ohne Anführungszeichen, Semikolon, Steuerzeichen, `..`): je Tabelle (alle EleLa-Tabellen und `elager_*` außer `elager_temp`) `<tabelle>.csv` mit Kopfzeile, jedes Feld in Anführungszeichen, `NULL` als leeres Feld ohne Anführungszeichen, Binärwerte als `\x<hex>`, nach Primärschlüssel sortiert; `schema.txt` (Tabellen, Schlüssel, Indizes, Fremdschlüssel, Trigger, Funktionen/Prozeduren, Sequenz- bzw. `AUTO_INCREMENT`-Stände) und als letzte Datei `MANIFEST` (Format, Datenbankart, `ddl_version`, EleLa-Version aus `param` ParNr 1, Zeit, Zeilen je Tabelle, `complete=1`). Ein Stand: PostgreSQL in der Transaktion des Aufrufers (`elager db backup` öffnet `REPEATABLE READ, READ ONLY`; ohne Snapshot-Transaktion sperrt die Funktion die Tabellen `SHARE`), MySQL/MariaDB `START TRANSACTION WITH CONSISTENT SNAPSHOT` (nur InnoDB). Prüfsummen (`SHA256SUMS`) rechnet `elager db backup` danach, wenn der Ordner lokal lesbar ist. PostgreSQL: `REVOKE ALL … FROM PUBLIC`, aufrufen dürfen Eigentümer und wem er es gibt; Schreiben braucht `pg_write_server_files`. PostgreSQL überschreibt zuerst ein altes `MANIFEST` mit `complete=0` (nennt die Tabellen, deren Dateien folgen). MySQL/MariaDB: Rechte des Aufrufers, `FILE` und `secure_file_priv`; überschreibt keine Dateien; bricht ab, wenn eine Zeile länger als `max_allowed_packet` würde (Tabelle und Schlüssel in der Meldung) oder wenn der Aufrufer weniger Routinen/Trigger lesen kann, als die Hilfsprozedur `elager_backup_objects` (`SQL SECURITY DEFINER`, zählt mit den Rechten des Installierenden) meldet. SQLite hat keine Prozedur, dort schreibt `elager db backup` dasselbe Format selbst. `elager db uninstall` entfernt sie |
| Trigger je EleLa-Tabelle mit `ID`, `IDGUID`, `IDGUIDT`, `AendDatum` | Zeitstempel und Benutzer |

**Trigger-Verhalten**

- INSERT: fehlende `IDGUID`, `IDGUIDT`, `AendDatum` werden ergänzt; Audit-Eintrag `I`.
- UPDATE: hat der Schreiber `AendDatum` nicht geändert, setzt der Trigger `AendDatum` und `IDGUIDT` auf jetzt; Audit-Eintrag `U`.
- DELETE: Audit-Eintrag `D` mit der `IDGUID` des gelöschten Satzes.
- Benutzer: von ElagER pro Transaktion gesetzt (PostgreSQL `set_config('elager.user', …, true)`, MySQL `@elager_user`, SQLite `elager_session`). Schreibt ein anderes Programm (z. B. EleLa), steht dort der Datenbankbenutzer bzw. `extern`.
- Versionen: v1 Trigger + Audit, v2 zusätzlich `elager_cad`, v3 `path_hash` und `elager_cad_cleanup`. Eine installierte ältere Version wird beim Start des GUI-Servers (`serve`) unter Upgrade-Marker und Datenbanksperre gehoben (idempotent, nie mit `--readonly`, nicht in `mcp`). Ist die Erweiterung neuer, als das Programm kennt (etwa v3 für ein ElagER, das nur v2 kennt), verweigern `serve`, Standalone-MCP und `db install`/`uninstall` den Start; ein anderswo laufendes Upgrade (Marker) wird abgewartet. v2 → v3 füllt `path_hash` für vorhandene Zeilen. Doppelte Zuordnungen nach dem neuen Schlüssel behalten die älteste Zeile. Zuordnungen zu Varianten, die es nicht mehr gibt, werden einmal entfernt. Die Umstellung selbst wird weder gestempelt noch protokolliert.
- Sperre: PostgreSQL versucht die Advisory-Sperre höchstens 20 s lang (`pg_try_advisory_xact_lock`), DDL-Anweisungen warten höchstens 5 s auf Tabellensperren (`lock_timeout`). MySQL/MariaDB wartet bis zu 10 s auf `GET_LOCK` und gibt die Verbindung danach nicht in den Pool zurück. `serve` bricht die DDL der Aktualisierung nach 60 s ab, entfernt seinen Marker und startet trotzdem.
- `ddl_version` sinkt nie: Eine neu installierte Basis (v1) überschreibt eine höhere Version nicht.
- Stempeln je Tabelle: Hat eine Tabelle den Stempel-Trigger der Erweiterung (`elager_<t>_ai` SQLite, `elager_stamp_<t>` PostgreSQL, `elager_<t>_bi` MySQL), setzt ElagER dort `IDGUID` nicht selbst, das übernimmt der Trigger. `AendDatum` und `IDGUIDT` setzt ElagER immer selbst, mit seiner eigenen Uhr (derselben wie `Datum` einer Buchung): Ein Datenbankserver mit falscher Uhr stempelte sonst ElagERs Zeilen falsch (gesehen: `AendDatum` 2020 neben `Datum` von heute). Die Trigger füllen die Felder nur, wenn ein anderes Programm sie leer lässt. Tabellen ohne Trigger stempelt die Anwendung vollständig, etwa eine Tabelle aus einem späteren EleLa-Update oder alle nach `db uninstall`. Erkannt wird das beim Laden des Schemas.
- PostgreSQL-Zeitzone: Jede Sitzung bekommt die Zeitzone des Servers, wie PostgreSQL sie ohne Client-Vorgabe wählen würde: `ALTER ROLE/DATABASE … SET timezone`, sonst `log_timezone`. Haben Administratoren `log_timezone` und `timezone` unterschiedlich gesetzt, gilt `log_timezone`. Eine `TimeZone` in der Verbindungs-URL (`options=-c TimeZone=…`) hat Vorrang.
- Umsetzung: PostgreSQL mit einer gemeinsamen Funktion `elager_stamp()` (BEFORE) und `elager_audit_fn()` (AFTER); MySQL/MariaDB mit BEFORE- und AFTER-Triggern; SQLite mit AFTER-Triggern (SQLite kann `NEW` nicht ändern).

---

## Offene Punkte

- `bestellen.Status` = 6 (storniert) gegen eine echte Datenbank bestätigen.
- Bedeutung von `bauteilkiste.Status` 1 und 4 sowie `kiste.Status` 5–8 im Detail (EleLa schließt sie vom verfügbaren Bestand aus).
- Bedeutung von `MengeRes` (reserviert) und `MengeV` in `bauteilkiste`.
- MS SQL Server und Firebird sind in ElagER noch nicht angebunden.
