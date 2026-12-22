---
title: "Verkauf: Auftragsbestätigungen"
linkTitle: "Verkauf: Auftragsbestätigungen"
weight: 37
kurz: "Auftragsbestätigung an den Kunden: aus einem Angebot mit einem Klick oder frei bzw. aus einem Projekt, Liefertermin, Anzahlung, Abweichungen vom Angebot, Nummer AB…, PDF, E-Mail, Material reservieren, Rechnung aus der Auftragsbestätigung."
description: "Auftragsbestätigungen an Kunden mit ElagER: Entwurf aus dem Angebot oder frei, Liefertermin je Auftrag oder Position, Anzahlung als Betrag oder Prozent, markierte Abweichungen vom Angebot, gap-freie Nummer AB<Jahr>-<nnnn>, PDF nach DIN 5008, Versand per E-Mail, Reservierung des Materials, fehlende Teile bestellen, Rechnung aus der Auftragsbestätigung, Storno."
---

Im Reiter **Verkauf** steht zwischen **Angebote** und **Buchhaltung** der Bereich **Auftragsbestätigungen** (Adresse `#/sales/abs`). Gemeint sind Auftragsbestätigungen **an Kunden**; die Auftragsbestätigungen **von Lieferanten** zu eigenen Bestellungen stehen unter [Auftragsbestätigungen abholen]({{< relref "lager.md#auftragsbestätigungen-abholen" >}}). Der Bereich braucht dasselbe Recht wie Rechnungen (`einstellungen`).

Eine Auftragsbestätigung (AB) durchläuft diese Zustände:

| Zustand | was geht |
|---|---|
| **Entwurf** | alles ändern, Vorschau ansehen, löschen, bestätigen, per E-Mail senden (bestätigt zuerst) |
| **bestätigt** | Nummer, PDF und Positionen sind endgültig; senden, Material reservieren oder lösen, fehlende Teile bestellen, Rechnung erstellen, stornieren |
| **berechnet** | aus der AB wurde eine Rechnung erstellt; senden, weitere Rechnung nur nach Rückfrage |
| **storniert** | endgültig; die Nummer bleibt vergeben, das Material ist frei |

„Versendet“ ist kein eigener Zustand: Die Liste und die Ansicht zeigen ✉ mit dem Datum des letzten erfolgreichen Versands. Eine bestätigte AB wird nie geändert – ein geänderter Auftrag ist eine neue AB (die alte stornieren).

## Vor der ersten Auftragsbestätigung

Es gelten dieselben Voraussetzungen wie für [Rechnungen]({{< relref "rechnungen.md#vor-der-ersten-rechnung" >}}) und [Angebote]({{< relref "angebote.md#vor-dem-ersten-angebot" >}}): Betriebsdaten, Schrift, Rechnungsordner, für den Versand ein Mailkonto (Zweck **Angebote**, sonst **Rechnungsversand**, sonst das Standardkonto). Empfänger sind die E-Mail-Adressen der Adresse mit Zweck **Angebote**, sonst „Allgemein“, sonst die E-Mail der Adresse.

Unter **Einstellungen → Betrieb → Auftragsbestätigungen** stehen Einleitungssatz, Schlusstext und die E-Mail-Vorlage mit den Platzhaltern `{{anrede}}`, `{{nummer}}`, `{{bezeichnung}}`, `{{datum}}`, `{{liefertermin}}`, `{{angebot}}`, `{{bestellnr}}`, `{{betrag}}`, `{{netto}}`, `{{anzahlung}}`, `{{kunde}}`, `{{kundennummer}}`, `{{projekt}}`, `{{firma}}` und den Sachbearbeiter-Platzhaltern. Leere Felder nehmen den grau gezeigten Standard.

## Schritt 1: Entwurf anlegen

**Aus einem Angebot:** Im abgeschlossenen Angebot (offen oder angenommen) legt **Auftragsbestätigung erstellen** einen Entwurf mit Kunde, Projekt und allen Positionen samt Preisen und Texten an und öffnet ihn. Die AB trägt „Unser Angebot AN…“. Gibt es zum Angebot schon eine nicht stornierte AB – oder wurde das Angebot schon direkt in Rechnung gestellt –, verlangt eine weitere einen eigenen Haken. Eine durch eine neuere Fassung ersetzte Fassung fragt nach.

