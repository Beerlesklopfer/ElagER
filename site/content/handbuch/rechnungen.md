---
title: "Rechnungen"
linkTitle: "Rechnungen"
weight: 95
kurz: "Rechnung als Entwurf anlegen (frei oder aus einem Projekt), ausstellen als PDF/A-3 mit E-Rechnung, bezahlt setzen, stornieren."
description: "Rechnungen mit ElageR: Entwurf, Ausstellen als PDF/A-3 mit ZUGFeRD/Factur-X (EN 16931), Kleinunternehmer nach § 19 UStG, Stornorechnung, Zahlungseingang, eigene Vorlage."
---

Der Reiter **Verkauf** führt die Rechnungen. Eine Rechnung beginnt als **Entwurf**, den man beliebig ändern und löschen kann. Erst **Ausstellen** vergibt die Nummer und legt das PDF ab; danach ist sie unveränderlich (GoBD) und lässt sich nur noch **stornieren**.

## Vor der ersten Rechnung

- **Betriebsdaten** unter Einstellungen → Betrieb: Name, Anschrift, Steuernummer oder USt-IdNr., Zahlungsziel, Stundensatz und ob der Betrieb **Kleinunternehmer** (§ 19 UStG) ist. Ohne Betriebsdaten legt ElageR keinen Entwurf an.
- **Bankkonten** ebenda: Auf die Rechnung kommen alle aktiven eigenen Konten mit „auf Rechnung“, die am Rechnungsdatum gültig sind, das **Standardkonto** zuerst. Es ist das Zahlungskonto der E-Rechnung. Seine IBAN wird beim Ausstellen auf die Prüfziffer geprüft.
- Der Reiter **Verkauf** erscheint nur mit dem Recht `einstellungen`.
- **Schrift**: Liberation Sans muss auf dem Server installiert sein (Paket `fonts-liberation` bzw. `liberation-sans-fonts`, das Paket `elager` zieht es nach). Fehlt sie, meldet das der Reiter „Verkauf“ oben (und `/api/info` unter `invoice_font`). ElageR weicht nie auf eine andere Schrift aus.
- **Rechnungsordner**: Auf dem Server `/var/lib/elager/invoices` (oder `[Dateien] Rechnungen`). Die PDFs liegen dort schreibgeschützt als `<Jahr>/<Nummer>.pdf`. **10 Jahre aufbewahren und in die Datensicherung aufnehmen.**

## Entwurf

**Neue Rechnung** fragt nach dem Kunden (Adresse) und optional nach einem **Projekt**:

| Positionen aus dem Projekt | Ergebnis |
|---|---|
| eine Zeile: das Gerät | eine Position mit dem Projektnamen zum Verkaufspreis des Projekts |
| Stückliste und Arbeitszeit | je aktuelle Stücklistenposition eine Zeile; Arbeitszeit in Stunden zum Stundensatz, Bauteile zum Verkaufspreis der Variante (sonst Einkaufspreis plus Aufschlag) |
| keine | nur der Kunde des Projekts |

Ohne gewählte Adresse nimmt ElageR den Kunden des Projekts. Seine Kundennummer wird mit dem Entwurf gespeichert. Erkennt ElageR das Land der Adresse nicht, bleibt das Land leer, und der Entwurf meldet es, bis der ISO-Code (z. B. `AT`) eingetragen ist. Ein Kunde im Ausland bekommt in der Anschrift den Landesnamen in Großbuchstaben (DIN 5008). Im Entwurf lassen sich die Anschrift (nur für diese Rechnung), Leistungsdatum oder -zeitraum, Fälligkeit und alle Positionen ändern: hinzufügen, ändern, löschen, umsortieren. Jede Position hat Menge, **Einheit** (Stück, Stunde, Tag, pauschal, …; in der E-Rechnung als UN/ECE-Code wie `C62`, `HUR`) und **Einzelpreis netto**. Abzüge sind eine negative Menge. Ist das Projekt an der Rechnung gespeichert, steht unter dem Titel „Projekt: …“. Ein eigener **Einleitungssatz** ersetzt den aus den Betriebsdaten.

Unter den Summen zeigt der Entwurf, was das Ausstellen noch verhindert, und Hinweise. Das Ausstellen verhindern zum Beispiel:

- eine fehlende Steuernummer
- ein unbekanntes Land
- eine falsche Prüfziffer der USt-IdNr. des Kunden oder der IBAN
- eine fehlende Straße oder PLZ des Kunden (außer bei einer Kleinbetragsrechnung bis 250 € brutto)

Hinweise sind zum Beispiel die Nähe zur Kleinunternehmergrenze oder ein fehlendes Leistungsdatum (dann gilt das Ausstellungsdatum).

## Ausstellen

**Ausstellen** fragt nach und tut dann in einem Schritt: Nummer aus dem Nummernkreis `RE<Jahr>-<lfd. Nr.>` vergeben, Betriebsdaten und Kundennummer festschreiben, Summen nach EN 16931 runden (je Position auf Cent, die Umsatzsteuer je Steuersatz auf die Summe), das PDF/A-3 mit eingebetteter **E-Rechnung** (ZUGFeRD/Factur-X, Profil EN 16931, Datei `factur-x.xml`) erzeugen, ablegen und mit SHA-256 festhalten. Scheitert ein Schritt, bleibt alles beim Alten – auch die Nummer wird nicht verbraucht. Liegt im Rechnungsordner schon eine Datei mit der neuen Nummer, ersetzt ElageR sie nie: Das Ausstellen bricht ab („PDF … existiert bereits im Rechnungsordner – Nummernkreis und Ordner prüfen“).

**Kleinunternehmer:** Jede Position hat die Steuerkategorie `E` (steuerbefreit) mit dem Grund „Kleinunternehmer gemäß § 19 UStG“; die Rechnung trägt den Hinweis „Gemäß § 19 UStG wird keine Umsatzsteuer berechnet.“ und weist keine Umsatzsteuer aus. Ein Steuersatz über 0 wird abgelehnt. ElageR summiert die ausgestellten Rechnungen des Jahres: Ab 80 % der Grenzen (25.000 € Vorjahr, 100.000 € laufendes Jahr) gibt es eine Warnung. Abgelehnt wird eine Rechnung, wenn sie über die 100.000 € hinausginge oder der Vorjahresumsatz schon über 25.000 € lag; dann zuerst die Betriebsdaten auf Regelbesteuerung umstellen.

**Regelbesteuerung:** Positionen mit 19 % oder 7 % (Kategorie `S`, Satz am Leistungsdatum aus der Tabelle der USt-Sätze). Die Rechnung zeigt dann die Spalte „USt %“ je Position. Innergemeinschaftliche Lieferungen, Reverse Charge, Ausfuhr und nicht steuerbare Umsätze (`K`, `AE`, `G`, `Z`) stellt ElageR noch nicht aus.

Das PDF öffnet **PDF anzeigen**; ElageR prüft dabei die SHA-256 und meldet, wenn die Datei verändert wurde.

## Bezahlt und Storno

**Als bezahlt markieren** nimmt Datum und Betrag (Vorgabe: heute, Rechnungsbetrag). Der Betrag muss dem Rechnungsbetrag entsprechen, denn Teilzahlungen kommen erst mit dem Journal. Das Datum darf nicht in der Zukunft und nicht vor dem Rechnungsdatum liegen. Die Liste zeigt offene und überfällige Rechnungen.

**Stornieren** stellt eine **Stornorechnung** aus: eigene Nummer aus dem Nummernkreis der Gutschriften (`GS<Jahr>-<lfd. Nr.>`), alle Positionen des Originals mit negativer Menge, Verweis auf die Originalrechnung und ihr Datum, gleiche Steuerbehandlung. Das Original wird „storniert“. Der Beleg heißt bewusst nicht „Gutschrift“: das wäre nach § 14 Abs. 2 UStG eine Abrechnung durch den Leistungsempfänger. Eine Korrektur ist Storno plus neue Rechnung.

## Per E-Mail senden

Eine ausgestellte Rechnung (auch eine Stornorechnung) verschickt **Per E-Mail senden** direkt vom Server. Angehängt ist immer das gespeicherte PDF/A-3 (`<Nummer>.pdf`, die E-Rechnung steckt darin); ElageR prüft vorher die SHA-256. Entwürfe lassen sich nicht senden, stornierte Rechnungen nicht mehr (dann die Stornorechnung).

