#!/usr/bin/env bash
set -euo pipefail

fail() {
  echo "::error::$1" >&2
  exit 1
}

usage() {
  echo "Uso:" >&2
  echo "  make-dist.sh tar <tag> <stagedir>" >&2
  echo "  make-dist.sh checksums <distdir>" >&2
}

# O script roda a partir da raiz do repo (derivada da própria localização),
# então caminhos relativos como dist/ são resolvidos em relação a ela.
script_dir="$(cd "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/../.." && pwd)"
cd "$repo_root"

cmd_tar() {
  local tag=${1:-} stagedir=${2:-}
  (( $# <= 2 )) || { usage; fail "Argumentos em excesso para o subcomando tar."; }
  [[ -n "$tag" ]] || { usage; fail "Tag vazia para o subcomando tar."; }

  local ver="${tag#v}"
  [[ "$ver" =~ ^[A-Za-z0-9._+-]+$ ]] || fail "Tag inválida: $tag"

  local root="kai-assistant-${ver}-x86_64-linux"
  # stagedir é o diretório pai de $root; vazio usa RUNNER_TEMP (como no
  # workflow) ou um temporário. Se o basename já for $root, stagedir é
  # tratado como o próprio diretório do pacote.
  local stage_parent created_stage_parent=false
  if [[ -z "$stagedir" ]]; then
    if [[ -n "${RUNNER_TEMP:-}" ]]; then
      stage_parent="$RUNNER_TEMP"
    else
      stage_parent="$(mktemp -d)"
      created_stage_parent=true
    fi
  elif [[ "$(basename -- "$stagedir")" == "$root" ]]; then
    stage_parent="$(dirname -- "$stagedir")"
  else
    stage_parent="$stagedir"
  fi
  local stage="$stage_parent/$root"

  rm -rf -- "$stage"
  mkdir -p "${stage}/usr/bin" \
           "${stage}/usr/lib/systemd/user" \
           "${stage}/usr/share/applications" \
           "${stage}/usr/share/icons/hicolor/scalable/apps" \
           "${stage}/usr/share/doc/kai-assistant"
  install -Dm755 target/release/kai "${stage}/usr/bin/kai"
  install -Dm755 target/release/kai-daemon "${stage}/usr/bin/kai-daemon"
  install -Dm755 target/release/kai-gui "${stage}/usr/bin/kai-gui"
  install -Dm644 packaging/kai-daemon.service "${stage}/usr/lib/systemd/user/kai-daemon.service"
  install -Dm644 packaging/kai.desktop "${stage}/usr/share/applications/kai.desktop"
  install -Dm644 packaging/kai.svg "${stage}/usr/share/icons/hicolor/scalable/apps/kai.svg"
  local doc
  for doc in README.md SPEC.md ARCHITECTURE.md ROADMAP.md LICENSE; do
    install -Dm644 "$doc" "${stage}/usr/share/doc/kai-assistant/$doc"
  done
  local ofl_files=() f
  shopt -s nullglob
  ofl_files=(crates/kai-gui/frontend/public/fonts/*-OFL.txt)
  shopt -u nullglob
  (( ${#ofl_files[@]} > 0 )) || fail "fontes OFL não encontradas em crates/kai-gui/frontend/public/fonts/*-OFL.txt"
  for f in "${ofl_files[@]}"; do
    install -Dm644 "$f" "${stage}/usr/share/doc/kai-assistant/$(basename -- "$f")"
  done
  install -Dm644 examples/config.yaml "${stage}/usr/share/doc/kai-assistant/config.example.yaml"
  mkdir -p dist
  tar -czf "dist/${root}.tar.gz" -C "$stage_parent" "$root"
  (cd dist && sha256sum "./${root}.tar.gz" > sha256sums.txt)
  if [[ "$created_stage_parent" == true ]]; then
    rm -rf -- "$stage_parent"
  fi
  ls -lh dist
}

cmd_checksums() {
  local distdir=${1:-}
  (( $# == 1 )) || { usage; fail "Informe exatamente um diretório para o subcomando checksums."; }
  [[ -n "$distdir" ]] || { usage; fail "Diretório de checksums vazio."; }
  [[ -d "$distdir" ]] || fail "Diretório não encontrado: $distdir"

  local tarballs=() pkgs=()
  shopt -s nullglob
  tarballs=("$distdir"/*.tar.gz)
  pkgs=("$distdir"/*.pkg.tar.zst)
  shopt -u nullglob
  (( ${#tarballs[@]} > 0 )) || fail "nenhum arquivo *.tar.gz encontrado em $distdir"
  (( ${#pkgs[@]} > 0 )) || fail "nenhum arquivo *.pkg.tar.zst encontrado em $distdir"

  (cd "$distdir" && sha256sum ./*.tar.gz ./*.pkg.tar.zst > sha256sums.txt)
  ls -lh "$distdir"
  cat "$distdir/sha256sums.txt"
}

mode=${1:-}
case "$mode" in
  tar) shift; cmd_tar "$@" ;;
  checksums) shift; cmd_checksums "$@" ;;
  *) usage; fail "Subcomando inválido: ${mode:-<vazio>}" ;;
esac
