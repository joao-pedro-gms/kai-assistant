#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "$0")" && pwd)"
make_dist="$script_dir/make-dist.sh"
root="$(mktemp -d)"
trap 'rm -rf -- "$root"' EXIT

make_fake_tree() {
  local dir="$1" with_ofl="${2:-true}" bin doc
  mkdir -p "$dir/.github/scripts" \
           "$dir/target/release" \
           "$dir/packaging" \
           "$dir/examples" \
           "$dir/crates/kai-gui/frontend/public/fonts"
  cp "$make_dist" "$dir/.github/scripts/make-dist.sh"
  for bin in kai kai-daemon kai-gui; do
    printf '#!/bin/sh\necho dummy %s\n' "$bin" > "$dir/target/release/$bin"
    chmod +x "$dir/target/release/$bin"
  done
  printf '[Unit]\nDescription=dummy\n' > "$dir/packaging/kai-daemon.service"
  printf '[Desktop Entry]\nName=dummy\n' > "$dir/packaging/kai.desktop"
  printf '<svg xmlns="http://www.w3.org/2000/svg"></svg>\n' > "$dir/packaging/kai.svg"
  for doc in README.md SPEC.md ARCHITECTURE.md ROADMAP.md LICENSE; do
    printf '%s dummy\n' "$doc" > "$dir/$doc"
  done
  printf 'config: dummy\n' > "$dir/examples/config.yaml"
  if [[ "$with_ofl" == true ]]; then
    printf 'OFL dummy\n' > "$dir/crates/kai-gui/frontend/public/fonts/fake-OFL.txt"
  fi
}

assert_file() {
  [[ -f "$1" ]] || { echo "Arquivo esperado não encontrado: $1" >&2; exit 1; }
}

expect_fail() {
  local expected="$1"
  shift
  local log="$root/last-log.txt"
  if "$@" >"$log" 2>&1; then
    echo "O comando deveria falhar: $expected" >&2
    cat "$log" >&2
    exit 1
  fi
  grep -Fq -- "$expected" "$log" || {
    echo "Mensagem esperada não encontrada: $expected" >&2
    cat "$log" >&2
    exit 1
  }
}

# tar: tarball criado com os caminhos esperados.
fake="$root/tar-tree"
make_fake_tree "$fake"
stage_parent="$root/stage-tar"
(cd "$fake" && bash "$fake/.github/scripts/make-dist.sh" tar v1.2.3 "$stage_parent" >/dev/null)
tarball="$fake/dist/kai-assistant-1.2.3-x86_64-linux.tar.gz"
assert_file "$tarball"
assert_file "$fake/dist/sha256sums.txt"
(cd "$fake/dist" && sha256sum -c sha256sums.txt >/dev/null)
tar -tzf "$tarball" > "$root/tar-list.txt"
for expected in \
  "kai-assistant-1.2.3-x86_64-linux/usr/bin/kai" \
  "kai-assistant-1.2.3-x86_64-linux/usr/bin/kai-daemon" \
  "kai-assistant-1.2.3-x86_64-linux/usr/bin/kai-gui" \
  "kai-assistant-1.2.3-x86_64-linux/usr/lib/systemd/user/kai-daemon.service" \
  "kai-assistant-1.2.3-x86_64-linux/usr/share/applications/kai.desktop" \
  "kai-assistant-1.2.3-x86_64-linux/usr/share/icons/hicolor/scalable/apps/kai.svg" \
  "kai-assistant-1.2.3-x86_64-linux/usr/share/doc/kai-assistant/README.md" \
  "kai-assistant-1.2.3-x86_64-linux/usr/share/doc/kai-assistant/SPEC.md" \
  "kai-assistant-1.2.3-x86_64-linux/usr/share/doc/kai-assistant/ARCHITECTURE.md" \
  "kai-assistant-1.2.3-x86_64-linux/usr/share/doc/kai-assistant/ROADMAP.md" \
  "kai-assistant-1.2.3-x86_64-linux/usr/share/doc/kai-assistant/LICENSE" \
  "kai-assistant-1.2.3-x86_64-linux/usr/share/doc/kai-assistant/fake-OFL.txt" \
  "kai-assistant-1.2.3-x86_64-linux/usr/share/doc/kai-assistant/config.example.yaml"; do
  grep -Fxq -- "$expected" "$root/tar-list.txt" || {
    echo "Caminho ausente no tarball: $expected" >&2
    cat "$root/tar-list.txt" >&2
    exit 1
  }
done

