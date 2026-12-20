# Ausbaustufen: ElagER Lager und ElagER ERP

Konzept, Stand 19.12.2026 (`development` bei 291d022, Version 0.5.0, DDL v46;
erste Fassung bei e67c296/DDL v40, Zahlen in 1.1 wo vermerkt von dort).
Nur Planung – dieses Dokument ändert keinen Code.

## 0. Festgelegt (Entscheidungen des Eigentümers)

- **Zwei Ausbaustufen aus einer Codebasis und einem Zweig** (`development`),
  unterschieden nur beim Bauen über ein Cargo-Feature – **keine** getrennten
  Zweige oder Forks je Ausbaustufe:
  - **ElagER Lager** – reine Lagerverwaltung,
  - **ElagER ERP** – Lager plus ERP-Module (das volle Programm wie heute).
- **Lager = alles außer den ERP-Modulen.** ERP-Module sind: Verkauf (Angebote,
  Rechnungen, Gutschriften, ZUGFeRD/Typst-PDFs, E-Rechnung), Einkauf
  (Bestellscheine `BE…` an Lieferanten, Auftragsbestätigungen der Lieferanten),
  Mailkonten/Mail-App/IMAP mit Absender, Sachbearbeiter und Mail-Fußzeile,
  Finanzbuchhaltung (Journal, EÜR, Perioden, Eingangsbelege samt KI-Lesen von
  Scans, Eigen- und Einlagebelege, Bankabgleich, WE/RE-Verrechnung, DATEV,
  Projektergebnis).
- **Im Lager bleiben** die EleLa-Bestellungen (`bestellen`) mit Wareneingang
  (Lieferung öffnen, Fach vorschlagen, einbuchen, Storno), Lagerwert, Inventur,
  Projekte, KiCad, Etiketten, Datensicherung und die KI-Schnittstelle für diese
  Bereiche.
- **Die ElagER-Erweiterung der Datenbank bleibt im Lager** (Benutzer/Rollen, Audit,
  Lager-Zusatztabellen, Trigger an EleLa-Tabellen, Sicherungsprozedur). Nur ERP-Tabellen, -Trigger und
  -Prozeduren legt der Lager-Build nicht an.
- **Auslieferung als zwei Pakete**, gebaut über ein Cargo-Feature (`erp`). Das
  Lager-Paket enthält **keinen** ERP-Code. CI baut und testet beide.
- **Paketnamen (Entscheidung 19.12.2026):** `elager` bleibt das **volle**
  Programm (ERP, Standard-Build); die schlanke Lager-Ausgabe ist das neue Paket
  **`elager-lager`** (gebaut ohne Feature `erp`). Bestehende Installationen
  bleiben auf `elager` und ändern sich nicht; die Lager-Ausgabe ist ein Angebot
  zum Umsteigen, kein Zwang.
- **Versionen zählen die Zeit, nicht die Ausbaustufe:** 0.6 Lager und 0.6 ERP
  sind derselbe Stand.

Wo dieses Dokument darüber hinaus etwas vorschlägt, ist es als **Vorschlag**
markiert; was der Eigentümer noch entscheiden muss, steht in Abschnitt 6.

---

## 1. Bestandsaufnahme

Kennzeichnung: **L** = Lager (beide Ausbaustufen), **E** = nur ERP, **G** =
gemeinsam genutzt, aber mit ERP-Anteil, der getrennt werden muss, **?** =
Grenzfall (Empfehlung in 1.9, Entscheidung in Abschnitt 6).

### 1.1 Zahlen auf einen Blick

| Bereich | gesamt | L | E | G / ? |
| :--- | ---: | ---: | ---: | ---: |
| `src/domain/*` (Module in `domain/mod.rs`) | 72 | 40 | 30 | 2 (`address_emails` ?, `projectorders` G) |
| übrige Rust-Module `src/*.rs` (ohne Tests) | 42 | 30 | 7 + `mailapp/` (8 Dateien) | 5 (`api.rs`, `mcp.rs`, `main.rs`, `files.rs`, `settings.rs`) |
| DDL-Dateien `src/db/ddl*.rs` | 16 | 3 (`ddl.rs` Kern, `ddl_backup.rs`, `ddl_location.rs`) | 13 | – |
| REST-Routen (`api::router` + `mailapp::api` + `kicadhttp`) | 331 | ≈ 186 | ≈ 143 | 2 (`/projects/{id}/orders` G, `/me/profile` ?) |
| MCP-Werkzeuge (`mcp.rs` + `mailapp/mcp.rs`) | 224 | 130 | 93 | 1 (`project_orders`) |
| Svelte-Komponenten `frontend/src/components` | 84 | 60 | 22 | 2 (`ProjectOrders` G, `ProfileSettings` ?) |
| Svelte-Ansichten `frontend/src/views` | 13 | 11 | 2 (`Sales`, `Mail`) | – |
| Handbuchseiten `site/content/handbuch` | 17 | 11 | 5 | 1 (`ki-mcp.md`) |
| Rust-Testfunktionen (`#[test]`/`#[tokio::test]`, Stand e67c296) | 886 | 656 | 230 | (+ ERP-Tests in `api.rs`/`mcp.rs`) |
| Rust-Quelltext (Zeilen, `src/**/*.rs`, Stand e67c296) | ≈ 128 000 | ≈ 90 000 | ≈ 38 000 | (+ ERP-Anteil in `api.rs`, `mcp.rs`) |

Zählweise: Routen aus den `.route("…")`-Aufrufen in `src/api.rs` (307),
`src/mailapp/api.rs` (16) und `src/kicadhttp.rs` (5, KiCad-HTTP-Bibliothek, L); ERP = Pfade unter `/sales/` (seit e67c296 dazu
Bankabgleich, WE/RE, KI-Lesen von Eingangsbelegen), `/purchase-orders`,
`/order-confirmations`, `/company`, `/mail-accounts`, `/me/mail-account`,
`/mail-footer`, `/settings/mail/test`, `/projects/{id}/mail*`,
`/addresses/{id}/bank-accounts|emails` und die ganze Mail-App; Lager neu:
`/deliveries*`, `/orders/{id}/receipts`, `/orders/receipts/{id}/reverse`.
MCP-Werkzeuge aus `tools()` in `src/mcp.rs`; seit e67c296 neu im ERP
`*_order_confirmation(s)`, `bank_*`, `goods_received_not_invoiced`,
`settle_goods_receipts`, `backfill_goods_receipts`, `read_incoming_document_ai`,
im Lager `delivery_lines`, `reverse_goods_receipt`, `set_project_location`, `kit_project`;
Lager-Routen neu `/projects/{id}/kit`, `/boxes/{id}/projects` (Lagerort und Bestückerkiste von Projekten). Der ERP-Anteil von
`api.rs` (6 953 Zeilen) und `mcp.rs` (5 743 Zeilen) liegt grob bei einem Drittel.

### 1.2 Rust: Fachlogik `src/domain/`

