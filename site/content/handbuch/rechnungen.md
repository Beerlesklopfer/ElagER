---
title: "Verkauf: Rechnungen"
linkTitle: "Verkauf: Rechnungen"
weight: 36
kurz: "Rechnung als Entwurf anlegen (frei oder aus einem Projekt), Vorschau, ausstellen als PDF/A-3 mit E-Rechnung, per E-Mail senden, Zahlung erfassen, erinnern, stornieren; Buchhaltung mit Journal, offenen Posten, Eingangsbelegen, offenen Verbindlichkeiten und Bankabgleich."
description: "Rechnungen mit ElageR Schritt für Schritt: Entwurf, PDF-Vorschau, Ausstellen als PDF/A-3 mit ZUGFeRD/Factur-X (EN 16931), Sperre und Prüfsumme, Versand per E-Mail, Zahlungserinnerung, Zahlungseingang mit Teilzahlung, Skonto und Bankgebühr, Buchungsjournal und offene Posten, Stornorechnung, Kleinunternehmer nach § 19 UStG, eigene Vorlage."
---

Der Reiter **Verkauf** führt die Rechnungen. Er erscheint nur mit dem Recht `einstellungen`. Eine Rechnung durchläuft diese Zustände:

| Zustand | was geht |
|---|---|
| **Entwurf** | alles ändern, Vorschau ansehen, löschen |
| **ausgestellt** | Nummer und PDF sind endgültig; per E-Mail senden, Zahlung erfassen, Zahlungserinnerung senden, stornieren |
| **bezahlt** | Saldo 0 (ausgeglichen); weitere Zahlung erfassen, stornieren, erneut senden |
| **storniert** | nichts mehr; es gilt die Stornorechnung |

Die Liste zeigt Nummer, Datum, Kunde, Betrag (bei Entwürfen netto), Status mit Fälligkeit und „versendet …“. Die Reiter darüber filtern: Alle, Entwürfe, offen, bezahlt, storniert. Überfällige Rechnungen sind markiert.

## Vor der ersten Rechnung

1. **Betriebsdaten** unter Einstellungen → Betrieb: Firmenname, Anschrift, Steuernummer oder USt-IdNr., Zahlungsziel, Stundensatz, Kleinunternehmer ja oder nein. Ohne Betriebsdaten legt ElageR keinen Entwurf an. Siehe [Betrieb und Adressen]({{< relref "firmendaten.md" >}}).
2. **Bankkonten** ebenda, mit „auf Rechnung“ und einem Standardkonto. Seine IBAN prüft ElageR beim Ausstellen.
3. **Kunden:** Die Adresse braucht den Haken **Kunde** (Adressen → Rollen) und darf nicht gesperrt sein. Für den Versand per E-Mail die E-Mail-Adressen mit Zweck „Rechnungen“ eintragen (siehe [E-Mail-Adressen je Zweck]({{< relref "firmendaten.md#e-mail-adressen-je-zweck" >}})).
4. **Schrift:** Liberation Sans muss auf dem Server installiert sein (Paket `fonts-liberation` bzw. `liberation-sans-fonts`, das Paket `elager` zieht es nach; unter Windows und macOS `[Rechnung] Schriftordner`). Fehlt sie, meldet das der Reiter „Verkauf“ oben (und `/api/info` unter `invoice_font`). ElageR weicht nie auf eine andere Schrift aus.
5. **Rechnungsordner:** Ausgestellte Rechnungen liegen als Datei im Rechnungsordner, `[Dateien] Rechnungen` in der `elager.ini` (Kommandozeile `--invoice-dir`). Ohne Eintrag nimmt ein Server im Netz den Ordner `invoices` neben dem Bibliotheks-Repository bzw. den Projektordnern (Server-Paket: `/var/lib/elager/invoices`), ein Einzelplatz `invoices` im Zustandsordner von ElageR (Linux `~/.local/state/elager/invoices`). Lässt sich der Ordner nicht anlegen, zeigt der Reiter „Kein Rechnungsordner: Ausstellen ist nicht möglich“. **Rechnungen müssen gesetzlich aufbewahrt werden (Frist mit der Steuerberatung klären): den Ordner deshalb in die Datensicherung aufnehmen.**
6. **E-Mail-Versand** (optional): siehe [E-Mail-Versand]({{< relref "firmendaten.md#schritt-6-e-mail-versand" >}}).

## Schritt 1: Entwurf anlegen

**Neue Rechnung** öffnet einen Dialog:

- **Kunde:** ein Suchfeld; tippen filtert nach Name, Kundennummer und Ort. Es zeigt nur Adressen mit dem Haken „Kunde“, keine gesperrten. Leer lassen heißt „— Kunde des Projekts —“.
- **Projekt** (optional): ein Suchfeld nach Projektname, Auftrag und Nummer.
- **Positionen aus dem Projekt** (nur mit Projekt):

| Auswahl | Ergebnis |
|---|---|
| eine Zeile: das Gerät zum Verkaufspreis | eine Position mit dem Projektnamen (Variante als Beschreibung) zum Verkaufspreis des Projekts |
| Stückliste und Arbeitszeit | je aktuelle Stücklistenposition eine Zeile; Arbeitszeit in Stunden zum Stundensatz, Bauteile zum Verkaufspreis der Variante, sonst zum Preis der Stücklistenposition plus Aufschlag |
| keine | keine Positionen, nur der Kunde des Projekts |

**Entwurf anlegen** legt den Entwurf an. Ohne gewählten Kunden nimmt ElageR den Kunden des Projekts; auch der muss als Kunde markiert sein (sonst: „Adresse … ist nicht als Kunde markiert (Adressen → Kunde)“). Seine Kundennummer wird mit dem Entwurf gespeichert.

Den Verkaufspreis eines Projekts (EleLa-Feld) zeigt die Oberfläche von ElageR nicht an. Hat das Projekt keinen, steht die Position mit 0 € im Entwurf; den Preis dann dort eintragen.

**Aus einem Angebot:** Im Bereich **Angebote** legt **Rechnung erstellen** den Entwurf mit Kunde, Projekt und allen Positionen des Angebots an (siehe [Verkauf: Angebote]({{< relref "angebote.md#rechnung-aus-dem-angebot" >}})). Die Rechnung trägt dann den Bezug **„Bezug: Angebot AN…“** – in der Ansicht als Verweis auf das Angebot, im PDF unter dem Projekt. Den Bezug setzt nur dieser Weg; eine frei angelegte Rechnung hat keinen.

## Schritt 2: Entwurf bearbeiten

Ein Klick auf den Entwurf in der Liste öffnet ihn.

- **Kunde:** **Adresse übernehmen** wählt eine andere Kundenadresse und füllt die Felder neu. Name, Zusatz, Straße, PLZ, Ort, Land (ISO-Code) und USt-IdNr. lassen sich für diese Rechnung ändern, ohne die Adresse zu ändern. Erkennt ElageR das Land der Adresse nicht, bleibt das Feld leer, bis der ISO-Code (z. B. `AT`) eingetragen ist. Ein Kunde im Ausland bekommt in der Anschrift den Landesnamen in Großbuchstaben (DIN 5008).
- **Daten:** **Leistung von**, **Leistung bis (Zeitraum)** und **Fällig**. Ohne Leistungsdatum gilt das Rechnungsdatum als Leistungsdatum; die Fälligkeit kommt sonst aus dem Zahlungsziel der Betriebsdaten.
- **Projekt** und **Einleitungssatz:** Das Projekt steht als „Projekt: …“ unter dem Titel. Ein eigener Einleitungssatz ersetzt den aus den Betriebsdaten (leer: der grau gezeigte Text).
- **Positionen:** je Zeile Bezeichnung, Beschreibung, Menge, **Einheit** (Stück, Stunde, Minute, Tag, pauschal, Satz, Meter, Kilogramm; in der E-Rechnung als UN/ECE-Code wie `C62`, `HUR`), **Einzelpreis (netto)** und bei Regelbesteuerung **USt** (normal oder ermäßigt). Die Pfeile sortieren um, ✕ löscht. **Zeile hinzufügen** hängt eine leere Zeile an, **Arbeitszeit hinzufügen** eine Zeile „Arbeitszeit“ mit der Einheit Stunde; den Preis trägt man selbst ein. Abzüge sind eine negative Menge.

**Speichern** sichert den Entwurf. **Entwurf löschen** entfernt ihn ganz; eine Nummer hat er noch nicht.

Unter den Summen steht **Noch nicht ausstellbar:** mit allem, was das Ausstellen verhindert, zum Beispiel:

- eine fehlende Steuernummer oder USt-IdNr. in den Betriebsdaten,
- ein unbekanntes Land,
- eine falsche Prüfziffer der USt-IdNr. des Kunden oder der IBAN des Standardkontos,
- eine fehlende Straße oder PLZ des Kunden (außer bei einer Kleinbetragsrechnung bis 250 € brutto),
- ein Gesamtbetrag von 0 € oder weniger.

Daneben stehen Hinweise, etwa die Nähe zur Kleinunternehmergrenze oder ein fehlendes Leistungsdatum.

## Schritt 3: PDF-Vorschau

**PDF-Vorschau** zeigt den gespeicherten Entwurf in einem Fenster (mit Knopf zum Herunterladen) im Layout der Rechnung: mit „ENTWURF“ statt Nummer und quer über jeder Seite, ohne angehängte E-Rechnung. Die Vorschau vergibt keine Nummer und legt nichts ab; eine weitergegebene Vorschau kann nicht als Rechnung eingelesen werden.

## Schritt 4: Ausstellen

