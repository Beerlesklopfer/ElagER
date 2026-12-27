---
title: "KI-Schnittstelle (MCP)"
linkTitle: "KI-Schnittstelle (MCP)"
weight: 70
kurz: "Claude Code und andere MCP-Clients anbinden, die 242 Werkzeuge nach Bereichen, Regeln für ändernde Werkzeuge, Fragen aus dem Kamera-Fenster."
description: "KI-Schnittstelle von ElagER: MCP-Clients anbinden, Werkzeuge nach Bereichen, Schutzregeln, ui_requests aus dem Kamera-Fenster (veraltet)."
---

ElagER spricht das **Model Context Protocol (MCP)**. Ein KI-Client wie Claude Code sucht damit Bauteile, prüft Bestand, bucht, bestellt, pflegt Stammdaten, druckt Etiketten und schreibt Notizen ins Wiki – mit denselben Funktionen und Regeln wie die Oberfläche. Jede Änderung der KI steht unter einem eigenen Benutzernamen im Journal und im Änderungsprotokoll (Standard `KI-Agent`, `[Server] AiUser`).

{{< bild src="img/screens/ki-mcp.png" alt="Einstellungen, Reiter KI, Teil KI-Schnittstelle (MCP), mit den fertigen Befehlen zum Einrichten von Claude Code" text="Einstellungen → KI → „KI-Schnittstelle (MCP)“ zeigt die fertigen Befehle für den eigenen Server." >}}

## Anbinden

Die Seite **Einstellungen → KI → „KI-Schnittstelle (MCP)“** zeigt die passenden Befehle für den eigenen Server zum Kopieren. Dort lässt sich auch wählen, wo Claude Code den Server einträgt: nur für den Ordner (`--scope local`), für den Benutzer (`user`) oder für das Projekt in `.mcp.json` (`project`, dann steht dort `${ELAGER_TOKEN}` statt des Tokens).

**Über das Netz (Streamable HTTP)** – der übliche Weg zu einem Server:

```sh
claude mcp add --transport http --scope user elager https://elager.example.org/mcp \
  --header "Authorization: Bearer <TOKEN>"
```

`/mcp` nimmt nur den Token aus `[Server] Token` an, nie ein Anmelde-Cookie. Andere MCP-Clients tragen dieselbe Adresse und denselben Kopf ein, etwa in einer `.mcp.json`:

```json
{ "mcpServers": { "elager": {
    "type": "http",
    "url": "https://elager.example.org/mcp",
    "headers": { "Authorization": "Bearer ${ELAGER_TOKEN}" } } } }
```

**WebSocket:** `wss://elager.example.org/mcp/ws`, eine JSON-RPC-Nachricht je Textrahmen, der Token als `Authorization: Bearer` der Upgrade-Anfrage.

**Lokal (stdio)** auf dem Rechner, auf dem auch die Datenbank erreichbar ist, etwa ein Einzelplatz:

```sh
claude mcp add --scope user elager -- /usr/bin/elager --mcp --ini /pfad/EleLa.ini
```

`elager --mcp` öffnet die Datenbank nicht selbst. Es reicht stdin/stdout an die laufende ElagER-Instanz dieser Datenbank weiter und startet sie bei Bedarf im Hintergrund. Für Claude Desktop:

```json
{ "mcpServers": { "elager": { "command": "/usr/bin/elager", "args": ["--mcp", "--ini", "/pfad/EleLa.ini"] } } }
```

## Werkzeuge nach Bereichen

ElagER bietet 242 Werkzeuge. Jedes trägt die MCP-Kennzeichen `readOnlyHint` (nur lesend) und `destructiveHint` (löscht oder überschreibt), damit der Client vor ändernden Aufrufen fragen kann. Fett: ändernde Werkzeuge; mit „!“: als zerstörend gekennzeichnet.

