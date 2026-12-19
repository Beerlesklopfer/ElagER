#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ElagER contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# Build the signed package repositories for the project website:
#   <out>/apt/   Debian/Ubuntu (dists/stable/main/binary-amd64, pool/main/e/elager)
#   <out>/rpm/   Fedora/RHEL, dnf (repodata/, signed packages)
#   <out>/elager.asc, <out>/elager.gpg   public signing key (armored, binary)
#   <out>/apt/elager.sources, <out>/rpm/elager.repo   ready-made source entries
# Packages: the .deb/.rpm assets of all published (not draft, not pre-)
# releases of the GitHub repository, fetched with gh.
#
# Environment:
#   ELAGER_REPO_GPG_PRIVATE_KEY  armored private signing key (required)
#   ELAGER_REPO_GPG_PASSPHRASE   its passphrase (empty: key without one)
#   ELAGER_REPO_URL              public base URL, e.g. https://elager.bernau.family
#   GH_REPO, GH_TOKEN            repository and token for gh
# Needs gh, gpg, apt-ftparchive (apt-utils), createrepo_c and rpmsign (rpm).
#
# Exit codes: 0 done, 3 no release has packages yet (nothing written to
# <out>), anything else an error (nothing written to <out>). Without a key the
# script stops: repositories are never published unsigned. A repository
# without packages (e.g. no .rpm in any release) is left out.

set -euo pipefail

die() { echo "Fehler: $*" >&2; exit 1; }