**Ausstellen** speichert zuerst ungespeicherte Änderungen und öffnet dann die Sicherheitsabfrage **Rechnung ausstellen?** mit einer Zusammenfassung: Kunde mit Anschrift, Projekt, Leistungsdatum (oder „Ausstellungsdatum“), Zahl der Positionen und Gesamtbetrag. Dort gibt es noch einmal die **PDF-Vorschau**. Der Knopf **Ausstellen** wird erst nach dem Haken **Ich habe Empfänger, Positionen und Betrag geprüft.** aktiv; doppeltes Absenden ist gesperrt.

Das Ausstellen tut dann in einem Schritt:

1. Nummer aus dem Nummernkreis vergeben, lückenlos je Jahr: `RE<Jahr>-<lfd. Nr.>`, z. B. `RE2026-0001`.
2. Betriebsdaten der am Rechnungsdatum gültigen Version und die Kundennummer festschreiben.
3. Summen nach EN 16931 runden: je Position auf Cent, die Umsatzsteuer je Steuersatz auf die Summe.
4. Das PDF/A-3 mit eingebetteter **E-Rechnung** erzeugen (ZUGFeRD/Factur-X, Profil EN 16931, Datei `factur-x.xml`).
5. Das PDF schreibgeschützt als `<Rechnungsordner>/<Jahr>/<Nummer>.pdf` ablegen und seine SHA-256 speichern.
6. Den **Sachbearbeiter** festhalten (ab Erweiterung v45, siehe unten).

Scheitert ein Schritt, bleibt alles beim Alten – auch die Nummer wird nicht verbraucht. Liegt im Rechnungsordner schon eine Datei mit der neuen Nummer, ersetzt ElageR sie nie: Das Ausstellen bricht ab („PDF … existiert bereits im Rechnungsordner – Nummernkreis und Ordner prüfen“).

**Danach ist die Rechnung gesperrt.** Trigger in der Datenbank verweigern jede Änderung, auch per SQL (Unveränderbarkeit, wie sie die GoBD fordern; keine Zertifizierung und keine Rechtsberatung). Erlaubt bleiben nur der Zahlungseingang und die Wechsel ausgestellt → bezahlt bzw. storniert, bezahlt → storniert und bezahlt → ausgestellt (nach einem Zahlungsstorno). Löschen geht nie. **PDF anzeigen** und **PDF herunterladen** prüfen die SHA-256 und melden, wenn die Datei verändert wurde. Die Prüfsumme steht unter der Rechnung.

### Sachbearbeiter

Ab Erweiterung v45 nennen Belege, wer sie bearbeitet hat: der angemeldete Benutzer, der eine Rechnung ausstellt, ein Angebot abschließt oder eine Bestellung zum ersten Mal versendet. Seine Angaben pflegt jeder Benutzer unter Einstellungen → Allgemein → **Meine Kontaktdaten** (Anzeigename, Funktion wie „Inhaber“, Telefon, E-Mail); ein Administrator kann sie unter Einstellungen → Benutzer → **Kontakt** ändern. Ohne Anzeigename nennt der Beleg niemanden.

- **Im PDF** steht im Kopf „Ihr Ansprechpartner: Name, Funktion, Tel. …, E-Mail …“ (leere Teile entfallen).
- **In der E-Rechnung** steht der Sachbearbeiter als Kontakt des Verkäufers (BG-6: BT-41 Name, BT-42 Telefon, BT-43 E-Mail).
- **In der Mail** ist er die Antwortadresse (`Reply-To`), wenn seine E-Mail nicht die des Absenderkontos ist, und füllt die Platzhalter `{{sachbearbeiter}}`, `{{sachbearbeiter_funktion}}`, `{{sachbearbeiter_telefon}}` und `{{sachbearbeiter_email}}` der Vorlagen und der Mail-Fußzeile. Eine Vorlagenzeile, deren Sachbearbeiter-Platzhalter alle leer bleiben, entfällt.

Der Sachbearbeiter wird beim Ausstellen bzw. Abschließen als Momentaufnahme in `elager_beleg_bearbeiter` gespeichert und danach nie geändert (Trigger, wie bei der Rechnung selbst): Ändert jemand später sein Profil, bleibt der Beleg, wie er war. Belege von vor v45 bekommen ihren Sachbearbeiter beim ersten Versand danach; im PDF erscheint er bei ihnen nicht nachträglich.

## Steuer: Kleinunternehmer oder Regelbesteuerung

**Kleinunternehmer** (Haken in den Betriebsdaten der gültigen Version): Jede Position hat die Steuerkategorie `E` (steuerbefreit) mit dem Grund „Kleinunternehmer gemäß § 19 UStG“; die Rechnung trägt den Hinweis „Gemäß § 19 UStG wird keine Umsatzsteuer berechnet.“ und weist keine Umsatzsteuer aus. Ein Steuersatz über 0 wird abgelehnt. ElageR summiert die in ElageR ausgestellten Kleinunternehmer-Rechnungen (netto, Stornos abgezogen, Entwürfe nicht); andere Umsätze kennt es nicht, ob die Regelung noch gilt, bleibt Sache des Unternehmers bzw. der Steuerberatung. Ab 80 % der Grenzen (25.000 € Vorjahr, 100.000 € laufendes Jahr) gibt es eine Warnung. Abgelehnt wird eine Rechnung, wenn die Summe des Jahres mit ihr über 100.000 € hinausginge oder der Vorjahresumsatz schon über 25.000 € lag; dann zuerst die Betriebsdaten auf Regelbesteuerung umstellen (neue Version ohne den Haken).

**Regelbesteuerung:** Positionen mit 19 % oder 7 % (Kategorie `S`, Satz am Leistungsdatum aus der Tabelle der USt-Sätze). Die Rechnung zeigt dann die Spalte „USt %“ je Position. Innergemeinschaftliche Lieferungen, Reverse Charge, Ausfuhr und nicht steuerbare Umsätze (`K`, `AE`, `G`, `Z`) stellt ElageR noch nicht aus.

## Schritt 5: Per E-Mail senden

Eine ausgestellte Rechnung (auch eine Stornorechnung) verschickt **Per E-Mail senden** direkt vom Server. Entwürfe lassen sich nicht senden, stornierte Rechnungen nicht mehr (dann die Stornorechnung). Ist der Versand nicht eingerichtet, ist der Knopf grau, und darunter steht, wo man ihn einrichtet.

Der Dialog füllt alles vor; alles ist änderbar:

- **An:** die E-Mail-Adressen der Adresse mit Zweck „Rechnungen“, sonst „Allgemein“, sonst die E-Mail der Adresse; mehrere mit Komma. Darunter steht, woher die Empfänger stammen.
- **BCC an mich:** die E-Mail unter Einstellungen → Betrieb; sie steht nicht im Kopf der Mail.
  Legt das Absenderkonto eine Kopie in seinen IMAP-Ordner **Gesendet** (IMAP und Ordner Gesendet in Einstellungen → Mail eingetragen), heißt der Haken **Kopie in Gesendet (…)**: Die Kopie im Ordner Gesendet ist dann die Kopie, ein BCC an die eigene Adresse des Kontos geht nicht hinaus – sonst läge die Mail zusätzlich im Posteingang. ElageR legt die Kopie dann gleich beim Senden ab und wartet darauf höchstens 15 Sekunden; klappt die Ablage nicht oder dauert sie länger, geht sofort das BCC wie bisher hinaus, damit nichts verloren geht. BCC an fremde Adressen bleibt unverändert.
- **Betreff** und **Text** aus den Vorlagen unter Einstellungen → Betrieb. Der Text beginnt mit der Anrede des ersten Empfängers (`{{anrede}}`, z. B. „Sehr geehrte Frau Muster,“, sonst „Sehr geehrte Damen und Herren,“). Wer die Empfänger ändert, passt die Anrede im Text selbst an. Unter dem Text steht die **Mail-Fußzeile** der Organisation (Einstellungen → Mail) nach der Zeile `-- ` – sichtbar und änderbar wie der übrige Text; der Sachbearbeiter-Block darin nennt den Sachbearbeiter des Belegs. Antworten des Kunden gehen an den Sachbearbeiter (`Reply-To`), wenn seine E-Mail-Adresse nicht die des Absenderkontos ist. Gesendet wird über das persönliche Postfach des angemeldeten Benutzers, sonst über das Konto des Zwecks. Der Text darf höchstens 20 000 Zeichen haben.
- **Anhang:** immer das gespeicherte PDF/A-3 als `<Nummer>.pdf`, mit eingebetteter E-Rechnung; die Prüfsumme wird vor dem Senden geprüft. Der Dialog nennt den Absender.

**Senden** geht erst nach dem Haken **Empfänger und Text geprüft**. Wurde dieselbe Art schon versendet, nennt der Dialog Datum und Empfänger und verlangt zusätzlich den Haken **Ja, erneut senden**.

**Als Entwurf speichern** (ohne Haken) legt die fertige Mail – An, BCC, Betreff, Text, PDF, Absender – in den Ordner **Entwürfe** des Absenderkontos, statt sie zu senden; fehlt der Ordner, legt ElageR ihn an. Das Konto braucht dafür IMAP. Gesendet gilt die Rechnung dann noch nicht: Am Beleg steht „Als Entwurf abgelegt“ mit Zeit und Ordner, das Versandprotokoll bleibt unverändert. Ein **Angebot im Entwurf** wird dabei abgeschlossen (Nummer, PDF) – das geht nur mit dem Haken „Empfänger und Text geprüft“, wie beim Senden. Wird der Entwurf später in der [Mail-App]({{< relref "mail.md" >}}) gesendet, trägt ElageR den Versand wie aus dem Dialog ein (Versandprotokoll, Kopie in Gesendet und in den Projektordner). Das funktioniert genauso bei Angeboten und Bestellungen; eine Bestellung im Entwurf bleibt bis zum Senden ein Entwurf, ihr PDF wird mit dem Mailentwurf festgehalten. Ändern sich ihre Positionen vor dem Senden, schließt ElageR sie nicht ab und meldet das („Versand abschließen“ holt es nach).

