---
title: "Lager im Alltag"
linkTitle: "Lager im Alltag"
weight: 30
kurz: "Bauteile und Varianten, Kisten und Fächer, buchen und zählen, bestellen, Datenblätter, Bilder, Etiketten mit Codes, Kamera und KI-Chat."
description: "Mit ElageR das Lager führen: Bauteile, Varianten, Kisten, Fächer, Buchungen, Inventur, Bestellungen, Datenblätter, Etiketten, Kanban-Karten, Kamera."
---

Die Oberfläche hat diese Seiten: **Übersicht, Bauteile, Kategorien, Lager, Bestellungen, Projekte, Adressen, Gehäuse, Wissen, Einstellungen**. Oben steht die globale Suche (Taste `/`), daneben der Kamera-Knopf.

{{< bild src="img/screens/uebersicht.png" alt="Übersicht von ElageR mit Lagerwert, Bauteilen unter Mindestmenge und den letzten Buchungen" text="Die Übersicht: Lagerwert, Bauteile unter Mindestmenge, offene Bestellungen, letzte Buchungen (Demo-Datenbank)." >}}

## Bauteil, Variante, Gehäuse

ElageR übernimmt das Modell von EleLa:

- Ein **Bauteil** ist der Oberbegriff, etwa „R 10 kΩ“ oder „NE555“. Jedes Bauteil hängt an einer **Kategorie** (Typ-Baum, z. B. Transistor › N-MOSFET).
- Eine **Variante** ist das konkrete Teil: Gehäuse, Hersteller, Artikelnummer, EAN, SMD-Aufdruck, Einkaufspreis, Status. Bestand, Lieferanten und Bestellungen hängen immer an der Variante.
- Ein **Gehäuse** (Footprint) beschreibt Bauform, Pins, Raster und die KiCad-Footprints. Gehäuse lassen sich in Familien ordnen; die Familie ist wie in EleLa ein Pfad im Typ, etwa `IC/DIP`.

Dasselbe Bauteil in bedrahteter und SMD-Ausführung ist **ein** Bauteil mit zwei Varianten. Das Bauteilfenster zeigt die Reiter Varianten, Lager, Lieferanten, Lagerbewegungen, Verwendet in, Änderungsprotokoll, Bilder und Datenblätter.

{{< bild src="img/screens/bauteil-detail.png" alt="Bauteilfenster mit Varianten, Lagerplätzen und dem Knopf für die Kanban-Karte" text="Ein Bauteil mit seinen Varianten und Lagerplätzen." >}}

Status einer Variante (wie in EleLa): Lager, Freigabe, Leerlauf, Ende, teuer, Wunsch, verschrottet, gesperrt. Gesperrte Varianten erscheinen nicht in der Bauteilauswahl und werden nicht bestellt.

## Kisten, Fächer und Lagerplätze

Eine **Kiste** ist jeder Lagerort: Sortimentskasten, Schubladenmagazin, Schrank, Projektkiste. Ihre Größe (`8x6` …) gibt das Fächer-Raster vor. Ein **Lagerplatz** ist der Bestand einer Variante in einer Kiste, mit Fachnummer, Menge, Mindestmenge und reservierter Menge.

{{< bild src="img/screens/kiste-detail.png" alt="Lageransicht einer Kiste mit Fächer-Raster, Inhalt je Fach und Wert der Kiste" text="Eine Kiste mit Fächer-Raster. Ein Klick auf eine Fachnummer öffnet das Fach." >}}

Das Raster bearbeitet man in der Lageransicht mit der Maus:

- **Verbinden:** über mehrere Fächer ziehen – etwa bei verschiebbaren Trennwänden. Das verbundene Fach trägt die Nummer des Fachs links oben.
- **Sperren** (Rechtsklick): ein Fach, das es nicht gibt, etwa unter dem Griff. Es behält seine Nummer, nimmt aber nichts auf.
- **Vorne/hinten teilen** (Rechtsklick): Schubladen mit Trenneinsatz. Die Lagerplätze heißen dann `15v` und `15h`.
- **Bezeichnung:** Jedes Fach kann einen eigenen Namen tragen, unabhängig vom Inhalt (z. B. „ESP32“); er steht auf dem Fachetikett.