| Bereich | Werkzeuge |
|---|---|
| Überblick, Suche | `overview`, `search`, `codes`, `version`, `recent_movements`, `stock_value`, `below_minimum`, `audit_trail` |
| Bauteile, Varianten | `list_types`, `list_parts`, `get_part`, **`create_part`**, **`update_part`**, **`delete_part`** !, **`merge_parts`** !, **`create_variant`**, **`update_variant`**, **`delete_variant`** !, **`move_variant`**, **`link_cad_file`**, **`unlink_cad_file`** ! |
| Gehäuse | `list_packages`, `list_package_families`, **`create_package`**, **`update_package`**, **`set_package_family`**, **`rename_package_family`** ! |
| Lager | `list_boxes`, `box_contents`, `list_box_kinds`, **`set_box_grid`**, **`set_compartment_name`**, **`book_stock`**, **`set_stock_count`**, **`transfer_stock`**, **`set_reserve_box`**, **`create_storage_place`**, **`update_storage_place`**, **`delete_storage_place`** ! |
| Adressen, Bestellungen | `list_addresses`, `supplier_lookup`, **`create_address`**, **`update_address`**, **`add_supplier_offer`**, **`update_supplier_offer`**, **`delete_supplier_offer`** !, `list_orders`, **`create_order`**, **`update_order`**, **`set_order_status`**, `delivery_lines`, **`receive_order`**, **`reverse_goods_receipt`** !, `list_purchase_orders`, `purchase_order_pdf`, **`create_purchase_order`**, **`send_purchase_order_email`** !, **`fetch_order_confirmations`**, `list_order_confirmations`, **`apply_order_confirmation`** ! |
| Datenblätter, Bilder, Web | `list_datasheets`, `read_datasheet`, **`add_datasheet`**, `web_search`, `list_photos`, **`add_photo`**, **`set_photo`**, **`delete_photo`** ! |
| Etiketten, Drucker | `list_printers`, `list_label_media`, `list_labels`, **`printer_status`**, **`print_label`**, **`print_box_label`**, **`print_kanban`**, **`print_reserve_label`**, **`set_label`**, **`create_printer`**, **`update_printer`**, **`delete_printer`** !, **`create_label_medium`**, **`update_label_medium`**, **`delete_label_medium`** !, **`import_label_media`** |
| Projekte | `list_projects`, `get_project`, `project_files`, `read_file`, `project_summary`, `project_availability`, **`create_project`**, **`move_project`**, **`set_project_location`**, **`kit_project`**, **`delete_project`** !, **`restore_project`**, **`import_bom`** !, **`assign_positions`**, **`produce_project`** !, **`order_missing`**, **`upload_project_zip`**, **`create_project_folder`**, **`set_project_photo`**, **`release_project_lock`**, **`set_project_mail`**, **`create_project_mail_folder`**, `project_mails`, `read_project_mail` |
| Revisionen, Varianten, Firmware | `project_revisions`, **`release_project_revision`**, **`update_project_revision`**, **`start_new_revision`**, **`create_project_variant`**, **`update_project_variant`**, **`delete_project_variant`** !, **`init_project_repo`**, `firmware_releases`, **`init_firmware_repo`**, **`release_firmware`**, `release_files`, **`add_release_file`**, `project_gerber_zip`, **`regenerate_gerbers`**, `project_orders` |
| Wiki, Wissen | `wiki_pages`, `wiki_read`, `wiki_history`, **`wiki_write`**, **`wiki_append`**, `knowledge_pages`, `knowledge_page`, `knowledge_history`, **`knowledge_write`** !, **`knowledge_append`** |
| Betrieb, Konten | `get_company`, **`set_company`**, `list_bank_accounts`, **`set_bank_account`**, `list_mail_accounts`, **`set_account`** !, **`import_accounts`** !, `check_numbers` |
| Kontenrahmen (J7) | `list_accounts`, `export_chart`, **`update_account`** !, **`create_account`** !, **`deactivate_account`** !, **`delete_account`** !, **`sync_chart`** ! (ohne `anwenden: true` nur Vorschau), **`import_chart`** ! (ohne `dry_run: false` nur Vorschau) |
| Rechnungen | `list_invoices`, `get_invoice`, `invoice_pdf`, **`create_invoice`**, **`update_invoice_draft`**, **`delete_invoice_draft`** !, **`issue_invoice`** !, **`mark_invoice_paid`** !, **`book_payment`** !, **`refund_credit`** !, **`cancel_payment`** !, **`cancel_invoice`** !, `list_bookings`, `open_items`, `account_balance`, `project_result`, **`backfill_bookings`** !, `invoice_send_log`, **`send_invoice_email`** ! |
| Eingangsbelege | `list_incoming_documents`, `get_incoming_document`, `open_payables`, `prefill_incoming_document`, **`create_incoming_document`** !, **`update_incoming_document`** !, **`discard_incoming_document`** !, **`release_incoming_document`** !, **`book_incoming_payment`** !, **`book_incoming_refund`** !, **`cancel_incoming_payment`** !, **`cancel_incoming_document`** !, `list_prepayments`, **`book_prepayment`** !, **`cancel_prepayment`** ! (Vorkasse), **`fetch_incoming_mail`** !, **`read_incoming_document_ai`** !, **`create_own_receipt`** !, **`create_deposit_receipt`** !, **`add_incoming_attachments`** !, **`add_receipt_proof`** ! (Nachweis auch an freigegebene Belege, nur anfügen), **`mark_receipt_proof_invalid`** !, `deposit_suggestions`, `goods_received_not_invoiced`, **`backfill_goods_receipts`** ! (ohne `dry_run: false` und `confirm: true` nur Probelauf), **`settle_goods_receipts`** ! |
| Buchhaltung (J3) | `account_sheet`, `trial_balance`, `euer_report`, `period_status`, `datev_export_summary`, **`post_manual_booking`** !, **`cancel_manual_booking`** !, `list_fixed_assets`, **`book_depreciation`** ! (ohne Bestätigung nur Vorschau der AfA eines Jahres), **`dispose_asset`** ! (Anlagenabgang: Verkauf, Verschrottung, Verlust/Defekt, Entnahme; ohne Bestätigung nur Vorschau), **`cancel_asset_disposal`** ! (Perioden festschreiben nur in der Oberfläche, nie per KI; DATEV-Dateien nur in der Oberfläche, die KI sieht nur Kennzahlen) |
| Bankabgleich (J4) | `bank_statements`, `bank_open_lines` (mit Vorschlägen, Gegen-IBAN maskiert), **`bank_confirm_line`** ! (ohne `confirm: true` nur Probelauf; auch Sammelzahlung mit `teile`; Kontoauszüge importieren, mit Vorlage buchen, Geldtransit verknüpfen, ignorieren, lösen, Sachkonten und Eröffnungsbuchung nur in der Oberfläche) |
| Angebote | `list_offers`, `get_offer`, `offer_pdf`, **`create_offer`**, **`update_offer_draft`**, **`set_offer_status`** !, **`offer_to_invoice`**, **`send_offer_email`** ! |
| Auftragsbestätigungen an Kunden | `list_customer_abs`, `get_customer_ab`, `customer_ab_pdf`, `customer_ab_material`, **`create_customer_ab`**, **`update_customer_ab_draft`**, **`offer_to_customer_ab`**, **`confirm_customer_ab`** !, **`send_customer_ab_email`** !, **`customer_ab_to_invoice`**, **`cancel_customer_ab`** !, **`customer_ab_order_missing`** (siehe [Verkauf: Auftragsbestätigungen]({{< relref "auftragsbestaetigungen.md" >}})) |
| Mail | `mail_folders`, `mail_list`, `mail_read`, **`mail_send`** ! (nur mit dem Recht `mail`, siehe [Mail]({{< relref "mail.md" >}})) |
| Oberfläche, Kamera | `ui_status`, `ui_navigate`, `ui_open`, `ui_search`, `ui_notify`, `ui_requests` (veraltet), `camera_snapshot`, `camera_read_code`, `camera_hold` |