## Schritt 6: Zahlungseingang

**Zahlung erfassen** fragt Datum (Vorgabe heute; nicht in der Zukunft, nicht vor dem Rechnungsdatum), Betrag (Vorgabe: der offene Saldo), das eigene Konto (**Bank** mit Auswahl des eigenen Bankkontos, **Kasse** oder **PayPal**), optional das Konto des Kunden, **Skonto** (nur Kleinunternehmer) und **Gebühr** (Bank oder PayPal, nicht bar). Teilzahlungen und Überzahlungen sind erlaubt. Jede Zahlung ist eine Buchung im Journal (Bank bzw. Kasse an Forderungen, Skonto: gewährte Skonti an Forderungen, Gebühr: Nebenkosten des Geldverkehrs an Bank). Der Status folgt dem Saldo: Saldo 0 oder kleiner heißt **bezahlt**. Die Rechnungsansicht zeigt Saldo, bezahlte Summe und alle Buchungen der Rechnung. Gebuchte Zahlungen ändert man nicht. Eine falsch erfasste Zahlung storniert **Zahlung stornieren** in der Buchungsliste der Rechnung (Rückfrage): Gegenbuchung dieser Zahlung samt ihrem Skonto und ihrer Gebühr; steigt der Saldo über 0, ist die Rechnung wieder ausgestellt. Skonto darf mit dem Zahlbetrag den offenen Betrag nicht übersteigen. Zahlungen werden im Kontenrahmen gebucht, in dem die Rechnung gebucht ist.

**Guthaben erstatten:** Hat der Kunde ein Guthaben (negativer Saldo – eine bezahlte, dann stornierte Rechnung oder eine Überzahlung), erscheint an der Rechnung **Guthaben erstatten** (auch über den Link in den offenen Posten). Datum (nicht in der Zukunft, nicht vor der letzten Buchung der Rechnung), Betrag (Vorgabe: das ganze Guthaben, nie mehr), Konto (Bank, Kasse, PayPal) und optional das Konto des Kunden wählen; ElageR fasst die Erstattung zusammen und fragt nach. Gebucht wird **Forderungen an Bank, Kasse bzw. PayPal**; danach ist der Saldo 0 (eine stornierte Rechnung bleibt storniert). Die EÜR mindert die Einnahmen im Monat der Erstattung, verteilt wie die Zahlung auf die Erlöskonten der Rechnung. Eine falsche Erstattung hebt **Erstattung stornieren** in der Buchungsliste der Rechnung auf (Gegenbuchung, das Guthaben ist wieder offen). Liegt das Datum in einem festgeschriebenen Monat, bucht ElageR wie bei Zahlungen zum 1. des ersten offenen Monats.

## Buchhaltung: Journal und offene Posten

Der Bereich **Buchhaltung** im Reiter „Verkauf“ (`#/sales/journal`) zeigt das **Journal** (filterbar nach Monat, Konto und Beleg) und die **offenen Posten** (Rechnungen mit Saldo ungleich 0). Jede Buchung hat eine lückenlose Nummer `BU<Jahr>-000001`, Soll- und Habenkonto aus der Kontenzuordnung (Einstellungen → Betrieb → Kontenzuordnung) und den Beleg. ElageR bucht automatisch in derselben Transaktion:

- **Ausstellen:** Kleinunternehmer Forderungen an Erlöse Kleinunternehmer (SKR03 8195, SKR04 4185); Regelbesteuerung je Steuersatz Forderungen an Erlöse netto und Forderungen an Umsatzsteuer.
- **Zahlung:** siehe oben.
- **Storno:** Gegenbuchung jeder Ausstellungsbuchung (Soll und Haben getauscht, Verweis auf die stornierte Buchung). Zahlungen bleiben stehen; eine bezahlte, dann stornierte Rechnung zeigt den Betrag als Guthaben des Kunden (negativer Saldo); zurückzahlen mit **Guthaben erstatten**.
- **Zahlungsstorno:** Gegenbuchung aller Buchungen einer Zahlung.

Fehlt in der Kontenzuordnung ein Konto, das eine Rechnung braucht, stellt ElageR sie nicht aus und nennt den Buchungsfall. Das Journal ist per Trigger unveränderbar: kein Ändern, kein Löschen, auch nicht per SQL; in festgeschriebene Monate kann nichts gebucht werden. **Nachbuchen** bucht Rechnungen, die vor dem Journal ausgestellt, bezahlt oder storniert wurden (alte Zahlungen auf die Bank); mehrfaches Ausführen bucht nichts doppelt.

### Manuelle Buchung

**Manuelle Buchung** (im Journal) bucht ohne Rechnung oder Eingangsbeleg – als Eigenbeleg mit Pflichttext (höchstens 60 Zeichen), Belegdatum, Betrag und optional Projekt. Vorlagen:

- **Privatentnahme (Geld):** Privatentnahmen (SKR03 1800, SKR04 2100) an Bank, Kasse oder PayPal.
- **Privateinlage (Geld):** Bank, Kasse oder PayPal an Privateinlagen (SKR03 1890, SKR04 2180).
- **Geldtransit:** zwischen Bank, Kasse und PayPal, z. B. Bargeld abgehoben (Kasse an Bank).
- **Nebenkosten des Geldverkehrs:** Bank- oder PayPal-Gebühren an Bank, Kasse oder PayPal (Konto aus der Kontenzuordnung).
- **Korrekturbuchung:** zwischen zwei Aufwands- oder zwei Erlöskonten, mit Bezug auf die korrigierte Buchung oder den Beleg (der Text beginnt mit „Korr. …“).
- **Frei:** Konto an Gegenkonto aus dem Kontenrahmen. Forderungen und Verbindlichkeiten gehen nicht frei – Zahlungen über die Rechnung bzw. den Eingangsbeleg.

Die Konten kommen aus der Kontenzuordnung (Steuerberater prüft). Vor dem Buchen fragt ElageR nach; danach ist die Buchung unveränderbar. Eine falsche manuelle Buchung hebt **Stornieren** in ihrer Zeile mit einer Gegenbuchung auf.

### Kontoblatt, Summen und Salden

**Kontoblatt:** alle Buchungen eines Kontos mit Gegenkonto und laufendem Saldo (Soll − Haben), Anfangs- und Endsaldo; mit **Personenkonto** nur die eines Kunden oder Lieferanten (z. B. 1400 Forderungen eines Kunden). **Summen und Salden:** je Konto Anfangssaldo, Soll, Haben und Endsaldo eines Monats oder Jahres; Erlös- und Aufwandskonten beginnen jedes Jahr bei 0 – im Kontoblatt ebenso (ab dem 1.1. des Jahres von „von“). Ein Ergebnisvortrag auf das Kapitalkonto erfolgt nicht; Konten ohne Typ zählen wie Bestandskonten (Typ in der Kontenliste setzen). Ein Klick auf ein Konto öffnet sein Kontoblatt. Grundlage ist der vollständige Kontenrahmen (SKR04 aus der GnuCash-Vorlage, SKR03 aus scka-de/german-accounting und der GnuCash-Vorlage – SKR03 ist damit nicht der vollständige DATEV-Rahmen).

### EÜR

Der Reiter **EÜR** zeigt die Einnahmen-Überschuss-Rechnung eines Jahres nach dem **Zuflussprinzip** – eine **interne Auswertung, keine Steuerberatung**. Rechnungen zählen erst, wenn sie bezahlt sind (Skonto nicht), Eingangsbelege bei Zahlung; privat bezahlte Belege und Einlagebelege zählen bei der Freigabe. Privateinlagen und -entnahmen und Geldtransit sind keine Einnahmen oder Ausgaben und stehen unter „Nicht erfasst“. Gegliedert nach Konten und Monaten, mit Überschuss bzw. Verlust. Darunter die Summen je **Zeile der Anlage EÜR** – nur mit Bezeichnung, ohne Zeilennummer; ein Klick auf die Zeile eines Kontos ordnet sie zu („–“ entfernt die Zuordnung). Anfangs haben nur drei Konten eine Zeile (Kleinunternehmer-Erlöse, Wareneingang, Fremdleistungen); alles andere steht unter „ohne Zuordnung“, bis man es zuordnet. Die Zuordnung prüft der Steuerberater. Gezählt wird das Buchungsdatum (bei verspäteten Belegen der 1. des ersten offenen Monats). **CSV herunterladen** liefert alles für die Tabellenkalkulation.

### Perioden festschreiben