**Lager (L):** `bommatch`, `boxlabel`, `boxoffers` (Lieferanten einer
Kistenvorlage), `cadfiles`, `codes`, `datasheet_text`, `datasheets`, `ecad`,
`fachraster`, `firmware`, `folderlocks`, `gerberzip`, `kanban`, `kicad`,
`knowledge`, `linebom`, `lineview`, `misc` (generisches Löschen mit
Referenzprüfung), `orders` (EleLa `bestellen`), `parts`, `photos`, `printers`
(+ `printers/`), `projects`, `projecttrash`, `projectzip`, `render`, `reserve`,
`revisions`, `scan`, `scancode`, `search`, `sheet`, `stock`, `stockvalue`,
`delivery` (Wareneingang), `kicadlib` (KiCad-HTTP-Bibliothek), `projectlocation` (Lagerort von Projekten),
`validate` (Prüfziffern USt-IdNr./IBAN/BIC), `variants`, `wiki`.

**ERP (E):** `sales` (Nummernkreise, USt-Sätze), `sales_company` (Betrieb,
Bankkonten, Kontenzuordnung), `signature`, `doc_drafts`, `einvoice`,
`einvoice_read`, `invoice`, `invoice_mail`, `invoicepdf` (Typst), `offer`,
`purchase_order`, `ownreceipt`, `incoming`, `journal`, `ledger`, `euer`, `datev`,
`periods`, `mail_accounts`, `mail_links`, `projectmail` (DB-Seite),
`projectresult`, `bank`, `bankimport` (Bankabgleich), `we_re` (WE/RE-Verrechnung),
`orderconf`, `orderconf_parse` (Auftragsbestätigungen), `clerk` (Sachbearbeiter),
`mail_footer` – samt ihrer `*_tests.rs` und `refund_tests.rs`.

**Grenzfälle:** `address_emails` (?, nutzt `lettre::Address` zur Prüfung, Tabelle
aus `ddl_sales`), `projectorders` (G, siehe 1.9).

### 1.3 Rust: übrige Module

| Datei | Stufe | Anmerkung |
| :--- | :--- | :--- |
| `src/mail.rs`, `src/imap.rs`, `src/imaputf7.rs`, `src/incomingmail.rs` (+Tests), `src/projectmail.rs` (+Tests), `src/orderconfmail.rs` (+Tests), `src/mailapp/*` | E | SMTP/IMAP, Mail-App, Mailordner je Projekt, Abholen von Eingangsbelegen und Auftragsbestätigungen |
| `src/belegocr.rs` (+Tests) | E | liest gescannte Eingangsrechnungen mit dem Bildmodell des KI-Chats (nutzt `aichat`, Richtung ERP → Lager) |
| `src/api.rs` | G | Router, ≈ 109 ERP-Routen mit ihren Handlern, `/api/info` mit Mail-/Rechnungsstatus, `mail_ctx`, Server-Tests mit ERP-Suiten |
| `src/mcp.rs` | G | 71 ERP-Werkzeuge in `tools()` und den `match name`-Zweigen; `create_project`/Projekt-Schalter `mail`; `create_address`/`update_address` mit `emails` |
| `src/main.rs` | G | `--invoice-dir`/`ELAGER_INVOICE_DIR`, `[Rechnung] Schriftordner` (`invoicepdf::set_font_dir`), Startmeldung Rechnungsschrift, `periods::spawn`, `projectmail::spawn_poller`, `mod mail/imap/…` |
| `src/files.rs` | G | `invoice_root`: der Rechnungsordner wird nie als Datei ausgeliefert |
| `src/settings.rs` | G | Schema der `elager.ini`: `[Dateien] Rechnungen`, `[Rechnung] Schriftordner`, `[Mail]`, `[Mail.<Kurzname>]` (Passwörter) |
| `src/auth.rs` | L | Recht `mail`, Rolle `buchhaltung` sind Daten der Kern-DDL (v14/v34) und bleiben; Rechtezuordnung der ERP-Pfade in `mapped_right` ist harmlos; Profilfelder aus v45 mit `lettre::Address`-Prüfung (K16, 2.1) |
| `src/db/backup.rs` (+Tests) | L | `elager db backup/restore`; sichert alle `elager_*`-Tabellen, auch ERP-Tabellen (siehe 1.9) |
| `src/db/decimal.rs` | L | genaue `DECIMAL`-Spalten; wird von `db/mod.rs` benutzt, keine schweren Abhängigkeiten |
| alle übrigen (`aichat`, `kicadhttp`, `cliapi`, `dav`, `firmwaregit`, `gerberregen`, `githttp`, `gitrepo`, `instance`, `kicadapp`, `library`, `linkhelper`, `projectgit`, `projectwiki`, `releasefiles`, `uihub`, `web`, `websearch`, `tls`, …) | L | keine ERP-Abhängigkeit gefunden |
| `src/bin/elager-cli/*`, `src/bin/elager-cli-launch.rs` | L | bindet nur Kern-Dateien über `#[path]` ein, fragt `/api/info` – ausbaustufenunabhängig |

### 1.4 Datenbank-Erweiterung `src/db/ddl*.rs`

Heute ein linearer Zähler `elager_meta.ddl_version` (= `DDL_VERSION` 46);
`upgrade_statements` führt **alle** Blöcke idempotent aus, `uninstall_statements`
entfernt alle.

| Version | Inhalt | Stufe |
| :--- | :--- | :--- |
| v1–v22 | Trigger + Audit, `elager_cad`, Etiketten, Fachraster, Kistenvorlagen, Datenblätter, Benutzer/Rollen, Ordnersperren, Firmware, Release-Dateien, CLI-Sitzungen, Papierkorb, Reservelager | L (`ddl.rs`) |
| v23 | Verkaufstabellen `elager_firma`, `_ust_satz`, `_nummernkreis`, `_rechnung(pos)`, `_lieferschein(pos)` | E (`ddl_sales.rs`) |
| v24 | `elager_konto_zuordnung`, `elager_firma.Kontenrahmen` | E |
| v25/26 | `elager_adr_email` (mit Lösch-Trigger **an EleLa `adr`**), `elager_rechnung_versand`, Mail-Vorlagen | E / ? |
| v27 | `elager_bestellung`, `_bestellungpos`, `_bestellung_versand` | E |
| v28 | Projektvarianten `elager_projektlinie`, `_projektversion_linie`, `elager_ordnersperre.Variante` | L |
| v29 | `elager_mailkonto` | E |
| v30 | `elager_linienpos` | L |
| v31 | Angebote `elager_angebot*` (`ddl_offers.rs`) | E |
| v32 | Journal `elager_buchung`, `elager_periode` (`ddl_journal.rs`) | E |
| v33 | `elager_projekt_mail`, `elager_mail_ablage` (`ddl_projectmail.rs`) | E |
| v34 | `elager_mail_link`, Recht `mail` für `admin` (`ddl_mail.rs`, schreibt in **Kern**-Tabelle `elager_rolle`) | E |
| v35/37/39 | Eingangsbelege, Kreditoren, Anhänge (`ddl_incoming.rs`, PostgreSQL-Funktion `elager_incoming_no_truncate`) | E |
| v36 | `elager_beleg_entwurf`, `elager_mailkonto.Signatur` (`ddl_drafts.rs`) | E |
| v38 | `elager_konto` (`ddl_ledger.rs`) | E |
| v40 | `elager_datev` (`ddl_datev.rs`) | E |
| (`ddl_sales::adr_bank_statements`) | `elager_bankkonto` mit Lösch-Trigger **an EleLa `adr`** | E |
| v41 | Bankabgleich `elager_kontoauszug`, `elager_bankumsatz`, `elager_bankumsatz_teil` (`ddl_bank.rs`) | E |
| v42 | Sicherungsprozedur `elager_backup` (`ddl_backup.rs`) | **L** |
| v43 | WE/RE: `elager_buchung.Bewegung_ID`, Buchungsfall `we_re_verrechnung` (`ddl_journal.rs`) | E |
| v44 | Auftragsbestätigungen `elager_auftragsbestaetigung*` (`ddl_orderconf.rs`) | E |
| v45 | `elager_beleg_bearbeiter`, `elager_mail_vorlage`, `elager_mailkonto.Benutzer_ID`, `Konto` in den Versandprotokollen; **Profilspalten in der Kern-Tabelle `elager_benutzer`** (`Anzeigename`, `Email`, `Telefon`, `Funktion`) (`ddl_sender.rs`) | E (Kern-Spalten: K16) |
| v46 | `elager_projekt_lagerort` (Fach der Projektkiste, `ddl_location.rs`) | L |
| v47 | Anlagevermögen `elager_anlage`, `elager_anlage_afa`, Buchungsfälle `anlage`/`afa` (`ddl_anlage.rs`) | E |