# tar com stagedir vazio (forma chamada pelo workflow, via RUNNER_TEMP).
fake_empty="$root/tar-empty-tree"
make_fake_tree "$fake_empty"
(cd "$fake_empty" && RUNNER_TEMP="$root/runner-temp" bash "$fake_empty/.github/scripts/make-dist.sh" tar v1.2.3 "" >/dev/null)
assert_file "$fake_empty/dist/kai-assistant-1.2.3-x86_64-linux.tar.gz"

# checksums com os dois tipos: passa, atualiza o sha256sums.txt e é idempotente.
fake_sums="$root/checksums-tree"
make_fake_tree "$fake_sums"
mkdir -p "$fake_sums/dist"
printf 'tarball dummy\n' > "$fake_sums/dist/kai-assistant-1.2.3-x86_64-linux.tar.gz"
printf 'pacote dummy\n' > "$fake_sums/dist/kai-assistant-1.2.3-1-x86_64.pkg.tar.zst"
(cd "$fake_sums/dist" && sha256sum ./*.tar.gz > sha256sums.txt)
(cd "$fake_sums" && bash "$fake_sums/.github/scripts/make-dist.sh" checksums dist >/dev/null)
grep -Fq 'kai-assistant-1.2.3-x86_64-linux.tar.gz' "$fake_sums/dist/sha256sums.txt" || { echo "sha256sums.txt sem o tarball" >&2; cat "$fake_sums/dist/sha256sums.txt" >&2; exit 1; }
grep -Fq 'kai-assistant-1.2.3-1-x86_64.pkg.tar.zst' "$fake_sums/dist/sha256sums.txt" || { echo "sha256sums.txt sem o pacote Arch" >&2; cat "$fake_sums/dist/sha256sums.txt" >&2; exit 1; }
[[ "$(wc -l < "$fake_sums/dist/sha256sums.txt")" -eq 2 ]] || { echo "sha256sums.txt deveria ter 2 linhas" >&2; cat "$fake_sums/dist/sha256sums.txt" >&2; exit 1; }
(cd "$fake_sums/dist" && sha256sum -c sha256sums.txt >/dev/null)
(cd "$fake_sums" && bash "$fake_sums/.github/scripts/make-dist.sh" checksums dist >/dev/null)
[[ "$(wc -l < "$fake_sums/dist/sha256sums.txt")" -eq 2 ]] || { echo "checksums deveria ser idempotente (2 linhas)" >&2; cat "$fake_sums/dist/sha256sums.txt" >&2; exit 1; }

# checksums sem o .pkg.tar.zst falha.
fake_missing_pkg="$root/missing-pkg-tree"
make_fake_tree "$fake_missing_pkg"
mkdir -p "$fake_missing_pkg/dist"
printf 'tarball dummy\n' > "$fake_missing_pkg/dist/kai-assistant-1.2.3-x86_64-linux.tar.gz"
(cd "$fake_missing_pkg/dist" && sha256sum ./*.tar.gz > sha256sums.txt)
expect_fail 'nenhum arquivo *.pkg.tar.zst encontrado' bash "$fake_missing_pkg/.github/scripts/make-dist.sh" checksums dist

# checksums sem o .tar.gz falha.
fake_missing_tar="$root/missing-tar-tree"
make_fake_tree "$fake_missing_tar"
mkdir -p "$fake_missing_tar/dist"
printf 'pacote dummy\n' > "$fake_missing_tar/dist/kai-assistant-1.2.3-1-x86_64.pkg.tar.zst"
expect_fail 'nenhum arquivo *.tar.gz encontrado' bash "$fake_missing_tar/.github/scripts/make-dist.sh" checksums dist

# Fontes OFL ausentes falham, sem publicar tarball.
fake_ofl="$root/missing-ofl-tree"
make_fake_tree "$fake_ofl" false
expect_fail 'fontes OFL não encontradas em crates/kai-gui/frontend/public/fonts/*-OFL.txt' bash "$fake_ofl/.github/scripts/make-dist.sh" tar v1.2.3 "$root/stage-ofl"
[[ ! -e "$fake_ofl/dist/kai-assistant-1.2.3-x86_64-linux.tar.gz" ]] || { echo "tarball não deveria existir sem fontes OFL" >&2; exit 1; }

# Argumentos inválidos falham.
expect_fail 'Subcomando inválido' bash "$fake/.github/scripts/make-dist.sh" foo
expect_fail 'Informe exatamente um diretório para o subcomando checksums.' bash "$fake/.github/scripts/make-dist.sh" checksums

echo "Montagem do tarball e checksums aprovada."