[[ $# -eq 1 ]] || die "Aufruf: $0 <Zielordner>"
out=$1
url=${ELAGER_REPO_URL:?ELAGER_REPO_URL fehlt}
url=${url%/}
[[ -n ${ELAGER_REPO_GPG_PRIVATE_KEY:-} ]] || die "ELAGER_REPO_GPG_PRIVATE_KEY fehlt – Paketquellen werden nicht unsigniert veröffentlicht"
for tool in gh gpg apt-ftparchive createrepo_c rpmsign; do
    command -v "$tool" >/dev/null || die "$tool nicht gefunden"
done

work=$(mktemp -d "${TMPDIR:-/tmp}/elager-repo.XXXXXX")
trap 'gpgconf --homedir "$work/gnupg" --kill all >/dev/null 2>&1 || true; rm -rf "$work"' EXIT

# --- signing key in a throwaway keyring --------------------------------------
umask 077
export GNUPGHOME="$work/gnupg"
mkdir -p "$GNUPGHOME"
pass="$work/passphrase"
printf '%s' "${ELAGER_REPO_GPG_PASSPHRASE:-}" >"$pass"
printf '%s\n' "$ELAGER_REPO_GPG_PRIVATE_KEY" | gpg --batch --quiet --import
umask 022
keyid=$(gpg --batch --with-colons --list-secret-keys | awk -F: '$1=="fpr"{print $10; exit}')
[[ -n $keyid ]] || die "kein privater Schlüssel in ELAGER_REPO_GPG_PRIVATE_KEY"
echo "Signaturschlüssel: $keyid"
gpg_sign=(gpg --batch --yes --pinentry-mode loopback --passphrase-file "$pass" --local-user "$keyid")

# --- packages of the published releases --------------------------------------
gh release list --limit 200 --json tagName,isDraft,isPrerelease \
    --jq '.[] | select((.isDraft | not) and (.isPrerelease | not)) | .tagName' >"$work/tags" \
    || die "Releases können nicht gelesen werden (gh release list)"
dl="$work/download"
mkdir -p "$dl"
: >"$work/names"
while read -r tag; do
    [[ -n $tag ]] || continue
    gh release view "$tag" --json assets \
        --jq '.assets[].name | select(endswith(".deb") or endswith(".rpm"))' >"$work/these" \
        || die "Release $tag kann nicht gelesen werden"
    if [[ ! -s $work/these ]]; then
        echo "Hinweis: $tag hat keine .deb/.rpm-Pakete"
        continue
    fi
    cat "$work/these" >>"$work/names"
    gh release download "$tag" --dir "$dl" --pattern '*.deb' --pattern '*.rpm' --skip-existing \
        || die "Pakete von $tag lassen sich nicht laden"
done <"$work/tags"
# the same file name in two releases lands once
expected=$(sort -u "$work/names" | wc -l)
shopt -s nullglob
debs=("$dl"/*.deb)
rpms=("$dl"/*.rpm)
got=$(( ${#debs[@]} + ${#rpms[@]} ))
echo "Pakete: ${#debs[@]} deb, ${#rpms[@]} rpm (erwartet $expected)"
[[ $got -eq $expected ]] || die "$got statt $expected Paketen geladen"
if [[ $got -eq 0 ]]; then
    echo "Noch kein Release mit .deb- oder .rpm-Paketen – keine Paketquellen."
    exit 3
fi

site="$work/site"
mkdir -p "$site"
gpg --batch --armor --export "$keyid" >"$site/elager.asc"
gpg --batch --export "$keyid" >"$site/elager.gpg"

# --- apt ----------------------------------------------------------------------
if [[ ${#debs[@]} -gt 0 ]]; then
    apt="$site/apt"
    mkdir -p "$apt/pool/main/e/elager" "$apt/dists/stable/main/binary-amd64"
    cp "${debs[@]}" "$apt/pool/main/e/elager/"
    (
        cd "$apt"
        apt-ftparchive packages pool >dists/stable/main/binary-amd64/Packages
        gzip -9nkf dists/stable/main/binary-amd64/Packages
        apt-ftparchive \
            -o APT::FTPArchive::Release::Origin=ElageR \
            -o APT::FTPArchive::Release::Label=ElageR \
            -o APT::FTPArchive::Release::Suite=stable \
            -o APT::FTPArchive::Release::Codename=stable \
            -o APT::FTPArchive::Release::Architectures=amd64 \
            -o APT::FTPArchive::Release::Components=main \
            -o APT::FTPArchive::Release::Description="ElagER-Pakete" \
            release dists/stable >"$work/Release"
        mv "$work/Release" dists/stable/Release
        "${gpg_sign[@]}" --clearsign -o dists/stable/InRelease dists/stable/Release
        "${gpg_sign[@]}" --armor --detach-sign -o dists/stable/Release.gpg dists/stable/Release
    )
    cat >"$apt/elager.sources" <<EOF
Types: deb
URIs: $url/apt
Suites: stable
Components: main
Architectures: amd64
Signed-By: /etc/apt/keyrings/elager.gpg
EOF
else
    echo "Hinweis: keine .deb-Pakete – keine apt-Quelle."
fi

# --- rpm ----------------------------------------------------------------------
if [[ ${#rpms[@]} -gt 0 ]]; then
    rpmdir="$site/rpm"
    mkdir -p "$rpmdir/packages"
    cp "${rpms[@]}" "$rpmdir/packages/"
    # sign the packages themselves (the release assets stay unsigned)
    rpmsign --addsign \
        --define "_gpg_name $keyid" \
        --define "_gpg_sign_cmd_extra_args --pinentry-mode loopback --passphrase-file $pass" \
        "$rpmdir"/packages/*.rpm >/dev/null
    createrepo_c --quiet "$rpmdir"
    "${gpg_sign[@]}" --armor --detach-sign -o "$rpmdir/repodata/repomd.xml.asc" "$rpmdir/repodata/repomd.xml"
    cat >"$rpmdir/elager.repo" <<EOF
[elager]
name=ElagER
baseurl=$url/rpm
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=$url/elager.asc
EOF
else
    echo "Hinweis: keine .rpm-Pakete – keine dnf-Quelle."
fi

mkdir -p "$out"
cp -r "$site/." "$out/"
echo "Paketquellen in $out"
