# Entwicklungsplan & Roadmap (ElagER)

ElagER ist eine Werkstatt- und Verkaufsverwaltung für Elektrotechnik auf einer EleLa-kompatiblen Datenbank. Dieses Dokument hält Architektur, Versionslinien und die nächsten Schritte fest. Was schon umgesetzt ist, steht im Detail in [Changelog.md](Changelog.md); einzelne offene Pakete in [BACKLOG.md](BACKLOG.md).

Stand: 18.12.2026, `development` = 0.5.0 (DDL-Version 34).

---

## 1. Architektur

| Bereich | Umsetzung | Anmerkung |
| :--- | :--- | :--- |
| **Server** | Rust, ein Programm `elager` (`tokio`, `axum`) | REST-API, Weboberfläche, MCP-Server, WebDAV (`dav-server`) und Git über HTTP aus einem Prozess. Höchstens ein Prozess je Datenbank und je Port. |
| **Datenbank** | `sqlx` mit SQLite, PostgreSQL und MariaDB | Das EleLa-Schema bleibt unverändert; Erweiterungen liegen in eigenen Tabellen `elager_*`, angelegt und hochgezogen über `src/db/ddl.rs`. |
| **Oberfläche** | Svelte 5 + Vite (`frontend/`) | In das Programm eingebettet (`rust-embed`); Sprachen EN (Standard), DE, FR, ES, PT. |
| **Arbeitsplatz** | `elager-cli` (`src/bin/elager-cli/`) | Anmeldung, Daemon, „In KiCad öffnen“ über Git-Arbeitskopien mit Sperre, Abgleich der eigenen KiCad-Bibliotheken; Linux, Windows, macOS. Ohne Datenbankzugriff. |
| **KI** | MCP-Server (`src/mcp.rs`, 147 Werkzeuge) | Lesen, Suchen, Buchen nach Rückfrage, Kamera, Wissen und Projekt-Wikis; lokales KI-Modell über eine OpenAI-kompatible Schnittstelle für den Kamera-Chat. |
| **Codes** | `rxing`, im Browser als WebAssembly (`crates/scanread-wasm`) | QR-, DataMatrix- und Barcodes von Beuteln und Etiketten. |
| **Dokumente** | Typst (`typst`, `typst-pdf`) | Rechnungen als PDF/A-3 mit ZUGFeRD/CII, Bestellscheine; Schriften werden mitgeliefert. |
| **E-Mail** | `lettre` (SMTP, ohne Angabe lokales Relay), `async-imap` und `mail-parser` (IMAP) | Rechnungen, Zahlungserinnerungen und Bestellungen; Gesendet und Mailordner je Projekt per IMAP; Zugangsdaten nur in der Server-Konfiguration. |
| **Website** | Hugo (`site/`) | Handbuch je Versionslinie, veröffentlicht über GitHub Pages. |

Konventionen: Meldungen an Benutzer auf Deutsch, Kommentare und Bezeichner auf Englisch. Jede Änderung als eigener PR nach `development` mit Eintrag in `Changelog.md`.

---

## 2. Versionslinien

| Linie | Inhalt | Zweig |
| :--- | :--- | :--- |
| **0.3** | Lager: Bauteile, Varianten, Kisten und Fächer, Buchungen, Etiketten, Kamera, Projekte mit Stückliste und KiCad | Pflegezweig `release/0.3`; Fehlerbehebungen am Lager gehen dorthin und nach `development` |
| **0.4** | Rechnungsstellung, Einkauf und Bestellung: Verkauf, Betrieb, Bankverbindungen, Kontenrahmen, Rechnungsversand per E-Mail, Bestellungen per E-Mail, Gerber-ZIP an der Bestellung, Bestellhistorie je Projekt, Angebote | Pflegezweig `release/0.4` (ab 13d20b5); Fehlerbehebungen an Verkauf und Einkauf gehen dorthin und nach `development` |
| **0.5** | Finanzbuchhaltung (EÜR) mit IMAP | `development`; Konzept `docs/BUCHHALTUNG.md` (PR vom Zweig `feat/buchungsjournal`) |

