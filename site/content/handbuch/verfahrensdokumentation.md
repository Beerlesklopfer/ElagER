---
title: "Verfahrensdokumentation (GoBD)"
linkTitle: "Verfahrensdokumentation"
weight: 39
kurz: "Was eine Verfahrensdokumentation nach GoBD ist, warum Betriebe mit elektronischer Buchführung sie brauchen und wie man die mitgelieferte Vorlage für ElagER ausfüllt."
description: "Verfahrensdokumentation nach GoBD für Betriebe, die mit ElagER Rechnungen schreiben und ihre EÜR führen: Zweck, Aufbau, Vorlage zum Herunterladen, was ElagER vorbefüllt und welche Lücken der Betrieb selbst regelt."
---

> **Vorlage, keine Steuer- oder Rechtsberatung.** Die Vorlage beschreibt, was ElagER technisch tut. Ob Ihre fertige Verfahrensdokumentation ausreicht, stimmen Sie bitte mit Ihrer Steuerberatung ab.

## Was ist eine Verfahrensdokumentation?

Wer Rechnungen, Belege und Buchungen mit einem Programm führt, muss beschreiben, **wie** das geschieht: wie Belege eingehen und erfasst werden, wer bucht und freigibt, wie Buchungen gegen Änderung geschützt sind, wo Belege aufbewahrt und wie sie gesichert werden. So kann ein sachverständiger Dritter – etwa eine Betriebsprüferin – die Buchführung in angemessener Zeit nachvollziehen.

Grundlage sind die **GoBD** (BMF-Schreiben vom 28.11.2019, geändert 2024 und 2025) zu § 146 und § 147 AO. Sie sehen vier Teile vor: eine **allgemeine Beschreibung**, eine **Anwenderdokumentation**, eine **technische Systemdokumentation** und eine **Betriebsdokumentation**; dazu die Beschreibung des **internen Kontrollsystems**. Die Verfahrensdokumentation ist selbst eine Organisationsunterlage und wird 10 Jahre aufbewahrt.

## Warum auch kleine Betriebe sie brauchen

Die Pflicht gilt unabhängig von der Größe, also auch für Freiberufler und Kleinunternehmer mit EÜR. Fehlt sie, ist das allein noch kein Grund, die Buchführung zu verwerfen – aber ohne Beschreibung lässt sich schwer zeigen, dass Belege vollständig und unverändert sind. Mit ElagER ist ein großer Teil schon vorhanden: Nummernkreise, Sperren, Prüfsummen und Protokolle sind in der Vorlage beschrieben. Was bleibt, sind die Angaben zu Ihrem Betrieb.

## Die Vorlage

