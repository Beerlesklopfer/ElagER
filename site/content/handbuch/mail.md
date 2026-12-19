---
title: "Mail"
linkTitle: "Mail"
weight: 38
kurz: "Die Mail-App nach dem Vorbild von Evolution: Ordner aller IMAP-Konten, Nachrichtenliste, Vorschau, Schreiben und Antworten, Verschieben und Papierkorb, Absender als ElagER-Adresse, Zuordnung zu Projekt, Rechnung oder Bestellung, Anhang als Datenblatt."
description: "Die Mail-App von ElagER: Ordnerbaum je Mailkonto mit ungelesenen Nachrichten, Liste und Vorschau wie in GNOME Evolution, Suche im Ordner per IMAP, HTML-Mails bereinigt und ohne Skripte, externe Bilder erst auf Klick, Schreiben, Antworten, Weiterleiten, Entwürfe, Papierkorb, Recht mail und MCP-Werkzeuge."
---

Der Reiter **Mail** (Adresse `#/mail`) ist ein Mailprogramm im Browser, aufgebaut wie GNOME Evolution: links die Ordner aller Mailkonten, in der Mitte die Nachrichtenliste, darunter die Vorschau. Er erscheint nur mit dem Recht **`mail`**; wer es hat, darf **alle** Mailkonten lesen und aus allen senden.

## Voraussetzungen

- Ein **Mailkonto mit IMAP** unter **Einstellungen → Mail** (Kapitel [Betrieb und Adressen]({{< relref "firmendaten.md" >}})). Konten ohne IMAP-Server können nur senden; im Ordnerbaum erscheinen sie nicht, beim Schreiben stehen sie als Absender zur Wahl.
- Das **Passwort** steht wie immer nur im Abschnitt `[Mail.<Kurzname>]` der `elager.ini` auf dem Server, nie in der Datenbank, in der Oberfläche oder bei der KI. `Server=` im Abschnitt muss zum Server des Kontos passen, sonst verweigert ElagER die Verbindung.
- Das Recht **`mail`**. Die Rolle **admin** bekommt es mit der Erweiterung **v34** einmalig dazu; andere Rollen unter **Einstellungen → Benutzer**. Ohne Anmeldung (dieser Rechner, Token) gilt es wie die anderen Rechte als vorhanden; ein im Netzwerk **ohne** `--token` offener Server sperrt die Mail-App ganz.

## Lesen

| Bereich | Inhalt |
|---|---|
| **Ordner** (links) | je Konto ein aufklappbarer Baum, Unterordner eingerückt, Zahl der ungelesenen Nachrichten. Ordner mit besonderer Rolle (Posteingang, Gesendet, Entwürfe, Papierkorb, Spam, Archiv) erkennt ElagER an der IMAP-Kennung (`\Sent`, `\Trash` …), sonst an üblichen Namen (`Sent`, `Gesendet`, `Trash`, `Papierkorb` …), und zeigt sie oben. Namen mit Umlauten (modifiziertes UTF-7) werden richtig angezeigt. |
| **Liste** (Mitte) | Datum, Absender (in „Gesendet“ und „Entwürfe“ der Empfänger), Betreff, Zeichen für markiert ⚑, Anhang 📎, beantwortet ↩, weitergeleitet ↪; ungelesene fett. Ein Klick auf eine Spaltenüberschrift sortiert. ElagER lädt 100 Nachrichten (nur die Kopfzeilen), **Ältere laden** holt die nächsten. Alle zwei Minuten schaut ElagER nach neuen Nachrichten. |
| **Vorschau** | Betreff, Von, An, Cc, Datum, die Anhänge, der Text. Der Knopf rechts oben in der Werkzeugleiste stellt die Vorschau **rechts** neben die Liste statt darunter (der Browser merkt sich das). |

**Suche:** Das Suchfeld sucht im gewählten Ordner auf dem Mailserver (IMAP `SEARCH`) – in Absender, Betreff, Text oder allem. Enter startet, Escape hebt die Suche auf.