Unter **Perioden** schreibt man abgeschlossene Monate fest – endgültig. Danach ist keine **manuelle** Buchung (und kein Storno einer manuellen Buchung) mit Datum in diesem Monat oder davor mehr möglich; ElageR sagt, ab welchem Datum gebucht werden kann. **Automatische** Buchungen mit einem Datum darin – ein verspätet freigegebener Eingangsbeleg, eine Zahlung, ein Storno – bucht ElageR zum 1. des ersten offenen Monats; das Belegdatum bleibt am Beleg und steht im Buchungstext („Beleg vom 05.03.2026“). Die Freigabe zeigt das vorher als Warnung, die Zahlungsdialoge fragen nach. Nur der Reihe nach, ohne Lücke, nur abgelaufene Monate. Vorher zeigt ElageR eine Zusammenfassung (Buchungen und Summe des Monats, noch nicht freigegebene Eingangsbelege und Rechnungsentwürfe) und fragt nach. Die Art wählt man einmalig unter Einstellungen → Betrieb: **von Hand** (mit Warnung, wenn offene Monate älter als zwei Monate sind) oder **automatisch** eine feste Zahl Tage nach Monatsende (der Server schreibt dann stündlich fest, was fällig ist). Die Automatik beginnt erst, wenn ein Monat **von Hand** festgeschrieben ist; einen Monat mit Eingangsbelegen im Status neu oder Rechnungs- bzw. Angebotsentwürfen darin schreibt sie nicht fest, sondern hält dort an und nennt unter Perioden den Grund. Die KI kann nicht festschreiben.

### DATEV-Export

Der Reiter **DATEV-Export** liefert dem Steuerberater das Journal als **Buchungsstapel** (DATEV-Format EXTF, CSV) und die **Debitoren/Kreditoren** (Stammdaten der Personenkonten). Vorher unter Einstellungen → Betrieb → **DATEV-Export** die **Beraternummer** und **Mandantennummer** eintragen (bekommt man vom Steuerberater; ohne sie gibt es keinen Export), dazu Sachkontenlänge (Vorgabe 4, passt zu SKR03/SKR04) und Beginn des Wirtschaftsjahres (Vorgabe 01.01.).

Zeitraum wählen (innerhalb **eines** Wirtschaftsjahres – je Wirtschaftsjahr ein Stapel); die Vorschau zeigt Anzahl und Summe der Buchungen, wie viele davon festgeschrieben sind, nicht festgeschriebene Monate als Hinweis und alles, was den Export verhindert. Buchungen in festgeschriebenen Monaten gehen mit Festschreibung 1 hinaus, die übrigen mit 0. Forderungen und Verbindlichkeiten stehen in der Datei auf dem **Personenkonto**: Debitor = **Kundennummer der Adresse** (fünfstellig 10000–69999), Kreditor = die von ElageR vergebene Kreditorennummer (70000–99999). Fehlt eine Kundennummer oder ist sie keine solche Zahl, nennt die Vorschau die Adresse – Kundennummer in der Adresse eintragen und neu laden. Stornos erscheinen wie im Journal als Gegenbuchung. Die Datei ist Windows-1252 (wie DATEV es erwartet), Dezimalkomma, Belegdatum TTMM.

Die Stammdaten enthalten nur die im Zeitraum bebuchten Personenkonten mit Name, Anschrift, USt-IdNr. und der ersten aktiven Bankverbindung der Adresse (IBAN vollständig – die Datei ist nur für den Steuerberater). **Das DATEV-Format ist ohne vorliegende Spezifikation umgesetzt: vor der ersten Übergabe mit dem DATEV-Prüfprogramm bzw. vom Steuerberater prüfen lassen.**

Die Dateien **nicht in Excel öffnen und wieder speichern**: Excel macht aus Texten Formeln, ändert die Kodierung und streicht führende Nullen – die Datei ist danach für DATEV unbrauchbar. ElageR schützt die Texte nicht gegen Formeln, weil DATEV sie unverändert erwartet. Zum Ansehen einen Texteditor nehmen oder einfach neu herunterladen.

Die Vorschau warnt auch, wenn eine als Debitor exportierte Adresse zugleich Lieferant ist (dort ist die Kundennummer oft „unsere Nummer beim Lieferanten“), wenn die Kundennummer einer Adresse von der auf ihren Rechnungen abweicht, und wenn die Kontenzuordnung von Forderungen oder Verbindlichkeiten nach Buchungen geändert wurde.

### Bankabgleich

Der Reiter **Bankabgleich** liest Kontoauszüge ein und ordnet die Umsätze den offenen Rechnungen und Eingangsbelegen zu. Möglich sind **CAMT.053** (Tagesauszug, XML), **CAMT.052** (Umsätze untertags), **MT940** (SWIFT-Text, `.sta`) aus dem Onlinebanking und der **PayPal-Aktivitätenexport** (CSV, deutsch oder englisch).

1. **Kontoauszug einlesen …** wählen. Die Vorschau zeigt Format, Konto laut Datei, Zeitraum, Anzahl der Umsätze, Summe der Ein- und Ausgänge, Endsaldo und wie viele Umsätze schon bekannt sind. ElageR schlägt das Zahlungskonto vor: bei CAMT und MT940 das eigene Bankkonto mit der IBAN (bzw. BLZ und Kontonummer) des Auszugs, bei PayPal-CSV PayPal. Ein Auszug gehört nie zur Kasse; passt die IBAN nicht zum gewählten Bankkonto, lehnt ElageR ab.
2. **Importieren.** Die Datei wird unverändert gespeichert (unter **Originaldatei** wieder herunterladbar) und lässt sich nicht ein zweites Mal einlesen. Überschneiden sich zwei Auszüge, übernimmt ElageR nur die neuen Umsätze (erkannt an der Referenz der Bank mit Tag und Betrag). Sieht ein neuer Umsatz einem schon gespeicherten nur ähnlich – gleicher Tag, Betrag und Gegenkonto, aber andere Kennung, etwa wenn erst der Untertags-Auszug (CAMT.052) und später der Tagesauszug (CAMT.053) kommt –, nennt die Vorschau ihn unter **Mögliche Duplikate**: angehakt wird er übersprungen, sonst übernommen. Eine Sammelbuchung der Bank wird nur in Einzelposten aufgeteilt, wenn deren Beträge genau die Summe ergeben. Nur gebuchte Umsätze zählen; vorgemerkte und – bei PayPal – nicht abgeschlossene oder fremde Währungen werden übersprungen und genannt. PayPal-Gebühren werden ein eigener Umsatz.
3. **Vorschläge prüfen.** Zu jedem offenen Umsatz zeigt ElageR passende Belege als Schaltflächen mit Konfidenz; der Grund steht im Tooltip. Vorrang hat eine **Rechnungs- oder Belegnummer im Verwendungszweck** (`RE…`, `GS…`, `EB…` oder die Rechnungsnummer des Lieferanten), danach die **IBAN** des Zahlers aus den Bankverbindungen der Adresse bzw. des Eingangsbelegs, bei Lieferanten zuletzt der Name. Ein kleinerer Betrag ist ein Teilbetrag. Nennt der Verwendungszweck mehrere Rechnungen oder ergibt der Betrag genau die Summe mehrerer offener Posten desselben Kunden bzw. Lieferanten, schlägt ElageR eine **Sammelzahlung** vor. Ist eine Umbuchung zwischen zwei eigenen Konten schon vom anderen Konto aus gebucht, erscheint **Mit Geldtransit … verknüpfen**. Liegt der Buchungstag **vor dem Rechnungs- bzw. Belegdatum** (Vorauszahlung), steht ein Hinweis unter dem Vorschlag: so eine Zahlung bucht ElageR nicht – Datum des Belegs prüfen oder den Umsatz anders buchen.
4. **Bestätigen.** Ein Klick auf einen Vorschlag zeigt, was gebucht wird – Betrag, Konto, Buchungsdatum, offener Betrag vorher und nachher – und bucht erst nach der Rückfrage, genau wie „Zahlung erfassen“ an der Rechnung bzw. am Eingangsbeleg (Teilzahlungen wie dort). Mehr als offen oder eine schon bezahlte Rechnung bucht ElageR nur, wenn **Überzahlung** angehakt ist; der Rest steht dann als Guthaben. Liegt der Buchungstag in einem festgeschriebenen Monat, bucht ElageR zum 1. des ersten offenen Monats. **Nichts wird automatisch gebucht.**
5. Ohne passenden Vorschlag: **Offenen Posten zuordnen** (Rechnung oder Eingangsbeleg aus der Liste wählen; mit **Teil hinzufügen** mehrere – eine Sammelzahlung –, die Beträge müssen genau den Umsatz ergeben, ein Rest lässt sich mit einer Vorlage buchen; liegt der Buchungstag in einem festgeschriebenen Monat, buchen alle Teile – auch die Vorlage – zum 1. des ersten offenen Monats, der Text der Vorlage nennt „Umsatz vom …“), **Mit Vorlage buchen** (Nebenkosten des Geldverkehrs, Privatentnahme, Privateinlage, Geldtransit zu einem anderen Zahlungskonto oder eigenen Bankkonto – wie die manuelle Buchung; ein Datum im festgeschriebenen Monat lehnt ElageR ab) oder **Ignorieren** mit Grund (z. B. „bucht der Steuerberater“). Einen Geldtransit, den es schon gibt, bucht ElageR nicht ein zweites Mal: Der Umsatz des anderen Kontos wird nur **verknüpft**.
6. **Lösen** macht eine Zuordnung rückgängig: Alle Buchungen des Umsatzes (bei einer Sammelzahlung jeder Teil) werden storniert (Gegenbuchung, nichts wird gelöscht), der Umsatz ist wieder offen. Ein nur verknüpfter Geldtransit bleibt gebucht – er gehört zum anderen Konto. Ein ignorierter Umsatz wird einfach wieder offen.

Über der Liste vergleicht ElageR den **Endsaldo** des gewählten Auszugs mit dem Saldo des Sachkontos dieses Bankkontos (bzw. PayPal) im Journal am selben Tag. Eine Differenz ist eine **Warnung**, kein Fehler – typisch sind noch offene Umsätze, eine fehlende Eröffnungsbuchung oder Buchungen, die wegen Festschreibung im Folgemonat stehen.

