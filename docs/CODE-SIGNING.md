# Code-Signatur der Windows-Dateien (SignPath Foundation)

## Warum

Windows Defender meldet das unsignierte `elager-0.2.0-windows-x86_64-setup.exe` als „Trojan:Win32/Wacatac.B!ml“. Das ist ein Fehlalarm der ML-Heuristik (Endung `!ml`): Sie trifft gern unsignierte, selten heruntergeladene Programme ohne Ruf. Eine Authenticode-Signatur mit einem Zertifikat einer öffentlichen CA gibt den Dateien einen Herausgeber und einen Ruf, der sich über die Releases aufbaut (auch bei SmartScreen).

Die SignPath Foundation signiert Open-Source-Projekte kostenlos; das Zertifikat lautet auf die SignPath Foundation, signiert wird über SignPath.io aus dem GitHub-Workflow heraus. Der private Schlüssel verlässt SignPath nie, im Repository liegt nur ein API-Token als Secret.

## Was signiert wird

Der Release-Workflow (`.github/workflows/release.yml`, Job `windows`) signiert bei einem **Tag-Build** in zwei Signieranfragen:

1. Nach `cargo build`: `elager.exe`, `elager-cli.exe` und `elager-cli-launch.exe` (GitHub-Artefakt `windows-exes-unsigned`, Artefakt-Konfiguration `.signpath/artifact-configurations/exes.xml`). Die signierten Programme ersetzen die unsignierten in `target\release`, **bevor** Inno Setup und das zip sie einpacken – installierte Programme und `elager-<v>-windows-x86_64.zip` enthalten also signierte Programme.
2. Nach Inno Setup: `elager-<v>-windows-x86_64-setup.exe` und `elager-cli-<v>-windows-x86_64-setup.exe` (Artefakt `windows-setups-unsigned`, `.signpath/artifact-configurations/installers.xml`). Die signierten Setups ersetzen die unsignierten in `dist`.

Nach jeder Anfrage prüft der Workflow mit `Get-AuthenticodeSignature`, dass jede Datei eine gültige Signatur trägt, sonst bricht er ab. `SHA256SUMS` berechnet der Job `publish` über die heruntergeladenen, also die signierten Dateien.

**Nicht signiert:**

- **main-Builds** (`<version>+git<N>.<hash>`): Jede Signieranfrage braucht eine Freigabe von Hand (Bedingung der Foundation); die Builds bleiben unsigniert, der Lauf warnt.
- **Der Deinstaller** (`unins000.exe`), den Inno Setup in das Setup einbettet. Inno Setup signiert ihn nur über die Direktive `SignTool` (Signieren während des Übersetzens) oder über `SignedUninstaller` mit einer vorher signierten Kopie (`SignedUninstallerDir`, die Kopie entsteht beim ersten Übersetzen und muss dann extern signiert werden). Beides setzt ein Signierwerkzeug voraus, das ISCC selbst aufruft; die SignPath-Action signiert dagegen nur hochgeladene GitHub-Artefakte (nur so prüft SignPath die Herkunft). Ein dreistufiger Ablauf (ISCC → Deinstaller-Kopie über SignPath signieren → ISCC erneut) wäre denkbar, ist aber nicht umgesetzt und nicht erprobt (ungeklärt: ob SignPath die `.e32`-Kopie als PE-Datei annimmt). Folge: Beim Deinstallieren kann Windows „Unbekannter Herausgeber“ zeigen; Defender-Fehlalarme betrafen bisher das Setup selbst.
- macOS (`ElageR-Link.app`) und die Linux-Pakete; die Linux-Paketquellen signiert weiterhin `pages.yml` mit GPG.

Ohne das Secret `SIGNPATH_API_TOKEN` baut der Workflow wie bisher, nur unsigniert, und meldet `::warning::Windows-Dateien unsigniert …`. Ist das Secret gesetzt, fehlt aber eine der Variablen unten, bricht ein Tag-Build ab, statt still unsigniert zu veröffentlichen; main-Builds prüfen die Variablen nicht und bleiben mit Warnung unsigniert. Tag-Builds bauen außerdem mit `ELAGER_REQUIRE_WINRES=1`: Fehlen die Windows-Versionsangaben (`ProductName` „ElagER“, von `build.rs` über `winresource` eingebunden), bricht der Bau ab statt nur zu warnen – SignPath verlangt sie. Lokale Builds warnen weiterhin nur.