**Öffnen** einer Nachricht markiert sie als gelesen. **Herunterladen** speichert einen Anhang (immer als Download, nie im Browser geöffnet); **Quelltext (.eml)** die ganze Nachricht.

### HTML-Mails und Bilder

HTML-Mails bereinigt der Server, bevor der Browser sie sieht: Skripte, Formulare, Ereignis-Attribute (`onclick`, `onerror` …), `iframe`, `object`, `embed`, externe Stylesheets und `javascript:`-Adressen fallen weg. Die Nachricht steht in einem abgeschotteten Rahmen (`sandbox` ohne Skripte, eigene Content-Security-Policy) und erreicht ElagER nicht. **Externe Bilder** sind gesperrt – sie würden dem Absender verraten, dass die Mail gelesen wurde. Ein gelber Balken nennt ihre Zahl; **Bilder laden** zeigt sie für diese eine Nachricht. In die Mail eingebettete Bilder (`cid:`) zeigt ElagER immer. **Nur Text** zeigt statt HTML den Textteil (der Browser merkt sich die Wahl).

## Schreiben, Antworten, Weiterleiten

**Neue Mail**, **Antworten**, **Allen antworten** und **Weiterleiten** öffnen das Schreibfenster:

- **Von:** das Mailkonto, über das gesendet wird. Eine neue Mail beginnt mit dem Konto, das der Server vorgibt: dem eigenen persönlichen Postfach, wenn es eines gibt (ohne Anmeldung das des Benutzers unter `[Mail] KiBenutzer`), sonst dem Standardkonto; Antworten und Weiterleitungen mit dem Konto des Ordners. Das persönliche Postfach eines anderen Benutzers erscheint nicht (siehe [Firmendaten: Mailkonten]({{< relref "firmendaten.md#mailkonten-einstellungen--mail" >}})).
- **An, Cc, Bcc:** mehrere Adressen mit Komma. Ab zwei Buchstaben schlägt ElagER Adressen aus den **ElagER-Adressen** und ihren E-Mail-Listen vor (Pfeiltasten, Enter).
- **Text:** reiner Text. Eine Antwort zitiert die Nachricht mit `>`, setzt `AW:` vor den Betreff und die Kopfzeilen `In-Reply-To` und `References`, damit Mailprogramme den Verlauf erkennen. „Allen antworten“ nimmt alle Empfänger außer der eigenen Adresse.
- **Weiterleiten:** `WG:` und der Text der Nachricht; ihre Anhänge sind angehakt und gehen mit. **Ganze Nachricht als Anhang weiterleiten** hängt stattdessen die Original-Mail als `.eml` an.
- **Datei anhängen …:** zusammen bis 20 MB.
- **Senden** (Strg+Enter) geht über die SMTP-Einstellungen des Kontos, wie der Rechnungsversand. Danach legt ElagER im Hintergrund eine Kopie in den Ordner **Gesendet** (den unter Einstellungen → Mail eingetragenen, sonst den Ordner mit der Rolle „Gesendet“) und markiert das Original als beantwortet oder weitergeleitet.
- **Fußzeile:** Die [Mail-Fußzeile der Organisation]({{< relref "firmendaten.md#mail-fußzeile-der-organisation" >}}) mit Ihren Kontaktdaten steht im Text einer neuen Mail, Antwort oder Weiterleitung schon da – nach der Zeile `-- `, bei Antworten über dem Zitat. Sie gilt für alle Konten gleich. Ein Entwurf behält seinen Text; fehlt die Fußzeile beim Senden oder Speichern als Entwurf, setzt der Server sie ein – ans Ende, bei Antworten und Weiterleitungen über das Zitat –, nie doppelt. Eine eigene Trennzeile (`-- ` oder `--`) über dem Zitat lässt er stehen; die Signatur im zitierten Original zählt nicht.
- **Als Entwurf speichern** legt die Mail in den Ordner **Entwürfe** (fehlt er, legt ElagER ihn an). Dort öffnet **Entwurf bearbeiten** sie wieder; nach dem Senden verschwindet der Entwurf.
- **Entwürfe von Rechnungen, Angeboten und Bestellungen:** Der Versanddialog eines Belegs kann die Mail mit PDF als Entwurf ablegen (siehe [Rechnungen]({{< relref "rechnungen.md" >}})). Sendet man so einen Entwurf hier, trägt ElagER den Versand am Beleg ein, wie beim Senden aus dem Dialog, und legt die Kopie auch in den Projektordner. Die interne Kopfzeile `X-ElageR-Beleg` des Entwurfs geht nicht mit hinaus. Eingetragen wird nur, wenn der Entwurf über dasselbe Konto gesendet wird, über das er abgelegt wurde, wenn das PDF des Belegs unverändert angehängt ist und wenn der Benutzer das Recht des Belegs hat (Rechnungen und Angebote: das Recht des Verkaufs, Bestellungen: „Bestellungen“); sonst geht die Mail trotzdem hinaus, mit einem Hinweis, dass sie nicht am Beleg eingetragen wurde. Jeder Entwurf wird höchstens einmal eingetragen. Wird er als Anhang weitergeleitet, entfernt ElagER Kopfzeile und Bcc aus der angehängten Nachricht.