Releases und Tags entstehen nur auf ausdrückliche Anordnung.

**Ausbaustufen** (geplant): ElagER Lager und ElagER ERP aus einer Codebasis (keine getrennten Zweige), Cargo-Feature `erp`, zwei Pakete `elager` (voll, wie bisher) und `elager-lager` (schlank, neu) – Konzept und PR-Folge in [docs/AUSBAUSTUFEN.md](docs/AUSBAUSTUFEN.md).

---

## 3. Stand der Meilensteine

### Lager (0.3) – umgesetzt
- [x] EleLa-kompatibler Kern auf SQLite, PostgreSQL und MariaDB, Buchungsjournal, Inventur, Mindestbestand.
- [x] Kisten, Fächer, geteilte Fächer, Reservelager mit Splitbuchung, Etiketten mit QR-Code (Brother QL/PT, Bürodrucker über CUPS).
- [x] Kamera am Arbeitsplatz (Livebild, Codes lesen) und KI-Anfragen aus der Oberfläche.
- [x] Projekte: Stückliste, Verfügbarkeit, Produzieren, Projektordner als Git-Repository, Sperre, WebDAV, 3D- und Gerber-Ansicht, Wiki, Firmware-Repository, Freigaben mit Dateien, Papierkorb.
- [x] Datenblätter in der Datenbank, für KIs lesbar; Wissensdatenbank.

### Rechnungsstellung, Einkauf und Bestellung (0.4) – umgesetzt
- [x] Einstellungen → Betrieb (Kleinunternehmer nach § 19 UStG), Bankverbindungen, Kontenrahmen SKR03/SKR04 aus CSV.
- [x] Rechnung aus einem Projekt: Entwurf, Vorschau, Ausstellen mit fester Nummer, ZUGFeRD/CII in PDF/A-3, Bezahlt, Storno.
- [x] Versand per E-Mail mit Vorlagen, persönlicher Anrede je Empfänger, Versandprotokoll und Zahlungserinnerung.
- [x] Projektvarianten als Git-Zweige (`variante/<Name>`, Tags `v<Version>-<Name>-<Rev>`), Sperre je Linie.
- [x] Bestellungen per E-Mail mit Bestellschein-PDF und eigenem Nummernkreis, Status „bestellt“ nach dem Versand.
- [x] Gerber als ZIP aus dem Tag einer Revision; Dateiname an der Bestellposition, auf Bestellschein und im Mailtext.
- [x] Reiter „Bestellungen“ im Projekt: Positionen, Bestellscheine, Leiterplatten-Bestellungen, Summen je Revision.

### Lager-Ausbau (0.3) – geplant
Ergebnis des Vergleichs mit Part-DB, InvenTree, Binner, PartKeepr, KiCost und Ki-nTree (19.12.2026). Lagerfunktionen entstehen auf `release/0.3` und werden danach nach `development` gemergt.

