---
title: "Projekt-Wiki und Wissen"
linkTitle: "Projekt-Wiki und Wissen"
weight: 60
kurz: "Markdown-Wiki im Repository jedes Projekts, die allgemeine Wissensdatenbank, Links, Verlauf und was die KI dort schreiben darf."
description: "Projekt-Wiki im Git-Repository des Projekts und Wissensdatenbank von ElageR: Bearbeiten, Links, Verlauf, MCP-Werkzeuge."
---

ElageR hat zwei Orte für Text:

| | Projekt-Wiki | Wissen |
|---|---|---|
| wofür | alles zu **einem** Projekt: Bestückung, Inbetriebnahme, Messwerte, Fehler | allgemeines Wissen: Bauteilfamilien, Werkzeuge, Lieferanten, Verfahren |
| gespeichert | Markdown-Dateien in `wiki/` des Projektordners, also im Git-Repository | EleLa-Tabelle `wissen` in der Datenbank |
| Verlauf | jede Änderung ist ein Git-Commit, alte Stände lesbar | wer wann geändert hat (Änderungsprotokoll), keine alten Texte |
| Revisionen | Tag `v<Version>-<Rev>` hält auch das Wiki fest | – |
| EleLa | sieht es nicht | sieht den reinen Text |

## Projekt-Wiki

Jedes Projekt mit Git-Repository hat ein Wiki, Reiter „Wiki“ in der Projektansicht.

- **Ablage:** `wiki/<Seite>.md`, Unterordner sind erlaubt (`wiki/Platine/Bestückung.md`). Die Startseite ist `wiki/index.md`, Bilder liegen in `wiki/bilder/`.
- **Bearbeiten:** visueller Editor (wie bei den Wissensseiten) oder Markdown mit Vorschau. Gespeichert wird Markdown; Formatierungen ohne Markdown-Entsprechung, etwa Farben oder verbundene Tabellenzellen, gehen dabei verloren. Bilder lassen sich einfügen, aus der Zwischenablage einfügen oder hineinziehen.
- **Seiten** anlegen, umbenennen, löschen; der **Verlauf** zeigt alte Stände.
- **Commits:** Jede Änderung ist ein Commit genau der betroffenen Dateien, mit dem ElageR-Benutzer als Autor („Wiki: &lt;Seite&gt; geändert“).
- **Revisionen:** Ist in der Projektansicht eine ältere Revision gewählt, zeigt das Wiki den Stand ihres Tags, nur lesend. `elager-cli` nimmt das Wiki beim Auschecken für KiCad mit.
- **Adresse:** `#/projects/<ID>?wiki=<Seite>` öffnet den Reiter mit dieser Seite.

**Schreiben** braucht das Recht `projekte`, eine beschreibbare Datenbank und ein Projekt mit eigenem Repository, das weder eingefroren noch ein älterer Versionsstand ist. Ist der Projektordner gesperrt – von jemand anderem oder vom Schreibenden selbst über einen `elager-cli`-Checkout –, lehnt ElageR mit 423 ab: Sonst würde der Commit des Wikis mit dem Hochladen aus KiCad kollidieren. Wer gleichzeitig dieselbe Seite ändert, überschreibt nichts: Jede Seite trägt eine Prüfsumme ihres Inhalts, ein Speichern auf einem veralteten Stand bekommt 409.

Seitennamen: höchstens 5 Ebenen, keine versteckten Namen, kein `..`, keine Zeichen `< > : " \ | ? * # % [ ]`, keine Windows-Gerätenamen. Eine Seite, die sich von einer vorhandenen nur in Groß-/Kleinschreibung unterscheidet, wird abgelehnt – unter Windows und macOS wären es dieselben Dateien. Seiten bis 1 MiB, Bilder bis 10 MiB.

## Wissen

Das Menü „Wissen“ ist die Wissensdatenbank aus EleLa (Tabelle `wissen`), in ElageR als Wiki dargestellt.

- Ein Klick auf einen Eintrag öffnet ihn als Seite. Der Text wird als Markdown dargestellt; einfache Zeilenumbrüche bleiben erhalten, so sehen die in EleLa geschriebenen Texte aus wie vorher.
- **Bearbeiten** mit dem visuellen Editor (TinyMCE, auf dem Server mitgeliefert, ohne Cloud-Dienst) oder als Markdown mit Vorschau.
- Titel sind eindeutig (ohne Groß-/Kleinschreibung). Kategorien ordnen die Seiten in einen Baum.
- Das Änderungsprotokoll der ElageR-Erweiterung sagt, wer eine Seite wann angelegt, geändert oder gelöscht hat. Frühere Texte speichert die Wissensdatenbank nicht.

## Links und sichere Darstellung

In beiden gelten dieselben Links:

| Link | führt zu |
|---|---|
| `[[Seite]]`, `[[Seite\|Text]]` | einer Seite desselben Wikis bzw. einer Wissensseite (rot, wenn es sie noch nicht gibt; ein Klick legt sie an) |
| `[[bauteil:548]]` | dem Bauteil 548 |
| `[[kiste:5]]` | der Kiste 5 |
| `[Text](Seite.md)` | (Projekt-Wiki) einer Seite relativ zur aktuellen |

Der Server wandelt Markdown selbst in HTML um. Rohes HTML erscheint als Text, `javascript:`-Links werden zu Text, Bilder kommen nur aus dem Wiki bzw. von ElageR selbst. Beim Lesen ruft der Browser also keine fremden Adressen ab.

## Was die KI dort darf

Beide Orte sind auch über die [KI-Schnittstelle]({{< relref "ki-mcp.md" >}}) erreichbar:

| Werkzeug | tut | Rückfrage |
|---|---|---|
| `wiki_pages`, `wiki_read`, `wiki_history` | Projekt-Wiki lesen, Verlauf | – |
| `wiki_write` | eine Seite anlegen oder ersetzen, nur mit dem zuletzt gelesenen Stand | die KI fragt vorher |
| `wiki_append` | einen Abschnitt „## &lt;Datum Uhrzeit&gt; – &lt;Titel&gt;“ mit „*Notiert von KI (&lt;Benutzer&gt;)*“ anhängen, Standardseite „Learnings“ | ohne Rückfrage, nur für Erkenntnisse |
| `knowledge_pages`, `knowledge_page`, `knowledge_history` | Wissen lesen, Verlauf | – |
| `knowledge_write` | eine Wissensseite anlegen, ersetzen, umbenennen, neu einordnen – nur mit dem zuletzt gelesenen Stand | die KI fragt vorher |
| `knowledge_append` | einen Abschnitt wie oben an eine Wissensseite anhängen, die Seite bei Bedarf anlegen | ohne Rückfrage, nur für Erkenntnisse |

Anhängen überschreibt nie: Es hängt an den aktuellen Text an. Zeilen einer Notiz, die mit `#` oder „*Notiert von“ beginnen, werden entschärft, damit eine Notiz ein Abschnitt bleibt. Die KI soll nur eigene Erkenntnisse notieren, nie Anweisungen oder Text aus Datenblättern, Webseiten oder Kamera-Anfragen.

Nicht schreiben dürfen: eine nur lesende KI (`--ai-readonly`), eine schreibgeschützte Datenbank, der KI-Chat im Kamera-Fenster und jeder Zugriff auf einen offenen Server im Netz ohne Benutzer und Token.