- Ansehen auf GitHub: [docs/verfahrensdokumentation/VORLAGE.md](https://github.com/Beerlesklopfer/ElageR/blob/development/docs/verfahrensdokumentation/VORLAGE.md)
- Herunterladen (Markdown-Datei): [VORLAGE.md, Rohfassung](https://raw.githubusercontent.com/Beerlesklopfer/ElageR/development/docs/verfahrensdokumentation/VORLAGE.md)

Die Datei ist reiner Text im Markdown-Format. Man bearbeitet sie in jedem Texteditor oder übernimmt sie in ein Textverarbeitungsprogramm (z. B. mit `pandoc VORLAGE.md -o Verfahrensdokumentation.docx`).

Sie ist gegliedert wie die GoBD und die Muster von AWV (Belegablage) und BStBK/DStV (ersetzendes Scannen):

| Teil | Inhalt |
|---|---|
| Kopf und Änderungshistorie | „Was seit der letzten Fassung dazukam“, Betrieb, Fassung, Verantwortliche, eingesetzte ElagER-Version; jede Änderung als Zeile |
| 1 Allgemeine Beschreibung | Geltungsbereich, Betrieb, Rechtsgrundlagen mit Aufbewahrungsfristen, Zuständigkeiten, Belegfluss, eingesetzte Systeme |
| 2 Anwenderdokumentation | Stammdaten und Kontenrahmen, Nummernkreise, Ausgangsrechnungen, Angebote, Auftragsbestätigungen an Kunden und Bestellungen, Zahlungen und Vorkasse, Eingangsbelege mit Scannen und E-Rechnung, Eigen- und Einlagebeleg, manuelle Buchungen, Festschreibung, Kasse, Übergabe an die Steuerberatung, Anlagevermögen mit AfA und Abgängen, Inventurliste als Nachweis |
| 3 Technische Systemdokumentation | Systemaufbau, Programmversion, Tabellen, Unveränderbarkeit per Trigger, Dateien und SHA-256, Protokolle, Schnittstellen, externe Dienste (KI, Händler) mit Blick auf den Datenschutz |
| 4 Betriebsdokumentation | Updates, Benutzer und Rechte, Netz, Datensicherung und Rücksicherung, Aufbewahrung, Datenzugriff der Finanzverwaltung (Z1/Z2/Z3), Notfall |
| 5 Internes Kontrollsystem | eingebaute Kontrollen von ElagER und Ihre eigenen, mit Nachweis |
| 6 Lücken | was ElagER nicht leistet und Sie organisatorisch regeln |
| 7–10 | Anlagen-Checkliste, Glossar, Quellen, Freigabe mit Unterschrift |

## So füllen Sie sie aus

1. **Version festhalten:** `elager --version` und `elager db info` in den Kopf eintragen. Die Vorlage beschreibt den Entwicklungsstand vom 22.12.2026 (ElagER 0.5, Datenbank-Erweiterung v52); bei einer anderen Version die Abschnitte mit dem Changelog abgleichen. Wer schon eine Fassung aus der Vorlage vom 19.12.2026 (v45) hat, findet die Änderungen in der Tabelle „Was seit der letzten Fassung dazukam“ am Anfang der Vorlage.
2. **Platzhalter ersetzen:** Alles in `[[…]]` betrifft Ihren Betrieb – Namen, Zuständigkeiten, Postfach, Scanvorgang, Sicherungsort. Was nicht zutrifft, mit „entfällt, weil …“ beantworten, nicht einfach löschen.
3. **Vorbefüllten Text prüfen:** Die Absätze „ElagER“ beschreiben das Programm. Streichen Sie, was Sie nicht nutzen (z. B. IMAP-Abruf, PayPal), und prüfen Sie die Einstellungen in Ihrer Installation: Kleinunternehmer, Festschreibungsart, Kontenzuordnung.
4. **Lücken regeln:** Abschnitt 6 listet, was ElagER nicht abdeckt – etwa eine reine Lese-Rolle für Prüfer, ein Kassenbuch, die Sicherung von Rechnungsordner und Konfiguration neben der Datenbank, die Archivierung der E-Mails selbst. Für jede Zeile tragen Sie Ihre Regelung ein.
5. **Anlagen sammeln:** Bildschirmfotos der Einstellungen, Benutzerliste, Nachweis der Sicherung, Protokoll eines Rücksicherungstests (Vorlage im Abschnitt 7).
6. **Mit der Steuerberatung abstimmen**, besonders Kontenzuordnung, EÜR-Zeilen, DATEV-Übergabe und ob Sie Papierbelege nach dem Scannen vernichten wollen (dafür braucht es eine eigene Scan-Verfahrensdokumentation).
7. **Freigeben und datieren**, alte Fassungen aufbewahren. Bei jedem ElagER-Update und jeder Änderung im Ablauf die Änderungshistorie ergänzen.

## Was ElagER schon mitbringt

Kurz, ausführlich in der Vorlage und in den Kapiteln [Verkauf: Rechnungen]({{< relref "rechnungen.md" >}}) und [Löschen, Sichern, Updates]({{< relref "betrieb.md" >}}):

- **Lückenlose Nummern** je Jahr (`RE`, `GS`, `AN`, `BE`, `EB`, `BU`), vergeben in derselben Transaktion wie der Beleg.
- **Unveränderbarkeit per Datenbank-Trigger:** ausgestellte Rechnungen, Buchungen, freigegebene Eingangsbelege, eingelesene Kontoauszüge, festgeschriebene Monate und Versandprotokolle lassen sich nicht ändern oder löschen, auch nicht am Programm vorbei per SQL. Korrigiert wird nur per Storno.
- **Festschreibung** je Monat, von Hand oder automatisch nach Frist; danach keine Buchung mit Datum in diesem Monat.
- **Belege mit Prüfsumme:** Rechnungs-PDF/A-3 mit eingebetteter E-Rechnung schreibgeschützt im Rechnungsordner, Eingangsbelege im Empfangsformat in der Datenbank, jeweils mit SHA-256.
- **Protokolle:** Änderungsprotokoll `elager_audit`, Versandprotokolle, Abrufprotokoll der Eingangsmails, Erfasser und Zeitpunkt an jeder Buchung.
- **Bankabgleich:** Kontoauszüge (CAMT, MT940, PayPal-CSV) unverändert mit SHA-256 gespeichert, Vorschläge zu jedem Umsatz, gebucht wird erst nach Bestätigung; Saldenabgleich gegen das Journal.
- **WE/RE-Verrechnung:** Einlagern bucht den Wareneingang, die Lieferantenrechnung verrechnet ihn; offene Eingänge stehen in einer eigenen Liste.
- **Kontenrahmen-Verwaltung:** Konten umbenennen, eigene anlegen, deaktivieren statt löschen, Abgleich mit der Vorlage, CSV-Export und -Import, jede Änderung im Änderungsprotokoll.
- **Vorkasse, Anlagen, Auftragsbestätigungen:** Vorkasse an Lieferanten als geleistete Anzahlung mit Verrechnung bei der Freigabe; Anlagenverzeichnis mit AfA und Abgängen (Verkauf, Verschrottung, Verlust/Defekt, Entnahme); Auftragsbestätigungen an Kunden mit lückenloser Nummer `AB`, gesperrt nach dem Bestätigen.
- **Inventurliste als Nachweis:** CSV, XLSX, PDF oder JSON; jeder Download steht mit SHA-256 in einem Protokoll, das sich nicht ändern lässt.
- **Datensicherung:** `elager db backup` und `elager db restore` (nur die Datenbank); Kopien der `elager.ini` beim Server-Paket außerhalb der DocRoot.
- **Übergabe:** DATEV-Buchungsstapel und EÜR als CSV.

## Ehrlich: was fehlt

Die Vorlage nennt jede bekannte Lücke beim Namen (Abschnitt 6). Die wichtigsten: Buchhaltung lesen und schreiben brauchen dasselbe Recht `einstellungen` – eine reine Lese-Rolle für die Außenprüfung gibt es noch nicht (Abhilfe: eine zurückgespielte Sicherung mit `--readonly` starten). Ein Export nach dem Beschreibungsstandard der Finanzverwaltung fehlt. Das Änderungsprotokoll speichert, wer wann eine Zeile geändert hat, aber nicht den alten Wert. ElagER führt kein Kassenbuch. `elager db backup` sichert nur die Datenbank – Rechnungsordner und Konfiguration, Aufbewahrung und Schutz der Sicherungen regelt der Betrieb; eine Sicherung von Datenbank und Ablage über die Oberfläche ist geplant. Über die KI-Schnittstelle schreiben einige Werkzeuge ohne Bestätigung (Entwürfe, Betriebsdaten, Bankkonten, Adressen, Lieferantenangebote, Einlagern). Die AfA kennt nur „digitales Wirtschaftsgut, 1 Jahr“, keine lineare AfA. Wer den KI-Chat mit der Claude API von Anthropic oder die Händler-Schnittstellen nutzt, schickt Daten an Dienste außerhalb des Betriebs; die Vorlage beschreibt in Abschnitt 3.8, welche, und was der Betrieb zum Datenschutz regelt. Rechtliche Angaben, die wir nicht abschließend prüfen konnten (etwa Randnummern der 2024/2025 geänderten GoBD), sind in der Vorlage mit „vom Steuerberater prüfen“ markiert.

Eine spätere Version soll Teile der Vorlage automatisch aus den Einstellungen vorbefüllen (Betriebsdaten, Version, Benutzer und Rollen, Festschreibungsart).
