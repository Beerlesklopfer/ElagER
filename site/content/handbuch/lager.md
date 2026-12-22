---
title: "Lager im Alltag"
linkTitle: "Lager im Alltag"
weight: 30
kurz: "Bauteile und Varianten, Kisten und Fächer, buchen und zählen, bestellen, Datenblätter, Bilder, Etiketten mit Codes, Kamera und KI-Chat."
description: "Mit ElagER das Lager führen: Bauteile, Varianten, Kisten, Fächer, Buchungen, Inventur, Bestellungen, Datenblätter, Etiketten, Kanban-Karten, Kamera."
---

Die Oberfläche hat diese Seiten: **Übersicht, Bauteile, Lager, Bestellungen, Projekte, Verkauf, Adressen, Kategorien, Gehäuse, Wissen** und rechts **Einstellungen**. „Verkauf“ erscheint nur mit dem Recht `einstellungen` (siehe [Verkauf: Rechnungen]({{< relref "rechnungen.md" >}})). Oben steht die globale Suche (Taste `/`), daneben der Kamera-Knopf.

{{< bild src="img/screens/uebersicht.png" alt="Übersicht von ElagER mit Lagerwert, Bauteilen unter Mindestmenge und den letzten Buchungen" text="Die Übersicht: Lagerwert, Bauteile unter Mindestmenge, offene Bestellungen, letzte Buchungen (Demo-Datenbank)." >}}

## Bauteil, Variante, Gehäuse

ElagER übernimmt das Modell von EleLa:

- Ein **Bauteil** ist der Oberbegriff, etwa „R 10 kΩ“ oder „NE555“. Jedes Bauteil hängt an einer **Kategorie** (Typ-Baum, z. B. Transistor › N-MOSFET).
- Eine **Variante** ist das konkrete Teil: Gehäuse, Hersteller, Artikelnummer, EAN, SMD-Aufdruck, Einkaufspreis, Status. Bestand, Lieferanten und Bestellungen hängen immer an der Variante.
- Ein **Gehäuse** (Footprint) beschreibt Bauform, Pins, Raster und die KiCad-Footprints. Gehäuse lassen sich in Familien ordnen; die Familie ist wie in EleLa ein Pfad im Typ, etwa `IC/DIP`.

Dasselbe Bauteil in bedrahteter und SMD-Ausführung ist **ein** Bauteil mit zwei Varianten. Das Bauteilfenster zeigt die Reiter Varianten, Lager, Lieferanten, Lagerbewegungen, Verwendet in, Änderungsprotokoll, Bilder und Datenblätter.

{{< bild src="img/screens/bauteil-detail.png" alt="Bauteilfenster mit Varianten, Lagerplätzen und dem Knopf für die Kanban-Karte" text="Ein Bauteil mit seinen Varianten und Lagerplätzen." >}}

Status einer Variante (wie in EleLa): Lager, Freigabe, Leerlauf, Ende, teuer, Wunsch, verschrottet, gesperrt. Gesperrte Varianten erscheinen nicht in der Bauteilauswahl und werden nicht bestellt.

## Kisten, Fächer und Lagerplätze

Eine **Kiste** ist jeder Lagerort: Sortimentskasten, Schubladenmagazin, Schrank, Projektkiste. Ihre Größe (`8x6` …) gibt das Fächer-Raster vor. Ein **Lagerplatz** ist der Bestand einer Variante in einer Kiste, mit Fachnummer, Menge, Mindestmenge und reservierter Menge. Welche Projekte eine Kiste als Lagerort oder Bestückerkiste nutzen, steht im Kopf der Kiste (siehe [KiCad: Lagerort und Bestückerkiste]({{< relref "kicad.md#lagerort-und-bestückerkiste" >}})).

{{< bild src="img/screens/kiste-detail.png" alt="Lageransicht einer Kiste mit Fächer-Raster, Inhalt je Fach und Wert der Kiste" text="Eine Kiste mit Fächer-Raster. Ein Klick auf eine Fachnummer öffnet das Fach." >}}

Das Raster bearbeitet man in der Lageransicht mit der Maus:

- **Verbinden:** über mehrere Fächer ziehen – etwa bei verschiebbaren Trennwänden. Das verbundene Fach trägt die Nummer des Fachs links oben.
- **Sperren** (Rechtsklick): ein Fach, das es nicht gibt, etwa unter dem Griff. Es behält seine Nummer, nimmt aber nichts auf.
- **Vorne/hinten teilen** (Rechtsklick): Schubladen mit Trenneinsatz. Die Lagerplätze heißen dann `15v` und `15h`.
- **Bezeichnung:** Jedes Fach kann einen eigenen Namen tragen, unabhängig vom Inhalt (z. B. „ESP32“); er steht auf dem Fachetikett.

ElagER lehnt Lagerplätze in gesperrten oder überdeckten Fächern ab, ebenso in geteilten Fächern ohne `v`/`h`, und ein Raster, das ein belegtes Fach sperren würde. **Kistenvorlagen** (Einstellungen → Kistenvorlagen) halten Raster, Deckelmaß, Hersteller, Lieferanten und Bild eines Kistentyps; eine Kiste übernimmt das Raster ihrer Vorlage.

{{< bild src="img/screens/lager.png" alt="Seite Lager mit den Kisten nach Ort" text="Die Seite „Lager“: Kisten nach Ort." >}}

## Buchen, umlagern, zählen

Jede Mengenänderung ist eine **Buchung** im Journal (EleLa-Tabelle `bauteilbewegung`) mit Benutzer, Rechner, Grund, Menge und Preis. Das Journal steht im Bauteil (Reiter „Lagerbewegungen“) und auf der Übersicht.

- **Einlagern im Fach:** Im Fenster eines Fachs „Einlagern“ wählen, Bauteil suchen, Variante wählen, Menge eingeben. Hat die Variante dort schon einen Platz, kommt die Menge dazu; sonst entsteht ein neuer Platz. Der Dialog sagt vorher, welcher Fall eintritt.
- **Einbuchen und Ausbuchen** an einem Lagerplatz (im Fach-Fenster oder im Reiter „Lager“ des Bauteils). Jede Buchung steht mit Benutzer im Journal.
- **Umlagern:** Der Dialog schlägt die ganze Menge vor. Wandert alles an einen neuen Ort, zieht der Lagerplatz selbst um (ohne Buchung). Sonst wird umgebucht.
- **Inventur:** zählt einen Platz. Auch eine Zählung ohne Änderung erscheint im Journal (mit Menge 0), damit der Platz als gezählt gilt.

