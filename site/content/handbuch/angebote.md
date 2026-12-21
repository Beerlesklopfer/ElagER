---
title: "Verkauf: Angebote"
linkTitle: "Verkauf: Angebote"
weight: 37
kurz: "Angebot als Entwurf anlegen (frei oder aus einem Projekt), Vorschau, abschließen mit Nummer AN…, per E-Mail senden, angenommen oder abgelehnt setzen, neue Fassung, Rechnung aus dem Angebot."
description: "Angebote mit ElagER: Entwurf, PDF-Vorschau im Dialog, Abschließen mit Angebotsnummer und gültig-bis-Datum, Versand per E-Mail mit Vorlage, Status angenommen/abgelehnt/abgelaufen, Fassungen AN…-2, Rechnungsentwurf aus dem Angebot. Gespeichert in EleLas Tabellen kosten/kostenpos."
---

Im Reiter **Verkauf** steht neben **Rechnungen** der Bereich **Angebote** (Adresse `#/sales/offers`). Er braucht dasselbe Recht wie Rechnungen (`einstellungen`); eine nur lesend geöffnete Datenbank zeigt die Angebote, ändert aber nichts.

Ein Angebot durchläuft diese Zustände:

| Zustand | was geht |
|---|---|
| **Entwurf** | alles ändern, Vorschau ansehen, löschen, abschließen, per E-Mail senden (schließt ab) |
| **offen** | Nummer und PDF sind endgültig; per E-Mail senden, angenommen oder abgelehnt setzen, neue Fassung, Rechnung erstellen |
| **abgelaufen** | wie offen; ergibt sich allein aus dem Datum „gültig bis“, ElagER speichert ihn nicht |
| **angenommen** / **abgelehnt** | wieder auf offen setzen, neue Fassung; aus einem angenommenen Angebot eine Rechnung erstellen |

Die Liste zeigt Nummer und Betreff, Datum und „gültig bis“, Kunde, Betrag (bei Entwürfen netto) und Status. Die Reiter darüber filtern: Alle, Entwurf, offen, abgelaufen, angenommen, abgelehnt; das Suchfeld sucht in Nummer, Betreff und Kunde. Ersetzte Fassungen sind blasser dargestellt.

## Vor dem ersten Angebot

Es gelten dieselben Voraussetzungen wie für Rechnungen. Angebote sendet das Mailkonto mit Zweck **Angebote** (Einstellungen → Mail), ohne ein solches das mit Zweck **Rechnungsversand**, sonst das Standardkonto, sonst `[Mail]` der `elager.ini` (siehe [Mailkonten]({{< relref "firmendaten.md" >}})). Weiter gilt (siehe [Verkauf: Rechnungen]({{< relref "rechnungen.md#vor-der-ersten-rechnung" >}})): Betriebsdaten, Schrift, Rechnungsordner und – für den Versand – der E-Mail-Versand. Kunden brauchen den Haken **Kunde**. Für den Versand die E-Mail-Adressen der Adresse mit Zweck **Angebote** eintragen; ohne sie nimmt ElagER die Adressen mit Zweck „Allgemein“, dann die E-Mail der Adresse.

Unter **Einstellungen → Betrieb → Angebote** stehen die Vorgaben:

- **Gültigkeit in Tagen** (Standard 30): „gültig bis“ = Tag des Abschließens + diese Tage, wenn im Entwurf kein Datum steht.
- **Einleitungssatz** und **Schlusstext** vor und nach den Positionen.
- **E-Mail-Betreff und -Text** mit Platzhaltern in doppelten geschweiften Klammern: `{{anrede}}`, `{{nummer}}`, `{{bezeichnung}}`, `{{datum}}`, `{{gueltig_bis}}`, `{{betrag}}`, `{{netto}}`, `{{kunde}}`, `{{kundennummer}}`, `{{projekt}}`, `{{fassung}}`, `{{firma}}`.

Leere Felder nehmen den grau gezeigten Standard.

## Schritt 1: Entwurf anlegen

**Neues Angebot** fragt nach Kunde und optional einem Projekt. Mit Projekt gibt es wie bei Rechnungen drei Arten, die Positionen zu übernehmen: **Gerät** (eine Position mit Name und Verkaufspreis des Projekts), **Stückliste** (eine Position je Stücklistenzeile) oder **keine** (nur der Kunde des Projekts). Ohne Projekt beginnt das Angebot leer.

Im Entwurf ist alles änderbar: Betreff, Kundenanschrift (nur für dieses Angebot), „gültig bis“, Projekt, Einleitung und Schlusstext, die Positionen (Menge, Einheit, Einzelpreis netto, bei Regelbesteuerung der Steuersatz). Preise sind immer netto; brutto rechnet ElagER. Für Kleinunternehmer nach § 19 UStG steht der Hinweis wie auf der Rechnung im PDF.

**PDF-Vorschau** öffnet das PDF im Dialog, mit dem Wasserzeichen ENTWURF. Der Dialog hat einen Knopf zum Herunterladen.

## Schritt 2: Abschließen

**Abschließen** zeigt Kunde, Gültigkeit, Positionen und Betrag, dazu die Vorschau. Nach dem Haken vergibt ElagER die Nummer `AN<Jahr>-<nnnn>` aus einem eigenen Nummernkreis, setzt Datum und „gültig bis“ und legt das PDF unter `angebote/<Jahr>/<Nummer>.pdf` im Rechnungsordner ab (mit SHA-256-Prüfsumme). Danach ist das Angebot gesperrt – auch für direktes SQL. Der angemeldete Benutzer wird als **Sachbearbeiter** festgehalten und steht im PDF als „Ihr Ansprechpartner: …“ (ab Erweiterung v45, siehe [Rechnungen: Sachbearbeiter]({{< relref "rechnungen.md#sachbearbeiter" >}})).

