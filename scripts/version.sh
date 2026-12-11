#!/usr/bin/env bash
# Fonte única da versão do workspace e da checagem de sincronia entre as
# quatro fontes que duplicam a versão:
#   Cargo.toml [workspace.package], packaging/PKGBUILD (pkgver=),
#   crates/kai-gui/frontend/package.json ("version") e
#   crates/kai-gui/tauri.conf.json ("version").
#
# Uso (sourceable, bash 4+):
#   source scripts/version.sh
#   workspace_version [arquivo]      padrao: Cargo.toml
#   pkgbuild_version [arquivo]       padrao: packaging/PKGBUILD
#   package_json_version [arquivo]   padrao: crates/kai-gui/frontend/package.json
#   tauri_conf_version [arquivo]     padrao: crates/kai-gui/tauri.conf.json
#   check_versions [raiz]            padrao: cwd; se cwd nao for a raiz do
#                                    repo, usa a raiz relativa a este arquivo
#
# Executado diretamente, roda check_versions:
#   bash scripts/version.sh [raiz]
#
# Dependencias: awk (TOML/PKGBUILD) e python3 (JSON, stdlib); sem jq.
# Sem python3, os JSONs usam fallback awk na primeira chave "version".

_KAI_VERSION_SH_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd -P)" || _KAI_VERSION_SH_DIR=""

workspace_version() {
  local file="${1:-Cargo.toml}"
  [[ -f "$file" ]] || return 1
  local version
  version=$(awk '
    /^\[workspace\.package\][[:space:]]*$/ { in_package = 1; next }
    /^\[/ { in_package = 0 }
    in_package && /^[[:space:]]*version[[:space:]]*=/ { split($0, fields, "\""); print fields[2]; exit }
  ' "$file") || return 1
  [[ -n "$version" ]] || return 1
  printf '%s\n' "$version"
}

pkgbuild_version() {
  local file="${1:-packaging/PKGBUILD}"
  [[ -f "$file" ]] || return 1
  local version
  version=$(awk -v sq="'" '
    /^pkgver=/ {
      sub(/^pkgver=/, "")
      sub(/[[:space:]]*#.*$/, "")
      sub(/^[[:space:]]+/, "")
      sub(/[[:space:]]+$/, "")
      gsub(/"/, "")
      gsub(sq, "")
      print
      exit
    }
  ' "$file") || return 1
  [[ -n "$version" ]] || return 1
  printf '%s\n' "$version"
}

_kai_json_version() {
  local file="$1"
  [[ -f "$file" ]] || return 1
  local version
  if command -v python3 >/dev/null 2>&1; then
    version=$(python3 -c '
import json
import sys
with open(sys.argv[1], encoding="utf-8") as f:
    data = json.load(f)
value = data.get("version", "") if isinstance(data, dict) else ""
if not value:
    sys.exit(1)
print(value)
' "$file") || return 1
  else
    version=$(awk '/"version"[[:space:]]*:/ { split($0, fields, "\""); print fields[4]; exit }' "$file") || return 1
  fi
  [[ -n "$version" ]] || return 1
  printf '%s\n' "$version"
}

package_json_version() {
  _kai_json_version "${1:-crates/kai-gui/frontend/package.json}"
}

tauri_conf_version() {
  _kai_json_version "${1:-crates/kai-gui/tauri.conf.json}"
}

check_versions() {
  local root="${1:-}"
  if [[ -z "$root" ]]; then
    if [[ -f "Cargo.toml" ]]; then
      root="."
    elif [[ -n "${_KAI_VERSION_SH_DIR:-}" && -f "${_KAI_VERSION_SH_DIR}/../Cargo.toml" ]]; then
      root="$(dirname -- "$_KAI_VERSION_SH_DIR")"
    else
      root="."
    fi
  fi

  local cargo_file="$root/Cargo.toml"
  local pkgbuild_file="$root/packaging/PKGBUILD"
  local package_file="$root/crates/kai-gui/frontend/package.json"
  local tauri_file="$root/crates/kai-gui/tauri.conf.json"

  local l_cargo="${cargo_file#./}"
  local l_pkgbuild="${pkgbuild_file#./}"
  local l_package="${package_file#./}"
  local l_tauri="${tauri_file#./}"

  local v_cargo="" v_pkgbuild="" v_package="" v_tauri=""
  v_cargo=$(workspace_version "$cargo_file") || v_cargo=""
  v_pkgbuild=$(pkgbuild_version "$pkgbuild_file") || v_pkgbuild=""
  v_package=$(package_json_version "$package_file") || v_package=""
  v_tauri=$(tauri_conf_version "$tauri_file") || v_tauri=""

  local m_cargo="" m_pkgbuild="" m_package="" m_tauri=""
  if [[ -z "$v_cargo" ]]; then m_cargo=" (diverge)"; fi
  if [[ -z "$v_pkgbuild" || "$v_pkgbuild" != "$v_cargo" ]]; then m_pkgbuild=" (diverge)"; fi
  if [[ -z "$v_package" || "$v_package" != "$v_cargo" ]]; then m_package=" (diverge)"; fi
  if [[ -z "$v_tauri" || "$v_tauri" != "$v_cargo" ]]; then m_tauri=" (diverge)"; fi

  if [[ -n "$m_cargo" || -n "$m_pkgbuild" || -n "$m_package" || -n "$m_tauri" ]]; then
    printf 'ERRO: sincronia de versões falhou (referência: %s: %s)\n' "$l_cargo" "${v_cargo:-<não encontrada>}" >&2
    printf '  %s: %s%s\n' "$l_cargo" "${v_cargo:-<não encontrada>}" "$m_cargo" >&2
    printf '  %s: %s%s\n' "$l_pkgbuild" "${v_pkgbuild:-<não encontrada>}" "$m_pkgbuild" >&2
    printf '  %s: %s%s\n' "$l_package" "${v_package:-<não encontrada>}" "$m_package" >&2
    printf '  %s: %s%s\n' "$l_tauri" "${v_tauri:-<não encontrada>}" "$m_tauri" >&2
    return 1
  fi

  printf 'versões sincronizadas: %s=%s %s=%s %s=%s %s=%s\n' \
    "$l_cargo" "$v_cargo" "$l_pkgbuild" "$v_pkgbuild" \
    "$l_package" "$v_package" "$l_tauri" "$v_tauri"
}

if [[ "${BASH_SOURCE[0]:-}" == "${0:-}" ]]; then
  check_versions "${1:-}"
fi
