// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Help texts of `elager-cli` in English, German, French, Spanish and
//! Portuguese (ids: see `clihelp`). Wording follows the man pages
//! (man/elager-cli.1 and man/<lang>/elager-cli.1).

use crate::clihelp::Entry;

const URL: [&str; 5] = ["URL"; 5];
const NAME: [&str; 5] = ["NAME", "NAME", "NOM", "NOMBRE", "NOME"];
const FOLDER: [&str; 5] = ["DIR", "ORDNER", "DOSSIER", "CARPETA", "PASTA"];
const ID: [&str; 5] = ["ID"; 5];
const PROJECT_ID: [&str; 5] = ["Project ID", "Projekt-ID", "Identifiant du projet", "Identificador del proyecto", "Identificador do projeto"];
const VARIANT: [&str; 5] = [
    "Copy of a variant (branch variante/<name>) instead of the main line",
    "Kopie einer Variante (Zweig variante/<Name>) statt der Hauptlinie",
    "Copie d'une variante (branche variante/<nom>) au lieu de la ligne principale",
    "Copia de una variante (rama variante/<nombre>) en lugar de la línea principal",
    "Cópia de uma variante (ramo variante/<nome>) em vez da linha principal",
];

pub const TEXTS: &[Entry] = &[
    (
        "",
        [
            "ElagER workstation client: login to an ElagER server, link helper for KiCad, server administration",
            "ElagER-Arbeitsplatz: Anmeldung am ElagER-Server, Link-Helfer für KiCad, Verwaltung des Servers",
            "Poste de travail ElagER : connexion au serveur ElagER, assistant de liens pour KiCad, administration du serveur",
            "Puesto de trabajo ElagER: inicio de sesión en el servidor ElagER, asistente de enlaces para KiCad, administración del servidor",
            "Posto de trabalho ElagER: início de sessão no servidor ElagER, assistente de ligações para o KiCad, administração do servidor",
        ],
    ),
    (
        "#after",
        [
            "Exit status: 0 success, 1 error, 2 wrong command line, 3 not logged in or session expired, \
             4 not allowed, 5 server not reachable, 6 daemon already running",
            "Rückgabewerte: 0 in Ordnung, 1 Fehler, 2 Aufruf falsch, 3 nicht angemeldet oder Sitzung abgelaufen, \
             4 keine Berechtigung, 5 Server nicht erreichbar, 6 Daemon läuft bereits",
            "Codes de retour : 0 succès, 1 erreur, 2 ligne de commande incorrecte, 3 non connecté ou session expirée, \
             4 non autorisé, 5 serveur injoignable, 6 démon déjà en marche",
            "Estado de salida: 0 correcto, 1 error, 2 línea de órdenes incorrecta, 3 sin sesión o sesión caducada, \
             4 sin permiso, 5 servidor inalcanzable, 6 el demonio ya está en marcha",
            "Estado de saída: 0 sucesso, 1 erro, 2 linha de comando errada, 3 sem sessão ou sessão expirada, \
             4 sem permissão, 5 servidor inacessível, 6 o serviço já está a correr",
        ],
    ),
    ("/server#value", URL),
    (
        "/server",
        [
            "Address of the ElagER server (e.g. https://elager.example); otherwise the one of the login or [Server] Url of elager-cli.ini",
            "Adresse des ElagER-Servers (z. B. https://elager.example); sonst die der Anmeldung oder [Server] Url der elager-cli.ini",
            "Adresse du serveur ElagER (p. ex. https://elager.example) ; sinon celle de la connexion ou [Server] Url de elager-cli.ini",
            "Dirección del servidor ElagER (p. ej. https://elager.example); si no, la del inicio de sesión o [Server] Url de elager-cli.ini",
            "Endereço do servidor ElagER (p. ex. https://elager.example); senão o do início de sessão ou [Server] Url do elager-cli.ini",
        ],
    ),
    (
        "login",
        [
            "Log in to the server (like kinit): asks for the password and stores only a time-limited session, never the password",
            "Am Server anmelden (wie kinit): fragt das Kennwort ab und legt nur eine befristete Sitzung ab, nie das Kennwort",
            "Se connecter au serveur (comme kinit) : demande le mot de passe et ne garde qu'une session limitée dans le temps, jamais le mot de passe",
            "Iniciar sesión en el servidor (como kinit): pide la contraseña y guarda solo una sesión de duración limitada, nunca la contraseña",
            "Iniciar sessão no servidor (como o kinit): pede a palavra-passe e guarda apenas uma sessão de duração limitada, nunca a palavra-passe",
        ],
    ),
    ("login/user#value", NAME),
    (
        "login/user",
        [
            "ElagER user name (default: the one last logged in, else the login name on this computer)",
            "ElagER-Benutzername (Standard: der zuletzt angemeldete, sonst der Anmeldename am Rechner)",
            "Nom d'utilisateur ElagER (par défaut : le dernier connecté, sinon le nom de connexion sur cet ordinateur)",
            "Nombre de usuario de ElagER (por defecto: el último que inició sesión, si no, el nombre de inicio de sesión en este equipo)",
            "Nome de utilizador ElagER (padrão: o último que iniciou sessão, senão o nome de início de sessão neste computador)",
        ],
    ),
    (
        "status",
        [
            "Show login and daemon (like klist); exit status 3 without a valid session",
            "Anmeldung und Daemon anzeigen (wie klist); Rückgabewert 3 ohne gültige Sitzung",
            "Afficher la connexion et le démon (comme klist) ; code de retour 3 sans session valide",
            "Mostrar la sesión y el demonio (como klist); estado de salida 3 sin sesión válida",
            "Mostrar a sessão e o serviço (como o klist); estado de saída 3 sem sessão válida",
        ],
    ),
    (
        "logout",
        [
            "Log out (like kdestroy): end the session on the server and delete it here",
            "Abmelden (wie kdestroy): Sitzung auf dem Server beenden und hier löschen",
            "Se déconnecter (comme kdestroy) : terminer la session sur le serveur et la supprimer ici",
            "Cerrar sesión (como kdestroy): terminar la sesión en el servidor y borrarla aquí",
            "Terminar sessão (como o kdestroy): terminar a sessão no servidor e apagá-la aqui",
        ],
    ),
    (
        "daemon",
        [
            "Run the daemon in the foreground (the user unit elager-cli.service does this)",
            "Den Daemon im Vordergrund starten (das macht die Benutzer-Unit elager-cli.service)",
            "Exécuter le démon au premier plan (c'est ce que fait l'unité utilisateur elager-cli.service)",
            "Ejecutar el demonio en primer plano (lo hace la unidad de usuario elager-cli.service)",
            "Executar o serviço em primeiro plano (é o que faz a unidade de utilizador elager-cli.service)",
        ],
    ),
    (
        "open-url",
        [
            "Open an elager:// link (KiCad project from the ElagER server); called by the desktop for links \
             from the browser. With project=<ID> the daemon locks the project, fetches it with git and uploads \
             it again after KiCad; with variant=<name> a variant (branch variante/<name>, own lock and copy); with readonly=1 (or --read-only) read-only, without a lock",
            "Einen elager://-Link öffnen (KiCad-Projekt vom ElagER-Server); vom Desktop für Links aus dem Browser \
             aufgerufen. Mit project=<ID> sperrt der Daemon das Projekt, holt es per Git und lädt es nach KiCad \
             wieder hoch; mit variant=<Name> eine Variante (Zweig variante/<Name>, eigene Sperre und Kopie); mit readonly=1 (oder --read-only) nur lesend, ohne Sperre",
            "Ouvrir un lien elager:// (projet KiCad du serveur ElagER) ; appelé par le bureau pour les liens du \
             navigateur. Avec project=<ID>, le démon verrouille le projet, le récupère avec git et le renvoie \
             après KiCad ; avec variant=<nom> une variante (branche variante/<nom>, verrou et copie propres) ; avec readonly=1 (ou --read-only) en lecture seule, sans verrou",
            "Abrir un enlace elager:// (proyecto KiCad del servidor ElagER); lo llama el escritorio para enlaces \
             del navegador. Con project=<ID> el demonio bloquea el proyecto, lo trae con git y lo vuelve a subir \
             tras KiCad; con variant=<nombre> una variante (rama variante/<nombre>, bloqueo y copia propios); con readonly=1 (o --read-only) solo lectura, sin bloqueo",
            "Abrir uma ligação elager:// (projeto KiCad do servidor ElagER); chamado pelo ambiente de trabalho \
             para ligações do navegador. Com project=<ID> o serviço bloqueia o projeto, obtém-no com git e \
             volta a enviá-lo depois do KiCad; com variant=<nome> uma variante (ramo variante/<nome>, bloqueio e cópia próprios); com readonly=1 (ou --read-only) só leitura, sem bloqueio",
        ],
    ),
    (
        "open-url/read_only",
        [
            "Read only: own copy without a lock, deleted after KiCad, never uploaded (also for a project someone else is editing right now)",
            "Nur lesen: eigene Kopie ohne Sperre, wird nach KiCad gelöscht, nie hochgeladen (auch für ein Projekt, das jemand anderes gerade bearbeitet)",
            "Lecture seule : copie propre sans verrou, supprimée après KiCad, jamais envoyée (aussi pour un projet qu'une autre personne modifie en ce moment)",
            "Solo lectura: copia propia sin bloqueo, se borra tras KiCad, nunca se sube (también para un proyecto que otra persona está editando)",
            "Só leitura: cópia própria sem bloqueio, apagada depois do KiCad, nunca enviada (também para um projeto que outra pessoa está a editar)",
        ],
    ),
    ("open-url/url#value", URL),
    (
        "open-url/url",
        [
            "The link, e.g. elager://kicad?url=https%3A%2F%2Fserver%2Fdav%2F…&project=12",
            "Der Link, z. B. elager://kicad?url=https%3A%2F%2Fserver%2Fdav%2F…&project=12",
            "Le lien, p. ex. elager://kicad?url=https%3A%2F%2Fserver%2Fdav%2F…&project=12",
            "El enlace, p. ej. elager://kicad?url=https%3A%2F%2Fserver%2Fdav%2F…&project=12",
            "A ligação, p. ex. elager://kicad?url=https%3A%2F%2Fserver%2Fdav%2F…&project=12",
        ],
    ),
    (
        "library",
        [
            "Your own KiCad libraries (git clone, synchronised by the daemon after saving)",
            "Die eigenen KiCad-Bibliotheken (Git-Klon, vom Daemon nach dem Speichern abgeglichen)",
            "Vos propres bibliothèques KiCad (clone git, synchronisé par le démon après l'enregistrement)",
            "Las bibliotecas KiCad propias (clon git, sincronizado por el demonio tras guardar)",
            "As bibliotecas KiCad próprias (clone git, sincronizado pelo serviço depois de guardar)",
        ],
    ),
    (
        "library clone",
        [
            "Clone the server's library into the folder ([Bibliothek] Ordner, default ~/.local/share/elager-cli/library); the daemon also does this by itself",
            "Die Bibliothek des Servers in den Ordner klonen ([Bibliothek] Ordner, Standard ~/.local/share/elager-cli/library); macht der Daemon auch von selbst",
            "Cloner la bibliothèque du serveur dans le dossier ([Bibliothek] Ordner, par défaut ~/.local/share/elager-cli/library) ; le démon le fait aussi de lui-même",
            "Clonar la biblioteca del servidor en la carpeta ([Bibliothek] Ordner, por defecto ~/.local/share/elager-cli/library); el demonio también lo hace por sí solo",
            "Clonar a biblioteca do servidor para a pasta ([Bibliothek] Ordner, padrão ~/.local/share/elager-cli/library); o serviço também o faz sozinho",
        ],
    ),
    (
        "library status",
        [
            "Folder, state compared with the server, changes, conflict",
            "Ordner, Stand gegenüber dem Server, Änderungen, Konflikt",
            "Dossier, état par rapport au serveur, modifications, conflit",
            "Carpeta, estado frente al servidor, cambios, conflicto",
            "Pasta, estado face ao servidor, alterações, conflito",
        ],
    ),
    (
        "library sync",
        [
            "Synchronise now: commit, fetch, upload; lifts the stop after a resolved conflict",
            "Jetzt abgleichen: committen, holen, hochladen; hebt nach gelöstem Konflikt den Stopp auf",
            "Synchroniser maintenant : commit, récupération, envoi ; lève l'arrêt après un conflit résolu",
            "Sincronizar ahora: commit, traer, subir; quita la parada tras un conflicto resuelto",
            "Sincronizar agora: commit, obter, enviar; levanta a paragem depois de um conflito resolvido",
        ],
    ),
    (
        "library import",
        [
            "Copy an existing library folder into the clone and upload it",
            "Einen vorhandenen Bibliotheksordner in den Klon kopieren und hochladen",
            "Copier un dossier de bibliothèque existant dans le clone et l'envoyer",
            "Copiar una carpeta de biblioteca existente al clon y subirla",
            "Copiar uma pasta de biblioteca existente para o clone e enviá-la",
        ],
    ),
    ("library import/ordner#value", FOLDER),
    (
        "library import/ordner",
        [
            "The folder with the libraries (symbols, footprints, 3D models)",
            "Der Ordner mit den Bibliotheken (Symbole, Footprints, 3D-Modelle)",
            "Le dossier contenant les bibliothèques (symboles, empreintes, modèles 3D)",
            "La carpeta con las bibliotecas (símbolos, huellas, modelos 3D)",
            "A pasta com as bibliotecas (símbolos, footprints, modelos 3D)",
        ],
    ),
    (
        "library setup",
        [
            "Set up KiCad for the library: path variable ELAGER_LIB and the symbol and footprint libraries of \
             the clone in the global library tables; entries whose library no longer exists in the clone are \
             removed. Without --apply it only shows what would change",
            "KiCad auf die Bibliothek einrichten: Pfadvariable ELAGER_LIB und die Symbol- und \
             Footprint-Bibliotheken des Klons in den globalen Bibliothekstabellen; Einträge, deren Bibliothek \
             es im Klon nicht mehr gibt, werden entfernt. Ohne --apply wird nur gezeigt, was sich ändern würde",
            "Configurer KiCad pour la bibliothèque : variable de chemin ELAGER_LIB et bibliothèques de symboles \
             et d'empreintes du clone dans les tables de bibliothèques globales ; les entrées dont la \
             bibliothèque n'existe plus dans le clone sont retirées. Sans --apply, montre seulement ce qui \
             changerait",
            "Configurar KiCad para la biblioteca: variable de ruta ELAGER_LIB y las bibliotecas de símbolos y \
             huellas del clon en las tablas de bibliotecas globales; se quitan las entradas cuya biblioteca ya \
             no existe en el clon. Sin --apply solo muestra lo que cambiaría",
            "Configurar o KiCad para a biblioteca: variável de caminho ELAGER_LIB e as bibliotecas de símbolos \
             e footprints do clone nas tabelas de bibliotecas globais; as entradas cuja biblioteca já não \
             existe no clone são removidas. Sem --apply só mostra o que mudaria",
        ],
    ),
    (
        "library setup/dry_run",
        [
            "Only show what would change (default)",
            "Nur zeigen, was sich ändern würde (Standard)",
            "Montrer seulement ce qui changerait (par défaut)",
            "Solo mostrar lo que cambiaría (por defecto)",
            "Só mostrar o que mudaria (padrão)",
        ],
    ),
    (
        "library setup/apply",
        [
            "Change: back up each file, then write atomically (not while KiCad is running)",
            "Ändern: Sicherung jeder Datei, dann atomar schreiben (nicht, solange KiCad läuft)",
            "Modifier : sauvegarde de chaque fichier, puis écriture atomique (pas tant que KiCad tourne)",
            "Cambiar: copia de seguridad de cada archivo y escritura atómica (no mientras KiCad esté en marcha)",
            "Alterar: cópia de segurança de cada ficheiro, depois escrita atómica (não enquanto o KiCad corre)",
        ],
    ),
    ("library setup/kicad_version#value", ["X.Y"; 5]),
    (
        "library setup/kicad_version",
        [
            "KiCad version of the settings (e.g. 9.0); otherwise from kicad-cli or the newest folder",
            "KiCad-Version der Einstellungen (z. B. 9.0); sonst von kicad-cli oder der neueste Ordner",
            "Version KiCad des réglages (p. ex. 9.0) ; sinon celle de kicad-cli ou le dossier le plus récent",
            "Versión de KiCad de la configuración (p. ej. 9.0); si no, la de kicad-cli o la carpeta más reciente",
            "Versão do KiCad das definições (p. ex. 9.0); senão a do kicad-cli ou a pasta mais recente",
        ],
    ),
    (
        "library setup/kicad_closed",
        [
            "Confirms that no KiCad program is running – only needed where elager-cli cannot list the processes",
            "Bestätigt, dass kein KiCad-Programm läuft – nur nötig, wo elager-cli die Prozesse nicht auflisten kann",
            "Confirme qu'aucun programme KiCad ne tourne – nécessaire seulement là où elager-cli ne peut pas lister les processus",
            "Confirma que ningún programa de KiCad está en marcha – solo hace falta donde elager-cli no puede listar los procesos",
            "Confirma que nenhum programa do KiCad está a correr – só é preciso onde o elager-cli não consegue listar os processos",
        ],
    ),
    (
        "library setup/keep_stale",
        [
            "Keep entries with ${ELAGER_LIB} whose library no longer exists in the clone (otherwise they are removed)",
            "Einträge mit ${ELAGER_LIB}, deren Bibliothek es im Klon nicht mehr gibt, stehen lassen (sonst werden sie entfernt)",
            "Garder les entrées avec ${ELAGER_LIB} dont la bibliothèque n'existe plus dans le clone (sinon elles sont retirées)",
            "Conservar las entradas con ${ELAGER_LIB} cuya biblioteca ya no existe en el clon (si no, se quitan)",
            "Manter as entradas com ${ELAGER_LIB} cuja biblioteca já não existe no clone (senão são removidas)",
        ],
    ),
    (
        "library httplib",
        [
            "Set up the stock as KiCad HTTP library: fetch the file ElagER.kicad_httplib with the own read key \
             from the server and register it as symbol library \"ElagER\" (type HTTP) in the global sym-lib-table. \
             Without --apply it only shows what would change",
            "Das Lager als KiCad-HTTP-Bibliothek einrichten: die Datei ElagER.kicad_httplib mit dem eigenen \
             Lese-Schlüssel vom Server holen und als Symbolbibliothek „ElagER“ (Typ HTTP) in die globale \
             sym-lib-table eintragen. Ohne --apply wird nur gezeigt, was sich ändern würde",
            "Configurer le stock comme bibliothèque HTTP KiCad : récupérer sur le serveur le fichier \
             ElagER.kicad_httplib avec sa propre clé de lecture et l'inscrire comme bibliothèque de symboles \
             « ElagER » (type HTTP) dans la sym-lib-table globale. Sans --apply, montre seulement ce qui changerait",
            "Configurar el almacén como biblioteca HTTP de KiCad: obtener del servidor el archivo \
             ElagER.kicad_httplib con la propia clave de lectura e inscribirlo como biblioteca de símbolos \
             «ElagER» (tipo HTTP) en la sym-lib-table global. Sin --apply solo muestra lo que cambiaría",
            "Configurar o armazém como biblioteca HTTP do KiCad: obter do servidor o ficheiro \
             ElagER.kicad_httplib com a própria chave de leitura e registá-lo como biblioteca de símbolos \
             «ElagER» (tipo HTTP) na sym-lib-table global. Sem --apply só mostra o que mudaria",
        ],
    ),
    (
        "library httplib/dry_run",
        [
            "Only show what would change (default)",
            "Nur zeigen, was sich ändern würde (Standard)",
            "Montrer seulement ce qui changerait (par défaut)",
            "Solo mostrar lo que cambiaría (por defecto)",
            "Só mostrar o que mudaria (padrão)",
        ],
    ),
    (
        "library httplib/apply",
        [
            "Write the file and register it (backup of the table; not while KiCad is running)",
            "Datei schreiben und eintragen (Sicherung der Tabelle; nicht, solange KiCad läuft)",
            "Écrire le fichier et l'inscrire (sauvegarde de la table ; pas tant que KiCad tourne)",
            "Escribir el archivo e inscribirlo (copia de seguridad de la tabla; no mientras KiCad esté en marcha)",
            "Escrever o ficheiro e registá-lo (cópia de segurança da tabela; não enquanto o KiCad corre)",
        ],
    ),
    ("library httplib/kicad_version#value", ["X.Y"; 5]),
    (
        "library httplib/kicad_version",
        [
            "KiCad version of the settings (e.g. 9.0); otherwise from kicad-cli or the newest folder",
            "KiCad-Version der Einstellungen (z. B. 9.0); sonst von kicad-cli oder der neueste Ordner",
            "Version KiCad des réglages (p. ex. 9.0) ; sinon celle de kicad-cli ou le dossier le plus récent",
            "Versión de KiCad de la configuración (p. ej. 9.0); si no, la de kicad-cli o la carpeta más reciente",
            "Versão do KiCad das definições (p. ex. 9.0); senão a do kicad-cli ou a pasta mais recente",
        ],
    ),
    (
        "library httplib/kicad_closed",
        [
            "Confirms that no KiCad program is running – only needed where elager-cli cannot list the processes",
            "Bestätigt, dass kein KiCad-Programm läuft – nur nötig, wo elager-cli die Prozesse nicht auflisten kann",
            "Confirme qu'aucun programme KiCad ne tourne – nécessaire seulement là où elager-cli ne peut pas lister les processus",
            "Confirma que ningún programa de KiCad está en marcha – solo hace falta donde elager-cli no puede listar los procesos",
            "Confirma que nenhum programa do KiCad está a correr – só é preciso onde o elager-cli não consegue listar os processos",
        ],
    ),
    (
        "projects",
        [
            "Project copies that could not be uploaded after KiCad",
            "Projektkopien, die nach KiCad nicht hochgeladen werden konnten",
            "Copies de projets qui n'ont pas pu être envoyées après KiCad",
            "Copias de proyectos que no se pudieron subir tras KiCad",
            "Cópias de projetos que não puderam ser enviadas depois do KiCad",
        ],
    ),
    (
        "projects status",
        [
            "Project copies of this workstation with their state (open, not uploaded, error)",
            "Projektkopien dieses Arbeitsplatzes mit Zustand (offen, nicht hochgeladen, Fehler)",
            "Copies de projets de ce poste avec leur état (ouverte, pas envoyée, erreur)",
            "Copias de proyectos de este puesto con su estado (abierta, sin subir, error)",
            "Cópias de projetos deste posto com o seu estado (aberta, não enviada, erro)",
        ],
    ),
    (
        "projects push",
        [
            "Upload a copy now, release the lock and delete the copy",
            "Eine Kopie jetzt hochladen, Sperre freigeben und Kopie löschen",
            "Envoyer une copie maintenant, libérer le verrou et supprimer la copie",
            "Subir una copia ahora, liberar el bloqueo y borrar la copia",
            "Enviar uma cópia agora, libertar o bloqueio e apagar a cópia",
        ],
    ),
    ("projects push/id#value", ID),
    ("projects push/id", PROJECT_ID),
    ("projects push/variant#value", NAME),
    ("projects push/variant", VARIANT),
    (
        "projects discard",
        [
            "Discard a copy: release the lock and delete the copy including changes not uploaded; without a copy, the copies moved aside",
            "Eine Kopie verwerfen: Sperre freigeben und Kopie samt nicht hochgeladener Änderungen löschen; ohne Kopie die beiseitegelegten Kopien",
            "Abandonner une copie : libérer le verrou et supprimer la copie avec les modifications non envoyées ; sans copie, les copies mises de côté",
            "Descartar una copia: liberar el bloqueo y borrar la copia con los cambios no subidos; sin copia, las copias apartadas",
            "Descartar uma cópia: libertar o bloqueio e apagar a cópia com as alterações não enviadas; sem cópia, as cópias postas de lado",
        ],
    ),
    ("projects discard/id#value", ID),
    ("projects discard/id", PROJECT_ID),
    ("projects discard/variant#value", NAME),
    ("projects discard/variant", VARIANT),
    (
        "projects discard/yes",
        ["Without asking", "Ohne Rückfrage", "Sans demander de confirmation", "Sin preguntar", "Sem perguntar"],
    ),
    (
        "projects discard/force",
        [
            "Delete copies moved aside also when they hold commits not uploaded",
            "Beiseitegelegte Kopien auch mit nicht hochgeladenen Commits löschen",
            "Supprimer les copies mises de côté même avec des commits non envoyés",
            "Borrar las copias apartadas aunque tengan commits no subidos",
            "Apagar as cópias postas de lado mesmo com commits não enviados",
        ],
    ),
    (
        "register-url",
        [
            r"Register this elager-cli as the opener of the user's elager:// links (Windows: HKCU\Software\Classes\elager, macOS: app ElageR-Link.app with LaunchServices, Linux: xdg-mime for elager-cli-url.desktop)",
            r"Diesen elager-cli als Öffner der elager://-Links des Benutzers eintragen (Windows: HKCU\Software\Classes\elager, macOS: App ElageR-Link.app bei LaunchServices, Linux: xdg-mime für elager-cli-url.desktop)",
            r"Faire de cet elager-cli le gestionnaire des liens elager:// de l'utilisateur (Windows : HKCU\Software\Classes\elager, macOS : app ElageR-Link.app auprès de LaunchServices, Linux : xdg-mime pour elager-cli-url.desktop)",
            r"Registrar este elager-cli como gestor de los enlaces elager:// del usuario (Windows: HKCU\Software\Classes\elager, macOS: app ElageR-Link.app en LaunchServices, Linux: xdg-mime para elager-cli-url.desktop)",
            r"Registar este elager-cli como gestor das ligações elager:// do utilizador (Windows: HKCU\Software\Classes\elager, macOS: app ElageR-Link.app no LaunchServices, Linux: xdg-mime para elager-cli-url.desktop)",
        ],
    ),
    (
        "register-url/remove",
        [
            "Remove the entry again (Windows, macOS)",
            "Den Eintrag wieder entfernen (Windows, macOS)",
            "Retirer à nouveau l'entrée (Windows, macOS)",
            "Quitar de nuevo el registro (Windows, macOS)",
            "Remover de novo o registo (Windows, macOS)",
        ],
    ),
    (
        "autostart",
        [
            r"Start the daemon at every login (Windows: HKCU\…\Run, macOS: LaunchAgent, Linux: systemd user unit elager-cli.service)",
            r"Den Daemon bei jeder Anmeldung starten (Windows: HKCU\…\Run, macOS: LaunchAgent, Linux: systemd-Benutzer-Unit elager-cli.service)",
            r"Démarrer le démon à chaque ouverture de session (Windows : HKCU\…\Run, macOS : LaunchAgent, Linux : unité utilisateur systemd elager-cli.service)",
            r"Iniciar el demonio en cada inicio de sesión (Windows: HKCU\…\Run, macOS: LaunchAgent, Linux: unidad de usuario de systemd elager-cli.service)",
            r"Iniciar o serviço em cada início de sessão (Windows: HKCU\…\Run, macOS: LaunchAgent, Linux: unidade de utilizador systemd elager-cli.service)",
        ],
    ),
    ("autostart/action#value", ["ACTION", "AKTION", "ACTION", "ACCIÓN", "AÇÃO"]),
    (
        "autostart/action",
        [
            "on: switch on and start now, off: switch off, status: show",
            "on: einschalten und jetzt starten, off: ausschalten, status: anzeigen",
            "on : activer et démarrer maintenant, off : désactiver, status : afficher",
            "on: activar e iniciar ahora, off: desactivar, status: mostrar",
            "on: ativar e iniciar já, off: desativar, status: mostrar",
        ],
    ),
    (
        "server",
        [
            "Administer the ElagER server (status and reload: right “Einstellungen”)",
            "Den ElagER-Server verwalten (Status und Neu laden: Recht „Einstellungen“)",
            "Administrer le serveur ElagER (état et rechargement : droit « Einstellungen »)",
            "Administrar el servidor ElagER (estado y recarga: derecho «Einstellungen»)",
            "Administrar o servidor ElagER (estado e recarga: direito «Einstellungen»)",
        ],
    ),
    (
        "server status",
        [
            "State of the server: version, uptime, database, sessions, locks",
            "Zustand des Servers: Version, Laufzeit, Datenbank, Sitzungen, Sperren",
            "État du serveur : version, durée de fonctionnement, base de données, sessions, verrous",
            "Estado del servidor: versión, tiempo en marcha, base de datos, sesiones, bloqueos",
            "Estado do servidor: versão, tempo em funcionamento, base de dados, sessões, bloqueios",
        ],
    ),
    (
        "server reload",
        [
            "Reload the configuration: applies what can change while running and names the keys that need a restart",
            "Konfiguration neu laden: übernimmt, was im Betrieb änderbar ist, und nennt die Schlüssel, die einen Neustart brauchen",
            "Relire la configuration : applique ce qui peut changer en marche et nomme les clés qui demandent un redémarrage",
            "Volver a leer la configuración: aplica lo que puede cambiar en marcha y nombra las claves que necesitan un reinicio",
            "Voltar a ler a configuração: aplica o que pode mudar em funcionamento e indica as chaves que precisam de reinício",
        ],
    ),
    (
        "server unlock",
        [
            "Release the lock of a project folder (own: right “Projekte”, of others: “Benutzer”)",
            "Sperre eines Projektordners aufheben (eigene: Recht „Projekte“, fremde: „Benutzer“)",
            "Lever le verrou d'un dossier de projet (le sien : droit « Projekte », celui d'autrui : « Benutzer »)",
            "Quitar el bloqueo de una carpeta de proyecto (propio: derecho «Projekte», ajeno: «Benutzer»)",
            "Levantar o bloqueio de uma pasta de projeto (próprio: direito «Projekte», alheio: «Benutzer»)",
        ],
    ),
    ("server unlock/target#value", ["ID|PATH", "ID|PFAD", "ID|CHEMIN", "ID|RUTA", "ID|CAMINHO"]),
    (
        "server unlock/target",
        [
            "Project ID or path of the folder below /dav/ (also as a full address)",
            "Projekt-ID oder Pfad des Ordners unter /dav/ (auch als volle Adresse)",
            "Identifiant du projet ou chemin du dossier sous /dav/ (aussi en adresse complète)",
            "Identificador del proyecto o ruta de la carpeta bajo /dav/ (también como dirección completa)",
            "Identificador do projeto ou caminho da pasta em /dav/ (também como endereço completo)",
        ],
    ),
    (
        "server unlock/force",
        [
            "Also release a lock that was taken on another workstation",
            "Auch eine Sperre aufheben, die an einem anderen Arbeitsplatz genommen wurde",
            "Lever aussi un verrou pris sur un autre poste",
            "Quitar también un bloqueo tomado en otro puesto",
            "Levantar também um bloqueio feito noutro posto",
        ],
    ),
];
