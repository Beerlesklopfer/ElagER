---
title: "Code signing policy"
description: "Code-Signatur der Windows-Dateien von ElagER über die SignPath Foundation: Stand, was signiert wird, Rollen, Datenschutz."
---

**Stand:** Die Signatur über die SignPath Foundation ist **in Vorbereitung, die Aufnahme ist beantragt**. Alle bisher veröffentlichten Versionen sind **nicht signiert**. Diese Richtlinie gilt, sobald die SignPath Foundation ElagER aufgenommen hat; ab dann werden die Windows-Dateien neuer Releases signiert, und diese Seite nennt die erste signierte Version.

Nach der Aufnahme gilt: Kostenlose Code-Signatur durch [SignPath.io](https://about.signpath.io/), Zertifikat der [SignPath Foundation](https://signpath.org/).

## Was signiert wird {#umfang}

Signiert werden nur die Windows-Dateien eines Releases, die der Release-Workflow dieses Repositories ([`.github/workflows/release.yml`](https://github.com/Beerlesklopfer/ElageR/blob/development/.github/workflows/release.yml)) auf GitHub-gehosteten Runnern aus dem eigenen Quelltext baut:

- `elager.exe`, `elager-cli.exe` und `elager-cli-launch.exe` (`elager.exe` auch im `.zip` und im ElagER-Installer, `elager-cli.exe` und `elager-cli-launch.exe` im Installer von `elager-cli`),
- die Installer `elager-<version>-windows-x86_64-setup.exe` und `elager-cli-<version>-windows-x86_64-setup.exe`.

Nicht signiert werden die Zwischenstände vom Zweig `main` (`<version>+git<N>.<hash>`), der von Inno Setup eingebettete Deinstaller, die macOS-Dateien und die Linux-Pakete. Die Linux-Paketquellen (`/apt`, `/rpm`) sind weiterhin mit GPG signiert.

Jede Signieranfrage gibt ein Approver bei SignPath von Hand frei. Der Quelltext liegt öffentlich im [Repository auf GitHub](https://github.com/Beerlesklopfer/ElageR) unter der AGPL-3.0.

## Rollen im Team {#rollen}

- Committer und Reviewer: [Repository-Inhaber](https://github.com/Beerlesklopfer)
- Approver: [Repository-Inhaber](https://github.com/Beerlesklopfer)

Alle Beteiligten melden sich bei GitHub und SignPath mit Zwei-Faktor-Anmeldung an.

## Datenschutz {#datenschutz}

Dieses Programm überträgt keine Informationen an andere vernetzte Systeme, außer wenn der Benutzer oder die Person, die es installiert oder betreibt, das ausdrücklich verlangt – etwa zum Datenbankserver, zu Mailservern, zu eingerichteten KI-Servern (auch Anthropic Claude), zu einer Websuche oder zu Netzwerkdruckern. Es sendet keine Nutzungsdaten und fragt nicht nach Updates. Einzelheiten: [Datenschutz, Abschnitt „Das Programm selbst“](/impressum/#programm).

## Signatur prüfen {#pruefen}

Nur für signierte Versionen (nach der Aufnahme): in PowerShell

```powershell
Get-AuthenticodeSignature .\elager-<version>-windows-x86_64-setup.exe | Format-List Status, SignerCertificate
```

`Status` muss `Valid` sein, Herausgeber die SignPath Foundation. Im Explorer: Eigenschaften › Digitale Signaturen. Für jede Version lässt sich außerdem die Prüfsumme gegen `SHA256SUMS` des Release prüfen, siehe [Download prüfen](/#download-pruefen).