**Frei oder aus einem Projekt:** **Neue Auftragsbestätigung** fragt nach Kunde und optional einem Projekt; mit Projekt wie bei Rechnungen **Gerät**, **Stückliste** oder **keine**. Bei **Gerät** setzt ElagER **Geräte zu fertigen** auf die Menge der Geräteposition (Position mit der Variante des Projekts) und gleicht sie beim Speichern der Positionen nach; eine von Hand eingetragene Zahl gilt vorrangig. Die Stückliste des Projekts geht dann mal dieser Zahl in die Materialprüfung ein. Bei **Stückliste** sind die Positionen schon das Material: „Geräte zu fertigen“ zählt dann nicht (beim Anlegen abgelehnt), sonst stünde die Stückliste doppelt im Bedarf.

Im Entwurf ist alles änderbar: Betreff, Kundenanschrift, **Bestellnummer** und **Bestelldatum** des Kunden, **Liefertermin** (für die ganze AB und je Position), **Anzahlung** (Betrag brutto oder Prozent vom Gesamtbetrag), Projekt und Stückzahl, Einleitung, Schlusstext und die Positionen. Ein Liefertermin in der Vergangenheit und eine Anzahlung über dem Gesamtbetrag verhindern das Bestätigen.

### Abweichungen vom Angebot

Positionen aus dem Angebot behalten ihren Bezug zur Angebotsposition. ElagER vergleicht beim Anzeigen und markiert mit ◆:

- **Menge** anders als angeboten („Menge 3 statt 2“),
- **Einzelpreis** anders („Einzelpreis 22,00 € statt 20,00 €“),
- **Ersatzartikel** – andere Bezeichnung oder andere Bauteilvariante („Ersatz für „Röhre EL34““),
- **neue Position**, die im Angebot nicht stand,
- **entfallene** Angebotspositionen (Liste unter der AB).

Das PDF zeigt dieselben Markierungen unter den Positionen und einen Hinweis „Abweichungen vom Angebot sind mit ◆ markiert“.

## Schritt 2: Bestätigen

**Bestätigen** zeigt Kunde, Liefertermin, Positionen, Anzahlung und Betrag, dazu die Vorschau. Nach dem Haken:

- vergibt ElagER die Nummer `AB<Jahr>-<nnnn>` aus einem eigenen, lückenlosen Nummernkreis (wie Rechnungen und Angebote, auch bei gleichzeitigen Klicks),
- setzt die heute gültigen Steuersätze und rechnet die Anzahlung aus,
- hält den angemeldeten Benutzer als **Sachbearbeiter** fest („Ihr Ansprechpartner: …“),
- legt das PDF unter `auftragsbestaetigungen/<Jahr>/<Nummer>.pdf` im Rechnungsordner ab (SHA-256),
- **reserviert das Material** (siehe unten) und
- setzt ein offenes Angebot auf **angenommen**.

Danach ist die AB gesperrt – auch für direktes SQL. Das PDF hat das Layout der Rechnung (DIN 5008 Form B, Betriebsdaten, Fußzeile, Kleinunternehmer-Hinweis), Titel „Auftragsbestätigung“, die Angaben „Ihre Bestellung … vom …“, „Unser Angebot …“, „Liefertermin …“ und den Satz zur Anzahlung. Eine eigene Vorlage ist möglich: `vorlage/auftragsbestaetigung.typ` im Rechnungsordner (Ausgangspunkt `assets/invoice/auftragsbestaetigung.typ`).

## Schritt 3: Per E-Mail senden

Wie beim Angebot: Empfänger, BCC an mich, Betreff und Text aus der Vorlage, Anhang; erst nach dem Haken „geprüft“. Ein Entwurf wird vor dem Senden bestätigt (nach der Prüfung von Empfänger, Betreff und Text). Jeder Versuch steht im Versandprotokoll; erneutes Senden verlangt einen eigenen Haken. Persönliches Postfach und Sachbearbeiter gelten wie bei Rechnungen. Eine AB als Entwurf in den Mail-Entwürfen ablegen geht (noch) nicht.

## Material

Die AB braucht Material: Positionen mit Bauteilvariante in Stück (Einheit Stück) und – mit Projekt und **Geräte zu fertigen** – die Stückliste des Projekts mal Stückzahl (Arbeitszeit und Prüfpunkte nicht; das Gerät selbst wird gefertigt, nicht entnommen). Der Abschnitt **Material** zeigt je Variante Bedarf, Bestand, was früher bestätigte ABs beanspruchen, die eigene Reservierung und was **fehlt**; Stücklistenpositionen ohne Variante stehen darunter.

