#!/usr/bin/env bash
# Builds the source tarball expected by PKGBUILD (top-level dir kai-assistant-<ver>).
set -euo pipefail

# shellcheck source=../scripts/version.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/../scripts/version.sh"

cd "$(dirname "$0")/.."

if ! ver=$(workspace_version Cargo.toml); then
  echo "ERRO: não foi possível extrair a versão do workspace no Cargo.toml." >&2
  exit 1
fi
name=kai-assistant
out="packaging/${name}-${ver}.tar.gz"

rm -f "$out"
tar --transform "s|^\./|${name}-${ver}/|" \
    --exclude='*.db' --exclude='*.db-wal' --exclude='*.db-shm' \
    --exclude='*/node_modules' --exclude='*/target' --exclude='*/dist' \
    --exclude='*/.impeccable' \
    -czf "$out" \
    ./Cargo.toml ./Cargo.lock ./crates ./docs ./examples ./packaging/PKGBUILD \
    ./packaging/kai-daemon.service ./packaging/kai.desktop ./packaging/kai.svg \
    ./README.md ./SPEC.md ./ARCHITECTURE.md ./ROADMAP.md ./SABATINA.md ./GLOSSARY.md ./LICENSE

echo "gerado: $out"
