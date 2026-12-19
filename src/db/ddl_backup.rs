// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the backup procedure `elager_backup` (extension v42; the CLI side is
//! `db::backup`, `elager db backup` / `elager db restore`).
//!
//! * PostgreSQL: function `elager_backup(dir text) RETURNS text`, called as
//!   `SELECT elager_backup('<dir>')`. SECURITY INVOKER: the caller needs the
//!   right to write server files (superuser or role `pg_write_server_files`).
//!   `EXECUTE` is revoked from PUBLIC, so only the owner (the database user that
//!   installed the extension) and roles it grants it to may call it.
//!   It first replaces a `MANIFEST` of an earlier run by one with `complete=0`
//!   (COPY TO is not undone by a rollback).
//! * MySQL/MariaDB: procedure `elager_backup(IN dir VARCHAR(500))`, called as
//!   `CALL elager_backup('<dir>')`. SQL SECURITY INVOKER: the caller needs the
//!   FILE privilege, and `secure_file_priv` must allow the folder. MySQL has no
//!   PUBLIC grant: callers are the users with EXECUTE on the database. It stops
//!   (nothing of that table written, no MANIFEST) when a line would exceed
//!   `max_allowed_packet` (HEX/CONCAT return NULL there), and when the caller
//!   sees fewer routine definitions or triggers than `elager_backup_objects`
//!   (SQL SECURITY DEFINER) counts for the installing user.
//! * SQLite: nothing in the database; `elager db backup` writes the same folder
//!   itself.
//!
//! Both write into the existing folder `dir` on the database server: one CSV
//! file per table (`<table>.csv`, lower case), `schema.txt` and, last, the
//! manifest `MANIFEST` with `complete=1`. Without that line a folder is no
//! complete backup. The file formats are described in `db::backup`.
//!
//! Consistency: PostgreSQL reads everything in the caller's transaction; under
//! REPEATABLE READ or SERIALIZABLE (as `elager db backup` calls it) that is one
//! snapshot, under READ COMMITTED (a plain `SELECT` in psql) the function first
//! takes SHARE locks on all tables (writers wait until it is done).
//! MySQL/MariaDB: `START TRANSACTION WITH CONSISTENT SNAPSHOT` under REPEATABLE
//! READ inside the procedure (InnoDB tables only; call it outside a transaction).
//!
//! The directory argument is checked in the database as well as in the CLI
//! (absolute path, no quotes, semicolons, control characters or `..`); file
//! names are put together from it and from table names that must match
//! `[A-Za-z0-9_]+`, and go into the statements quoted (`format('%L')`,
//! `QUOTE()`).

use super::Backend;

/// Format version of the backup folder (`format=` in the manifest).
pub const FORMAT: u32 = 1;

/// The PostgreSQL function (one statement).
const PG_FUNCTION: &str = r#"CREATE OR REPLACE FUNCTION elager_backup(dir text) RETURNS text LANGUAGE plpgsql AS $fn$
DECLARE
  d text;
  ns oid;
  t record;
  c record;
  coldefs text;
  cols text;
  ord text;
  n bigint;
  lv bigint;
  called boolean;
  s text;
  total bigint := 0;
  ntab integer := 0;
  elela text;
  ddl text;
  tablines text[] := ARRAY[]::text[];
  pre text[] := ARRAY[]::text[];
  p_con text[] := ARRAY[]::text[];
  p_idx text[] := ARRAY[]::text[];
  p_fk text[] := ARRAY[]::text[];
  p_view text[] := ARRAY[]::text[];
  p_trg text[] := ARRAY[]::text[];
  p_seq text[] := ARRAY[]::text[];
  phases text[];
  stmts text[];
  manifest text[];
