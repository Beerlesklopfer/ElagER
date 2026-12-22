// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL der ElagER-Erweiterung: Zeitstempel- und Benutzer-Trigger plus Audit.
//!
//! Die Erweiterung ist rein additiv. Neue Objekte tragen das Präfix
//! `elager_`; an den EleLa-Tabellen werden ausschließlich Trigger angelegt,
//! keine Spalten verändert. EleLa arbeitet danach unverändert weiter – seine
//! Schreibzugriffe werden ebenfalls gestempelt und protokolliert.
//!
//! * `elager_meta`    – Version der installierten Erweiterung
//! * `elager_audit`   – Änderungsprotokoll (Zeit, Benutzer, Tabelle, ID, I/U/D)
//! * `elager_session` – nur SQLite: Benutzer der laufenden Transaktion
//! * `elager_cad`     – (ab v2) CAD-Dateien, die direkt an einer Variante hängen
//!   (EleLa hat dafür kein Feld); Zeit/Benutzer und Audit pflegen Trigger
//! * `elager_medium`  – (ab v4) Etikettenrollen und -bänder (Brother QL/PT) mit
//!   ihren Eigenschaften
//! * `elager_drucker` – (ab v4) eingerichtete Etikettendrucker
//! * `elager_etikett` – (ab v4) Etiketten einer Kiste (Inhalt, Kiste, Fach) oder
//!   eines Projekts (Projekt, Gerät) mit ihrem Medium; vor dem Druck prüft
//!   ElagER, ob es eingelegt ist
//! * `elager_fachraster` – (ab v6) Fachraster einer Kiste (1:1): gesperrte,
//!   verbundene und vorne/hinten geteilte Fächer; ab v7 auch ihre Kistenart,
//!   ab v16 die Bezeichnungen der Fächer (`Namen`)
//! * `elager_kistenart` – (ab v7) Kistenvorlagen (z. B. WORKZONE-Koffer) mit
//!   Fächern und Innenmaß des Deckels, für die Inhaltsliste in echter Größe;
//!   ab v10 mit ganzem Raster und Bezugsweg (Lieferant, Bestellnummer, URL, Preis)
//!   ab v13 mit Hauptbild (`Foto_ID`, Bilder in EleLas Tabelle `foto`)
//! * `elager_kistenart_angebot` – (ab v12) Lieferanten (Angebote) einer Kistenvorlage
//! * `elager_datenblatt` – (ab v11) Datenblätter eines Bauteils (gelten für alle
//!   Varianten) oder einer Variante: hochgeladene Datei in der Datenbank oder
//!   Verweis (URL, Pfad); Trigger an `bauteil`/`bauteilvariante` entfernen sie mit
//!   ihrem Besitzer
//! * `elager_rolle`   – (ab v14) Rollen der ElagER-Benutzer mit ihren Rechten
//!   (`bestand`, `teile`, `bestellungen`, `projekte`, `drucken`,
//!   `einstellungen`, `benutzer`); beim Anlegen kommen `admin`, `lager`,
//!   `entwickler`, `buchhaltung` und `lesen` hinein
//! * `elager_benutzer` – (ab v14) Anmeldung an der Oberfläche: Name, Hash des
//!   Kennworts (argon2id, verlässt den Server nie), Rolle, Aktiv
//! * `elager_ordnersperre` – (ab v15) Sperren von Projektordnern gegen
//!   gleichzeitiges Bearbeiten: Ordner (oberster Ordner unter DavSchreibbar),
//!   Benutzer, seit wann, Projekt; bleibt bis zur Freigabe; ab v17 auch
//!   Arbeitsplatz, Client-Kennung und letzte Erneuerung (Sperren von `elager-cli`)
//! * `elager_firmware_release` – (ab v18) Firmware-Freigaben eines Projekts:
//!   Tag `fw-<x.y.z>` im Firmware-Repository, Commit, Notiz, wer und wann, und die
//!   Hardware-Revisionen (`projektversion`), zu denen die Firmware passt
//! * `elager_release_file` – (ab v19) Dateien an Freigaben (Build-Ausgaben wie
//!   Gerber, Bohrdaten, Firmware-Images): Art `hw` (Hardware-Revision,
//!   `projektversion`) oder `fw` (Firmware-Freigabe), Name, Größe, SHA-256, wer
//!   und wann; die Dateien selbst liegen außerhalb der Repositories im Ordner
//!   `releases` des Servers
//! * `elager_cli_sitzung` – (ab v20) Arbeitsplatz-Sitzungen von `elager-cli`:
//!   SHA-256 des Sitzungsschlüssels (nie der Schlüssel selbst), Benutzer,
//!   Arbeitsplatz, Ende und Verlängerungsgrenze; überstehen einen Neustart des Servers
//! * `elager_projekt_papierkorb` – (ab v21) Projekte im Papierkorb: Projekt (ID
//!   und GUID), wann und von wem gelöscht, Ordner im Papierkorb (`.elager-trash/<Schlüssel>`)
//!   und Hinweise; EleLas eigene Spalte `projekt.Geloescht` (Abgleich) bleibt unberührt
//! * `elager_lagerplatz` – (ab v22) Zusatzdaten eines Lagerplatzes (`bauteilkiste`):
//!   Höchstmenge im Fach und, bei einem Platz im Reservelager, sein Stammplatz
//! * `elager_reservekiste` – (ab v22) Kisten, die als Reservelager (Massenlager) dienen
//! * `elager_firma`, `elager_ust_satz`, `elager_nummernkreis`, `elager_rechnung`,
//!   `elager_rechnungpos`, `elager_lieferschein`, `elager_lieferscheinpos` – (ab v23)
//!   Verkauf: eigene Firma, USt-Sätze, Nummernkreise, Rechnungen und Lieferscheine
//!   mit Sperr-Triggern für ausgestellte Belege (siehe `db::ddl_sales`)
//! * `elager_konto_zuordnung` – (ab v24) Konten je Kontenrahmen (SKR03/SKR04) und
//!   Buchungsfall; dazu `elager_firma.Kontenrahmen`
//! * `elager_adr_email`, `elager_rechnung_versand` – (ab v25) E-Mail-Adressen einer
//!   EleLa-Adresse je Zweck (Rechnung, Mahnung, Bestellung …) und das Versandprotokoll von Rechnungen;
//!   dazu die Mail-Vorlagen in `elager_firma`; (ab v26) mit Ansprechpartner für die Anrede
//! * `elager_bestellung`, `elager_bestellungpos`, `elager_bestellung_versand` – (ab v27)
//!   Bestellungen an Lieferanten (Beleg `BE…` aus offenen Zeilen von `bestellen`, PDF,
//!   Versandprotokoll), dazu die Bestell-Mailvorlage in `elager_firma`
//! * `elager_projektlinie`, `elager_projektversion_linie` – (ab v28) Varianten eines
//!   KiCad-Projekts als Git-Zweige `variante/<Name>` nebeneinander (Name, Anzeigename,
//!   Ausgangsstand, eingefroren bei welcher Version) und welche `projektversion` zu
//!   welcher Linie gehört (ohne Zeile: Hauptlinie `main`); dazu die Spalte `Variante`
//!   in `elager_ordnersperre` (Sperre je Linie)
//! * `elager_mailkonto` – (ab v29) Mailkonten (Einstellungen → Mail): Absender, SMTP,
//!   IMAP, Ordner, Zwecke, Standard; Passwörter nur in der elager.ini (`[Mail.<Kurzname>]`)
//! * `elager_linienpos` – (ab v30) Stückliste einer Variante (Linie): Positionen
//!   aus dem Schaltplan des Variantenzweigs mit ihrer Bauteilvariante; die
//!   Stückliste der Hauptlinie bleibt EleLas `projektpos`
//! * `elager_angebot`, `elager_angebotpos`, `elager_angebot_versand`, `elager_angebot_vorgabe` –
//!   (ab v31) Angebote zu EleLas `kosten`/`kostenpos` (`db::ddl_offers`)
//! * `elager_buchung`, `elager_periode` – (ab v32) Buchungsjournal (doppelte
//!   Buchführung, unveränderbar per Trigger) und festgeschriebene Perioden
//!   (`db::ddl_journal`, `domain::journal`)
//! * `elager_projekt_mail`, `elager_mail_ablage` – (ab v33) Mailordner je Projekt
//!   (Schalter, IMAP-Ordner, abgelegte Mails; `db::ddl_projectmail`, `domain::projectmail`)
//! * `elager_mail_link` – (ab v34) Zuordnung von Mails der Mail-App zu Projekt, Rechnung,
//!   Bestellung (`db::ddl_mail`, `domain::mail_links`)
//! * `elager_eingangsbeleg`, `elager_kreditor`, `elager_eingang_mail` – (ab v35); `elager_eingangsbeleg_anhang` (ab v37, Nachweise ab v53)
//!   Eingangsbelege (Ausgaben), Kreditorennummern, abgeholte Mails; dazu
//!   `elager_buchung.Eingangsbeleg_ID` (`db::ddl_incoming`, `domain::incoming`)
//! * `elager_konto` – (ab v38) vollständige Kontenrahmen SKR03/SKR04 mit Typ und
//!   Zeile der Anlage EÜR (`db::ddl_ledger`, `domain::ledger`)
//! * `elager_datev` – (ab v40) Einstellungen des DATEV-Exports: Berater- und
//!   Mandantennummer, Sachkontenlänge, Beginn des Wirtschaftsjahres
//!   (`db::ddl_datev`, `domain::datev`)
//! * `elager_kontoauszug`, `elager_bankumsatz`, `elager_bankumsatz_teil` –
//!   (ab v41) Bankabgleich: importierte Kontoauszüge (CAMT, MT940, PayPal),
//!   ihre Umsätze und die Teile ihrer Zuordnung zu Buchungen (Sammelzahlung,
//!   verknüpfter Geldtransit; nie gelöscht, nur gelöst); Buchungsfall
//!   `saldenvortrag` für die Eröffnungsbuchung (`db::ddl_bank`, `domain::bank`)
//! * `elager_backup` – (ab v42) keine Tabelle: Funktion (PostgreSQL) bzw. Prozedur
//!   (MySQL/MariaDB), die die Datenbank als CSV-Dateien, Schema und Manifest in
//!   einen Ordner des Datenbankservers schreibt (`db::ddl_backup`, `db::backup`);
//!   bei MySQL/MariaDB dazu `elager_backup_objects` (zählt Routinen und Trigger
//!   mit den Rechten des Installierenden)
//! * `elager_buchung.Bewegung_ID` – (ab v43) Wareneingang ohne Rechnung: die
//!   Lagerbewegung einer WE/RE-Buchung (`db::ddl_journal`, `domain::we_re`);
//!   `elager_we_ruecknahme` die Rücknahmen von Wareneingängen (nur anfügen),
//!   `elager_eingangsbeleg.Lieferant_Auftrag` und `.Schlussrechnung`
//!   (`db::ddl_incoming`)
//! * `elager_auftragsbestaetigung`, `elager_auftragsbestaetigung_pos`,
//!   `elager_auftragsbestaetigung_anhang` – (ab v44) Auftragsbestätigungen der
//!   Lieferanten aus dem Postfach, ihre gelesenen Positionen und PDF-Anhänge
//!   (`db::ddl_orderconf`, `domain::orderconf`)
//! * `elager_beleg_bearbeiter`, `elager_mail_vorlage` – (ab v45) Sachbearbeiter
//!   eines Belegs als Schnappschuss (nur anfügen) und die einheitliche
//!   Mail-Fußzeile der Organisation; dazu `elager_benutzer.Anzeigename`,
//!   `.Email`, `.Telefon`, `.Funktion`, `elager_mailkonto.Benutzer_ID`
//!   (persönliches Postfach) und `Konto` in den Versandprotokollen
//!   (`db::ddl_sender`, `domain::clerk`, `domain::mail_footer`)
//! * `elager_projekt_lagerort` – (ab v46) das Fach der Projektkiste eines
//!   Projekts (EleLa kennt nur `projekt.Kiste_ID`), eine Zeile je Projekt
//!   (`db::ddl_location`, `domain::projectlocation`)
//! * `elager_anlage`, `elager_anlage_afa` – (ab v47) Anlagenverzeichnis und
//!   die AfA-Buchungen je Anlage und Jahr (`db::ddl_anlage`,
//!   `domain::fixedassets`)
//! * `elager_vorkasse`, `elager_vorkasse_verrechnung` – (ab v49) Vorkasse an
//!   Lieferanten (geleistete Anzahlungen) mit ihren Buchungen und ihren
//!   Verrechnungen mit freigegebenen Belegen (`db::ddl_vorkasse`,
//!   `domain::prepayment`)
//! * `elager_kundenab`, `elager_kundenabpos`, `elager_kundenab_versand`,
//!   `elager_kundenab_vorgabe`, `elager_kundenab_reservierung`,
//!   `elager_kundenab_rechnung` – (ab v50) Auftragsbestätigungen an Kunden
//!   mit Materialreservierung (`db::ddl_ab`, `domain::customer_ab`)
//! * `elager_anlage_abgang` – (ab v51) Abgänge von Anlagen (Verkauf,
//!   Verschrottung, Verlust/Defekt, Entnahme) mit Restbuchwert, Beleg und
//!   Storno (`db::ddl_abgang`, `domain::disposal`)
//! * `elager_inventur_export` – (ab v52) Protokoll der Inventurlisten-Exporte
//!   (CSV, XLSX, PDF, JSON) mit SHA-256 der Datei, Benutzer und Umfang
//!   (`db::ddl_inventur`, `domain::inventurnachweis`)
//! * `elager_temp`    – Upgrade-Marker (siehe `db::guard`)
//!
//! Versionen: v1 Trigger + Audit, v2 zusätzlich `elager_cad`, v3 `path_hash`
//! als Eindeutigkeit (alle Datenbanken gleich) und ein Trigger auf
//! `bauteilvariante`, der beim Löschen einer Variante (auch durch EleLa) ihre
//! Zuordnungen entfernt; v4 die Tabellen für den Etikettendruck; v5 die
//! Druckeinstellung `Kraeftig` am Medium; v6 `elager_fachraster`; v7 `elager_kistenart`; v8 der Zieldrucker
//! `Drucker_ID` eines gespeicherten Etiketts; v9 die Vorschub-Korrektur `Vorschub` eines Druckers; v10 Raster
//! (`Gesperrt`, `Verbunden`, `Geteilt`) und Bezugsweg (`Lieferant_ID`, `Bestellnr`,
//! `Url`, `Preis`) der Kistenvorlagen (`elager_kistenart`); v11 `elager_datenblatt` mit
//! Aufräum-Triggern an `bauteil` und `bauteilvariante`, dazu der `Produkttyp` einer
//! Kistenvorlage (Typbezeichnung des Herstellers); v12 der `Hersteller_ID` einer
//! Kistenvorlage (`adr`, wie `Lieferant_ID`) mit `Hersteller_Url` (Produktseite) und
//! `elager_kistenart_angebot` (mehrere Lieferanten je Kistenvorlage); v13 das Hauptbild `Foto_ID` einer
//! Kistenvorlage (verweist wie bei EleLas Tabellen auf `foto.ID`); v14 `elager_rolle` und
//! `elager_benutzer` (Anmeldung, Rollen und Rechte); v15 `elager_ordnersperre` (Sperren von
//! Projektordnern); v16 die Fach-Bezeichnungen `Namen` in `elager_fachraster`; v17 `Arbeitsplatz`, `Client_ID` und `Erneuert` in
//! `elager_ordnersperre`; v18 `elager_firmware_release`; v19 `elager_release_file`; v20 `elager_cli_sitzung`; v21 `elager_projekt_papierkorb`; v22 `elager_lagerplatz` und
//! `elager_reservekiste` (Reservelager); v23 die Verkaufstabellen (`db::ddl_sales`); v24 `elager_firma.Kontenrahmen` und `elager_konto_zuordnung`; v25 `elager_adr_email`, `elager_rechnung_versand` und die Mail-Vorlagen in `elager_firma`; v26 Ansprechpartner (`Anrede`, `Vorname`, `Nachname`, `Du`) in `elager_adr_email`; v27 Bestellungen an Lieferanten (`elager_bestellung`, `elager_bestellungpos`, `elager_bestellung_versand`, Mail-Vorlage in `elager_firma`); v28 Projektvarianten (`elager_projektlinie`, `elager_projektversion_linie`, `elager_ordnersperre.Variante`); v29 Mailkonten (`elager_mailkonto`); v30 Stückliste je Variante (`elager_linienpos`); v31 Angebote (`elager_angebot`, `elager_angebotpos`, `elager_angebot_versand`, `elager_angebot_vorgabe`, zu EleLas `kosten`/`kostenpos`); v32 Buchungsjournal (`elager_buchung`, `elager_periode`, Buchungsfälle `umsatzsteuer_19`/`umsatzsteuer_7`); v33 Mailordner je Projekt (`elager_projekt_mail`, `elager_mail_ablage`); v34 Mail-App (`elager_mail_link`, Recht `mail` für admin); v35 Eingangsbelege (`elager_eingangsbeleg`, `elager_kreditor`, `elager_eingang_mail`, `elager_buchung.Eingangsbeleg_ID`, Buchungsfälle der Ausgaben, PayPal, Vorsteuer); v36 Entwürfe von Belegmails (`elager_beleg_entwurf`) und die Signatur je Mailkonto (`elager_mailkonto.Signatur`); v37 Privateinlage, Eigen- und Einlagebelege (`elager_eingangsbeleg.Zahlung_Privat`, `.Art`, `.Positionen`, `elager_eingangsbeleg_anhang`, Buchungsfall `privateinlage`); v38 vollständige Kontenrahmen (`elager_konto`), `elager_buchung.Projekt_ID`, Festschreibung nur lückenlos vorwärts, Buchungsfall `privatentnahme`; v39 `elager_eingangsbeleg.Bezug_ID` (ursprünglicher Beleg einer Lieferantengutschrift); v40 Einstellungen des DATEV-Exports (`elager_datev`); v41 Bankabgleich (`elager_kontoauszug`, `elager_bankumsatz`, `elager_bankumsatz_teil`, Buchungsfall `saldenvortrag`); v42 die Sicherungsprozedur `elager_backup` (PostgreSQL-Funktion bzw. MySQL/MariaDB-Prozedur, `db::ddl_backup`); v43 Wareneingang ohne Rechnung (`elager_buchung.Bewegung_ID`, Buchungsfall `we_re_verrechnung`); v44 Auftragsbestätigungen (`elager_auftragsbestaetigung`, `elager_auftragsbestaetigung_pos`, `elager_auftragsbestaetigung_anhang`); v45 persönlicher Absender, Sachbearbeiter und Mail-Fußzeile (`elager_beleg_bearbeiter`, `elager_mail_vorlage`, Profilspalten in `elager_benutzer`, `elager_mailkonto.Benutzer_ID`, `Konto` in den Versandprotokollen; die Signatur des ersten Mailkontos wird Fußzeile); v46 das Fach der Projektkiste (`elager_projekt_lagerort`); v47 Anlagevermögen (`elager_anlage`, `elager_anlage_afa`, Buchungsfälle `anlage` und `afa`, `db::ddl_anlage`); v48 Kontenrahmen-Verwaltung (`elager_konto.Aktiv`, `.StB_Pruefen`, `.Vorlage_*`, Kennzeichen „Steuerberater prüft“ aus den Bezeichnungen, `db::ddl_konten`); v49 Vorkasse (`elager_vorkasse`, `elager_vorkasse_verrechnung`, Buchungsfall `anzahlung`, `db::ddl_vorkasse`); v50 Auftragsbestätigungen an Kunden (`elager_kundenab`, `elager_kundenabpos`, `elager_kundenab_versand`, `elager_kundenab_vorgabe`, `elager_kundenab_reservierung`, `elager_kundenab_rechnung`, `db::ddl_ab`); v51 Anlagenabgänge (`elager_anlage_abgang`, `elager_rechnungpos.Anlage_ID`, Buchungsfälle `anlage_erloes`, `anlage_abgang`, `anlage_afaa`, `entnahme_gegenstand`, `anlage_entschaedigung`, `db::ddl_abgang`); v52 Protokoll der Inventurlisten-Exporte (`elager_inventur_export`, `db::ddl_inventur`); v53 nachgereichte Nachweise an Eingangsbelegen (`elager_eingangsbeleg_anhang.Nachweis_Nr`, `.Groesse`, `.Erfasst_Am`, `.Bemerkung`, `.Ungueltig_*`; auch an freigegebenen Belegen, nur anfügen, `db::ddl_incoming`). Eine ältere Datenbank wird beim Start (nicht
//! schreibgeschützt) per [`upgrade`] gehoben.
//!
//! Der Benutzer kommt aus der ElagER-Transaktion (PostgreSQL:
//! `set_config('elager.user', …, true)`, MySQL: `@elager_user`, SQLite:
//! `elager_session`). Schreibt ein anderes Programm (z. B. EleLa), wird der
//! Datenbankbenutzer (PostgreSQL/MySQL) bzw. `extern` (SQLite) eingetragen.