### 1.5 Frontend `frontend/src/`

- **Menü** (`App.svelte`, `nav`): `sales` (Recht `einstellungen`) und `mail`
  (Recht `mail`) sind E, alle anderen L.
- **Ansichten:** `Sales.svelte`, `Mail.svelte` E; `Overview`, `Parts`,
  `PartDetail`, `Storage`, `Inventory`, `Orders`, `Projects`, `Directory`,
  `Categories`, `Settings`, `AiInterface` L.
- **Komponenten E (18):** `BankAccounts`, `AddressEmails`, `CompanySettings`,
  `DatevExport`, `DatevSettings`, `IncomingDocs`, `Journal`, `Ledger`,
  `MailAddressField`, `MailCompose`, `MailSettings`, `ManualBooking`,
  `OfferSettings`, `Offers`, `OwnReceiptDialog`, `ProjectMails`, `ProjectResult`,
  `PurchaseOrders`, `BankReconciliation`, `GoodsNotInvoiced` (WE/RE),
  `OrderConfirmations` (21). `GoodsReceipt` (Wareneingang), `KicadHttpLib` und `ProjectKit` sind L. `PdfPreview` ist generisch
  (L), wird heute aber nur von ERP-Komponenten benutzt.
- **G:** `ProjectOrders` (Reiter „Bestellungen“ im Projekt).
- **?:** `ProfileSettings` (eigenes Profil: Kontaktdaten aus `elager_benutzer`,
  heute nur für Belege und Mails genutzt, und eigenes Postfach; siehe 1.9). Das
  eigene Passwort (`/me/password`) ist davon getrennt und L.
- **Einbettung von ERP in Lager-Ansichten** (Kopplung, siehe 1.8):
  `Projects.svelte` (Reiter Bestellungen/Ergebnis/Mails), `Orders.svelte`
  (`PurchaseOrders`), `AddressDialog.svelte` (`BankAccounts`, `AddressEmails`),
  `Settings.svelte` (Reiter `company`, `mail`; heute über
  `app.info.elager_ddl_version >= 24/29` geschaltet).
- **lib:** `sales.js`, `purchase.js`, `mail.js`, `incoming.js`, `wenr.js` (+ Tests) E;
  `goodsin.js` (+ Test) L;
  `company.js` G (`vatIdError` braucht auch der Adressdialog).
- **Sprachen** (`locales/*.js`, je ≈ 2 750 Zeilen): Präfixe `sales`, `incoming`,
  `company`, `ledger`, `mail`, `mailacc`, `po`, `porders`, `offer`, `own`,
  `journal`, `result`, `pmail`, `datev`, `adr_email`, `bank` E (≈ 950 Schlüssel je
  Sprache); Rest L.
- **Tests** (`npm test`): `company`, `sales`, `purchase`, `mail`, `incoming` E.

### 1.6 Dokumentation

- **Handbuch** `site/content/handbuch/`: `angebote.md`, `rechnungen.md`,
  `mail.md`, `firmendaten.md` („Betrieb und Adressen einrichten“),
  `verfahrensdokumentation.md` E; `ki-mcp.md` G (Werkzeugliste nach Bereichen,
  „224 Werkzeuge“); übrige L, darunter `backup-bareos.md`.
- `site/data/funktionen.toml` (Startseite) nennt 224 Werkzeuge.
- **Manpages** `man/{,de,es,fr,pt}/`: `elager.1` (G: `--invoice-dir`, MCP),
  `elager.ini.5` (G: `[Dateien] Rechnungen`, `[Rechnung]`, `[Mail]`),
  `elager-cli.1` (L).
- `docs/ANGEBOT-RECHNUNG.md`, `docs/BUCHHALTUNG.md`, `docs/verfahrensdokumentation/` E; `docs/CRA.md` beide; `docs/DATENMODELL.md` G.

### 1.7 CI und Pakete

- `.github/workflows/ci.yml`: `test` (npm + `cargo test -p elager -p scanread`,
  ≈ 8,5 min), `sales-db` (Verkaufstabellen auf PostgreSQL/MariaDB, ≈ 4 min, E),
  `einvoice` (Mustang, PDF/A-3, ≈ 3 min, E), `cli` (Windows ≈ 3 min, macOS
  ≈ 1,5 min, L). Laufzeiten aus dem Lauf vom 19.12.2026. Seit #203 dazu
  `testbericht` (JUnit/Markdown aus allen Jobs; nimmt künftig auch `test-lager`
  und `edition-compat` auf) und `deps` (`cargo deny`, `npm audit`; im
  Lager-Build fallen die Advisories über Typst weg).
- `.github/workflows/release.yml`: `check`, `frontend`, `linux`
  (`deploy.sh --no-install` → `elager_<v>_amd64.deb`, `elager-cli_<v>_amd64.deb`,
  RPMs über `packaging/rpm/build-rpm.sh`), `windows` (`elager.iss`,
  `elager-cli.iss`, Zip), `macos` (nur `elager-cli`), `publish`.
- `deploy.sh`: `cargo build --release --bins`, ein `.deb` `elager` mit
  `Depends: … fonts-liberation` (nur für Rechnungs-PDFs nötig), Maintainer-Skripte
  `packaging/debian/{postinst,prerm,postrm}`.

### 1.8 Kopplungsstellen (der schwierige Teil)

**Lager ruft ERP oder ERP ergänzt Kern-Daten** – muss gelöst werden, bevor das Feature greift:

| # | Stelle | Was passiert | Lösung (Vorschlag) |
| :--- | :--- | :--- | :--- |
| K1 | `src/db/ddl.rs` `upgrade_statements`/`uninstall_statements` | Kern-DDL führt alle ERP-Blöcke aus bzw. entfernt sie | ERP-Blöcke in eine eigene Liste `erp_upgrade_statements()` hinter `cfg(feature = "erp")`; zweiter Versionszähler (Abschnitt 2.5) |
| K2 | `src/domain/orders.rs:451` | Gerber-Datei einer Bestellposition ist gesperrt, sobald sie in einem versendeten Bestellschein steht (`purchase_order::available`, `LOG`, `POS`, `TABLE`) | Kern-Modul `db::erp_tables` mit den **Tabellennamen** als Konstanten (kein ERP-Code); der Lager-Build prüft die Sperre weiter, solange die Tabellen da sind |
| K3 | `src/domain/projectorders.rs` | Bestellhistorie je Projekt nutzt `purchase_order::line_of` (Preis), `sales::vat_rate` (Brutto), `einvoice::round2`, Bestellscheine | Preisberechnung `line_of` in `orders` (Kern) verschieben; Lager zeigt netto ohne Belege `BE…`, ERP ergänzt Brutto und Bestellscheine |
| K4 | `src/files.rs` `invoice_root`, `src/main.rs` `--invoice-dir`, `[Dateien] Rechnungen` | Rechnungsordner wird nie über `/api/files`/WebDAV ausgeliefert | **Sicherheitsrelevant:** Ermittlung des Ordners und die Sperre bleiben im Kern, auch im Lager (sonst lägen Rechnungen eines ERP-Betriebs nach Wechsel auf Lager offen im DocRoot) |
| K5 | `src/main.rs` Start | `invoicepdf::set_font_dir`, `font_status`, `periods::spawn`, `projectmail::spawn_poller` | eine Funktion `erp::start(&state)` hinter `cfg` |
| K6 | `src/api.rs` `info()` | ruft `mail_status` (Mailkonten) für drei Zwecke, `invoices_enabled` | ERP-Felder in `erp::info_fields()`; Kern meldet `edition` |
| K7 | `src/api.rs` Router | ERP-Routen mitten im Kern-Router; Test `every_write_route_is_mapped` liest den Quelltext von `api.rs` | ERP-Routen in `api_erp.rs` mit `pub fn routes()`; Test liest beide Dateien |
| K8 | `src/mcp.rs` | ERP-Werkzeuge in `tools()` und in den `match`-Zweigen; `create_project` mit Schalter `mail`; `create_address`/`update_address` mit `emails` | `mcp_erp.rs` mit `tools()` und `call()`-Fallback; Parameter `mail`/`emails` nur im ERP-Schema |
| K9 | `src/domain/misc.rs` `generic_delete` (Referenzliste `adr`) | Löschen einer Adresse prüft keine ERP-Verweise (Rechnung, Eingangsbeleg, Buchung) | Verweise auf ERP-Tabellen als **Daten** (Tabellen-/Spaltennamen, nur wenn die Tabelle existiert) im Kern ergänzen – sonst löscht ein Lager-Build Adressen, auf die Rechnungen zeigen. Vorher prüfen, ob das ERP heute selbst schützt |
| K10 | `src/settings.rs` | ERP-Schlüssel im ini-Schema | Schema-Einträge hinter `cfg`; der ini-Editor erhält unbekannte Einträge bereits (Kopfkommentar `settings.rs`) – Lager darf `[Mail.*]` nie verwerfen |
| K11 | `src/domain/validate.rs`, MCP `check_numbers` | liest `elager_firma` und Bankkonten, wenn vorhanden | Kern prüft `adr`; ERP-Teil (Firma, Bankkonten) über Haken aus `erp` |
| K12 | Frontend: `App.svelte`, `Settings.svelte`, `Projects.svelte`, `Orders.svelte`, `AddressDialog.svelte` | statische Importe von ERP-Komponenten | Erweiterungspunkte (Abschnitt 2.4) |
| K13 | DDL v34 schreibt Recht `mail` in `elager_rolle` (Kern) | ERP ändert Kern-Daten | bleibt so (ERP ist Obermenge); Lager zeigt das Recht als „nur ERP“ |
| K14 | Trigger an EleLa `adr` aus `ddl_sales` (`elager_adr_email_adr_cleanup`, `elager_bankkonto_adr_cleanup`) | gehören zum ERP, wirken aber bei jedem Löschen in `adr` – auch durch Lager oder EleLa | erwünscht; Lager-`db uninstall` darf sie nicht halb entfernen (Abschnitt 2.5) |
| K15 | `src/domain/orders.rs` (Wareneingang, Storno, offene Zeilen) | ruft `we_re::on_receipt`/`lock_order_of_line`/`lines_cleared`/`norm_order` (WE/RE-Buchung im selben Lager-Vorgang), `journal::has_movement`, `orderconf::available` und die Tabellen der Auftragsbestätigungen und Bestellscheine | Haken `erp::on_receipt` hinter `cfg` (Lager bucht keine WE/RE-Zeile; nach Rückwechsel holt `backfill_goods_receipts` sie nach); Sperren und Filter, die nur Tabellen lesen, über `db::erp_tables` wie K2 – ein Storno im Lager muss eine vorhandene WE/RE-Buchung weiter berücksichtigen |
| K16 | DDL v45 ergänzt die Kern-Tabelle `elager_benutzer` um Profilspalten; `ProfileSettings`/`/me/profile` | ERP erweitert Kern-Tabelle | wie K13 erlaubt; der Lager-Build liest die Spalten nur, wenn vorhanden, und verwirft sie beim Schreiben von Benutzern nie |

**ERP ruft Lager** – unkritisch, die Richtung ist erlaubt: Mail-App
`/mail/accounts/{id}/datasheet` (Anhang als Datenblatt), Eigen-/Einlagebelege mit
Positionen aus `bauteilbewegung`, Rechnung aus Projekt/Stückliste, KI-Lesen von
Scans über `aichat`, Auftragsbestätigungen ändern `bestellen`-Zeilen, Projektergebnis
über Bestellungen, `doc_drafts`/`invoice_mail` → Projekt-Mailordner.

### 1.9 Grenzfälle mit Empfehlung

| Bereich | Empfehlung | Begründung |
| :--- | :--- | :--- |
| **Betrieb** (`elager_firma`, Einstellungen → Betrieb) | **ERP** | Inhalt dient Belegen (Steuernummer, Kleinunternehmer, Kontenrahmen, Einleitungen); das Lager braucht keine Firmendaten. Tabelle aus `ddl_sales` |
| **Bankverbindungen** an Adressen (`elager_bankkonto`) | **ERP** | nur für Rechnungen, Lastschrift, DATEV; EleLas eigene Felder `adr.IBAN`/`SWIFT` bleiben im Lager-Adressdialog |
| **E-Mail-Liste je Adresse** (`elager_adr_email`) | **ERP** (?) | Zwecke sind Belegversand (Rechnung, Mahnung, Bestellung); EleLas `adr.EMail` bleibt. Spricht dagegen: Ansprechpartner sind auch fürs Lager nützlich |
| **Bestellhistorie je Projekt** (`projectorders`, Reiter „Bestellungen“) | **Lager, reduziert** | Positionen aus EleLa `bestellen`, Leiterplatten mit Gerber-ZIP, Summen netto sind Lagerdaten; Bestellscheine und Brutto kommen im ERP dazu |
| **Wareneingang** (`delivery`, `GoodsReceipt`, `/deliveries*`, Storno `/orders/receipts/…/reverse`) | **Lager** | EleLa-Bestellungen einbuchen ist Lagerarbeit; die WE/RE-Buchung dazu ist ERP (K15) |
| **Auftragsbestätigungen** (`orderconf`, `/order-confirmations*`) | **ERP** | kommen per Mail (IMAP) und gehören zum Einkauf mit Bestellscheinen |
| **Eigenes Profil** (`/me/profile`, `ProfileSettings`) | **ERP** (?) | Anzeigename, E-Mail, Telefon, Funktion stehen im Benutzerkonto (Kern-Tabelle, Spalten aus ERP-v45, K16), dienen heute aber nur als Sachbearbeiter auf Belegen und in Mails; das eigene Postfach ist ERP. Das Passwort (`/me/password`) bleibt Lager |
| **Gerber-ZIP** (`gerberzip`, `gerberregen`, `/orders/{id}/gerber`) | **Lager** | Teil der Leiterplattenbestellung über EleLa `bestellen`, keine ERP-Abhängigkeit |
| **Lieferantenangebote** (`bauteiladr`, `boxoffers`) | **Lager** | EleLa-Kerndaten zum Bestellen |
| **Lagerwert** (`stockvalue`), Inventur | **Lager** | Bewertung zu Einkaufspreisen ist Lagerfunktion; die EÜR liest sie nicht |
| **Rolle `buchhaltung`, Recht `mail`** | **Kern-Daten** | stehen seit v14/v34 in der DB; Lager zeigt sie, ohne Funktion |
| **Prüfziffern** (`validate`, `check_numbers`) | **Lager** (nur `adr`), ERP erweitert | siehe K11 |
| **Datensicherung** (`elager db backup`, Prozedur `elager_backup`, v42) | **Lager** | sichert alle Tabellen der Datenbank (Liste zur Laufzeit aus dem Schema), also auch ERP-Tabellen, die ein Lager-Build nicht kennt |

