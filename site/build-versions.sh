#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ElagER contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# Builds the project website with the handbook of every release line in
# data/versionen.toml. Called by .github/workflows/pages.yml; locally the same:
#
#   site/build-versions.sh <output directory> [extra hugo arguments]
#
# - The current line (aktuell = true) is this checkout's site/, built as is;
#   its handbook stays at /handbuch/.
# - Every other line takes only site/content/handbuch/ and site/static/img/
#   from its git ref (origin/<ref>, else <ref>, else fetched from origin) and
#   is built with the current layouts, assets and config, so the version
#   switch and the banner appear on old versions too. Its handbook is moved to
#   /<pfad>/handbuch/ by permalinks; links to the home page, the imprint, CSS
#   and JS keep pointing at the current site. Only /<pfad>/handbuch/ and the
#   pictures it uses (/<pfad>/img/…) are published; home page, imprint, 404,
#   sitemap and robots.txt of these builds are dropped.
# - Which pages each line has goes to data/handbuch_seiten.json in every
#   build, so the switch links to the same page where it exists.
#
# Work files go to $RUNNER_TEMP in CI, else to ~/.cache (not /tmp), and are
# removed at the end. The output directory must not exist or be empty.

set -euo pipefail

if [ $# -lt 1 ]; then
  echo "Aufruf: $0 <Ausgabeordner> [weitere hugo-Argumente]" >&2
  exit 2
fi
out=$(realpath -m "$1")
shift

site=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo=$(git -C "$site" rev-parse --show-toplevel)

if [ -e "$out" ] && [ -n "$(ls -A "$out")" ]; then
  echo "Ausgabeordner $out ist nicht leer" >&2
  exit 2
fi
mkdir -p "$out"

tmpbase=${RUNNER_TEMP:-${XDG_CACHE_HOME:-$HOME/.cache}}
mkdir -p "$tmpbase"
work=$(mktemp -d "$tmpbase/elager-site.XXXXXX")
trap 'rm -rf "$work"' EXIT

# lines: version|ref|pfad|aktuell(0/1); not TAB, read would merge empty fields
python3 - "$site/data/versionen.toml" >"$work/linien.txt" <<'PY'
import re, sys, tomllib
with open(sys.argv[1], "rb") as f:
    linien = tomllib.load(f).get("linie", [])
def fehler(text):
    sys.exit(f"data/versionen.toml: {text}")
if sum(1 for l in linien if l.get("aktuell")) != 1:
    fehler("genau eine Linie braucht aktuell = true")
gesehen = set()
for l in linien:
    v, ref, pfad = l.get("version", ""), l.get("ref", ""), l.get("pfad", "")
    if not re.fullmatch(r"[0-9A-Za-z][0-9A-Za-z.-]*", v) or v in gesehen:
        fehler(f"Version {v!r} fehlt, ist doppelt oder ungültig")
    gesehen.add(v)
    if not l.get("titel"):
        fehler(f"Linie {v}: titel fehlt")
    if l.get("aktuell"):
        if pfad:
            fehler(f"Linie {v}: die aktuelle Linie hat keinen pfad (sie liegt unter /handbuch/)")
    else:
        if not re.fullmatch(r"[0-9A-Za-z][0-9A-Za-z.-]*", pfad) or pfad in ("handbuch", "img", "css", "js", "apt", "rpm", "impressum", "en", "code-signing-policy"):
            fehler(f"Linie {v}: pfad {pfad!r} fehlt oder ist ungültig")
        if not re.fullmatch(r"[0-9A-Za-z][0-9A-Za-z._/-]*", ref) or ".." in ref:
            fehler(f"Linie {v}: ref {ref!r} fehlt oder ist ungültig")
# the current line first: the older ones are added to its output
for l in sorted(linien, key=lambda l: not l.get("aktuell")):
    print(f"{l['version']}|{l.get('ref', '')}|{l.get('pfad', '')}|{1 if l.get('aktuell') else 0}")
PY

# Resolves a branch of an older line to a commit; fetches it if needed.
commit_von() {
  local ref=$1 c kandidat
  for kandidat in "refs/remotes/origin/$ref" "refs/heads/$ref"; do
    if c=$(git -C "$repo" rev-parse --verify -q "$kandidat^{commit}"); then
      echo "$c"
      return
    fi
  done
  # only into FETCH_HEAD: no new ref, no shallow history in the user's repo
  git -C "$repo" fetch -q origin "refs/heads/$ref" >&2 &&
    git -C "$repo" rev-parse --verify -q "FETCH_HEAD^{commit}"
}

# 1. source tree of every line, list of its handbook pages
: >"$work/seiten.tsv"
while IFS='|' read -r version ref pfad aktuell; do
  quelle="$work/linie-$version"
  mkdir -p "$quelle"
  cp -a "$site/." "$quelle/site"
  rm -rf "$quelle/site/public" "$quelle/site/resources" "$quelle/site/.hugo_build.lock" "$quelle/site/build-versions.sh"
  if [ "$aktuell" != 1 ]; then
    commit=$(commit_von "$ref") || {
      echo "Handbuch $version: Zweig $ref nicht gefunden (data/versionen.toml)" >&2
      exit 1
    }
    echo "Handbuch $version aus $ref ($commit)"
    rm -rf "$quelle/site/content/handbuch" "$quelle/site/static/img"
    pfade=(site/content/handbuch)
    if git -C "$repo" cat-file -e "$commit:site/static/img" 2>/dev/null; then
      pfade+=(site/static/img)
    fi
    git -C "$repo" archive --format=tar "$commit" "${pfade[@]}" | tar -x -C "$quelle"
  fi
  # the page list in the order Hugo derives the URLs from: file name = path
  for datei in "$quelle/site/content/handbuch/"*.md; do
    name=$(basename "$datei" .md)
    if ! [[ $name =~ ^(_index|[a-z0-9][a-z0-9-]*)$ ]]; then
      echo "Handbuch $version: Dateiname $name.md ergibt keine vorhersagbare Adresse (nur a-z, 0-9, -)" >&2
      exit 1
    fi
    printf '%s\t%s\n' "$version" "$name" >>"$work/seiten.tsv"
  done
done <"$work/linien.txt"

python3 - "$work/seiten.tsv" >"$work/handbuch_seiten.json" <<'PY'
import json, sys
seiten = {}
with open(sys.argv[1], encoding="utf-8") as f:
    for zeile in f:
        version, name = zeile.rstrip("\n").split("\t")
        seiten.setdefault(version, []).append(name)
print(json.dumps(seiten, indent=1, sort_keys=True))
PY

# 2. build every line
while IFS='|' read -r version ref pfad aktuell; do
  quelle="$work/linie-$version/site"
  cp "$work/handbuch_seiten.json" "$quelle/data/handbuch_seiten.json"
  if [ "$aktuell" = 1 ]; then
    echo "Baue Website mit Handbuch $version (aktuell)"
    hugo --source "$quelle" --minify --destination "$out" "$@"
    continue
  fi

  echo "Baue Handbuch $version nach /$pfad/handbuch/"
  if [ -e "$out/$pfad" ]; then
    echo "/$pfad gibt es schon in der Website – anderen pfad für $version wählen" >&2
    exit 1
  fi
  cat >"$work/linie-$version/linie.toml" <<EOF
[params.handbuchlinie]
version = "$version"
pfad = "$pfad"

[permalinks.page]
handbuch = "/$pfad/handbuch/:contentbasename/"

[permalinks.section]
handbuch = "/$pfad/handbuch/"
EOF
  ziel="$work/linie-$version/public"
  hugo --source "$quelle" --minify --destination "$ziel" \
    --config "$quelle/hugo.toml,$work/linie-$version/linie.toml" "$@"
  if [ ! -f "$ziel/$pfad/handbuch/index.html" ]; then
    echo "Handbuch $version: $pfad/handbuch/index.html fehlt nach dem Bau" >&2
    exit 1
  fi
  mkdir -p "$out/$pfad"
  cp -a "$ziel/$pfad/handbuch" "$out/$pfad/handbuch"

  # pictures of this line: only those its pages use, from its own static/img.
  # Older lines get their pictures only through the bild shortcode (it adds
  # the /<pfad>/ prefix); a plain Markdown image would show the current one.
  { grep -rhoE "/${pfad//./\\.}/img/[^\"' >)]+" "$out/$pfad/handbuch" || true; } | sort -u | while read -r bild; do
    rel=${bild#/"$pfad"/}
    if [ ! -f "$ziel/$rel" ]; then
      echo "Handbuch $version: Bild $rel fehlt" >&2
      exit 1
    fi
    mkdir -p "$out/$pfad/$(dirname "$rel")"
    cp "$ziel/$rel" "$out/$pfad/$rel"
  done

  # CSS and JS are built from the same assets and so carry the same
  # fingerprint as in the main build; copy any that are missing all the same
  for dir in css js; do
    [ -d "$ziel/$dir" ] || continue
    (cd "$ziel" && find "$dir" -type f) | while read -r datei; do
      if [ ! -e "$out/$datei" ]; then
        mkdir -p "$out/$(dirname "$datei")"
        cp "$ziel/$datei" "$out/$datei"
      fi
    done
  done
done <"$work/linien.txt"