- [x] **KiCad-HTTP-Bibliothek** mit Bestand und Fach: KiCad (ab Version 8) liest Bauteile, Symbole, Footprints und Lagerbestand direkt von ElagER (Vorbild Part-DB, inventree_kicad). Erledigt mit PR #198; Bestand, Lagerort und Lieferant gehen nur mit `[KiCad] HttpIntern=1` hinaus.
- [ ] **Bauteil aus Shop-URL anlegen:** Link einfügen, Daten, Datenblatt und Preis werden ausgelesen (strukturierte Daten der Seite, sonst KI); Vorbild Part-DB „AI Web Extractor“.
- [ ] **Händler-APIs** für Daten, Preise und Bestand (Nexar/Octopart, DigiKey, Mouser, LCSC, Reichelt) als Info-Quellen bei Neuanlage und Angebotspreisen (Vorbild Part-DB). DigiKey und Mouser sind umgesetzt (`src/shops/`, Lieferantenangebote, Neuanlage, Abgleich, MCP `supplier_lookup`); TME, LCSC, Farnell folgen im selben Rahmen.
- [ ] **Stückliste mit Staffelpreisen kalkulieren:** günstigster Lieferant je Losgröße, Übernahme ins Angebot (Vorbild KiCost).
- [ ] **Bestand für eine Fertigung vormerken:** Reservierung zu `produce_project`, Verfügbarkeit abzüglich Vormerkungen (Vorbild Part-DB „Planned builds“, InvenTree Build Orders).
- [ ] **Bestellimport aus Shop-Bestellungen** (DigiKey, Mouser, AliExpress) als Wareneingang (Vorbild Binner).
- [ ] **Scan-Oberfläche fürs Handy** als PWA: am Regal suchen, ein- und ausbuchen, Lieferanten-Barcode scannen (Vorbild InvenTree-App).
- [ ] **Regelmäßige Bestandsstände** (Schnappschüsse) für die Inventur zum Jahresende, ergänzend zur vorhandenen Inventur (Vorbild InvenTree Stocktake).
- [ ] **OpenAPI-Dokumentation, Docker-Image, öffentliche Demo** (Vorbild Part-DB, InvenTree).
- [ ] **Import aus Part-DB, InvenTree und PartKeepr** (PartKeepr ist seit 07/2025 archiviert).
- Vorhanden und daher nicht aufgenommen: Lieferanten-Barcodes nach ISO 15434 (DigiKey, Mouser), LCSC und TME beim Wareneingang (`src/domain/scancode.rs`), Inventur. Ein Plugin-System lohnt erst mit weiteren Nutzern.