**Sachkonten und Eröffnungsbuchung** (unter der Liste aufklappen): Jedes eigene Bankkonto sollte ein **eigenes Sachkonto** haben, sonst teilen sich alle das Konto „Bank“ (SKR03 1200, SKR04 1800) und der Saldenabgleich umfasst alle. ElageR schlägt die nächste freie Nummer vor; **Übernehmen** ordnet sie zu (gilt für neue Buchungen; die Nummer mit dem Steuerberater abstimmen). **Eröffnen …** bucht den **Anfangsbestand** eines Zahlungskontos zum Stichtag – vorgeschlagen aus dem Anfangssaldo des ersten Kontoauszugs –, gegen **Saldenvorträge** (SKR03/SKR04 9000, vom Steuerberater prüfen lassen) oder **Privateinlage**; ein negativer Bestand (Überziehung) nur gegen Saldenvorträge. Je Sachkonto gibt es eine Eröffnungsbuchung, und ihr Stichtag liegt vor allen anderen Buchungen dieses Kontos; zum Korrigieren im Journal stornieren und neu buchen. In einem festgeschriebenen Monat geht es nicht. Hat ein Bankkonto schon Buchungen, bleibt sein zugeordnetes Sachkonto fest (ändern oder lösen wird abgewiesen).

## Eingangsbelege (Ausgaben)

Lieferantenrechnungen und Quittungen erfasst der Reiter **Eingangsbelege** im Bereich Buchhaltung. Gebucht wird erst bei der **Freigabe**; bis dahin ist ein Beleg frei änderbar und bucht nichts.

1. **Erfassen:** **Beleg erfassen** öffnet den Dialog. Eine Datei wählen (PDF, ZUGFeRD-/Factur-X-PDF, XRechnung als XML, Foto) – ElageR liest eine E-Rechnung sofort und füllt Lieferant (per USt-IdNr., IBAN oder Name; nur ein eindeutiger Treffer), Rechnungsnummer des Lieferanten, Datum, Fälligkeit, Bruttobetrag und Netto/USt je Satz vor und zeigt Hinweise (Gutschrift, fremde Währung, Summe weicht ab, Rechnung schon erfasst). Eine **Gutschrift** des Lieferanten (Typ 381) erkennt ElageR an der E-Rechnung; von Hand wählt man unter **Belegart** „Gutschrift“ und optional den **ursprünglichen Beleg** (freigegebene Belege desselben Lieferanten; die Gutschrift übernimmt dann sein Projekt). Noch ist nichts gespeichert: Felder prüfen, **Aufwand** wählen (Wareneingang/Material, Werkzeuge und Kleingeräte, GWG bis 800 € netto, Bürobedarf, Porto, Software, Fremdleistung, Nebenkosten des Geldverkehrs), dann **Erfassen**. Der Beleg bekommt die Nummer `EB<Jahr>-0001` (lückenlos, nie gelöscht), die Datei wird mit SHA-256 unveränderbar gespeichert. Ohne Datei geht es auch von Hand. In der Mail-App übernimmt **Als Eingangsbeleg übernehmen** einen PDF- oder XML-Anhang genauso.
2. **Kreditorennummer:** Der erste Beleg eines Lieferanten gibt seiner Adresse eine feste Kreditorennummer 70000–99999.
3. **Freigeben:** zeigt vorher die Buchung (Konto Soll an Haben, Betrag, Datum, Kreditor) und fragt nach. Darüber stehen – auch schon im Beleg – **Warnungen**, die vor der Freigabe zu prüfen sind: Lieferant nur über den Namen zugeordnet, IBAN der Rechnung weicht von der hinterlegten Bankverbindung des Lieferanten ab (oder es ist keine hinterlegt; Vorsicht vor gefälschten Rechnungen), bei einer Gutschrift ein noch offener ursprünglicher Beleg (ElageR verrechnet nicht). Die IBAN der Rechnung ändert die Adresse nie. Als Kleinunternehmer ist der Bruttobetrag die Ausgabe (keine Vorsteuer): **Aufwand an Verbindlichkeiten** (SKR03 1600, SKR04 3300). Ist unter „Bei Freigabe“ Bank, Kasse oder PayPal mit Zahlungsdatum gewählt (schon bezahlt, z. B. per PayPal), bucht ElageR **Aufwand an Bank, Kasse bzw. PayPal**. Abgewiesen wird ein Beleg ohne Lieferant, Datum, Betrag oder Aufwand, mit Summen je Satz, die nicht zum Brutto passen, mit einer schon freigegebenen Rechnungsnummer desselben Lieferanten, ein GWG über 800 € netto, eine Gutschrift zu einem privat bezahlten Beleg bzw. Eigen- oder Einlagebeleg (siehe unten) und – bei Regelbesteuerung – jeder Beleg (Vorsteuer bucht ElageR noch nicht). Danach ist der Beleg gesperrt (auch per SQL).
4. **Zahlung erfassen** (im Beleg oder unter **Offene Verbindlichkeiten**): Verbindlichkeiten an Bank, Kasse oder PayPal, Teilzahlungen erlaubt; eine Gebühr (Bank, PayPal) wird eigens gebucht. Mehr als offen (**Überzahlung**) bucht ElageR nur nach Rückfrage: der Überschuss steht dann als **Guthaben beim Lieferanten** (negativer Saldo) in den offenen Verbindlichkeiten. **Zahlung stornieren** kehrt eine Zahlung samt Gebühr um.
5. **Stornieren** (freigegebener Beleg, falsch erfasst): alle Buchungen des Belegs werden gegengebucht – die Freigabe **und jede dazu gebuchte Zahlung** (die Zahlungen werden also mit storniert), Saldo 0. Ein neuer, noch nicht freigegebener Beleg wird stattdessen **verworfen** (die Nummer bleibt belegt).

### Scans per KI lesen

Ein gescanntes PDF (z. B. vom Kopierer per Scan-to-Mail) oder ein Foto hat keine E-Rechnungsdaten; ohne Hilfe bleiben alle Felder leer. ElageR kann solche Belege mit dem **Bild-Modell des KI-Chats** lesen – derselbe OpenAI-kompatible Server wie im Kamera-Fenster (etwa die lokale KI), nie ein Cloud-Dienst als Ersatz.

- **Einschalten:** Einstellungen → KI → **Belege per KI lesen (OCR)** (ab Werk aus). Dort Server (leer: Standard-Server), Modell (leer: das Modell mit der Rolle „Bild“, sonst das Chat-Modell; es muss Bilder lesen können), **Seiten je Beleg** (Standard 2, höchstens 5) und den **Kontext des Modells** in Tokens (Standard 32768). Gespeichert in der ElageR.ini unter `[KI]` als `Belege`, `BelegeServer`, `BelegeModell`, `BelegeSeiten`, `BelegeKontext`; der API-Schlüssel bleibt beim Server.
- **Automatisch** nur für PDFs **ohne Textebene** und Fotos (JPEG, PNG, WebP) – nie für ZUGFeRD/XRechnung und nie für ein PDF mit Text: beim Mailabruf der Eingangsrechnungen und beim Hochladen im Dialog **Beleg erfassen**. Die KI füllt Lieferant (danach die Adresse per USt-IdNr., IBAN oder Name wie bei E-Rechnungen), Anschrift, Rechnungsnummer, Datum, Fälligkeit, Beträge je Steuersatz, Bestell- und Auftragsnummer und Belegart vor. In die **Bemerkung** kommt „Per KI gelesen (Server / Modell) – prüfen: …“ mit den gefüllten Feldern, einem Zahlungshinweis vom Beleg (z. B. „per PayPal bezahlt“) und den gelesenen Positionen. Der Beleg bleibt **neu**: gebucht oder freigegeben wird nie etwas, die Zahlungsart setzt die KI nicht.
- **Geprüft** wird, was die KI liefert: Belegdatum und Fälligkeit plausibel (Fälligkeit nicht vor dem Belegdatum), USt-IdNr. und IBAN mit Prüfziffer (sonst verworfen mit Hinweis), Netto + USt = Brutto auf 2 Cent, USt passend zum Satz; Minusbeträge gelten als Gutschrift. Eine von der KI gelesene Belegart bleibt änderbar.
- **Eigene Daten:** Liest die KI die **eigene** USt-IdNr. oder die IBAN eines eigenen Bankkontos (etwa aus „wir buchen den Betrag von Ihrem Konto … ab“), übernimmt ElageR sie nicht als Lieferant und sucht damit keine Adresse; ein Hinweis nennt das. So wird eine Lastschrift-Rechnung nicht als eigener Beleg übersprungen.
- **PDF mit Text?** Ob ein PDF eine Textebene hat, prüft ElageR innerhalb der Zeit des Abrufs. Lässt sich das nicht feststellen (Prüfung belegt, abgebrochen, PDF unlesbar), geht der Beleg **nicht** an die KI – Hinweis „Textebene … nicht prüfbar – im Beleg Mit KI lesen wählen“.
- **Mit KI lesen:** Im Beleg (Status neu, mit Scan oder Foto) liest der Knopf die Datei erneut – auch wenn der Schalter aus ist. Ungespeicherte Änderungen im Formular speichert ElageR vorher (nach Rückfrage); während die KI liest, ist das Formular gesperrt. Leere Felder werden gefüllt, und zwar auf dem Stand nach der Antwort der KI – was in der Zwischenzeit gespeichert wurde, bleibt. Ausgefüllte Felder, die die KI anders gelesen hat, zeigt ElageR danach und überschreibt sie nur nach Rückfrage. Hat der Beleg eine Lieferantenadresse, bleiben Name, Anschrift, USt-IdNr. und IBAN die der Adresse. Bringt das Lesen nichts Neues, ändert ElageR den Beleg nicht und schreibt keinen weiteren Vermerk.
- **Überschreiben und Beträge:** Beträge gelten als Gruppe. Mit Überschreiben (`ueberschreiben: true`) ersetzt ElageR alle Beträge durch die gelesenen – hat die KI nur den Bruttobetrag erkannt, werden die bisherigen Beträge je Steuersatz dabei **geleert** und müssen von Hand aufgeteilt werden.
- **Grenzen:** Ein Beleg darf höchstens 2 Minuten dauern, es liest immer nur ein Beleg zur Zeit; ein Mailabruf hat für alle Scans zusammen 4 Minuten, danach heißt es „im Beleg Mit KI lesen wählen“. Antwortet der Server nicht, liefert er Unsinn oder kann das Modell keine Bilder lesen, bleibt der Beleg wie bisher leer, mit einem kurzen Hinweis in der Bemerkung – der Abruf scheitert daran nie.
- **Kontextfenster:** Lokale Modelle haben oft nur 32k Tokens für Prompt, Bilder und Antwort. ElageR schickt einen Beleg in **einer** Anfrage mit kurzem Prompt, verlangt kompaktes JSON und begrenzt die Antwort auf 1200 Tokens. Seiten werden auf 1600 Pixel an der langen Seite verkleinert (große Fotos als Graustufen-PNG) und mit etwa einem Token je 28 × 28 Pixel gerechnet (A4-Seite ≈ 2400 Tokens); was nicht in den eingestellten Kontext passt, bleibt weg („Nur 1 von 3 Seiten per KI gelesen“). Passt nicht einmal eine Seite oder meldet der Server, die Anfrage passe nicht in den Kontext, endet das Lesen mit einer deutschen Meldung, ohne Wiederholung.
- **Gescannte PDFs** rendert `pdftoppm` aus poppler-utils (das Debian/RPM-Paket empfiehlt es: `sudo apt install poppler-utils`). Fehlt es (Windows, macOS ohne poppler), steht „pdftoppm fehlt“ im Hinweis; Fotos gehen trotzdem.
- **KI und API:** `POST /api/sales/incoming/{id}/ki-lesen` mit `{"ueberschreiben": false}` liefert den Beleg, die gefüllten Felder, die abweichenden (`abweichend`, mit dem Wert für `PUT /api/sales/incoming/{id}`) und Hinweise; MCP `read_incoming_document_ai` (nur mit `confirm: true`).