## Verschieben, Löschen, Markieren

- **Verschieben:** Nachrichten mit der Maus auf einen Ordner desselben Kontos ziehen oder **Verschieben nach …** wählen. Mehrere Nachrichten wählt Strg+Klick oder Umschalt+Klick.
- **Löschen** (Entf) verschiebt in den **Papierkorb** (Ordner mit der Rolle `\Trash`, sonst `Trash`/`Papierkorb`). Gibt es keinen, legt ElagER ihn an (siehe [Fehlende Sonderordner](#fehlende-sonderordner)); nie wird stattdessen endgültig gelöscht.
- **Endgültig löschen** gibt es nur **im Papierkorb** und nur nach einer Rückfrage; der Server-Log hält fest, wer wie viele Nachrichten gelöscht hat.
- Kann der Mailserver kein **UIDPLUS**, löscht ElagER nie selbst endgültig: Verschieben (ohne MOVE) und das Ersetzen eines Entwurfs markieren die alte Nachricht nur als gelöscht, ElagER blendet sie aus; endgültig löschen im Papierkorb wird dann abgelehnt.
- Hat sich ein Ordner auf dem Server geändert, seit ElagER ihn angezeigt hat (andere UIDVALIDITY), lehnt ElagER Verschieben, Markieren und Löschen ab und lädt den Ordner neu.
- **Gelesen/Ungelesen** (Strg+K) und **Markieren** schalten die Kennzeichen um.

| Taste | Wirkung |
|---|---|
| Entf | Löschen (in den Papierkorb; im Papierkorb mit Rückfrage endgültig) |
| Strg+R | Antworten |
| Strg+Umschalt+R | Allen antworten |
| Strg+F | Weiterleiten (wie in Evolution) |
| Strg+N | Neue Mail |
| Strg+Umschalt+F oder `/` | ins Suchfeld |
| Strg+K | Gelesen/Ungelesen |
| ↑ ↓ | vorige/nächste Nachricht |

### Fehlende Sonderordner

Manche Server führen Entwürfe, Papierkorb oder Gesendet nur als Rolle, ohne den Ordner anzulegen (Dovecot mit `special_use` ohne `auto`). ElagER legt einen fehlenden Ordner **beim ersten Bedarf** selbst an: **Entwürfe** beim Speichern eines Entwurfs, **Papierkorb** beim Löschen, **Gesendet** bei der Kopie nach dem Senden – auch der in den Einstellungen eingetragene Ordner „Gesendet“ eines Kontos.

- Der neue Ordner heißt `Drafts`, `Trash` bzw. `Sent`; liegen auf dem Server alle Ordner unter `INBOX.` (oder `INBOX/`), dann dort, z. B. `INBOX.Drafts`. Kann der Server die Rolle beim Anlegen setzen (`CREATE-SPECIAL-USE`), bekommt der Ordner `\Drafts`, `\Trash` bzw. `\Sent`. Danach wird er abonniert und erscheint im Ordnerbaum.
- Gibt es schon einen Ordner mit üblichem Namen ohne Rolle (`Entwürfe`, `Papierkorb`, `Gesendet` …), nimmt ElagER diesen. Vorhandene Ordner werden nie umbenannt oder gelöscht.
- Lehnt der Server das Anlegen ab, meldet ElagER den Ordnernamen und die Antwort des Servers; die Mail wird dann weder gespeichert noch verschoben.
- **Mehrere Ordner mit derselben Rolle** (Dovecot markiert z. B. `Sent` und `Sent Messages` beide als `\Sent`): Nur einer heißt im Baum „Gesendet“ – der in den Einstellungen eingetragene Ordner Gesendet des Kontos, sonst der mit dem üblichen Namen (`Sent`, `Drafts`, `Trash`), sonst der alphabetisch erste. Die anderen erscheinen unter ihrem echten Namen. In denselben Ordner legt ElagER auch ab.
- Der **Verbindungstest (IMAP)** in Einstellungen → Mail nennt die fehlenden Sonderordner.
- Alternativ legt Dovecot die Ordner selbst an, wenn sie in der Konfiguration `auto = subscribe` (oder `auto = create`) tragen, z. B. `mailbox Drafts { special_use = \Drafts; auto = subscribe }`.

## Verknüpfungen mit ElagER

- **Absender:** Ist die Absenderadresse bei einer ElagER-Adresse eingetragen (E-Mail, E-Mail 2 oder die E-Mail-Liste der Adresse), steht neben ihr ein Verweis auf die Adresse mit ihrer Rolle (Kunde, Lieferant, Hersteller).
- **Zuordnen:** eine Mail einem **Projekt**, einer **Rechnung** oder einer **Bestellung** zuordnen. ElagER speichert die Zuordnung in der Tabelle `elager_mail_link` (Erweiterung v34) über die **Message-ID** der Mail, dazu Konto, Ordner, UID und UIDVALIDITY, Betreff, Absender und Datum. Die Mail selbst bleibt auf dem Mailserver. Die Vorschau zeigt die Zuordnungen; × entfernt eine.
- **Als Datenblatt übernehmen** (mit dem Recht `teile`): einen Anhang als Datenblatt eines Bauteils speichern – die Datei kommt in die Datenbank wie beim Hochladen im Bauteil.
- **Auftragsbestätigungen** von Lieferanten holt ElagER mit dem Abruf der Eingangsrechnungen aus dem Konto mit Zweck „Bestellungen“ (sonst „Eingangsrechnungen“) und schlägt Änderungen an den Bestellpositionen vor; die Mails bleiben liegen (siehe [Auftragsbestätigungen abholen]({{< relref "lager.md#auftragsbestätigungen-abholen" >}})).
- **Als Eingangsbeleg übernehmen** (PDF- und XML-Anhänge, Recht `einstellungen`) erfasst den Anhang als Eingangsbeleg mit Status neu, vorbefüllt aus der E-Rechnung; gebucht wird erst bei der Freigabe (siehe [Rechnungen: Eingangsbelege]({{< relref "rechnungen.md#eingangsbelege-ausgaben" >}})).

## KI (MCP)

Vier Werkzeuge, nur für Sitzungen, die die Mail-App nutzen dürfen (siehe Voraussetzungen; nennt ein MCP-Client mit `--user` einen Benutzer, braucht dieser das Recht `mail`):

- `mail_folders` – ohne `account` die Konten, mit `account` (ID oder Kurzname) den Ordnerbaum,
- `mail_list` – Nachrichten eines Ordners, seitenweise (`before_uid`), mit Suche (`query`, `field`),
- `mail_read` – Kopfzeilen und **nur den Text** einer Nachricht; Anhänge werden aufgelistet, ihr Inhalt geht nie an die KI,
- `mail_send` – sendet eine echte Mail (auch als Antwort mit `reply_to_uid`), als zerstörend gekennzeichnet und nur mit `confirm: true` nach ausdrücklicher Zustimmung.

Der KI-Chat in der Oberfläche bekommt keine Mail-Werkzeuge.
