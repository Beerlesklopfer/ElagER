#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ElagER contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# Smoke test of the Linux packages in a fresh Debian container (as root):
# install elager_*.deb and elager-cli_*.deb from DIR with apt (pulls the
# dependencies, so the package's Depends are checked too), then
#  - elager --version, elager-cli --version
#  - elager new-db on a new SQLite file
#  - MCP over stdio: initialize, notifications/initialized, tools/list
#
#   .github/scripts/linux-smoke.sh dist
#
# Used by .github/workflows/linux-packages.yml in debian:12 and debian:13.
# Not for a workstation: it installs packages and writes to /tmp.

set -euo pipefail

die() { echo "::error::$*" >&2; exit 1; }
step() { printf '\n==> %s\n' "$*"; }

[[ $# -eq 1 ]] || die "Aufruf: $0 <Ordner mit den .deb-Paketen>"
[[ $EUID -eq 0 ]] || die "nur als root in einem Wegwerf-Container"
dir=$(cd "$1" && pwd)

shopt -s nullglob
debs=("$dir"/elager_*_amd64.deb "$dir"/elager-cli_*_amd64.deb)
shopt -u nullglob
[[ ${#debs[@]} -eq 2 ]] || die "erwartet je ein elager_*.deb und elager-cli_*.deb in $dir, gefunden: ${#debs[@]}"

step "System"
cat /etc/debian_version
getconf GNU_LIBC_VERSION

step "Pakete installieren: ${debs[*]##*/}"
export DEBIAN_FRONTEND=noninteractive
apt-get update -q
apt-get install -y -q --no-install-recommends "${debs[@]}"
dpkg -s elager | grep -E '^(Version|Depends):'
dpkg -s elager-cli | grep -E '^(Version|Depends):'

step "elager --version, elager-cli --version"
elager --version
elager-cli --version

work=$(mktemp -d /tmp/elager-smoke.XXXXXX)
db="$work/x.sqlite"

step "elager new-db $db"
elager new-db "$db"
[[ -s $db ]] || die "elager new-db hat $db nicht angelegt"

step "MCP über stdio: initialize, tools/list"
cat >"$work/in.jsonl" <<'JSON'
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}
JSON
# The MCP instance starts `elager serve` in the background (no running
# instance) and waits for it; give a cold container more time than the 30 s.
export ELAGER_START_WAIT=90
serverlog="${XDG_STATE_HOME:-$HOME/.local/state}/elager/elager.log"
fail() { cat "$work/out.jsonl" "$work/err.log" >&2; [[ -f $serverlog ]] && tail -n 50 "$serverlog" >&2; die "$*"; }
# stdout to a file: a background server started by the MCP instance must not
# hold a pipe open that this script waits on
rc=0
timeout 120 elager --db "sqlite://$db" --ai-readonly mcp <"$work/in.jsonl" >"$work/out.jsonl" 2>"$work/err.log" || rc=$?
[[ $rc -eq 0 ]] || fail "elager mcp endete mit $rc"
grep -q '"id":1' "$work/out.jsonl" && grep -q '"serverInfo"' "$work/out.jsonl" \
    || fail "keine Antwort auf initialize"
grep '"id":2' "$work/out.jsonl" | grep -q '"tools":\[{' \
    || fail "tools/list ohne Werkzeuge"
n=$(grep '"id":2' "$work/out.jsonl" | grep -o '"name":"[a-z_]*"' | wc -l)
echo "initialize beantwortet, tools/list: $n Namen"
[[ $n -ge 10 ]] || die "tools/list liefert nur $n Namen"

echo
echo "Rauchtest bestanden ($(. /etc/os-release && echo "$PRETTY_NAME"))."