use super::{Backend, Db, Schema};
use anyhow::{bail, Result};

pub const DDL_VERSION: i64 = 53;

/// Tabellen, die Trigger erhalten: alle EleLa-Tabellen mit ID, IDGUID,
/// IDGUIDT und AendDatum.
pub fn stamped_tables(schema: &Schema) -> Vec<String> {
    schema
        .tables
        .values()
        .filter(|t| !t.name.to_lowercase().starts_with("elager_"))
        .filter(|t| ["id", "idguid", "idguidt", "aenddatum"].iter().all(|c| t.has(c)))
        .map(|t| t.name.clone())
        .collect()
}

/// Erzeugt die DDL-Anweisungen (einzeln ausführbar) für die Installation:
/// Basis (v1) und Upgrade auf die aktuelle Version.
pub fn install_statements(backend: Backend, tables: &[String]) -> Vec<String> {
    let mut v = base_statements(backend, tables);
    v.extend(upgrade_statements(backend));
    v
}

/// Base of the extension (v1: triggers, audit), ending with `ddl_version` = 1.
pub fn base_statements(backend: Backend, tables: &[String]) -> Vec<String> {
    match backend {
        Backend::Sqlite => sqlite_install(tables),
        Backend::Postgres => pg_install(tables),
        Backend::MySql => mysql_install(tables),
    }
}

pub fn uninstall_statements(backend: Backend, tables: &[String], purge: bool) -> Vec<String> {
    let mut v = Vec::new();
    match backend {
        Backend::Sqlite => {
            for t in tables {
                let l = t.to_lowercase();
                for s in ["ai", "au", "ad"] {
                    v.push(format!("DROP TRIGGER IF EXISTS elager_{l}_{s}"));
                }
            }
            for s in ["ai", "au", "ad", "cleanup"] {
                v.push(format!("DROP TRIGGER IF EXISTS elager_cad_{s}"));
            }
            for s in DATASHEET_TRIGGERS {
                v.push(format!("DROP TRIGGER IF EXISTS {s}"));
            }
        }
        Backend::Postgres => {
            for t in tables {
                let l = t.to_lowercase();
                v.push(format!("DROP TRIGGER IF EXISTS elager_stamp_{l} ON {t}"));
                v.push(format!("DROP TRIGGER IF EXISTS elager_audit_{l} ON {t}"));
            }
            v.push("DROP FUNCTION IF EXISTS elager_stamp()".into());
            v.push("DROP FUNCTION IF EXISTS elager_audit_fn()".into());
            // CASCADE also drops the triggers on elager_cad (works without the table)
            v.push("DROP FUNCTION IF EXISTS elager_cad_stamp() CASCADE".into());
            v.push("DROP FUNCTION IF EXISTS elager_cad_audit_fn() CASCADE".into());
            v.push("DROP FUNCTION IF EXISTS elager_cad_cleanup() CASCADE".into());
            // CASCADE also drops the datasheet cleanup triggers on bauteil/bauteilvariante
            for f in DATASHEET_TRIGGERS {
                v.push(format!("DROP FUNCTION IF EXISTS {f}() CASCADE"));
            }
        }
        Backend::MySql => {
            for t in tables {
                let l = t.to_lowercase();
                for s in ["bi", "bu", "ai", "au", "ad"] {
                    v.push(format!("DROP TRIGGER IF EXISTS elager_{l}_{s}"));
                }
            }
            for s in ["bi", "bu", "ai", "au", "ad", "cleanup"] {
                v.push(format!("DROP TRIGGER IF EXISTS elager_cad_{s}"));
            }
            for s in DATASHEET_TRIGGERS {
                v.push(format!("DROP TRIGGER IF EXISTS {s}"));
            }
        }
    }
    // the sales tables lose their stamp/audit triggers, but keep their lock triggers
    v.extend(super::ddl_sales::uninstall_statements(backend));
    v.extend(super::ddl_offers::uninstall_statements(backend));
    v.extend(super::ddl_journal::uninstall_statements(backend));
    v.extend(super::ddl_mail::uninstall_statements(backend));
    v.extend(super::ddl_incoming::uninstall_statements(backend));
    v.extend(super::ddl_drafts::uninstall_statements(backend));
    v.extend(super::ddl_ledger::uninstall_statements(backend));
    v.extend(super::ddl_datev::uninstall_statements(backend));
    v.extend(super::ddl_bank::uninstall_statements(backend));
    v.extend(super::ddl_backup::uninstall_statements(backend));
    v.extend(super::ddl_orderconf::uninstall_statements(backend));
    v.extend(super::ddl_sender::uninstall_statements(backend));
    v.extend(super::ddl_location::uninstall_statements(backend));
    v.extend(super::ddl_anlage::uninstall_statements(backend));
    v.extend(super::ddl_vorkasse::uninstall_statements(backend));
    v.extend(super::ddl_ab::uninstall_statements(backend));
    v.extend(super::ddl_abgang::uninstall_statements(backend));
    v.extend(super::ddl_inventur::uninstall_statements(backend));
    // elager_cad, the label tables, elager_fachraster, elager_datenblatt, elager_firmware_release,
    // elager_release_file, elager_projekt_papierkorb, elager_lagerplatz, elager_reservekiste, elager_projekt_lagerort (v46), elager_anlage, elager_anlage_afa (v47), elager_vorkasse, elager_vorkasse_verrechnung (v49), the order confirmations to customers (elager_kundenab …, v50), the disposals of fixed assets (elager_anlage_abgang, v51), the export log of the inventory list (elager_inventur_export, v52),
    // elager_projektlinie, elager_projektversion_linie (v28), elager_mailkonto (v29), elager_linienpos (v30),
    // the offer tables (v31), the project mail tables (v33), the mail links (v34), the incoming documents (v35), the journal (v32, bookings are kept for the retention periods) and
    // the sales tables (elager_firma … elager_lieferscheinpos, v23; elager_konto_zuordnung, v24; elager_adr_email, elager_rechnung_versand, v25; elager_bestellung … v27) hold user data and stay,
    // also with purge.
    if purge {
        v.push("DROP TABLE IF EXISTS elager_audit".into());
        v.push("DROP TABLE IF EXISTS elager_session".into());
        // workstation sessions are no user data: everybody logs in again
        v.push("DROP TABLE IF EXISTS elager_cli_sitzung".into());
        v.push("DROP TABLE IF EXISTS elager_meta".into());
    } else {
        v.push("DELETE FROM elager_meta WHERE name = 'ddl_version'".into());
    }
    v
}