## Bei der SignPath Foundation bewerben

Antrag: <https://signpath.org/apply>, Bedingungen: <https://signpath.org/terms>. Die wesentlichen Bedingungen für ElagER:

- **OSI-Lizenz ohne kommerzielle Doppellizenz:** AGPL-3.0-only (erfüllt).
- **Öffentliches Repository, eigener Code:** Signiert wird nur, was das Team selbst pflegt; Bibliotheken anderer werden mitgeliefert, aber nicht eigens signiert.
- **Builds durch CI, nachvollziehbar aus dem Quelltext:** Der Release-Workflow baut auf GitHub-gehosteten Runnern (`ubuntu-latest`, `windows-latest`) im Original-Repository `Beerlesklopfer/ElageR`. SignPath prüft das: Alle Jobs bis zur Signieranfrage müssen auf GitHub-gehosteten Runnern laufen; Builds aus Forks oder auf eigenen Runnern werden nicht signiert. Die Herkunftsdaten liefert GitHub, nicht das Build-Skript.
- **Freigabe von Hand:** Jede Signieranfrage gibt ein Approver bei SignPath frei. Der Job wartet darauf höchstens `SIGNPATH_WAIT_SECONDS` (Standard 3600 s) je Anfrage; größere Werte kürzt der Workflow mit Warnung auf 4500 s, damit zwei Wartezeiten und der Bau in die 180 Minuten des Jobs passen. Ein Release braucht zwei Freigaben (Programme, dann Setups). Solange ein Tag-Lauf auf Freigaben wartet, blockiert er die Concurrency-Gruppe `release` (`cancel-in-progress: false`): GitHub hält dahinter nur einen wartenden Lauf; kommt ein weiterer dazu (etwa ein zweiter main-Push), wird der ältere wartende Lauf abgebrochen.
- **Produktname und Version:** Die Metadaten müssen den Projektnamen tragen. Die Programme haben `ProductName` „ElagER“ (`build.rs`); die Setups tragen ihren `AppName` („ElagER“ bzw. „elager-cli“). Verlangt SignPath für das Setup von `elager-cli` den Projektnamen, `VersionInfoProductName=ElagER` in `packaging/windows/elager-cli.iss` setzen.
- **Zwei-Faktor-Anmeldung** für alle Beteiligten bei GitHub und SignPath.
- **Seite „Code signing policy“**, verlinkt von der Startseite und den Download-Seiten: auf der Website <https://elager.bernau.family/en/code-signing-policy/> (deutsch: `/code-signing-policy/`, Quelle `site/content/code-signing-policy*.md`), verlinkt aus dem Abschnitt Download der Startseite (`/#download`, `/en/#download`) und aus dem Fuß jeder Seite, dazu im README unter „Download“. Bis zur Aufnahme sagen Seite, Download-Abschnitt und README ausdrücklich, dass die Signatur beantragt ist und die bisherigen Versionen (bis 0.5.0) unsigniert sind; nach der Aufnahme dort die erste signierte Version nennen. Der Entwurf unten ist die Vorlage der Seite.
- **Datenschutzerklärung** (für das Antragsfeld „Privacy Policy URL“): <https://elager.bernau.family/en/legal-notice/#privacy> (Übersetzung; maßgeblich ist <https://elager.bernau.family/impressum/#datenschutz>), Abschnitt „The program itself“ (`#programm`) zum Programm.
- **Download-Seite** (Antragsfeld „Download URL“): <https://elager.bernau.family/en/#download>.
- Re-Runs: SignPath kann für GitHub die Regel `disallow_reruns` setzen; dann wird ein neu gestarteter fehlgeschlagener Release-Lauf nicht signiert – stattdessen einen neuen Tag-Build anstoßen (Tag nur nach Absprache).

### Entwurf: Code signing policy

Gilt erst, wenn die SignPath Foundation ElagER aufgenommen hat; bis dahin sind die Windows-Dateien unsigniert.