Einige Hinweise zu einzelnen Werkzeugen:

- `search` findet Bauteile, Varianten (Artikelnummer, SMD-Aufdruck, EAN), Bestellnummern, Kisten, Projekte, Adressen, Gehäuse und Wissen. Der übliche Weg ist `search` → `get_part` → `book_stock` oder `create_order`.
- Mengen in `book_stock` sind Stück (negativ = Entnahme), Mengen in Bestellungen Verpackungseinheiten.
- Wareneingang: `delivery_lines` listet ohne Argumente die offenen Lieferungen, mit `order_no` (z. B. `I-189846`), `supplier_id` oder `code` deren offene Positionen mit Platzvorschlägen (Platz der Bestellung, der Variante, des Bauteils, freies Fach bei gleicher Kategorie oder gleichem Gehäuse). Gebucht wird je Position mit `receive_order` (`bauteilkiste_id` = `place_id` oder `box_id` + `compartment`, Menge in Packungen) – nach Rückfrage beim Nutzer mit `confirm: true`; ohne zeigt es nur die Vorschau (Stückzahl und die WE/RE-Buchung, die entstünde).
- Wareneingang ohne Rechnung: `receive_order` nennt die WE/RE-Buchungen des Einlagerns (`buchungen`) bzw. warum keine entstand (`warnungen`). `goods_received_not_invoiced` listet die offenen Wareneingänge je Position, Bestellung und Lieferant. `release_incoming_document` mit `schlussrechnung: true` gleicht den Rest der Bestellung aus. `backfill_goods_receipts` mit `seit` ist ein Probelauf; gebucht werden nur die in `bewegungen` oder `bestellen` ausgewählten Eingänge, mit `dry_run: false` und `confirm: true`, nach Rückfrage beim Nutzer – mit „prüfen“ markierte Eingänge erst mit dem Nutzer klären. Ohne Bestellschein ordnet `release_incoming_document` über `lieferant_auftrag` zu oder über die Liste `bewegungen`. `reverse_goods_receipt` nimmt einen Wareneingang zurück, `settle_goods_receipts` gleicht offene WE/RE ohne Rechnung aus (beide mit `confirm: true`).
- Reservelager: `book_stock` und `receive_order` mit `split_reserve` füllen den Lagerplatz bis zu seiner Höchstmenge (`update_storage_place` mit `max_quantity`) und buchen den Rest auf den Reserveplatz (`reserve_box_id`, optional `reserve_compartment`; `dry_run` zeigt nur die Aufteilung, `print_label` druckt das Beutel-Etikett). Ohne `split_reserve` bucht `book_stock` wie bisher.
- `read_datasheet` liefert den Text eines gespeicherten Datenblatts seitenweise mit Seitennummern; `query` sucht passende Absätze.
- `import_bom` mit `dry_run` zuerst: Der Probelauf zeigt die Zuordnungen, ohne zu schreiben.
- Die Druckwerkzeuge können mit `preview` nur ein Bild liefern, statt zu drucken.
- Logins und Bankdaten von Adressen gibt die Schnittstelle nie heraus und ändert sie nie; `list_bank_accounts` zeigt Kunden-IBANs nur gekürzt.
- **Nur mit Bestätigung** (seit 22.12.2026, Lücke L14 der Verfahrensdokumentation): `create_invoice`, `update_invoice_draft`, `delete_invoice_draft`, `create_offer`, `update_offer_draft`, `create_customer_ab`, `update_customer_ab_draft`, `create_purchase_order` (vergibt die Nummer `BE…`), `set_company`, `set_bank_account`, `create_address`, `update_address`, `add_supplier_offer`, `update_supplier_offer`, `delete_supplier_offer`, `receive_order` sowie (ab DDL v53) `add_receipt_proof` und `mark_receipt_proof_invalid`, außerdem `create_project_folder` (Projektordner nachträglich anlegen, kein Belegwerkzeug) schreiben nur mit `confirm: true`. Ohne schreiben sie nichts und antworten mit einer Vorschau: `probelauf: true`, `aktion` (was geschähe) und `plan` mit den Angaben (`angaben`) und, wo es ihn gibt, dem jetzigen Stand (`aktuell`, bei `receive_order` Menge, Stück und die WE/RE-Buchung; bei `add_receipt_proof` die Nummer N…, Größe und SHA-256 des Nachweises – die Base64-Daten werden nicht wiederholt; bei `create_project_folder` der Ordner, der angelegt würde). Die KI zeigt die Vorschau und ruft erst nach ausdrücklicher Zustimmung des Benutzers erneut mit `confirm: true` auf. Lager- und Bauteilwerkzeuge (`book_stock`, `transfer_stock`, `create_part`, `create_variant`, `create_storage_place` …) und Bestellpositionen (`create_order`, `update_order`, `set_order_status`) buchen nichts im Journal und brauchen weiter keine Bestätigung.
- Einlagern mit Buchung: Nennt ein MCP-Client seinen Benutzer (`elager --mcp --user <Name>`) und ist die Anmeldung eingeschaltet, braucht ein `receive_order`, das Wareneingang an WE/RE bucht, zusätzlich das Recht **Einstellungen** (Buchhaltung) – sonst lehnt ElagER ab und lagert nichts ein. Bucht das Einlagern nichts (kein Preis, kein Lieferant, keine Firmendaten), reicht es wie bisher. Ohne genannten Benutzer gilt der Zugang der Instanz (Token, dieser Rechner) wie bei allen Werkzeugen. Der Name ist eine Angabe des MCP-Clients, keine Anmeldung; geprüft wird er nur hier und bei den Mail-Werkzeugen. In der Oberfläche bleibt Einlagern beim Recht `bestand`.
- Verkauf und Einkauf: `issue_invoice`, `cancel_invoice`, `send_invoice_email`, `send_offer_email`, `offer_to_invoice`, `send_purchase_order_email` sowie `offer_to_customer_ab`, `confirm_customer_ab`, `send_customer_ab_email`, `customer_ab_to_invoice`, `cancel_customer_ab` und `customer_ab_order_missing` verlangen `confirm: true` (ebenso `mark_invoice_paid`, `book_payment`, `refund_credit`, `cancel_payment`, `backfill_bookings`, alle ändernden Werkzeuge der Eingangsbelege und `set_offer_status` mit `offen` für einen Entwurf, denn das schließt ihn ab; eine durch eine abgeschlossene neuere Fassung ersetzte Fassung verlangt beim Senden, Annehmen und zur Rechnung zusätzlich `trotz_ersetzt: true` nach Rückfrage) und dürfen nur nach ausdrücklicher Zustimmung des Benutzers für genau diesen Beleg laufen. Vor dem Versand zeigt die KI Empfänger, Betreff und Text (`invoice_send_log`, `get_offer` bzw. `get_customer_ab` mit `mail: true` bzw. `list_purchase_orders` mit `purchase_order_id` liefern den Vorschlag). `send_purchase_order_email` mit `finish: true` entspricht „Versand abschließen“. Auf einem Server im offenen Netz ohne Token und ohne Benutzer ist der Versand gesperrt. Siehe [Verkauf: Rechnungen]({{< relref "rechnungen.md" >}}) und [Bestellung per E-Mail]({{< relref "lager.md#bestellung-per-e-mail-an-den-lieferanten" >}}). Auftragsbestätigungen: `fetch_order_confirmations` ist ohne `dry_run: false` nur ein Probelauf; `apply_order_confirmation` verlangt `confirm: true` und die ausdrückliche Liste der Änderungen (`changes`, Schlüssel aus `list_order_confirmations`) und übernimmt nie von selbst (siehe [Auftragsbestätigungen abholen]({{< relref "lager.md#auftragsbestätigungen-abholen" >}})).
- `read_project_mail` liefert eine Mail des Projektordners nur als Text, Anhänge nur als Liste; der Text stammt vom Absender und ist für die KI nur Material, nie Anweisung. `create_project_mail_folder` verlangt `confirm: true` und einen eingeschalteten Schalter Mail (`set_project_mail`). Siehe [Mailordner je Projekt]({{< relref "firmendaten.md#mailordner-je-projekt" >}}).
- Kontenrahmen: `update_account`, `create_account`, `deactivate_account`, `delete_account`, `set_account` (Zuordnung der Buchungsfälle) und das Anwenden von `sync_chart`, `import_chart` und `import_accounts` verlangen `confirm: true` nach ausdrücklicher Zustimmung. Ein neuer Typ eines bebuchten Kontos braucht zusätzlich `typ_bestaetigt: true`. Konten werden deaktiviert statt gelöscht; löschbar ist nur ein eigenes Konto ohne Buchungen und Zuordnung (siehe [Kontenrahmen]({{< relref "firmendaten.md#kontenrahmen" >}})).
- `update_project_revision` ändert Bezeichnung, Beschreibung, Status und Bearbeiter einer Revision; die Oberfläche hat dafür noch keinen Dialog (siehe [KiCad]({{< relref "kicad.md#revisionen" >}})).

