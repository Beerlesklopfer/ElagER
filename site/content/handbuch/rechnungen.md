---
title: "Rechnungen"
linkTitle: "Rechnungen"
weight: 95
kurz: "Rechnung als Entwurf anlegen (frei oder aus einem Projekt), ausstellen als PDF/A-3 mit E-Rechnung, bezahlt setzen, stornieren."
description: "Rechnungen mit ElageR: Entwurf, Ausstellen als PDF/A-3 mit ZUGFeRD/Factur-X (EN 16931), Kleinunternehmer nach § 19 UStG, Stornorechnung, Zahlungseingang, eigene Vorlage."
---

Der Reiter **Verkauf** führt die Rechnungen. Eine Rechnung beginnt als **Entwurf**, den man beliebig ändern und löschen kann. Erst **Ausstellen** vergibt die Nummer und legt das PDF ab; danach ist sie unveränderlich (GoBD) und lässt sich nur noch **stornieren**.

## Vor der ersten Rechnung

- **Betriebsdaten** unter Einstellungen → Betrieb: Name, Anschrift, Steuernummer oder USt-IdNr., Bankverbindung(en), Zahlungsziel, Stundensatz und ob der Betrieb **Kleinunternehmer** (§ 19 UStG) ist. Ohne Betriebsdaten legt ElageR keinen Entwurf an.
- **Schrift**: Liberation Sans muss auf dem Server installiert sein (Paket `fonts-liberation` bzw. `liberation-sans-fonts`, das Paket `elager` zieht es nach). Fehlt sie, meldet das der Reiter „Verkauf“ oben (und `/api/info` unter `invoice_font`). ElageR weicht nie auf eine andere Schrift aus.
- **Rechnungsordner**: Auf dem Server `/var/lib/elager/invoices` (oder `[Dateien] Rechnungen`). Die PDFs liegen dort schreibgeschützt als `<Jahr>/<Nummer>.pdf`. **10 Jahre aufbewahren und in die Datensicherung aufnehmen.**

## Entwurf

**Neue Rechnung** fragt nach dem Kunden (Adresse) und optional nach einem **Projekt**:

| Positionen aus dem Projekt | Ergebnis |
|---|---|
| eine Zeile: das Gerät | eine Position mit dem Projektnamen zum Verkaufspreis des Projekts |
| Stückliste und Arbeitszeit | je aktuelle Stücklistenposition eine Zeile; Arbeitszeit in Stunden zum Stundensatz, Bauteile zum Verkaufspreis der Variante (sonst Einkaufspreis plus Aufschlag) |
| keine | nur der Kunde des Projekts |

Ohne gewählte Adresse nimmt ElageR den Kunden des Projekts. Im Entwurf lassen sich die Anschrift (nur für diese Rechnung), Leistungsdatum oder -zeitraum, Fälligkeit und alle Positionen ändern: hinzufügen, ändern, löschen, umsortieren. Jede Position hat Menge, **Einheit** (Stück, Stunde, Tag, pauschal, …; in der E-Rechnung als UN/ECE-Code wie `C62`, `HUR`) und **Einzelpreis netto**. Abzüge sind eine negative Menge. Ist das Projekt an der Rechnung gespeichert, steht unter dem Titel „Projekt: …“; ein eigener **Einleitungssatz** ersetzt den aus den Betriebsdaten (beides ab dem Datenbank-Update v24).

Unter den Summen zeigt der Entwurf, was das Ausstellen noch verhindert (etwa fehlende Steuernummer oder ein unbekanntes Land) und Hinweise wie die Nähe zur Kleinunternehmergrenze.

## Ausstellen

**Ausstellen** fragt nach und tut dann in einem Schritt: Nummer aus dem Nummernkreis `RE<Jahr>-<lfd. Nr.>` vergeben, Betriebsdaten und Kundennummer festschreiben, Summen nach EN 16931 runden (je Position auf Cent, die Umsatzsteuer je Steuersatz auf die Summe), das PDF/A-3 mit eingebetteter **E-Rechnung** (ZUGFeRD/Factur-X, Profil EN 16931, Datei `factur-x.xml`) erzeugen, ablegen und mit SHA-256 festhalten. Scheitert ein Schritt, bleibt alles beim Alten – auch die Nummer wird nicht verbraucht.

**Kleinunternehmer:** Jede Position hat die Steuerkategorie `E` (steuerbefreit) mit dem Grund „Kleinunternehmer gemäß § 19 UStG“; die Rechnung trägt den Hinweis „Gemäß § 19 UStG wird keine Umsatzsteuer berechnet.“ und weist keine Umsatzsteuer aus. Ein Steuersatz über 0 wird abgelehnt. ElageR summiert die ausgestellten Rechnungen des Jahres: ab 80 % der Grenzen (25.000 € Vorjahr, 100.000 € laufendes Jahr) gibt es eine Warnung, eine Rechnung über die 100.000 € hinaus wird abgelehnt.

**Regelbesteuerung:** Positionen mit 19 % oder 7 % (Kategorie `S`, Satz am Leistungsdatum aus der Tabelle der USt-Sätze). Innergemeinschaftliche Lieferungen, Reverse Charge, Ausfuhr und nicht steuerbare Umsätze (`K`, `AE`, `G`, `Z`) stellt ElageR noch nicht aus.

Das PDF öffnet **PDF anzeigen**; ElageR prüft dabei die SHA-256 und meldet, wenn die Datei verändert wurde.

## Bezahlt und Storno

**Als bezahlt markieren** nimmt Datum und Betrag (Vorgabe: heute, Rechnungsbetrag). Die Liste zeigt offene und überfällige Rechnungen.

**Stornieren** stellt eine **Stornorechnung** aus: eigene Nummer aus dem Nummernkreis der Gutschriften (`GS<Jahr>-<lfd. Nr.>`), alle Positionen des Originals mit negativer Menge, Verweis auf die Originalrechnung und ihr Datum, gleiche Steuerbehandlung. Das Original wird „storniert“. Der Beleg heißt bewusst nicht „Gutschrift“: das wäre nach § 14 Abs. 2 UStG eine Abrechnung durch den Leistungsempfänger. Eine Korrektur ist Storno plus neue Rechnung.

## Eigene Vorlage

Das Layout (DIN 5008 Form B) steht in `assets/invoice/rechnung.typ` (Typst). Eine Kopie unter `<Rechnungsordner>/vorlage/rechnung.typ` ersetzt es, ohne ElageR neu zu bauen. Die Vorlage bekommt alle Angaben als `data` (Beträge schon deutsch formatiert); die E-Rechnung hängt ElageR selbst an. Die Pflichtangaben nach § 14 Abs. 4 UStG müssen auf der Rechnung bleiben.

## KI und API

Die KI hat die Werkzeuge `list_invoices`, `get_invoice`, `create_invoice`, `update_invoice_draft`, `delete_invoice_draft`, `issue_invoice`, `mark_invoice_paid`, `cancel_invoice` und `invoice_pdf`. Ausstellen und Stornieren verlangen `confirm: true` und sollen nur nach ausdrücklicher Zustimmung aufgerufen werden. REST: `/api/sales/invoices…`. Lesen und Schreiben brauchen das Recht `einstellungen`.
