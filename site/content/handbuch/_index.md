---
title: "Handbuch"
description: "Handbuch zu ElagER 0.5, der Werkstatt- und Verkaufsverwaltung für Elektrotechnik: Aufbau, Installation, Lager im Alltag, Betrieb und Adressen, Rechnungen, KiCad und Firmware mit Git, Wiki, KI-Schnittstelle (MCP), elager-cli und Fehlerbehebung."
---

ElagER ist eine **Werkstatt- und Verkaufsverwaltung für Elektrotechnik**. Dieses Handbuch beschreibt Version 0.5 so, wie sie im Quelltext steht (Zweig `development`). Version 0.3 war das reine Lager; 0.5 bringt Verkauf und Finanzbuchhaltung dazu (Angebote, Auftragsbestätigungen, Rechnungen mit E-Rechnung, Eingangsbelege, Bankabgleich, Buchungsjournal, Anlagen, EÜR, DATEV-Export). Eine Version 0.4 wurde nie veröffentlicht. Das Handbuch zu 0.3 bleibt erreichbar: Die Auswahl **Version** links unter den Kapiteln wechselt zwischen den Versionen und bleibt dabei, wo es geht, auf derselben Seite.

Das Handbuch richtet sich an drei Gruppen:

- **Wer mit ElagER arbeitet:** Bauteile suchen, einlagern, bestellen, Etiketten drucken, Projekte in KiCad bearbeiten, Firmware freigeben.
- **Wer Rechnungen schreibt und einkauft:** den eigenen Betrieb einrichten, Kunden und Lieferanten pflegen, Rechnungen ausstellen und versenden, Bestellungen per E-Mail verschicken.
- **Wer den Server einrichtet:** Pakete, Konfiguration, nginx, Benutzer, E-Mail-Versand, Sicherung und Updates.

Wer EleLa schon kennt, findet dieselben Daten wieder: ElagER arbeitet auf der EleLa-Datenbank und schreibt sie so, wie EleLa sie erwartet. Neu sind die Web-Oberfläche, die KI-Schnittstelle, der Arbeitsablauf mit KiCad und Git (Kapitel [KiCad]({{< relref "kicad.md" >}}) und [Firmware]({{< relref "firmware.md" >}})) und der Verkauf (Kapitel [Betrieb und Adressen]({{< relref "firmendaten.md" >}}) und [Verkauf: Rechnungen]({{< relref "rechnungen.md" >}})).

Jeden Schlüssel der Einstellungsdatei beschreibt die [elager.ini – Referenz]({{< relref "elager-ini.md" >}}). Die Handbuchseiten der Programme (`man elager`, `man elager-cli`, `man elager.ini`) und die Hilfe (`elager --help`, `elager-cli --help`) gehen weiter ins Detail. Das [README auf GitHub](https://github.com/Beerlesklopfer/ElageR#readme) ist die technische Referenz für Entwickler und Administratoren.

## Kapitel
