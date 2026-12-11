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

check_frontend() {
  # Etapa de frontend (issue #18): roda antes do `cargo build --release` para
  # o binário embutir o dist fresco. Não duplicar no ci.yml: o workflow já
  # chama este script (fonte única do gate).
  #
  # npm ci: sempre no CI (CI=true; checkout limpo, instalação determinística
  # a partir do lockfile). Local, pula quando node_modules já existe para não
  # reinstalar à toa a cada gate; apague node_modules para forçar o ci.
  if [[ -n "${CI:-}" || ! -d crates/kai-gui/frontend/node_modules ]]; then
    npm ci --prefix crates/kai-gui/frontend --no-audit --no-fund || return 1
  else
    echo "node_modules ja existe (local); pulando npm ci."
  fi
  npm test --prefix crates/kai-gui/frontend || return 1
  # Frescor pré-build: um dist sujo/tamperado na árvore falha já aqui (o build
  # sobrescreveria a alteração e o diff pós-build não a veria).
  git diff --exit-code -- crates/kai-gui/frontend/dist || { echo "dist desatualizado: rode npm run build e commite crates/kai-gui/frontend/dist" >&2; return 1; }
  npm run build --prefix crates/kai-gui/frontend || return 1
  # Frescor pós-build: em checkout limpo (CI) é este diff que detecta o dist
  # commitado desatualizado em relação ao código-fonte do frontend.
  git diff --exit-code -- crates/kai-gui/frontend/dist || { echo "dist desatualizado: rode npm run build e commite crates/kai-gui/frontend/dist" >&2; return 1; }
}

if [[ -n "${CARGO_BUILD_JOBS:-}" ]]; then
  printf 'CARGO_BUILD_JOBS=%s\n' "$CARGO_BUILD_JOBS"
fi

run_step "cargo fmt --all -- --check" cargo fmt --all -- --check
run_step "cargo clippy --workspace --all-targets --locked -- -D warnings" cargo clippy --workspace --all-targets --locked -- -D warnings
run_step "cargo test --workspace --locked" cargo test --workspace --locked
run_step "frontend (npm ci/test/build + dist fresco)" check_frontend
run_step "cargo build --release --locked --bins" cargo build --release --locked --bins
run_step "bash -n (sintaxe dos scripts shell)" check_shell_syntax
run_step "shellcheck -x -S warning (scripts shell)" check_shellcheck
run_step "check_versions (sincronia das 4 fontes de versão)" check_versions
run_step "bash .github/scripts/test-release-source.sh" bash .github/scripts/test-release-source.sh
run_step "python3/yaml (.github/workflows/*.yml, examples/config.yaml)" validate_yaml

print_summary
printf '\ncheck.sh: todas as etapas passaram.\n'