**Reserviert und frei:** Bestätigte [Auftragsbestätigungen]({{< relref "auftragsbestaetigungen.md" >}}) reservieren ihr Material, ohne zu buchen – der Bestand bleibt, EleLas `MengeRes` bleibt unberührt. Die Varianten im Bauteil zeigen unter „Verfügbar“ **reserviert** und **frei** (verfügbarer Bestand minus offene Reservierungen) mit den ABs, die Bauteilliste „reserviert …“ unter dem Bestand, das Lager „reserviert … · frei …“ unter der Menge eines Platzes (für die ganze Variante). Wer mehr ausbucht (Dialog Ausbuchen, MCP `book_stock`), als frei ist, bucht trotzdem – ElagER warnt vorher im Dialog und nennt danach die betroffenen ABs. Entnahmen für das Projekt einer AB verbrauchen ihre Reservierung und werden nicht gewarnt.

Die **Inventurliste** (aus der Übersicht über den Lagerwert oder aus dem Kopf einer Kiste) zeigt je Lagerplatz Menge, Stückpreis, Wert und die letzte Zählung. Filter „Ohne Preis“ und „Noch nicht gezählt“ (seit einem Stichtag) helfen bei der Jahresinventur; die Knöpfe **CSV**, **XLSX**, **JSON** und **PDF** laden die angezeigte Auswahl mit Summen herunter.

### Nachweis für Versicherung und Steuer

Für die Versicherung (Wiederbeschaffungswert) und die Bestandsbewertung zum Jahresende ist die heruntergeladene Inventurliste ein Nachweis:

- **Kopf:** Stichtag (Zeitpunkt der Erstellung), Firma aus Einstellungen → Betrieb, wer die Liste erstellt hat, Umfang (Kisten und Filter), Abdeckung (Anteil der Stück mit Preis) und die Bewertungsregel im Wortlaut. In der CSV steht der Kopf nach der Tabelle, in der XLSX auf dem Blatt „Übersicht“.
- **Je Lagerplatz** zusätzlich die Bestellnummer des verwendeten Angebots, der Preisstand (Änderungsdatum des Angebots bzw. der Variante), die Bemerkung des Angebots und die Spalte **Vergleichstyp**: Steht in der Bemerkung eines Angebots „Vergleichstyp für Bewertung“, gilt der Preis für einen vergleichbaren Typ, nicht für das Bauteil selbst. In der Liste ist er mit „VT“ markiert – auch wenn der Platz mit dem eigenen Einkaufspreis bewertet ist und nur der Wiederbeschaffungswert aus dem Vergleichstyp stammt; die Legende steht unter der Tabelle. Bestellnummer und Preisstand gehören zum Preis der Spalte „Wert“; kommt dieser aus der Variante, nennt die Spalte „Angebot Wiederbeschaffung“ (im PDF „WB:“) Lieferant und Bestellnummer des Angebots hinter dem Wiederbeschaffungswert. Der Preisstand ist das Änderungsdatum des Datensatzes, nicht unbedingt der letzten Preisänderung.
- **Drei Werte:** „Wert“ nach der Regel oben (dieser Wert ergibt den Lagerwert), „Wert Wiederbeschaffung“ = Menge × günstigstes aktuelles Lieferantenangebot je Stück, „Wert Einkauf“ = Menge × eigener gewichteter Einkaufspreis der Variante aus den Wareneingängen. Fehlt ein Preis, bleibt die Zelle leer; die Summen zählen nur, was einen Preis hat.
- **XLSX:** Blatt „Lagerplätze“ mit einer Zeile je Platz, Zwischensumme je Kiste und Gesamtsumme; Zahlen sind Zahlen, Beträge im €-Format. **PDF:** A4 quer zum Abheften, nach Kisten gruppiert mit Zwischensummen, am Ende Ort, Datum und Unterschrift.
- **Protokoll:** Jeder Download (CSV, XLSX, PDF, JSON) wird mit Zeit, Benutzer, Umfang, Dateigröße und SHA-256 der Datei protokolliert (`GET /api/stock/value/exports`, der Hash steht auch im Antwortkopf `X-ElageR-Sha256`). So lässt sich später zeigen, dass eine abgeheftete Datei unverändert die von ElagER erzeugte ist (`sha256sum inventur-….pdf`). Das Protokoll wird nie geändert oder gelöscht; lesen darf es, wer das Recht „Einstellungen“ hat.

Der **Lagerwert** rechnet mit dem Preis der Variante, sonst mit dem günstigsten Lieferantenangebot je Stück (Preis je Verpackungseinheit ÷ VPE, abzüglich Rabatt). Die Übersicht sagt dazu, welcher Anteil der Stücke einen Preis hat.

## Reservelager (Massenlager)

Passt nicht alles in ein Fach, kommt der Rest in ein **Reservelager**. Jede Kiste kann dazu im Bearbeiten-Dialog als „Reservelager“ markiert werden; es darf mehrere geben.

- **Höchstmenge:** Jeder Lagerplatz kann eine Höchstmenge tragen (Reiter „Lager“ des Bauteils). Beim Einbuchen schlägt der Dialog dann vor, den Platz bis zur Höchstmenge zu füllen und den Rest ins Reservelager zu buchen; beide Mengen lassen sich vor dem Buchen ändern.
- **Reserveplatz:** Ein Reserveplatz ist ein normaler Lagerplatz, der sich seinen **Stammplatz** merkt; er sollte in einer Reservelager-Kiste liegen (ElagER erzwingt das nicht, ein vorhandener Lagerplatz derselben Variante kann ebenfalls Reserveplatz werden). Hat die Variante noch keinen, legt ElagER ihn in der gewählten Reservelager-Kiste (und im gewählten Fach) an. Ein Reserveplatz gehört zu genau einem Stammplatz und hat selbst keine Reserve. Beide Buchungen stehen im Journal; danach hat die Variante zwei Lagerplätze.
- **Beutel-Etikett:** Nach dem Aufteilen bietet ElagER das Etikett für den Beutel an: Bauteil, Variante, Menge, Datum, Stammplatz (z. B. „Sorter 5 · Fach 27h“), der Hinweis „Reserve – Entnahme nur per Umbuchung auf den Stammplatz, nicht als Verbrauch buchen“ und ein QR-Code `EL-R<ID>`. Auf schmalem PT-Band wird das Etikett bis 80 mm lang, der Hinweis lautet kurz „Reserve – nur umbuchen“, und weniger wichtige Zeilen (Variante, Datum, Reserveplatz) fallen zuerst weg; die Vorschau warnt dann.
- **Nachfüllen:** Der Scan von `EL-R…` öffnet das Umbuchen vom Reserveplatz auf den Stammplatz, mit der Menge, die bis zur Höchstmenge fehlt. Das ist eine normale Umbuchung im Journal, kein Verbrauch. Bauteil- und Lageransicht zeigen bei einem Platz, wo seine Reserve liegt.