---

## 2. Mechanismus

### 2.1 Cargo-Features

```toml
[features]
# Folgt aus der Entscheidung zu den Paketnamen: das Paket elager ist das volle
# Programm, also baut cargo build ohne Angabe ERP; deploy.sh und alle
# Entwicklerabläufe bleiben unverändert. Lager: --no-default-features.
default = ["erp"]
erp = [
  "dep:typst", "dep:typst-pdf", "dep:typst-layout", "dep:comemo",   # Belege als PDF/A-3
  "dep:lettre",                                                       # SMTP
  "dep:async-imap", "dep:mail-parser", "dep:ammonia",                 # IMAP, Mail-App
  "dep:roxmltree",                                                    # E-Rechnung lesen
]
```

- Die genannten Abhängigkeiten werden `optional = true`. Geprüft: `typst*` und
  `comemo` nur in `domain/invoicepdf.rs`; `async-imap` in `imap.rs`,
  `projectmail.rs`, `mailapp/imapstore.rs`; `mail-parser` in `incomingmail.rs`,
  `projectmail.rs`, `orderconfmail.rs`, `mailapp/`; `ammonia` in
  `mailapp/parse.rs`; `roxmltree` in `domain/einvoice_read.rs` und
  `domain/bankimport.rs` (CAMT); `lettre` in `mail.rs`, `mailapp/`,
  `domain/invoice_mail.rs`, `domain/doc_drafts.rs`, `domain/clerk.rs` **und in
  zwei Lager-/Grenzfall-Stellen:** `domain/address_emails.rs` und `auth.rs`
  (Prüfung der Profil-E-Mail aus v45, K16) – beide nutzen nur
  `lettre::Address` zur Adressprüfung; dafür eine kleine eigene Prüfung im Kern
  (Vorschlag), dann bleibt `lettre` ganz im ERP. (Stand 9c8ce73.)
- `pdf-extract` (Datenblätter) bleibt im Kern.
- **Ein** Feature `erp`, keine Unterfeatures (Mail, FiBu getrennt) – zwei
  Ausbaustufen, nicht 2ⁿ Kombinationen, die CI alle bauen müsste.
- Nebeneffekt: `elager-cli` wird mit `--no-default-features` gebaut und kompiliert
  auf Windows/macOS kein Typst mehr (schnellere `cli`-Jobs).

### 2.2 Code-Gliederung und Gating

- **Keine Dateiverschiebung** nach `src/erp/` (Vorschlag): Verschieben bricht
  `git log --follow`-Gewohnheiten und kollidiert mit allen offenen PRs. Stattdessen
  `#[cfg(feature = "erp")]` an den `mod`-Zeilen in `src/domain/mod.rs`,
  `src/main.rs` und `src/db/mod.rs`.
- **Neue Dateien:** `src/api_erp.rs` (ERP-Handler aus `api.rs`, `pub fn routes()`),
  `src/mcp_erp.rs` (`pub fn tools() -> Vec<Tool>`, `pub async fn call(…) ->
  Option<Result<J>>`), `src/erp.rs` (Start-Haken K5, `/api/info`-Felder K6,
  Prüfziffern K11), `src/edition.rs` (Konstante `EDITION: Edition` = `Lager`/`Erp`
  aus `cfg!`), `src/db/erp_tables.rs` (nur Tabellennamen, K2/K9/2.5).
- **Router:** `#[cfg(feature = "erp")] let api = api.merge(crate::api_erp::routes());`
- **MCP:** `tools()` hängt im ERP `mcp_erp::tools()` an; der Aufruf eines
  unbekannten Werkzeugs liefert wie heute „unbekanntes Werkzeug“. Werkzeugzahl:
  Lager 130 (+ `project_orders`), ERP 212. Server-Hinweistext und Beschreibung von
  `version` nennen die Ausbaustufe.
- **Daueraufgaben** (Perioden, Mail-Poller, Eingangsmail) nur im ERP (K5).
- **Prüfung im CI:** `cargo check --no-default-features --all-targets` und
  `cargo clippy` in beiden Varianten; damit fallen vergessene Verweise sofort auf.

### 2.3 `/api/info`, `--version`, MCP `version`

```json
"edition": "lager",          // oder "erp"
"erp_ddl_version": 46,        // aus elager_meta, null = keine ERP-Tabellen
"erp_tables": true            // DB enthält ERP-Daten (auch wenn diese Ausgabe sie nicht nutzt)
```

- `invoices_enabled`, `mail`, `mail_bestellungen`, `mail_angebote` nur im ERP.
- `elager --version` → `elager 0.6.0 (Lager)` bzw. `(ERP)` über `buildinfo`.
- Lager-Build auf einer DB mit `erp_tables: true`: Hinweis in der Oberfläche
  (Einstellungen → ElagER und einmal als Banner): „Diese Datenbank enthält
  ERP-Daten (Rechnungen, Buchungen). Diese Ausgabe zeigt und ändert sie nicht;
  dafür das Paket elager installieren.“

### 2.4 Frontend je Ausbaustufe

- `vite.config.js`: `define: { __ERP__: JSON.stringify(process.env.ELAGER_EDITION !== 'lager') }`,
  `build.outDir` = `dist-erp` bzw. `dist-lager`.
- **Erweiterungspunkte** statt statischer Importe: `lib/extensions.svelte.js`
  hält Listen (`nav`, `settingsTabs`, `projectTabs`, `ordersPanels`,
  `addressSections`, `locales`). `main.js` lädt ERP nur über
  `if (__ERP__) await import('./erp/index.js')` – im Lager-Build ist der Zweig
  tot, Rollup erzeugt keinen ERP-Chunk.
- ERP-Komponenten nach `frontend/src/erp/` verschieben (hier lohnt der Umzug, die
  Dateien gehören künftig nur dem ERP).