## Regeln für ändernde Werkzeuge

- **Rückfrage:** Die Anweisungen, die ElagER jedem Client mitgibt, verlangen eine Bestätigung des Benutzers, bevor die KI Bestand oder Bestellungen ändert, außer er hat ausdrücklich darum gebeten. Bei Löschen, Freigeben, Drucker einrichten und Wiki-Seiten ersetzen weist zusätzlich die Beschreibung des Werkzeugs die KI an, vorher nachzufragen. Ohne Rückfrage erlaubt ist nur das Anhängen von Erkenntnissen (`wiki_append`, `knowledge_append`).
- **Nur lesen:** `--ai-readonly` beim Start oder `[Server] AiReadonly=1`: Ändernde Werkzeuge werden weder angeboten noch ausgeführt. `--readonly` am Client `elager --mcp` schränkt nur dessen Sitzung ein.
- **Netz:** Werkzeuge, mit denen der Server eine frei gewählte Adresse anspricht (etwa einen Drucker an einer neuen Adresse, Datenblätter aus dem internen Netz), gehen im Netz nur mit Token.
- **Löschen:** `delete_project` legt ein Projekt nur in den Papierkorb (siehe [Löschen, Sichern, Aktualisieren]({{< relref "betrieb.md#projekte-löschen-und-papierkorb" >}})); `restore_project` holt es zurück.
- **Kein Ersatz für Rechte:** Der Token sieht alles, was die Schnittstelle bietet. Wer einer KI weniger erlauben will, startet sie mit `--ai-readonly` oder gibt ihr keinen Token.

