---
title: "Betrieb und Adressen einrichten"
linkTitle: "Betrieb und Adressen"
weight: 35
kurz: "Einstellungen → Betrieb: Firmendaten mit Versionen, Kleinunternehmer, Logo, Bankkonten, Einleitungstexte, E-Mail-Versand und E-Mail-Vorlagen. Einstellungen → Kontenrahmen: Konten, Zuordnung der Buchungsfälle, Abgleich, CSV. Einstellungen → Mail: Mailkonten mit Zweck. Adressen als Kunde oder Lieferant mit E-Mail-Adressen je Zweck."
description: "Den eigenen Betrieb in ElagER einrichten: Firmendaten, Gültig-ab-Versionen, Kleinunternehmer (§ 19 UStG), Bankkonten, Logo, Einleitungstexte, E-Mail-Versand ([Mail], lokales Relay, Mailkonten mit Zweck unter Einstellungen → Mail, Passwörter nur in der elager.ini), E-Mail-Vorlagen mit Platzhaltern, Kontenrahmen-Verwaltung und Kontenzuordnung, Prüfziffern; Adressen mit Kunde/Lieferant und E-Mail-Adressen je Zweck."
---

Seit Version 0.4 stellt ElagER Rechnungen aus und schickt Bestellungen per E-Mail an Lieferanten. Beides braucht zuerst zwei Dinge: die Angaben zum **eigenen Betrieb** unter **Einstellungen → Betrieb** und **Adressen**, die als Kunde oder Lieferant markiert sind und die richtigen E-Mail-Adressen tragen. Diese Seite geht beides in der Reihenfolge durch, in der man es einrichtet. Wie danach eine Rechnung entsteht, steht in [Verkauf: Rechnungen]({{< relref "rechnungen.md" >}}), die Bestellung per E-Mail in [Lager im Alltag]({{< relref "lager.md#bestellung-per-e-mail-an-den-lieferanten" >}}).

## Voraussetzungen

- **ElagER-Erweiterung:** Den Reiter **Betrieb** gibt es ab Erweiterung v24, die E-Mail-Adressen je Zweck ab v25, Ansprechpartner ab v26, Bestellbelege und ihre Vorlagen ab v27, Mailkonten (Einstellungen → Mail) ab v29. ElagER bringt v29 mit und hebt eine eingerichtete Erweiterung beim Start mit beschreibbarer Datenbank selbst an (siehe [Installation]({{< relref "installation.md#datenbank-und-erweiterung" >}})).
- **Rechte:** Lesen darf jeder. Ändern braucht das Recht `einstellungen`, ebenso der Reiter **Verkauf**. E-Mail-Adressen an einer Adresse pflegt, wer das Recht `teile` hat; Bankverbindungen von Adressen nur mit `einstellungen`.

## Schritt 1: Firmendaten

**Einstellungen → Betrieb** öffnen. Oben steht der Abschnitt **Betriebsdaten** mit diesen Feldern:

| Feld | wofür |
|---|---|
| Firmenname, Zusatz (z. B. Inhaber) | Briefkopf, Absenderzeile, E-Rechnung |
| Straße, PLZ, Ort, Land (ISO-Code, z. B. `DE`) | Anschrift auf Rechnungen; Lieferanschrift auf Bestellungen |
| Telefon, E-Mail, Website | Kopf und Fußzeile. Die **E-Mail** ist außerdem „BCC an mich“ beim Versand und der Absender, wenn in der `elager.ini` kein `[Mail] Absender` steht |
| Steuernummer, USt-IdNr. | eine von beiden ist Pflicht; die Steuernummer hat 10 bis 13 Ziffern, getrennt mit `/` (z. B. `12/345/67890`) |
| Kleinunternehmer (§ 19 UStG) | siehe Schritt 2 |
| Zahlungsziel (Tage) | Fälligkeit neuer Rechnungen; ohne Angabe 14 Tage |
| Stundensatz | Preis der Arbeitszeit in Rechnungen aus einem Projekt |
| Aufschlag auf Einkaufspreis (%) | Preis von Stücklistenpositionen ohne Verkaufspreis |
| Kontenrahmen | welcher Kontenrahmen der Kontenzuordnung gilt (siehe Schritt 8) |

Fehlt etwas, was jede Rechnung braucht, nennt der Reiter es oben: „Für Rechnungen fehlt noch: …“. Pflicht sind Firmenname, Straße, PLZ, Ort, Land und Steuernummer oder USt-IdNr.

**Versionen und Gültigkeit.** Die Firmendaten sind nach **Gültig ab** versioniert. Die Auswahl **Version** oben zeigt alle Versionen („ab 01.01.2027 · aktuell · gesperrt“). Eine Rechnung nimmt die Version, die an ihrem Datum gilt.

- Solange keine ausgestellte Rechnung eine Version nennt, lässt sie sich direkt ändern und speichern.
- Steht eine Version auf einer ausgestellten Rechnung, ist sie **gesperrt**: „Diese Version steht auf … ausgestellten Rechnung(en) und bleibt unverändert.“ Änderungen werden dann eine neue Version.
- Eine neue Version legt man im Abschnitt **Gültigkeit** an: Haken **Als neue Version speichern**, Datum unter **Neue Version gültig ab**, dann **Neue Version speichern**. Die bisherige Version bleibt erhalten. Gibt es an diesem Datum schon eine Version, fragt ElagER nach („Version vorhanden“); eine gesperrte wird nie überschrieben.

## Schritt 2: Kleinunternehmer oder Regelbesteuerung

Mit dem Haken **Kleinunternehmer (§ 19 UStG)** weisen Rechnungen keine Umsatzsteuer aus und tragen den Hinweis „Gemäß § 19 UStG wird keine Umsatzsteuer berechnet.“ Was das beim Ausstellen bedeutet (Grenzen, Warnungen), steht unter [Verkauf: Rechnungen]({{< relref "rechnungen.md#steuer-kleinunternehmer-oder-regelbesteuerung" >}}).

Wer zur Regelbesteuerung wechselt, speichert eine **neue Version ohne den Haken**, gültig ab dem Tag des Wechsels. Ältere Rechnungen behalten ihre Version.

## Schritt 3: Logo