- ERP-Sprachschlüssel nach `frontend/src/erp/locales/*.js`; `i18n` führt sie beim
  Laden zusammen.
- `Settings.svelte` schaltet die Reiter `company`/`mail` dann über die
  Erweiterungsliste statt über `elager_ddl_version >= 24/29`.
- **Nachweis „kein ERP im Lager-Paket“:** CI sucht in `dist-lager` nach
  Markern (`/api/sales/`, `/api/mail/`, `purchase-orders`) und im Lager-Binary
  (`strings`) nach `typst`, `elager_rechnung`, `/sales/` – ein Treffer bricht den
  Job ab.
- `rust-embed`: `#[cfg_attr(feature = "erp", folder = "frontend/dist-erp/")]`,
  `#[cfg_attr(not(feature = "erp"), folder = "frontend/dist-lager/")]`; `build.rs`
  meldet `rerun-if-changed` für beide.

### 2.5 Datenbank: `elager db install/upgrade/uninstall` und Versionen

**Zwei Zähler in `elager_meta`** (Vorschlag):

- `ddl_version` – Kern; **beide** Ausbaustufen heben ihn. Nach dem Umbau zählt er
  nur noch Kern-Schritte weiter.
- `erp_ddl_version` – ERP-Blöcke; nur der ERP-Build schreibt ihn.
- Beide wie heute mit `GREATEST`/`MAX` hochgesetzt, nie gesenkt.

**Bis zum Umbau** (PR 2) zählen Kern und ERP weiter linear in einem Zähler
(heute v46). Jeder lineare Schritt ist fest einer Seite zugeordnet (Tabelle 1.4):
Kern sind v1–v22, v28, v30, v42 und v46, alle anderen ERP. Der Lager-Build führt von den
linearen Schritten nur die Kern-Schritte aus und setzt danach `ddl_version` auf
die Umstellungsversion N (die letzte lineare Nummer) – die dazwischen liegenden
ERP-Nummern sind für ihn leer.

**Bestandsdatenbanken (ein Zähler, ≤ N):** fehlt `erp_ddl_version`, aber
`elager_firma` existiert, dann gilt `erp_ddl_version = ddl_version` (die
ERP-Blöcke liefen bis dahin mit). Der ERP-Build schreibt die Zeile beim ersten
Start. Fehlen beide, ist kein ERP installiert.

**Nach dem Umbau** zählen neue ERP-Schritte in `ERP_DDL_VERSION` (N+1, N+2, …),
neue Kern-Schritte in `DDL_VERSION` (N+1, …), unabhängig voneinander. Ein
ERP-Schritt, der eine Kern-Tabelle ergänzt (wie v45 bei `elager_benutzer`),
bleibt ERP-Schritt; der Kern darf die Spalten nicht voraussetzen (K16).

| Fall | Verhalten |
| :--- | :--- |
| Lager `db install` auf leerer DB | nur Kern-Blöcke; `erp_ddl_version` fehlt |
| Lager-Start auf DB mit ERP-Tabellen | hebt nur den Kern; ERP-Tabellen, -Trigger, -Prozeduren bleiben unberührt; Hinweis 2.3 |
| ERP-Start auf Lager-DB (Wechsel Lager → ERP) | Kern-Upgrade, dann ERP-Blöcke; `erp_ddl_version` gesetzt |
| ERP → Lager → ERP | ERP findet seine Tabellen, hebt höchstens auf neuere ERP-Version |
| Lager `db uninstall` auf DB mit ERP-Tabellen | **verweigert**: „ERP-Tabellen vorhanden – mit dem Paket elager (volle Ausgabe) deinstallieren“. Grund: die ERP-Trigger an `adr` und die Sperr-Trigger hängen an Kern-Hilfsobjekten (`elager_session`, Audit) |
| ERP `db uninstall` | wie heute alles (mit `--purge` die Daten) |
| `elager db ddl` | gibt die DDL der eigenen Ausbaustufe aus |
| `elager db info` | zeigt beide Zähler und die Ausbaustufe des Programms |

- Die Anforderung „ERP darf Kern-Daten ergänzen“ (K13, K14) bleibt erlaubt; der
  Kern darf **nie** ERP-Tabellen voraussetzen.
- `db::guard` (Upgrade-Marker, `needs(elager_ddl_version)`) prüft weiter nur den
  Kern-Zähler; der ERP-Zähler bekommt dieselbe Sperre über `locked_ddl`.
- Prozedur `elager_backup` (v42): liest die Tabellenliste schon heute zur
  Laufzeit aus dem Schema (alle Tabellen, PostgreSQL über `pg_class`), nicht aus
  einer kompilierten Liste – ein Lager-Build sichert die ERP-Daten also mit. Das
  muss so bleiben; `edition-compat` prüft es.

### 2.6 Konfiguration

- Eine gemeinsame `/etc/elager/elager.ini` für beide Pakete. ERP-Abschnitte
  (`[Mail]`, `[Mail.<Kurzname>]`, `[Rechnung]`) bleiben bei Lager unangetastet.
- `--invoice-dir`/`ELAGER_INVOICE_DIR` bleibt im Lager als **versteckte** Option
  (nur für die Sperre K4), damit eine systemd-Einheit oder Umgebung, die sie
  setzt, nach dem Wechsel auf Lager nicht mit „unbekannte Option“ abbricht.

---

## 3. Pakete

### 3.1 Debian

| | `elager` (ERP, voll – wie heute) | `elager-lager` (neu, schlank) |
| :--- | :--- | :--- |
| Programm | `/usr/bin/elager` | `/usr/bin/elager` (dieselbe Datei) |
| `Provides` | `elager-server` | `elager-server` |
| `Conflicts`, `Replaces` | `elager-server` | `elager-server` |
| `Depends` | `libc6 (>= …), fonts-liberation (>= 1:2.1) \| fonts-liberation2` (wie heute) | `libc6 (>= …)` |
| Beschreibung | wie heute: „Werkstatt- und Verkaufsverwaltung … mit Rechnungen, Mail und Buchhaltung“ | „Lagerverwaltung für Elektrotechnik, drop-in kompatibel zu EleLa (ohne Verkauf, Mail, Buchhaltung)“ |

- Muster „virtuelles Paket, das man selbst bereitstellt und mit dem man
  kollidiert“ (wie `mail-transport-agent`): `apt install elager-lager` ersetzt
  `elager` und `apt install elager` wieder `elager-lager`, beide Richtungen gleich.
- **Bestehende Installationen** (auch der eigene Server) bleiben auf `elager`
  und bekommen mit dem Update weiter das volle Programm. Die sudoers-Regel für
  `elager-install-deb` und dessen Prüfung des Paketnamens `elager` bleiben
  gültig. Wer die Lager-Ausgabe über `elager-install-deb` installieren will,
  braucht eine Erweiterung der Namensprüfung auf `elager-lager` – erst in PR 10,
  und nur, wenn gewünscht.
- Gemeinsame Dateien (`/usr/bin/elager`, systemd-Einheit, Manpages,
  `/usr/share/elager/nginx`, Doku, `elager-install-deb`) übernimmt das jeweils
  neue Paket über `Replaces`.