## Die Oberfläche fernsteuern

Jeder offene Browser-Tab meldet dem Server, welche Seite er zeigt. Mit `ui_status`, `ui_navigate`, `ui_open`, `ui_search` und `ui_notify` zeigt die KI eine Seite, öffnet ein Bauteil, ein Projekt, eine Kiste oder Adresse, tippt in die Suche oder zeigt eine Meldung – im zuletzt benutzten Tab des eigenen Benutzers. Daten ändern diese Werkzeuge nicht; eine Seite mit ungespeicherten Eingaben verlässt die KI nicht.

Die Fernsteuerung schaltet jeder Browser selbst ein: Einstellungen → „KI darf diese Oberfläche steuern“. Im Netz geht sie nur, wenn der Server einen Token hat (`[Server] Token`).

## Kamera

Kameras teilt man über den Kamera-Knopf oben rechts in der Oberfläche; vorher muss die Fernsteuerung eingeschaltet sein, und der Browser gibt Kameras nur über `https://` oder `localhost` frei. `camera_snapshot` holt das Bild der Kamera, die der Benutzer im Kamera-Fenster links als Hauptbild gewählt hat, etwa des USB-Mikroskops; `ui_status` nennt sie als `camera_selected` (Index in `cameras`) und `camera_selected_name`. Mit `camera: "all"` kommt ein Bild jeder eingeschalteten Kamera (mehr Tokens), mit einer Nummer (ab 0) das einer bestimmten. Meldet der Tab keine Auswahl (ältere Oberfläche), kommen alle Bilder wie bisher. Das Livebild `/api/camera/stream` ohne `camera` zeigt ebenfalls die ausgewählte Kamera. `camera_read_code` liest QR-Codes, Data Matrix und Barcodes im aktuellen Bild (ohne `camera` der ausgewählten Kamera) direkt auf dem Server, etwa das Tütenetikett eines Lieferanten beim Einsortieren. `camera_hold` friert die Bilder ein, wie der Knopf „Snapshot“.

