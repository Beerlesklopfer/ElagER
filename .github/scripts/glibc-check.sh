#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ElagER contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# Fail when an ELF program needs a newer glibc than the oldest supported
# Linux base (Debian 12 bookworm: glibc 2.36). Reads the versioned symbols
# of the dynamic symbol table (objdump -T, binutils) and compares the highest
# GLIBC_x.y with MAX.
#
#   .github/scripts/glibc-check.sh 2.36 target/release/elager target/release/elager-cli
#
# Used by .github/workflows/linux-packages.yml after the build.

set -euo pipefail

die() { echo "::error::$*" >&2; exit 1; }

[[ $# -ge 2 ]] || die "Aufruf: $0 <höchste glibc, z. B. 2.36> <Programm>…"
max=$1
shift
[[ $max =~ ^[0-9]+(\.[0-9]+)+$ ]] || die "keine glibc-Version: $max"
command -v objdump >/dev/null || die "objdump fehlt (Paket binutils)"

# true when version $1 is newer than $2
newer() { [[ $1 != "$2" && $(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -n1) == "$1" ]]; }

status=0
for bin in "$@"; do
    [[ -f $bin ]] || die "$bin fehlt"
    syms=$(objdump -T "$bin") || die "$bin: objdump -T fehlgeschlagen (kein dynamisch gelinktes ELF?)"
    need=$(grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' <<<"$syms" | sed 's/^GLIBC_//' | sort -uV | tail -n1 || true)
    [[ -n $need ]] || die "$bin: keine GLIBC-Symbole gefunden"
    if newer "$need" "$max"; then
        echo "::error::$bin braucht glibc $need, unterstützt wird höchstens $max (Debian 12). Symbole über $max:" >&2
        grep -E 'GLIBC_[0-9]+(\.[0-9]+)+' <<<"$syms" | while read -r line; do
            v=$(grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' <<<"$line" | head -n1)
            v=${v#GLIBC_}
            if newer "$v" "$max"; then echo "  $line" >&2; fi
        done
        status=1
    else
        echo "$bin: braucht glibc $need (höchstens $max erlaubt)"
    fi
done
exit $status