BEGIN
  IF dir IS NULL OR length(dir) > 400 OR dir !~ '^(/|[A-Za-z]:[\\/])'
     OR dir ~ '[''";`[:cntrl:]]' OR dir ~ '(^|[\\/])\.\.([\\/]|$)' THEN
    RAISE EXCEPTION 'elager_backup: Ordner % ist ungültig: absoluter Pfad ohne Anführungszeichen, Semikolon, Steuerzeichen und ".." nötig', coalesce(quote_literal(dir), 'NULL')
      USING ERRCODE = '22023';
  END IF;
  d := rtrim(dir, '/\');
  IF d = '' OR d ~ '^[A-Za-z]:$' THEN
    RAISE EXCEPTION 'elager_backup: das Wurzelverzeichnis ist kein Sicherungsordner' USING ERRCODE = '22023';
  END IF;
  SELECT oid INTO ns FROM pg_namespace WHERE nspname = current_schema();

  IF EXISTS (SELECT 1 FROM pg_class WHERE relnamespace = ns AND relkind = 'r' AND relname !~ '^[A-Za-z0-9_]+$') THEN
    RAISE EXCEPTION 'elager_backup: Tabellennamen mit anderen Zeichen als A-Z, a-z, 0-9 und _ werden nicht unterstützt' USING ERRCODE = '0A000';
  END IF;

  -- COPY TO files is not undone by a rollback: before anything else, replace a
  -- MANIFEST of an earlier run by one with complete=0, so a run that fails from
  -- here on leaves no folder marked complete. It lists the tables (rows=0 until
  -- the end), so `elager db backup --replace` knows which files it may remove.
  manifest := ARRAY['format=1', 'backend=postgresql']
    || coalesce((SELECT array_agg(format('table=%s;rows=0', relname) ORDER BY relname) FROM pg_class
         WHERE relnamespace = ns AND relkind = 'r' AND relname <> 'elager_temp'), ARRAY[]::text[])
    || ARRAY['schema=schema.txt', 'complete=0'];
  EXECUTE format('COPY (SELECT x.l FROM unnest(%L::text[]) WITH ORDINALITY AS x(l, n) ORDER BY x.n) TO %L',
    manifest, d || '/MANIFEST');

  -- one view of the data: a snapshot (REPEATABLE READ, SERIALIZABLE) or SHARE locks
  IF current_setting('transaction_isolation') NOT IN ('repeatable read', 'serializable') THEN
    SELECT string_agg(format('%I', relname), ', ') INTO s FROM pg_class
      WHERE relnamespace = ns AND relkind = 'r' AND relname <> 'elager_temp';
    IF s IS NOT NULL THEN
      PERFORM set_config('lock_timeout', '30s', true);
      EXECUTE 'LOCK TABLE ' || s || ' IN SHARE MODE';
    END IF;
  END IF;
  PERFORM set_config('bytea_output', 'hex', true);
  PERFORM set_config('DateStyle', 'ISO, YMD', true);
  PERFORM set_config('IntervalStyle', 'postgres', true);

  -- sequences (not those of identity columns), their state and owner column
  FOR t IN SELECT c2.oid, c2.relname, q.seqtypid, q.seqstart, q.seqincrement, q.seqmax, q.seqmin, q.seqcache, q.seqcycle
      FROM pg_class c2 JOIN pg_sequence q ON q.seqrelid = c2.oid
      WHERE c2.relnamespace = ns AND c2.relkind = 'S'
        AND NOT EXISTS (SELECT 1 FROM pg_depend dp WHERE dp.classid = 'pg_class'::regclass AND dp.objid = c2.oid AND dp.deptype = 'i')
      ORDER BY c2.relname
  LOOP
    pre := pre || format('CREATE SEQUENCE %I AS %s INCREMENT BY %s MINVALUE %s MAXVALUE %s START WITH %s CACHE %s%s',
      t.relname, format_type(t.seqtypid, NULL), t.seqincrement, t.seqmin, t.seqmax, t.seqstart, t.seqcache,
      CASE WHEN t.seqcycle THEN ' CYCLE' ELSE '' END);
    EXECUTE format('SELECT last_value, is_called FROM %I', t.relname) INTO lv, called;
    p_seq := p_seq || format('SELECT setval(%L, %s, %s)', quote_ident(t.relname), lv, CASE WHEN called THEN 'true' ELSE 'false' END);
    SELECT format('ALTER SEQUENCE %I OWNED BY %I.%I', t.relname, tc.relname, a.attname) INTO s
      FROM pg_depend dp JOIN pg_class tc ON tc.oid = dp.refobjid
      JOIN pg_attribute a ON a.attrelid = dp.refobjid AND a.attnum = dp.refobjsubid
      WHERE dp.classid = 'pg_class'::regclass AND dp.objid = t.oid AND dp.refclassid = 'pg_class'::regclass AND dp.deptype = 'a'
      LIMIT 1;
    IF s IS NOT NULL THEN
      p_seq := p_seq || s;
    END IF;
  END LOOP;

  -- functions and procedures of this schema (not those of an extension)
  FOR t IN SELECT p.oid FROM pg_proc p WHERE p.pronamespace = ns AND p.prokind IN ('f', 'p')
      AND NOT EXISTS (SELECT 1 FROM pg_depend dp WHERE dp.classid = 'pg_proc'::regclass AND dp.objid = p.oid AND dp.deptype = 'e')
      ORDER BY p.proname, p.oid
  LOOP
    pre := pre || pg_get_functiondef(t.oid);
  END LOOP;

  -- tables: definition, data, constraints, indexes, triggers
  FOR t IN SELECT c2.oid, c2.relname FROM pg_class c2
      WHERE c2.relnamespace = ns AND c2.relkind = 'r' AND c2.relname <> 'elager_temp'
      ORDER BY c2.relname
  LOOP
    SELECT string_agg(format('%I %s%s%s%s', a.attname, format_type(a.atttypid, a.atttypmod),
        CASE WHEN a.attcollation <> 0 AND a.attcollation <> ty.typcollation THEN
          (SELECT format(' COLLATE %I.%I', cn.nspname, co.collname) FROM pg_collation co JOIN pg_namespace cn ON cn.oid = co.collnamespace WHERE co.oid = a.attcollation)
        ELSE '' END,
        CASE WHEN a.attidentity = 'a' THEN ' GENERATED ALWAYS AS IDENTITY'
             WHEN a.attidentity = 'd' THEN ' GENERATED BY DEFAULT AS IDENTITY'
             WHEN a.attgenerated = 's' THEN ' GENERATED ALWAYS AS (' || pg_get_expr(ad.adbin, ad.adrelid) || ') STORED'
             WHEN ad.adbin IS NOT NULL THEN ' DEFAULT ' || pg_get_expr(ad.adbin, ad.adrelid)
             ELSE '' END,
        CASE WHEN a.attnotnull THEN ' NOT NULL' ELSE '' END), ', ' ORDER BY a.attnum),
      string_agg(format('%I', a.attname), ', ' ORDER BY a.attnum) FILTER (WHERE a.attgenerated = '')
      INTO coldefs, cols
      FROM pg_attribute a JOIN pg_type ty ON ty.oid = a.atttypid
      LEFT JOIN pg_attrdef ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum
      WHERE a.attrelid = t.oid AND a.attnum > 0 AND NOT a.attisdropped;
    IF cols IS NULL THEN
      RAISE EXCEPTION 'elager_backup: Tabelle % hat keine Spalten', t.relname USING ERRCODE = '0A000';
    END IF;
    pre := pre || format('CREATE TABLE %I (%s)', t.relname, coldefs);

    SELECT string_agg(format('%I', a.attname), ', ' ORDER BY k.ord) INTO ord
      FROM pg_index i CROSS JOIN LATERAL unnest(i.indkey::int2[]) WITH ORDINALITY AS k(attnum, ord)
      JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = k.attnum
      WHERE i.indrelid = t.oid AND i.indisprimary;
    IF ord IS NULL THEN
      ord := 'elager_r::text';
    END IF;
    EXECUTE format('SELECT count(*) FROM %I', t.relname) INTO n;
    EXECUTE format('COPY (SELECT %s FROM %I AS elager_r ORDER BY %s) TO %L WITH (FORMAT csv, HEADER true, FORCE_QUOTE *, ENCODING %L)',
      cols, t.relname, ord, d || '/' || lower(t.relname) || '.csv', 'UTF8');
    tablines := tablines || format('table=%s;rows=%s', t.relname, n);
    total := total + n;
    ntab := ntab + 1;

    FOR c IN SELECT co.conname, co.contype, pg_get_constraintdef(co.oid) AS def FROM pg_constraint co
        WHERE co.conrelid = t.oid AND co.contype IN ('p', 'u', 'x', 'c', 'f') AND co.conislocal
        ORDER BY CASE co.contype WHEN 'p' THEN 0 WHEN 'u' THEN 1 WHEN 'x' THEN 2 WHEN 'c' THEN 3 ELSE 4 END, co.conname
    LOOP
      IF c.contype = 'f' THEN
        p_fk := p_fk || format('ALTER TABLE %I ADD CONSTRAINT %I %s', t.relname, c.conname, c.def);
      ELSE
        p_con := p_con || format('ALTER TABLE %I ADD CONSTRAINT %I %s', t.relname, c.conname, c.def);
      END IF;
    END LOOP;
    FOR c IN SELECT pg_get_indexdef(i.indexrelid) AS def FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid
        WHERE i.indrelid = t.oid
          AND NOT EXISTS (SELECT 1 FROM pg_constraint co WHERE co.conrelid = t.oid AND co.conindid = i.indexrelid AND co.contype IN ('p', 'u', 'x'))
        ORDER BY ic.relname
    LOOP
      p_idx := p_idx || c.def;
    END LOOP;
    FOR c IN SELECT pg_get_triggerdef(g.oid) AS def FROM pg_trigger g WHERE g.tgrelid = t.oid AND NOT g.tgisinternal ORDER BY g.tgname
    LOOP
      p_trg := p_trg || c.def;
    END LOOP;
    FOR c IN SELECT a.attname FROM pg_attribute a WHERE a.attrelid = t.oid AND a.attidentity <> '' AND NOT a.attisdropped
    LOOP
      s := pg_get_serial_sequence(format('%I', t.relname), c.attname);
      EXECUTE format('SELECT last_value, is_called FROM %s', s) INTO lv, called;
      p_seq := p_seq || format('SELECT setval(pg_get_serial_sequence(%L, %L), %s, %s)', format('%I', t.relname), c.attname, lv, CASE WHEN called THEN 'true' ELSE 'false' END);
    END LOOP;
  END LOOP;

  FOR t IN SELECT c2.oid, c2.relname FROM pg_class c2 WHERE c2.relnamespace = ns AND c2.relkind = 'v' ORDER BY c2.oid
  LOOP
    p_view := p_view || format('CREATE VIEW %I AS %s', t.relname, rtrim(pg_get_viewdef(t.oid), '; ' || chr(10)));
  END LOOP;

  phases := array_fill('pre'::text, ARRAY[greatest(cardinality(pre), 0)]);
  stmts := pre || p_con || p_idx || p_fk || p_view || p_trg || p_seq;
  phases := phases || array_fill('post'::text, ARRAY[cardinality(stmts) - cardinality(pre)]);
  EXECUTE format('COPY (SELECT x.p, x.s FROM unnest(%L::text[], %L::text[]) WITH ORDINALITY AS x(p, s, n) ORDER BY x.n) TO %L',
    phases, stmts, d || '/schema.txt');

  IF to_regclass('param') IS NOT NULL THEN
    EXECUTE 'SELECT valtext::text FROM param WHERE parnr = 1' INTO elela;
  END IF;
  IF to_regclass('elager_meta') IS NOT NULL THEN
    EXECUTE 'SELECT val::text FROM elager_meta WHERE name = ''ddl_version''' INTO ddl;
  END IF;
  manifest := ARRAY['format=1', 'backend=postgresql', 'elager_ddl=' || coalesce(ddl, ''), 'elela=' || coalesce(elela, ''),
    'database=' || current_database(), 'created=' || to_char(clock_timestamp(), 'YYYY-MM-DD"T"HH24:MI:SS')]
    || tablines || ARRAY['schema=schema.txt', 'complete=1'];
  -- the manifest comes last: without it the folder is no complete backup
  EXECUTE format('COPY (SELECT x.l FROM unnest(%L::text[]) WITH ORDINALITY AS x(l, n) ORDER BY x.n) TO %L',
    manifest, d || '/MANIFEST');
  RETURN format('%s Tabellen, %s Zeilen nach %s gesichert', ntab, total, d);
END
$fn$"#;

/// The MySQL/MariaDB procedure (one statement). Written without backslashes in
/// string literals (`CHAR(92)` instead): it must not depend on the server's
/// `NO_BACKSLASH_ESCAPES`.
const MY_PROCEDURE: &str = r#"CREATE PROCEDURE elager_backup(IN dir VARCHAR(500))
SQL SECURITY INVOKER
BEGIN
  DECLARE bs VARCHAR(1) DEFAULT CHAR(92 USING utf8mb4);
  DECLARE nl VARCHAR(1) DEFAULT CHAR(10 USING utf8mb4);
  DECLARE d VARCHAR(500);
  DECLARE cur INT DEFAULT 0;
  DECLARE nt INT DEFAULT 0;
  DECLARE tn VARCHAR(64);
  DECLARE qt VARCHAR(200);
  DECLARE coldefs LONGTEXT;
  DECLARE lineexpr LONGTEXT;
  DECLARE hdr LONGTEXT;
  DECLARE pkcols LONGTEXT;
  DECLARE pksel LONGTEXT;
  DECLARE pknull LONGTEXT;
  DECLARE pkord LONGTEXT;
  DECLARE pkid LONGTEXT;
  DECLARE msg VARCHAR(128);
  DECLARE n_seen INT DEFAULT 0;
  DECLARE n_routines INT DEFAULT 0;
  DECLARE n_triggers INT DEFAULT 0;
  DECLARE eng VARCHAR(64);
  DECLARE coll VARCHAR(64);
  DECLARE cmt VARCHAR(2048);
  DECLARE ai BIGINT;
  DECLARE total BIGINT DEFAULT 0;
  DECLARE elela VARCHAR(250);
  DECLARE ddl VARCHAR(50);
  DECLARE opts VARCHAR(200);
  DECLARE is_maria BOOLEAN DEFAULT VERSION() LIKE '%MariaDB%';
  DECLARE EXIT HANDLER FOR SQLEXCEPTION
  BEGIN
    ROLLBACK;
    DROP TEMPORARY TABLE IF EXISTS elager_backup_tab;
    DROP TEMPORARY TABLE IF EXISTS elager_backup_line;
    RESIGNAL;
  END;

  IF dir IS NULL OR CHAR_LENGTH(dir) > 400
     OR NOT (dir REGEXP CONCAT('^(/|[A-Za-z]:[', bs, bs, '/])'))
     OR dir REGEXP '[''";`[:cntrl:]]'
     OR dir REGEXP CONCAT('(^|[', bs, bs, '/])[.][.]([', bs, bs, '/]|$)') THEN
    SIGNAL SQLSTATE '22023' SET MESSAGE_TEXT = 'elager_backup: Ordner ist ungültig: absoluter Pfad ohne Anführungszeichen, Semikolon, Steuerzeichen und ".." nötig';
  END IF;
  SET d = TRIM(TRAILING '/' FROM dir);
  SET d = TRIM(TRAILING bs FROM d);
  SET d = TRIM(TRAILING '/' FROM d);
  IF d = '' OR d REGEXP '^[A-Za-z]:$' THEN
    SIGNAL SQLSTATE '22023' SET MESSAGE_TEXT = 'elager_backup: das Wurzelverzeichnis ist kein Sicherungsordner';
  END IF;
  SET opts = CONCAT(' CHARACTER SET utf8mb4 FIELDS TERMINATED BY '','' ENCLOSED BY '''' ESCAPED BY '''' LINES TERMINATED BY ''', nl, '''');
  SET SESSION group_concat_max_len = 1073741824;

  DROP TEMPORARY TABLE IF EXISTS elager_backup_tab;
  DROP TEMPORARY TABLE IF EXISTS elager_backup_line;
  CREATE TEMPORARY TABLE elager_backup_tab (n INT NOT NULL AUTO_INCREMENT PRIMARY KEY, name VARCHAR(64) NOT NULL);
  CREATE TEMPORARY TABLE elager_backup_line (n INT NOT NULL AUTO_INCREMENT PRIMARY KEY, kind CHAR(1) NOT NULL, ord INT NOT NULL, l LONGTEXT NOT NULL);
  INSERT INTO elager_backup_tab (name)
    SELECT TABLE_NAME FROM information_schema.TABLES
    WHERE TABLE_SCHEMA = DATABASE() AND TABLE_TYPE = 'BASE TABLE' AND TABLE_NAME <> 'elager_temp'
    ORDER BY TABLE_NAME;
  IF EXISTS (SELECT 1 FROM elager_backup_tab WHERE name NOT REGEXP '^[A-Za-z0-9_]+$') THEN
    SIGNAL SQLSTATE '0A000' SET MESSAGE_TEXT = 'elager_backup: Tabellen- und Spaltennamen mit anderen Zeichen als A-Z, a-z, 0-9 und _ werden nicht unterstützt';
  END IF;
  IF EXISTS (SELECT 1 FROM information_schema.COLUMNS c JOIN information_schema.TABLES t
               ON t.TABLE_SCHEMA = c.TABLE_SCHEMA AND t.TABLE_NAME = c.TABLE_NAME AND t.TABLE_TYPE = 'BASE TABLE'
             WHERE c.TABLE_SCHEMA = DATABASE() AND c.TABLE_NAME <> 'elager_temp' AND c.COLUMN_NAME NOT REGEXP '^[A-Za-z0-9_]+$') THEN
    SIGNAL SQLSTATE '0A000' SET MESSAGE_TEXT = 'elager_backup: Tabellen- und Spaltennamen mit anderen Zeichen als A-Z, a-z, 0-9 und _ werden nicht unterstützt';
  END IF;

  -- routines and triggers the invoker cannot read would be missing from the
  -- backup without a word: information_schema hides a routine's definition
  -- without SHOW_ROUTINE (MySQL) or SELECT on mysql.proc (MariaDB), and the
  -- triggers of tables without the TRIGGER privilege. elager_backup_objects
  -- (SQL SECURITY DEFINER, installed with this procedure) counts what the
  -- installing user sees.
  SELECT MIN(ROUTINE_NAME) INTO tn FROM information_schema.ROUTINES
    WHERE ROUTINE_SCHEMA = DATABASE() AND ROUTINE_DEFINITION IS NULL;
  IF tn IS NOT NULL THEN
    SET msg = LEFT(CONCAT('elager_backup: Routine ', CONVERT(tn USING utf8mb4) COLLATE utf8mb4_bin,
      ' nicht lesbar, dem Benutzer fehlt SHOW_ROUTINE bzw. SELECT auf mysql.proc'), 128);
    SIGNAL SQLSTATE '42000' SET MESSAGE_TEXT = msg;
  END IF;
  CALL elager_backup_objects(n_routines, n_triggers);
  SELECT COUNT(*) INTO n_seen FROM information_schema.ROUTINES
    WHERE ROUTINE_SCHEMA = DATABASE() AND ROUTINE_DEFINITION IS NOT NULL;
  IF n_seen < n_routines THEN
    SET msg = CONCAT('elager_backup: nur ', n_seen, ' von ', n_routines,
      ' Routinen lesbar, dem Benutzer fehlt SHOW_ROUTINE bzw. SELECT auf mysql.proc');
    SIGNAL SQLSTATE '42000' SET MESSAGE_TEXT = msg;
  END IF;
  SELECT COUNT(*) INTO n_seen FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = DATABASE();
  IF n_seen < n_triggers THEN
    SET msg = CONCAT('elager_backup: nur ', n_seen, ' von ', n_triggers,
      ' Triggern lesbar, dem Benutzer fehlt das Recht TRIGGER auf den Tabellen');
    SIGNAL SQLSTATE '42000' SET MESSAGE_TEXT = msg;
  END IF;

  -- functions and procedures (after the data, before the triggers), each with the
  -- sql_mode it was created with (|| or "" mean something else in another mode)
  INSERT INTO elager_backup_line (kind, ord, l)
    SELECT 's', 4, x.l FROM (
    SELECT r.ROUTINE_NAME AS nm, 0 AS k, CONVERT(CONCAT('SET SESSION sql_mode = ', QUOTE(r.SQL_MODE)) USING utf8mb4) COLLATE utf8mb4_bin AS l
    FROM information_schema.ROUTINES r WHERE r.ROUTINE_SCHEMA = DATABASE() AND r.ROUTINE_DEFINITION IS NOT NULL
    UNION ALL
    SELECT r.ROUTINE_NAME, 1, CONVERT(CONCAT('CREATE ', r.ROUTINE_TYPE, ' `', r.ROUTINE_NAME, '`(',
        COALESCE((SELECT GROUP_CONCAT(CONCAT(IF(r.ROUTINE_TYPE = 'PROCEDURE', CONCAT(p.PARAMETER_MODE, ' '), ''),
                  '`', p.PARAMETER_NAME, '` ', p.DTD_IDENTIFIER) ORDER BY p.ORDINAL_POSITION SEPARATOR ', ')
                  FROM information_schema.PARAMETERS p
                  WHERE p.SPECIFIC_SCHEMA = r.ROUTINE_SCHEMA AND p.SPECIFIC_NAME = r.SPECIFIC_NAME AND p.ORDINAL_POSITION > 0), ''),
        ')',
        IF(r.ROUTINE_TYPE = 'FUNCTION', CONCAT(' RETURNS ', r.DTD_IDENTIFIER), ''),
        IF(r.IS_DETERMINISTIC = 'YES', ' DETERMINISTIC', ''),
        ' ', r.SQL_DATA_ACCESS, ' SQL SECURITY ', r.SECURITY_TYPE,
        IF(r.ROUTINE_COMMENT = '', '', CONCAT(' COMMENT ', QUOTE(r.ROUTINE_COMMENT))),
        nl, r.ROUTINE_DEFINITION) USING utf8mb4) COLLATE utf8mb4_bin
    FROM information_schema.ROUTINES r
    WHERE r.ROUTINE_SCHEMA = DATABASE() AND r.ROUTINE_DEFINITION IS NOT NULL
    ) AS x ORDER BY x.nm, x.k;

  SET TRANSACTION ISOLATION LEVEL REPEATABLE READ;
  START TRANSACTION WITH CONSISTENT SNAPSHOT;

  SELECT COUNT(*) INTO nt FROM elager_backup_tab;
  SET cur = 0;
  loop_tables: LOOP
    SET tn = NULL;
    SELECT MIN(n) INTO cur FROM elager_backup_tab WHERE n > cur;
    IF cur IS NULL THEN
      LEAVE loop_tables;
    END IF;
    SELECT name INTO tn FROM elager_backup_tab WHERE n = cur;
    SET qt = CONCAT('`', tn, '`');

    SELECT GROUP_CONCAT(CONCAT('`', COLUMN_NAME, '` ', COLUMN_TYPE,
          IF(CHARACTER_SET_NAME IS NULL, '', CONCAT(' CHARACTER SET ', CHARACTER_SET_NAME, ' COLLATE ', COLLATION_NAME)),
          IF(EXTRA LIKE '%VIRTUAL GENERATED%' OR EXTRA LIKE '%STORED GENERATED%',
             CONCAT(' AS (', GENERATION_EXPRESSION, ')', IF(EXTRA LIKE '%VIRTUAL%', ' VIRTUAL', ' STORED')),
             CONCAT(IF(IS_NULLABLE = 'NO', ' NOT NULL', ' NULL'),
               CASE WHEN COLUMN_DEFAULT IS NULL THEN ''
                    WHEN is_maria THEN CONCAT(' DEFAULT ', COLUMN_DEFAULT)
                    WHEN EXTRA LIKE '%DEFAULT_GENERATED%' THEN CONCAT(' DEFAULT (', COLUMN_DEFAULT, ')')
                    ELSE CONCAT(' DEFAULT ', QUOTE(COLUMN_DEFAULT)) END,
               IF(EXTRA LIKE '%auto_increment%', ' AUTO_INCREMENT', ''),
               IF(LOCATE('on update ', LOWER(EXTRA)) > 0, CONCAT(' ON UPDATE ', SUBSTRING(EXTRA, LOCATE('on update ', LOWER(EXTRA)) + 10)), ''))),
          IF(COLUMN_COMMENT = '', '', CONCAT(' COMMENT ', QUOTE(COLUMN_COMMENT))))
          ORDER BY ORDINAL_POSITION SEPARATOR ', '),
        GROUP_CONCAT(IF(EXTRA LIKE '%VIRTUAL GENERATED%' OR EXTRA LIKE '%STORED GENERATED%', NULL,
          CONCAT('CONVERT(', CASE WHEN DATA_TYPE IN ('tinyblob', 'blob', 'mediumblob', 'longblob', 'binary', 'varbinary') THEN
                 CONCAT('IF(`', COLUMN_NAME, '` IS NULL, '''', CONCAT(''"'', CHAR(92 USING utf8mb4), ''x'', LOWER(HEX(`', COLUMN_NAME, '`)), ''"''))')
               WHEN DATA_TYPE = 'bit' THEN
                 CONCAT('IF(`', COLUMN_NAME, '` IS NULL, '''', CONCAT(''"'', CAST(`', COLUMN_NAME, '` + 0 AS CHAR), ''"''))')
               ELSE
                 CONCAT('IF(`', COLUMN_NAME, '` IS NULL, '''', CONCAT(''"'', REPLACE(CAST(`', COLUMN_NAME, '` AS CHAR CHARACTER SET utf8mb4), ''"'', ''""''), ''"''))')
          END, ' USING utf8mb4) COLLATE utf8mb4_bin')) ORDER BY ORDINAL_POSITION SEPARATOR ', '','', '),
        GROUP_CONCAT(IF(EXTRA LIKE '%VIRTUAL GENERATED%' OR EXTRA LIKE '%STORED GENERATED%', NULL, COLUMN_NAME) ORDER BY ORDINAL_POSITION SEPARATOR ',')
      INTO coldefs, lineexpr, hdr
      FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = tn;

    SELECT GROUP_CONCAT(CONCAT('`', COLUMN_NAME, '`', IF(SUB_PART IS NULL, '', CONCAT('(', SUB_PART, ')'))) ORDER BY SEQ_IN_INDEX SEPARATOR ', '),
        GROUP_CONCAT(CONCAT(', `', COLUMN_NAME, '` AS elager_p', SEQ_IN_INDEX) ORDER BY SEQ_IN_INDEX SEPARATOR ''),
        GROUP_CONCAT(', NULL' ORDER BY SEQ_IN_INDEX SEPARATOR ''),
        GROUP_CONCAT(CONCAT(', elager_p', SEQ_IN_INDEX) ORDER BY SEQ_IN_INDEX SEPARATOR ''),
        GROUP_CONCAT(CONCAT('CONVERT(elager_p', SEQ_IN_INDEX, ' USING utf8mb4) COLLATE utf8mb4_bin') ORDER BY SEQ_IN_INDEX SEPARATOR ', ')
      INTO pkcols, pksel, pknull, pkord, pkid
      FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = tn AND INDEX_NAME = 'PRIMARY';

    SELECT ENGINE, TABLE_COLLATION, TABLE_COMMENT, AUTO_INCREMENT INTO eng, coll, cmt, ai
      FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = tn;
    INSERT INTO elager_backup_line (kind, ord, l) VALUES ('s', 0, CONCAT('CREATE TABLE ', qt, ' (', coldefs,
      IF(pkcols IS NULL, '', CONCAT(', PRIMARY KEY (', pkcols, ')')), ')',
      IF(eng IS NULL, '', CONCAT(' ENGINE=', eng)), IF(coll IS NULL, '', CONCAT(' COLLATE=', coll)),
      IF(cmt IS NULL OR cmt = '', '', CONCAT(' COMMENT=', QUOTE(cmt)))));

    -- data: header, then the rows in primary key order (without key: by the line itself)
    SET @elager_q = CONCAT('SELECT COUNT(*) INTO @elager_n FROM ', qt);
    PREPARE elager_st FROM @elager_q;
    EXECUTE elager_st;
    DEALLOCATE PREPARE elager_st;
    -- every line must be whole: HEX() and CONCAT() return NULL (with a warning
    -- only) once a result exceeds max_allowed_packet, and the line would lose
    -- fields. Each field is non-NULL otherwise ('' for NULL), so a NULL line
    -- means exactly that; stop before the file of the table is written.
    SET @elager_bad = 0;
    SET @elager_badrow = NULL;
    SET @elager_q = CONCAT('SELECT COUNT(*), MIN(', IF(pkid IS NULL, 'NULL', CONCAT('CONCAT_WS(''/'', ', pkid, ')')),
      ') INTO @elager_bad, @elager_badrow FROM (SELECT CONCAT(', lineexpr, ') AS elager_l', COALESCE(pksel, ''), ' FROM ', qt,
      ') AS elager_x WHERE elager_l IS NULL');
    PREPARE elager_st FROM @elager_q;
    EXECUTE elager_st;
    DEALLOCATE PREPARE elager_st;
    IF @elager_bad > 0 THEN
      SET msg = LEFT(CONCAT('elager_backup: Tabelle ', CONVERT(tn USING utf8mb4) COLLATE utf8mb4_bin, ', Zeile ',
        CONVERT(COALESCE(@elager_badrow, 'ohne Schlüssel') USING utf8mb4) COLLATE utf8mb4_bin,
        ': länger als max_allowed_packet'), 128);
      SIGNAL SQLSTATE '22001' SET MESSAGE_TEXT = msg;
    END IF;
    SET @elager_q = CONCAT('SELECT elager_l FROM (SELECT 1 AS elager_k, CONCAT(', lineexpr, ') AS elager_l',
      COALESCE(pksel, ''), ' FROM ', qt, ' UNION ALL SELECT 0, CONVERT(', QUOTE(hdr), ' USING utf8mb4) COLLATE utf8mb4_bin', COALESCE(pknull, ''), ') AS elager_x ORDER BY elager_k',
      COALESCE(pkord, ', elager_l'), ' INTO OUTFILE ', QUOTE(CONCAT(d, '/', LOWER(tn), '.csv')), opts);
    PREPARE elager_st FROM @elager_q;
    EXECUTE elager_st;
    DEALLOCATE PREPARE elager_st;
    INSERT INTO elager_backup_line (kind, ord, l) VALUES ('m', 1, CONCAT('table=', tn, ';rows=', @elager_n));
    SET total = total + @elager_n;

    -- indexes (also those of foreign keys), checks, foreign keys, triggers, AUTO_INCREMENT
    INSERT INTO elager_backup_line (kind, ord, l)
      SELECT 's', 2, CONCAT('CREATE ', IF(NON_UNIQUE = 0, 'UNIQUE ', IF(INDEX_TYPE IN ('FULLTEXT', 'SPATIAL'), CONCAT(INDEX_TYPE, ' '), '')),
          'INDEX `', REPLACE(INDEX_NAME, '`', '``'), '` ON ', qt, ' (',
          GROUP_CONCAT(CONCAT('`', COLUMN_NAME, '`', IF(SUB_PART IS NULL, '', CONCAT('(', SUB_PART, ')'))) ORDER BY SEQ_IN_INDEX SEPARATOR ', '), ')')
      FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = tn AND INDEX_NAME <> 'PRIMARY'
      GROUP BY INDEX_NAME, NON_UNIQUE, INDEX_TYPE ORDER BY INDEX_NAME;
    IF is_maria THEN
      INSERT INTO elager_backup_line (kind, ord, l)
        SELECT 's', 1, CONCAT('ALTER TABLE ', qt, ' ADD CONSTRAINT `', REPLACE(CONSTRAINT_NAME, '`', '``'), '` CHECK (', CHECK_CLAUSE, ')')
        FROM information_schema.CHECK_CONSTRAINTS WHERE CONSTRAINT_SCHEMA = DATABASE() AND TABLE_NAME = tn ORDER BY CONSTRAINT_NAME;
    ELSEIF EXISTS (SELECT 1 FROM information_schema.TABLES WHERE TABLE_SCHEMA = 'information_schema' AND TABLE_NAME = 'CHECK_CONSTRAINTS') THEN
      INSERT INTO elager_backup_line (kind, ord, l)
        SELECT 's', 1, CONCAT('ALTER TABLE ', qt, ' ADD CONSTRAINT `', REPLACE(c.CONSTRAINT_NAME, '`', '``'), '` CHECK (', c.CHECK_CLAUSE, ')')
        FROM information_schema.TABLE_CONSTRAINTS tc JOIN information_schema.CHECK_CONSTRAINTS c
          ON c.CONSTRAINT_SCHEMA = tc.CONSTRAINT_SCHEMA AND c.CONSTRAINT_NAME = tc.CONSTRAINT_NAME
        WHERE tc.TABLE_SCHEMA = DATABASE() AND tc.TABLE_NAME = tn AND tc.CONSTRAINT_TYPE = 'CHECK' ORDER BY c.CONSTRAINT_NAME;
    END IF;
    INSERT INTO elager_backup_line (kind, ord, l)
      SELECT 's', 3, CONCAT('ALTER TABLE ', qt, ' ADD CONSTRAINT `', REPLACE(k.CONSTRAINT_NAME, '`', '``'), '` FOREIGN KEY (',
          GROUP_CONCAT(CONCAT('`', k.COLUMN_NAME, '`') ORDER BY k.ORDINAL_POSITION SEPARATOR ', '), ') REFERENCES `', k.REFERENCED_TABLE_NAME, '` (',
          GROUP_CONCAT(CONCAT('`', k.REFERENCED_COLUMN_NAME, '`') ORDER BY k.ORDINAL_POSITION SEPARATOR ', '), ') ON DELETE ', r.DELETE_RULE, ' ON UPDATE ', r.UPDATE_RULE)
      FROM information_schema.KEY_COLUMN_USAGE k JOIN information_schema.REFERENTIAL_CONSTRAINTS r
        ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME AND r.TABLE_NAME = k.TABLE_NAME
      WHERE k.TABLE_SCHEMA = DATABASE() AND k.TABLE_NAME = tn AND k.REFERENCED_TABLE_NAME IS NOT NULL
      GROUP BY k.CONSTRAINT_NAME, k.REFERENCED_TABLE_NAME, r.DELETE_RULE, r.UPDATE_RULE ORDER BY k.CONSTRAINT_NAME;
    INSERT INTO elager_backup_line (kind, ord, l)
      SELECT 's', 5, x.l FROM (
      SELECT ACTION_TIMING AS tm, EVENT_MANIPULATION AS ev, ACTION_ORDER AS ao, 0 AS k, CONVERT(CONCAT('SET SESSION sql_mode = ', QUOTE(SQL_MODE)) USING utf8mb4) COLLATE utf8mb4_bin AS l
      FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = DATABASE() AND EVENT_OBJECT_TABLE = tn
      UNION ALL
      SELECT ACTION_TIMING, EVENT_MANIPULATION, ACTION_ORDER, 1, CONVERT(CONCAT('CREATE TRIGGER `', REPLACE(TRIGGER_NAME, '`', '``'), '` ', ACTION_TIMING, ' ', EVENT_MANIPULATION,
          ' ON ', qt, ' FOR EACH ROW ', ACTION_STATEMENT) USING utf8mb4) COLLATE utf8mb4_bin
      FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = DATABASE() AND EVENT_OBJECT_TABLE = tn
      ) AS x ORDER BY x.tm, x.ev, x.ao, x.k;
    IF ai IS NOT NULL THEN
      INSERT INTO elager_backup_line (kind, ord, l) VALUES ('s', 6, CONCAT('ALTER TABLE ', qt, ' AUTO_INCREMENT = ', ai));
    END IF;
  END LOOP loop_tables;

  INSERT INTO elager_backup_line (kind, ord, l)
    SELECT 's', 4, CONCAT('CREATE VIEW `', TABLE_NAME, '` AS ', REPLACE(VIEW_DEFINITION, CONCAT('`', DATABASE(), '`.'), ''))
    FROM information_schema.VIEWS WHERE TABLE_SCHEMA = DATABASE() ORDER BY TABLE_NAME;

  -- schema.txt: "pre" or "post", a tab, the statement with backslash, newline, CR and tab escaped
  SET @elager_q = CONCAT('SELECT CONCAT(IF(ord = 0, ''pre'', ''post''), CHAR(9 USING utf8mb4), ',
    'REPLACE(REPLACE(REPLACE(REPLACE(CONVERT(l USING utf8mb4) COLLATE utf8mb4_bin, CHAR(92 USING utf8mb4), CHAR(92, 92 USING utf8mb4)), ',
    'CHAR(10 USING utf8mb4), CHAR(92, 110 USING utf8mb4)), CHAR(13 USING utf8mb4), CHAR(92, 114 USING utf8mb4)), ',
    'CHAR(9 USING utf8mb4), CHAR(92, 116 USING utf8mb4))) FROM elager_backup_line WHERE kind = ''s'' ORDER BY ord, n',
    ' INTO OUTFILE ', QUOTE(CONCAT(d, '/schema.txt')), opts);
  PREPARE elager_st FROM @elager_q;
  EXECUTE elager_st;
  DEALLOCATE PREPARE elager_st;

  IF EXISTS (SELECT 1 FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'param') THEN
    SELECT ValText INTO elela FROM param WHERE ParNr = 1 LIMIT 1;
  END IF;
  IF EXISTS (SELECT 1 FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'elager_meta') THEN
    SELECT CAST(val AS CHAR) INTO ddl FROM elager_meta WHERE name = 'ddl_version' LIMIT 1;
  END IF;
  COMMIT;

  INSERT INTO elager_backup_line (kind, ord, l) VALUES
    ('m', 0, 'format=1'), ('m', 0, 'backend=mysql'), ('m', 0, CONCAT('elager_ddl=', COALESCE(ddl, ''))),
    ('m', 0, CONCAT('elela=', COALESCE(elela, ''))), ('m', 0, CONCAT('database=', DATABASE())),
    ('m', 0, CONCAT('created=', DATE_FORMAT(NOW(), '%Y-%m-%dT%H:%i:%s'))),
    ('m', 2, 'schema=schema.txt'), ('m', 2, 'complete=1');
  -- the manifest comes last: without it the folder is no complete backup
  SET @elager_q = CONCAT('SELECT l FROM elager_backup_line WHERE kind = ''m'' ORDER BY ord, n INTO OUTFILE ',
    QUOTE(CONCAT(d, '/MANIFEST')), opts);
  PREPARE elager_st FROM @elager_q;
  EXECUTE elager_st;
  DEALLOCATE PREPARE elager_st;
  DROP TEMPORARY TABLE IF EXISTS elager_backup_tab;
  DROP TEMPORARY TABLE IF EXISTS elager_backup_line;
  SELECT CONCAT(nt, ' Tabellen, ', total, ' Zeilen nach ', d, ' gesichert') AS result;