Auftragsbestätigungen als Scan liest der AB-Abholer noch nicht per KI.

**Gutschrift des Lieferanten (Rücksendung, Preisnachlass):** Die Freigabe einer Gutschrift bucht umgekehrt **Verbindlichkeiten an Aufwand** (Buchungsfall des Belegs) und mindert so den Aufwand – auch im Ergebnis je Projekt. Ist unter „Bei Freigabe“ schon Bank, Kasse oder PayPal gewählt (Geld bereits erhalten), bucht sie **Bank an Aufwand**. Eine Gutschrift wird nicht bezahlt: Ihr Saldo ist negativ (Guthaben beim Lieferanten). Zahlt der Lieferant das Geld aus, bucht **Erstattung erhalten** (im Beleg oder in den offenen Verbindlichkeiten, mit Zusammenfassung und Rückfrage) **Bank, Kasse bzw. PayPal an Verbindlichkeiten**, höchstens das Guthaben; dasselbe gleicht eine Überzahlung aus. Die EÜR zählt nur den Geldfluss: Eine Gutschrift ohne Erstattung ändert die Ausgaben nicht, die Erstattung mindert sie im Monat, in dem das Geld kommt. **Erstattung stornieren** hebt eine Erstattung auf. ElageR **verrechnet nicht**: Eine Gutschrift auf einen noch offenen Beleg oder eine spätere Rechnung desselben Lieferanten bleibt Guthaben, der Beleg bleibt offen – beide getrennt bezahlen bzw. erstatten. Die Gutschriften auf einen Beleg dürfen zusammen nicht mehr als sein Betrag sein. Eine Gutschrift zu einem **privat bezahlten** Einkauf, Eigen- oder Einlagebeleg bucht ElageR nicht (ob sie die Privateinlage mindert, klärt der Steuerberater).

**Privat bezahlt (Privateinlage):** Hat der Inhaber eine betriebliche Ausgabe aus eigener Tasche bezahlt, unter „Bei Freigabe“ **Privat bezahlt (Privateinlage)** wählen. Die Freigabe bucht dann **Aufwand an Privateinlagen** (SKR03 1890, SKR04 2180 – vom Steuerberater prüfen lassen); es entsteht keine Verbindlichkeit, der Beleg gilt als bezahlt (ohne Datum am Belegdatum).

### Eigenbeleg und Einlagebeleg

Zwei Belege, die ElageR selbst als PDF erstellt – beide landen als Eingangsbeleg mit Status neu in der Liste (mit Art „Eigenbeleg“ bzw. „Einlagebeleg“) und werden wie jeder andere geprüft und freigegeben.

- **Eigenbeleg erstellen** – nur, wenn zu **einer** Ausgabe der Originalbeleg fehlt (Quittung verloren, Barkauf ohne Beleg). Angeben: Datum, Verkäufer bzw. Empfänger (Adresse oder Name; zur Freigabe ist eine Adresse nötig), Positionen (Bezeichnung, Menge, Einzelpreis brutto), **Grund**, warum das Original fehlt (Pflicht), Projekt, Aufwand und wie bezahlt wurde (Bank, Kasse, PayPal, privat oder noch offen). ElageR erstellt das PDF „Eigenbeleg“ mit Nummer, allen Angaben, Erstelldatum, Ersteller und einer Zeile für Ort, Datum und Unterschrift. **Ausdrucken und unterschreiben.** Das Finanzamt erkennt Eigenbelege nur in Ausnahmefällen an; die Freigabe warnt daher „Eigenbeleg – nur in Ausnahmefällen anerkannt“. Wer regelmäßig ohne Beleg kauft, braucht einen anderen Weg (Quittung verlangen, Kontoauszug).
- **Einlagebeleg erstellen** – wenn der Inhaber Waren **privat gekauft** hat und sie dem Betrieb überlässt (Sacheinlage), etwa Material für ein Kundenprojekt aus dem Baumarkt. Angeben: Datum der Einlage, Projekt, Positionen mit **Wert** (privater Brutto-Einkaufspreis), wo und wann gekauft, und die **privaten Kaufbelege als Anhänge** (PDF oder Foto, mehrere). **Positionen aus Lagerbewegungen übernehmen** schlägt Zugänge vor, deren Grund das Wort „Einlage“ nennt (nicht „Einlagerung“; mit Projekt: die dieses Projekts), sowie Entnahmen für das Projekt, wenn es zu dieser Ware keinen Einlage-Zugang gibt. Wert, Verkäufer und Kaufdatum trägst du ein – das angezeigte Datum der Lagerbuchung ist kein Kaufdatum. Eine schon eingelegte Bewegung ist mit ihrem Einlagebeleg markiert und lässt sich nicht ein zweites Mal übernehmen. Das PDF „Einlagebeleg“ zeigt Positionen, Summe, den Hinweis „Sacheinlage aus dem Privatvermögen“ und eine Unterschriftszeile. Als Einlegender ist die Adresse des Inhabers Pflicht. Die Freigabe bucht die Summe als **Aufwand (Vorgabe Wareneingang) an Privateinlagen**; sollen Teile auf verschiedene Aufwandskonten, je einen Einlagebeleg erstellen. Fehlende Kaufbelege reicht **Anhänge hinzufügen …** im geöffneten Beleg nach (mehrere auf einmal, solange er neu ist; ElageR zeigt vorher Dateinamen und Größen und fragt nach; höchstens 20 Anhänge, keine Datei doppelt, das Beleg-PDF bleibt unverändert). Anhänge sind nach der Freigabe unveränderbar und lassen sich nicht entfernen – bei einem falschen Anhang den Beleg verwerfen und neu erstellen.

**Welcher Beleg wann?** Fehlt zu einer Ausgabe des Betriebs nur der Beleg: Eigenbeleg. Hat der Inhaber privat gezahlt und **hat** einen Beleg: normalen Eingangsbeleg mit „Privat bezahlt“. Hat er privat gekauft und bringt die Ware (mit seinen privaten Belegen) in den Betrieb ein: Einlagebeleg. Was im PDF steht – Betrag, Datum, Verkäufer bzw. Name, Zahlung, Aufwand, Projekt, Grund –, lässt sich danach nicht mehr ändern; bei einem Fehler den Beleg verwerfen und neu erstellen. Einzige Ausnahme: Stand beim Eigenbeleg nur ein Name, darf eine Adresse mit genau diesem Namen nachgetragen werden (für die Freigabe nötig). Text und Fälligkeit bleiben änderbar. Eigene PDF-Vorlage: `vorlage/eigenbeleg.typ` im Rechnungsordner.

**Offene Verbindlichkeiten** listet freigegebene Belege mit offenem Betrag (ältester zuerst, mit Fälligkeit und Tagen überfällig); Gutschriften und Überzahlungen stehen dort mit negativem Saldo und dem Knopf **Erstattung erhalten**.

