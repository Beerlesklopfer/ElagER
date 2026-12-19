# Sicherheit

ElagER verwaltet Lager, Projekte, Rechnungen und Buchhaltung – also vertrauliche Geschäftsdaten. Hinweise auf Schwachstellen sind willkommen und werden ernst genommen.

## Schwachstelle melden

**Bitte nicht als öffentliches Issue, Pull Request oder Diskussion.**

Melde Schwachstellen vertraulich über GitHub: im Repository unter **Security → Report a vulnerability** (Private Vulnerability Reporting, ergibt einen nicht öffentlichen Security Advisory). Eine E-Mail-Adresse für Meldungen gibt es nicht. Fehlt die Schaltfläche „Report a vulnerability“, bitte ein öffentliches Issue **ohne Einzelheiten** eröffnen („Bitte vertraulichen Meldeweg freischalten“); die Einzelheiten folgen dann vertraulich.

Hilfreich sind:

- betroffene Version (`elager --version`) und Plattform (Linux-Paket, Windows, macOS, selbst gebaut),
- betroffener Teil (Server, Oberfläche, `elager-cli`, MCP-Schnittstelle, Pakete) und Betriebsart (Einzelplatz, Server im LAN, hinter nginx, mit/ohne Anmeldung),
- Beschreibung, Auswirkung und Schritte zum Nachvollziehen, möglichst mit einem kleinen Beispiel; **keine echten Kunden-, Bank- oder Zugangsdaten** mitschicken,
- ob die Lücke bereits öffentlich bekannt ist oder ausgenutzt wird,
- auf Wunsch der Name, unter dem du genannt werden möchtest.

## Ablauf

ElagER ist ein freies Projekt eines Freiberuflers ohne bezahlten Support. Alles geschieht nach bestem Bemühen, ohne zugesicherte Fristen (kein SLA):

- **Eingangsbestätigung** in der Regel innerhalb von 7 Tagen.
- Erste Einschätzung (betroffen ja/nein, Schwere) möglichst innerhalb von 14 Tagen.
- Korrektur im Entwicklungszweig, je nach Schwere auch in einem Patch-Release; Abstimmung über den Advisory.

## Koordinierte Veröffentlichung

Wir bitten, Details erst zu veröffentlichen, wenn eine Korrektur verfügbar ist oder 90 Tage nach der Meldung vergangen sind – je nachdem, was früher eintritt; bei aktiv ausgenutzten Lücken gern früher nach Absprache. Die Veröffentlichung erfolgt als GitHub Security Advisory (bei Bedarf mit CVE) und im Changelog.

## Nennung

Wer eine Schwachstelle meldet, wird im Advisory und im Changelog genannt, sofern gewünscht. Eine Belohnung (Bug Bounty) gibt es nicht.

## Unterstützte Versionen

| Version | Zweig | Sicherheitskorrekturen |
|---|---|---|
| 0.5 (in Entwicklung) | `development` | ja |
| 0.4 | `release/0.4` | nach Ermessen |
| 0.3 | `release/0.3` | nach Ermessen |
| ältere | – | nein |

## Abhängigkeiten und Lieferkette

- Die CI prüft jede Änderung mit `cargo deny` (RustSec-Datenbank, Lizenzen, Quellen; `deny.toml`) und `npm audit` (Laufzeitabhängigkeiten der Oberfläche). Bekannte Schwachstellen lassen den Lauf scheitern.
- Eine Ausnahme in `deny.toml` braucht eine Begründung und ein Issue. Derzeit: RUSTSEC-2023-0071 (`rsa` über `sqlx-mysql`, #200), RUSTSEC-2026-0194/0195 (`quick-xml` über Typst, #201), RUSTSEC-2026-0459 (gebündeltes SQLite in `sqlx-sqlite`, #202). Bis #202 behoben ist: **keine fremden SQLite-Datenbankdateien** (samt `-wal`) mit ElagER öffnen.
- Jedes Release enthält `SHA256SUMS`, SBOMs im CycloneDX-Format, den Testbericht der CI und signierte Herkunftsnachweise (Build Provenance). Prüfen: Handbuch, Kapitel [„Download prüfen“](https://elager.bernau.family/handbuch/installation/#download-prüfen).

Hinweise zum sicheren Betrieb (nicht ins Internet stellen, HTTPS, Anmeldung, Token, Sicherung): README, Abschnitt „Sicherer Betrieb“. Zur Einordnung unter den Cyber Resilience Act: [docs/CRA.md](docs/CRA.md).

## English summary

Please report vulnerabilities **privately** via GitHub (**Security → Report a vulnerability**, private vulnerability reporting), not in public issues; there is no e-mail address. If the button is missing, open a public issue **without details** asking for a private channel. Include the version, platform, affected component, impact and steps to reproduce (no real customer or credential data). ElagER is a free project without paid support: acknowledgement usually within 7 days, best effort, no SLA. Supported: 0.5 (`development`); 0.4 and 0.3 (`release/0.x`) at the maintainer's discretion. Coordinated disclosure: after a fix or 90 days, via a GitHub Security Advisory; reporters are credited on request.