END"#;

/// Counts the routines and triggers of the database as the user who installed
/// the extension sees them (SQL SECURITY DEFINER); `elager_backup` compares
/// that with what its invoker can read and stops if something would be missing.
const MY_OBJECTS: &str = r#"CREATE PROCEDURE elager_backup_objects(OUT n_routines INT, OUT n_triggers INT)
SQL SECURITY DEFINER
READS SQL DATA
BEGIN
  SELECT COUNT(*) INTO n_routines FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = DATABASE();
  SELECT COUNT(*) INTO n_triggers FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = DATABASE();
END"#;

/// All statements of v42 (each idempotent).
pub fn statements(b: Backend) -> Vec<String> {
    match b {
        Backend::Sqlite => Vec::new(),
        Backend::Postgres => vec![
            PG_FUNCTION.to_string(),
            // only the owner (ElagER's database user) and whom it grants it to
            "REVOKE ALL ON FUNCTION elager_backup(text) FROM PUBLIC".to_string(),
        ],
        Backend::MySql => vec![
            "DROP PROCEDURE IF EXISTS elager_backup_objects".to_string(),
            MY_OBJECTS.to_string(),
            "DROP PROCEDURE IF EXISTS elager_backup".to_string(),
            MY_PROCEDURE.to_string(),
        ],
    }
}