**Eingangsrechnungen per Mail:** Hat ein Mailkonto mit IMAP den Zweck **Eingangsrechnungen** (Einstellungen → Mail), holt ElageR alle paar Minuten (im selben Lauf wie der Antwortabruf, `[Mail] Antwortabruf`) und per Knopf **Mails abrufen** neue Mails aus dessen Posteingang (letzte 30 Tage). Jeder PDF- oder XML-Anhang wird genau einmal ein Beleg mit Status neu (vorbefüllt, nichts gebucht, ✉ in der Liste). Danach verschiebt ElageR die Mail in den Ordner **ElageR/erfasst** – oder, wenn die Rechnung eine Bestellung `BE…` eines Projekts mit eingeschaltetem Mailordner nennt, in den Ordner dieses Projekts. In den Projektordner nur, wenn er schon angelegt ist und auf demselben Mailkonto liegt; sonst ebenfalls **ElageR/erfasst**. Kann der Server weder MOVE noch UIDPLUS, bleibt das Original mit `\Deleted` markiert stehen (kein EXPUNGE). Ein Anhang, der sich nicht lesen lässt, wird trotzdem Beleg (ohne Vorbefüllung). Wird aus einer Mail mit PDF-/XML-Anhang kein Beleg (Anhang leer oder größer als 20 MB, Fehler beim Erfassen), bleibt sie im Posteingang und erscheint über der Liste unter **Mails zum Prüfen** mit dem Grund; **Erneut abrufen** lässt sie beim nächsten Abruf noch einmal lesen. Schickt ein Absender eine andere Rechnung mit derselben Message-ID, wird sie neu erfasst, mit dem Hinweis „auf Doppel prüfen“ in der Bemerkung. **Eigene Rechnungen** übernimmt ElageR nicht: Nennt ein Anhang den eigenen Betrieb als Verkäufer (gleiche USt-IdNr. oder IBAN eines eigenen Bankkontos) oder ist er dieselbe Datei wie das PDF einer eigenen Rechnung, Gutschrift, eines Angebots oder einer Bestellung (etwa die BCC-Kopie), wird er kein Beleg. Hat die Mail nur solche Anhänge, steht sie mit „übersprungen“ unter Mails zum Prüfen und bleibt im Posteingang; **Erneut abrufen** geht auch hier. Der Absender allein zählt nicht: Eine Lieferantenrechnung, die du von deiner eigenen Adresse weiterleitest, wird erfasst. **Auftragsbestätigungen** von Lieferanten (Absender ist ein Lieferant oder die Mail antwortet auf eine eigene Bestellung, und sie sieht wie eine AB aus) werden kein Beleg und nicht verschoben; derselbe Lauf holt sie als Auftragsbestätigung ab (siehe [Auftragsbestätigungen abholen]({{< relref "lager.md#auftragsbestätigungen-abholen" >}})).

### Wareneingang ohne Rechnung (WE/RE-Verrechnung)

Kommt die Ware vor der Rechnung, bucht ElageR den Wareneingang schon beim **Einlagern** – mit oder ohne Bestellschein. Das gilt für Bestellungen, Wareneingangs-Assistent, Kanban-Scan und MCP `receive_order`. Voraussetzungen: Firmendaten sind angelegt, die Bestellposition hat einen Lieferanten und einen Preis. Dann bucht ElageR je Lagerbewegung genau einmal **Wareneingang an WE/RE-Verrechnung** (SKR03 3200 an 1792, SKR04 5200 an 3630).

- **Lieferant und Preis:** vom versendeten Bestellschein (`BE…`), sonst vom aktiven Lieferanten der Position. Betrag = Stück × Stückpreis (Einzelpreis je VPE abzüglich Rabatt ÷ VPE). Als Kleinunternehmer brutto mit dem Regelsteuersatz des Tages, bei Regelbesteuerung netto.
- **Datum:** der Tag des Einlagerns. In einem festgeschriebenen Monat bucht ElageR zum 1. des ersten offenen Monats; das Belegdatum steht dann im Text.
- **Ohne Buchung:** Fehlt der Preis oder ist die Kontenzuordnung unvollständig, wird nur eingelagert – das Einlagern scheitert nie an der Buchhaltung. Die Meldung sagt, warum keine WE/RE-Buchung entstand; „ohne Preis“ zeigt ElageR einmal je Sitzung.
- Die Buchungen beim Einlagern laufen unter dem Recht **Bestand**; sie folgen aus dem Einlagern.

**Rechnung freigeben:** Die Freigabe verrechnet offene Wareneingänge **desselben Lieferanten**, älteste zuerst, höchstens bis zum Rechnungsbetrag, nie mehr als offen. Welche, entscheidet in dieser Reihenfolge:

1. die im Freigabedialog **ausgewählten** Wareneingänge,
2. der **Bestellschein** des Belegs (`BE…`),
3. die **Auftragsnr. des Lieferanten** im Beleg (z. B. Reichelt I-189846; bei E-Rechnungen aus der Bestellreferenz vorbelegt). Sie muss zur Bestellnr. der Position passen; Leerzeichen, Bindestriche und Groß-/Kleinschreibung zählen nicht.
4. Passt nichts, hat der Lieferant aber offene Wareneingänge, zeigt die Freigabe sie zur **Auswahl**. „Ohne Zuordnung“ bucht den ganzen Betrag wie bisher als Aufwand.

Gebucht wird **WE/RE-Verrechnung an Verbindlichkeiten** (bzw. an Bank, Kasse, PayPal oder Privateinlage, wenn schon bezahlt). Nur der Rest der Rechnung geht wie bisher auf den Aufwand des Belegs, also Versand, Mehrpreis oder noch nicht gelieferte Ware. Die Verbindlichkeit ist immer der ganze Rechnungsbetrag; der Bestätigungstext zeigt die Aufteilung.

- **Teilrechnung:** Bleibt nach der Freigabe etwas offen, fragt ElageR, ob es die **Schlussrechnung** ist.
  - **Nein:** Der Rest bleibt offen und wartet auf die nächste Rechnung.
  - **Ja:** Der Rest wird gegen den Aufwand ausgeglichen (**WE/RE-Verrechnung an Aufwand**). Die Ware war dann beim Einlagern zu hoch bewertet, etwa wegen eines Rabatts. Auch Ware, die danach noch kommt, wird ganz ausgeglichen.
- **Rechnung vor der Ware:** Wird nach der Freigabe noch Ware eingelagert (gleicher Bestellschein oder gleicher Lieferant mit gleicher Auftragsnr.), bucht ElageR den Wareneingang und gleicht ihn sofort gegen den schon gebuchten Aufwand der Rechnung aus. Die Meldung beim Einlagern nennt Beleg und Betrag. Der Aufwand zählt also nur einmal.
- **Gutschrift des Lieferanten** (Belegtyp 381): gleicht Ware aus, die nach der Rechnung zurückgenommen wurde (siehe Lager, „Wareneingang zurücknehmen“).
- **Beleg stornieren** bucht auch die Verrechnung zurück: Die Wareneingänge sind wieder offen.

**Liste:** Der Reiter **WE ohne Rechnung** (Verkauf → Buchhaltung) zeigt die offenen Wareneingänge je Position, je Bestellung und je Lieferant. Dazu kommen Wert, Datum des Eingangs und Alter in Tagen; Einträge älter als 30 Tage sind hervorgehoben. Die Summe steht auch in der Summen- und Saldenliste auf dem Verrechnungskonto. Ein negativer Betrag ist Ware, die nach der Rechnung zurückging: Der Lieferant schuldet eine Gutschrift.

**Ausgleichen:** Kommt zu einem Eingang keine Rechnung mehr (oder keine Gutschrift), gleicht **Ausgleichen** in der Liste den offenen Betrag gegen den Wareneingang aus. ElageR fragt nach dem Grund und bucht dann endgültig.

**Nachbuchen:** Ältere Eingänge haben noch keine WE/RE-Buchung. Dafür ein Datum wählen und **Prüfen**: Die Vorschau listet die Eingänge seit diesem Tag ohne WE/RE-Buchung, deren Bestellung noch keine freigegebene Rechnung hat, bewertet mit dem Preis der Bestellposition. Gebucht werden nur die **angehakten** Eingänge, nach Rückfrage.

> **Achtung – doppelter Aufwand:** War die Ware schon in einer freigegebenen Rechnung als Aufwand gebucht (etwa weil die Rechnung keine Bestellung nannte), verdoppelt das Nachbuchen den Aufwand. Die Vorschau markiert jeden Eingang mit **prüfen**, wenn der Lieferant ab dem Eingangstag freigegebene Belege hat, und hakt ihn nicht vor. Erst die genannten Belege ansehen; steckt die Ware dort schon drin, nicht nachbuchen.

**EÜR:** Das Einlagern, Zurücknehmen und Ausgleichen ist keine Ausgabe. Die Ware zählt als Ausgabe „Waren, Rohstoffe und Hilfsstoffe“ erst, wenn die Rechnung bezahlt wird (bzw. bei Freigabe, wenn sie schon bezahlt oder privat bezahlt war). Verrechnungskonto und EÜR-Behandlung: **vom Steuerberater prüfen lassen.**

## Zahlungserinnerung

**Zahlungserinnerung senden** gibt es für ausgestellte, unbezahlte Rechnungen, deren Fälligkeit verstrichen ist (nicht für Stornorechnungen). Es ist derselbe Dialog mit der Vorlage für Erinnerungen und dem Rechnungs-PDF als Anhang; die Empfänger kommen zuerst aus dem Zweck „Mahnungen“, dann „Rechnungen“, „Allgemein“ und der E-Mail der Adresse. Keine Gebühren, keine Mahnstufen.

## Stornieren