Höchstmenge, Stammplatz und die Markierung der Kisten liegen in eigenen ElagER-Tabellen (`elager_lagerplatz`, `elager_reservekiste`, Erweiterung ab Version 22); EleLa sieht den Reserveplatz als gewöhnlichen Lagerplatz.

## Bestellen und Wareneingang

Lieferanten, Hersteller und Kunden sind **Adressen**. Ein **Lieferantenangebot** verbindet eine Variante mit einem Lieferanten: Bestellnummer, Preis je VPE, VPE, Preisstaffel „Ab Menge“, Rabatt. Mengen in Bestellungen zählen in Verpackungseinheiten, nicht in Stück.

Die Seite **Bestellungen** zeigt eine Zeile je Bestellung (Lieferant und Bestellnummer) mit Datum, Positionen, Status und Summe; ein Klick klappt die Positionen auf. Status einer Position wie in EleLa: offen, bestellt, geliefert, eingelagert, später, Teillieferung, storniert. Dazu zeigt ElagER zwei **abgeleitete** Status, die nur angezeigt und nie gespeichert werden (EleLa sieht weiter „bestellt“ bzw. „eingelagert“): **AB erhalten** – bestellt, und eine Auftragsbestätigung des Lieferanten liegt vor (neu oder übernommen; abgelehnte und ignorierte zählen nicht) – und **Abgeschlossen** – eingelagert, die Rechnungen des Lieferanten (über die WE/RE-Verrechnung, den Bestellschein oder die Auftragsnummer zugeordnet) sind freigegeben und vollständig bezahlt, und die Position selbst ist abgerechnet: ihre Wareneingänge sind auf WE/RE ausgeglichen oder eine Schlussrechnung ist freigegeben (eine bezahlte Teilrechnung für eine andere Position des Bestellscheins reicht nicht); nach einem Zahlungsstorno ist die Position wieder „eingelagert“. Reihenfolge in Liste und Statusfilter: offen → bestellt → AB erhalten → geliefert / Teillieferung → eingelagert → abgeschlossen, dann später und storniert. Ist eine **Vorkasse** zur Bestellung gebucht (Vorkasse an der Position, ihrem Bestellschein oder mit Lieferant und Auftragsnummer), steht „Vorkasse …“ neben dem Status – je Vorkasse nur an einer Position (an ihrer eigenen, sonst an der ersten Position des Bestellscheins bzw. der Auftragsnummer), nicht an jeder; **Vorkasse erfassen** an der Bestellung bucht eine Zahlung vor der Rechnung (Erklärung unter „Rechnungen und Buchhaltung“, Eingangsbelege). Eine durch Vorkasse ausgeglichene Rechnung gilt als bezahlt.

- **Bestellposition anlegen:** im Bauteil, über „Nachbestellen“ auf der Kanban-Karte oder aus einem Projekt („Fehlteile bestellen“).
- **Wareneingang:** „Einlagern“ an der Position bucht die gelieferte Menge in den Lagerplatz. Dabei rechnet ElagER die VPE in Stück um und pflegt den Einkaufspreis der Variante als gewichteten Mittelwert.

### Wareneingang zurücknehmen

Falsch gezählt oder Ware zurückgeschickt: In **Bestellungen** zeigt **Eingänge** an einer gelieferten Position jede Einlagerung mit Datum, Lagerplatz, Stück, schon zurückgenommenen Stück und WE/RE-Wert. **Zurücknehmen** fragt nach Stückzahl und Grund und bucht dann in einem Schritt:

- die Stück **vom selben Lagerplatz** aus – liegt dort weniger, lehnt ElagER ab („Nicht genug Bestand“);
- die Liefermenge der Position sinkt, ihr Status geht zurück auf **bestellt** bzw. **Teillieferung**;
- den Anteil der WE/RE-Buchung zurück (**WE/RE-Verrechnung an Wareneingang**).

Hat eine Rechnung den Eingang schon verrechnet, steht danach der Betrag als **negativer** offener Wareneingang in „WE ohne Rechnung“: Der Lieferant schuldet eine Gutschrift. Die Gutschrift (Eingangsbeleg, Belegtyp 381, mit Auftragsnr. oder ausgewähltem Eingang) gleicht ihn aus; kommt keine, **Ausgleichen** in der Liste. Ohne Buchhaltung wird nur der Bestand zurückgebucht. MCP: `reverse_goods_receipt` (mit `confirm: true`).

### Wareneingangs-Assistent: eine Lieferung einlagern

Für eine ganze Lieferung gibt es auf der Seite **Bestellungen** die Schaltfläche **„Lieferung einlagern“** (oder „Einlagern“ in der Zeile einer Bestellung). Der Assistent führt Position für Position durch das Einlagern:

1. **Lieferung öffnen:** Auftragsnummer des Lieferanten eingeben (z. B. `I-189846`, Groß-/Kleinschreibung egal), den Lieferschein bzw. ein Beutel-Etikett scannen oder eine der offenen Lieferungen anklicken. Gezeigt werden alle offenen Positionen der Lieferung (Status offen, bestellt, geliefert, später, Teillieferung; nicht archiviert). Positionen ohne Auftragsnummer bilden je Lieferant eine eigene Lieferung. Ein Beutel-Etikett öffnet die Lieferung, in der das Bauteil offen ist; ist es in mehreren offen, nennt ElagER sie zur Auswahl.
2. **Position erkennen:** Beutel scannen – mit dem Handscanner in das Scanfeld oder mit „Code lesen“ im Kamerafenster. ElagER vergleicht die Bestellnummer des Lieferanten (bei Reichelt die Artikelnummer, Leerzeichen und Bindestriche egal) und die Herstellernummer, versteht Kanban-Karten (`EL-V…`) sowie die Etiketten von DigiKey, Mouser, LCSC und TME (ISO 15434) und sucht zuletzt wie die Kamera im Bestand (EAN, hinterlegte Bestellnummern, Namen). Reichelt-Etiketten haben kein eigenes Format in ElagER: ihr Barcode (EAN) oder die Artikelnummer zählt als Text und wird so verglichen. Ohne Scanner einfach die Position links anklicken. Das Erkennen per KI bleibt im KI-Chat des Kamerafensters.
3. **Menge prüfen:** Vorgeschlagen sind die offenen Packungen (Anzahl × VPE = Stück; trägt das Etikett eine Stückzahl, die genau Packungen ergibt, diese). **Weniger** bucht eine Teillieferung, der Rest bleibt offen. **Mehr** als bestellt geht nur nach dem Häkchen „Mehrlieferung trotzdem einbuchen“.
4. **Platz bestätigen:** Der Vorschlag kommt in dieser Reihenfolge: der Lagerplatz der Bestellposition, ein anderer Lagerplatz derselben Variante, der Platz einer anderen Variante desselben Bauteils (dort entsteht ein neuer Lagerplatz), sonst ein **freies Fach** in einer Kiste, in der schon Bauteile derselben Kategorie (dann derselben übergeordneten Kategorie) oder mit demselben Gehäuse liegen – möglichst nah an ihnen. Reservelager-Kisten und Reserveplätze werden nie vorgeschlagen; zwei Positionen einer Lieferung bekommen nicht dasselbe freie Fach. Unter **„Anderer Platz“** lassen sich Kiste und Fach frei wählen; hat die Kiste ein Fachraster, zeigt der Assistent es, markiert den gewählten Platz und übernimmt ein angeklicktes Fach. Ein neues Fach wird beim Buchen angelegt (gesperrte oder verbundene Fächer werden abgelehnt).
5. **Einlagern:** Ein Klick bucht über denselben Weg wie „Einlagern“ an der Position: Stück = Packungen × VPE, Einkaufspreis als gewichteter Mittelwert, Status eingelagert bzw. Teillieferung, Journal mit Bestellbezug. Übersteigt die Menge die Höchstmenge des Platzes, geht der Rest auf Wunsch ins **Reservelager**. Danach lassen sich das **Fachetikett** und das **Reserve-Etikett** drucken; der Assistent springt zur nächsten offenen Position.
6. **Abschließen:** Die Zusammenfassung zeigt, was wohin gebucht wurde und welche Positionen noch offen sind. Nicht gelieferte Positionen bleiben unverändert offen.