/// Removes the procedure (uninstall).
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    match b {
        Backend::Sqlite => Vec::new(),
        Backend::Postgres => vec!["DROP FUNCTION IF EXISTS elager_backup(text)".to_string()],
        Backend::MySql => vec!["DROP PROCEDURE IF EXISTS elager_backup".to_string(), "DROP PROCEDURE IF EXISTS elager_backup_objects".to_string()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_per_backend() {
        assert!(statements(Backend::Sqlite).is_empty());
        let pg = statements(Backend::Postgres);
        assert!(pg[0].starts_with("CREATE OR REPLACE FUNCTION elager_backup(dir text)"));
        assert!(pg[1].contains("FROM PUBLIC"));
        let my = statements(Backend::MySql);
        assert!(my[0].starts_with("DROP PROCEDURE IF EXISTS elager_backup_objects") && my[1].contains("SQL SECURITY DEFINER"));
        assert!(my[2].starts_with("DROP PROCEDURE IF EXISTS elager_backup") && my[3].contains("SQL SECURITY INVOKER"));
        // no backslash in the MySQL procedure: NO_BACKSLASH_ESCAPES must not matter
        assert!(!MY_PROCEDURE.contains('\\') && !MY_OBJECTS.contains('\\'));
        // a line is one CONCAT (NULL past max_allowed_packet propagates), checked before its file
        assert!(!MY_PROCEDURE.contains("CONCAT_WS(','") && !MY_PROCEDURE.contains("CONCAT_WS('','"));
        let check = MY_PROCEDURE.find("WHERE elager_l IS NULL").unwrap();
        assert!(check < MY_PROCEDURE.find("'.csv'").unwrap() && MY_PROCEDURE.contains("max_allowed_packet"));
        // invisible routines and triggers stop the backup
        assert!(MY_PROCEDURE.contains("CALL elager_backup_objects(") && MY_PROCEDURE.contains("ROUTINE_DEFINITION IS NULL"));
        // PostgreSQL first replaces an old MANIFEST by one with complete=0
        let first = PG_FUNCTION.find("/MANIFEST").unwrap();
        assert!(PG_FUNCTION[..first].contains("'complete=0'") && first < PG_FUNCTION.find(".csv").unwrap());
        // the manifest is written last
        for body in [PG_FUNCTION, MY_PROCEDURE] {
            let m = body.rfind("/MANIFEST").unwrap();
            assert!(body.rfind(".csv").unwrap() < m && body.rfind("/schema.txt").unwrap() < m);
        }
        assert_eq!(uninstall_statements(Backend::Postgres), vec!["DROP FUNCTION IF EXISTS elager_backup(text)"]);
        assert!(uninstall_statements(Backend::MySql).iter().any(|s| s.ends_with("elager_backup_objects")));
    }
}