ElageR lehnt Lagerplätze in gesperrten oder überdeckten Fächern ab, ebenso in geteilten Fächern ohne `v`/`h`, und ein Raster, das ein belegtes Fach sperren würde. **Kistenvorlagen** (Einstellungen → Kistenvorlagen) halten Raster, Deckelmaß, Hersteller, Lieferanten und Bild eines Kistentyps; eine Kiste übernimmt das Raster ihrer Vorlage.

{{< bild src="img/screens/lager.png" alt="Seite Lager mit den Kisten nach Ort" text="Die Seite „Lager“: Kisten nach Ort." >}}

## Buchen, umlagern, zählen

Jede Mengenänderung ist eine **Buchung** im Journal (EleLa-Tabelle `bauteilbewegung`) mit Benutzer, Rechner, Grund, Menge und Preis. Das Journal steht im Bauteil (Reiter „Lagerbewegungen“) und auf der Übersicht.

- **Einlagern im Fach:** Im Fenster eines Fachs „Einlagern“ wählen, Bauteil suchen, Variante wählen, Menge eingeben. Hat die Variante dort schon einen Platz, kommt die Menge dazu; sonst entsteht ein neuer Platz. Der Dialog sagt vorher, welcher Fall eintritt.
- **Einbuchen und Ausbuchen** an einem Lagerplatz (im Fach-Fenster oder im Reiter „Lager“ des Bauteils). Jede Buchung steht mit Benutzer im Journal.
- **Umlagern:** Der Dialog schlägt die ganze Menge vor. Wandert alles an einen neuen Ort, zieht der Lagerplatz selbst um (ohne Buchung). Sonst wird umgebucht.
- **Inventur:** zählt einen Platz. Auch eine Zählung ohne Änderung erscheint im Journal (mit Menge 0), damit der Platz als gezählt gilt.

Die **Inventurliste** (aus der Übersicht über den Lagerwert oder aus dem Kopf einer Kiste) zeigt je Lagerplatz Menge, Stückpreis, Wert und die letzte Zählung. Filter „Ohne Preis“ und „Noch nicht gezählt“ (seit einem Stichtag) helfen bei der Jahresinventur; „CSV exportieren“ gibt die Liste mit Summen aus.

Der **Lagerwert** rechnet mit dem Preis der Variante, sonst mit dem günstigsten Lieferantenangebot je Stück (Preis je Verpackungseinheit ÷ VPE, abzüglich Rabatt). Die Übersicht sagt dazu, welcher Anteil der Stücke einen Preis hat.

## Reservelager (Massenlager)

Passt nicht alles in ein Fach, kommt der Rest in ein **Reservelager**. Jede Kiste kann dazu im Bearbeiten-Dialog als „Reservelager“ markiert werden; es darf mehrere geben.

- **Höchstmenge:** Jeder Lagerplatz kann eine Höchstmenge tragen (Reiter „Lager“ des Bauteils). Beim Einbuchen schlägt der Dialog dann vor, den Platz bis zur Höchstmenge zu füllen und den Rest ins Reservelager zu buchen; beide Mengen lassen sich vor dem Buchen ändern.
- **Reserveplatz:** Ein Reserveplatz ist ein normaler Lagerplatz, der sich seinen **Stammplatz** merkt; er sollte in einer Reservelager-Kiste liegen (ElageR erzwingt das nicht, ein vorhandener Lagerplatz derselben Variante kann ebenfalls Reserveplatz werden). Hat die Variante noch keinen, legt ElageR ihn in der gewählten Reservelager-Kiste (und im gewählten Fach) an. Ein Reserveplatz gehört zu genau einem Stammplatz und hat selbst keine Reserve. Beide Buchungen stehen im Journal; danach hat die Variante zwei Lagerplätze.
- **Beutel-Etikett:** Nach dem Aufteilen bietet ElageR das Etikett für den Beutel an: Bauteil, Variante, Menge, Datum, Stammplatz (z. B. „Sorter 5 · Fach 27h“), der Hinweis „Reserve – Entnahme nur per Umbuchung auf den Stammplatz, nicht als Verbrauch buchen“ und ein QR-Code `EL-R<ID>`. Auf schmalem PT-Band wird das Etikett bis 80 mm lang, der Hinweis lautet kurz „Reserve – nur umbuchen“, und weniger wichtige Zeilen (Variante, Datum, Reserveplatz) fallen zuerst weg; die Vorschau warnt dann.
- **Nachfüllen:** Der Scan von `EL-R…` öffnet das Umbuchen vom Reserveplatz auf den Stammplatz, mit der Menge, die bis zur Höchstmenge fehlt. Das ist eine normale Umbuchung im Journal, kein Verbrauch. Bauteil- und Lageransicht zeigen bei einem Platz, wo seine Reserve liegt.