Das PDF hat das Layout der Rechnung (DIN 5008 Form B, gleiche Schrift), Titel „Angebot“ und den Satz „Dieses Angebot gilt bis zum …“. Eine E-Rechnung (ZUGFeRD-XML) hängt an Angeboten nicht.

## Schritt 3: Per E-Mail senden

**Per E-Mail senden** zeigt Empfänger, BCC an mich (die Adresse des sendenden Mailkontos, sonst die E-Mail des Betriebs), Betreff und Text aus der Vorlage und den Anhang (**Ansehen** öffnet ihn im Dialog). Erst nach dem Haken „geprüft“ sendet ElagER. Ist das Angebot noch ein Entwurf, schließt das Senden es zuerst ab – erst nachdem Empfänger, BCC, Betreff und Text geprüft sind; ein Fehler darin lässt den Entwurf unverändert. Jeder Versuch steht im Versandprotokoll unter dem Angebot, auch fehlgeschlagene. Erneutes Senden verlangt einen eigenen Haken.

## Angenommen, abgelehnt, abgelaufen

Antwortet der Kunde, setzt **Angenommen** oder **Abgelehnt** den Status (mit Datum). **Wieder offen** nimmt das zurück. Ein offenes Angebot nach seinem „gültig bis“ erscheint als **abgelaufen**.

## Neue Fassung

Ein abgeschlossenes Angebot wird nie geändert. **Neue Fassung** legt einen Entwurf mit allen Angaben und Positionen an; abgeschlossen bekommt er die Nummer der ersten Fassung mit Zähler, z. B. `AN2026-0001-2`. Die alte Fassung bleibt unverändert sichtbar, mit dem Hinweis „Ersetzt durch …“; das PDF der neuen Fassung nennt die ersetzte. Ist die neue Fassung abgeschlossen, fragt ElagER nach, bevor die alte versendet, angenommen oder zur Rechnung wird (REST: `trotz_ersetzt: true`).

## Rechnung aus dem Angebot

**Rechnung erstellen** legt einen Rechnungsentwurf mit der Kundenanschrift des Angebots, seinem Projekt und allen Positionen an und öffnet ihn. Das geschieht in einem Schritt mit gesperrtem Angebot: Zwei gleichzeitige Klicks ergeben eine Rechnung. Die Rechnung trägt den Bezug „Bezug: Angebot AN…“ (in der Ansicht als Verweis, im PDF unter dem Projekt). Ein offenes Angebot gilt danach als angenommen. Eine zweite Rechnung aus demselben Angebot verlangt einen eigenen Haken.

## Auftragsbestätigung aus dem Angebot

**Auftragsbestätigung erstellen** legt aus einem abgeschlossenen Angebot einen Entwurf der Auftragsbestätigung an den Kunden an – mit Kunde, Projekt, Positionen, Preisen und Texten. Abweichungen gegenüber dem Angebot markiert ElagER auf der Auftragsbestätigung; mit ihrem Bestätigen gilt ein offenes Angebot als angenommen. Siehe [Verkauf: Auftragsbestätigungen]({{< relref "auftragsbestaetigungen.md" >}}).

## EleLa

Angebote liegen in EleLas Tabellen `kosten` (Kopf) und `kostenpos` (Positionen), sodass EleLa sie sieht. ElagER schreibt dort Bezeichnung, Adresse, Projekt, Angebots- und Gültigkeitsdatum, Gesamtpreis netto und je Position Nummer, Bezeichnung, Beschreibung, Menge, Einzel- und Gesamtpreis. Status, Nummer, Fassung, Texte, Steuersätze und das Versandprotokoll stehen in den Erweiterungstabellen `elager_angebot*`. Der Betreff eines Entwurfs ist `kosten.Bezeichnung` (in EleLa geändert, sieht ElagER das); beim Abschließen hält ElagER ihn fest, danach ändert EleLa ihn nicht mehr. Löscht EleLa den `kosten`-Satz oder markiert ihn als gelöscht, bleibt ein abgeschlossenes Angebot unverändert sichtbar; ein Entwurf bleibt sichtbar und löschbar, lässt sich aber nicht abschließen, bis EleLa ihn wiederherstellt. Positionen und Beträge liest ElagER aus seinen eigenen Tabellen; ändert jemand sie in EleLa, übernimmt ElagER das nicht. EleLas Spalten `Status`, `Auftrag`, `Rabatt` und `Art` lässt ElagER unberührt.

## KI (MCP)

`list_offers`, `get_offer`, `offer_pdf`, `create_offer`, `update_offer_draft`, `set_offer_status`, `offer_to_invoice` und `send_offer_email`. Versand, Rechnung aus dem Angebot und das Abschließen über `set_offer_status` verlangen `confirm: true` nach ausdrücklicher Zustimmung. Siehe [KI und MCP]({{< relref "ki-mcp.md" >}}).

## REST

`GET/POST /api/sales/offers`, `GET/PUT /api/sales/offers/settings`, `GET/PUT/DELETE /api/sales/offers/{id}`, `POST …/{id}/finalize` (`confirm: true`), `POST …/{id}/status`, `POST …/{id}/version`, `POST …/{id}/invoice` (`confirm: true`), `GET …/{id}/preview`, `GET …/{id}/pdf`, `GET …/{id}/mail`, `POST …/{id}/send` (`confirm: true`). Beispiel: `https://elager.example.org/api/sales/offers?status=offen`.