Für die KI gibt es dazu das lesende Werkzeug `delivery_lines` (offene Lieferungen, Positionen mit Platzvorschlägen); gebucht wird mit `receive_order` (`bauteilkiste_id` oder `box_id` + `compartment`) – nur mit `confirm: true`, ohne liefert es eine Vorschau.

### Bestellung per E-Mail an den Lieferanten

Seit Version 0.5 schickt ElagER offene Bestellpositionen als **Bestellung** mit PDF direkt an den Lieferanten. Vorher einrichten:

- Betriebsdaten und E-Mail-Versand unter Einstellungen → Betrieb (siehe [Betrieb und Adressen]({{< relref "firmendaten.md" >}})); die eigene Anschrift ist die Lieferanschrift der Bestellung.
- Beim Lieferanten die E-Mail-Adressen mit Zweck „Bestellungen“ und, falls vorhanden, im Feld **Kundennr.** unsere Kundennummer bei ihm (gilt nur, wenn die Adresse nicht selbst als Kunde markiert ist).
- ElagER-Erweiterung v27, Rechnungsordner und Schrift wie bei den Rechnungen: Das PDF entsteht mit derselben Vorlagentechnik und liegt nach dem Versand unter `<Rechnungsordner>/bestellungen/<Jahr>/<Nummer>.pdf`.
- Recht `bestellungen`.

Oben auf der Seite **Bestellungen** (Reiter „Aktuell“) steht der Abschnitt **Bestellung an Lieferanten**:

1. **Lieferant wählen:** Die Liste zeigt nur Lieferanten mit offenen Positionen (Status „offen“, nicht archiviert), mit ihrer Anzahl. Maßgeblich ist der Lieferant, bei dem die Position bestellt wird (Lieferant 1 oder 2 der Position).
2. **Positionen ankreuzen:** Alle offenen Positionen sind vorausgewählt. Eine Position, die schon in einem anderen Entwurf steht, ist ausgegraut („steht schon in Bestellung …“). Hat eine Position schon eine Bestellnr. (etwa die Auftragsnummer des Lieferanten), steht dort: „hat schon die Bestellnr. …: sie bleibt beim Versand stehen“. Darunter optional eine **Bemerkung**, die auf die Bestellung gedruckt wird.
3. **Bestellung erstellen:** ElagER vergibt sofort die Nummer `BE<Jahr>-<NNNN>` (lückenlos je Jahr) und öffnet die **PDF-Vorschau** mit dem Wasserzeichen ENTWURF. Gesendet wird erst im nächsten Schritt.
4. **Entwurf prüfen:** Die Bestellung steht in der Liste **Bestellbelege** und zeigt Briefkopf, Lieferantenanschrift, „Unsere Kundennr.“, die eigene Anschrift als Lieferanschrift und die Positionen mit Art.-Nr. des Lieferanten (Bestellnummer der Position, sonst des Angebots, sonst Artikelnummer der Variante), Bezeichnung, Menge in VPE mit Stück je VPE, **Preis laut Angebot** mit Rabatt und Summe. Preise stehen mit bis zu vier Nachkommastellen (z. B. 0,0123 €), Summen mit zwei; Steuerangaben stehen nicht darauf. Im Entwurf lässt sich eine Position herausnehmen („Position aus dem Entwurf nehmen“); ist es die letzte, wird die Bestellung damit storniert.
5. **Per E-Mail senden:** Der Dialog schlägt **An** (E-Mail-Adressen des Lieferanten mit Zweck „Bestellungen“, sonst „Allgemein“, sonst die E-Mail der Adresse), **BCC an mich**, **Betreff** und **Text** vor; der Text beginnt mit der Anrede und enthält die Positionen als Liste. Das PDF hängt an. Alles ist änderbar; gesendet wird erst mit dem Haken **Empfänger und Text geprüft**.

**Nach dem ersten Versand** ist die Bestellung gesperrt (auch per SQL). In einem Schritt setzt ElagER ihre Positionen auf **bestellt**, mit dem Versanddatum und der Nummer `BE…` als **Bestellnr.**; in der Liste der Bestellungen erscheinen sie unter dieser Nummer. Eine schon eingetragene Bestellnr. bleibt stehen, denn der Wareneingang nutzt sie. Positionen, die inzwischen geliefert, eingelagert, storniert, archiviert, gelöscht oder einem anderen Lieferanten zugeordnet wurden, lässt ElagER aus und nennt sie in der Meldung; zurück auf „bestellt“ setzt es nie. Gesperrte Lieferanten weist es ab.

Weitere Fälle:

- **Erneut senden** geht mit dem gespeicherten PDF (Prüfsumme wird geprüft) und dem zweiten Haken **Ja, erneut senden**.
- **Versand abschließen:** Ging die E-Mail hinaus, ließ sich die Bestellung aber nicht als versendet speichern (z. B. Datenbankfehler), zeigt sie einen Hinweis und diesen Knopf. Er setzt die Bestellung mit dem gespeicherten PDF auf versendet und die Positionen auf „bestellt“, ohne eine zweite E-Mail.
- **Stornieren** geht nur bei einem Entwurf und nur, solange noch keine E-Mail hinausgegangen ist (sonst „Versand abschließen“). Die Nummer bleibt belegt, die Positionen werden wieder frei. Gelöscht wird eine Bestellung nie.
- **Versandprotokoll:** Jeder Versuch steht bei der Bestellung, auch Fehlversuche.
- Auf einem Server im offenen Netz (ohne Token und ohne Benutzer) ist das Versenden gesperrt.

