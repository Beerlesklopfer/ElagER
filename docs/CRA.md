# ElagER und der Cyber Resilience Act (CRA)

> **Keine Rechtsberatung.** Diese Seite hält die eigene Einschätzung des Projekts fest. Vor jedem kommerziellen Angebot rund um ElagER (siehe unten) anwaltlich prüfen lassen.

**Stand der Einschätzung:** 19.12.2026

## Worum es geht

Der Cyber Resilience Act (Verordnung (EU) 2024/2847) stellt Cybersicherheitsanforderungen an „Produkte mit digitalen Elementen“, die auf dem EU-Markt bereitgestellt werden. Die Meldepflichten der Hersteller (aktiv ausgenutzte Schwachstellen und schwere Sicherheitsvorfälle) gelten seit dem **11.09.2026**, die übrigen Pflichten ab dem **11.12.2027**. Ob die Meldepflichten für Open-Source-Steward schon ab dem 11.09.2026 oder erst ab dem 11.12.2027 gelten, beurteilen die Quellen nicht einheitlich; für ElagER ohne Steward spielt das derzeit keine Rolle.

## Einschätzung heute: ElagER fällt voraussichtlich nicht unter den CRA

- ElagER ist freie Software unter der AGPL-3.0, entwickelt von einem Freiberufler für den eigenen Betrieb und öffentlich auf GitHub bereitgestellt.
- Es gibt **keine Geschäftstätigkeit mit ElagER**: keine Verkäufe, keine bezahlte Version, keinen bezahlten Support, keine Spenden- oder Abo-Pflicht, keine Datenverarbeitung gegen Entgelt.
- Nicht monetarisierte freie Software, die außerhalb einer Geschäftstätigkeit bereitgestellt wird, ist vom CRA ausgenommen (Erwägungsgründe 18 und 19 der Verordnung; Leitlinien der Kommission und FAQ, wie in den Quellen zusammengefasst).
- Die **Nutzung im eigenen Betrieb** (Lager, Rechnungen, Buchhaltung des Freiberuflers) ist kein Inverkehrbringen: ElagER wird dabei niemandem bereitgestellt.
- Der Support ist bewusst eingeschränkt (Issues auf GitHub, nach Ermessen, ohne Zusage), siehe [SECURITY.md](../SECURITY.md).

Unabhängig davon folgt das Projekt den üblichen Sicherheitspraktiken: Meldeweg für Schwachstellen ([SECURITY.md](../SECURITY.md)), Prüfung der Abhängigkeiten in der CI (RustSec über `cargo deny`, Lizenzen, `npm audit`), Testbericht und SBOM (CycloneDX) an jedem Release, Prüfsummen (`SHA256SUMS`) und signierte Herkunftsnachweise (Build Provenance).

## Was die Einschätzung ändern würde

Sobald ElagER im Rahmen einer Geschäftstätigkeit bereitgestellt wird, ist es voraussichtlich ein Produkt im Sinne des CRA, z. B. bei

- **bezahltem Support**, bezahlter Installation, Einrichtung oder Wartung von ElagER,
- einer **bezahlten Version** oder bezahlten Zusatzfunktionen,
- **Hosting für Kunden** (ElagER als Dienst gegen Entgelt, auch als Teil eines größeren Angebots),
- **Verkauf** von ElagER oder von Geräten bzw. Paketen, die ElagER enthalten,
- Monetarisierung über personenbezogene Daten der Nutzer.

Auch eine Vorstellung als Gemeinschaftsprodukt (z. B. über eine Kammer oder einen Verein) ist vorher daraufhin zu prüfen, wer dann als Hersteller oder Open-Source-Steward gilt.

## Was dann gälte (Überblick)

- **Herstellerpflichten:** Sicherheit durch Gestaltung und Voreinstellung (Anhang I), Risikobewertung, technische Dokumentation, Schwachstellenbehandlung mit SBOM, kostenlose Sicherheitsupdates.
- **Meldepflichten** über die zentrale Meldeplattform der ENISA (Single Reporting Platform): Frühwarnung zu einer **aktiv ausgenutzten Schwachstelle** oder einem **schweren Vorfall** binnen **24 Stunden**, Meldung binnen **72 Stunden**, Abschlussbericht danach (bei Schwachstellen spätestens 14 Tage nach Verfügbarkeit einer Korrektur, bei Vorfällen binnen eines Monats).
- **Supportzeitraum** festlegen und angeben (in der Regel mindestens fünf Jahre, kürzer nur, wenn die erwartete Nutzungsdauer kürzer ist).
- **Konformität:** Konformitätsbewertung (für ElagER als nicht „wichtiges“ Produkt voraussichtlich interne Kontrolle, Modul A), EU-Konformitätserklärung, CE-Kennzeichnung, Anleitung und Kontaktstelle für Schwachstellen.
- **Open-Source-Steward** (eine Organisation, die freie Software dauerhaft für kommerzielle Zwecke unterstützt): leichteres Regime mit Cybersicherheitsstrategie, Zusammenarbeit mit den Behörden und Meldepflichten (Beginn umstritten, siehe oben).

## Quellen

- Verordnung (EU) 2024/2847 des Europäischen Parlaments und des Rates vom 23. Oktober 2024 über horizontale Cybersicherheitsanforderungen für Produkte mit digitalen Elementen (Cyber Resilience Act), Amtsblatt der EU, abrufbar über EUR-Lex.
- anwalt.de: *Cyber Resilience Act: Reporting for open-source software stewards – 11 September 2026 or 11 December 2027?* – <https://www.anwalt.de/rechtstipps/cyber-resilience-act-reporting-for-open-source-software-stewards-11-september-2026-or-11-december-2027-282162.html>
- Orrick: *EU Cyber Resilience Act: New Guidance Clarifies Scope, Reporting* (September 2026) – <https://www.orrick.com/en/Insights/2026/09/EU-Cyber-Resilience-Act-New-Guidance-Clarifies-Scope-Reporting>
- Travers Smith: *The EU Cyber Resilience Act's vulnerability and incident reporting requirements are now live* – <https://www.traverssmith.com/knowledge/knowledge-container/the-eu-cyber-resilience-acts-vulnerability-and-incident-reporting-requirements-are-now-live/>

Die Angaben zu Leitlinien und FAQ der Kommission bzw. ENISA (September 2026) stammen aus diesen Sekundärquellen.