Der Dialog füllt alles vor und lässt es ändern: **An** (die E-Mail-Adressen der Adresse mit Zweck „Rechnungen“, sonst „Allgemein“, sonst die E-Mail der Adresse; mehrere mit Komma), **BCC an mich** (die E-Mail unter Einstellungen → Betrieb, steht nicht im Kopf der Mail), **Betreff** und **Text** aus den Vorlagen unter Einstellungen → Betrieb. Der Text beginnt mit der Anrede `{{anrede}}` des ersten Empfängers (Ansprechpartner der E-Mail-Adresse, z. B. „Sehr geehrte Frau Muster,“, sonst „Sehr geehrte Damen und Herren,“; siehe Firmendaten → E-Mail-Adressen). Wer im Dialog die Empfänger ändert, passt die Anrede im Text selbst an. Gesendet wird erst nach dem Haken „Empfänger und Text geprüft“. Jeder Versuch steht im **Versandprotokoll** der Rechnung (auch Fehler mit Meldung); die Liste zeigt „versendet am …“. Wurde dieselbe Art schon versendet, braucht erneutes Senden zusätzlich den Haken „Ja, erneut senden“. Auf einem Server im Netz ohne Token und ohne Benutzer ist Versenden gesperrt.

**Zahlungserinnerung senden** gibt es für ausgestellte, unbezahlte Rechnungen, deren Fälligkeit verstrichen ist (nicht für Storno- und Gutschriften): dieselbe Mail mit der Vorlage für Erinnerungen und dem Rechnungs-PDF, Empfänger zuerst mit Zweck „Mahnungen“. Keine Gebühren, keine Mahnstufen.

**Ohne Einrichtung über das lokale Relay:** Fehlt in der `elager.ini` ein `Server` (oder der ganze Abschnitt `[Mail]`), gibt ElageR die Mail an den Mailserver auf demselben Rechner ab: `localhost`, Port 25 (ein `Port` in `[Mail]` gilt), ohne TLS und ohne Anmeldung. Absender ist dann `[Mail] Absender` oder, wenn der fehlt, die E-Mail unter Einstellungen → Betrieb. Fehlen beide, ist der Versand nicht eingerichtet. `Benutzer` oder `Passwort` ohne `Server` lehnt ElageR ab (das Relay nimmt keine Anmeldung), `Sicherheit` gilt dann nicht. Die Seite Betrieb zeigt „Versand über das lokale Relay“.

Ein externer SMTP-Server wird in der `elager.ini` des Servers eingerichtet, Abschnitt `[Mail]`:

```ini
[Mail]
Server=smtp.example.org
; starttls (Port 587, Vorgabe), tls (465) oder none (25, ohne Anmeldung)
Sicherheit=starttls
Port=587
Benutzer=rechnung@example.org
; oder PasswortDatei=/etc/elager/mail.pass (root:elager, 0640)
Passwort=…
Absender=Musterwerkstatt <rechnung@example.org>
Antwort_An=buero@example.org
```

Das Passwort steht nie in der Datenbank und erscheint in keiner Antwort von GUI, API oder KI; die Oberfläche erfährt nur, ob der Versand eingerichtet ist, und den Absender. **Verbindung testen** unter Einstellungen → Betrieb meldet sich am Server an (beim lokalen Relay nur Verbindung und EHLO), ohne eine Mail zu senden.

## Eigene Vorlage

Das Layout (DIN 5008 Form B) steht in `assets/invoice/rechnung.typ` (Typst). Eine Kopie unter `<Rechnungsordner>/vorlage/rechnung.typ` ersetzt es, ohne ElageR neu zu bauen. Die Vorlage bekommt alle Angaben als `data` (Beträge schon deutsch formatiert); die E-Rechnung hängt ElageR selbst an. Die Pflichtangaben nach § 14 Abs. 4 UStG müssen auf der Rechnung bleiben.

## KI und API

Die KI hat die Werkzeuge `list_invoices`, `get_invoice`, `create_invoice`, `update_invoice_draft`, `delete_invoice_draft`, `issue_invoice`, `mark_invoice_paid`, `cancel_invoice`, `invoice_pdf`, `invoice_send_log` (Versandprotokoll und vorbereitete Mail) und `send_invoice_email`. Ausstellen, Stornieren und Senden verlangen `confirm: true` und sollen nur nach ausdrücklicher Zustimmung aufgerufen werden. REST: `/api/sales/invoices…`. Lesen und Schreiben brauchen das Recht `einstellungen`.