- **Konfiguration:** es gibt keine Conffiles (`deploy.sh`, Kommentar „no
  conffiles“); `/etc/elager` und `/var/lib/elager` legt `postinst` an und kein
  Skript löscht sie beim Wechsel – bleibt so.
- **Wichtig, `packaging/debian/prerm`:** bei `remove` führt es heute
  `systemctl disable --now elager-server` aus. Beim Paketwechsel ruft dpkg
  `prerm remove in-favour elager-lager <version>` (bzw. `in-favour elager`) – der
  Dienst wäre danach abgeschaltet. `prerm` muss bei `in-favour` nur stoppen (nicht
  deaktivieren), `postinst` des neuen Pakets startet ihn wieder, wenn er
  aktiviert war.
- `postrm purge` (nginx-Seite) läuft beim Wechsel nicht (dpkg entfernt, löscht
  aber nicht) – passt.
- `elager-cli` bleibt **ein** Paket für beide Ausbaustufen.

### 3.2 RPM

`packaging/rpm/build-rpm.sh` übersetzt die `.deb`. Vorschlag: beide RPMs
`Provides: elager-server` und gegenseitig `Conflicts:` auf den **Paketnamen** des
anderen (`elager` ↔ `elager-lager`) statt auf das virtuelle Paket – das ist
eindeutig und ohne Sonderregeln für Selbstkonflikte. Wechsel per
`dnf swap elager elager-lager` (und zurück `dnf swap elager-lager elager`).

### 3.3 Windows, macOS

- Windows: `elager-<v>-windows-x86_64-setup.exe` bleibt das volle Programm (wie
  heute), neu kommt `elager-lager-<v>-windows-x86_64-setup.exe`, beide mit
  **derselben** Inno-`AppId` – das andere Setup aktualisiert die Installation an
  Ort und Stelle, die Konfiguration bleibt. Zip je Ausbaustufe
  (`elager-<v>-windows-x86_64.zip`, `elager-lager-<v>-windows-x86_64.zip`).
  `packaging/windows/elager.iss` bekommt `/DEdition=`.
- macOS: es wird nur `elager-cli` ausgeliefert – unverändert.

### 3.4 `deploy.sh` und `release.yml`

- `deploy.sh --edition lager|erp|both` (Vorgabe `both` mit `--no-install`, beim
  lokalen Installieren `erp`, also wie heute das Paket `elager`): Frontend zweimal (`ELAGER_EDITION=lager npm run
  build` → `dist-lager`), `cargo build --release --bin elager` und
  `cargo build --release --no-default-features --bin elager
  --target-dir target/lager`; `elager-cli` einmal (`--no-default-features`).
- `release.yml`: Job `frontend` baut beide `dist-*`; `linux` und `windows`
  bauen beide Programme; Paketliste im Kopfkommentar um `elager-lager_*`,
  `elager-lager-*.rpm`, `elager-lager-*-setup.exe` und `-*.zip` ergänzen; die
  bisherigen `elager`-Dateinamen bleiben;
  `pages.yml` (apt/dnf-Repository) nimmt beide Pakete auf.
- Nur die Lager-Ausgabe trägt die Ausbaustufe im Namen (`elager-lager`), die Versionsnummer nie.

---

## 4. CI

| Job | heute | künftig |
| :--- | :--- | :--- |
| `test` (ERP) | npm + `cargo test` | unverändert (Standard-Feature `erp`) |
| `test-lager` (neu) | – | `ELAGER_EDITION=lager npm run build`, `npm test` (ohne ERP-Tests), `cargo test --no-default-features -p elager -p scanread`, `cargo clippy --no-default-features`, Marker-Suche (2.4) |
| `edition-compat` (neu) | – | ERP-Binary legt SQLite-DB mit Rechnung an; Lager-Binary startet darauf, hebt nur den Kern, ERP-Tabellen/-Zeilen unverändert, `db uninstall` verweigert; `db backup` des Lager-Binary enthält die ERP-Tabellen; ERP-Binary danach wieder lauffähig; Lager-DB → ERP-Start legt ERP-Tabellen an |
| `sales-db`, `einvoice` | ERP | unverändert, nur ERP |
| `cli` (Windows/macOS) | Standard-Features | `--no-default-features` (ohne Typst schneller) |

- Kern-Server-Tests auf PostgreSQL/MariaDB laufen heute nur über die
  Verkaufssuite mit; `edition-compat` reicht zunächst auf SQLite, PostgreSQL als
  zweiter Schritt (Trigger-Unterschiede).
- **Kosten:** `test-lager` ≈ 7 min (kein Typst, ≈ 25 % weniger Tests),
  `edition-compat` ≈ 6 min (zwei Release-Builds aus dem Cache), `cli` −1 min. Pro
  PR ≈ +12 Runner-Minuten auf heute ≈ 20 (≈ +60 %), Wandzeit unverändert
  (parallel). `Swatinem/rust-cache` mit eigenem Schlüssel je Feature-Satz.

---

## 5. Migrationsplan (kleine PRs, jeder einzeln mergebar)

**Voraussetzung:** zuerst landen die offenen PRs, deren Dateien der Umbau
berührt: #196/#197 (nur Doku, `PLAN.md`/`README.md`). #195 (Bankabgleich, v41),
#199 (Datensicherung, v42), #198 (KiCad-HTTP-Bibliothek), #203 (CRA: `ci.yml`,
`release.yml`, `Cargo.lock`), #204 (Verfahrensdokumentation) und #205
(KI-Chat-Verlauf) sind bereits in `development`; die DDL-Nummern sind in 1.4 zugeordnet.

Jeder Schritt hält beide Ausbaustufen grün; bis Schritt 3 gibt es nur ERP, und es
ändert sich nichts am Verhalten.