Beim Bestätigen reserviert ElagER den Bedarf. Die Reservierung ist ein Anspruch in ElagERs eigener Tabelle, **keine Lagerbuchung**: Der Bestand bleibt, wo er ist, EleLas `MengeRes` bleibt unberührt. Es gilt „wer zuerst bestätigt“: Eine spätere AB sieht den Bestand abzüglich der offenen früheren Reservierungen. **Entnahmen für das Projekt der AB** (Lagerbuchungen mit diesem Projekt, etwa beim Fertigen, seit der Reservierung, netto) verbrauchen ihre Reservierung – Spalte **entnommen**; so zählt entnommenes Material nicht doppelt (einmal als fehlender Bestand, einmal als Anspruch). Eine AB ohne Projekt hat diese Verknüpfung nicht: dort nach der Entnahme die Reservierung lösen. Die Reservierung endet mit der Rechnung aus der AB oder dem Storno; **Reservierung lösen** und **Material reservieren** gehen von Hand. Wird der Rechnungsentwurf gelöscht, ist die AB wieder **bestätigt** und ElagER reserviert das Material neu – in der Reihenfolge von jetzt, was andere ABs inzwischen beansprucht haben, geht vor; die Materialprüfung zeigt dann, was fehlt.

**Sichtbar beim Bauteil und im Lager:** Was bestätigte ABs reservieren, steht nicht nur im Abschnitt **Material** der AB. Im Bauteil zeigt der Reiter **Varianten** unter „Verfügbar“ je Variante **reserviert** und **frei** (verfügbarer Bestand minus offene Reservierungen; rot, wenn mehr reserviert ist, als da ist) und darunter die ABs mit Nummer (Link), Kunde und Stückzahl. In der Bauteilliste steht unter dem Bestand „reserviert …“, im Lager (Inhalt einer Kiste, Fach-Fenster) unter der Menge eines Platzes „reserviert … · frei …“ für die ganze Variante (alle Plätze), die ABs im Tooltip. Wer das Recht `einstellungen` nicht hat, sieht nur die Stückzahlen, keine AB und keinen Kunden; auch der KI-Chat im Kamera-Fenster bekommt nur die Stückzahlen.

**Entnahme aus reserviertem Material:** Eine Entnahme (Ausbuchen, `book_stock`), die mehr nimmt als frei ist, ist erlaubt – ElagER warnt nur: Der Dialog **Ausbuchen** zeigt vor dem Buchen „Nur … frei: der Rest ist für Auftragsbestätigungen reserviert (…)“, nach dem Buchen meldet ElagER „Entnahme aus reserviertem Material (frei jetzt …): reserviert für AB2026-0003 (Kunde): 5 Stück“. Eine Entnahme für das Projekt einer AB verbraucht deren Reservierung und wird für diese AB nicht gewarnt. Ebenso bestätigt der Knopf **Bestätigen** (und MCP `confirm_customer_ab`) eine AB, deren Material nicht reicht, und meldet „Material nicht gedeckt: … fehlt … (reserviert für AB…)“ mit den früher bestätigten ABs, die den Bestand halten.

**Fehlendes bestellen** setzt die fehlenden Teile auf die Bestellliste (günstigstes Lieferantenangebot, Packungen aufgerundet, Projekt der AB, Bemerkung „für Auftragsbestätigung AB…“) – nur auf Knopfdruck und nach Rückfrage, nicht für eine berechnete oder stornierte AB.

## Rechnung aus der Auftragsbestätigung

**Rechnung erstellen** legt einen Rechnungsentwurf mit Kundenanschrift, Projekt und allen Positionen der AB an und öffnet ihn; zwei gleichzeitige Klicks ergeben eine Rechnung. Die Rechnung trägt „Bezug: Auftragsbestätigung AB…“ (und „Bezug: Angebot AN…“, wenn die AB aus einem Angebot stammt). Die AB wird **berechnet**, ihr Material frei. Eine zweite Rechnung verlangt einen eigenen Haken – ebenso, wenn das Angebot der AB schon direkt (oder über eine andere AB) in Rechnung gestellt wurde; umgekehrt fragt **Rechnung erstellen** im Angebot nach, wenn es schon über eine AB berechnet ist.