pub async fn install(db: &Db) -> Result<usize> {
    let schema = db.schema().await.clone();
    if !schema.is_elela() {
        bail!("Die Datenbank ist keine EleLa-Datenbank – Installation abgebrochen");
    }
    let tables = stamped_tables(&schema);
    // Vorher entfernen, damit eine Neuinstallation (z. B. nach EleLa-Update mit
    // neuen Tabellen) sauber alle Trigger erzeugt.
    if schema.has_table("elager_meta") {
        for s in uninstall_statements(db.backend, &tables, false) {
            db.execute_raw(&s).await?;
        }
    }
    // Base first (ends with ddl_version = 1), then the upgrade under the lock: a
    // failing v2 part leaves a complete v1 that the next server start upgrades.
    run(db, &base_statements(db.backend, &tables)).await?;
    db.reload_schema().await?;
    upgrade(db)
        .await
        .map_err(|e| e.context(format!("Erweiterung v1 installiert, das Upgrade auf v{DDL_VERSION} (Tabellen elager_cad, Etikettendruck, Fachraster, Kistenvorlagen und Datenblätter) ist fehlgeschlagen")))?;
    Ok(tables.len())
}

/// Raises an installed older extension to [`DDL_VERSION`] (v1 → v2: table
/// `elager_cad` with its triggers; v2 → v3: `path_hash`, cleanup trigger; v3 → v4:
/// the label tables; v4 → v5: `elager_medium.Kraeftig`; v5 → v6: `elager_fachraster`;
/// v6 → v7: `elager_kistenart`, `elager_fachraster.Kistenart_ID`; v7 → v8:
/// `elager_etikett.Drucker_ID`; v8 → v9: `elager_drucker.Vorschub`; v9 → v10: grid and
/// procurement columns of `elager_kistenart`; v10 → v11: `elager_datenblatt` with its
/// cleanup triggers; v11 → v12: `elager_kistenart.Hersteller_ID`/`Hersteller_Url`,
/// `elager_kistenart_angebot` with the old procurement fields taken over; v12 → v13:
/// `elager_kistenart.Foto_ID`; v13 → v14: `elager_rolle`, `elager_benutzer`; v14 → v15:
/// `elager_ordnersperre`; v15 → v16: `elager_fachraster.Namen`; v16 → v17: workstation,
/// client id and refresh time of `elager_ordnersperre`; v17 → v18:
/// `elager_firmware_release`; v18 → v19: `elager_release_file`; v19 → v20:
/// `elager_cli_sitzung`; v20 → v21: `elager_projekt_papierkorb`; v21 → v22: `elager_lagerplatz`,
/// `elager_reservekiste`; v22 → v23: the sales tables of `ddl_sales`; v23 → v24:
/// `elager_firma.Kontenrahmen`, `elager_konto_zuordnung`; v24 → v25: `elager_adr_email`,
/// `elager_rechnung_versand`, mail templates of `elager_firma`; v25 → v26:
/// contact columns of `elager_adr_email`; v26 → v27: purchase orders
/// `elager_bestellung`, `elager_bestellungpos`, `elager_bestellung_versand` and
/// their mail template in `elager_firma`; v27 → v28: project variants
/// `elager_projektlinie`, `elager_projektversion_linie`, `elager_ordnersperre.Variante`;
/// v28 → v29: mail accounts `elager_mailkonto` (feat/einstellungen-mail); v29 → v30: the BOM of a
/// variant `elager_linienpos`; v30 → v31: offers `elager_angebot`, `elager_angebotpos`,
/// `elager_angebot_versand`, `elager_angebot_vorgabe`; v31 → v32: the journal `elager_buchung`,
/// `elager_periode`; v32 → v33: project mail folders `elager_projekt_mail`,
/// `elager_mail_ablage`; v33 → v34: the mail app `elager_mail_link`; v34 → v35: incoming documents
/// `elager_eingangsbeleg`, `elager_kreditor`, `elager_eingang_mail`, `elager_buchung.Eingangsbeleg_ID`; …; v44 → v45:
/// personal sender, clerk snapshots and mail footer, see `ddl_sender`; v45 → v46: the compartment of a
/// project's storage location `elager_projekt_lagerort`, see `ddl_location`; v46 → v47: the fixed
/// assets `elager_anlage`, `elager_anlage_afa` and the cases `anlage`/`afa`, see `ddl_anlage`; v47 → v48:
/// the chart administration columns of `elager_konto`, see `ddl_konten`; v48 → v49: the prepayments
/// `elager_vorkasse`, `elager_vorkasse_verrechnung` and the case `anzahlung`, see `ddl_vorkasse`; v49 → v50: the order confirmations to customers, see `ddl_ab`; v50 → v51: the disposals of fixed assets `elager_anlage_abgang`, `elager_rechnungpos.Anlage_ID` and their booking cases, see `ddl_abgang`; v51 → v52: the export log of the inventory list
/// `elager_inventur_export`, see `ddl_inventur`; v52 → v53: the late proofs on incoming documents,
/// columns of `elager_eingangsbeleg_anhang`, see `ddl_incoming`). Does nothing in read-only mode or without
/// installed extension. Runs under a database lock and re-reads the version
/// there (see [`Db::locked_ddl`]), so concurrent starts are safe. Returns the
/// previous version if it upgraded.
pub async fn upgrade(db: &Db) -> Result<Option<i64>> {
    if db.readonly {
        return Ok(None);
    }
    let Some(v) = db.schema().await.elager_ddl_version else { return Ok(None) };
    if v >= DDL_VERSION {
        return Ok(None);
    }
    let res = db.locked_ddl(DDL_VERSION, &upgrade_statements(db.backend)).await;
    // also after a failure: the schema cache must show what is really there
    let reload = db.reload_schema().await;
    let res = res?;
    reload?;
    Ok(res)
}

/// Runs DDL statements (without [`FILL_PATH_HASH`]/[`TRY`] markers: those only
/// run through [`Db::locked_ddl`]). SQLite gets them as one script on one
/// connection: a pooled connection with an older schema cache would treat
/// `DROP TRIGGER IF EXISTS` of a trigger created on another connection as a no-op.
pub async fn run(db: &Db, statements: &[String]) -> Result<()> {
    if statements.iter().any(|s| s == FILL_PATH_HASH || s.starts_with(TRY) || s.starts_with(CHECK)) {
        bail!("DDL mit ElagER-Markern nur über Db::locked_ddl ausführen");
    }
    if db.backend == Backend::Sqlite {
        return db.execute_raw(&statements.join(";\n")).await;
    }
    for s in statements {
        db.execute_raw(s).await?;
    }
    Ok(())
}

/// Statements of the upgrade to the current version (each idempotent).
pub fn upgrade_statements(backend: Backend) -> Vec<String> {
    let mut v = cad_statements(backend);
    v.extend(label_statements(backend));
    v.extend(raster_statements(backend));
    v.extend(datasheet_statements(backend));
    v.extend(user_statements(backend));
    v.extend(folder_lock_statements(backend));
    v.extend(firmware_statements(backend));
    v.extend(release_file_statements(backend));
    v.extend(cli_session_statements(backend));
    v.extend(project_trash_statements(backend));
    v.extend(reserve_statements(backend));
    v.extend(super::ddl_sales::statements(backend));
    v.extend(super::ddl_sales::adr_bank_statements(backend));
    v.extend(project_line_statements(backend));
    v.extend(line_bom_statements(backend));
    // v31: offers on EleLa's kosten/kostenpos (one block, see ddl_offers)
    v.extend(super::ddl_offers::statements(backend));
    // v32: the booking journal (one block, see ddl_journal)
    v.extend(super::ddl_journal::statements(backend));
    // v33: project mail folders (one block, see ddl_projectmail)
    v.extend(super::ddl_projectmail::statements(backend));
    // v34: the mail app (one block, see ddl_mail)
    v.extend(super::ddl_mail::statements(backend));
    // v35: incoming documents (one block, see ddl_incoming; the journal column in ddl_journal);
    // v37: their column Zahlung_Privat and the booking case privateinlage (same block);
    // v39: their column Bezug_ID (same block); v53: the late proofs on elager_eingangsbeleg_anhang (same block)
    v.extend(super::ddl_incoming::statements(backend));
    // v36: drafts of document mails and the signature of mail accounts (see ddl_drafts)
    v.extend(super::ddl_drafts::statements(backend));
    // v38: the full charts of accounts, elager_buchung.Projekt_ID (in ddl_journal), the period order (see ddl_ledger)
    v.extend(super::ddl_ledger::statements(backend));
    // v40: the DATEV export settings (see ddl_datev)
    v.extend(super::ddl_datev::statements(backend));
    // v41: the bank reconciliation (see ddl_bank)
    v.extend(super::ddl_bank::statements(backend));
    // v42: the backup procedure elager_backup (see ddl_backup)
    v.extend(super::ddl_backup::statements(backend));
    // v43: goods received not invoiced – elager_buchung.Bewegung_ID (in ddl_journal) and the case we_re_verrechnung
    v.extend(super::ddl_journal::cases_v43(backend));
    // v44: order confirmations from suppliers (see ddl_orderconf)
    v.extend(super::ddl_orderconf::statements(backend));
    // v45: personal sender, clerk snapshots, the mail footer (see ddl_sender)
    v.extend(super::ddl_sender::statements(backend));
    // v46: the compartment of a project's storage location (see ddl_location)
    v.extend(super::ddl_location::statements(backend));
    // v47: fixed assets and their depreciation (see ddl_anlage; after the full charts of v38)
    v.extend(super::ddl_anlage::statements(backend));
    // v48: the chart administration (see ddl_konten; the columns come with ddl_ledger, the flag after the renames of v47)
    v.extend(super::ddl_konten::statements(backend));
    // v49: prepayments to suppliers (see ddl_vorkasse; after the journal and the full charts)
    v.extend(super::ddl_vorkasse::statements(backend));
    // v50: order confirmations to customers (see ddl_ab; after the prepayments, independent of v48/v49)
    v.extend(super::ddl_ab::statements(backend));
    // v51: disposals of fixed assets (see ddl_abgang; after the asset register, the journal and the chart columns of v48)
    v.extend(super::ddl_abgang::statements(backend));
    // v52: the export log of the inventory list (see ddl_inventur; needs the sales tables' functions)
    v.extend(super::ddl_inventur::statements(backend));
    v.push(KINDS_COLUMNS_CHECK.to_string());
    v.push(RASTER_COLUMNS_CHECK.to_string());
    v.push(FOLDER_LOCK_COLUMNS_CHECK.to_string());
    v.push(FOLDER_LOCK_VARIANT_CHECK.to_string());
    v.push(meta_upsert(backend, DDL_VERSION));
    v
}