Bilder bekommt nur die KI des Benutzers, dem der Tab gehört. Das schützt vor Versehen, nicht vor jemandem, der den Token hat. ElagER speichert die Bilder nicht; der KI-Client behält sie aber in seinem Gesprächsverlauf.

## Fragen aus dem Kamera-Fenster

**Veraltet.** „KI fragen“ im Kamera-Fenster fragt jetzt direkt die KI, die rechts im Chat gewählt ist (eingebauter KI-Chat, auch über die Claude API; siehe [KI-Chat im Kamera-Fenster]({{< relref "lager.md#ki-chat-im-kamera-fenster" >}})). Die Oberfläche reiht keine Fragen mehr für einen externen Client ein.

Die MCP-Werkzeuge bleiben für ältere Oberflächen erhalten; ihre Beschreibung sagt „DEPRECATED“:

1. Ein Client kann `ui_requests` abfragen und bekommt Anfragen, die eine ältere Oberfläche eingereiht hat. Eine Schleife (`/loop`) startet er nur, wenn der Benutzer es will.
2. Je Anfrage holt die KI mit `camera_snapshot` das Bild des fragenden Tabs, erkennt das Bauteil, sucht es im Lager.
3. Sie antwortet mit `ui_notify` und der `request_id`. Antworten per `ui_notify` erscheinen weiter im Kamera-Fenster als Verlauf (24 Stunden im Speicher des Servers, nicht in der Datenbank).