> **Code signing policy**
>
> Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).
>
> Signed are only the Windows release files built by the GitHub release workflow of this repository from its own source code: `elager.exe`, `elager-cli.exe`, `elager-cli-launch.exe` and the setups `elager-<version>-windows-x86_64-setup.exe` and `elager-cli-<version>-windows-x86_64-setup.exe`.
>
> Team roles:
> - Committers and reviewers: [repository owner](https://github.com/Beerlesklopfer)
> - Approvers: [repository owner](https://github.com/Beerlesklopfer)
>
> Privacy policy: This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it (for example the database server, the configured AI servers, web search or supplier APIs that the user sets up).

## Einrichten im Repository

Nach der Aufnahme legt SignPath (bzw. der Projektinhaber im SignPath-Portal) ein Projekt mit Signierrichtlinien an und verknüpft das Trusted Build System „GitHub.com“. Dann:

1. Im SignPath-Projekt zwei Artefakt-Konfigurationen anlegen und den Inhalt von `.signpath/artifact-configurations/exes.xml` bzw. `installers.xml` einfügen. SignPath liest diese Dateien **nicht** aus dem Repository; nach einer Änderung im Repository auch im Portal nachziehen. Die Wurzel ist `<zip-file>`, weil `actions/upload-artifact` ein zip hochlädt.
2. Einen API-Token eines SignPath-Benutzers mit Submitter-Recht für das Projekt erzeugen.
3. In GitHub unter *Settings → Secrets and variables → Actions* setzen:

| Art | Name | Inhalt |
|---|---|---|
| Secret | `SIGNPATH_API_TOKEN` | API-Token (Submitter) |
| Variable | `SIGNPATH_ORGANIZATION_ID` | Organisations-ID bei SignPath |
| Variable | `SIGNPATH_PROJECT_SLUG` | Slug des SignPath-Projekts |
| Variable | `SIGNPATH_SIGNING_POLICY_SLUG` | Slug der Signierrichtlinie (z. B. `release-signing`) |
| Variable | `SIGNPATH_ARTIFACT_CONFIGURATION_EXES` | Slug der Konfiguration aus `exes.xml` |
| Variable | `SIGNPATH_ARTIFACT_CONFIGURATION_INSTALLERS` | Slug der Konfiguration aus `installers.xml` |
| Variable (optional) | `SIGNPATH_WAIT_SECONDS` | Wartezeit je Anfrage auf Freigabe, Standard `3600`, höchstens `4500` |

Rechte des Workflows bleiben knapp: global `contents: read`, der Job `windows` zusätzlich `actions: read` (der SignPath-Connector liest damit den Job und lädt das Artefakt mit dem Workflow-Token); nur `publish` darf schreiben. Die Action ist auf einen Commit festgelegt (`signpath/github-action-submit-signing-request` v3.2).

## Signatur prüfen

PowerShell:

```powershell
Get-AuthenticodeSignature .\elager-0.4.0-windows-x86_64-setup.exe | Format-List Status, StatusMessage, SignerCertificate
```

`Status` muss `Valid` sein, der Herausgeber (`SignerCertificate`) die SignPath Foundation. Mit dem Windows SDK:

```powershell
signtool verify /pa /v .\elager-0.4.0-windows-x86_64-setup.exe
```

Im Explorer: Eigenschaften → Digitale Signaturen. Nach dem Installieren lassen sich `elager.exe` bzw. `elager-cli.exe` im Programmordner genauso prüfen. Die Prüfsumme gegen `SHA256SUMS` des Release vergleichen: `Get-FileHash -Algorithm SHA256 <Datei>`.

## Fehlalarm an Microsoft melden (unsignierte 0.2.0/0.3.0)

Die schon veröffentlichten, unsignierten Dateien von 0.2.0 und 0.3.0 bleiben unsigniert (eine nachträgliche Signatur ändert die Prüfsummen). Den Fehlalarm meldet man bei Microsoft: <https://www.microsoft.com/wdsi/filesubmission> → „Software developer“ (mit Microsoft-Konto) → Produkt „Microsoft Defender Antivirus“, Datei hochladen (oder als zip), Erkennungsname `Trojan:Win32/Wacatac.B!ml` angeben und „Incorrectly detected as malware/malicious“ wählen; dazu den Link zum GitHub-Release und zum Quelltext. Nach der Bestätigung durch Microsoft verschwindet die Meldung meist mit dem nächsten Update der Signaturen; lokal beschleunigt `"%ProgramFiles%\Windows Defender\MpCmdRun.exe" -RemoveDefinitions -DynamicSignatures` und danach `-SignatureUpdate` das Abholen.