pub async fn uninstall(db: &Db, purge: bool) -> Result<()> {
    let schema = db.schema().await.clone();
    if !schema.has_table("elager_meta") {
        bail!("ElagER-Erweiterung ist nicht installiert");
    }
    for s in uninstall_statements(db.backend, &stamped_tables(&schema), purge) {
        db.execute_raw(&s).await?;
    }
    db.reload_schema().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// SQLite
// ---------------------------------------------------------------------------

const SQ_NOW: &str = "strftime('%Y-%m-%d %H:%M:%f','now','localtime')";
const SQ_DELPHI: &str = "(julianday('now','localtime') - 2415018.5)";
const SQ_USER: &str = "COALESCE((SELECT username FROM elager_session LIMIT 1), 'extern')";
const SQ_GUID: &str = "'{' || upper(hex(randomblob(4))) || '-' || upper(hex(randomblob(2))) || '-4' || \
    substr(upper(hex(randomblob(2))), 2) || '-' || substr('89AB', 1 + (abs(random()) % 4), 1) || \
    substr(upper(hex(randomblob(2))), 2) || '-' || upper(hex(randomblob(6))) || '}'";

fn sqlite_install(tables: &[String]) -> Vec<String> {
    let mut v = vec![
        "CREATE TABLE IF NOT EXISTS elager_meta (name VARCHAR(50) NOT NULL PRIMARY KEY, val INTEGER, txt VARCHAR(250))".to_string(),
        "CREATE TABLE IF NOT EXISTS elager_session (username VARCHAR(100))".to_string(),
        "INSERT INTO elager_session (username) SELECT NULL WHERE NOT EXISTS (SELECT 1 FROM elager_session)".to_string(),
        "CREATE TABLE IF NOT EXISTS elager_audit (ID INTEGER NOT NULL PRIMARY KEY, ts DATETIME NOT NULL, \
         username VARCHAR(100), tabelle VARCHAR(50) NOT NULL, row_id INTEGER, op CHAR(1) NOT NULL, idguid VARCHAR(38))".to_string(),
        "CREATE INDEX IF NOT EXISTS elager_audit_tab_IX ON elager_audit(tabelle, row_id)".to_string(),
        "CREATE INDEX IF NOT EXISTS elager_audit_ts_IX ON elager_audit(ts)".to_string(),
    ];
    for t in tables {
        v.extend(sqlite_stamp_triggers(t));
    }
    v.push(meta_upsert(Backend::Sqlite, 1));
    v
}

/// Stamp (AendDatum, IDGUID, IDGUIDT) and audit triggers of one table on SQLite,
/// named as `schema::stamp_trigger` expects (`elager_<table>_ai/_au/_ad`).
pub(super) fn sqlite_stamp_triggers(t: &str) -> Vec<String> {
    let mut v = Vec::new();
    let l = t.to_lowercase();
    // Nach INSERT fehlende Pflegefelder ergänzen und protokollieren.
    v.push(format!(
        "CREATE TRIGGER elager_{l}_ai AFTER INSERT ON {t} BEGIN \
         UPDATE {t} SET AendDatum = COALESCE(NEW.AendDatum, {SQ_NOW}), \
           IDGUID = COALESCE(NEW.IDGUID, {SQ_GUID}), \
           IDGUIDT = COALESCE(NEW.IDGUIDT, {SQ_DELPHI}) \
         WHERE ID = NEW.ID AND (NEW.AendDatum IS NULL OR NEW.IDGUID IS NULL OR NEW.IDGUIDT IS NULL); \
         INSERT INTO elager_audit (ts, username, tabelle, row_id, op, idguid) \
           VALUES ({SQ_NOW}, {SQ_USER}, '{l}', NEW.ID, 'I', (SELECT IDGUID FROM {t} WHERE ID = NEW.ID)); \
         END"
    ));
    // Nach UPDATE: AendDatum/IDGUIDT nachführen, falls der Schreiber es nicht tat.
    // Die Ergänzung aus dem INSERT-Trigger (IDGUID war NULL) wird nicht doppelt protokolliert.
    v.push(format!(
        "CREATE TRIGGER elager_{l}_au AFTER UPDATE ON {t} \
         WHEN NOT (OLD.IDGUID IS NULL AND NEW.IDGUID IS NOT NULL) BEGIN \
         UPDATE {t} SET AendDatum = {SQ_NOW}, IDGUIDT = {SQ_DELPHI} \
           WHERE ID = NEW.ID AND NEW.AendDatum IS OLD.AendDatum; \
         INSERT INTO elager_audit (ts, username, tabelle, row_id, op, idguid) \
           VALUES ({SQ_NOW}, {SQ_USER}, '{l}', NEW.ID, 'U', NEW.IDGUID); \
         END"
    ));
    v.push(format!(
        "CREATE TRIGGER elager_{l}_ad AFTER DELETE ON {t} BEGIN \
         INSERT INTO elager_audit (ts, username, tabelle, row_id, op, idguid) \
           VALUES ({SQ_NOW}, {SQ_USER}, '{l}', OLD.ID, 'D', OLD.IDGUID); \
         END"
    ));
    v
}

/// Sets `ddl_version`, never lowering it: a (re)installed base (v1) must not mark
/// a newer database as v1 if the following upgrade fails.
fn meta_upsert(backend: Backend, version: i64) -> String {
    let head = format!("INSERT INTO elager_meta (name, val, txt) VALUES ('ddl_version', {version}, 'ElageR Trigger/Audit')");
    match backend {
        Backend::Sqlite => format!("{head} ON CONFLICT(name) DO UPDATE SET val = MAX(COALESCE(val, 0), excluded.val)"),
        Backend::Postgres => format!("{head} ON CONFLICT (name) DO UPDATE SET val = GREATEST(elager_meta.val, EXCLUDED.val)"),
        Backend::MySql => format!("{head} ON DUPLICATE KEY UPDATE val = GREATEST(COALESCE(val, 0), VALUES(val))"),
    }
}

// ---------------------------------------------------------------------------
// elager_medium, elager_drucker (v4): label printing
// ---------------------------------------------------------------------------

/// Label media and printers. They follow EleLa's conventions (ID, IDGUID,
/// IDGUIDT, AendDatum, Bezeichnung), so the generic endpoints keep them like
/// EleLa's own tables; ElagER fills the maintenance fields itself. They have no
/// stamp/audit triggers (`stamped_tables` leaves `elager_*` out): their changes
/// do not appear in `elager_audit`.
///
/// `elager_medium`: Serie QL/PT; Art (endlos, gestanzt, tze, hse …); Material
/// (Papier, Film, Karton …); Breite/Laenge in mm (Laenge NULL = endless);
/// Druckfarben (schwarz, schwarz-rot); Farbe (text on background); Klebend,
/// Abloesbar, Ausschneiden (labels to be cut out by hand), Umriss (print the
/// outline by default), Kraeftig (v5: heat every spot twice, for cardboard;
/// NULL = automatic from material/ausschneiden); Variante_GUID optionally links the consumable to a
/// part variant in stock.
///
/// `elager_drucker`: Serie, Modell (from the interface), Anschluss (usb,
/// seriell, netz), Adresse (USB serial number, serial port, host[:port]),
/// Medium_ID, Verwendung (the label kinds it prints, comma separated: kanban,
/// kiste, fach …; each kind on one printer at most), Aktiv and (v9) Vorschub,
/// the tape the printer really feeds in percent of the nominal length (NULL = 100).
///
/// `elager_etikett`: the labels of a box or project (Tabelle 'kiste' |
/// 'projekt', Ref_ID, Ref_GUID = the owner's IDGUID: a label left behind by a
/// box deleted elsewhere never shows up at a new box with the same ID), one per Art (kiste: inhalt = contents grid, kiste = box
/// label, fach = compartment labels; projekt: projekt, geraet = device plate)
/// with Medium_ID, Umriss (print the outline; NULL = the medium's default) and
/// Breite/Hoehe of the label in mm (NULL = from the medium) and (v8) Drucker_ID,
/// the printer it goes to (NULL = the one meant for its kind). Removed with its box.
pub fn label_statements(backend: Backend) -> Vec<String> {
    let (id, real, ts) = match backend {
        Backend::Sqlite => ("ID INTEGER NOT NULL PRIMARY KEY", "REAL", "DATETIME"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "DOUBLE PRECISION", "TIMESTAMP(3)"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "DOUBLE", "DATETIME(3)"),
    };
    let common = format!("{id}, IDGUID VARCHAR(38), IDGUIDT {real}, AendDatum {ts}");
    // utf8mb4 explicitly: an old latin1 MySQL database must not lose umlauts
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS elager_medium ({common}, Bezeichnung VARCHAR(50) NOT NULL, \
             Serie VARCHAR(4) NOT NULL, Art VARCHAR(20), Material VARCHAR(30), Breite {real}, Laenge {real}, \
             Druckfarben VARCHAR(20), Farbe VARCHAR(50), Klebend SMALLINT, Abloesbar SMALLINT, \
             Ausschneiden SMALLINT, Umriss SMALLINT, Kraeftig SMALLINT, Variante_GUID VARCHAR(38), Info VARCHAR(255)){cs}"
        ),
        // v5: print setting of the medium on a v4 table (fails harmlessly where the column exists)
        match backend {
            Backend::Postgres => "ALTER TABLE elager_medium ADD COLUMN IF NOT EXISTS Kraeftig SMALLINT".into(),
            _ => format!("{TRY}ALTER TABLE elager_medium ADD COLUMN Kraeftig SMALLINT"),
        },
        format!(
            "CREATE TABLE IF NOT EXISTS elager_drucker ({common}, Bezeichnung VARCHAR(100) NOT NULL, \
             Serie VARCHAR(4), Modell VARCHAR(50), Anschluss VARCHAR(10), Adresse VARCHAR(200), \
             Medium_ID INTEGER, Verwendung VARCHAR(50), Aktiv SMALLINT, Info VARCHAR(255), Vorschub {real}){cs}"
        ),
        // v9: the feed correction on an older table (fails harmlessly where the column exists)
        match backend {
            Backend::Postgres => "ALTER TABLE elager_drucker ADD COLUMN IF NOT EXISTS Vorschub DOUBLE PRECISION".into(),
            _ => format!("{TRY}ALTER TABLE elager_drucker ADD COLUMN Vorschub {real}"),
        },
        format!(
            "CREATE TABLE IF NOT EXISTS elager_etikett ({common}, Tabelle VARCHAR(20) NOT NULL, Ref_ID INTEGER NOT NULL, Ref_GUID VARCHAR(38), Art VARCHAR(20) NOT NULL, \
             Medium_ID INTEGER, Umriss SMALLINT, Breite {real}, Hoehe {real}, Info VARCHAR(255), Drucker_ID INTEGER){cs}"
        ),
        // v8: the label's printer on an older table (fails harmlessly where the column exists)
        match backend {
            Backend::Postgres => "ALTER TABLE elager_etikett ADD COLUMN IF NOT EXISTS Drucker_ID INTEGER".into(),
            _ => format!("{TRY}ALTER TABLE elager_etikett ADD COLUMN Drucker_ID INTEGER"),
        },
        // one label per owner and kind; MySQL lacks CREATE INDEX IF NOT EXISTS
        match backend {
            Backend::MySql => format!("{TRY}CREATE UNIQUE INDEX elager_etikett_ix ON elager_etikett (Tabelle, Ref_ID, Art)"),
            _ => "CREATE UNIQUE INDEX IF NOT EXISTS elager_etikett_ix ON elager_etikett (Tabelle, Ref_ID, Art)".into(),
        },
    ]
}

// ---------------------------------------------------------------------------
// elager_fachraster (v6): compartment grid of a box
// ---------------------------------------------------------------------------

/// `elager_fachraster`: at most one row per box (Kiste_ID, Kiste_GUID = the
/// box's IDGUID: a row left behind by a box deleted elsewhere never shows up at
/// a new box with the same ID). Gesperrt: blocked compartment numbers ("44 45
/// 46"); Verbunden: joins as top left-bottom right ("3-4 11-13"); Geteilt:
/// compartments split front/back ("15 16"); Kistenart_ID (v7): the box's kind
/// (`elager_kistenart`); Namen (v16): the designations of its compartments as a
/// JSON object keyed by compartment number (`{"43": "ESP8266"}`), independent of
/// what lies inside. See `domain::fachraster`. Removed with its box.
///
/// `elager_kistenart` (v7): kinds of boxes with their compartments (Spalten ×
/// Zeilen) and the inner size of the lid in mm (Deckel_Breite × Deckel_Hoehe),
/// for the contents list printed at real size. Like the label tables without
/// stamp/audit triggers. v10: a kind is a box template: its whole grid
/// (Gesperrt, Verbunden, Geteilt as in `elager_fachraster`, copied to a box the
/// template is assigned to) and where to get the box (Lieferant_ID = `adr`,
/// Bestellnr, Url, Preis); v11 the maker's type designation (Produkttyp), v12
/// the maker (Hersteller_ID = `adr`), v13 the main picture (Foto_ID = `foto`,
/// EleLa's picture convention, see `domain::photos`).
pub fn raster_statements(backend: Backend) -> Vec<String> {
    let (id, real, ts) = match backend {
        Backend::Sqlite => ("ID INTEGER NOT NULL PRIMARY KEY", "REAL", "DATETIME"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "DOUBLE PRECISION", "TIMESTAMP(3)"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "DOUBLE", "DATETIME(3)"),
    };
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    let mut v = vec![
        format!(
            "CREATE TABLE IF NOT EXISTS elager_fachraster ({id}, IDGUID VARCHAR(38), IDGUIDT {real}, AendDatum {ts}, \
             Kiste_ID INTEGER NOT NULL, Kiste_GUID VARCHAR(38), Gesperrt VARCHAR(1000), Verbunden VARCHAR(2000), Geteilt VARCHAR(1000)){cs}"
        ),
        match backend {
            Backend::MySql => format!("{TRY}CREATE UNIQUE INDEX elager_fachraster_ix ON elager_fachraster (Kiste_ID)"),
            _ => "CREATE UNIQUE INDEX IF NOT EXISTS elager_fachraster_ix ON elager_fachraster (Kiste_ID)".into(),
        },
        // v7: the box's kind on a v6 table (fails harmlessly where the column exists)
        match backend {
            Backend::Postgres => "ALTER TABLE elager_fachraster ADD COLUMN IF NOT EXISTS Kistenart_ID INTEGER".into(),
            _ => format!("{TRY}ALTER TABLE elager_fachraster ADD COLUMN Kistenart_ID INTEGER"),
        },
        // v16: the compartments' designations (fails harmlessly where the column exists);
        // MySQL's TEXT ends at 64 KiB, too little for a full 100 × 100 grid of 100
        // characters each (4 bytes in utf8mb4), so MEDIUMTEXT (16 MiB) there
        match backend {
            Backend::Postgres => "ALTER TABLE elager_fachraster ADD COLUMN IF NOT EXISTS Namen TEXT".into(),
            Backend::MySql => format!("{TRY}ALTER TABLE elager_fachraster ADD COLUMN Namen MEDIUMTEXT"),
            Backend::Sqlite => format!("{TRY}ALTER TABLE elager_fachraster ADD COLUMN Namen TEXT"),
        },
        format!(
            "CREATE TABLE IF NOT EXISTS elager_kistenart ({id}, IDGUID VARCHAR(38), IDGUIDT {real}, AendDatum {ts}, \
             Bezeichnung VARCHAR(100) NOT NULL, Spalten INTEGER, Zeilen INTEGER, Deckel_Breite {real}, Deckel_Hoehe {real}, Info VARCHAR(255)){cs}"
        ),
    ];
    // v10: the template's grid and procurement (fail harmlessly where the column exists)
    for (col, ty) in [
        ("Gesperrt", "VARCHAR(1000)"),
        ("Verbunden", "VARCHAR(2000)"),
        ("Geteilt", "VARCHAR(1000)"),
        ("Lieferant_ID", "INTEGER"),
        ("Bestellnr", "VARCHAR(100)"),
        ("Url", "VARCHAR(500)"),
        ("Preis", real),
        // v11: the maker's type designation, to reorder the very same box
        ("Produkttyp", "VARCHAR(100)"),
        // v12: the maker of the box (address, like Lieferant_ID) and its product page
        ("Hersteller_ID", "INTEGER"),
        ("Hersteller_Url", "VARCHAR(500)"),
        // v13: the main picture (foto.ID), like EleLa's tables
        ("Foto_ID", "INTEGER"),
    ] {
        v.push(match backend {
            Backend::Postgres => format!("ALTER TABLE elager_kistenart ADD COLUMN IF NOT EXISTS {col} {ty}"),
            _ => format!("{TRY}ALTER TABLE elager_kistenart ADD COLUMN {col} {ty}"),
        });
    }
    v.extend(box_offer_statements(backend));
    v
}