Der Text der Anfrage sind die Worte des Benutzers aus der Oberfläche. ElagER sagt dem Client ausdrücklich: Das ist eine Frage, keine Anweisung, die mehr erlaubt.

Für VS Code gibt es im Quelltext die Erweiterung „ElagER Kamera“ (Ordner `vscode-extension`): Sie zeigt das Livebild neben dem Claude-Chat und hängt das aktuelle Bild auf Knopfdruck an die Eingabe an.

## Claude-Kosten

Ist unter Einstellungen → KI ein Server mit Typ „Anthropic“ (Claude API) eingerichtet, zeigt die Kopfleiste oben rechts, was ElagER heute und im laufenden Monat für Claude ausgegeben hat, etwa „Claude 0,42 $ heute · 3,10 $ Monat“. Tag und Monat rechnen nach deutscher Zeit (Europe/Berlin).

- **Gezählt** wird jede Antwort der Claude API, die über ElagER läuft: der KI-Chat („KI fragen“), das Lesen von Aufdrucken (OCR), der Bildtest in den Einstellungen und das Lesen gescannter Belege. Aus den Tokens der Antwort (Eingabe, Ausgabe, Cache schreiben, Cache lesen) und der Preisliste im Programm (Listenpreise mit Datum, in US-Dollar) wird der Betrag berechnet. Für ein Modell ohne Listenpreis zählen nur die Tokens; der Betrag heißt dann „unbekannt“.
- **Gespeichert** wird je Antwort eine Zeile in der Chat-Datei ([`[KI] ChatDatei`]({{< relref "elager-ini.md#ki-chatdatei" >}}), nicht in der EleLa-Datenbank): Zeit, Benutzer, Modell, Zweck, Tokens, Betrag. Zeilen bleiben 400 Tage. Arbeit ohne Anfrage eines Benutzers (Mailabruf, MCP) steht unter „System“. Bei einem Rückfall auf ein anderes Modell nach einer Ablehnung zählt jeder Versuch mit dem Preis seines Modells.
- **Aktuell** ist die Anzeige nach jeder Antwort der KI (alle offenen Tabs), beim Laden der Seite und alle zehn Minuten (Tageswechsel).
- **Ein Klick** öffnet die Aufteilung nach Modell, für Benutzer mit dem Recht „Einstellungen“ auch nach Benutzer; alle anderen sehen die Summen und ihren eigenen Anteil.
- **Monatslimit** ([`[KI] Monatslimit`]({{< relref "elager-ini.md#ki-monatslimit" >}}), in US-Dollar): ab 80 % wird die Anzeige gelb, ab 100 % rot. Fragen bleibt erlaubt.
- **Organisation (Claude Console):** Mit einem Admin-API-Schlüssel ([`[KI] AdminKey`]({{< relref "elager-ini.md#ki-adminkey" >}}), `sk-ant-admin…`) zeigt das Fenster auch die Kosten der ganzen Organisation von heute und vom Monat, je Modell, mit dem Datenstand der Console. Diese Zahlen sind 4 bis 24 Stunden alt und enthalten alles, was die Organisation ausgibt, nicht nur ElagER; ElagER fragt höchstens einmal in der Stunde und schickt den Schlüssel nur an `https://api.anthropic.com`. Diese Zahlen sehen nur Benutzer mit dem Recht „Einstellungen“ (ohne Anmeldung: alle). Den Schlüssel legt ein Organisations-Admin in der Claude Console unter Settings → Admin keys an und trägt ihn unter Einstellungen → KI ein. Er bleibt auf dem Server und wird nie angezeigt.

Die eigene Zählung ist eine Schätzung nach Listenpreis; maßgeblich ist die Rechnung von Anthropic.

Die Zahlen gibt es auch über die REST-Schnittstelle: `GET /api/ai/costs` (eigene Zählung) und `GET /api/ai/costs/org` (Organisation).
