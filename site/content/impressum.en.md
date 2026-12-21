---
title: "Legal notice and privacy policy"
slug: "legal-notice"
description: "Legal notice and privacy policy of elager.bernau.family and privacy statement of the program ElagER."
---

*This is an English translation for convenience. The [German version](/impressum/) is legally binding; in case of any difference, the German version prevails.*

## Legal notice {#impressum}

### Information according to § 5 DDG (German Digital Services Act) {#anbieter}

Jörg Bernau\
Lagesche Str. 40\
32657 Lemgo\
Germany

Phone: +49 174 1738291\
E-mail: [Joerg@Bernau.family](mailto:Joerg@Bernau.family) or [contact@onesimus.io](mailto:contact@onesimus.io)

### Responsible for the content according to § 18 (2) MStV

Jörg Bernau, address as above.

### Liability for links

This site links to content of other providers, above all to GitHub and to www.elela.de. The respective provider is responsible for their content. If an infringement becomes known, the link will be removed.

### Copyright and licence

Texts and design of this site © 2026 ElagER contributors. Site and program are licensed under the [GNU Affero General Public License 3.0](https://github.com/Beerlesklopfer/ElageR/blob/development/LICENSE); the source code is in the [project on GitHub](https://github.com/Beerlesklopfer/ElageR). EleLa is a program by MmVisual. ElagER is an independent project that uses the database format of EleLa; it is not a product of MmVisual and is neither reviewed nor supported by them. Please send questions and bug reports about ElagER to the [issues of the project on GitHub](https://github.com/Beerlesklopfer/ElageR/issues), not to the author of EleLa.

## Privacy policy {#privacy}

**In short:** Without your consent this website sets no cookies. It has no form and no user account and loads fonts and pictures only from itself. The only third-party script is the visitor statistics (Matomo, see below); it is loaded and sets cookies only if you agree. The site is served over HTTPS only.

### Controller {#verantwortlicher}

Jörg Bernau, Lagesche Str. 40, 32657 Lemgo, Germany, phone +49 174 1738291, e-mail [contact@onesimus.io](mailto:contact@onesimus.io).

### Hosting and server logs {#hosting}

The site and the package repositories (`/apt`, `/rpm`) are served by GitHub Pages (GitHub, Inc.). When a page is requested, GitHub processes technical access data such as IP address, date and time, requested address and browser information to deliver the site and to secure the service. Data may be transferred to the USA in the process; GitHub is certified under the EU-US Data Privacy Framework. How long GitHub keeps these logs is determined by GitHub. Legal basis is Art. 6 (1) (f) GDPR. Details are in the [GitHub General Privacy Statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).

### Visitor statistics (Matomo) {#matomo}

With your consent, our own Matomo server at stats.forgeiec.io counts how often the site and the downloads are accessed. On your first visit a notice asks for it. As long as you do not agree, the site loads nothing from stats.forgeiec.io and sets no cookies. The site stores your choice in your browser's local storage (`elager-statistik`) so that it does not ask again on every visit.

After you agree, your browser loads a script from stats.forgeiec.io and thereby transmits your IP address. Matomo sets the cookies `_pk_id` (random visitor ID for recognition, 13 months), `_pk_ses` (current visit, 30 minutes) and, if you come from another site, `_pk_ref` (referring site, 6 months); a test cookie `_pk_testcookie` is deleted immediately. Recorded are the pages visited, links clicked (including the downloads), date, time and local time, page load time, referring site, browser with version and supported features (such as cookies, PDF viewer), operating system, language, screen resolution and the shortened IP address. Matomo shortens the IP address by the last two bytes before storing it (192.168.1.23 becomes 192.168.0.0), so that it can no longer be linked to a person. The log of the web server on stats.forgeiec.io contains the full IP address; it only serves the security of the server and is deleted after 14 days.

The server is operated by Hetzner Online GmbH (Industriestr. 25, 91710 Gunzenhausen, Germany) in a data centre in the EU; Hetzner processes the data only on our behalf (Art. 28 GDPR). Apart from Hetzner as processor, the data is not passed on and not transferred to countries outside the EU.

Legal basis is your consent (Art. 6 (1) (a) GDPR, § 25 (1) TDDDG). You can withdraw it at any time with effect for the future: at the bottom of every page via “Change statistics setting” and then “Decline”. The Matomo cookies are deleted in the process.

### Downloads {#downloads}

The program files are in the releases on github.com. When you download them, GitHub processes your access data as described above; if you have agreed to the statistics, Matomo counts the click on the link.

### Contact {#kontakt}

If you contact us by e-mail or phone, your data is processed only to handle your request (Art. 6 (1) (b) or (f) GDPR) and deleted when it is no longer needed for that.

### The program itself {#programm}

ElagER runs on your own computer or server and stores your data in your own database. It sends no usage data (no telemetry) and does not check the internet for new versions on its own. This applies to `elager` and `elager-cli` on all systems.

ElagER connects to other systems only when you, or the person installing or operating it, explicitly set them up or trigger them, for example:

- the database server (PostgreSQL, MySQL/MariaDB) from `EleLa.ini`,
- mail servers (IMAP, SMTP) of the configured mail accounts,
- AI servers: a local language model through an OpenAI-compatible interface or, if configured, Anthropic (Claude); then the request and the data it needs (such as a camera picture or a receipt) go to that provider. The model may also read inventory data through read-only tools (search, parts, boxes, knowledge base, datasheets); that data then goes to the provider as well. If reading receipts with AI is switched on, ElagER sends scanned incoming receipts (PDFs without text, photos) to the configured AI server on its own when mail is fetched or a file is uploaded,
- a web search (SearXNG) and addresses from which you have datasheets downloaded,
- network printers for labels,
- for `elager-cli`, your own ElagER server and its Git repositories.

Credentials for suppliers (Mouser, DigiKey, Farnell, TME, LCSC) can be stored in the settings, but the current version does not call these interfaces. The terms of the respective providers apply to the data transferred to them. Links to shops are opened by your browser. How the Windows files are to be signed is described in the [code signing policy](/en/code-signing-policy/).

### Your rights {#rechte}

You have the right of access (Art. 15 GDPR), rectification (Art. 16), erasure (Art. 17), restriction of processing (Art. 18), data portability (Art. 20) and objection (Art. 21). You can lodge a complaint with the supervisory authority, the Landesbeauftragte für Datenschutz und Informationsfreiheit Nordrhein-Westfalen, Kavalleriestraße 2–4, 40213 Düsseldorf, Germany, [poststelle@ldi.nrw.de](mailto:poststelle@ldi.nrw.de).
