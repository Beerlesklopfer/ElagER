---
title: "Einstellungen → Betrieb"
linkTitle: "Betriebsdaten"
weight: 35
kurz: "Firmendaten für Rechnungen mit Gültig-ab-Versionen, Kleinunternehmerregelung, Logo, Bankkonten, Kontenrahmen SKR03/SKR04, Festschreibung und Prüfziffern."
description: "Den eigenen Betrieb in ElageR pflegen: Firmendaten, Versionen, Kleinunternehmer (§ 19 UStG), Logo, Bankkonten, Kontenzuordnung, Festschreibung, Prüfung von IBAN und USt-IdNr."
---

Unter **Einstellungen → Betrieb** steht, was auf Rechnungen über den eigenen Betrieb erscheint. Der Reiter erscheint ab der ElageR-Erweiterung v24 (ElageR einmal mit beschreibbarer Datenbank starten oder `elager db install`). Lesen darf jeder, ändern nur, wer das Recht `einstellungen` hat.

## Firmendaten und Versionen

Name, Zusatz (etwa der Inhaber), Anschrift, Land (ISO-Code, z. B. `DE`), Telefon, E-Mail, Website, Steuernummer, USt-IdNr., Zahlungsziel, Stundensatz, Aufschlag auf den Einkaufspreis, Kontenrahmen und die Einleitungssätze der Rechnung sowie von Storno und Gutschrift (leer: der Standardtext „Vielen Dank für Ihren Auftrag. Wir berechnen Ihnen folgende Leistungen:“).

Für eine Rechnung braucht ElageR Name, Anschrift und **Steuernummer oder USt-IdNr.**; fehlt etwas, nennt der Reiter es oben.

Die Firmendaten sind nach **„Gültig ab“** versioniert. Eine Rechnung nimmt die Version, die an ihrem Datum gilt. Solange keine ausgestellte Rechnung eine Version nennt, lässt sie sich direkt ändern. Danach bleibt sie, wie sie war: Änderungen werden eine **neue Version** mit eigenem „Gültig ab“ (der Reiter schaltet dann selbst auf „Als neue Version speichern“). So bleibt jede ausgestellte Rechnung nachvollziehbar.

## Kleinunternehmer (§ 19 UStG)

Mit dem Haken **Kleinunternehmer** weisen Rechnungen keine Umsatzsteuer aus und tragen den Hinweis „Gemäß § 19 UStG wird keine Umsatzsteuer berechnet.“ Wer zur Regelbesteuerung wechselt, speichert eine neue Version ohne den Haken, gültig ab dem Tag des Wechsels; ältere Rechnungen behalten die alte Version.

## E-Mail-Vorlagen

Betreff und Text der E-Mail für Rechnungen und für Zahlungserinnerungen gehören zur Version wie der Einleitungssatz; leer gilt der grau angezeigte Standardtext. Weil sie nicht auf der Rechnung stehen, bleiben sie auch an einer gesperrten Version änderbar: Knopf **Nur E-Mail-Vorlagen speichern**. Platzhalter: `{{anrede}}` (nur im Text: die Anrede des ersten Empfängers, siehe unten), `{{nummer}}`, `{{art}}` (Rechnung bzw. Stornorechnung), `{{datum}}`, `{{faellig}}`, `{{betrag}}`, `{{kunde}}`, `{{kundennummer}}`, `{{projekt}}`, `{{firma}}`, `{{bezug}}` (die stornierte Rechnung). Platzhalter stehen in doppelten geschweiften Klammern, Leerzeichen innen sind erlaubt (`{{ nummer }}`); die ältere Schreibweise mit einfachen Klammern (`{nummer}`) gilt in gespeicherten Vorlagen weiter. Unbekannte Platzhalter bleiben stehen, eingesetzte Werte werden nicht noch einmal ersetzt. Daneben stehen Betreff und Text der **Bestellung** an Lieferanten (Bestellungen), Platzhalter: `{{anrede}}`, `{{nummer}}` (`BE…`), `{{datum}}`, `{{lieferant}}`, `{{kundennummer}}` (unsere Kundennummer beim Lieferanten), `{{firma}}`, `{{positionen}}` (nur im Text: die Positionen als Liste mit Preisen laut Angebot) und `{{summe}}`; sie sind ebenfalls an gesperrten Versionen änderbar. Darüber zeigt die Seite, ob der E-Mail-Versand eingerichtet ist (Abschnitt `[Mail]` der `elager.ini`; ohne `Server` über das lokale Relay auf localhost:25 mit der hier eingetragenen E-Mail als Absender, siehe Rechnungen), mit dem Knopf **Verbindung testen**.

## Logo

PNG, JPG oder SVG bis 2 MB. Es gehört zu einer Version; eine neue Version übernimmt das Logo der vorigen. SVG-Dateien mit Skripten oder externen Verweisen lehnt ElageR ab.

## Bankkonten

Eigene Konten stehen in einer Liste, unabhängig von den Versionen: Bezeichnung, Bank, Kontoinhaber, IBAN, BIC, Reihenfolge, optional gültig ab/bis. **Auf Rechnung** legt fest, welche Konten auf Rechnungen stehen; das **Standardkonto** kommt zuerst. Konten werden nicht gelöscht, sondern deaktiviert.