**Stornieren** öffnet dieselbe Sicherheitsabfrage („Rechnung stornieren?“, mit der Rechnungsnummer) und stellt dann eine **Stornorechnung** aus: eigene Nummer aus dem Nummernkreis der Gutschriften (`GS<Jahr>-<lfd. Nr.>`), alle Positionen des Originals mit negativer Menge, Verweis auf die Originalrechnung und ihr Datum, gleiche Steuerbehandlung; in der E-Rechnung Typ 381. Das Original wird „storniert“; beide Rechnungen verweisen aufeinander („Storniert durch“, „Storniert“).

Der Beleg heißt bewusst nicht „Gutschrift“: Das wäre nach § 14 Abs. 2 UStG eine Abrechnung durch den Leistungsempfänger. Eine Korrektur ist Storno plus neue Rechnung. Die Einleitung der Stornorechnung kommt aus „Einleitung bei Storno und Gutschrift“ der Betriebsdaten.

## Versandprotokoll

Jeder Versuch, eine Rechnung oder Erinnerung zu senden, steht im **Versandprotokoll** der Rechnung: Zeit, Art, An (und BCC), Benutzer, das sendende Mailkonto (ab Erweiterung v45), Status „versendet“ oder „fehlgeschlagen“ mit Meldung. Das Protokoll wird nur ergänzt, nie geändert. Die Liste zeigt bei versendeten Rechnungen „versendet …“ mit Datum.

Ging die Mail hinaus, ließ sich aber der Protokolleintrag nicht schreiben, meldet ElageR den Erfolg mit Warnung, schreibt den Versand ins Server-Log und behandelt die Rechnung bis zum Neustart als versendet – so wird sie nicht versehentlich doppelt verschickt.

## Server im offenen Netz

Auf einem Server im Netz ohne Token und ohne Benutzer (siehe [Überblick]({{< relref "ueberblick.md#offenes-netz-ohne-token" >}})) ist das Versenden von E-Mails gesperrt, über die Oberfläche wie über die KI: Sonst könnte jeder im Namen der Firma Mails verschicken. Die Meldung lautet „Im Netzwerk ohne --token gesperrt: E-Mails versenden nur lokal, mit Token oder angemeldet“.

## Eigene Vorlage

Das Layout (DIN 5008 Form B) steht in `assets/invoice/rechnung.typ` (Typst). Eine Kopie unter `<Rechnungsordner>/vorlage/rechnung.typ` ersetzt es, ohne ElageR neu zu bauen. Die Vorlage bekommt alle Angaben als `data` (Beträge schon deutsch formatiert; der Sachbearbeiter als `data.ansprechpartner`, fehlt er, ist der Schlüssel `none`); die E-Rechnung hängt ElageR selbst an. Die Pflichtangaben nach § 14 Abs. 4 UStG müssen auf der Rechnung bleiben. Für Bestellungen gilt dasselbe mit `bestellung.typ`.

## Ergebnis je Projekt

Was ein Kundenprojekt eingebracht hat, zeigt der Reiter **Ergebnis** im Projekt (nur mit dem Recht `einstellungen`, wie die Buchhaltung) und – für alle Projekte – **Ergebnis je Projekt** im Bereich Buchhaltung. Das ist eine **interne Auswertung aus dem Journal, keine Steuerberechnung**; die Gewinnermittlung zeigt der Reiter EÜR. Manuelle Buchungen mit Projekt zählen mit (siehe unten).

- **Erlöse:** die Erlösbuchungen der ausgestellten Rechnungen des Projekts (Feld Projekt der Rechnung). Eine stornierte Rechnung gleicht sich mit ihrem Storno aus, gewährtes Skonto mindert. Entwürfe zählen nie.
- **Aufwand:** die Buchungen der freigegebenen Eingangsbelege des Projekts, gegliedert nach **Material/Wareneingang**, **Fremdleistung**, **Werkzeug/GWG** und **Sonstiges**. Ein Beleg ohne Projekt zählt, wenn seine Bestellung `BE…` nur Positionen eines Projekts hat („über Bestellung“); nennt die Bestellung mehrere Projekte, zählt er nicht und erscheint unter **Nicht eindeutig zugeordnet** – dann das Projekt am Beleg eintragen. Neue (nicht freigegebene) und verworfene Belege zählen nicht, ein stornierter Beleg ergibt 0. Eine Gutschrift des Lieferanten mindert den Aufwand des Projekts.
- **Manuelle Buchungen mit Projekt:** ein Erlöskonto (Typ Ertrag) zählt als Erlös, ein Aufwandskonto als Aufwand (gegliedert nach dem Buchungsfall des Kontos, sonst Sonstiges); Bank, Kasse, PayPal, Privat- und andere Bestandskonten zählen nicht. Ein Storno hebt die Buchung auf. In der Belegliste stehen sie als „Buchung“.
- **Ergebnis** = Erlöse − Aufwand, dazu die **Marge** in Prozent der Erlöse und je Seite **davon bezahlt** und **offen** (Forderungen bzw. Verbindlichkeiten laut Journal), damit klar ist, was schon geflossen ist.
- Als Kleinunternehmer sind alle Beträge brutto; bei Regelbesteuerung zählen Erlöse und Aufwand netto (bezahlt/offen bleiben brutto).
- **Zeitraum** von/bis wählt die Buchungen nach ihrem Datum; ohne Angabe zählt alles. Offen ist dann der Stand am Ende des Zeitraums.

Darunter stehen die Belege mit Link (Rechnung bzw. Eingangsbeleg). Beispiel: Rechnung über 1.079,54 € (Material zum Einkaufspreis plus 10 % und 175,00 € Dienstleistung), Materialeinkauf 822,31 € → Ergebnis 257,23 €. Die Übersicht ist nach Ergebnis sortiert, ein Klick auf die Spaltenköpfe sortiert um, ein Klick auf ein Projekt öffnet dessen Reiter Ergebnis.

## KI und API

Die KI hat die Werkzeuge `list_invoices`, `get_invoice`, `create_invoice`, `update_invoice_draft`, `delete_invoice_draft`, `issue_invoice`, `mark_invoice_paid` (volle Zahlung), `book_payment` (Zahlung mit Konto, Skonto, Gebühr), `refund_credit` (Guthaben erstatten), `cancel_payment` (Zahlung oder Erstattung stornieren), `cancel_invoice`, `list_bookings`, `open_items`, `account_balance`, `project_result` (Ergebnis je Projekt, lesend), `backfill_bookings`, `invoice_pdf`, `invoice_send_log` (Versandprotokoll und vorbereitete Mail) und `send_invoice_email`. Für Eingangsbelege: `list_incoming_documents`, `get_incoming_document`, `open_payables`, `prefill_incoming_document` (lesend) sowie `create_incoming_document`, `update_incoming_document` (nur neue Belege), `discard_incoming_document`, `release_incoming_document`, `book_incoming_payment` (Überzahlung nur mit `ueberzahlung: true`), `book_incoming_refund` (Erstattung erhalten), `cancel_incoming_payment`, `cancel_incoming_document`, `fetch_incoming_mail`, `read_incoming_document_ai` (Scan per KI lesen), `create_own_receipt` (Eigenbeleg), `create_deposit_receipt` (Einlagebeleg), `add_incoming_attachments` (Anhänge nachreichen) und lesend `deposit_suggestions` – alle ändernden nur mit `confirm: true`. Buchhaltung (J3): `account_sheet`, `trial_balance`, `euer_report`, `list_accounts`, `period_status`, `datev_export_summary` (nur Kennzahlen des DATEV-Exports, keine Dateien) lesend, `post_manual_booking` und `cancel_manual_booking` nur mit `confirm: true`; festschreiben kann die KI nicht. Bankabgleich (J4): `bank_statements` und `bank_open_lines` (mit Vorschlägen) lesend, `bank_confirm_line` bucht nur mit `confirm: true` (auch eine Sammelzahlung mit `teile`) – ohne zeigt es den Probelauf; einlesen, mit Vorlage buchen, Geldtransit verknüpfen, ignorieren, lösen, Sachkonten und Eröffnungsbuchung nur in der Oberfläche. Ausstellen, Stornieren, Senden, `mark_invoice_paid`, `book_payment`, `refund_credit`, `cancel_payment` und `backfill_bookings` verlangen `confirm: true` und sollen nur nach ausdrücklicher Zustimmung aufgerufen werden. REST: `/api/sales/invoices…`, `/api/sales/invoices/{id}/paid` und `…/payment` (beide mit `confirm: true`), `/api/sales/invoices/{id}/refund` (Guthaben erstatten, `confirm: true`), `/api/sales/payments/{buchung_id}/cancel` (`confirm: true`), `/api/sales/journal…`, `/api/sales/incoming…` (Eingangsbelege, Buchungen mit `confirm: true`; `POST /api/sales/incoming/{id}/refund` bucht eine Erstattung des Lieferanten; `POST /api/sales/incoming/own` erstellt Eigen- und Einlagebelege), `/api/sales/projects/{id}/result` und `/api/sales/project-results` (Ergebnis je Projekt), `/api/sales/journal/manual`, `/api/sales/journal/sheet`, `/api/sales/journal/trial-balance`, `/api/sales/euer` (und `.csv`), `/api/sales/datev/settings`, `/api/sales/datev/preview`, `/api/sales/datev/buchungsstapel.csv`, `/api/sales/datev/stammdaten.csv`, `/api/sales/bank…` (Bankabgleich: Vorschau und Import als Multipart, Umsätze, Vorschläge, Bestätigen, Vorlage, Lösen und Eröffnungsbuchung mit `confirm: true`, Sachkonten je Bankkonto), `/api/sales/accounts`, `/api/sales/periods…`. Lesen und Schreiben brauchen das Recht `einstellungen`.