Betreff und Text der Mail stellt man unter Einstellungen → Betrieb ein ([E-Mail-Vorlagen]({{< relref "firmendaten.md#schritt-7-e-mail-vorlagen" >}})). Die KI hat dafür `list_purchase_orders`, `create_purchase_order` (nur mit `confirm: true`; ohne liefert es eine Vorschau), `purchase_order_pdf` und `send_purchase_order_email` (nur mit `confirm: true`, mit `finish: true` für „Versand abschließen“).

### Auftragsbestätigungen abholen

Bestätigt ein Lieferant eine Bestellung per E-Mail (Auftragsbestätigung, kurz AB), holt ElagER sie aus dem Postfach, liest Auftragsnummer und Positionen und schlägt Änderungen an den offenen Bestellpositionen vor. **Übernommen wird nichts ohne Haken und Klick.** Voraussetzungen: ElagER-Erweiterung **v44**, ein E-Mail-Konto mit IMAP und Zweck **„Bestellungen“** (gibt es keins, nimmt ElagER das Konto mit Zweck „Eingangsrechnungen“), Recht `bestellungen`.

Unter der Bestellung an Lieferanten steht auf der Seite **Bestellungen** (Reiter „Aktuell“) der Abschnitt **Auftragsbestätigungen**:

- **Automatisch:** ElagER holt ABs im selben Lauf wie die Eingangsrechnungen ab – alle paar Minuten mit dem Antwortabruf (`[Mail] Antwortabruf`) und beim Knopf **Mails abrufen** der Eingangsbelege. Der Rechnungsabruf lässt erkannte ABs liegen: Sie werden **kein Eingangsbeleg** und **nicht verschoben**.
- **Postfach prüfen** zeigt nur, was abgeholt würde (Probelauf, nichts wird gespeichert, keine Mail verändert).
- **Abholen** erfasst neue ABs sofort. Gelesen werden der Posteingang des Kontos und beim Eingangsrechnungs-Konto zusätzlich `ElageR/erfasst` (dorthin hat der Rechnungsabruf früher auch ABs verschoben), jeweils die Mails der letzten 30 Tage, die neuesten zuerst. ElagER merkt sich je Ordner, bis zu welcher Mail er schon geprüft hat; ein späterer Abruf sieht nur neue Mails an. Mit dem Haken **auch schon geprüfte** prüft er die letzten 30 Tage erneut (etwa nachdem beim Lieferanten eine E-Mail-Adresse nachgetragen wurde). Jede Mail wird über ihre **Message-ID** nur einmal erfasst. Die Mail bleibt, wo sie ist – ElagER verschiebt keine AB-Mail; nach dem Übernehmen wird sie nur als gelesen markiert. Lässt sich eine Mail nicht lesen oder speichern, steht das als Hinweis da, und der nächste Abruf versucht sie erneut.

**Woran ElagER eine AB erkennt:**

1. **Absender = Lieferant:** Die Absenderadresse steht bei einer Adresse (E-Mail, E-Mail 2, E-Mail-Liste der Adresse), oder ihre Domain passt zur Domain einer dieser E-Mail-Adressen oder zur **Webseite** der Adresse (etwa `noreply@sichtboxen.com` zur Webseite `www.sichtboxen.com`). Über Domain oder Webseite zählt nur eine Adresse, die als Lieferant markiert ist oder offene Bestellpositionen hat. Freemail-Domains (gmx.de, web.de, mail.de, gmail.com …) und Marktplätze bzw. Plattformen (Amazon, eBay, AliExpress, PayPal …) zählen nur mit der genauen Adresse. Passen mehrere Adressen, gewinnt die als Lieferant markierte bzw. die mit offenen Bestellpositionen; bleibt es mehrdeutig, wird die Mail nicht zugeordnet. Mails unbekannter Absender und eigene Mails (Absender eines eigenen Mailkontos oder E-Mail des eigenen Betriebs) bleiben unberührt.
2. **Antwort auf unsere Bestellung:** Verweist die Mail (In-Reply-To/References) auf eine von ElagER gesendete Bestellung `BE…`, ist der Lieferant der dieser Bestellung.
3. **Stichwörter:** „Auftragsbestätigung“, „Bestellbestätigung“, „Bestellung <Nr>“, „order confirmation“ u. ä. im Betreff oder Text, oder ein PDF namens `auftragsbest…`. Rechnungen, Versandmeldungen und Newsletter werden übergangen: Nennt der Betreff eine Rechnung, Lieferung oder einen Newsletter, lädt ElagER die Mail gar nicht erst, und ein Stichwort nur im Text ändert daran nichts. Eine fälschlich als AB erkannte Rechnung lässt sich in der Mail-App mit **Als Eingangsbeleg übernehmen** erfassen.

**Was ElagER liest** (aus dem Mailtext, bei HTML-Mails aus der Tabelle; reicht das nicht, aus dem Text des PDF-Anhangs): Auftragsnummer des Lieferanten, Datum, unsere Kundennummer, unsere Bestellnummer (`BE…`, falls genannt), die Positionen mit Art.-Nr. des Lieferanten, Bezeichnung, Menge, Einzel- und Gesamtpreis, dazu Versandkosten, Summe und Zahlungsart. Preise gelten als **brutto**, außer die AB sagt „netto“ bzw. „zzgl. MwSt.“. Das Lesen ist eine feste Regel ohne KI. Auch zusammengeklebte Tabellen aus Shop-Mails („45553310St. …“) werden zerlegt, indem Menge × Einzelpreis = Gesamtpreis geprüft wird; lässt sich eine Zeile nicht eindeutig lesen, steht sie als **unklar** mit dem Originaltext da und wird nicht geraten.

**Zuordnung:** Jede Position sucht ihre offene Bestellposition beim selben Lieferanten (Status offen, bestellt, später oder Teillieferung, nicht archiviert): zuerst über die **Bestellnummer** des Lieferanten (Lieferant 1 oder 2, je nachdem, bei wem bestellt wird), sonst über eine ähnliche **Bezeichnung**. Die Auswahl in der Spalte „Bestellposition“ ändert die Zuordnung von Hand.

**Vorgeschlagene Änderungen** stehen unter der Position, jede mit Haken:

- **Bestellnr.** = Auftragsnummer des Lieferanten (eine eigene `BE…`-Nummer wird nur ersetzt, wenn die AB sie nennt),
- **Status** offen/später → **bestellt** mit Bestelldatum,
- **Menge**, wenn die AB eine andere Zahl bestätigt (Bestellmenge in VPE). Entspricht die Zahl genau der bestellten Stückzahl, gilt sie als bestätigt. Kann sie VPE oder Stück sein (Vielfaches der VPE), bietet ElagER **beide** Mengen an, ohne Haken – eine davon anhaken; der Preis ist dann ebenfalls nicht vorgewählt (gelb markiert),
- **Preis**, wenn der bestätigte Einzelpreis vom Preis der Position um mehr als 0,5 % bzw. 1 Cent abweicht (bei Brutto-ABs mit dem Normalsteuersatz auf netto gerechnet, Rabatt berücksichtigt). Der neue Preis je VPE wird wie bei den Lieferantenangeboten auf vier Nachkommastellen gerundet.

Darunter nennt ElagER bestellte Positionen, die die AB **nicht bestätigt**, und AB-Positionen **ohne Bestellposition**. Versand, Summe und Zahlungsart werden nur angezeigt; sie gehören später zur Eingangsrechnung.

**Übernehmen** schreibt alle angehakten Änderungen in einem Schritt (eine Transaktion, im Protokoll unter dem eigenen Benutzer) und setzt die Mail danach auf gelesen. Ohne Haken schließt es die AB nur ab und speichert die Zuordnung der Positionen. **Ablehnen** oder **Ignorieren** ändert keine Bestellposition; „Wieder öffnen“ holt eine abgelehnte oder ignorierte AB zurück. Der PDF-Anhang liegt in der Datenbank und öffnet sich mit 📎.

Die KI hat dafür `fetch_order_confirmations` (ohne Angabe nur Probelauf; `all: true` prüft auch schon gesehene Mails), `list_order_confirmations` und `apply_order_confirmation` (nur mit `confirm: true` und einer ausdrücklichen Liste der Änderungen, nach Zustimmung des Benutzers). Das Einsortieren der Mails (etwa in `Lieferanten/<Name>`) übernimmt später die Mail-Sortierung, nicht der AB-Abholer.

## Datenblätter

Datenblätter liegen **als Dateien in der Datenbank** (Tabelle `elager_datenblatt`), für ein Bauteil (gilt für alle Varianten) oder für eine einzelne Variante. Die Spalte „Datenblätter“ im Reiter Varianten zählt, wie viele für eine Variante gelten; eine 0 fällt auf.

- **Hochladen:** Datei im Reiter „Datenblätter“ oder in der Kopfzeile des Bauteils hochladen.
- **Von URL speichern:** ElagER lädt die Datei von der Adresse herunter und speichert sie; die Adresse bleibt als Quelle stehen. Nur wenn das Herunterladen scheitert, lässt sich ein reiner Verweis speichern. Webseiten statt Dateien (Download-Sperren) lehnt ElagER ab.
- **Datenblatt suchen:** Mit einer eingerichteten SearXNG-Suchmaschine (`[KI] Suche`) sucht ElagER nach dem Datenblatt und bietet die Treffer zum Speichern an.
- **Text:** Der Knopf „Text“ zeigt den Text eines gespeicherten Datenblatts seitenweise (PDF mit Textebene, Text, CSV, HTML). Dasselbe liest die KI mit dem Werkzeug `read_datasheet`. Gescannte PDFs ohne Textebene meldet ElagER; eine Texterkennung gibt es nicht.

Das alte EleLa-Feld „Handbuch“ (ein Dateipfad, oft mit `($H)`) bleibt stehen und wird weiter angezeigt; ElagER schreibt es nicht um.

## Bilder

Bilder hängen an Bauteil, Variante, Gehäuse, Kiste, Kistenvorlage, Adresse oder Projekt (EleLa-Tabelle `foto`). Hinzufügen per Datei, durch Hineinziehen oder mit Strg+V aus der Zwischenablage; ein Bild lässt sich als Hauptbild setzen und löschen. Erlaubt sind JPG, PNG, GIF und BMP bis 10 MiB.

## Etiketten, Kanban-Karten und Codes

ElagER zeichnet Etiketten selbst und schickt sie an **Brother-Drucker** der Reihen QL (Rollen) und PT (P-touch-Bänder), angeschlossen über USB, seriell oder im Netz. Ein Büro-Drucker über CUPS druckt Etiketten auf Papier zum Ausschneiden. Drucker und Medien richtet man unter Einstellungen → Etikettendruck ein; den Brother-Medienkatalog bringt ElagER mit. Vor dem Druck fragt ElagER den Drucker, ob das richtige Medium eingelegt ist. Jede Etikettenart lässt sich vorher als Bild ansehen.

| Etikett | wofür | Code |
|---|---|---|
| Inhalt | Deckel einer Kiste: das Fächer-Raster mit Inhalt | – |
| Kiste | Vorderseite einer Kiste | QR-Code `EL-K<Kisten-ID>` |
| Fach | ein Etikett je Schublade (geteilte Schublade: eines) | – |
| Kanban-Karte | Begleitkarte einer Variante: Bauteil, Lieferant mit Bestellnummer, Lagerplätze, Mindest- und Bestellmenge | Code 128 `EL-V<Varianten-ID>` |
| Projekt | Etikett eines Projekts mit Name, Untertitel und Version | QR-Code `EL-P<Projekt-ID>` |
| Geräteschild | Typenschild eines Projekts | – |

Mehrere Etiketten gehen als ein Auftrag an den Drucker. Auf P-touch-Druckern mit Halbschnitt (PT-E550W, P750W, P710BT) bleiben sie auf einem Streifen, nur nach dem letzten wird ganz geschnitten.

**Scannen.** Die Codes sind für die globale Suche gemacht: Ein Handscanner tippt den Code ins Suchfeld, ElagER erkennt ihn (auch wenn ein Scanner mit US-Belegung an einer deutschen Tastatur den Bindestrich als „ß“ schreibt).

- `EL-K…` öffnet die Kiste.
- `EL-P…` öffnet das Projekt.
- `EL-V…` öffnet ein Fenster mit Bestand, Lagerplätzen und offenen Bestellungen der Variante. **Nachbestellen** legt die Bestellposition an; **Einlagern** bucht eine bestellte oder gelieferte Position in den Lagerplatz.

## Kamera und Mikroskop

Der Kamera-Knopf oben rechts schaltet am Arbeitsplatz eine Kamera ein, etwa ein USB-Mikroskop. Das geht nur über `https://` oder auf `localhost`. Jede Kamera kann die Rolle „Übersicht“ oder „Mikroskop“ bekommen; die Tasten **1** und **2** schalten um.

