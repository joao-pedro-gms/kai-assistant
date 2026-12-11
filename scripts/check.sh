#!/usr/bin/env bash
# Gate completo local/CI: fonte única de verificação do workspace.
set -euo pipefail
cd "$(dirname "$0")/.."

# shellcheck source=scripts/version.sh
source scripts/version.sh

RESULTS=()

print_summary() {
  printf '\nResumo por etapa:\n'
  if ((${#RESULTS[@]} > 0)); then
    local line
    for line in "${RESULTS[@]}"; do
      printf '  %s\n' "$line"
    done
  fi
}

run_step() {
  local name="$1"
  shift
  printf '\n==> %s\n' "$name"
  if "$@"; then
    RESULTS+=("$name: OK")
    printf '[OK] %s\n' "$name"
  else
    local status=$?
    RESULTS+=("$name: FALHOU")
    printf '[FALHOU] %s\n' "$name" >&2
    print_summary
    exit "$status"
  fi
}

check_shell_syntax() {
  local files=()
  shopt -s nullglob
  files+=(.github/scripts/*.sh .claude/hooks/*.sh scripts/*.sh)
  shopt -u nullglob
  if [[ -f packaging/make-source.sh ]]; then
    files+=(packaging/make-source.sh)
  fi
  local file
  for file in "${files[@]}"; do
    printf 'bash -n %s\n' "$file"
    bash -n "$file" || return 1
  done
}

check_shellcheck() {
  if ! command -v shellcheck >/dev/null 2>&1; then
    echo "ERRO: shellcheck nao encontrado no PATH; instale o pacote shellcheck para executar esta etapa." >&2
    return 1
  fi
  local files=()
  shopt -s nullglob
  files=(scripts/*.sh .github/scripts/*.sh packaging/make-source.sh .claude/hooks/*.sh)
  shopt -u nullglob
  if ((${#files[@]} == 0)); then
    echo "ERRO: nenhum script encontrado para o shellcheck."
    return 1
  fi
  shellcheck -x -S warning "${files[@]}"
}

validate_yaml() {
  if ! python3 -c 'import yaml' >/dev/null 2>&1; then
    echo "ERRO: PyYAML nao disponivel para python3 (import yaml falhou); instale o pacote PyYAML para validar os arquivos YAML." >&2
    return 1
  fi
  local files=()
  shopt -s nullglob
  files+=(.github/workflows/*.yml)
  shopt -u nullglob
  if [[ -f examples/config.yaml ]]; then
    files+=(examples/config.yaml)
  fi
  if ((${#files[@]} == 0)); then
    echo "Nenhum arquivo YAML encontrado para validar."
    return 0
  fi
  python3 - "${files[@]}" <<'PY'
import sys

import yaml

for path in sys.argv[1:]:
    print(f"yaml: {path}")
    with open(path, encoding="utf-8") as f:
        yaml.safe_load(f)
PY
}

if [[ -n "${CARGO_BUILD_JOBS:-}" ]]; then
  printf 'CARGO_BUILD_JOBS=%s\n' "$CARGO_BUILD_JOBS"
fi

run_step "cargo fmt --all -- --check" cargo fmt --all -- --check
run_step "cargo clippy --workspace --all-targets --locked -- -D warnings" cargo clippy --workspace --all-targets --locked -- -D warnings
run_step "cargo test --workspace --locked" cargo test --workspace --locked
run_step "cargo build --release --locked --bins" cargo build --release --locked --bins
run_step "bash -n (sintaxe dos scripts shell)" check_shell_syntax
run_step "shellcheck -x -S warning (scripts shell)" check_shellcheck
run_step "check_versions (sincronia das 4 fontes de versão)" check_versions
run_step "bash .github/scripts/test-release-source.sh" bash .github/scripts/test-release-source.sh
run_step "python3/yaml (.github/workflows/*.yml, examples/config.yaml)" validate_yaml

print_summary
printf '\ncheck.sh: todas as etapas passaram.\n'