Im Abschnitt **Logo**: **Logo wählen …** nimmt PNG, JPG oder SVG bis 2 MB. Das Logo gehört zu einer Version; eine neue Version übernimmt das Logo der vorigen. SVG-Dateien mit Skripten oder externen Verweisen lehnt ElagER ab. **Logo entfernen** nimmt es aus der gewählten Version.

## Schritt 4: Bankkonten

Die eigenen Konten stehen unter **Bankkonten**, unabhängig von den Versionen. **Neues Konto** fragt nach Name (z. B. „Geschäftskonto“), Bank, Kontoinhaber, IBAN, BIC, Reihenfolge, Gültig ab und Gültig bis sowie drei Haken:

- **auf Rechnung:** Das Konto steht auf den Rechnungen (und in der Fußzeile der Bestellungen).
- **Standard:** Das Standardkonto steht zuerst und ist das Zahlungskonto der E-Rechnung. Es gibt höchstens eines.
- **Aktiv:** Konten werden nie gelöscht, sondern deaktiviert. Inaktive Konten bleiben erhalten, werden aber nicht mehr verwendet.

Auf eine Rechnung kommen alle aktiven Konten mit „auf Rechnung“, die am Rechnungsdatum gültig sind. IBAN und BIC prüft ElagER beim Speichern (siehe [Prüfziffern](#prüfziffern-von-iban-und-ust-idnr)).

## Schritt 5: Einleitungstexte

Unter den Firmendaten stehen **Einleitung der Rechnung** und **Einleitung bei Storno und Gutschrift**. Leer gilt der grau angezeigte Standardtext („Vielen Dank für Ihren Auftrag. Wir berechnen Ihnen folgende Leistungen:“). Die Einleitung gehört zur Version wie die Firmendaten. Ein einzelner Entwurf kann im Feld **Einleitungssatz** einen eigenen Text bekommen.

## Schritt 6: E-Mail-Versand

Rechnungen, Zahlungserinnerungen und Bestellungen schickt der **Server** selbst per SMTP. Wer mehrere Absender braucht (etwa eine Adresse für Rechnungen und eine für Bestellungen), richtet [Mailkonten](#mailkonten-einstellungen--mail) ein; sie haben Vorrang. Der Abschnitt `[Mail]` der `elager.ini`, den diese Seite hier beschreibt, bleibt der **Rückfall** für jeden Zweck ohne Mailkonto, auch nach dem Update. Der Abschnitt **E-Mail-Versand** auf der Seite Betrieb zeigt, wie dieser Rückfall eingerichtet ist:

| Anzeige | Bedeutung |
|---|---|
| „Versand eingerichtet, Absender …“ | Versand über den SMTP-Server aus `[Mail] Server` |
| „Versand über das lokale Relay (localhost, Port 25), Absender …“ | kein `[Mail] Server`: die Mail geht an den Mailserver auf demselben Rechner |
| „E-Mail-Versand ist nicht eingerichtet: …“ | kein Absender bekannt oder ein Fehler in `[Mail]`; die Meldung nennt den Grund |

**Verbindung testen** (Recht `einstellungen`) meldet sich beim SMTP-Server an, ohne eine Mail zu senden; beim lokalen Relay prüft es nur Verbindung und EHLO. Der Knopf ist erst aktiv, wenn der Versand eingerichtet ist.

### Der einfachste Weg: lokales Relay

Läuft auf dem Server ein Mailserver, der Mails von `localhost` annimmt und weiterleitet, genügt eine **E-Mail** in den Firmendaten (Schritt 1). Fehlt in der `elager.ini` ein `[Mail] Server` (oder der ganze Abschnitt `[Mail]`), gibt ElagER die Mail an `localhost`, Port 25 ab, ohne TLS und ohne Anmeldung. Ein `Port` in `[Mail]` gilt auch hier; `Sicherheit` gilt nicht.

### Eigener SMTP-Server: Abschnitt `[Mail]`

Ein externer SMTP-Server steht nur in der `elager.ini` des Servers, nie in der Datenbank. ElagER liest den Abschnitt bei jedem Versand neu; ein Neustart ist nicht nötig.

```ini
[Mail]
Server=smtp.example.org
; starttls (Vorgabe, Port 587), tls (Port 465) oder none (Port 25)
Sicherheit=starttls
Port=587
Benutzer=rechnung@example.org
Passwort=…
; statt Passwort: PasswortDatei=/etc/elager/mail.pass  (root:elager, 0640)
Absender=Musterwerkstatt <rechnung@example.org>
Antwort_An=buero@example.org
```

| Schlüssel | Bedeutung |
|---|---|
| `Server` | SMTP-Server. Leer oder fehlend: lokales Relay auf `localhost` |
| `Port` | Port; ohne Angabe 587 bei `starttls`, 465 bei `tls`, 25 bei `none` und beim Relay |
| `Sicherheit` | `starttls` (Standard), `tls` oder `none` |
| `Benutzer`, `Passwort` | Anmeldung; nur zusammen und nur mit `starttls` oder `tls` (sonst ginge das Passwort im Klartext) |
| `PasswortDatei` | statt `Passwort`: Datei mit dem Passwort in der ersten Zeile |
| `Absender` | `adresse` oder `Name <adresse>`; ohne Angabe die E-Mail unter Einstellungen → Betrieb |
| `Antwort_An` | optional: Adresse für Antworten (`Reply-To`) |

Regeln, die ElagER prüft:

- `Benutzer`, `Passwort` oder `PasswortDatei` ohne `Server` lehnt ElagER ab: Das lokale Relay nimmt keine Anmeldung.
- Ohne `Absender` und ohne E-Mail in den Firmendaten ist der Versand nicht eingerichtet („Absender fehlt“).
- Das Passwort steht nie in der Datenbank und erscheint in keiner Antwort von Oberfläche, REST oder KI. Die Oberfläche erfährt nur, ob der Versand eingerichtet ist, und den Absender.
- Eine Mail hat höchstens 20 Empfänger (An und BCC zusammen) und höchstens 20 MB Anhänge.

**Wo man `[Mail]` bearbeitet.** Auf einem Einzelplatz unter **Einstellungen → ElageR.ini**. Auf einem Server hinter nginx lässt der Browser in der `elager.ini` nur KI-Server, Websuche und Shop-Zugänge ändern; `[Mail]` gehört dort in `sudoedit /etc/elager/elager.ini` (siehe [Installation]({{< relref "installation.md#konfiguration" >}})).

## Mailkonten (Einstellungen → Mail)

Ab Erweiterung v29 gibt es unter **Einstellungen → Mail** beliebig viele **Mailkonten**. Jedes Konto hat einen Absender, eine SMTP- und optional eine IMAP-Verbindung und einen oder mehrere **Zwecke**. Beispiel: `blacksmith@example.org` verschickt Rechnungen und Bestellungen, `rechnung@example.org` nimmt Eingangsrechnungen an.

| Feld | Bedeutung |
|---|---|
| Kurzname | Buchstaben, Ziffern, `-` und `_` (z. B. `blacksmith`); eindeutig, Groß-/Kleinschreibung zählt nicht. Benennt den Abschnitt `[Mail.<Kurzname>]` der `elager.ini` mit dem Passwort |
| Name | freie Bezeichnung |
| Absender-Adresse, Anzeigename | `From:` der Mails, z. B. `Musterwerkstatt <blacksmith@example.org>`; dieselbe Adresse bekommt „BCC an mich“ |
| SMTP: Server, Port, Verschlüsselung, Benutzer | wie `[Mail]`: ohne Server das lokale Relay (`localhost`, Port 25, ohne Anmeldung); Port leer: 587 bei STARTTLS, 465 bei TLS; Anmeldung nur mit STARTTLS oder TLS |
| IMAP: Server, Port, Verschlüsselung, Benutzer | Port leer: 993 bei TLS, 143 bei STARTTLS; unverschlüsselt geht nicht. Benutzer leer: der SMTP-Benutzer, sonst die Absender-Adresse |
| Ordner Gesendet, Ordner Eingang | optional, so wie der IMAP-Server sie nennt (z. B. `Sent`, `INBOX`); Umlaute sind erlaubt, ElagER übergibt sie dem Server als modifiziertes UTF-7 (z. B. `Entwürfe` als `Entw&APw-rfe`). Mit **Ordner Gesendet** legt ElagER nach jedem Versand im Hintergrund eine Kopie der Mail dort ab (als gelesen); der Versand wartet nicht darauf. Klappt das nicht, gilt die Mail trotzdem als versendet und der Server-Log nennt den Grund |
| Zwecke | Rechnungsversand, Angebote, Bestellungen, Eingangsrechnungen, Antworten, Projektordner, Allgemein (mehrere möglich) |
| Standard | höchstens ein Konto; sendet für jeden Zweck ohne eigenes Konto. Kein Konto wird von selbst Standard, auch nicht das erste |
| Aktiv | ein inaktives Konto wird nie verwendet |

**Persönliches Postfach (ab Erweiterung v45).** Ein Konto kann einem ElagER-Benutzer gehören: Feld **Persönliches Postfach von** im Kontodialog. Jeder Benutzer hat höchstens ein persönliches Postfach. Es dient **nur seinem Besitzer**: Es hat keine Zwecke, ist nie Standardkonto und wird nie für Projektordner, den Antwortabgleich, Eingangsrechnungen oder Auftragsbestätigungen genommen. Anlegen, ändern, löschen und testen darf ein persönliches Postfach nur, wer das Recht `benutzer` hat. Versendet der Besitzer ein Angebot, eine Rechnung, eine Zahlungserinnerung oder eine Bestellung, geht die Mail über sein Postfach, die Kopie in dessen Ordner Gesendet und – damit der Betrieb seine Kopie behält – als BCC an das Postfach des Zwecks (z. B. rechnung@; ohne ein solches an die E-Mail unter Betrieb). Diese BCC-Kopie erkennt der Abruf der Eingangsrechnungen als eigene Rechnung und legt keinen Eingangsbeleg an. Das Versandprotokoll nennt Konto und Benutzer. In der [Mail-App]({{< relref "mail.md" >}}) sieht und nutzt ein persönliches Postfach nur sein Besitzer.

Unter Einstellungen → Allgemein → **Mein Postfach** ändert der Besitzer den Anzeigenamen des Absenders, die Ordner und das **Passwort**. Absenderadresse, Server, Ports, Verschlüsselung und Anmeldename legt der Administrator fest, damit niemand unter einer fremden Adresse sendet. ElagER schreibt das Passwort in den Abschnitt `[Mail.<Kurzname>]` der `elager.ini` des Servers, zusammen mit den Zeilen `Server=`, `Port=` und `TLS=` des Kontos (die Bindung unten), und zeigt es nie wieder an. Dafür muss der ElagER-Dienst die `elager.ini` schreiben dürfen (das Paket stellt sie auf `root:elager` 0660, siehe [Installation]({{< relref "installation.md" >}})); sonst meldet ElagER „nicht beschreibbar“, und ein Administrator trägt das Passwort wie unten von Hand ein. Ändert der Administrator Server, Port oder Verschlüsselung, gilt das alte Passwort nicht mehr, bis der Besitzer es neu setzt. Solange das persönliche Postfach nicht senden kann (Passwort fehlt), geht die Mail wie ohne persönliches Postfach über das Konto des Zwecks; der Versanddialog sagt das.

**Die KI und Zugriffe ohne Anmeldung.** Die KI (MCP), der Token und dieser Rechner handeln in Mails nur im Namen des Benutzers, der in der `elager.ini` unter `[Mail] KiBenutzer` steht: dessen persönliches Postfach, dessen Kontaktdaten als Sachbearbeiter. Ohne Eintrag senden sie über die Postfächer des Betriebs und ohne Sachbearbeiter. Ein Benutzername, den ein Client mitschickt, zählt dafür nie. Die Mailwerkzeuge der KI und die Mail-App sehen dann nur die Konten des Betriebs und das Postfach dieses Benutzers.

**Welches Konto sendet.** Das aktive persönliche Postfach des handelnden Benutzers geht vor, wenn es senden kann. Ohne eines gilt: Rechnungen, Stornorechnungen und Zahlungserinnerungen nehmen das aktive Konto mit Zweck **Rechnungsversand**, Angebote das mit Zweck **Angebote**, ohne ein solches das mit Zweck **Rechnungsversand**, Bestellungen an Lieferanten das mit Zweck **Bestellungen** (bei mehreren: das Standardkonto, sonst das zuerst angelegte). Gibt es keins, sendet das **Standardkonto**; gibt es auch das nicht, gilt `[Mail]` der `elager.ini` wie bisher. Ist das gewählte Konto nicht vollständig eingerichtet (Passwort fehlt, `Server=` passt nicht, CA-Datei fehlt), lehnt ElagER den Versand mit einer Meldung ab, die Konto und `elager.ini`-Abschnitt nennt – es weicht nie stillschweigend auf `[Mail]` aus. Die Tabelle **Verwendung** oben auf der Seite zeigt das für jeden Zweck. Absender und „BCC an mich“ folgen dem gewählten Konto; im Versanddialog steht, von welcher Adresse die Mail geht. Die Mailordner je Projekt liegen im Konto mit Zweck **Projektordner** (siehe unten); aus dem Konto mit Zweck **Eingangsrechnungen** holt ElagER Lieferantenrechnungen per IMAP als Eingangsbelege ab (siehe [Rechnungen: Eingangsbelege]({{< relref "rechnungen.md#eingangsbelege-ausgaben" >}})).

### Passwörter nur in der `elager.ini`

Passwörter von Mailkonten stehen **nie in der Datenbank**. Oberfläche, REST-Schnittstelle und KI nehmen sie nicht an, auch nicht über den Reiter **ElageR.ini** der Einstellungen. Sie gehören direkt in die `elager.ini` des Servers, ein Abschnitt je Konto:

```ini
[Mail.blacksmith]
Server=mail.example.org
Port=587
TLS=starttls        ; starttls | tls (SSL, z. B. Port 465)
; nur wenn IMAP auf einem anderen Rechner läuft:
IMAPServer=imap.example.org
IMAPPort=993
IMAPTLS=tls         ; starttls | tls
Passwort=…
; oder statt Passwort: PasswortDatei=/etc/elager/mail-blacksmith.pass  (root:elager, 0640)
; optional, für Server mit eigener Zertifizierungsstelle:
CA=/etc/elager/mail-ca.pem
```

- Ein Passwort gilt für SMTP und IMAP des Kontos.
- **Das Passwort ist an den Server gebunden:** `Server=` nennt den SMTP-Server, `IMAPServer=` den IMAP-Server (fehlt die Zeile, gilt `Server=` auch für IMAP). Vor jeder Anmeldung vergleicht ElagER den in der Oberfläche eingetragenen Server mit diesen Zeilen (Groß-/Kleinschreibung egal) und verweigert die Anmeldung, wenn sie fehlen oder nicht passen. Wer den Server eines Kontos in der Oberfläche ändert, muss also auch die `elager.ini` anpassen; das Passwort geht so nie an einen fremden Server.
- **Port und Verschlüsselung** lassen sich genauso binden (optional): `Port=` und `TLS=` für SMTP, `IMAPPort=` und `IMAPTLS=` für IMAP. `TLS` ist `starttls` oder `tls` (`ssl` gilt als `tls`); unverschlüsselt nimmt ElagER hier nie an. Stehen die Zeilen da, müssen sie zum Konto passen (ein leerer Port im Konto gilt als Standardport: 587 bei STARTTLS, 465 bei TLS, IMAP 993 bzw. 143), sonst verwendet ElagER das Passwort nicht und nennt den Unterschied. Die Seite zeigt diese Zeilen mit den aktuellen Werten des Kontos. Ein Kommentar hinter dem Wert (`; …`) ist bei diesen Zeilen erlaubt, nicht bei `Passwort=`.
- Die Beispieldatei `/usr/share/doc/elager/examples/elager-server.ini` enthält einen auskommentierten Abschnitt `[Mail.rechnung]` als Vorlage; vorhandene `elager.ini`-Dateien ändert ein Update nicht.
- `CA=` nennt eine PEM-Datei mit einer eigenen Zertifizierungsstelle, der ElagER für SMTP und IMAP dieses Kontos zusätzlich zu den üblichen öffentlichen vertraut (z. B. für einen Mailserver mit Zertifikat der Hausnetz-CA). Fehlt die Datei, ist das Konto nicht einsatzbereit.
- Kann ElagER eine `PasswortDatei` nicht lesen, verweigert es den Versand, wenn sich der SMTP-Server anmelden muss; ohne SMTP-Anmeldung (lokales Relay) geht die Mail hinaus und nur die Kopie nach Gesendet entfällt (mit Eintrag im Server-Log).
- Die Seite zeigt je Konto nur, **ob** ein Passwort in der Datei steht, und bei fehlendem Passwort genau die Zeilen, die einzutragen sind (mit `Server=`/`IMAPServer=` des Kontos, ohne Passwort).
- ElagER liest die Datei bei jeder Verwendung neu, ein Neustart ist nicht nötig. Auf einem Server: `sudoedit /etc/elager/elager.ini` (siehe [Installation]({{< relref "installation.md#konfiguration" >}})).
- Wird ein Konto gelöscht, bleiben seine Zeilen in der `elager.ini`, bis man sie dort entfernt.

### Mailordner je Projekt

Ab Erweiterung v33 hat jedes Projekt einen Schalter **Mail** (Reiter **Mails** im Projekt, beim Anlegen auch im Dialog; Standard: aus). Ist er an, führt ElagER im IMAP-Postfach den Ordner **`Projekte/<Projektname>`**:

- **Welches Konto:** das aktive Konto mit IMAP und Zweck **Projektordner**, sonst **Antworten**, sonst **Allgemein**, sonst das Standardkonto mit IMAP. Hat keines IMAP, legt ElagER das Projekt trotzdem an; der Reiter Mails nennt den Grund, warum kein Ordner da ist.
- **Anlegen und Umbenennen:** Beim Einschalten (und beim Anlegen mit Schalter an) legt ElagER den Ordner im Hintergrund an und abonniert ihn; wird das Projekt umbenannt, benennt ElagER den Ordner um. Gelöscht wird ein Mailordner nie – auch nicht beim Ausschalten oder wenn das Projekt in den Papierkorb geht. Der Name ist nur der Projektname ohne Nummer; das Trennzeichen des Servers (`/` oder `.`), `/`, `*`, `%` und Anführungszeichen werden zu `-`, Umlaute gehen als modifiziertes UTF-7 an den Server. Liegen auf dem Server alle Ordner unter `INBOX` (etwa `INBOX.Sent`), landet der Projektordner unter `INBOX.Projekte`. Zwei Projekte teilen sich nie einen Ordner: Ergibt ein Projektname denselben Ordner wie der eines anderen Projekts (gleicher Name, oder `A/B` und `A-B`) oder gibt es den Ordner auf dem Server schon, ohne dass er zu diesem Projekt gehört, heißt der Ordner `Projekte/<Projektname> (#<Nummer>)`; den Ordner eines anderen Projekts benennt ElagER nie um. Sehr lange Namen werden gekürzt, bis sie in die Datenbank passen. Schlägt der Schritt fehl (Server nicht erreichbar, kein Passwort), zeigt der Reiter Mails den Grund und den Knopf **Erneut versuchen** („Mailordner anlegen“, auch für schon bestehende Projekte).
- **Kopien:** Jede versendete Rechnung, jedes Angebot und jede Bestellung mit Projekt (bei Bestellungen: die Projekte ihrer Positionen) landet zusätzlich zur Kopie in Gesendet als gelesene Kopie im Projektordner. Der Versand wartet nicht darauf.
- **Antworten:** Hat ein Konto mit IMAP den Zweck **Antworten** oder **Projektordner**, sieht ElagER alle paar Minuten im Posteingang dieses Kontos nach Antworten auf solche Mails (über `In-Reply-To`/`References` und die beim Versand gespeicherte Message-ID) und verschiebt sie in den Projektordner – mit `MOVE`, sonst kopieren, als gelöscht markieren und genau diese Mail entfernen (`UID EXPUNGE`); ohne diese Erweiterung bleibt das Original als gelöscht markiert im Posteingang, andere Mails rührt ElagER nie an. Jede Antwort wird höchstens einmal verschoben, auch wenn man sie zurück in den Posteingang legt. Ist eine Antwort schon kopiert, das Original aber nicht entfernt (Server-Fehler), entfernt der nächste Lauf nur noch das Original und kopiert nicht erneut. Projekte im Papierkorb und ein Projekt, dessen Ordner nicht angelegt werden kann, halten den Lauf für die anderen nicht auf. Der Abstand steht in der `elager.ini`: `[Mail] Antwortabruf=5` (Minuten, `0` = aus).
- **Von Hand:** Mails, die man selbst in den Ordner zieht, zeigt der Reiter Mails genauso.
- **Lesen:** Der Reiter **Mails** listet Datum, Absender, Betreff und Anhänge (neueste zuerst, höchstens 300) und kennzeichnet, was ElagER abgelegt hat (Gesendet/Antwort mit Beleg). Eine Mail öffnet sich nur lesend und nur als Text: HTML wird nie dargestellt, Bilder und andere Inhalte aus dem Netz werden nie geladen; Anhänge gibt es nur zum Herunterladen. Lesen braucht das Recht `projekte`.
- **KI:** `set_project_mail` (Schalter), `create_project_mail_folder` (`confirm: true`), lesend `project_mails` und `read_project_mail` (Text, Anhänge nur als Liste); `create_project` nimmt `mail: true`.

### Verbindung testen

Jedes Konto hat zwei Knöpfe: **SMTP testen** verbindet sich, startet TLS und meldet sich an, ohne eine Mail zu senden. **IMAP testen** meldet sich an, listet die Ordner und meldet, ob die eingetragenen Ordner Gesendet und Eingang existieren und welche Sonderordner (Entwürfe, Papierkorb, Gesendet) fehlen – die legt ElagER beim ersten Bedarf an; gelesen oder geändert wird nichts. Schlägt ein Test fehl, nennt die Meldung die ganze Ursachenkette (etwa den TLS-Grund eines abgelehnten Zertifikats), nie das Passwort.

### Mail-Fußzeile der Organisation

Ab Erweiterung v45 gibt es **eine Fußzeile für alle Mails** (unten auf der Seite Einstellungen → Mail). Sie steht unter jeder ausgehenden Mail, gleich aus welchem Postfach: Rechnungen, Erinnerungen, Angebote, Bestellungen, als Entwurf abgelegte Belegmails und neue Mails, Antworten und Weiterleitungen der [Mail-App]({{< relref "mail.md" >}}), getrennt durch die Zeile `-- ` (zwei Striche, ein Leerzeichen). Im Versanddialog und im Schreibfenster ist sie Teil des Textes und lässt sich dort für diese eine Mail ändern; fehlt sie im gesendeten Text (etwa bei der KI), hängt der Server sie an. Doppelt erscheint sie nie: Ein Text, der sie schon enthält oder eine eigene Zeile `-- ` hat, bleibt, wie er ist – auch beim erneuten Bearbeiten eines Entwurfs.

Die Fußzeile ändert nur, wer das Recht `benutzer` hat; alle anderen sehen sie und eine Vorschau mit ihrem Profil. Leer gilt die Vorlage **Standard**: der Sachbearbeiter-Block und der Firmenteil. Platzhalter in doppelten geschweiften Klammern:

- **Sachbearbeiter** (aus dem Profil des angemeldeten Benutzers, bei Belegmails der gespeicherte Sachbearbeiter des Belegs, siehe [Rechnungen]({{< relref "rechnungen.md#sachbearbeiter" >}})): `{{sachbearbeiter}}`, `{{sachbearbeiter_funktion}}`, `{{sachbearbeiter_telefon}}`, `{{sachbearbeiter_email}}`.
- **Betrieb** (Einstellungen → Betrieb, die heute gültige Version): `{{firma}}`, `{{zusatz}}`, `{{anschrift}}` (Straße, PLZ Ort), `{{strasse}}`, `{{plz}}`, `{{ort}}`, `{{telefon}}`, `{{email}}`, `{{web}}`, `{{steuernummer}}`, `{{ust_id}}` und `{{kleinunternehmer}}` (der Satz „Gemäß § 19 UStG wird keine Umsatzsteuer berechnet.“, nur als Kleinunternehmer).

Eine Zeile, deren Platzhalter alle leer bleiben (etwa „Tel. {{sachbearbeiter_telefon}}“ ohne Telefonnummer), fällt weg; mehrere Leerzeilen werden zu einer. Ohne Haken bei **Fußzeile anfügen** bekommt keine Mail eine Fußzeile.

Die frühere **Signatur je Mailkonto** (v36) gibt es nicht mehr: Beim Upgrade auf v45 wird die Signatur des ersten Kontos, das eine hat, einmal zum Startwert der Fußzeile; die Spalte bleibt in der Datenbank, wird aber nicht mehr verwendet.

### Rechte

Mailkonten sehen und ändern braucht das Recht `einstellungen`, wie die Seite Betrieb. Persönliche Postfächer (auch ihren Besitzer) und die Mail-Fußzeile ändert nur, wer das Recht `benutzer` hat. Steht für ein Konto ein Passwort in der `elager.ini`, ändert dessen **Verbindung** (Server, Port, Verschlüsselung, Benutzer, Kurzname) nur, wer zusätzlich das Recht `benutzer` hat – sonst ließe sich das gespeicherte Passwort an einen anderen Server schicken. Name, Anzeigename, Zwecke, Ordner, Standard und Aktiv bleiben mit `einstellungen` änderbar, die Absender-Adresse ebenfalls – außer sie dient als IMAP-Benutzer (IMAP-Server eingetragen, aber weder IMAP- noch SMTP-Benutzer), dann zählt sie zur Verbindung. In der Oberfläche sind die Verbindungsfelder für solche Konten gesperrt. Ist die Datenbank schreibgeschützt geöffnet, lassen sich Konten nur ansehen und testen. Die KI liest die Konten mit `list_mail_accounts` (ohne Passwörter) und ändert sie nie.

## Schritt 7: E-Mail-Vorlagen

Unter dem E-Mail-Versand stehen Betreff und Text der Mails. Leer gilt der grau gezeigte Standardtext.

| Feld | Mail |
|---|---|
| Betreff der Rechnung, Text der Rechnung | Rechnung und Stornorechnung |
| Betreff der Zahlungserinnerung, Text der Zahlungserinnerung | Zahlungserinnerung |
| Betreff der Bestellung, Text der Bestellung | Bestellung an einen Lieferanten (ab Erweiterung v27) |

Die Vorlagen gehören zur Version der Firmendaten. Weil sie nicht auf der Rechnung stehen, bleiben sie auch an einer gesperrten Version änderbar: Knopf **Nur E-Mail-Vorlagen speichern**.

**Platzhalter** stehen in doppelten geschweiften Klammern, etwa `{{nummer}}`; Leerzeichen innen sind erlaubt (`{{ nummer }}`). Die ältere Schreibweise `{nummer}` gilt in schon gespeicherten Vorlagen weiter. Unbekannte Platzhalter bleiben stehen, eingesetzte Werte werden nicht noch einmal ersetzt.

| Platzhalter | Rechnung und Erinnerung | Bestellung |
|---|---|---|
| `{{anrede}}` | nur im Text: Anrede des ersten Empfängers (siehe unten) | ebenso |
| `{{nummer}}` | Rechnungsnummer | Bestellnummer `BE…` |
| `{{datum}}` | Rechnungsdatum | Bestelldatum |
| `{{art}}` | Rechnung bzw. Stornorechnung | – |
| `{{faellig}}` | Fälligkeitsdatum | – |
| `{{betrag}}` | Gesamtbetrag (brutto) | – |
| `{{kunde}}` | Name des Kunden | – |
| `{{lieferant}}` | – | Name des Lieferanten |
| `{{kundennummer}}` | Kundennummer des Kunden | unsere Kundennummer beim Lieferanten |
| `{{projekt}}` | Projekt | – |
| `{{bezug}}` | stornierte Rechnung (bei Stornorechnungen) | – |
| `{{positionen}}` | – | nur im Text: die Positionen als Liste mit Preisen laut Angebot |
| `{{summe}}` | – | Summe der Positionen mit Preis laut Angebot |
| `{{firma}}` | eigener Firmenname | eigener Firmenname |

Die Standardtexte beginnen mit `{{anrede}}`. Im Betreff bleiben `{{anrede}}` und `{{positionen}}` leer. Eigene, schon gespeicherte Vorlagen ändert ElagER nicht: dort `{{anrede}}` bei Bedarf selbst einsetzen. Die Standard-Betreffe sind `{{art}} {{nummer}}`, `Zahlungserinnerung zur Rechnung {{nummer}}` und `Bestellung {{nummer}}`.

## Schritt 8: Kontenzuordnung und Festschreibung

Diese beiden Abschnitte bereiten die Finanzbuchhaltung vor, die erst mit Version 0.5 kommen soll (Buchungsjournal, EÜR, DATEV-Export; noch nicht gebaut). ElagER 0.4 speichert die Angaben, bucht aber noch nichts.

**Kontenzuordnung.** Seit v48 steht sie unter **Einstellungen → Kontenrahmen** (siehe [Kontenrahmen](#kontenrahmen)); unter Betrieb bleibt nur ein Verweis. Die Tabelle ordnet jedem Buchungsfall (Erlöse 19 %, 7 %, Kleinunternehmer, innergemeinschaftliche Lieferung, Reverse Charge, Ausfuhr, gewährte Skonti, Forderungen, Bank, Kasse, Nebenkosten des Geldverkehrs, ab v32 Umsatzsteuer 19 % und 7 %, ab v35 PayPal, Verbindlichkeiten und die Aufwände der Eingangsbelege: Wareneingang, Werkzeuge, GWG, Bürobedarf, Porto, Software, Fremdleistung, dazu Vorsteuer 19 %/7 % vorbereitet, ab v43 WE/RE-Verrechnung für Wareneingang ohne Rechnung) ein Konto des gewählten Kontenrahmens zu. SKR03 und SKR04 legt ElagER einmalig aus den mitgelieferten CSV-Dateien an (`/usr/share/elager/kontenrahmen/`); spätere Updates überschreiben eigene Änderungen nie, ergänzen in einem schon angelegten Kontenrahmen aber einmalig neue Buchungsfälle (v32: Umsatzsteuer, SKR03 1776/1771, SKR04 3806/3801; v35: PayPal SKR03 1210 / SKR04 1810, Verbindlichkeiten 1600 / 3300, Wareneingang 3200 / 5200 und die übrigen Aufwandskonten). Die automatischen Buchungen (Verkauf → Buchhaltung) nehmen ihre Konten von hier; fehlt ein benötigtes Konto, wird keine Rechnung ausgestellt. **Die vorgeschlagenen Konten bitte mit der Steuerberatung abstimmen.**

Ein weiterer Kontenrahmen ist eine neue Zeile mit neuem Namen (**Hinzufügen**) oder eine CSV-Datei über **CSV importieren …** (Trennzeichen `;`, Kopfzeile `Kontenrahmen;Buchungsfall;Konto;Bezeichnung`, UTF-8, kein Feld über mehrere Zeilen). Weicht ein vorhandenes Konto ab, meldet der Import den Konflikt und lässt es stehen, bis man **Konflikte überschreiben** wählt.

**Festschreibung des Journals.** Hier wird einmalig festgelegt, wie das künftige Journal gebuchte Zeiträume festschreibt: **Manuell** oder **Automatisch nach einer Frist** in Tagen. Dafür müssen die Betriebsdaten gespeichert sein. Die Wahl ist endgültig: Nach **Festschreibung endgültig festlegen** verweigert die Datenbank selbst jede Änderung, auch per SQL (Trigger der Datenbank).

**DATEV-Export.** Beraternummer und Mandantennummer vom Steuerberater, Sachkontenlänge (Vorgabe 4) und Beginn des Wirtschaftsjahres (Vorgabe 01.01.). Ohne Berater- und Mandantennummer verweigert der DATEV-Export (Verkauf → Buchhaltung → DATEV-Export) mit Hinweis. Die Angaben sind nicht versioniert: Sie gelten für jeden Export ab dem Speichern.

## Kontenrahmen

**Einstellungen → Kontenrahmen** (ab v48, Recht `einstellungen`) zeigt alle Konten des gewählten Kontenrahmens (Vorgabe: der Kontenrahmen der heute gültigen Betriebsdaten) mit Nummer, Bezeichnung, Typ, Klasse, EÜR-Zeile, Herkunft, den Buchungsfällen, die das Konto nutzen, und ob es Buchungen hat. Suche nach Nummer oder Bezeichnung, Filter nach Typ, Klasse, EÜR-Zeile, Herkunft (scka, GnuCash, ElagER = mitgelieferte Vorlage; eigen = selbst angelegt; aus der Zuordnung, Import), bebucht, aktiv/deaktiviert und „Steuerberater prüft“.

- **Ändern:** Ein Klick auf ein Konto öffnet Bezeichnung, Typ, EÜR-Zeile, das Kennzeichen **Steuerberater prüft** und **Aktiv**. Buchungen speichern nur die Kontonummer: Eine neue Bezeichnung ändert, was Journal, Kontoblatt, EÜR und Auswertungen zeigen – nie eine Buchung, auch nicht in festgeschriebenen Monaten. Ein neuer **Typ** eines Kontos mit Buchungen ordnet diese Buchungen in EÜR und Summen und Salden neu ein; ElagER fragt deshalb vorher nach. Ein Konto, auf das ein Buchungsfall zeigt, behält einen zum Buchungsfall passenden Typ.
- **Steuerberater prüft** ist ein eigenes Kennzeichen (Badge in der Liste, filterbar) statt eines Zusatzes im Kontonamen. Das Upgrade auf v48 hat den Zusatz „ (Steuerberater prüft)“ am Ende einer Bezeichnung einmalig in das Kennzeichen übernommen (nur genau diesen Text).
- **Neues Konto …** legt ein eigenes Konto an (Herkunft „eigen“). Die Nummer hat so viele Stellen wie die Konten des Kontenrahmens (SKR03/SKR04: 4; längere Nummern sind Personenkonten) und darf es noch nicht geben; die Klasse ist die erste Ziffer. Eigene Konten bitte mit der Steuerberatung abstimmen.
- **Deaktivieren statt löschen:** Ein deaktiviertes Konto lässt sich weder manuell bebuchen noch einem Buchungsfall zuordnen; Auswertungen zeigen es weiter, gebuchte Stornos bleiben möglich. Solange ein Buchungsfall darauf zeigt oder eine aktive Anlage darauf läuft, lässt es sich nicht deaktivieren. **Löschen** gibt es nur für ein eigenes Konto ohne Buchungen, ohne Zuordnung und ohne Anlage; Konten der Vorlage legte das nächste Upgrade sonst wieder an.
- **Kontenzuordnung:** welcher Buchungsfall auf welches Konto bucht – Konto ändern und **Speichern**, eine neue Zeile mit **Hinzufügen**, eine Zuordnung per **CSV importieren …** (Kopfzeile `Kontenrahmen;Buchungsfall;Konto;Bezeichnung`). Nur aktive Konten mit zum Buchungsfall passendem Typ sind zuordenbar.
- **Mit Vorlage abgleichen …** vergleicht mit den mitgelieferten Kontenrahmen (`/usr/share/elager/kontenrahmen/`, nur SKR03 und SKR04) und zeigt zuerst eine Vorschau: neue Konten der Vorlage, Felder, die die Vorlage geändert hat und die man selbst nicht geändert hat (werden übernommen), eigene Werte (bleiben – je Konto lässt sich „Vorlage übernehmen“ anhaken) und Typänderungen bebuchter Konten (nur mit eigener Bestätigung). Erst **Übernehmen** schreibt.
- **CSV exportieren** schreibt alle Konten des Kontenrahmens als CSV (UTF-8, `;`, Kopfzeile `Kontenrahmen;Konto;Bezeichnung;Typ;Klasse;EUER_Zeile;Quelle;StB_Pruefen;Aktiv` – die Spalten der Vorlage, dazu Kennzeichen und Aktiv als 1/0). **CSV importieren …** liest dasselbe Format, zeigt zuerst eine Vorschau (neu, Änderungen, Typänderungen bebuchter Konten, abgelehnte Zeilen) und importiert erst nach **Importieren**. Spalten, die die Datei nicht hat, bleiben unverändert; den Typ eines bebuchten Kontos ändert der Import nur nach eigener Bestätigung. Steht ein Konto mehrfach in der Datei, zählt nur die erste Zeile. Beginnt eine Zelle mit `=`, `+`, `-` oder `@`, setzt der Export ein `'` davor, damit eine Tabellenkalkulation sie nicht als Formel ausführt; der Import entfernt es wieder. Zeilenumbrüche und andere Steuerzeichen in Bezeichnung und EÜR-Zeile lehnt ElagER ab.

Jede Änderung an Konten und Zuordnung steht im Änderungsprotokoll (Einstellungen → Allgemein → Änderungsprotokoll). Per KI: `list_accounts`, `export_chart`, `update_account`, `create_account`, `deactivate_account`, `delete_account`, `sync_chart`, `import_chart` (siehe [KI und MCP]({{< relref "ki-mcp.md" >}})).

## Prüfziffern von IBAN und USt-IdNr.

ElagER prüft überall, wo sie eingegeben werden (Betrieb, Bankkonten, Adressen, KI-Schnittstelle):

- **IBAN:** Länge des Landes (alle SEPA-Länder) und Prüfziffer (ISO 13616).
- **BIC:** 8 oder 11 Zeichen mit Länderkennung.
- **USt-IdNr.:** Prüfziffer für DE, AT, BE, CZ, DK, ES, FR, IT, LU, NL und PL (bei FR mit Buchstabenschlüssel und tschechischen Personennummern nur das Format). Für die übrigen EU-Länder prüft ElagER nur das Format und zeigt einen Hinweis; speichern geht trotzdem. Bei Adressen sind auch Nummern außerhalb der EU (etwa `CHE-123.456.789 MWST`) erlaubt, mit Hinweis; für den eigenen Betrieb nicht. Ein Online-Abgleich (VIES) findet nicht statt.

Eine falsche Prüfziffer verhindert das Speichern („USt-IdNr.: Prüfziffer falsch“). Schon gespeicherte Daten bleiben lesbar; welche Nummern nicht stimmen, zeigt `GET /api/validate/report` bzw. das MCP-Werkzeug `check_numbers` (Kunden-IBANs gekürzt).

## Adressen: Kunde, Lieferant, Hersteller

Kunden und Lieferanten sind gewöhnliche **Adressen** (EleLa-Tabelle `adr`). Im Adress-Dialog (**Adressen** → Adresse öffnen) legen die Haken unter **Rollen** fest, wofür eine Adresse gilt: **Kunde**, **Lieferant**, **Hersteller**. Eine Adresse kann mehrere Rollen haben.

- **Kunde:** Nur Adressen mit dem Haken „Kunde“ erscheinen in der Kundenauswahl einer Rechnung, und nur sie nimmt der Server für einen Entwurf an. Gesperrte Adressen (Haken **Gesperrt**) erscheinen nicht.
- **Lieferant:** Bestellungen gehen an den Lieferanten, bei dem die Bestellposition bestellt wird (siehe [Lager im Alltag]({{< relref "lager.md#bestellen-und-wareneingang" >}})).
- **Kundennr.:** Bei einem Kunden ist es seine Kundennummer bei uns; sie wird mit der Rechnung gespeichert. Bei einem Lieferanten, der **nicht** als Kunde markiert ist, gilt das Feld als **unsere** Kundennummer bei ihm und steht auf der Bestellung („Unsere Kundennr.“).
- **USt-IdNr.** eines Kunden prüft ElagER beim Speichern und noch einmal beim Ausstellen.

### E-Mail-Adressen je Zweck

Im Adress-Dialog führt die Liste **E-Mail-Adressen** (**+ E-Mail**) beliebig viele Adressen je **Zweck**: Rechnungen, Mahnungen und Zahlungserinnerungen, Bestellungen, Angebote, Lieferscheine, Allgemein. Jede Zeile hat eine **Bemerkung** (z. B. „Buchhaltung Frau Muster“). Alle Adressen eines Zwecks bekommen den Beleg. Angebote und Lieferscheine verschickt ElagER noch nicht; die Zwecke lassen sich aber schon pflegen.

Wohin eine Mail geht, bestimmt diese Reihenfolge. Es gilt der erste Zweck, für den es mindestens eine Zeile gibt:

| Mail | Empfänger in dieser Reihenfolge |
|---|---|
| Rechnung, Stornorechnung | Rechnungen → Allgemein → E-Mail der Adresse |
| Zahlungserinnerung | Mahnungen → Rechnungen → Allgemein → E-Mail der Adresse |
| Bestellung an den Lieferanten | Bestellungen → Allgemein → E-Mail der Adresse |

Im Sendedialog lassen sich die Empfänger vor dem Senden ändern; der Dialog nennt, woher sie stammen.

### Ansprechpartner und Anrede

Zu jeder E-Mail-Adresse lässt sich der Ansprechpartner eintragen: **Anrede** (–, Frau, Herr, neutral), **Vorname**, **Nachname** und der Haken **Du**. Daraus entsteht der Platzhalter `{{anrede}}`; maßgeblich ist der erste Empfänger:

| Angaben | `{{anrede}}` |
|---|---|
| Frau bzw. Herr mit Nachname | „Sehr geehrte Frau Muster,“ bzw. „Sehr geehrter Herr Muster,“ |
| neutral oder ohne Anrede, aber mit Name | „Guten Tag Kim Muster,“ |
| Du | „Hallo Kim,“ (ohne Vorname mit dem Nachnamen) |
| ohne Ansprechpartner, oder die Mail geht an die E-Mail der Adresse selbst | „Sehr geehrte Damen und Herren,“ |

Der Sendedialog zeigt den Text schon mit Anrede. Wer dort die Empfänger ändert, passt die Anrede im Text selbst an. Namen dürfen höchstens 50 Zeichen haben, ohne Zeilenumbrüche, Steuer- oder unsichtbare Formatzeichen.

ElagER führt die Liste in einer eigenen Tabelle (`elager_adr_email`); EleLas Adresse bleibt unverändert.

### Bankverbindungen von Adressen

Bankverbindungen von Kunden pflegt man im Adress-Dialog unter **Bankverbindungen** (nur mit dem Recht `einstellungen`). Je Inhaber gibt es höchstens ein Standardkonto; wird eine Adresse gelöscht, verschwinden auch ihre Bankverbindungen. ElagER führt sie in einer eigenen Tabelle; die Bankfelder von EleLa wurden beim Upgrade einmal übernommen und bleiben unberührt. Die KI-Schnittstelle zeigt Kunden-IBANs nur gekürzt (`DE…1234`) und ändert sie nie.
