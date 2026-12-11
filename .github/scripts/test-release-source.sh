#!/usr/bin/env bash
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/release-source.sh"
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
git init -q --initial-branch=main "$root/source"
git init -q --bare --initial-branch=main "$root/origin.git"
cd "$root/source"
git config user.name 'Release fixture'
git config user.email 'release@example.invalid'
git remote add origin "$root/origin.git"

export GITHUB_OUTPUT="$root/output"
export GITHUB_EVENT_NAME=workflow_dispatch
export GITHUB_REF=refs/heads/main
export RELEASE_INPUT_TAG=v1.2.3
export RELEASE_BUILD_TAG=v1.2.3

printf '[workspace.package]\nversion = "1.2.3"\n' > Cargo.toml
git add Cargo.toml
git commit -qm original
original=$(git rev-parse HEAD)
git commit -qm atual --allow-empty
export GITHUB_SHA RELEASE_BUILD_SHA
GITHUB_SHA=$(git rev-parse HEAD)
RELEASE_BUILD_SHA=$GITHUB_SHA

accept() {
  : > "$GITHUB_OUTPUT"
  bash "$script" validate
  diff -u <(printf 'tag=%s\nsha=%s\n' "$1" "$2") "$GITHUB_OUTPUT"
}

reject() {
  local expected=$1 mode=${2:-validate}
  : > "$GITHUB_OUTPUT"
  if bash "$script" "$mode" >"$root/log" 2>&1; then
    echo "A validação deveria falhar: $expected" >&2
    exit 1
  fi
  grep -Fq "$expected" "$root/log" || { cat "$root/log" >&2; exit 1; }
  [[ ! -s "$GITHUB_OUTPUT" ]]
}

accept v1.2.3 "$GITHUB_SHA" # dispatch manual sem tag existente
# Sem GITHUB_OUTPUT (fora do Actions): mensagem amigável, não erro do set -u
(
  unset GITHUB_OUTPUT
  if bash "$script" validate >"$root/log" 2>&1; then
    echo "A validação deveria falhar sem GITHUB_OUTPUT" >&2
    exit 1
  fi
  grep -Fq 'GITHUB_OUTPUT não definido; rode dentro do GitHub Actions ou exporte o arquivo.' "$root/log" || { cat "$root/log" >&2; exit 1; }
)
(RELEASE_INPUT_TAG='' reject 'SemVer')
(RELEASE_INPUT_TAG='v1.02.3' reject 'SemVer')
(RELEASE_INPUT_TAG='v1.2.3-01' reject 'SemVer')
(RELEASE_INPUT_TAG='v1.2.3 candidate' reject 'SemVer')
(RELEASE_INPUT_TAG='v1.2.3/preview' reject 'SemVer')
(RELEASE_INPUT_TAG='v1.2.4' reject 'não bate com a versão')
(GITHUB_EVENT_NAME=pull_request reject 'Evento inválido')
(GITHUB_REF=refs/tags/v1.2.4 reject 'ref do disparo')
# push deriva a tag de GITHUB_REF: ref de branch falha no SemVer, mesmo com RELEASE_INPUT_TAG válida
(GITHUB_EVENT_NAME=push GITHUB_REF=refs/heads/main reject 'SemVer')
# push com tag SemVer válida mas ref sem o prefixo refs/tags/: diverge de refs/tags/<tag>
(GITHUB_EVENT_NAME=push GITHUB_REF=v1.2.3 reject 'ref do disparo')
(GITHUB_SHA=invalid reject 'SHA do disparo inválido')
(GITHUB_SHA=$original reject 'Checkout diverge')
(GITHUB_EVENT_NAME=push GITHUB_REF=refs/tags/v1.2.3 reject 'não existe no checkout')

git tag v1.2.3 "$original"
reject 'commit diferente da fonte'
git tag -d v1.2.3 >/dev/null
git tag v1.2.3 "$GITHUB_SHA"
accept v1.2.3 "$GITHUB_SHA" # tag leve
git push -q origin 'refs/tags/v1.2.3:refs/tags/v1.2.3' # mesma tag leve no origin
[[ "$(git --git-dir="$root/origin.git" rev-parse 'refs/tags/v1.2.3^{commit}')" == "$GITHUB_SHA" ]]
accept v1.2.3 "$GITHUB_SHA" # tag leve já existente (local e remota) no commit correto
git --git-dir="$root/origin.git" update-ref -d refs/tags/v1.2.3 # restaura origin vazio para o prepare
git tag -d v1.2.3 >/dev/null
git tag -a v1.2.3 -m 'Tag de teste' "$GITHUB_SHA"
saved_event_name=$GITHUB_EVENT_NAME
saved_ref=$GITHUB_REF
saved_sha=$GITHUB_SHA
GITHUB_EVENT_NAME=push
GITHUB_REF=refs/tags/v1.2.3
GITHUB_SHA=$(git rev-parse refs/tags/v1.2.3)
accept v1.2.3 "$RELEASE_BUILD_SHA" # tag anotada
GITHUB_EVENT_NAME=$saved_event_name
GITHUB_REF=$saved_ref
GITHUB_SHA=$saved_sha
git tag -d v1.2.3 >/dev/null

(RELEASE_BUILD_SHA=$original reject 'diverge da tag ou do commit compilado' prepare)
[[ -z "$(git ls-remote --tags origin)" ]]
bash "$script" prepare # cria anotada, apenas no origin local
[[ "$(git --git-dir="$root/origin.git" rev-parse 'refs/tags/v1.2.3^{commit}')" == "$GITHUB_SHA" ]]
bash "$script" prepare # reexecução com tag existente compatível
git --git-dir="$root/origin.git" update-ref refs/tags/v1.2.3 "$original"
reject 'tag remota está ausente ou diverge' prepare
[[ "$(git --git-dir="$root/origin.git" rev-parse refs/tags/v1.2.3)" == "$original" ]]
git --git-dir="$root/origin.git" update-ref -d refs/tags/v1.2.3
(GITHUB_EVENT_NAME=push GITHUB_REF=refs/tags/v1.2.3 reject 'tag remota está ausente ou diverge' prepare)
[[ -z "$(git ls-remote --tags origin)" ]]

printf '[workspace.package]\nversion = "2.0.0-rc.1+build.3"\n' > Cargo.toml
git commit -qam prerelease
GITHUB_SHA=$(git rev-parse HEAD)
RELEASE_INPUT_TAG=v2.0.0-rc.1+build.3
accept "$RELEASE_INPUT_TAG" "$GITHUB_SHA"

echo "Validação de origem e tags aprovada."