- **Codes lesen:** Das Kamera-Fenster liest QR, Data Matrix, PDF417, Code 128/39/93 und EAN der groß gezeigten Kamera, auf Knopfdruck (Leertaste) oder dauernd. Neben den eigenen Codes erkennt es die Tütenetiketten von DigiKey, Mouser und anderen (Data Matrix nach ISO/IEC 15434), LCSC und TME und sucht nach Bestell- und Herstellernummer im Bestand. `EL-V…` zeigt groß, in welche Kiste und welches Fach das Teil zurückgehört.
- **Livebild:** Die Seite `/camera` zeigt die Kameras eines Arbeitsplatzes als Livebild, auch auf einem anderen Bildschirm oder in VS Code.
- ElagER speichert keine Kamerabilder. Bilder bekommt nur die KI des Benutzers, dem der Browser-Tab gehört.

## KI-Chat im Kamera-Fenster

Im Kamera-Fenster fragt ElagER selbst ein Sprachmodell, ohne externen Agenten. Der Chat steht in der **rechten Spalte**; dort sitzen auch die Auswahl der KI und der Knopf **„KI fragen“**.

**Einrichten** unter Einstellungen → KI, je Server ein Abschnitt `[KI <Name>]`:

- **Art „OpenAI-kompatibel“** (Standard): ein lokaler oder eigener Server wie LM Studio oder Ollama – Name, Adresse (`…/v1`), Modelle, optional API-Schlüssel und CA-Datei.
- **Art „Anthropic (Claude)“** (`Typ=Anthropic`): die Claude API der Claude Platform. Die Adresse darf leer bleiben (`https://api.anthropic.com`), nötig ist der API-Schlüssel. Mit Schlüssel holt „Modelle abfragen“ die Liste über die Models API, sonst die Modell-IDs von Hand eintragen. Für einen neuen Server ist `claude-opus-5-5` vorgeschlagen; **+ Opus 5.5**, **+ Sonnet 5.5** und **+ Haiku 5.5** fügen die Modelle mit einem Klick an. Je Modell lässt sich der **Aufwand** wählen (`Modell<N>.Effort`: low … max; leer = Standard des Modells, bei Opus 5.5 `medium`). Claude-Modelle lesen Bilder. Jede Frage kostet Tokens, eine mit Kamerabild mehr.

Der Schlüssel verlässt den Server nie: Die Oberfläche zeigt ihn nicht, er steht in keinem Log und keiner Fehlermeldung, und an eine geänderte Adresse geht ein gespeicherter Schlüssel nicht.

**Fragen:**

- Über dem Chat wählt man **Server und Modell** in einer Liste – alle eingerichteten Server, Claude eingeschlossen. Die Wahl merkt sich der Browser; unter dem Eingabefeld steht, wohin die Frage geht. Ohne Wahl gilt der Standard-Server mit seinem Chat-Modell.
- **„KI fragen“** schickt die Frage mit dem Bild der groß gezeigten Kamera (**„Kamerabild mitsenden“**, ab Werk an – auch bei der ersten Frage, damit die KI das Teil gleich sieht; abschaltbar). Ein festgehaltener Snapshot geht vor.
- Die KI **liest nur**: Suche, Bauteil, Kisteninhalt, Gehäuse, Typen, freie Fächer, Wissen. Mit eingerichteter SearXNG-Suche sucht sie auch im Web, etwa nach SMD-Codes. Sie fragt höchstens einmal kurz nach, wenn eine nötige Angabe wirklich fehlt.
- Hat der KI-Server ein Modell mit der Rolle OCR, liest „Aufdruck lesen“ den Aufdruck eines Bauteils und gibt den Text an den Chat.
- Im Eingabefeld holen **↑** und **↓** frühere Fragen zurück wie in einer Shell; hinter der neuesten steht wieder der angefangene Text. Gemerkt werden die letzten 50 eigenen Fragen, im Browser und je Benutzer.
- **Tab** im leeren Eingabefeld setzt „Neues Bauteil “ ein (in der eingestellten Sprache), der Cursor steht dahinter; der Platzhalter zeigt den Vorschlag. Steht schon Text im Feld, springt Tab wie gewohnt zum nächsten Element.
- Bei Claude: Lehnt das Modell ab, zeigt der Chat das auf Deutsch mit der Kategorie. Bei Opus 5.5 und Sonnet 5.5 springt vorher ein **Ersatzmodell** der Claude Platform ein; der Chat sagt dann dazu, welches geantwortet hat. Ist die Antwort an der Längengrenze abgeschnitten, steht das dabei.

**Einlagern per Karte:** Soll ein Teil eingelagert werden („lag das ein“, „20 Stück in Kiste 22“), schlägt die KI eine **Einlagern-Karte** vor, statt lange nachzufragen. Sie sucht vorher im Bestand und nimmt ein vorhandenes Bauteil oder eine vorhandene Variante, wenn es passt; sonst schlägt sie neue vor. Unklares steht als „unsicher“ im Namen oder in der Info der Variante.

- Die Karte zeigt **Bauteil** (vorhanden oder neu mit Name, Typ, Info), **Variante** (vorhanden oder neu mit Name, Gehäuse, Hersteller, Artikelnummer), **Kiste und Fach** (ElagER schlägt ein freies Fach vor und nennt weitere freie), **Menge** in Stück und optional ein **Datenblatt** (die Adresse kommt in die Info der Variante). Jedes Feld lässt sich ändern; „Prüfen“ lässt ElagER die Karte neu prüfen.
- **„Einlagern“** führt die Karte in **einer** Transaktion aus, unter dem angemeldeten Benutzer und mit seinen Rechten: Hersteller, Bauteil, Variante und Lagerplatz anlegen, soweit neu, und die Menge buchen (Grund „Einsortiert (KI-Chat)“). Für Neues braucht es das Recht **Teile**, für die Buchung **Bestand**. Scheitert ein Schritt, bleibt nichts zurück.
- Abgelehnt wird: ein Fach, in dem schon eine **andere** Variante liegt (außer man bestätigt es auf der Karte), und ein neues Bauteil mit dem Namen eines vorhandenen.
- Danach steht das Ergebnis im Chat, z. B. „Eingelagert: Bauteil NE555, Variante DIP-8, Kiste „Kiste 22“, Fach 07: 0 → 20“. Die KI liest es bei der nächsten Frage mit. **„Verwerfen“** lässt die Karte fallen.
- **Jede Karte läuft nur einmal:** Der Server gibt jeder vorgeschlagenen Karte eine eigene Kennung und merkt sich, welche ausgeführt ist. Ist dasselbe Gespräch in zwei Tabs oder an zwei Arbeitsplätzen offen, bucht nur der erste Klick; der zweite meldet „Karte wurde bereits ausgeführt“, und die Karte zeigt dann das Ergebnis der ersten Ausführung. Scheitert eine Ausführung, ist die Karte wieder frei.
- Die KI selbst schreibt nie: Sie schlägt nur vor, ausgeführt wird erst mit dem Knopf.

