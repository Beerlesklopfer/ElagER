---
title: "Code signing policy"
description: "Code signing of the ElagER Windows files via the SignPath Foundation: status, what is signed, team roles, privacy."
---

**Status:** Code signing via the SignPath Foundation is **in preparation; an application to the SignPath Foundation has been submitted**. All releases published so far are **unsigned**. This policy applies once the SignPath Foundation has accepted ElagER; from then on the Windows files of new releases are signed, and this page will name the first signed version.

Once the project has been accepted, the following applies: Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

## What is signed {#scope}

Only the Windows release files built by the release workflow of this repository ([`.github/workflows/release.yml`](https://github.com/Beerlesklopfer/ElageR/blob/development/.github/workflows/release.yml)) on GitHub-hosted runners from the project's own source code are signed:

- `elager.exe`, `elager-cli.exe` and `elager-cli-launch.exe` (`elager.exe` also inside the `.zip` and the ElagER installer, `elager-cli.exe` and `elager-cli-launch.exe` inside the `elager-cli` installer),
- the installers `elager-<version>-windows-x86_64-setup.exe` and `elager-cli-<version>-windows-x86_64-setup.exe`.

The following are not signed: the interim builds from the branch `main` (`<version>+git<N>.<hash>`), the uninstaller embedded by Inno Setup, the macOS files and the Linux packages. The Linux package repositories (`/apt`, `/rpm`) remain signed with GPG.

Every signing request is approved manually by an approver at SignPath. The source code is public in the [repository on GitHub](https://github.com/Beerlesklopfer/ElageR) under the AGPL-3.0.

## Team roles {#roles}

- Committers and reviewers: [repository owner](https://github.com/Beerlesklopfer)
- Approvers: [repository owner](https://github.com/Beerlesklopfer)

Everyone involved uses two-factor authentication on GitHub and SignPath.

## Privacy policy {#privacy}

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it – for example the database server, mail servers, configured AI servers (including Anthropic Claude), web search or network printers. It sends no usage data (no telemetry) and does not check for updates. Details: [privacy policy, section “The program itself”](/en/legal-notice/#programm).

## Verify the signature {#verify}

Only for signed versions (after acceptance): in PowerShell

```powershell
Get-AuthenticodeSignature .\elager-<version>-windows-x86_64-setup.exe | Format-List Status, SignerCertificate
```

`Status` must be `Valid`, the publisher the SignPath Foundation. In Explorer: Properties › Digital Signatures. For every version you can also check the checksum against `SHA256SUMS` of the release, see [Verify the download](/en/#download-pruefen).