### Sicherheit und Lieferkette
- [x] `SECURITY.md` (Meldeweg, unterstützte Versionen), Einordnung unter den CRA (`docs/CRA.md`, Stand 19.12.2026).
- [x] CI: `cargo deny` (RustSec, Lizenzen, Quellen) und `npm audit`; JUnit-Testbericht je Job und Datenbank mit Markdown-Zusammenfassung.
- [x] Release: Testbericht, SBOM (CycloneDX), `SHA256SUMS`, Herkunftsnachweis (Build Provenance).
- [ ] Ignorierte Advisories abbauen: `rsa` über `sqlx-mysql` (#200), `quick-xml` über Typst (#201), gebündeltes SQLite in `sqlx-sqlite` (#202).
- [ ] CRA-Einschätzung neu prüfen, bevor es ein kommerzielles Angebot rund um ElagER gibt (Support, Hosting, Vorstellung als Gemeinschaftsprodukt).

### EleLa-Kompatibilität – offen
- [ ] **EleLa V4.3** (vom EleLa-Autor angekündigt, „ein paar Felder mehr“): sobald veröffentlicht, die neuen Felder und Tabellen sichten, einen Schematest gegen eine V4.3-Datenbank ergänzen (alle drei Dialekte), die Kompatibilitätsangaben aktualisieren (`docs/DATENMODELL.md`, Handbuch „Überblick“, README). ElagER muss mit unbekannten zusätzlichen Spalten weiterlaufen (Lesen per Spaltenname, `INSERT`/`UPDATE` nur mit bekannten Spalten); zu prüfen sind besonders neue `NOT NULL`-Spalten ohne Vorgabewert und neue Tabellen ohne Stempel-Trigger der Erweiterung.
- [ ] **Anmeldung über die EleLa-Tabelle `recht`** (kommt laut EleLa-Doku mit V4.3; Bitte des EleLa-Autors: ein Webfrontend nutzt `recht` für die Anmeldung und ändert sie nie). Trigger gleichen EleLa → ElagER ab (Benutzername, E-Mail, gesperrt bei `Aktiv` = 0 oder `Geloescht` ≠ 0); ElagER schreibt nie in `recht`. Das EleLa-Passwort wird erst genutzt, wenn seine Speicherform geklärt ist (Klartext wird nicht übernommen). ElagER erkennt, ob `recht` vorhanden ist, und arbeitet ohne sie wie bisher mit `elager_benutzer`.
  - Offen: Speicherform von `Passwort`, Format von `Rechte`, Bedeutung von `Status`, Unterscheidung Gruppen-/Personenzeilen (beim EleLa-Autor erfragen). Ob V4.3 öffentlich herunterladbar wird, ist offen (Hinweis auf mmvisual.de zu CRA); ohne V4.3-Datenbank kein Test.
  - Testkette in der CI (SQLite, PostgreSQL, MariaDB): Abgleich bei Anlegen, Ändern, Sperren, Löschen, Umbenennen durch direkte SQL-Schreibzugriffe; kein Schreibweg von ElagER (REST, MCP, Trigger) ändert `recht` (Prüfsumme vorher/nachher); gesperrte Benutzer verlieren Anmeldung und Sitzung; Passwortprüfung ohne Benutzer-Aufzählung, Sperre nach Fehlversuchen; kein Passwort in Logs, Antworten, Audit oder Backups; Upgrade und `db uninstall` entfernen die Trigger, `recht` bleibt unverändert. Die CI erzeugt einen Testbericht (JUnit + Markdown je Datenbank), der bei Releases an die Release-Notes angehängt wird.

### Rechnungsstellung, Einkauf und Bestellung (0.4) – offen
- [x] Paket `elager-cli` startet den Arbeitsplatz-Dienst nach einem Update selbst neu.
- [x] Texte: Aufbewahrungsfrist neutral formulieren, Ortsangaben „ElageR.ini“ in Mail-Hinweisen korrigieren.
- [x] nginx-Seite aus dem Paket nicht mehr als Conffile ausliefern, damit ein Update die eigene Konfiguration nicht ersetzt.
- [x] Wackelige Tests stabilisieren (`einzelinstanz`, `datasheet_text`, `aichat`).
- [ ] Angebote (EleLa `kosten`/`kostenpos`): aus Projekt, PDF und Mail, Angebot → Rechnung, Fassungen.
- [ ] PDF-Vorschau im Dialog für Rechnung, Angebot und Bestellung.
- [ ] Einstellungen → Mail: mehrere Konten mit Zweck (SMTP/IMAP), Passwörter nur in der `elager.ini`, Verbindungstest.
- [x] Gerber neu erzeugen aus der Platine (#177).
- [x] Varianten: Stückliste je Variante, 3D-, Gerber- und WebDAV-Ansicht für Varianten.
- [x] Auftragsbestätigung an Kunden (`feat/kunden-ab`, DDL v50): aus dem Angebot mit einem Klick oder frei/aus einem Projekt, Liefertermin je AB und Position, Anzahlung (Betrag oder Prozent), markierte Abweichungen vom Angebot, Nummernkreis `AB<Jahr>-<NNNN>`, PDF, E-Mail, Materialreservierung, fehlende Teile bestellen, Rechnung aus der AB, Storno.
- [ ] **Anzahlungsrechnung** zur Auftragsbestätigung: Rechnung über die Anzahlung der AB (§ 14 Abs. 5 UStG, „Anzahlungsrechnung“), in der Schlussrechnung abgezogen; Buchung über erhaltene Anzahlungen. **Übergangslösung bis dahin:** Rechnung aus der AB zieht die Anzahlung als Minusposition „abzüglich Anzahlung laut Auftragsbestätigung AB…“ je Steuersatz ab (abschaltbar, dann mit Warnung) – Steuerberater prüft.
- [ ] Auftragsbestätigung: als Mail-Entwurf ablegen (wie Rechnung/Angebot; braucht `elager_beleg_entwurf`/`elager_beleg_bearbeiter` mit Beleg `kundenab`), Bestellreferenz der AB in der ZUGFeRD-Rechnung (`SellerOrderReferencedDocument`), Teilrechnungen je Position, Entnahmen ohne Projekt einer AB zuordnen (Reservierung verbrauchen).

### Finanzbuchhaltung (0.5) – geplant
Doppelte Buchführung mit unveränderbarem Journal (`elager_buchung`, GoBD, Storno nur per Gegenbuchung). Gewinnermittlung per EÜR; eine Bilanz erstellt ElagER nicht.

- [x] **J1** Journal, automatische Buchungen bei Ausstellen, Zahlung und Storno, Nachbuchen bestehender Rechnungen, offene Posten, „Zahlung erfassen“.
- [x] **J2** Eingangsbelege (Ausgaben): Erfassung von Hand, aus ZUGFeRD/XRechnung und aus dem IMAP-Postfach, Buchung nach Freigabe, Zahlung (Bank, Kasse, PayPal), Storno, offene Verbindlichkeiten, Kreditorennummern 70000–99999, DDL v35.
- [x] **J3** Manuelle Buchungen, Kontoblatt, Summen- und Saldenliste, EÜR (Zeilen der Anlage EÜR nur nach Bezeichnung), Perioden festschreiben, vollständiger Kontenrahmen (v38).
- [ ] **J4** Bankabgleich (CAMT.053).
- [x] **J5** DATEV-Export (Buchungsstapel EXTF, Debitoren/Kreditoren), Einstellungen Berater-/Mandantennummer (v40); Format noch mit dem DATEV-Prüfprogramm zu prüfen.
- [ ] **J6** Unverbindliche Prognosen (Kleinunternehmer-Grenzen, EÜR-Hochrechnung, Liquidität), überall als „unverbindlich“ gekennzeichnet.
- [x] **IMAP Gesendet**: versendete Mails im Ordner „Gesendet“ ablegen (#178).
- [x] **Mailordner je Projekt**: Schalter „Mail“ je Projekt (Standard aus), IMAP-Ordner `Projekte/<Name>` (anlegen, umbenennen, nie löschen), Kopien versendeter Belege mit Projekt, Antworten per Message-ID aus dem Posteingang verschieben, Reiter „Mails“ (nur Text), DDL v33.
- [x] **Mail-App** (Reiter „Mail“, Recht `mail`): Ordner aller IMAP-Konten, Liste und Vorschau wie Evolution, Suche, Schreiben/Antworten/Weiterleiten, Entwürfe, Papierkorb, HTML bereinigt, Zuordnung zu Projekt/Rechnung/Bestellung (`elager_mail_link`, v34), Anhang als Datenblatt, MCP `mail_folders`/`mail_list`/`mail_read`/`mail_send`.
- [x] „Als Eingangsbeleg übernehmen“ in der Mail-App (J2).
- [x] **Privateinlage, Eigenbeleg, Einlagebeleg** (v37): Zahlungsart privat (Aufwand an Privateinlagen), Eigenbeleg für fehlende Originale und Einlagebeleg (Sacheinlage) als PDF mit Anhängen, Positionen aus Lagerbewegungen.
- [x] **Ergebnis je Projekt**: Erlöse aus Rechnungen minus Aufwand aus Eingangsbelegen des Projekts (auch über die Bestellung), nach Aufwandsart, Marge, bezahlt/offen, Zeitraum; Reiter im Projekt und unter Buchhaltung, REST und MCP `project_result`.
- [x] **Verfahrensdokumentation (Vorlage)** nach GoBD: `docs/verfahrensdokumentation/VORLAGE.md`, Handbuchseite „Verfahrensdokumentation“.
- [ ] **Verfahrensdokumentation automatisch aus Einstellungen vorbefüllen**: Betriebsdaten, ElagER- und DDL-Version, Benutzer und Rollen, Festschreibungsart und festgeschriebene Perioden, Kontenrahmen und Kontenzuordnung, Mailkonto für Eingangsrechnungen als Entwurf ausgeben (ohne Passwörter, IBAN gekürzt); dazu die Lücken aus Abschnitt 6 der Vorlage schließen (Lese-Rolle Buchhaltung, Export nach Beschreibungsstandard).
- [x] **J7 Kontenrahmen-Verwaltung** (v48) (Einstellungen → Kontenrahmen): alle Konten von SKR03/SKR04 mit Suche und Filter (Typ, Klasse, EÜR-Zeile, Herkunft scka/GnuCash/ElagER/eigen, bebucht ja/nein); Bezeichnung, Typ und EÜR-Zeile änderbar; eigene Konten anlegen (Nummernbereich des Kontenrahmens geprüft); Konten deaktivieren statt löschen, bebuchte Konten nie löschbar; Zuordnung der Buchungsfälle in derselben Maske; Kennzeichen „Steuerberater prüft“ als eigenes Feld statt im Kontonamen (Zusatz bei Privateinlagen entfällt); Abgleich mit der mitgelieferten Vorlage (neue Konten übernehmen, eigene Änderungen behalten); Import und Export als CSV; jede Änderung im Änderungsprotokoll (GoBD); REST und MCP.
- [x] **Anlagevermögen** (v47): Buchungsfall `anlage` (Freigabe bucht Anlagekonto statt Aufwand, auch Einlagebelege), Anlagenverzeichnis mit AfA bisher und Restbuchwert, „AfA buchen“ je Geschäftsjahr mit Vorschau (idempotent, Storno im Journal), AfA-Art „Digitales Wirtschaftsgut, Nutzungsdauer 1 Jahr“; Konten und EÜR-Zeile: Steuerberater prüft.
- [x] **Vorkasse und Zahlstatus** (v49): Zahlung an Lieferanten vor der Rechnung als geleistete Anzahlung (SKR03 1510 / SKR04 1180, Steuerberater prüft), auch an der Bestellung ohne Beleg (REST, MCP, Bankabgleich „Vorkasse zu …“); die Freigabe der passenden Rechnung verrechnet sie (Teil-/Überzahlung), Storno in beide Richtungen, EÜR im Monat der Zahlung; „Vorkasse …“ an der Bestellung; Buchungstexte auf SQL_ASCII-Datenbanken byte-sicher.
- [x] **Anlagen: Abgänge** (v51): Verkauf (per Rechnungsposition mit Anlagegut oder direkt), Verschrottung, Verlust/Defekt (außerplanmäßige Abschreibung, Versicherungsentschädigung gesondert), Entnahme ins Privatvermögen (Teilwert); Status `abgegangen`, AfA des Abgangsjahres mitgebucht, Vorschau und Bestätigung, Storno; Konten und EÜR-Zeilen: Steuerberater prüft (offene Punkte 46–51 in `docs/BUCHHALTUNG.md`).
- [ ] **Anlagen: weitere Fälle**: Lieferantengutschrift zu einer Anlage (bis dahin lehnt die Freigabe jede Gutschrift ab, deren ursprünglicher Beleg als Anlage gebucht ist); lineare AfA (zeitanteilig) und Sammelposten; Abgänge bei Regelbesteuerung (Umsatzsteuer); Ausgabe für das AVEÜR (offene Punkte 40–42 in `docs/BUCHHALTUNG.md`).
- [ ] **Datenaustausch mit „tax“ (Buhl Data Service)**: Anlage EÜR, Anlagenverzeichnis, Belege (PDF) sowie Privateinlagen und -entnahmen; Format folgt den Import-Möglichkeiten der installierten tax-Version (öffentlich nicht dokumentiert).
- [ ] Antworten an der Rechnung oder Bestellung selbst anzeigen; Gutschriften/Erstattungen von Lieferanten; Vorsteuer bei Regelbesteuerung (offene Punkte 11–14 in `docs/BUCHHALTUNG.md`).

---

## 4. Ordnerstruktur

```text
ElagER/
├── Cargo.toml              # Programm elager und elager-cli
├── src/
│   ├── main.rs             # Server: REST, Weboberfläche, MCP, WebDAV, Git
│   ├── api.rs, mcp.rs      # REST-Routen, MCP-Werkzeuge
│   ├── db/                 # Datenbankzugriff, DDL der elager_*-Tabellen
│   ├── domain/             # Fachlogik (Bauteile, Lager, Projekte, Verkauf, Einkauf …)
│   └── bin/elager-cli/     # Arbeitsplatz-Client
├── crates/                 # scanread (Codes lesen), scanread-wasm (im Browser)
├── frontend/               # Svelte-Oberfläche
├── data/                   # mitgelieferte Daten (z. B. Kontenrahmen)
├── packaging/, deploy.sh   # Debian-Pakete elager und elager-cli
├── site/                   # Website und Handbuch (Hugo)
├── docs/                   # Konzepte und Datenmodell
├── reference/              # EleLa-Schema als Referenz
└── tests/                  # Integrationstests
```