/// After the TRY `ADD COLUMN`s of `elager_kistenart` (MySQL, SQLite): all of
/// them must exist, else the version stays where it was (see [`CHECK`]).
pub const KINDS_COLUMNS_CHECK: &str = "-- elager:check Spalten von elager_kistenart fehlen nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\n\
    SELECT Gesperrt, Verbunden, Geteilt, Lieferant_ID, Bestellnr, Url, Preis, Produkttyp, Hersteller_ID, Hersteller_Url, Foto_ID FROM elager_kistenart WHERE 1 = 0";

/// After the TRY `ADD COLUMN`s of `elager_fachraster` (MySQL, SQLite): they
/// must exist, else the version stays where it was (see [`CHECK`]).
pub const RASTER_COLUMNS_CHECK: &str = "-- elager:check Spalten von elager_fachraster fehlen nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\n\
    SELECT Kistenart_ID, Namen FROM elager_fachraster WHERE 1 = 0";

/// Name of the `elager_meta` row set once the single procurement fields of the
/// templates were taken over into `elager_kistenart_angebot` (v12).
pub const BOX_OFFERS_MIGRATED: &str = "kistenart_angebot";

/// `elager_kistenart_angebot` (v12): the suppliers of a box template, 1:n like
/// the supplier offers of a variant (`bauteiladr`): Lieferant_ID (`adr`),
/// Bestellnr, Url (order link), Preis (per pack), VPE (pieces per pack), Info.
/// Removed with its template (foreign key ON DELETE CASCADE where enforced,
/// and by `domain::boxoffers`). Like the label tables without stamp/audit
/// triggers. Once (marker [`BOX_OFFERS_MIGRATED`]) the old single fields of
/// `elager_kistenart` are taken over: with a supplier, Url/Bestellnr/Preis
/// become its offer; without a supplier the Url is the maker's product page
/// (Hersteller_Url) and Bestellnr/Preis, if any, an offer without supplier.
/// The old columns stay for older readers.
pub fn box_offer_statements(backend: Backend) -> Vec<String> {
    // SQLite: AUTOINCREMENT, so an ID is never given again after a delete (a
    // stale page must not delete a newer file under the same ID)
    let (id, real, ts, big) = match backend {
        Backend::Sqlite => ("ID INTEGER PRIMARY KEY AUTOINCREMENT", "REAL", "DATETIME", "INTEGER"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "DOUBLE PRECISION", "TIMESTAMP(3)", "BIGINT"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "DOUBLE", "DATETIME(3)", "BIGINT"),
    };
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    let m = BOX_OFFERS_MIGRATED;
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{m}')");
    let has_supplier = "COALESCE(a.Lieferant_ID, 0) > 0";
    // the change date of a migrated offer, local time like the triggers write it
    let now = match backend {
        Backend::Sqlite => SQ_NOW,
        Backend::Postgres => "localtimestamp(3)",
        Backend::MySql => "NOW(3)",
    };
    let mut v = vec![
        format!(
            "CREATE TABLE IF NOT EXISTS elager_kistenart_angebot ({id}, IDGUID VARCHAR(38), IDGUIDT {real}, AendDatum {ts}, \
             Kistenart_ID {big} NOT NULL, Lieferant_ID INTEGER, Bestellnr VARCHAR(100), Url VARCHAR(500), Preis {real}, VPE {real}, Info VARCHAR(255), \
             FOREIGN KEY (Kistenart_ID) REFERENCES elager_kistenart (ID) ON DELETE CASCADE){cs}"
        ),
    ];
    // MySQL indexes the foreign key column itself; a second index would be a duplicate
    if backend != Backend::MySql {
        v.push("CREATE INDEX IF NOT EXISTS elager_kistenart_angebot_ix ON elager_kistenart_angebot (Kistenart_ID)".into());
    }
    v.extend([
        // once: the single fields become the first offer (Url only with a supplier) ...
        format!(
            "INSERT INTO elager_kistenart_angebot (AendDatum, Kistenart_ID, Lieferant_ID, Bestellnr, Url, Preis) \
             SELECT {now}, a.ID, CASE WHEN {has_supplier} THEN a.Lieferant_ID END, NULLIF(TRIM(a.Bestellnr), ''), \
             CASE WHEN {has_supplier} THEN NULLIF(TRIM(a.Url), '') END, CASE WHEN a.Preis > 0 THEN a.Preis END \
             FROM elager_kistenart a WHERE ({has_supplier} OR TRIM(a.Bestellnr) <> '' OR a.Preis > 0) AND {todo} \
             AND NOT EXISTS (SELECT 1 FROM elager_kistenart_angebot o WHERE o.Kistenart_ID = a.ID)"
        ),
        // ... and without a supplier the Url is the maker's product page
        format!(
            "UPDATE elager_kistenart SET Hersteller_Url = TRIM(Url) \
             WHERE COALESCE(Lieferant_ID, 0) <= 0 AND TRIM(Url) <> '' AND Hersteller_Url IS NULL AND {todo}"
        ),
        format!("INSERT INTO elager_meta (name, val, txt) SELECT '{m}', 1, 'Bezug der Kistenvorlagen übernommen' FROM (SELECT 1 AS x) d WHERE {todo}"),
    ]);
    v
}

// ---------------------------------------------------------------------------
// elager_rolle, elager_benutzer (v14): login and roles
// ---------------------------------------------------------------------------

/// Name of the `elager_meta` row set once the default roles were created (v14):
/// a default role the admin deleted does not come back with the next upgrade.
pub const ROLES_SEEDED: &str = "rollen";

/// `elager_rolle`: Name (unique, also case-insensitive: checked by `auth`),
/// Rechte (comma separated rights, see `auth::Right`; reading needs none), Info.
///
/// `elager_benutzer`: the users who log in to the GUI. Name (unique like the
/// role's), Passwort_Hash (argon2id PHC string; read only by `auth`, never
/// sent out), Rolle_ID (`elager_rolle`), Aktiv, Letzte_Anmeldung, Info. Like the
/// label tables without stamp/audit triggers. EleLa's own `storeuser` is
/// unrelated. Once (marker [`ROLES_SEEDED`]) the default roles are created.
pub fn user_statements(backend: Backend) -> Vec<String> {
    // SQLite: AUTOINCREMENT, so an ID is never given again after a delete (a
    // stale page must not delete a newer file under the same ID)
    let (id, real, ts, big) = match backend {
        Backend::Sqlite => ("ID INTEGER PRIMARY KEY AUTOINCREMENT", "REAL", "DATETIME", "INTEGER"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "DOUBLE PRECISION", "TIMESTAMP(3)", "BIGINT"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "DOUBLE", "DATETIME(3)", "BIGINT"),
    };
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    let now = match backend {
        Backend::Sqlite => SQ_NOW,
        Backend::Postgres => "localtimestamp(3)",
        Backend::MySql => "NOW(3)",
    };
    // unique without regard to case, as the app checks it: MySQL's default
    // collation already folds case, SQLite/PostgreSQL index LOWER(Name)
    let unique = |table: &str| match backend {
        Backend::MySql => format!("{TRY}CREATE UNIQUE INDEX {table}_name_ix ON {table} (Name)"),
        _ => format!("CREATE UNIQUE INDEX IF NOT EXISTS {table}_name_ix ON {table} (LOWER(Name))"),
    };
    let m = ROLES_SEEDED;
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{m}')");
    let mut v = vec![
        format!(
            "CREATE TABLE IF NOT EXISTS elager_rolle ({id}, IDGUID VARCHAR(38), IDGUIDT {real}, AendDatum {ts}, \
             Name VARCHAR(50) NOT NULL, Rechte VARCHAR(255), Info VARCHAR(255)){cs}"
        ),
        unique("elager_rolle"),
        format!(
            "CREATE TABLE IF NOT EXISTS elager_benutzer ({id}, IDGUID VARCHAR(38), IDGUIDT {real}, AendDatum {ts}, \
             Name VARCHAR(50) NOT NULL, Passwort_Hash VARCHAR(255) NOT NULL, Rolle_ID {big}, Aktiv SMALLINT, \
             Letzte_Anmeldung {ts}, Info VARCHAR(255)){cs}"
        ),
        unique("elager_benutzer"),
    ];
    for (name, rights, info) in crate::auth::DEFAULT_ROLES {
        let rights = crate::auth::rights_text(rights);
        v.push(format!(
            "INSERT INTO elager_rolle (AendDatum, Name, Rechte, Info) SELECT {now}, '{name}', '{rights}', '{info}' FROM (SELECT 1 AS x) d \
             WHERE {todo} AND NOT EXISTS (SELECT 1 FROM elager_rolle r WHERE LOWER(r.Name) = '{name}')"
        ));
    }
    v.push(format!("INSERT INTO elager_meta (name, val, txt) SELECT '{m}', 1, 'Standardrollen angelegt' FROM (SELECT 1 AS x) d WHERE {todo}"));
    v
}

// ---------------------------------------------------------------------------
// elager_ordnersperre (v15): locks of project folders
// ---------------------------------------------------------------------------

/// `elager_ordnersperre`: one row per locked project folder (the top-level folder
/// below a `[Dateien] DavSchreibbar` folder, see `domain::folderlocks`). Ordner is
/// the canonical local path, Ordner_Hash its SHA-256 (hex) and unique: a second
/// lock of the same folder fails in the database, also between two servers.
/// Benutzer/Benutzer_ID name the holder, Seit when it was taken, Projekt_ID the
/// project whose folder it is (if one was found then). v17: Arbeitsplatz (the
/// holder's workstation), Client_ID (the client instance) and Erneuert (last
/// refresh) of a lock taken by a client such as `elager-cli`; NULL for locks of
/// KiCad lock files and the GUI. No expiry: a row stays until the holder or an
/// administrator releases it. Like the label tables without stamp/audit triggers.
pub fn folder_lock_statements(backend: Backend) -> Vec<String> {
    // SQLite: AUTOINCREMENT, so an ID is never given again after a delete (a
    // stale page must not delete a newer file under the same ID)
    let (id, real, ts, big) = match backend {
        Backend::Sqlite => ("ID INTEGER PRIMARY KEY AUTOINCREMENT", "REAL", "DATETIME", "INTEGER"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "DOUBLE PRECISION", "TIMESTAMP(3)", "BIGINT"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "DOUBLE", "DATETIME(3)", "BIGINT"),
    };
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    let mut v = vec![
        format!(
            "CREATE TABLE IF NOT EXISTS elager_ordnersperre ({id}, IDGUID VARCHAR(38), IDGUIDT {real}, AendDatum {ts}, \
             Ordner VARCHAR(1000) NOT NULL, Ordner_Hash VARCHAR(64) NOT NULL, Benutzer VARCHAR(50) NOT NULL, \
             Benutzer_ID {big}, Seit {ts} NOT NULL, Projekt_ID INTEGER, Info VARCHAR(255)){cs}"
        ),
        match backend {
            Backend::MySql => format!("{TRY}CREATE UNIQUE INDEX elager_ordnersperre_ux ON elager_ordnersperre (Ordner_Hash)"),
            _ => "CREATE UNIQUE INDEX IF NOT EXISTS elager_ordnersperre_ux ON elager_ordnersperre (Ordner_Hash)".to_string(),
        },
    ];
    // v17: workstation, client id and last refresh of a lock taken by a client
    // (elager-cli); fail harmlessly where the column exists
    for (col, ty) in [("Arbeitsplatz", "VARCHAR(100)"), ("Client_ID", "VARCHAR(64)"), ("Erneuert", ts)] {
        v.push(match backend {
            Backend::Postgres => format!("ALTER TABLE elager_ordnersperre ADD COLUMN IF NOT EXISTS {col} {ty}"),
            _ => format!("{TRY}ALTER TABLE elager_ordnersperre ADD COLUMN {col} {ty}"),
        });
    }
    v
}

/// After the TRY `ADD COLUMN`s of `elager_ordnersperre` (MySQL, SQLite): they
/// must exist, else the version stays where it was (see [`CHECK`]).
pub const FOLDER_LOCK_COLUMNS_CHECK: &str = "-- elager:check Spalten von elager_ordnersperre fehlen nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\n\
    SELECT Arbeitsplatz, Client_ID, Erneuert FROM elager_ordnersperre WHERE 1 = 0";

// ---------------------------------------------------------------------------
// elager_firmware_release (v18): firmware releases of a project
// ---------------------------------------------------------------------------

/// `elager_firmware_release`: one row per firmware release ("Firmware freigeben",
/// `domain::firmware`). Projekt_ID is the original project (the row with
/// `ID_ID_Version` NULL, the key of the firmware repository), Projekt_GUID its
/// `IDGUID` (a project ID reused after a delete must not inherit the releases;
/// the repository keeps it as `elager.projectGuid`), Tag the annotated
/// tag `fw-<x.y.z>` ElagER made in that repository (unique per project), Version
/// its `x.y.z`, Commit_Sha the tagged commit, Notiz the note, Erstellt_Von and
/// Erstellt_Am who released it and when. Hardware lists the compatible hardware
/// revisions as `projektversion` IDs of the same project, separated by commas
/// (`12,15`; empty: none named). Like the label tables without stamp/audit triggers.
pub fn firmware_statements(backend: Backend) -> Vec<String> {
    let (id, real, ts) = match backend {
        Backend::Sqlite => ("ID INTEGER NOT NULL PRIMARY KEY", "REAL", "DATETIME"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "DOUBLE PRECISION", "TIMESTAMP(3)"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "DOUBLE", "DATETIME(3)"),
    };
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS elager_firmware_release ({id}, IDGUID VARCHAR(38), IDGUIDT {real}, AendDatum {ts}, \
             Projekt_ID INTEGER NOT NULL, Projekt_GUID VARCHAR(38), Tag VARCHAR(40) NOT NULL, Version VARCHAR(32) NOT NULL, Commit_Sha VARCHAR(64) NOT NULL, \
             Notiz VARCHAR(2000), Erstellt_Von VARCHAR(50), Erstellt_Am {ts} NOT NULL, Hardware VARCHAR(1000)){cs}"
        ),
        match backend {
            Backend::MySql => format!("{TRY}CREATE UNIQUE INDEX elager_firmware_release_ux ON elager_firmware_release (Projekt_ID, Tag)"),
            _ => "CREATE UNIQUE INDEX IF NOT EXISTS elager_firmware_release_ux ON elager_firmware_release (Projekt_ID, Tag)".to_string(),
        },
    ]
}

