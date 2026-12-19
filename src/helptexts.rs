// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Help texts of `elager` in English, German, French, Spanish and Portuguese
//! (ids: see `clihelp`). Wording follows the man pages (man/elager.1 and
//! man/<lang>/elager.1).

use crate::clihelp::Entry;

const FILE: [&str; 5] = ["FILE", "DATEI", "FICHIER", "ARCHIVO", "FICHEIRO"];
const FOLDER: [&str; 5] = ["DIR", "ORDNER", "DOSSIER", "CARPETA", "PASTA"];
const NAME: [&str; 5] = ["NAME", "NAME", "NOM", "NOMBRE", "NOME"];
const URL: [&str; 5] = ["URL"; 5];
const PEM: [&str; 5] = ["PEM"; 5];
const USER_NAME: [&str; 5] = ["User name", "Benutzername", "Nom d'utilisateur", "Nombre de usuario", "Nome de utilizador"];

pub const TEXTS: &[Entry] = &[
    (
        "",
        [
            "ElagER – workshop and sales management for electrical engineering, drop-in compatible with EleLa, with AI interface (MCP)",
            "ElagER – Werkstatt- und Verkaufsverwaltung für Elektrotechnik, drop-in kompatibel zu EleLa, mit KI-Schnittstelle (MCP)",
            "ElagER – gestion d'atelier et de ventes pour l'électrotechnique, compatible avec EleLa en remplacement direct, avec interface IA (MCP)",
            "ElagER – gestión de taller y ventas para electrotecnia, compatible con EleLa como sustituto directo, con interfaz de IA (MCP)",
            "ElagER – gestão de oficina e vendas para eletrotecnia, compatível com o EleLa como substituto direto, com interface de IA (MCP)",
        ],
    ),
    // global options
    ("/config#value", FILE),
    (
        "/config",
        [
            r"ElagER's own settings file (default: ElageR.ini next to the program if present, else ~/.config/elager, macOS ~/Library/Application Support/ElageR, Windows %APPDATA%\ElageR). Command line and environment take precedence over it",
            r"ElagERs eigene Einstellungsdatei (Standard: ElageR.ini neben dem Programm, falls vorhanden, sonst ~/.config/elager, macOS ~/Library/Application Support/ElageR, Windows %APPDATA%\ElageR). Befehlszeile und Umgebung haben Vorrang",
            r"Fichier de réglages propre à ElagER (par défaut : ElageR.ini à côté du programme s'il existe, sinon ~/.config/elager, macOS ~/Library/Application Support/ElageR, Windows %APPDATA%\ElageR). La ligne de commande et l'environnement ont la priorité",
            r"Archivo de configuración propio de ElagER (por defecto: ElageR.ini junto al programa si existe, si no ~/.config/elager, macOS ~/Library/Application Support/ElageR, Windows %APPDATA%\ElageR). La línea de órdenes y el entorno tienen prioridad",
            r"Ficheiro de definições próprio do ElagER (padrão: ElageR.ini junto ao programa, se existir, senão ~/.config/elager, macOS ~/Library/Application Support/ElageR, Windows %APPDATA%\ElageR). A linha de comando e o ambiente têm prioridade",
        ],
    ),
    ("/ini#value", FILE),
    (
        "/ini",
        [
            "Path to EleLa.ini (default: next to the program, then working directory)",
            "Pfad zur EleLa.ini (Standard: neben dem Programm, dann im Arbeitsverzeichnis)",
            "Chemin de EleLa.ini (par défaut : à côté du programme, puis dans le répertoire de travail)",
            "Ruta de EleLa.ini (por defecto: junto al programa, luego en el directorio de trabajo)",
            "Caminho do EleLa.ini (padrão: junto ao programa, depois no diretório de trabalho)",
        ],
    ),
    ("/db#value", URL),
    (
        "/db",
        [
            "Database URL, overrides EleLa.ini (sqlite://…, postgres://…, mysql://…)",
            "Datenbank-URL, hat Vorrang vor der EleLa.ini (sqlite://…, postgres://…, mysql://…)",
            "URL de la base de données, prioritaire sur EleLa.ini (sqlite://…, postgres://…, mysql://…)",
            "URL de la base de datos, tiene prioridad sobre EleLa.ini (sqlite://…, postgres://…, mysql://…)",
            "URL da base de dados, tem prioridade sobre o EleLa.ini (sqlite://…, postgres://…, mysql://…)",
        ],
    ),
    (
        "/readonly",
        [
            "Open the database read-only",
            "Datenbank nur lesend öffnen",
            "Ouvrir la base de données en lecture seule",
            "Abrir la base de datos en solo lectura",
            "Abrir a base de dados só para leitura",
        ],
    ),
    ("/doc_root#value", FOLDER),
    (
        "/doc_root",
        [
            "Directory whose files (project PDFs, datasheets) may be served; repeatable. Without it no file is delivered",
            "Verzeichnis, dessen Dateien (Projekt-PDFs, Datenblätter) ausgeliefert werden dürfen; mehrfach möglich. Ohne wird keine Datei ausgeliefert",
            "Répertoire dont les fichiers (PDF de projets, fiches techniques) peuvent être servis ; répétable. Sans lui, aucun fichier n'est livré",
            "Directorio cuyos archivos (PDF de proyectos, hojas de datos) se pueden servir; repetible. Sin él no se entrega ningún archivo",
            "Diretório cujos ficheiros (PDF de projetos, folhas de dados) podem ser servidos; repetível. Sem ele nenhum ficheiro é entregue",
        ],
    ),
    ("/path_map#value", ["FROM=TO", "VON=NACH", "DE=VERS", "ORIGEN=DESTINO", "DE=PARA"]),
    (
        "/path_map",
        [
            r"Translate EleLa paths, e.g. `\\PDC\Users=/mnt/pdc`; repeatable",
            r"EleLa-Pfade übersetzen, z. B. `\\PDC\Users=/mnt/pdc`; mehrfach möglich",
            r"Traduire les chemins d'EleLa, p. ex. `\\PDC\Users=/mnt/pdc` ; répétable",
            r"Traducir rutas de EleLa, p. ej. `\\PDC\Users=/mnt/pdc`; repetible",
            r"Traduzir caminhos do EleLa, p. ex. `\\PDC\Users=/mnt/pdc`; repetível",
        ],
    ),
    ("/manual_dir#value", FOLDER),
    (
        "/manual_dir",
        [
            "Manuals folder on this machine that EleLa's `($H)` stands for; served like a --doc-root",
            "Handbuchordner auf diesem Rechner, für den EleLas `($H)` steht; wird wie ein --doc-root ausgeliefert",
            "Dossier des manuels sur cette machine que représente `($H)` d'EleLa ; servi comme un --doc-root",
            "Carpeta de manuales en este equipo que representa `($H)` de EleLa; se sirve como un --doc-root",
            "Pasta de manuais neste computador que o `($H)` do EleLa representa; servida como um --doc-root",
        ],
    ),
    ("/project_root#value", FOLDER),
    (
        "/project_root",
        [
            "Folder uploaded project ZIPs are unpacked into (inside a --doc-root); without it the upload is switched off",
            "Ordner, in den hochgeladene Projekt-ZIPs entpackt werden (innerhalb eines --doc-root); ohne ist das Hochladen abgeschaltet",
            "Dossier où sont décompressés les ZIP de projets envoyés (dans un --doc-root) ; sans lui, l'envoi est désactivé",
            "Carpeta donde se descomprimen los ZIP de proyectos subidos (dentro de un --doc-root); sin ella la subida está desactivada",
            "Pasta onde são descompactados os ZIP de projetos enviados (dentro de um --doc-root); sem ela o envio está desligado",
        ],
    ),
    ("/dav_writable#value", FOLDER),
    (
        "/dav_writable",
        [
            "Folder inside a --doc-root that WebDAV (/dav/) may write below; repeatable. Without it WebDAV is read-only",
            "Ordner innerhalb eines --doc-root, unter dem WebDAV (/dav/) schreiben darf; mehrfach möglich. Ohne ist WebDAV nur lesbar",
            "Dossier dans un --doc-root sous lequel WebDAV (/dav/) peut écrire ; répétable. Sans lui, WebDAV est en lecture seule",
            "Carpeta dentro de un --doc-root bajo la que WebDAV (/dav/) puede escribir; repetible. Sin ella WebDAV es de solo lectura",
            "Pasta dentro de um --doc-root abaixo da qual o WebDAV (/dav/) pode escrever; repetível. Sem ela o WebDAV é só de leitura",
        ],
    ),
    ("/invoice_dir#value", FOLDER),
    (
        "/invoice_dir",
        [
            "Folder of the issued invoices (read-only PDF/A-3, kept for years: back it up). Default on a server: `invoices` next to the library repository or the project folders, else `invoices` in ElagER's state folder",
            "Ordner der ausgestellten Rechnungen (schreibgeschützte PDF/A-3, jahrelang aufzubewahren: sichern). Standard auf einem Server: `invoices` neben dem Bibliotheks-Repository oder den Projektordnern, sonst `invoices` im Zustandsordner von ElagER",
            "Dossier des factures émises (PDF/A-3 en lecture seule, à conserver des années : à sauvegarder). Par défaut sur un serveur : `invoices` à côté du dépôt de la bibliothèque ou des dossiers de projets, sinon `invoices` dans le dossier d'état d'ElagER",
            "Carpeta de las facturas emitidas (PDF/A-3 de solo lectura, se conservan años: respaldarla). Por defecto en un servidor: `invoices` junto al repositorio de la biblioteca o las carpetas de proyectos; si no, `invoices` en la carpeta de estado de ElagER",
            "Pasta das faturas emitidas (PDF/A-3 só de leitura, guardadas durante anos: fazer cópia de segurança). Predefinição num servidor: `invoices` junto ao repositório da biblioteca ou das pastas de projetos; caso contrário, `invoices` na pasta de estado do ElagER",
        ],
    ),
    ("/library#value", FOLDER),
    (
        "/library",
        [
            "Folder of the users' own KiCad libraries (server mode): ElagER keeps it as a git checkout of `<DIR>.git` and serves that at /git/library.git",
            "Ordner der eigenen KiCad-Bibliotheken der Benutzer (Serverbetrieb): ElagER hält ihn als Git-Checkout von `<ORDNER>.git` und bietet diesen unter /git/library.git an",
            "Dossier des bibliothèques KiCad propres aux utilisateurs (mode serveur) : ElagER le tient comme checkout git de `<DOSSIER>.git` et sert celui-ci sous /git/library.git",
            "Carpeta de las bibliotecas KiCad propias de los usuarios (modo servidor): ElagER la mantiene como checkout git de `<CARPETA>.git` y lo sirve en /git/library.git",
            "Pasta das bibliotecas KiCad próprias dos utilizadores (modo servidor): o ElagER mantém-na como checkout git de `<PASTA>.git` e serve-o em /git/library.git",
        ],
    ),
    (
        "/mcp",
        [
            "MCP server on stdin/stdout only (same as the `mcp` command): never starts the HTTP server and never detaches. For Claude Code, Claude Desktop & co",
            "Nur MCP-Server über stdin/stdout (wie der Befehl `mcp`): startet nie den HTTP-Server und geht nie in den Hintergrund. Für Claude Code, Claude Desktop & Co",
            "Seulement le serveur MCP sur stdin/stdout (comme la commande `mcp`) : ne démarre jamais le serveur HTTP et ne passe jamais en arrière-plan. Pour Claude Code, Claude Desktop et autres",
            "Solo servidor MCP por stdin/stdout (igual que la orden `mcp`): nunca inicia el servidor HTTP ni pasa a segundo plano. Para Claude Code, Claude Desktop y otros",
            "Só servidor MCP por stdin/stdout (como o comando `mcp`): nunca inicia o servidor HTTP nem passa para segundo plano. Para Claude Code, Claude Desktop e outros",
        ],
    ),
    (
        "/foreground",
        [
            "Stay in the foreground (default for `serve`: run in the background, output to the log file)",
            "Im Vordergrund bleiben (Standard für `serve`: im Hintergrund laufen, Ausgabe in die Protokolldatei)",
            "Rester au premier plan (par défaut pour `serve` : tourner en arrière-plan, sortie dans le fichier journal)",
            "Quedarse en primer plano (por defecto para `serve`: ejecutar en segundo plano, salida al archivo de registro)",
            "Ficar em primeiro plano (padrão para `serve`: correr em segundo plano, saída para o ficheiro de registo)",
        ],
    ),
    ("/log#value", FILE),
    (
        "/log",
        [
            r"Log file of the background server (default: ~/.local/state/elager/elager.log, macOS ~/Library/Logs/ElageR, Windows %LOCALAPPDATA%\ElageR)",
            r"Protokolldatei des Hintergrundservers (Standard: ~/.local/state/elager/elager.log, macOS ~/Library/Logs/ElageR, Windows %LOCALAPPDATA%\ElageR)",
            r"Fichier journal du serveur en arrière-plan (par défaut : ~/.local/state/elager/elager.log, macOS ~/Library/Logs/ElageR, Windows %LOCALAPPDATA%\ElageR)",
            r"Archivo de registro del servidor en segundo plano (por defecto: ~/.local/state/elager/elager.log, macOS ~/Library/Logs/ElageR, Windows %LOCALAPPDATA%\ElageR)",
            r"Ficheiro de registo do servidor em segundo plano (padrão: ~/.local/state/elager/elager.log, macOS ~/Library/Logs/ElageR, Windows %LOCALAPPDATA%\ElageR)",
        ],
    ),
    ("/bind#value", ["ADDR:PORT", "ADRESSE:PORT", "ADRESSE:PORT", "DIRECCIÓN:PUERTO", "ENDEREÇO:PORTA"]),
    (
        "/bind",
        [
            "Address to listen on (serve; default 127.0.0.1:8484)",
            "Adresse, auf der gelauscht wird (serve; Standard 127.0.0.1:8484)",
            "Adresse d'écoute (serve ; par défaut 127.0.0.1:8484)",
            "Dirección en la que escuchar (serve; por defecto 127.0.0.1:8484)",
            "Endereço onde escutar (serve; padrão 127.0.0.1:8484)",
        ],
    ),
    (
        "/no_browser",
        [
            "Do not open the browser (serve)",
            "Keinen Browser öffnen (serve)",
            "Ne pas ouvrir le navigateur (serve)",
            "No abrir el navegador (serve)",
            "Não abrir o navegador (serve)",
        ],
    ),
    (
        "/behind_proxy",
        [
            "A reverse proxy (e.g. nginx) forwards the network to this server (serve): every request counts as coming from the network even on a loopback address (token needed, no server tools without it, Origin must match the forwarded Host)",
            "Ein Reverse-Proxy (z. B. nginx) leitet das Netz an diesen Server weiter (serve): jede Anfrage gilt als aus dem Netz, auch auf einer Loopback-Adresse (Token nötig, ohne keine Server-Werkzeuge, Origin muss zum weitergeleiteten Host passen)",
            "Un proxy inverse (p. ex. nginx) relaie le réseau vers ce serveur (serve) : chaque requête compte comme venant du réseau, même sur une adresse de bouclage (jeton requis, pas d'outils serveur sans lui, Origin doit correspondre au Host relayé)",
            "Un proxy inverso (p. ej. nginx) reenvía la red a este servidor (serve): cada petición cuenta como procedente de la red, incluso en una dirección de bucle local (hace falta token, sin él no hay herramientas de servidor, Origin debe coincidir con el Host reenviado)",
            "Um proxy inverso (p. ex. nginx) encaminha a rede para este servidor (serve): cada pedido conta como vindo da rede, mesmo num endereço de loopback (é preciso token, sem ele não há ferramentas de servidor, Origin tem de corresponder ao Host encaminhado)",
        ],
    ),
    (
        "/ipc_only",
        [
            "Serve without HTTP server, only MCP over IPC for `elager --mcp` (serve; `--mcp` uses it when the configured port is taken by another database)",
            "Ohne HTTP-Server, nur MCP über IPC für `elager --mcp` (serve; `--mcp` nutzt das, wenn der eingestellte Port von einer anderen Datenbank belegt ist)",
            "Sans serveur HTTP, seulement MCP par IPC pour `elager --mcp` (serve ; `--mcp` l'utilise quand le port configuré est pris par une autre base de données)",
            "Sin servidor HTTP, solo MCP por IPC para `elager --mcp` (serve; `--mcp` lo usa cuando el puerto configurado está ocupado por otra base de datos)",
            "Sem servidor HTTP, só MCP por IPC para `elager --mcp` (serve; o `--mcp` usa-o quando a porta configurada está ocupada por outra base de dados)",
        ],
    ),
    ("/user#value", NAME),
    (
        "/user",
        [
            "Default user name for GUI requests (serve; default: OS user)",
            "Standard-Benutzername für Anfragen der Oberfläche (serve; Standard: Benutzer des Betriebssystems)",
            "Nom d'utilisateur par défaut pour les requêtes de l'interface (serve ; par défaut : utilisateur du système)",
            "Nombre de usuario por defecto para las peticiones de la interfaz (serve; por defecto: usuario del sistema)",
            "Nome de utilizador padrão para os pedidos da interface (serve; padrão: utilizador do sistema)",
        ],
    ),
    ("/token#value", ["SECRET", "GEHEIMNIS", "SECRET", "SECRETO", "SEGREDO"]),
    (
        "/token",
        [
            "Bearer token required for /api and /mcp (serve; recommended when binding to the network)",
            "Bearer-Token, das /api und /mcp verlangen (serve; empfohlen, wenn im Netz gelauscht wird)",
            "Jeton Bearer exigé pour /api et /mcp (serve ; recommandé en écoute sur le réseau)",
            "Token Bearer exigido para /api y /mcp (serve; recomendado al escuchar en la red)",
            "Token Bearer exigido para /api e /mcp (serve; recomendado ao escutar na rede)",
        ],
    ),
    ("/tls_cert#value", PEM),
    (
        "/tls_cert",
        [
            "TLS certificate chain (PEM): serve HTTPS/WSS instead of HTTP (serve; with --tls-key)",
            "TLS-Zertifikatskette (PEM): HTTPS/WSS statt HTTP (serve; mit --tls-key)",
            "Chaîne de certificats TLS (PEM) : HTTPS/WSS au lieu de HTTP (serve ; avec --tls-key)",
            "Cadena de certificados TLS (PEM): HTTPS/WSS en lugar de HTTP (serve; con --tls-key)",
            "Cadeia de certificados TLS (PEM): HTTPS/WSS em vez de HTTP (serve; com --tls-key)",
        ],
    ),
    ("/tls_key#value", PEM),
    (
        "/tls_key",
        [
            "Private key (PEM) to --tls-cert",
            "Privater Schlüssel (PEM) zu --tls-cert",
            "Clé privée (PEM) de --tls-cert",
            "Clave privada (PEM) de --tls-cert",
            "Chave privada (PEM) do --tls-cert",
        ],
    ),
    ("/ai_user#value", NAME),
    (
        "/ai_user",
        [
            "User name for changes made through the AI interface (default KI-Agent)",
            "Benutzername für Änderungen über die KI-Schnittstelle (Standard KI-Agent)",
            "Nom d'utilisateur des modifications faites par l'interface IA (par défaut KI-Agent)",
            "Nombre de usuario de los cambios hechos por la interfaz de IA (por defecto KI-Agent)",
            "Nome de utilizador das alterações feitas pela interface de IA (padrão KI-Agent)",
        ],
    ),
    (
        "/ai_readonly",
        [
            "AI interface may only read",
            "KI-Schnittstelle darf nur lesen",
            "L'interface IA peut seulement lire",
            "La interfaz de IA solo puede leer",
            "A interface de IA só pode ler",
        ],
    ),
    ("/backup#value", FOLDER),
    (
        "/backup",
        [
            "Back up the database into DIR, same as `db backup [DIR]` (default: [Backup] Ordner)",
            "Datenbank in ORDNER sichern, wie `db backup [ORDNER]` (Standard: [Backup] Ordner)",
            "Sauvegarder la base de données dans DOSSIER, comme `db backup [DOSSIER]` (par défaut : [Backup] Ordner)",
            "Respaldar la base de datos en CARPETA, igual que `db backup [CARPETA]` (por defecto: [Backup] Ordner)",
            "Fazer cópia de segurança da base de dados em PASTA, como `db backup [PASTA]` (padrão: [Backup] Ordner)",
        ],
    ),
    // commands
    (
        "serve",
        [
            "Start GUI server, REST API and MCP endpoint (default)",
            "Server für Oberfläche, REST-API und MCP-Endpunkt starten (Standard)",
            "Démarrer le serveur de l'interface, l'API REST et le point d'accès MCP (par défaut)",
            "Iniciar el servidor de la interfaz, la API REST y el punto de acceso MCP (por defecto)",
            "Iniciar o servidor da interface, a API REST e o ponto de acesso MCP (padrão)",
        ],
    ),
    (
        "mcp",
        [
            "MCP server on stdin/stdout (for Claude Desktop, Claude Code, …); same as -m/--mcp",
            "MCP-Server über stdin/stdout (für Claude Desktop, Claude Code, …); wie -m/--mcp",
            "Serveur MCP sur stdin/stdout (pour Claude Desktop, Claude Code, …) ; comme -m/--mcp",
            "Servidor MCP por stdin/stdout (para Claude Desktop, Claude Code, …); igual que -m/--mcp",
            "Servidor MCP por stdin/stdout (para Claude Desktop, Claude Code, …); como -m/--mcp",
        ],
    ),
    (
        "db",
        [
            "Database administration",
            "Datenbank verwalten",
            "Administration de la base de données",
            "Administración de la base de datos",
            "Administração da base de dados",
        ],
    ),
    (
        "db info",
        [
            "Show connection, EleLa version and installed extension",
            "Verbindung, EleLa-Version und installierte Erweiterung anzeigen",
            "Afficher la connexion, la version d'EleLa et l'extension installée",
            "Mostrar la conexión, la versión de EleLa y la extensión instalada",
            "Mostrar a ligação, a versão do EleLa e a extensão instalada",
        ],
    ),
    (
        "db ddl",
        [
            "Print the DDL of the ElagER extension (triggers + audit)",
            "DDL der ElagER-Erweiterung ausgeben (Trigger + Audit)",
            "Afficher le DDL de l'extension ElagER (triggers + audit)",
            "Mostrar el DDL de la extensión ElagER (triggers + auditoría)",
            "Mostrar o DDL da extensão ElagER (triggers + auditoria)",
        ],
    ),
    (
        "db install",
        [
            "Install the ElagER extension (timestamp/user triggers, audit table)",
            "ElagER-Erweiterung installieren (Trigger für Zeitstempel/Benutzer, Audit-Tabelle)",
            "Installer l'extension ElagER (triggers d'horodatage/utilisateur, table d'audit)",
            "Instalar la extensión ElagER (triggers de fecha/usuario, tabla de auditoría)",
            "Instalar a extensão ElagER (triggers de data/utilizador, tabela de auditoria)",
        ],
    ),
    (
        "db uninstall",
        [
            "Remove the ElagER extension",
            "ElagER-Erweiterung entfernen",
            "Retirer l'extension ElagER",
            "Quitar la extensión ElagER",
            "Remover a extensão ElagER",
        ],
    ),
    (
        "db uninstall/purge",
        [
            "Also drop the audit table",
            "Auch die Audit-Tabelle löschen",
            "Supprimer aussi la table d'audit",
            "Borrar también la tabla de auditoría",
            "Apagar também a tabela de auditoria",
        ],
    ),
    (
        "db backup",
        [
            "Back up the whole database into a folder: one CSV file per table, schema and manifest (PostgreSQL, MySQL/MariaDB: procedure elager_backup on the database server; SQLite: copy of the file). Read-only, also while ElagER runs",
            "Ganze Datenbank in einen Ordner sichern: je Tabelle eine CSV-Datei, Schema und Manifest (PostgreSQL, MySQL/MariaDB: Prozedur elager_backup auf dem Datenbankserver; SQLite: Kopie der Datei). Nur lesend, auch während ElagER läuft",
            "Sauvegarder toute la base de données dans un dossier : un fichier CSV par table, schéma et manifeste (PostgreSQL, MySQL/MariaDB : procédure elager_backup sur le serveur de base de données ; SQLite : copie du fichier). En lecture seule, aussi pendant qu'ElagER tourne",
            "Respaldar toda la base de datos en una carpeta: un archivo CSV por tabla, esquema y manifiesto (PostgreSQL, MySQL/MariaDB: procedimiento elager_backup en el servidor de base de datos; SQLite: copia del archivo). Solo lectura, también con ElagER en marcha",
            "Fazer cópia de segurança de toda a base de dados numa pasta: um ficheiro CSV por tabela, esquema e manifesto (PostgreSQL, MySQL/MariaDB: procedimento elager_backup no servidor da base de dados; SQLite: cópia do ficheiro). Só leitura, também com o ElagER em funcionamento",
        ],
    ),
    ("db backup/dir#value", FOLDER),
    (
        "db backup/dir",
        [
            "Folder (on the database server); default: [Backup] Ordner of the ElageR.ini",
            "Ordner (auf dem Datenbankserver); Standard: [Backup] Ordner der ElageR.ini",
            "Dossier (sur le serveur de base de données) ; par défaut : [Backup] Ordner de ElageR.ini",
            "Carpeta (en el servidor de base de datos); por defecto: [Backup] Ordner de ElageR.ini",
            "Pasta (no servidor da base de dados); padrão: [Backup] Ordner do ElageR.ini",
        ],
    ),
    (
        "db backup/replace",
        [
            "Replace an earlier backup in the folder (only its files are removed)",
            "Frühere Sicherung im Ordner ersetzen (nur deren Dateien werden gelöscht)",
            "Remplacer une sauvegarde antérieure dans le dossier (seuls ses fichiers sont supprimés)",
            "Sustituir un respaldo anterior en la carpeta (solo se borran sus archivos)",
            "Substituir uma cópia anterior na pasta (só os seus ficheiros são apagados)",
        ],
    ),
    (
        "db restore",
        [
            "Restore a backup into an empty database of the same kind (ElagER must not run)",
            "Sicherung in eine leere Datenbank derselben Art zurückspielen (ElagER darf nicht laufen)",
            "Restaurer une sauvegarde dans une base de données vide du même type (ElagER ne doit pas tourner)",
            "Restaurar un respaldo en una base de datos vacía del mismo tipo (ElagER no debe estar en marcha)",
            "Restaurar uma cópia numa base de dados vazia do mesmo tipo (o ElagER não pode estar em funcionamento)",
        ],
    ),
    ("db restore/dir#value", FOLDER),
    (
        "db restore/dir",
        [
            "Folder of the backup on this computer",
            "Ordner der Sicherung auf diesem Rechner",
            "Dossier de la sauvegarde sur cet ordinateur",
            "Carpeta del respaldo en este equipo",
            "Pasta da cópia neste computador",
        ],
    ),
    (
        "new-db",
        [
            "Create a new, empty EleLa-compatible SQLite database",
            "Neue, leere EleLa-kompatible SQLite-Datenbank anlegen",
            "Créer une nouvelle base de données SQLite vide compatible avec EleLa",
            "Crear una base de datos SQLite nueva y vacía compatible con EleLa",
            "Criar uma base de dados SQLite nova e vazia compatível com o EleLa",
        ],
    ),
    ("new-db/path#value", ["PATH", "PFAD", "CHEMIN", "RUTA", "CAMINHO"]),
    (
        "new-db/path",
        [
            "File of the new database (must not exist yet)",
            "Datei der neuen Datenbank (darf noch nicht existieren)",
            "Fichier de la nouvelle base de données (ne doit pas encore exister)",
            "Archivo de la nueva base de datos (no debe existir todavía)",
            "Ficheiro da nova base de dados (ainda não pode existir)",
        ],
    ),
    (
        "status",
        [
            "List the running ElagER instances of this user",
            "Laufende ElagER-Instanzen dieses Benutzers auflisten",
            "Lister les instances ElagER en marche de cet utilisateur",
            "Listar las instancias de ElagER en marcha de este usuario",
            "Listar as instâncias do ElagER em funcionamento deste utilizador",
        ],
    ),
    (
        "open-url",
        [
            "Old place of the link helper, now `elager-cli open-url` (package elager-cli)",
            "Alter Ort des Link-Helfers, jetzt `elager-cli open-url` (Paket elager-cli)",
            "Ancien emplacement de l'assistant de liens, désormais `elager-cli open-url` (paquet elager-cli)",
            "Antiguo lugar del asistente de enlaces, ahora `elager-cli open-url` (paquete elager-cli)",
            "Antigo lugar do assistente de ligações, agora `elager-cli open-url` (pacote elager-cli)",
        ],
    ),
    ("open-url/url#value", URL),
    (
        "open-url/url",
        [
            "The link, e.g. elager://kicad?url=https%3A%2F%2Fserver%2Fdav%2F…",
            "Der Link, z. B. elager://kicad?url=https%3A%2F%2Fserver%2Fdav%2F…",
            "Le lien, p. ex. elager://kicad?url=https%3A%2F%2Fserver%2Fdav%2F…",
            "El enlace, p. ej. elager://kicad?url=https%3A%2F%2Fserver%2Fdav%2F…",
            "A ligação, p. ex. elager://kicad?url=https%3A%2F%2Fserver%2Fdav%2F…",
        ],
    ),
    (
        "user",
        [
            "Users of the GUI login (ElagER's own users with a role each)",
            "Benutzer der Anmeldung an der Oberfläche (ElagERs eigene Benutzer mit je einer Rolle)",
            "Utilisateurs de la connexion à l'interface (utilisateurs propres à ElagER, chacun avec un rôle)",
            "Usuarios del inicio de sesión de la interfaz (usuarios propios de ElagER, cada uno con un rol)",
            "Utilizadores do início de sessão da interface (utilizadores próprios do ElagER, cada um com um papel)",
        ],
    ),
    (
        "user add",
        [
            "Create a user; the password is read from the terminal (or the first line of stdin)",
            "Benutzer anlegen; das Kennwort wird am Terminal abgefragt (oder aus der ersten Zeile von stdin gelesen)",
            "Créer un utilisateur ; le mot de passe est lu au terminal (ou sur la première ligne de stdin)",
            "Crear un usuario; la contraseña se lee del terminal (o de la primera línea de stdin)",
            "Criar um utilizador; a palavra-passe é lida do terminal (ou da primeira linha do stdin)",
        ],
    ),
    ("user add/name#value", NAME),
    ("user add/name", USER_NAME),
    ("user add/role#value", ["ROLE", "ROLLE", "RÔLE", "ROL", "PAPEL"]),
    (
        "user add/role",
        [
            "Role (name), e.g. admin, lager, entwickler, buchhaltung, lesen. Default: admin for the first user, lesen afterwards",
            "Rolle (Name), z. B. admin, lager, entwickler, buchhaltung, lesen. Standard: admin für den ersten Benutzer, danach lesen",
            "Rôle (nom), p. ex. admin, lager, entwickler, buchhaltung, lesen. Par défaut : admin pour le premier utilisateur, ensuite lesen",
            "Rol (nombre), p. ej. admin, lager, entwickler, buchhaltung, lesen. Por defecto: admin para el primer usuario, después lesen",
            "Papel (nome), p. ex. admin, lager, entwickler, buchhaltung, lesen. Padrão: admin para o primeiro utilizador, depois lesen",
        ],
    ),
    (
        "user passwd",
        [
            "Set a new password (read from the terminal or stdin); open sessions end",
            "Neues Kennwort setzen (vom Terminal oder stdin gelesen); offene Sitzungen enden",
            "Définir un nouveau mot de passe (lu au terminal ou sur stdin) ; les sessions ouvertes prennent fin",
            "Establecer una contraseña nueva (leída del terminal o de stdin); las sesiones abiertas terminan",
            "Definir uma nova palavra-passe (lida do terminal ou do stdin); as sessões abertas terminam",
        ],
    ),
    ("user passwd/name#value", NAME),
    ("user passwd/name", USER_NAME),
    (
        "user list",
        [
            "List the users with role, state and last login",
            "Benutzer mit Rolle, Zustand und letzter Anmeldung auflisten",
            "Lister les utilisateurs avec rôle, état et dernière connexion",
            "Listar los usuarios con rol, estado y último inicio de sesión",
            "Listar os utilizadores com papel, estado e último início de sessão",
        ],
    ),
    (
        "user disable",
        [
            "Lock a user out; open sessions end",
            "Benutzer sperren; offene Sitzungen enden",
            "Bloquer un utilisateur ; les sessions ouvertes prennent fin",
            "Bloquear a un usuario; las sesiones abiertas terminan",
            "Bloquear um utilizador; as sessões abertas terminam",
        ],
    ),
    ("user disable/name#value", NAME),
    ("user disable/name", USER_NAME),
    (
        "user enable",
        [
            "Let a locked user in again",
            "Gesperrten Benutzer wieder freigeben",
            "Débloquer un utilisateur bloqué",
            "Desbloquear a un usuario bloqueado",
            "Desbloquear um utilizador bloqueado",
        ],
    ),
    ("user enable/name#value", NAME),
    ("user enable/name", USER_NAME),
];