Höchstmenge, Stammplatz und die Markierung der Kisten liegen in eigenen ElageR-Tabellen (`elager_lagerplatz`, `elager_reservekiste`, Erweiterung ab Version 22); EleLa sieht den Reserveplatz als gewöhnlichen Lagerplatz.

## Bestellen und Wareneingang

Lieferanten, Hersteller und Kunden sind **Adressen**. Ein **Lieferantenangebot** verbindet eine Variante mit einem Lieferanten: Bestellnummer, Preis je VPE, VPE, Preisstaffel „ab Menge“, Rabatt. Mengen in Bestellungen zählen in Verpackungseinheiten, nicht in Stück.

Die Seite **Bestellungen** zeigt eine Zeile je Bestellung (Lieferant und Bestellnummer) mit Datum, Positionen, Status und Summe; ein Klick klappt die Positionen auf. Status einer Position wie in EleLa: offen, bestellt, geliefert, eingelagert, später, Teillieferung.

- **Bestellposition anlegen:** im Bauteil, über „Nachbestellen“ auf der Kanban-Karte oder aus einem Projekt („Fehlteile bestellen“).
- **Wareneingang:** „Einlagern“ an der Position bucht die gelieferte Menge in den Lagerplatz. Dabei rechnet ElageR die VPE in Stück um und pflegt den Einkaufspreis der Variante als gewichteten Mittelwert.

### Bestellung per E-Mail an den Lieferanten

Oben auf der Seite **Bestellungen** (Reiter „Aktuell“) steht **Bestellung an Lieferanten**:

1. **Lieferant wählen:** die Liste zeigt nur Lieferanten mit offenen Positionen (Status „offen“). Maßgeblich ist der Lieferant, bei dem die Position bestellt wird (Lieferant 1 oder 2 der Position).
2. **Positionen ankreuzen:** alle offenen Positionen sind vorausgewählt. Eine Position, die schon in einem anderen Entwurf steht, ist ausgegraut. Darunter optional eine **Bemerkung**, die auf die Bestellung gedruckt wird.
3. **Bestellung erstellen:** ElageR vergibt die Nummer `BE<Jahr>-<NNNN>` (lückenlos je Jahr) und öffnet die PDF-Vorschau mit dem Wasserzeichen ENTWURF. Die Bestellung zeigt Briefkopf, Lieferantenanschrift, unsere Kundennummer beim Lieferanten (Feld „Kundennr.“ der Adresse, nur wenn die Adresse nicht selbst als Kunde markiert ist), die eigene Anschrift als Lieferanschrift, die Positionen mit Art.-Nr. des Lieferanten, Menge in VPE, **Preis laut Angebot** und Summe. Steuerangaben stehen nicht darauf.
4. **Per E-Mail senden:** der Dialog schlägt Empfänger (E-Mail-Adressen der Adresse mit Zweck „Bestellungen“, sonst „Allgemein“, sonst die E-Mail der Adresse), Betreff und Text vor; der Text enthält die Positionen als Liste, das PDF hängt an. Alles ist änderbar; gesendet wird erst mit dem Pflicht-Haken **Empfänger und Text geprüft**.