**Umlagern per Karte:** Liegt die Variante schon an einem Lagerplatz und soll nur woanders hin (z. B. „lager die nanoESP32-C6 nach ESP Module um“), schlägt die KI statt einer zweiten Einlagern-Karte eine **Umlagern-Karte** vor – ein zweites Einlagern würde den Bestand verdoppeln.

- Die Karte zeigt **Bauteil und Variante**, die **Quelle** (Kiste, Fach, Bestand dort) und das **Ziel** (Kiste und Fach; ohne Fach schlägt ElagER den Platz der Variante in dieser Kiste vor, sonst ein freies Fach) und die **Menge** (ohne Angabe der ganze Bestand der Quelle). Ziel und Menge lassen sich ändern.
- **„Umlagern“** bucht wie „Umlagern“ im Lager: Abgang an der Quelle, Zugang am Ziel, beide im Journal („Umlagerung nach …“ / „Umlagerung von …“), in **einer** Transaktion mit den Prüfungen, unter dem angemeldeten Benutzer (Recht **Bestand**). Mehr als an der Quelle liegt, wird abgelehnt; ein Fach mit einer anderen Variante nur nach Bestätigung.
- Danach steht „Umgelagert: …“ mit beiden Ständen im Chat.

**Chatverlauf:** Die Gespräche bleiben auf dem Server, nicht nur im Browser: Ein Neuladen (F5) oder ein anderer Arbeitsplatz zeigt das letzte Gespräch wieder, mit den Werkzeugschritten und den Karten samt Stand (vorgeschlagen, ausgeführt, verworfen). **Kamerabilder werden nicht gespeichert** – im wiederhergestellten Gespräch steht nur, wie viele mitgingen.

- **„Neues Gespräch“** beginnt ein neues; die früheren stehen in der Liste **„Frühere Gespräche“** oben im Chat und lassen sich wieder öffnen.
- Jeder angemeldete Benutzer sieht nur **seine eigenen** Gespräche, an jedem Arbeitsplatz. Ohne Anmeldung gehören sie einem festen Besitzer je Zugang: alle Zugriffe dieses Rechners (lokaler Server) teilen sich einen Verlauf, ebenso alle mit dem Token. Der Kopf `X-ElageR-User` zählt dafür nicht, weil ihn jeder setzen kann.
- Gespeichert wird in einer **eigenen SQLite-Datei**, nie in der EleLa-Datenbank: beim Serverdienst `/var/cache/elager/chat.sqlite` (außerhalb der freigegebenen Ordner), sonst `chat.sqlite` im Cache-Ordner des Benutzers; anders mit [`[KI] ChatDatei`]({{< relref "elager-ini.md#ki-chatdatei" >}}). Abgelehnt wird ein Pfad mit „..“, ein Ort in einem freigegebenen Ordner (auch über einen symbolischen Link) und die EleLa-Datenbankdatei selbst. Nur ein ElagER-Prozess öffnet die Datei.
- **Aufbewahrung:** Einstellungen → KI → **Chatverlauf**, „Gespräche behalten (Tage)“ ([`[KI] ChatTage`]({{< relref "elager-ini.md#ki-chattage" >}}), Standard 30). Ältere Gespräche löscht der Server selbst, beim Start und einmal am Tag. Je Besitzer bleiben höchstens **200 Gespräche** (ein neues verdrängt das älteste); ist die Datei größer als **200 MB**, speichert der Server nichts mehr und meldet „Chatverlauf ist voll“.
- **Zwei Tabs mit demselben Gespräch:** Hat der andere Tab inzwischen gespeichert, holt dieser Tab dessen Stand, übernimmt ausgeführte und verworfene Karten und speichert dann seine eigenen Nachrichten. Eine ausgeführte Karte wird nie wieder zum Vorschlag.
- **Anderer Benutzer im selben Tab** (Anmeldung oder Token in den Einstellungen gewechselt): Der Chat des vorigen verschwindet sofort, ohne Neuladen; es erscheint das Gespräch des neuen Besitzers.

Der frühere Weg, Fragen aus dem Kamera-Fenster für einen **externen** KI-Client wie Claude Code einzureihen (`ui_requests`), ist aus der Oberfläche entfernt; siehe [KI-Schnittstelle]({{< relref "ki-mcp.md#fragen-aus-dem-kamera-fenster" >}}).

## Live-Aktualisierung

Was in ElagER gebucht oder geändert wird – Bestand und Buchungen, Kisten (auch neu angelegte), Bauteile und Varianten, Bestellungen, Projekte, Eingangsbelege –, meldet der Server sofort nach dem Speichern an alle offenen Tabs, auch wenn die KI es über MCP oder die REST-API geändert hat. Die Seiten **Bauteile**, **Lager**, **Inventur**, **Bestellungen**, **Projekte** und **Eingangsbelege** und das Kamera-Fenster (Kistenliste und freie Fächer der Karten) laden dann nur das Betroffene neu, ohne F5.

- **Ungespeicherte Eingaben gehen nie verloren:** Hat die Seite geänderte, noch nicht gespeicherte Felder, lädt sie nicht neu, sondern zeigt den Knopf **„Geändert – neu laden“**. Nach dem Speichern oder Verwerfen holt sie den neuen Stand von selbst – im Lager und im Bauteil-Fenster. Eine Karte im Chat behält alles Eingetippte; neu geholt werden nur Kistenliste, freie Fächer und der Hinweis auf ein belegtes Fach.
- Das **Bauteil-Fenster** lädt nur neu, wenn sich dieses Bauteil, eine seiner Varianten, einer seiner Lagerplätze oder eine seiner Bestellungen geändert hat – oder eine neu angelegte Zeile dieser Art, die zu ihm gehören kann. Änderungen an anderen Bauteilen lassen es in Ruhe.
- Gemeldet werden nur Art, Tabelle und Nummer der Änderung, nie Daten, und nur, was der angemeldete Benutzer lesen darf: Eingangsbelege nur mit dem Recht **Einstellungen**, Bestellungen nur mit **Bestellungen**. Die Meldungen kommen über die Verbindung der KI-Fernsteuerung; ist die Fernsteuerung aus, hört der Tab trotzdem mit (ohne dass die KI ihn steuern kann). Auf einem Netzwerkserver ohne Token braucht das eine Anmeldung; nach der Abmeldung bekommt der Tab nichts mehr. Geänderte Rechte gelten ab der nächsten Verbindung (Neuladen).
- Nicht gemeldet wird, was an ElagER vorbei in die Datenbank geschrieben wird (EleLa selbst, ein zweites Programm): Dafür gilt weiter F5.