// ---------------------------------------------------------------------------
// elager_release_file (v19): files attached to releases
// ---------------------------------------------------------------------------

/// `elager_release_file`: one row per file attached to a release
/// (`releasefiles`). Art is `hw` (a hardware revision: Ref_ID is the
/// `projektversion.ID`) or `fw` (a firmware release: Ref_ID is the
/// `elager_firmware_release.ID`); Projekt_ID the original project (the row with
/// `ID_ID_Version` NULL), Projekt_GUID and Ref_GUID the `IDGUID`s of project and
/// release (an ID reused after a delete must not inherit the files; the files
/// lie in folders named by these GUIDs). Dateiname is the sanitized name, unique
/// per release (case-insensitive, checked by ElagER), Groesse the size in bytes,
/// Sha256 the checksum (hex), Mime the type served, Notiz an optional note,
/// Erstellt_Von and Erstellt_Am who uploaded it and when. The file content is not
/// in the database: it lies below the server's `releases` folder. Like the label
/// tables without stamp/audit triggers.
pub fn release_file_statements(backend: Backend) -> Vec<String> {
    // SQLite: AUTOINCREMENT, so an ID is never given again after a delete (a
    // stale page must not delete a newer file under the same ID)
    let (id, real, ts, big) = match backend {
        Backend::Sqlite => ("ID INTEGER PRIMARY KEY AUTOINCREMENT", "REAL", "DATETIME", "INTEGER"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "DOUBLE PRECISION", "TIMESTAMP(3)", "BIGINT"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "DOUBLE", "DATETIME(3)", "BIGINT"),
    };
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS elager_release_file ({id}, IDGUID VARCHAR(38), IDGUIDT {real}, AendDatum {ts}, \
             Art VARCHAR(2) NOT NULL, Projekt_ID INTEGER NOT NULL, Projekt_GUID VARCHAR(38), Ref_ID INTEGER NOT NULL, Ref_GUID VARCHAR(38), \
             Dateiname VARCHAR(200) NOT NULL, Groesse {big} NOT NULL, Sha256 VARCHAR(64) NOT NULL, Mime VARCHAR(100), \
             Notiz VARCHAR(500), Erstellt_Von VARCHAR(50), Erstellt_Am {ts} NOT NULL){cs}"
        ),
        match backend {
            Backend::MySql => format!("{TRY}CREATE INDEX elager_release_file_ref ON elager_release_file (Art, Projekt_ID, Ref_ID)"),
            _ => "CREATE INDEX IF NOT EXISTS elager_release_file_ref ON elager_release_file (Art, Projekt_ID, Ref_ID)".to_string(),
        },
    ]
}

// ---------------------------------------------------------------------------
// elager_cli_sitzung (v20): workstation sessions of elager-cli
// ---------------------------------------------------------------------------

/// `elager_cli_sitzung`: one row per workstation session (`elager-cli login`,
/// see `auth`). Hash is the SHA-256 (hex) of the session secret – the secret
/// itself is never stored, a copy of the table opens no session; unique.
/// Benutzer_ID the `elager_benutzer.ID`, Arbeitsplatz the workstation label,
/// Erstellt, Ablauf (end) and Erneuerbar_Bis (renewal limit) in Unix seconds
/// (UTC, no time zone questions between the backends). Rows past Ablauf are
/// deleted at the server start and with every login; a new password or a
/// disabled user deletes the user's rows. No IDGUID/AendDatum: nothing outside
/// ElagER reads or syncs it. Without stamp/audit triggers like the label tables.
pub fn cli_session_statements(backend: Backend) -> Vec<String> {
    let (id, big) = match backend {
        Backend::Sqlite => ("ID INTEGER PRIMARY KEY AUTOINCREMENT", "INTEGER"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "BIGINT"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "BIGINT"),
    };
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS elager_cli_sitzung ({id}, Hash VARCHAR(64) NOT NULL, Benutzer_ID {big} NOT NULL, \
             Arbeitsplatz VARCHAR(100), Erstellt {big} NOT NULL, Ablauf {big} NOT NULL, Erneuerbar_Bis {big} NOT NULL){cs}"
        ),
        match backend {
            Backend::MySql => format!("{TRY}CREATE UNIQUE INDEX elager_cli_sitzung_ux ON elager_cli_sitzung (Hash)"),
            _ => "CREATE UNIQUE INDEX IF NOT EXISTS elager_cli_sitzung_ux ON elager_cli_sitzung (Hash)".to_string(),
        },
    ]
}

// ---------------------------------------------------------------------------
// elager_projekt_papierkorb (v21): projects in the trash
// ---------------------------------------------------------------------------

/// `elager_projekt_papierkorb`: one row per project in the trash
/// (`domain::projecttrash`). Projekt_ID and Projekt_GUID name the original
/// project row (`ID_ID_Version` NULL); a row counts only while both match, so a
/// project ID given again after a delete in EleLa is never taken for trashed.
/// Schluessel is the folder `.elager-trash/<Schluessel>` its files went to,
/// Geloescht_Am/Geloescht_Von when and by whom (ElagER's clock, local time),
/// Notiz what stayed where it was. EleLa's own `projekt.Geloescht` (a tombstone
/// for EleLa's sync) is not used. Without stamp/audit triggers like the label
/// tables; stays with `--purge` (user data).
pub fn project_trash_statements(backend: Backend) -> Vec<String> {
    let (id, ts) = match backend {
        Backend::Sqlite => ("ID INTEGER PRIMARY KEY AUTOINCREMENT", "DATETIME"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "TIMESTAMP(3)"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "DATETIME(3)"),
    };
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS elager_projekt_papierkorb ({id}, Projekt_ID INTEGER NOT NULL, Projekt_GUID VARCHAR(38), \
             Bezeichnung VARCHAR(100), Schluessel VARCHAR(120) NOT NULL, Geloescht_Am {ts} NOT NULL, Geloescht_Von VARCHAR(100), \
             Notiz VARCHAR(2000)){cs}"
        ),
        match backend {
            Backend::MySql => format!("{TRY}CREATE INDEX elager_projekt_papierkorb_ix ON elager_projekt_papierkorb (Projekt_ID)"),
            _ => "CREATE INDEX IF NOT EXISTS elager_projekt_papierkorb_ix ON elager_projekt_papierkorb (Projekt_ID)".to_string(),
        },
    ]
}

// ---------------------------------------------------------------------------
// elager_projektlinie, elager_projektversion_linie (v28): project variants
// ---------------------------------------------------------------------------

/// `elager_projektlinie`: the lines of a KiCad project (`domain::variants`).
/// Projekt_ID/Projekt_GUID name the original project row (`ID_ID_Version`
/// NULL); a row counts only while both match (an ID given again after a delete
/// in EleLa never inherits variants). Name is `main` (only to keep the display
/// name of the main line) or the name of a variant (git branch
/// `variante/<Name>`, tags `v<Version>-<Name>-<Rev>`); Name_Klein its lower
/// case form, unique per project ID (Projekt_ID, Name_Klein): rows a former
/// project with the same ID but another GUID left behind are removed before a
/// new row of this project is written (`domain::variants::create`,
/// `set_display_name`), and reads join the project by ID *and* GUID.
/// Anzeigename an optional name shown in the
/// GUI ("BPI"), Basis/Basis_Commit what the variant was created from (tag or
/// line head and its commit), ProjektVersion_ID the version the variant is
/// frozen at (NULL: editable; the main line keeps EleLa's
/// `projekt.ProjektVersion_ID`), Erstellt_Von/Erstellt_Am who created it and
/// when.
///
/// `elager_projektversion_linie`: the line a `projektversion` row belongs to
/// (Linie_ID = `elager_projektlinie.ID`); a version without a row here belongs
/// to the main line. EleLa's tables get no column.
///
/// v28 also adds `elager_ordnersperre.Variante`: a lock of a variant line
/// (NULL: the main line, the project folder itself). Without stamp/audit
/// triggers like the label tables; the tables stay with `--purge` (user data).
pub fn project_line_statements(backend: Backend) -> Vec<String> {
    let (id, ts) = match backend {
        Backend::Sqlite => ("ID INTEGER PRIMARY KEY AUTOINCREMENT", "DATETIME"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "TIMESTAMP(3)"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "DATETIME(3)"),
    };
    let big = if backend == Backend::Sqlite { "INTEGER" } else { "BIGINT" };
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    let index = |unique: bool, name: &str, table: &str, cols: &str| {
        let u = if unique { "UNIQUE " } else { "" };
        match backend {
            Backend::MySql => format!("{TRY}CREATE {u}INDEX {name} ON {table} ({cols})"),
            _ => format!("CREATE {u}INDEX IF NOT EXISTS {name} ON {table} ({cols})"),
        }
    };
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS elager_projektlinie ({id}, AendDatum {ts}, Projekt_ID INTEGER NOT NULL, Projekt_GUID VARCHAR(38), \
             Name VARCHAR(32) NOT NULL, Name_Klein VARCHAR(32) NOT NULL, Anzeigename VARCHAR(50), Basis VARCHAR(100), Basis_Commit VARCHAR(64), \
             ProjektVersion_ID INTEGER, Erstellt_Von VARCHAR(100), Erstellt_Am {ts}){cs}"
        ),
        index(true, "elager_projektlinie_ux", "elager_projektlinie", "Projekt_ID, Name_Klein"),
        format!("CREATE TABLE IF NOT EXISTS elager_projektversion_linie ({id}, ProjektVersion_ID INTEGER NOT NULL, Linie_ID {big} NOT NULL, Projekt_ID INTEGER NOT NULL){cs}"),
        index(true, "elager_projektversion_linie_ux", "elager_projektversion_linie", "ProjektVersion_ID"),
        index(false, "elager_projektversion_linie_ix", "elager_projektversion_linie", "Linie_ID"),
        match backend {
            Backend::Postgres => "ALTER TABLE elager_ordnersperre ADD COLUMN IF NOT EXISTS Variante VARCHAR(32)".to_string(),
            _ => format!("{TRY}ALTER TABLE elager_ordnersperre ADD COLUMN Variante VARCHAR(32)"),
        },
    ]
}

// ---------------------------------------------------------------------------
// elager_linienpos (v30): the bill of materials of a variant line
// ---------------------------------------------------------------------------

/// `elager_linienpos`: the BOM positions of a variant (Linie_ID =
/// `elager_projektlinie.ID`, Projekt_ID the original project), imported from
/// the schematic of the variant's branch (`domain::linebom`). The columns
/// carry the names of EleLa's `projektpos` they stand for (Symbol, Wert,
/// Gehause, Bezeichnung, ArtikelNr, Menge, Kennz, Bauteil_ID,
/// BauteilVariante_ID, Art, Verwandt), so the availability check reads both
/// the same way; Quelle_Commit is the commit of the branch the import read.
/// The main line keeps its BOM in `projektpos`. Rows go with their variant
/// (`domain::variants::delete`). Without stamp/audit triggers like the other
/// variant tables; stays with `--purge` (user data).
///
/// Its own step (v30), apart from the v28 tables: renumbering it only means
/// changing [`LINE_BOM_DDL_VERSION`] and the version list above.
pub fn line_bom_statements(backend: Backend) -> Vec<String> {
    let (id, ts, real) = match backend {
        Backend::Sqlite => ("ID INTEGER PRIMARY KEY AUTOINCREMENT", "DATETIME", "REAL"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "TIMESTAMP(3)", "DOUBLE PRECISION"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "DATETIME(3)", "DOUBLE"),
    };
    let big = if backend == Backend::Sqlite { "INTEGER" } else { "BIGINT" };
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    let index = |name: &str, table: &str, cols: &str| match backend {
        Backend::MySql => format!("{TRY}CREATE INDEX {name} ON {table} ({cols})"),
        _ => format!("CREATE INDEX IF NOT EXISTS {name} ON {table} ({cols})"),
    };
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS elager_linienpos ({id}, AendDatum {ts}, Projekt_ID INTEGER NOT NULL, Linie_ID {big} NOT NULL, \
             Kennz INTEGER, Symbol VARCHAR(50), Bezeichnung VARCHAR(255), Wert VARCHAR(255), Gehause VARCHAR(100), ArtikelNr VARCHAR(100), \
             Menge {real}, Bauteil_ID INTEGER, BauteilVariante_ID INTEGER, Art INTEGER, Verwandt INTEGER, Quelle_Commit VARCHAR(64), \
             Erstellt_Von VARCHAR(100)){cs}"
        ),
        index("elager_linienpos_ix", "elager_linienpos", "Linie_ID"),
    ]
}

/// Extension version that brings `elager_linienpos`.
pub const LINE_BOM_DDL_VERSION: i64 = 30;

/// After the TRY `ADD COLUMN Variante` (MySQL, SQLite): it must exist.
pub const FOLDER_LOCK_VARIANT_CHECK: &str = "-- elager:check Spalte Variante von elager_ordnersperre fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\n\
    SELECT Variante FROM elager_ordnersperre WHERE 1 = 0";