**Anzahlung:** Nennt die AB eine Anzahlung, ist **Anzahlung abziehen** voreingestellt: Die Rechnung bekommt eine Minusposition „abzüglich Anzahlung laut Auftragsbestätigung AB…“ über den Bruttobetrag der Anzahlung – bei Regelbesteuerung je Steuersatz anteilig aufgeteilt (netto = brutto / (1 + Satz), Rundung auf den Cent). Ohne den Haken bleibt die Anzahlung unberücksichtigt, und ElagER warnt. Das ist eine **Übergangslösung**, bis es eine echte Anzahlungsrechnung (§ 14 Abs. 5 UStG) gibt – Beträge und Steuer vor dem Ausstellen prüfen, die Behandlung klärt der Steuerberater.

## Stornieren

**Stornieren** (mit optionalem Grund) beendet eine bestätigte AB endgültig und gibt das Material frei; die Nummer bleibt vergeben. Solange eine gültige Rechnung aus der AB besteht, geht das nicht (erst die Rechnung stornieren bzw. den Entwurf löschen). Ein Entwurf wird nicht storniert, sondern gelöscht.

## Buchhaltung

Eine Auftragsbestätigung bucht nichts – weder im Journal noch im Lager; erst die Rechnung ist ein Buchungsbeleg. Sie **reserviert** aber ihr Material (siehe [Material](#material)): Der Bestand bleibt unverändert, die Reservierung ist beim Bauteil und im Lager als „reserviert“ und „frei“ zu sehen.

## Projekt

Im Projekt zeigt der Reiter **Auftragsbestätigungen** (mit dem Recht `einstellungen`) alle ABs des Projekts mit Status, Liefertermin, Bruttobetrag und Rechnung. Auch die Liste unter Verkauf zeigt für alle ABs den Bruttobetrag, bei Entwürfen nach den heutigen Positionen.

## KI (MCP)

`list_customer_abs`, `get_customer_ab` (mit `mail: true` der Versandvorschlag), `customer_ab_pdf`, `customer_ab_material`, `create_customer_ab`, `update_customer_ab_draft`, `offer_to_customer_ab`, `confirm_customer_ab`, `send_customer_ab_email`, `customer_ab_to_invoice`, `cancel_customer_ab` und `customer_ab_order_missing`. `get_part` und `box_contents` zeigen je Variante `ab_reserviert`, `ab_frei` und `ab_auftraege`; `book_stock` und `confirm_customer_ab` geben `warnung` zurück, wenn reserviertes Material entnommen wird bzw. Material fehlt. Bestätigen, Senden, Rechnung, Storno, Bestellen und die AB aus dem Angebot verlangen `confirm: true` nach ausdrücklicher Zustimmung. Siehe [KI und MCP]({{< relref "ki-mcp.md" >}}).

## REST

`GET/POST /api/sales/customer-abs` (Filter `status`, `adr_id`, `projekt_id`, `angebot_id`, `q`), `GET/PUT /api/sales/customer-abs/settings`, `GET/PUT/DELETE /api/sales/customer-abs/{id}`, `POST …/{id}/confirm` (`confirm: true`), `POST …/{id}/cancel` (`confirm: true`, `grund`), `POST …/{id}/invoice` (`confirm: true`, `erneut`, `anzahlung_abziehen`), `GET …/{id}/preview`, `GET …/{id}/pdf`, `GET …/{id}/mail`, `POST …/{id}/send` (`confirm: true`, für einen Entwurf `bestaetigen: true`), `GET …/{id}/material`, `POST …/{id}/reserve` und `…/{id}/release` (`confirm: true`), `POST …/{id}/order-missing` (`confirm: true`, `varianten`), `POST /api/sales/offers/{id}/customer-ab` (`confirm: true`, `erneut`, `trotz_ersetzt`). Die Antwort von `…/confirm` trägt `warnung`, wenn Material fehlt.

Reservierungen je Variante: `GET /api/stock/reservations?variant_id=` (`bestand`, `reserviert`, `frei`, `auftraege` mit `kundenab_id`, `nummer`, `kunde`, `projekt_id`, `menge`; `null`, wenn nichts reserviert ist). `GET /api/parts/{id}` (Varianten) und `GET /api/boxes/{id}/contents` tragen `ab_reserviert`, `ab_frei` und `ab_auftraege`, sobald etwas reserviert ist (ohne das Recht `einstellungen` nur mit `menge`); `GET /api/parts` trägt `ab_reserviert` (Summe über die Varianten). `POST /api/stock/book` liefert bei einer Entnahme aus reserviertem Material `warnung`.
