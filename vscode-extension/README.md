# ElageR Kamera (VS Code)

Zeigt das Livebild der ElageR-Kameras in einer eigenen VS-Code-Ansicht – gedacht für den Platz neben dem Claude-Chat. Hauptzweck: mit Claude über das sprechen, was die Kamera zeigt. **„KI fragen“** (oder **Strg+Alt+K**) hängt das aktuelle Bild als PNG an die Eingabe des Claude-Chats an; dann nur noch die Frage tippen, z. B. „Welches Bauteil ist das und ist es im ElageR-Bestand?“.

## Installieren

```sh
cd vscode-extension
npm install                      # nur Werkzeuge zum Bauen (vsce, TypeScript)
npx --yes @vscode/vsce package --skip-license --out elager-kamera-0.1.0.vsix
code --install-extension elager-kamera-0.1.0.vsix
```

## Einrichten

1. **Adresse:** Einstellungen → „ElageR Kamera“ → `elagerKamera.url`, z. B. `https://elager.local` (ohne `/camera`).
2. **Token:** Befehlspalette → **„ElageR Kamera: Token eintragen“** und das ElageR-API-Token eingeben. Es liegt im Schlüsselbund von VS Code (SecretStorage), nicht in den Einstellungen; die Ansicht zeigt nur `Token: **********`. Löschen mit **„ElageR Kamera: Token löschen“**.
3. **Neben Claude legen:** Links in der Aktivitätsleiste erscheint das Kamera-Symbol „ElageR Kamera“. Die Ansicht mit der Maus in die **sekundäre Seitenleiste** (rechts, neben den Claude-Chat) ziehen. Öffnen geht auch über **„ElageR Kamera: Öffnen“**.

## Bedienung

- **KI fragen** (Hauptknopf) bzw. Befehl **„ElageR Kamera: Bild an Claude anhängen“** (Strg+Alt+K, auf dem Mac Cmd+Alt+K): holt das Bild der gezeigten Kamera als PNG (bis 1600 px breit) über `camera_snapshot`, legt es ab und hängt es an den Claude-Chat an. Ablage: mit geöffnetem Ordner in `.elager-kamera/<Kamera>_<HH-MM-SS>.png` im ersten lokalen Arbeitsbereichsordner (der Ordner bekommt eine eigene `.gitignore` mit `*`, die `.gitignore` des Projekts bleibt unberührt), sonst – oder ohne Claude Code, oder wenn der Ordner nicht beschreibbar ist – im Speicher der Erweiterung (`snapshots/`); die letzten 20 bleiben. Bei „Alle Kameras“ kommt je Kamera ein Bild. Ist ein Bild festgehalten, geht das festgehaltene an Claude. Ohne Claude Code, oder wenn Claude Code den Pfad nicht annehmen würde (z. B. `#` oder `"` im Pfad), nennt eine Meldung den Pfad mit Knopf „Bild öffnen“.
- **Snapshot / Freigeben:** hält das Bild an der Werkbank fest wie der Snapshot-Knopf in ElageR (`camera_hold`) und zeigt es, bis es freigegeben wird.
- **Arbeitsplatz** (Liste, wenn mehrere ElageR-Reiter eine Kamera haben) und **Alle Kameras** / je Kamera ein Knopf. Standard ist der Arbeitsplatz mit den meisten Kameras.
- Status unten: verbunden / getrennt: Grund / Token fehlt / Adresse fehlt / 401 Token abgelehnt. Das Livebild verbindet sich von selbst neu.

## Einstellungen

| Einstellung | Standard | Bedeutung |
|---|---|---|
| `elagerKamera.url` | leer | Adresse des ElageR-Servers |
| `elagerKamera.camera` | `all` | Kamera beim Start: `all` oder `0`–`3` |
| `elagerKamera.client` | leer | fester Arbeitsplatz (`client_id`) |
| `elagerKamera.maxFps` | `30` | höchstens so viele Bilder/s in der Ansicht |

## Ein Livebild für alle Fenster

Wie ElageR selbst hält die Erweiterung je Benutzer, Rechner, Server, Kamera und Arbeitsplatz nur **eine** Verbindung zum Livebild. Das erste VS-Code-Fenster holt den Stream und reicht die Bilder über einen lokalen Socket an die anderen Fenster weiter; schließt es, übernimmt ein anderes. Der Socket liegt in `$XDG_RUNTIME_DIR` oder, wenn es das nicht gibt, in einem eigenen Ordner `<tmp>/elager-kamera-<uid>` (nur für den Benutzer, 0700); unter Windows ist es eine Named Pipe mit dem Benutzer im Namen. Gehört der Ordner jemand anderem, ist er für andere offen oder klappt die Abstimmung nicht, holt das Fenster sein eigenes Livebild (Hinweis unter dem Status).

Ist die Ansicht 10 s lang verdeckt, endet ihr Livebild (der Platz auf dem Server wird frei); beim Wiederzeigen verbindet sie neu. Bei einer Adresse mit `http://` steht der Hinweis „Achtung: unverschlüsselt (http)“ unter dem Status.

## Entwickeln

```sh
npm test            # node:test – MJPEG-Parser, Leader/Follower, HTTP gegen einen Testserver
npx tsc --noEmit    # Typprüfung (JavaScript mit @ts-check)
```

Keine Laufzeitabhängigkeiten, nur Node-Bordmittel.