| Nr. | PR | Inhalt | berührt | wartet auf |
| :--- | :--- | :--- | :--- | :--- |
| 1 | `refactor/edition-grundlage` | `[features] default = ["erp"]`, `erp = []` (noch ohne optionale Abhängigkeiten), `src/edition.rs`, `/api/info.edition`, `--version`, MCP `version`; CI-Job `check-lager` nur `cargo check --no-default-features` als **erlaubter Fehlschlag** | `Cargo.toml`, `buildinfo.rs`, `api.rs` (eine Zeile), `ci.yml` | – |
| 2 | `refactor/ddl-zwei-zaehler` | `db::erp_tables`, ERP-Blöcke aus `upgrade_statements` in `erp_upgrade_statements`, `erp_ddl_version` mit Übernahme der Bestandsdatenbanken, `db uninstall`-Verweigerung, Tests der Tabelle in 2.5 (noch im ERP-Build) | `db/ddl.rs`, `db/schema.rs`, `db/guard.rs`, `main.rs` (`db`-Befehle) | 1 |
| 3 | `refactor/kern-entkoppeln` | K2, K3 (`line_of` nach `orders`), K4 (Rechnungsordner im Kern), K9 (ERP-Verweise beim Löschen von Adressen), K11, K15 (WE/RE-Haken im Wareneingang), K16 | `domain/orders.rs`, `projectorders.rs`, `files.rs`, `misc.rs`, `validate.rs`, `auth.rs` | 2 |
| 4 | `refactor/api-erp` | ERP-Handler nach `api_erp.rs`, `erp::info_fields`, Test `every_write_route_is_mapped` liest beide Dateien | `api.rs`, neu `api_erp.rs` | 3 |
| 5 | `refactor/mcp-erp` | ERP-Werkzeuge nach `mcp_erp.rs`; Parameter `mail`/`emails` ERP-only; Werkzeugzahl in Doku je Ausbaustufe | `mcp.rs`, neu `mcp_erp.rs`, `ki-mcp.md`, `README.md`, `funktionen.toml` | 4 |
| 6 | `feat/feature-erp` | `#[cfg]` an den `mod`-Zeilen, `erp::start` (K5), `settings.rs` (K10), optionale Abhängigkeiten; `check-lager` wird Pflicht; `test-lager` (nur Rust) | `domain/mod.rs`, `main.rs`, `db/mod.rs`, `settings.rs`, `Cargo.toml`, `ci.yml` | 5 |
| 7 | `refactor/frontend-erweiterungspunkte` | `lib/extensions.svelte.js`, Einhängen von Nav, Einstellungs-Reitern, Projekt-Reitern, Bestell-Panel, Adress-Abschnitten – noch ohne Umzug, Verhalten gleich | `App.svelte`, `Settings.svelte`, `Projects.svelte`, `Orders.svelte`, `AddressDialog.svelte` | 1 |
| 8 | `feat/frontend-lager-build` | `__ERP__`, Umzug nach `frontend/src/erp/`, ERP-Locales getrennt, `dist-lager`/`dist-erp`, `rust-embed` je Feature, `test-lager` mit Frontend und Marker-Suche, Hinweis „ERP-Daten vorhanden“ | `frontend/**`, `web.rs`, `build.rs`, `ci.yml` | 6, 7 |
| 9 | `ci/edition-compat` | Job `edition-compat` (Tabelle in Abschnitt 4) | `ci.yml`, `.github/scripts/` | 8 |
| 10 | `build/pakete-ausbaustufen` | `deploy.sh --edition`, neues Paket `elager-lager`, `prerm` „in-favour“, RPM, Windows-Setups, `release.yml`, `pages.yml` | `deploy.sh`, `packaging/**`, `release.yml`, `pages.yml` | 8 |
| 11 | `docs/ausbaustufen-handbuch` | Handbuch: Seite „Ausbaustufen“, Kennzeichnung „nur ERP“ auf `angebote`, `rechnungen`, `mail`, `firmendaten`, `verfahrensdokumentation`; Installation (`apt install elager` voll / `elager-lager` schlank, Wechsel); Manpages (`--invoice-dir`, `[Rechnung]`, `[Mail]` „nur ERP“); README; `PLAN.md`-Versionslinien | `site/**`, `man/**`, `README.md`, `PLAN.md` | 10 |

Hinweise:
- Schritte 4, 5 und 8 sind große, rein mechanische Verschiebungen. Sie sollten
  an einem ruhigen Tag ohne parallel offene PRs an `api.rs`/`mcp.rs` bzw. am
  Frontend kommen – sonst entsteht doppelte Konfliktarbeit.
- Ab Schritt 6 gilt für jeden neuen PR: neue Funktionen sind L oder E
  zuzuordnen, ERP-Code hinter `cfg`; der Review prüft das (eine Zeile im
  PR-Template oder Changelog-Eintrag „Ausbaustufe: Lager/ERP“).
- Erstes Release mit zwei Paketen: frühestens die Version nach Schritt 10
  (Vorschlag 0.6). Releases nur auf ausdrückliche Anordnung.

---

## 6. Risiken und offene Fragen

### Risiken

1. **Löschen von Adressen im Lager** (K9) kann ERP-Belege verwaisen lassen, wenn
   der Kern die ERP-Verweise nicht als Daten kennt.
2. **Offener Rechnungsordner** (K4), wenn die Sperre mit ins ERP wandert.
3. **Zwei Zähler** machen DDL-Fehler wahrscheinlicher (falscher Zähler,
   vergessene Zuordnung, ERP-Schritte an Kern-Tabellen wie v45). Gegenmittel: `edition-compat` und je ein Test, dass
   `upgrade_statements` keine ERP-Tabellen nennt.
4. **Wartungsaufwand:** jede Funktion braucht eine Zuordnung, die CI-Zeit steigt
   um rund 60 %, Fehler „kompiliert nur mit ERP“ landen sonst erst im Release.
5. **Große Verschiebe-PRs** (4, 5, 8) kollidieren mit allem, was gleichzeitig in
   `api.rs`, `mcp.rs` oder `frontend/` offen ist.
6. **WE/RE-Lücke** (K15): bucht ein Betrieb mit Buchhaltung zeitweise mit der
   Lager-Ausgabe Wareneingänge, fehlen die WE/RE-Buchungen, bis die volle
   Ausgabe sie nachholt (`backfill_goods_receipts`); die volle Ausgabe sollte
   beim Start darauf hinweisen.
7. **Frontend-Tree-Shaking:** bleibt eine statische Kante zu ERP-Code, landet er
   doch im Lager-Bundle; nur die Marker-Suche fängt das.

Das früher hier genannte Risiko „stilles Herabstufen bestehender
Installationen“ entfällt mit der Entscheidung zu den Paketnamen: `elager` bleibt
das volle Programm, die Lager-Ausgabe muss man ausdrücklich wählen.

### Entscheidungen

- **19.12.2026 – Paketnamen:** `elager` bleibt das volle Programm (ERP,
  Standard-Build, daraus `default = ["erp"]`); die schlanke Lager-Ausgabe heißt
  `elager-lager` und wird ohne Feature `erp` gebaut. Bestehende Installationen,
  die sudoers-Regel für `elager-install-deb` und dessen Paketnamen-Prüfung
  bleiben gültig.

### Offene Fragen an den Eigentümer

1. **Standard-Feature:** `default = ["erp"]` folgt aus der Paketentscheidung.
   Offen bleibt nur, ob es dauerhaft so bleibt oder später `cargo build` ohne
   Angabe die Lager-Ausgabe bauen soll.
2. **E-Mail-Liste je Adresse** (`elager_adr_email`): ERP (Empfehlung) oder Lager?
3. **Bestellhistorie je Projekt:** Lager in reduzierter Form (netto, ohne
   Bestellscheine) wie empfohlen, oder ganz ERP?
4. **Betrieb und Bankverbindungen der Adressen:** ganz ERP (Empfehlung)?
   Ebenso das **eigene Profil** (Kontaktdaten als Sachbearbeiter, eigenes
   Postfach): ERP (Empfehlung) oder im Lager sichtbar?
5. **Pflegelinie 0.3:** `release/0.3` ist inhaltlich bereits eine Lager-Ausgabe.
   Soll die künftige Lager-Ausgabe sie ersetzen (dann nur noch eine Pflegelinie
   für beide Stufen statt 0.3/0.4/0.5 nebeneinander), und ab welcher Version gibt
   es zwei Pakete (Vorschlag 0.6)?
6. **Windows:** beide Ausgaben als Setup ausliefern oder auf Windows nur ERP?
7. **Unterfeatures:** reicht `erp` dauerhaft, oder sollen Mail und Buchhaltung
   später einzeln zuschaltbar werden (dann wären es mehr als zwei Pakete)?
8. **Marketing/Website:** eine Vergleichsseite „Lager oder ERP“ auf der Website
   (passt zum Ziel „Community-Produkt“) – gewünscht?