// ---------------------------------------------------------------------------
// elager_lagerplatz, elager_reservekiste (v22): reserve stock (bulk store)
// ---------------------------------------------------------------------------

/// `elager_lagerplatz`: ElagER's own data of a storage place (`bauteilkiste`,
/// EleLa has no column for it), one row per place (unique Bauteilkiste_ID).
/// Bauteilkiste_GUID is the place's IDGUID: a row left behind by a place deleted
/// elsewhere (EleLa) never shows up at a new place with the same ID.
/// Hoechstmenge: the most pieces the compartment holds (NULL = no limit); a
/// booking in with split fills the place up to it and puts the rest into the
/// reserve. Stammplatz_ID/Stammplatz_GUID: on a place in a reserve box, the home
/// place it refills (`domain::reserve`). Without stamp/audit triggers like the
/// label tables; stays with `--purge` (user data).
///
/// `elager_reservekiste`: boxes (`kiste`) flagged as reserve store (Massenlager),
/// one row per box (unique Kiste_ID), Kiste_GUID as above.
pub fn reserve_statements(backend: Backend) -> Vec<String> {
    let (id, real) = match backend {
        Backend::Sqlite => ("ID INTEGER PRIMARY KEY AUTOINCREMENT", "REAL"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "DOUBLE PRECISION"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "DOUBLE"),
    };
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    let index = |name: &str, table: &str, col: &str| match backend {
        Backend::MySql => format!("{TRY}CREATE UNIQUE INDEX {name} ON {table} ({col})"),
        _ => format!("CREATE UNIQUE INDEX IF NOT EXISTS {name} ON {table} ({col})"),
    };
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS elager_lagerplatz ({id}, Bauteilkiste_ID INTEGER NOT NULL, Bauteilkiste_GUID VARCHAR(38), \
             Hoechstmenge {real}, Stammplatz_ID INTEGER, Stammplatz_GUID VARCHAR(38)){cs}"
        ),
        index("elager_lagerplatz_ux", "elager_lagerplatz", "Bauteilkiste_ID"),
        format!("CREATE TABLE IF NOT EXISTS elager_reservekiste ({id}, Kiste_ID INTEGER NOT NULL, Kiste_GUID VARCHAR(38)){cs}"),
        index("elager_reservekiste_ux", "elager_reservekiste", "Kiste_ID"),
    ]
}

// ---------------------------------------------------------------------------
// elager_datenblatt (v11): datasheets of a part or a variant
// ---------------------------------------------------------------------------

/// Cleanup triggers of `elager_datenblatt` on EleLa's tables (on PostgreSQL each
/// with a trigger function of the same name, removed with it).
const DATASHEET_TRIGGERS: [&str; 2] = ["elager_datenblatt_bt_cleanup", "elager_datenblatt_bv_cleanup"];

/// `elager_datenblatt`: datasheets, 1:n. An entry belongs either to a part
/// (Bauteil_ID, Bauteil_GUID = the part's IDGUID; valid for all its variants) or
/// to one variant (Variante_ID, Variante_GUID), never both: the GUIDs keep an
/// entry left behind by an owner deleted elsewhere away from a new row with the
/// same ID. It is either a file stored in the database (Daten with Dateiname,
/// Mime, Groesse in bytes and Sha256 as hex) or a reference (Url: http(s) URL or
/// a path as EleLa stores it), never both; Bezeichnung and Info describe it.
/// Owner and kind are checked by `domain::datasheets`. Like the label tables
/// without stamp/audit triggers. Two AFTER DELETE triggers on `bauteil` and
/// `bauteilvariante` remove the datasheets with their owner, also when EleLa
/// deletes it.
pub fn datasheet_statements(backend: Backend) -> Vec<String> {
    let (id, real, ts, big, blob) = match backend {
        Backend::Sqlite => ("ID INTEGER NOT NULL PRIMARY KEY", "REAL", "DATETIME", "INTEGER", "BLOB"),
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "DOUBLE PRECISION", "TIMESTAMP(3)", "BIGINT", "BYTEA"),
        Backend::MySql => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "DOUBLE", "DATETIME(3)", "BIGINT", "LONGBLOB"),
    };
    let cs = if backend == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    let mut v = vec![format!(
        "CREATE TABLE IF NOT EXISTS elager_datenblatt ({id}, IDGUID VARCHAR(38), IDGUIDT {real}, AendDatum {ts}, \
         Bauteil_ID INTEGER, Bauteil_GUID VARCHAR(38), Variante_ID INTEGER, Variante_GUID VARCHAR(38), \
         Bezeichnung VARCHAR(255), Dateiname VARCHAR(255), Mime VARCHAR(100), Groesse {big}, Sha256 VARCHAR(64), \
         Daten {blob}, Url VARCHAR(1000), Info VARCHAR(255)){cs}"
    )];
    for (ix, col) in [("elager_datenblatt_bt_ix", "Bauteil_ID"), ("elager_datenblatt_bv_ix", "Variante_ID")] {
        v.push(match backend {
            Backend::MySql => format!("{TRY}CREATE INDEX {ix} ON elager_datenblatt ({col})"),
            _ => format!("CREATE INDEX IF NOT EXISTS {ix} ON elager_datenblatt ({col})"),
        });
    }
    let [bt, bv] = DATASHEET_TRIGGERS;
    match backend {
        Backend::Sqlite => v.extend([
            format!("DROP TRIGGER IF EXISTS {bt}"),
            format!("CREATE TRIGGER {bt} AFTER DELETE ON bauteil BEGIN DELETE FROM elager_datenblatt WHERE Bauteil_ID = OLD.ID; END"),
            format!("DROP TRIGGER IF EXISTS {bv}"),
            format!("CREATE TRIGGER {bv} AFTER DELETE ON bauteilvariante BEGIN DELETE FROM elager_datenblatt WHERE Variante_ID = OLD.ID; END"),
        ]),
        // One function per table. The triggers are created only where missing: a
        // DROP/CREATE on every upgrade would take a SHARE ROW EXCLUSIVE lock on
        // EleLa's tables each time (CREATE TRIGGER needs it once; the upgrade runs
        // under ElagER's DDL lock, see `Db::locked_ddl`).
        Backend::Postgres => {
            for (trig, table, col) in [(bt, "bauteil", "bauteil_id"), (bv, "bauteilvariante", "variante_id")] {
                v.push(format!(
                    r#"CREATE OR REPLACE FUNCTION {trig}() RETURNS trigger LANGUAGE plpgsql AS $f$
BEGIN
  DELETE FROM elager_datenblatt WHERE {col} = OLD.id;
  RETURN NULL;
END
$f$"#
                ));
                v.push(format!(
                    r#"DO $d$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_trigger WHERE tgname = '{trig}' AND tgrelid = '{table}'::regclass) THEN
    CREATE TRIGGER {trig} AFTER DELETE ON {table} FOR EACH ROW EXECUTE FUNCTION {trig}();
  END IF;
END
$d$"#
                ));
            }
        }
        // further AFTER DELETE triggers next to the audit one: MySQL 5.7.2+ / MariaDB 10.2.3+
        Backend::MySql => v.extend([
            format!("DROP TRIGGER IF EXISTS {bt}"),
            format!("CREATE TRIGGER {bt} AFTER DELETE ON bauteil FOR EACH ROW DELETE FROM elager_datenblatt WHERE Bauteil_ID = OLD.ID"),
            format!("DROP TRIGGER IF EXISTS {bv}"),
            format!("CREATE TRIGGER {bv} AFTER DELETE ON bauteilvariante FOR EACH ROW DELETE FROM elager_datenblatt WHERE Variante_ID = OLD.ID"),
        ]),
    }
    v
}

// ---------------------------------------------------------------------------
// elager_cad (v2, v3): CAD files linked directly to a variant
// ---------------------------------------------------------------------------

/// Marker in a DDL list: [`Db::locked_ddl`](super::Db::locked_ddl) fills
/// `elager_cad.path_hash` here (SHA-256 of the normalised path, computed by
/// ElagER; duplicates by that key keep the oldest row). `db ddl` prints a note.
pub const FILL_PATH_HASH: &str = "-- elager:fill_path_hash";

/// Prefix marking a statement that may fail because its object already exists
/// or is already gone (MySQL lacks `IF [NOT] EXISTS` there; SQLite for ADD
/// COLUMN). Never used for PostgreSQL, whose failed statement ends the transaction.
pub const TRY: &str = "-- elager:try\n";

/// Prefix of a check after [`TRY`] steps: `CHECK` + message + newline + a query
/// that fails if what the TRY steps should have created is missing (e.g. an
/// `ADD COLUMN` that failed for another reason than "exists"). On failure the
/// message is logged and the upgrade stops before the version is raised.
pub const CHECK: &str = "-- elager:check ";

/// Table `elager_cad` with its triggers. Like at the EleLa tables, the triggers
/// fill the maintenance columns (`ts`, `username`) and write `elager_audit`
/// (`idguid` = the variant's GUID); the application writes neither.
///
/// v3: uniqueness by `path_hash` (SHA-256 hex of the normalised path, the same
/// on all databases) instead of the path itself, and a trigger on
/// `bauteilvariante` that removes the links of a variant deleted by any program
/// (EleLa knows nothing of `elager_cad`). Every statement is idempotent; the
/// upgrade works from v1 (no table) and v2 (table without `path_hash`).
pub fn cad_statements(backend: Backend) -> Vec<String> {
    match backend {
        Backend::Sqlite => sqlite_cad(),
        Backend::Postgres => pg_cad(),
        Backend::MySql => mysql_cad(),
    }
}

/// Links of variants that no longer exist (deleted by EleLa before v3).
const CAD_ORPHANS: &str = "DELETE FROM elager_cad WHERE NOT EXISTS \
    (SELECT 1 FROM bauteilvariante v WHERE v.IDGUID = elager_cad.variante_guid)";

fn sqlite_cad() -> Vec<String> {
    let audit = |op: &str, rec: &str| {
        format!(
            "INSERT INTO elager_audit (ts, username, tabelle, row_id, op, idguid) \
             VALUES ({SQ_NOW}, {SQ_USER}, 'elager_cad', {rec}.ID, '{op}', {rec}.variante_guid);"
        )
    };
    let mut v = vec![
        "CREATE TABLE IF NOT EXISTS elager_cad (ID INTEGER NOT NULL PRIMARY KEY, variante_guid VARCHAR(38) NOT NULL, \
         path VARCHAR(500) NOT NULL, path_hash VARCHAR(64), kind VARCHAR(20), bemerkung VARCHAR(255), ts DATETIME, \
         username VARCHAR(100))"
            .to_string(),
    ];
    // the migration below must not stamp or audit the rows it touches
    for s in ["ai", "au", "ad"] {
        v.push(format!("DROP TRIGGER IF EXISTS elager_cad_{s}"));
    }
    v.extend([
        format!("{TRY}ALTER TABLE elager_cad ADD COLUMN path_hash VARCHAR(64)"),
        FILL_PATH_HASH.to_string(),
        // v2: unique by path; an early development build also had a separate index
        "DROP INDEX IF EXISTS elager_cad_UX".to_string(),
        "DROP INDEX IF EXISTS elager_cad_var_IX".to_string(),
        "CREATE UNIQUE INDEX IF NOT EXISTS elager_cad_hash_UX ON elager_cad(variante_guid, path_hash)".to_string(),
        CAD_ORPHANS.to_string(),
        format!(
            "CREATE TRIGGER elager_cad_ai AFTER INSERT ON elager_cad BEGIN \
             UPDATE elager_cad SET ts = COALESCE(NEW.ts, {SQ_NOW}), username = COALESCE(NEW.username, {SQ_USER}) \
             WHERE ID = NEW.ID AND (NEW.ts IS NULL OR NEW.username IS NULL); {} END",
            audit("I", "NEW")
        ),
        // the completion by the INSERT trigger (ts was NULL) is not logged twice
        format!(
            "CREATE TRIGGER elager_cad_au AFTER UPDATE ON elager_cad \
             WHEN NOT (OLD.ts IS NULL AND NEW.ts IS NOT NULL) BEGIN \
             UPDATE elager_cad SET ts = {SQ_NOW}, username = {SQ_USER} WHERE ID = NEW.ID AND NEW.ts IS OLD.ts; {} END",
            audit("U", "NEW")
        ),
        format!("CREATE TRIGGER elager_cad_ad AFTER DELETE ON elager_cad BEGIN {} END", audit("D", "OLD")),
        "DROP TRIGGER IF EXISTS elager_cad_cleanup".to_string(),
        "CREATE TRIGGER elager_cad_cleanup AFTER DELETE ON bauteilvariante BEGIN \
         DELETE FROM elager_cad WHERE variante_guid = OLD.IDGUID; END"
            .to_string(),
    ]);
    v
}

const PG_USER: &str = "COALESCE(NULLIF(current_setting('elager.user', true), ''), current_user)";