Bankverbindungen von Kunden pflegt man im Adress-Dialog unter **Bankverbindungen** (nur mit dem Recht `einstellungen`); wird eine Adresse gelöscht, verschwinden auch ihre Bankverbindungen. Je Inhaber gibt es höchstens ein Standardkonto. ElageR führt sie in einer eigenen Tabelle; die Bankfelder von EleLa wurden beim Upgrade einmal übernommen und bleiben unberührt. Die KI-Schnittstelle zeigt Kunden-IBANs nur gekürzt (`DE…1234`) und ändert sie nie.

## E-Mail-Adressen einer Adresse

Im Adress-Dialog führt die Liste **E-Mail-Adressen** beliebig viele Adressen je Zweck: Rechnungen, Mahnungen, Bestellungen, Angebote, Lieferscheine, Allgemein, jeweils mit Bemerkung (z. B. „Buchhaltung Frau Muster“). Alle Adressen eines Zwecks bekommen den Beleg. Rechnungen gehen an „Rechnungen“, sonst „Allgemein“, sonst an die E-Mail der Adresse; Zahlungserinnerungen an „Mahnungen“, sonst „Rechnungen“, sonst „Allgemein“; Bestellungen an Lieferanten an „Bestellungen“, sonst „Allgemein“, sonst an die E-Mail der Adresse. Zu jeder E-Mail-Adresse lässt sich der Ansprechpartner eintragen: **Anrede** (–, Frau, Herr, neutral), **Vorname**, **Nachname** und **Du**. Daraus entsteht der Platzhalter `{{anrede}}` der E-Mail-Vorlagen, mit dem die Standardtexte beginnen; maßgeblich ist der erste Empfänger:

- Frau bzw. Herr mit Nachname: „Sehr geehrte Frau Muster,“ bzw. „Sehr geehrter Herr Muster,“
- neutral oder ohne Anrede, aber mit Name: „Guten Tag Kim Muster,“
- Du: „Hallo Kim,“ (ohne Vorname mit dem Nachnamen)
- ohne Ansprechpartner oder wenn die Mail an die E-Mail der Adresse selbst geht: „Sehr geehrte Damen und Herren,“

Namen dürfen keine Zeilenumbrüche, Steuer- oder unsichtbaren Formatzeichen enthalten (höchstens 50 Zeichen). Im Betreff bleibt `{{anrede}}` leer. Eigene, schon gespeicherte Vorlagen ändert ElageR nicht: dort `{{anrede}}` bei Bedarf selbst einsetzen.

ElageR führt die Liste in einer eigenen Tabelle (`elager_adr_email`); EleLas Adresse bleibt unverändert.

## Kontenzuordnung (SKR03/SKR04)

Die Tabelle ordnet jedem Buchungsfall (Erlöse 19 %, 7 %, Kleinunternehmer, innergemeinschaftliche Lieferung, Reverse Charge, Ausfuhr, gewährte Skonti, Forderungen, Bank, Kasse, Nebenkosten des Geldverkehrs) ein Konto des gewählten Kontenrahmens zu. SKR03 und SKR04 legt ElageR einmalig aus den mitgelieferten CSV-Dateien an (`/usr/share/elager/kontenrahmen/`); spätere Updates überschreiben eigene Änderungen nie. **Die vorgeschlagenen Konten bitte mit der Steuerberatung abstimmen.**

Ein weiterer Kontenrahmen ist einfach eine neue Zeile mit neuem Namen, oder eine CSV-Datei über **CSV importieren** (Trennzeichen `;`, Kopfzeile `Kontenrahmen;Buchungsfall;Konto;Bezeichnung`). Weicht ein vorhandenes Konto ab, meldet der Import den Konflikt und lässt es stehen, bis man **Konflikte überschreiben** wählt. Die Datei muss UTF-8 sein (sonst lehnt der Import ab); ein Feld darf nicht über mehrere Zeilen gehen.

## Festschreibung

Hier wird einmalig festgelegt, wie das Journal gebuchte Zeiträume festschreibt: **manuell** oder **automatisch nach einer Frist** in Tagen. Die Wahl ist endgültig – danach verweigert die Datenbank selbst jede Änderung, auch per SQL.

## Prüfziffern von IBAN und USt-IdNr.

ElageR prüft überall, wo sie eingegeben werden (Betrieb, Bankkonten, Adressen, KI-Schnittstelle):

- **IBAN:** Länge des Landes (alle SEPA-Länder) und Prüfziffer (ISO 13616).
- **BIC:** 8 oder 11 Zeichen mit Länderkennung.
- **USt-IdNr.:** Prüfziffer für DE, AT, BE, CZ, DK, ES, FR, IT, LU, NL und PL (bei FR mit Buchstabenschlüssel und tschechischen Personennummern nur das Format). Für die übrigen EU-Länder prüft ElageR nur das Format und zeigt einen Hinweis; speichern geht trotzdem. Bei Adressen sind auch Nummern außerhalb der EU (etwa `CHE-123.456.789 MWST`) erlaubt, mit Hinweis; für den eigenen Betrieb nicht. Ein Online-Abgleich (VIES) findet nicht statt.

Eine falsche Prüfziffer verhindert das Speichern („USt-IdNr. DE365346234: Prüfziffer falsch“). Schon gespeicherte Daten bleiben lesbar; welche Nummern nicht stimmen, zeigt `GET /api/validate/report` bzw. das MCP-Werkzeug `check_numbers` (Kunden-IBANs gekürzt).