Nach dem ersten Versand ist die Bestellung gesperrt. Ihre Positionen stehen dann auf **bestellt**, mit der Bestellnummer `BE…` als Bestellnr. und dem Versanddatum; in der Liste darunter erscheinen sie unter dieser Nummer. Hat eine Position schon eine Bestellnr. (etwa die Auftragsnummer des Lieferanten), bleibt sie stehen – der Entwurf weist darauf hin. Positionen, die inzwischen geliefert, eingelagert, storniert, archiviert oder gelöscht wurden, setzt ElageR nicht zurück; die Meldung nach dem Versand nennt sie. Preise laut Angebot zeigt die Bestellung mit bis zu vier Nachkommastellen (z. B. 0,0123 € je Stück), Summen mit zwei. Ging die E-Mail hinaus, ließ sich die Bestellung aber nicht als versendet speichern (z. B. Datenbankfehler), zeigt sie **Versand abschließen**: das setzt sie mit dem gespeicherten PDF auf versendet, ohne eine zweite E-Mail. Noch einmal senden geht mit dem gespeicherten PDF und einem zweiten Pflicht-Haken **Ja, erneut senden**. Ein Entwurf lässt sich ändern (Position herausnehmen, Bemerkung) oder **stornieren**; die Nummer bleibt dann belegt, die Positionen werden wieder frei. Jeder Versuch steht im Versandprotokoll der Bestellung, auch Fehlversuche. Betreff und Text der E-Mail stellt man unter Einstellungen → Betrieb ein (siehe Firmendaten). Den E-Mail-Versand richtet man wie bei den Rechnungen ein.

## Datenblätter

Datenblätter liegen **als Dateien in der Datenbank** (Tabelle `elager_datenblatt`), für ein Bauteil (gilt für alle Varianten) oder für eine einzelne Variante. Die Spalte „Datenblätter“ im Reiter Varianten zählt, wie viele für eine Variante gelten; eine 0 fällt auf.

- **Hochladen:** Datei im Reiter „Datenblätter“ oder in der Kopfzeile des Bauteils hochladen.
- **Von URL speichern:** ElageR lädt die Datei von der Adresse herunter und speichert sie; die Adresse bleibt als Quelle stehen. Nur wenn das Herunterladen scheitert, lässt sich ein reiner Verweis speichern. Webseiten statt Dateien (Download-Sperren) lehnt ElageR ab.
- **Datenblatt suchen:** Mit einer eingerichteten SearXNG-Suchmaschine (`[KI] Suche`) sucht ElageR nach dem Datenblatt und bietet die Treffer zum Speichern an.
- **Text:** Der Knopf „Text“ zeigt den Text eines gespeicherten Datenblatts seitenweise (PDF mit Textebene, Text, CSV, HTML). Dasselbe liest die KI mit dem Werkzeug `read_datasheet`. Gescannte PDFs ohne Textebene meldet ElageR; eine Texterkennung gibt es nicht.

Das alte EleLa-Feld „Handbuch“ (ein Dateipfad, oft mit `($H)`) bleibt stehen und wird weiter angezeigt; ElageR schreibt es nicht um.

## Bilder

Bilder hängen an Bauteil, Variante, Gehäuse, Kiste, Kistenvorlage, Adresse oder Projekt (EleLa-Tabelle `foto`). Hinzufügen per Datei, durch Hineinziehen oder mit Strg+V aus der Zwischenablage; ein Bild lässt sich als Hauptbild setzen und löschen. Erlaubt sind JPG, PNG, GIF und BMP bis 10 MiB.

## Etiketten, Kanban-Karten und Codes

ElageR zeichnet Etiketten selbst und schickt sie an **Brother-Drucker** der Reihen QL (Rollen) und PT (P-touch-Bänder), angeschlossen über USB, seriell oder im Netz. Ein Büro-Drucker über CUPS druckt Etiketten auf Papier zum Ausschneiden. Drucker und Medien richtet man unter Einstellungen → Etikettendruck ein; den Brother-Medienkatalog bringt ElageR mit. Vor dem Druck fragt ElageR den Drucker, ob das richtige Medium eingelegt ist. Jede Etikettenart lässt sich vorher als Bild ansehen.