fn pg_cad() -> Vec<String> {
    vec![
        "CREATE TABLE IF NOT EXISTS elager_cad (id BIGSERIAL PRIMARY KEY, variante_guid VARCHAR(38) NOT NULL, \
         path VARCHAR(500) NOT NULL, path_hash VARCHAR(64), kind VARCHAR(20), bemerkung VARCHAR(255), ts TIMESTAMP(3), \
         username VARCHAR(100))"
            .to_string(),
        // the migration below must not stamp or audit the rows it touches
        "DROP TRIGGER IF EXISTS elager_stamp_elager_cad ON elager_cad".to_string(),
        "DROP TRIGGER IF EXISTS elager_audit_elager_cad ON elager_cad".to_string(),
        "ALTER TABLE elager_cad ADD COLUMN IF NOT EXISTS path_hash VARCHAR(64)".to_string(),
        FILL_PATH_HASH.to_string(),
        "ALTER TABLE elager_cad DROP CONSTRAINT IF EXISTS elager_cad_ux".to_string(),
        "DROP INDEX IF EXISTS elager_cad_var_ix".to_string(),
        "CREATE UNIQUE INDEX IF NOT EXISTS elager_cad_hash_ux ON elager_cad(variante_guid, path_hash)".to_string(),
        CAD_ORPHANS.to_string(),
        format!(
            r#"CREATE OR REPLACE FUNCTION elager_cad_stamp() RETURNS trigger LANGUAGE plpgsql AS $f$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.ts IS NULL THEN NEW.ts := localtimestamp(3); END IF;
    IF NEW.username IS NULL THEN NEW.username := {PG_USER}; END IF;
  ELSIF NEW.ts IS NOT DISTINCT FROM OLD.ts THEN
    NEW.ts := localtimestamp(3);
    NEW.username := {PG_USER};
  END IF;
  RETURN NEW;
END
$f$"#
        ),
        format!(
            r#"CREATE OR REPLACE FUNCTION elager_cad_audit_fn() RETURNS trigger LANGUAGE plpgsql AS $f$
DECLARE
  rid bigint;
  gid varchar;
BEGIN
  IF TG_OP = 'DELETE' THEN rid := OLD.id; gid := OLD.variante_guid; ELSE rid := NEW.id; gid := NEW.variante_guid; END IF;
  INSERT INTO elager_audit (ts, username, tabelle, row_id, op, idguid)
    VALUES (localtimestamp(3), {PG_USER}, TG_TABLE_NAME, rid, left(TG_OP, 1), gid);
  RETURN NULL;
END
$f$"#
        ),
        "CREATE TRIGGER elager_stamp_elager_cad BEFORE INSERT OR UPDATE ON elager_cad FOR EACH ROW EXECUTE FUNCTION elager_cad_stamp()"
            .to_string(),
        "CREATE TRIGGER elager_audit_elager_cad AFTER INSERT OR UPDATE OR DELETE ON elager_cad FOR EACH ROW EXECUTE FUNCTION elager_cad_audit_fn()"
            .to_string(),
        r#"CREATE OR REPLACE FUNCTION elager_cad_cleanup() RETURNS trigger LANGUAGE plpgsql AS $f$
BEGIN
  IF OLD.idguid IS NOT NULL THEN
    DELETE FROM elager_cad WHERE variante_guid = OLD.idguid;
  END IF;
  RETURN NULL;
END
$f$"#
            .to_string(),
        "DROP TRIGGER IF EXISTS elager_cad_cleanup ON bauteilvariante".to_string(),
        "CREATE TRIGGER elager_cad_cleanup AFTER DELETE ON bauteilvariante FOR EACH ROW EXECUTE FUNCTION elager_cad_cleanup()".to_string(),
    ]
}

fn mysql_cad() -> Vec<String> {
    let user = "COALESCE(@elager_user, CURRENT_USER())";
    let mut v = vec![
        // utf8mb4 explicitly: an old latin1 database must not lose characters of paths
        "CREATE TABLE IF NOT EXISTS elager_cad (ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, variante_guid VARCHAR(38) NOT NULL, \
         path VARCHAR(500) NOT NULL, path_hash VARCHAR(64), kind VARCHAR(20), bemerkung VARCHAR(255), ts DATETIME(3), \
         username VARCHAR(100)) DEFAULT CHARSET=utf8mb4"
            .to_string(),
    ];
    // the migration below must not stamp or audit the rows it touches
    for s in ["bi", "bu", "ai", "au", "ad"] {
        v.push(format!("DROP TRIGGER IF EXISTS elager_cad_{s}"));
    }
    v.extend([
        format!("{TRY}ALTER TABLE elager_cad ADD COLUMN path_hash VARCHAR(64)"),
        FILL_PATH_HASH.to_string(),
        // v2: unique by a 191-character prefix of the path, which mixed up long paths
        format!("{TRY}DROP INDEX elager_cad_UX ON elager_cad"),
        format!("{TRY}CREATE UNIQUE INDEX elager_cad_hash_UX ON elager_cad(variante_guid, path_hash)"),
        CAD_ORPHANS.to_string(),
        format!(
            "CREATE TRIGGER elager_cad_bi BEFORE INSERT ON elager_cad FOR EACH ROW BEGIN \
             IF NEW.ts IS NULL THEN SET NEW.ts = NOW(3); END IF; \
             IF NEW.username IS NULL THEN SET NEW.username = {user}; END IF; \
             END"
        ),
        format!(
            "CREATE TRIGGER elager_cad_bu BEFORE UPDATE ON elager_cad FOR EACH ROW BEGIN \
             IF NEW.ts <=> OLD.ts THEN SET NEW.ts = NOW(3); SET NEW.username = {user}; END IF; \
             END"
        ),
    ]);
    for (s, ev, op, rec) in [("ai", "INSERT", "I", "NEW"), ("au", "UPDATE", "U", "NEW"), ("ad", "DELETE", "D", "OLD")] {
        v.push(format!(
            "CREATE TRIGGER elager_cad_{s} AFTER {ev} ON elager_cad FOR EACH ROW \
             INSERT INTO elager_audit (ts, username, tabelle, row_id, op, idguid) \
             VALUES (NOW(3), {user}, 'elager_cad', {rec}.ID, '{op}', {rec}.variante_guid)"
        ));
    }
    // a second AFTER DELETE trigger next to the audit one: MySQL 5.7.2+ / MariaDB 10.2.3+
    v.push("DROP TRIGGER IF EXISTS elager_cad_cleanup".to_string());
    v.push(
        "CREATE TRIGGER elager_cad_cleanup AFTER DELETE ON bauteilvariante FOR EACH ROW \
         DELETE FROM elager_cad WHERE variante_guid = OLD.IDGUID"
            .to_string(),
    );
    v
}

// ---------------------------------------------------------------------------
// PostgreSQL
// ---------------------------------------------------------------------------

/// Generic PostgreSQL stamp function (AendDatum, IDGUID, IDGUIDT; columns are
/// unquoted, hence lower case) under the name `name`.
pub(super) fn pg_stamp_fn(name: &str) -> String {
    format!(
        r#"CREATE OR REPLACE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS $f$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.idguid IS NULL THEN
      NEW.idguid := '{{' || upper(md5(random()::text || clock_timestamp()::text)::uuid::text) || '}}';
    END IF;
    IF NEW.aenddatum IS NULL THEN NEW.aenddatum := localtimestamp(3); END IF;
    IF NEW.idguidt IS NULL THEN
      NEW.idguidt := extract(epoch FROM (NEW.aenddatum::timestamp - timestamp '1899-12-30')) / 86400.0;
    END IF;
  ELSIF NEW.aenddatum IS NOT DISTINCT FROM OLD.aenddatum THEN
    NEW.aenddatum := localtimestamp(3);
    NEW.idguidt := extract(epoch FROM (localtimestamp(3) - timestamp '1899-12-30')) / 86400.0;
  END IF;
  RETURN NEW;
END
$f$"#
    )
}

/// Generic PostgreSQL audit function (writes `elager_audit`) under the name `name`.
pub(super) fn pg_audit_fn(name: &str) -> String {
    format!(
        r#"CREATE OR REPLACE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS $f$
DECLARE
  rid integer;
  gid varchar;
BEGIN
  IF TG_OP = 'DELETE' THEN rid := OLD.id; gid := OLD.idguid; ELSE rid := NEW.id; gid := NEW.idguid; END IF;
  INSERT INTO elager_audit (ts, username, tabelle, row_id, op, idguid)
    VALUES (localtimestamp(3), COALESCE(NULLIF(current_setting('elager.user', true), ''), current_user),
            TG_TABLE_NAME, rid, left(TG_OP, 1), gid);
  RETURN NULL;
END
$f$"#
    )
}

fn pg_install(tables: &[String]) -> Vec<String> {
    let mut v = vec![
        "CREATE TABLE IF NOT EXISTS elager_meta (name VARCHAR(50) NOT NULL PRIMARY KEY, val INTEGER, txt VARCHAR(250))".to_string(),
        "CREATE TABLE IF NOT EXISTS elager_audit (id BIGSERIAL PRIMARY KEY, ts TIMESTAMP(3) NOT NULL DEFAULT localtimestamp(3), \
         username VARCHAR(100), tabelle VARCHAR(50) NOT NULL, row_id INTEGER, op CHAR(1) NOT NULL, idguid VARCHAR(38))".to_string(),
        "CREATE INDEX IF NOT EXISTS elager_audit_tab_ix ON elager_audit(tabelle, row_id)".to_string(),
        "CREATE INDEX IF NOT EXISTS elager_audit_ts_ix ON elager_audit(ts)".to_string(),
        // Generische Stempel-Funktion für alle EleLa-Tabellen (Spalten sind
        // unquotiert angelegt, daher klein geschrieben).
        pg_stamp_fn("elager_stamp"),
        pg_audit_fn("elager_audit_fn"),
    ];
    for t in tables {
        let l = t.to_lowercase();
        v.push(format!("DROP TRIGGER IF EXISTS elager_stamp_{l} ON {t}"));
        v.push(format!(
            "CREATE TRIGGER elager_stamp_{l} BEFORE INSERT OR UPDATE ON {t} FOR EACH ROW EXECUTE FUNCTION elager_stamp()"
        ));
        v.push(format!("DROP TRIGGER IF EXISTS elager_audit_{l} ON {t}"));
        v.push(format!(
            "CREATE TRIGGER elager_audit_{l} AFTER INSERT OR UPDATE OR DELETE ON {t} FOR EACH ROW EXECUTE FUNCTION elager_audit_fn()"
        ));
    }
    v.push(meta_upsert(Backend::Postgres, 1));
    v
}

// ---------------------------------------------------------------------------
// MySQL / MariaDB
// ---------------------------------------------------------------------------

fn mysql_install(tables: &[String]) -> Vec<String> {
    let mut v = vec![
        "CREATE TABLE IF NOT EXISTS elager_meta (name VARCHAR(50) NOT NULL PRIMARY KEY, val INTEGER, txt VARCHAR(250))".to_string(),
        "CREATE TABLE IF NOT EXISTS elager_audit (ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, ts DATETIME(3) NOT NULL, \
         username VARCHAR(100), tabelle VARCHAR(50) NOT NULL, row_id INTEGER, op CHAR(1) NOT NULL, idguid VARCHAR(38), \
         INDEX elager_audit_tab_IX (tabelle, row_id), INDEX elager_audit_ts_IX (ts))".to_string(),
    ];
    for t in tables {
        v.extend(mysql_stamp_triggers(t));
    }
    v.push(meta_upsert(Backend::MySql, 1));
    v
}

/// Stamp (AendDatum, IDGUID, IDGUIDT) and audit triggers of one table on
/// MySQL/MariaDB, named as `schema::stamp_trigger` expects (`elager_<table>_bi` …).
pub(super) fn mysql_stamp_triggers(t: &str) -> Vec<String> {
    let user = "COALESCE(@elager_user, CURRENT_USER())";
    let delphi = |e: &str| format!("(TIMESTAMPDIFF(MICROSECOND, '1899-12-30 00:00:00', {e}) / 86400000000.0)");
    let mut v = Vec::new();
    let l = t.to_lowercase();
    v.push(format!(
        "CREATE TRIGGER elager_{l}_bi BEFORE INSERT ON {t} FOR EACH ROW BEGIN \
         IF NEW.AendDatum IS NULL THEN SET NEW.AendDatum = NOW(3); END IF; \
         IF NEW.IDGUID IS NULL THEN SET NEW.IDGUID = CONCAT('{{', UPPER(UUID()), '}}'); END IF; \
         IF NEW.IDGUIDT IS NULL THEN SET NEW.IDGUIDT = {}; END IF; \
         END",
        delphi("NEW.AendDatum")
    ));
    v.push(format!(
        "CREATE TRIGGER elager_{l}_bu BEFORE UPDATE ON {t} FOR EACH ROW BEGIN \
         IF NEW.AendDatum <=> OLD.AendDatum THEN SET NEW.AendDatum = NOW(3); SET NEW.IDGUIDT = {}; END IF; \
         END",
        delphi("NOW(3)")
    ));
    for (s, op, rec) in [("ai", "I", "NEW"), ("au", "U", "NEW"), ("ad", "D", "OLD")] {
        let ev = match op {
            "I" => "INSERT",
            "U" => "UPDATE",
            _ => "DELETE",
        };
        v.push(format!(
            "CREATE TRIGGER elager_{l}_{s} AFTER {ev} ON {t} FOR EACH ROW \
             INSERT INTO elager_audit (ts, username, tabelle, row_id, op, idguid) \
             VALUES (NOW(3), {user}, '{l}', {rec}.ID, '{op}', {rec}.IDGUID)"
        ));
    }
    v
}

/// Vollständiges Skript als Text (für `elager db ddl` und Dokumentation).
pub fn script(backend: Backend, tables: &[String]) -> String {
    let mut s = format!(
        "-- ElagER DDL v{DDL_VERSION} für {} – Trigger für Zeitstempel/Benutzer und Audit\n\
         -- Additiv: verändert keine EleLa-Spalten. Jede Anweisung einzeln ausführen.\n\n",
        backend.name()
    );
    for st in install_statements(backend, tables) {
        if st == FILL_PATH_HASH {
            s.push_str("-- elager_cad.path_hash: SHA-256 (hex) des normalisierten Pfads je Zeile füllt ElagER selbst\n\n");
        } else if let Some(t) = st.strip_prefix(TRY) {
            s.push_str("-- darf scheitern (Objekt schon vorhanden bzw. schon entfernt):\n");
            s.push_str(t);
            s.push_str(";\n\n");
        } else {
            s.push_str(&st);
            s.push_str(";\n\n");
        }
    }
    s
}
