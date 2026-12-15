---
title: "Fehlerbehebung und häufige Fragen"
linkTitle: "Fehlerbehebung"
weight: 100
kurz: "Windows-Warnungen, abgelaufene Sitzungen, Projekte, die nicht hochgeladen werden, Sperren, Bibliothekskonflikte, Links, die nichts öffnen, Rechnungen, die sich nicht ausstellen lassen, E-Mails, die nicht hinausgehen."
description: "Häufige Probleme mit ElageR und elager-cli und was dagegen hilft."
---

## Windows warnt vor dem Installationsprogramm

Die Windows-Dateien von ElageR sind noch nicht signiert. Deshalb melden sich zwei Schutzfunktionen:

- **SmartScreen** zeigt „Der Computer wurde durch Windows geschützt“. Auf **Weitere Informationen** und dann **Trotzdem ausführen** klicken.
- **Windows Defender** hat das unsignierte Installationsprogramm schon als „Trojan:Win32/Wacatac.B!ml“ gemeldet. Die Endung `!ml` steht für die Heuristik des maschinellen Lernens; sie trifft gern unsignierte, selten heruntergeladene Programme. Das ist ein Fehlalarm.

Wer sichergehen will, vergleicht vor dem Ausführen die Prüfsumme der Datei mit `SHA256SUMS` aus dem Release (siehe [Download prüfen]({{< relref "/_index.md#download-pruefen" >}})). Eine Code-Signatur über die SignPath Foundation ist vorbereitet; den Stand beschreibt [docs/CODE-SIGNING.md](https://github.com/Beerlesklopfer/ElageR/blob/development/docs/CODE-SIGNING.md).

## „Sitzung abgelaufen“ oder Rückgabewert 3

Eine Sitzung von `elager-cli` gilt zunächst `[Server] CliSitzung` Stunden (Standard 10) und lässt sich bis sieben Tage nach der Anmeldung verlängern. Danach melden alle Befehle und der Daemon, dass man sich neu anmelden soll; Befehle enden mit Rückgabewert 3.

```sh
elager-cli login
elager-cli status
```

Nicht hochgeladene Projektkopien gehen dabei nicht verloren: Der Daemon versucht das Hochladen nach der Anmeldung erneut.

Im Browser endet eine Sitzung nach 12 Stunden ohne Anfrage, spätestens nach 7 Tagen und bei jedem Neustart des Servers. Dann einfach neu anmelden. Sitzungen von `elager-cli` überstehen einen Neustart des Servers.

## Das Projekt wird nach KiCad nicht hochgeladen

`elager-cli projects status` zeigt alle Projektkopien des Arbeitsplatzes und ihren Zustand.

- **KiCad ist noch offen.** Der Daemon lädt erst hoch, wenn KiCad das Projekt geschlossen hat. Als offen gilt es, solange ein Prozess des Benutzers Dateien in der Kopie offen hat oder eine KiCad-Sperrdatei darin liegt, während KiCad läuft. Auch `projects push` und `projects discard` verweigern dann. Alle KiCad-Fenster dieses Projekts schließen (auch Schaltplan- oder Platineneditor, die einzeln laufen).
- **Server nicht erreichbar, Sitzung abgelaufen.** Kopie und Sperre bleiben; der Daemon versucht es alle `[Projekte] Wiederholen` Sekunden (Standard 300), bei seinem Start und nach einer Anmeldung neu. Sofort: `elager-cli projects push <ID>`.
- **Die Änderungen sollen weg.** `elager-cli projects discard <ID>` gibt die Sperre frei und löscht die Kopie samt nicht hochgeladener Änderungen.

Einen Ordner ohne gültigen Zustand oder eine Kopie mit Commits oder Dateien, die nach dem Hochladen nicht auf dem Server angekommen sind (versteckte oder ignorierte Dateien, Stash), legt `elager-cli` als `<ID>.rescued-<Zeit>` beiseite. Solche Kopien werden nie automatisch hochgeladen oder gelöscht; `projects status` zeigt sie mit Anleitung.

## „Gesperrt von …“

Jemand anderes hat das Projekt in KiCad offen. Den Benutzer, den Arbeitsplatz und die Zeit zeigt die Projektansicht. Ansehen geht trotzdem mit „Nur lesen öffnen“.

Eine Sperre läuft nicht von selbst ab. Bleibt sie stehen, etwa weil ein Rechner abgestürzt ist, hebt sie der Inhaber oder ein Administrator auf („Sperre aufheben“ oder `elager-cli server unlock <ID>`; siehe [Sperren aufheben]({{< relref "kicad.md#sperren-aufheben" >}})). Vorher klären, ob auf dem anderen Rechner noch nicht hochgeladene Änderungen liegen.

## Die Bibliothek gleicht nicht mehr ab

Haben zwei Arbeitsplätze dieselbe Datei geändert, hält der Abgleich an. `elager-cli status` und `elager-cli library status` zeigen den Konflikt mit Anleitung, der Desktop meldet ihn. Lösen im Klon (geht ohne Netz):

```sh
cd ~/.local/share/elager-cli/library
git rebase origin/main
# Konflikte bearbeiten, git add, git rebase --continue
elager-cli library sync
```

Solange KiCad läuft, lässt `elager-cli` die Dateien im Klon in Ruhe; eigene Änderungen werden nur lokal committet, Holen und Hochladen warten. Das ist kein Fehler.

## „In KiCad öffnen“ tut nichts

- **Link-Öffner fehlt:** `elager-cli register-url` einmal ausführen. Unter Linux prüft `xdg-mime query default x-scheme-handler/elager`, ob `elager-cli-url.desktop` eingetragen ist.
- **Server nicht freigegeben:** `open-url` nimmt nur https-Adressen des Servers der aktuellen Anmeldung, von `[Server] Url` und von `[KiCad] Server` in der `elager-cli.ini` an.
- **Nicht angemeldet:** Für Projekte (`project=` im Link) braucht der Daemon eine gültige Sitzung (`elager-cli status`).
- **Falsches KiCad:** Das Programm lässt sich mit `ELAGER_KICAD` vorgeben.

## 3D-Ansicht leer oder Modelle fehlen

Die 3D-Ansicht braucht auf dem Server `kicad-cli` aus KiCad 9 oder neuer und die 3D-Modelle (`kicad-packages3d` und die eigenen der Bibliothek). Eigene Modelle müssen in den Footprints über `${ELAGER_LIB}/…` eingetragen sein, nicht über einen Pfad eines Arbeitsplatzes. Bauteile ohne Modell stehen unter der Ansicht. Nach dem Ersetzen eines Modells auf dem Server „Neu erzeugen“ klicken.

## Anmeldung im Browser klappt, aber man fliegt sofort wieder raus

Hinter nginx setzt ElageR das Anmelde-Cookie mit `Secure`. Der Proxy muss `X-Forwarded-Proto` senden, und die Seite muss über HTTPS laufen; die mitgelieferte `nginx-elager.conf` macht das. ElageR unter einem eigenen Hostnamen ausliefern, nicht unter einem Unterpfad, und ohne ausdrücklichen Port aufrufen.

## ElageR startet nicht

Der Rückgabewert verrät den Grund (siehe [Befehlsreferenz]({{< relref "elager-cli.md#rückgabewerte-1" >}})):

- **65:** Die Erweiterung in der Datenbank ist neuer als das Programm – ElageR aktualisieren. Oder ein Upgrade-Marker ist stehen geblieben; die Meldung nennt Rechner, PID und den Befehl zum Entfernen.
- **78:** Keine Datenbank gefunden – `EleLa.ini` angeben (`--ini`, beim Server `[EleLa] Ini` bzw. `/etc/elager/elela.ini`) oder `--db`.
- **79:** Für diese Datenbank oder diesen Port läuft schon ein ElageR. `elager status` zeigt es. Es darf nur ein ElageR je Datenbank laufen.

## Eine Rechnung lässt sich nicht ausstellen

- **„Noch nicht ausstellbar: …“** unter den Summen nennt, was fehlt: Betriebsdaten (Steuernummer oder USt-IdNr., Anschrift), ein unbekanntes Land, eine falsche Prüfziffer, Straße oder PLZ des Kunden, ein Betrag von 0 € oder weniger. Die Angabe im Entwurf oder unter Einstellungen → Betrieb ergänzen, speichern, erneut ausstellen.
- **Schrift fehlt:** Der Reiter „Verkauf“ meldet es oben. Auf dem Server das Paket `fonts-liberation` bzw. `liberation-sans-fonts` installieren, unter Windows und macOS `[Rechnung] Schriftordner` setzen.
- **„Kein Rechnungsordner: Ausstellen ist nicht möglich“:** Der Rechnungsordner (`[Dateien] Rechnungen`, `--invoice-dir` oder der Standardordner) ließ sich beim Start nicht anlegen oder nicht beschreiben. Das Server-Log nennt den Grund; nach der Korrektur ElageR neu starten.
- **„PDF … existiert bereits im Rechnungsordner“:** Im Rechnungsordner liegt schon eine Datei mit der nächsten Nummer; Nummernkreis in der Datenbank und Rechnungsordner passen nicht zusammen. ElageR überschreibt die Datei nie. Beide gehören zum selben Stand (siehe [Datensicherung]({{< relref "betrieb.md#datensicherung" >}})).
- **Kunde erscheint nicht in der Auswahl:** Die Adresse braucht den Haken „Kunde“ und darf nicht gesperrt sein (Adressen → Adresse bearbeiten → Rollen).
- **Kleinunternehmergrenze:** Lag der Vorjahresumsatz über 25.000 € oder ginge die Summe des Jahres mit dieser Rechnung über 100.000 €, lehnt ElageR sie als Kleinunternehmer ab. Gezählt werden nur die in ElageR ausgestellten Kleinunternehmer-Rechnungen (netto); andere Umsätze kennt ElageR nicht. Erst eine neue Version der Betriebsdaten ohne den Haken „Kleinunternehmer“ anlegen.

## Eine E-Mail geht nicht hinaus

- **Knopf „Per E-Mail senden“ ist grau, „E-Mail-Versand ist nicht eingerichtet“:** Den Grund nennt Einstellungen → Betrieb im Abschnitt „E-Mail-Versand“; dort erscheinen auch die folgenden `[Mail]`-Meldungen. Häufig fehlt nur der Absender: unter Einstellungen → Betrieb eine E-Mail eintragen (dann geht die Mail über das lokale Relay) oder `[Mail]` in der `elager.ini` einrichten (siehe [E-Mail-Versand]({{< relref "firmendaten.md#schritt-6-e-mail-versand" >}})).
- **„[Mail] Benutzer/Passwort ohne Server …“:** Ohne `Server` nimmt ElageR das lokale Relay, und das kennt keine Anmeldung. `Server` eintragen oder `Benutzer` und `Passwort` entfernen.
- **„[Mail] Anmeldung nur verschlüsselt …“:** Mit `Sicherheit=none` sendet ElageR kein Passwort. `starttls` oder `tls` wählen.
- **„Verbindung testen“ scheitert:** Die Meldung kommt vom Mailserver (Name, Port, TLS, Anmeldung). Beim lokalen Relay muss auf dem Server ein Mailserver auf `localhost` lauschen, Port 25 bzw. `[Mail] Port`. Im offenen Netz ist der Verbindungstest gesperrt („Verbindungstest nur lokal oder mit Token“).
- **„Im Netzwerk ohne --token gesperrt: E-Mails versenden nur lokal, mit Token oder angemeldet“:** Der Server läuft offen im Netz. Erst einen Benutzer anlegen und anmelden oder einen Token setzen (siehe [Installation]({{< relref "installation.md#benutzer-und-token" >}})).
- **Fehlgeschlagene Versuche** stehen mit Meldung im Versandprotokoll der Rechnung bzw. der Bestellung.
- **Bestellung zeigt „Versand abschließen“:** Die Mail ist hinausgegangen, aber die Bestellung wurde nicht als versendet gespeichert. „Versand abschließen“ holt das nach, ohne eine zweite Mail zu schicken.

## Was bedeuten 409 und 423?

- **423 (gesperrt):** Das Projekt ist von jemand anderem ausgecheckt. Schreiben über WebDAV, ZIP-Hochladen, „Repository anlegen“, Revisionen und Wiki-Änderungen gehen erst, wenn die Sperre frei ist. Die Meldung nennt den Inhaber.
- **409 (Konflikt):** Die Aktion passt nicht zum aktuellen Zustand, etwa eine Sperre eines anderen Arbeitsplatzes ohne `--force` aufheben, ein gesperrtes Projekt löschen, ein Projekt wiederherstellen, dessen Ordnername wieder belegt ist, oder eine Firmware, deren Projekt-GUID nicht passt. Die Meldung nennt den Grund.

Ein abgelehnter Git-Push meldet sich dagegen in der Ausgabe von `git push` mit einer deutschen Begründung (etwa kein Fast-Forward oder eine Datei, die nie ins Repository darf); der Ordner auf dem Server bleibt dann unverändert.