| Etikett | wofür | Code |
|---|---|---|
| Inhalt | Deckel einer Kiste: das Fächer-Raster mit Inhalt | – |
| Kiste | Vorderseite einer Kiste | QR-Code `EL-K<Kisten-ID>` |
| Fach | ein Etikett je Schublade (geteilte Schublade: eines) | – |
| Kanban-Karte | Begleitkarte einer Variante: Bauteil, Lieferant mit Bestellnummer, Lagerplätze, Mindest- und Bestellmenge | Code 128 `EL-V<Varianten-ID>` |
| Projekt | Etikett eines Projekts mit Name, Untertitel und Version | QR-Code `EL-P<Projekt-ID>` |
| Geräteschild | Typenschild eines Projekts | – |

Mehrere Etiketten gehen als ein Auftrag an den Drucker. Auf P-touch-Druckern mit Halbschnitt (PT-E550W, P750W, P710BT) bleiben sie auf einem Streifen, nur nach dem letzten wird ganz geschnitten.

**Scannen.** Die Codes sind für die globale Suche gemacht: Ein Handscanner tippt den Code ins Suchfeld, ElageR erkennt ihn (auch wenn ein Scanner mit US-Belegung an einer deutschen Tastatur den Bindestrich als „ß“ schreibt).

- `EL-K…` öffnet die Kiste.
- `EL-P…` öffnet das Projekt.
- `EL-V…` öffnet ein Fenster mit Bestand, Lagerplätzen und offenen Bestellungen der Variante. **Nachbestellen** legt die Bestellposition an; **Einlagern** bucht eine bestellte oder gelieferte Position in den Lagerplatz.

## Kamera und Mikroskop

Der Kamera-Knopf oben rechts schaltet am Arbeitsplatz eine Kamera ein, etwa ein USB-Mikroskop. Das geht nur über `https://` oder auf `localhost`. Jede Kamera kann die Rolle „Übersicht“ oder „Mikroskop“ bekommen; die Tasten **1** und **2** schalten um.

- **Codes lesen:** Das Kamera-Fenster liest QR, Data Matrix, PDF417, Code 128/39/93 und EAN der groß gezeigten Kamera, auf Knopfdruck (Leertaste) oder dauernd. Neben den eigenen Codes erkennt es die Tütenetiketten von DigiKey, Mouser und anderen (Data Matrix nach ISO/IEC 15434), LCSC und TME und sucht nach Bestell- und Herstellernummer im Bestand. `EL-V…` zeigt groß, in welche Kiste und welches Fach das Teil zurückgehört.
- **Livebild:** Die Seite `/camera` zeigt die Kameras eines Arbeitsplatzes als Livebild, auch auf einem anderen Bildschirm oder in VS Code.
- ElageR speichert keine Kamerabilder. Bilder bekommt nur die KI des Benutzers, dem der Browser-Tab gehört.

## KI-Chat im Kamera-Fenster

Im Kamera-Fenster fragt ElageR selbst ein Sprachmodell, ohne externen Agenten. Eingerichtet wird es unter Einstellungen → KI → „KI-Chat (lokale KI)“: Name, Adresse eines OpenAI-kompatiblen Servers (etwa LM Studio oder ein eigener Server), Modell, API-Schlüssel, optional eine CA-Datei. Der Schlüssel verlässt den Server nie.

- Das Bild der groß gezeigten Kamera geht mit der Frage mit (abschaltbar).
- Die KI darf **nur lesen**: Suche, Bauteil, Kisteninhalt, Gehäuse, Wissen. Mit eingerichteter SearXNG-Suche sucht sie auch im Web, etwa nach SMD-Codes.
- Ist sie unsicher, fragt sie nach.
- Sie kann einen Lagerplatz vorschlagen: Der Vorschlag erscheint als Knopf „Einlagern: Bauteil → Kiste, Fach“ und öffnet den Einlagern-Dialog vorausgefüllt. Gebucht wird erst dort, durch den Menschen.
- Hat der KI-Server ein Modell mit der Rolle OCR, liest „Aufdruck lesen“ den Aufdruck eines Bauteils und gibt den Text an den Chat.

Daneben gibt es „KI fragen“ für einen **externen** KI-Client wie Claude Code; das beschreibt [Kapitel 7]({{< relref "ki-mcp.md#fragen-aus-dem-kamera-fenster" >}}).
