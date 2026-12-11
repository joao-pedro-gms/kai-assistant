#!/usr/bin/env bash
set -euo pipefail

fail() {
  echo "::error::$1" >&2
  exit 1
}

mode=${1:-}
case "$mode" in
  validate|prepare) ;;
  *) fail "Modo de validação inválido." ;;
esac

case "${GITHUB_EVENT_NAME:-}" in
  push) tag=${GITHUB_REF#refs/tags/} ;;
  workflow_dispatch) tag=${RELEASE_INPUT_TAG:-} ;;
  *) fail "Evento inválido para release." ;;
esac

number='(0|[1-9][0-9]*)'
prerelease_id="(${number}|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
semver="^v${number}\.${number}\.${number}(-${prerelease_id}(\.${prerelease_id})*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$"
[[ "$tag" =~ $semver ]] || fail "A tag deve ser uma versão SemVer precedida de v."
ref="refs/tags/$tag"
git check-ref-format "$ref" || fail "Ref da tag inválida."

allow_create=false
case "$GITHUB_EVENT_NAME:$GITHUB_REF" in
  "push:$ref"|"workflow_dispatch:$ref") ;;
  workflow_dispatch:refs/heads/?*) allow_create=true ;;
  *) fail "O ref do disparo não corresponde à origem esperada para a tag." ;;
esac

[[ "${GITHUB_SHA:-}" =~ ^[0-9a-f]{40}$ ]] || fail "SHA do disparo inválido."
# Tags anotadas devem ser comparadas pelo commit que referenciam.
sha=$(git rev-parse --verify "${GITHUB_SHA}^{commit}") || fail "Commit do disparo indisponível."
[[ "$(git rev-parse --verify HEAD)" == "$sha" ]] || fail "Checkout diverge do SHA do disparo."

# shellcheck source=../../scripts/version.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/../../scripts/version.sh"

version=$(workspace_version Cargo.toml) || fail "Não foi possível extrair a versão do workspace no Cargo.toml."
[[ "$tag" == "v$version" ]] || fail "A tag não bate com a versão do workspace no Cargo.toml."

if [[ "$mode" == validate ]]; then
  if git show-ref --verify --quiet "$ref"; then
    tagged_sha=$(git rev-parse --verify "${ref}^{commit}") || fail "A tag não aponta para um commit."
    [[ "$tagged_sha" == "$sha" ]] || fail "A tag aponta para um commit diferente da fonte."
  elif ! "$allow_create"; then
    fail "A tag do disparo não existe no checkout."
  fi
  # Fora do Actions, evite o erro críptico de variável não definida do set -u.
  [[ -n "${GITHUB_OUTPUT:-}" ]] || fail "GITHUB_OUTPUT não definido; rode dentro do GitHub Actions ou exporte o arquivo."
  printf 'tag=%s\nsha=%s\n' "$tag" "$sha" >> "$GITHUB_OUTPUT"
  exit 0
fi

[[ "${RELEASE_BUILD_TAG:-}" == "$tag" && "${RELEASE_BUILD_SHA:-}" == "$sha" ]] ||
  fail "A publicação diverge da tag ou do commit compilado."

remote_tag_sha() {
  local refs
  refs=$(git ls-remote origin "$ref" "${ref}^{}") || return 1
  awk -v ref="$ref" '$2 == ref { tag = $1 } $2 == ref "^{}" { peeled = $1 }
    END { print peeled ? peeled : tag }' <<< "$refs"
}

tagged_sha=$(remote_tag_sha) || fail "Não foi possível consultar a tag remota."
if [[ -z "$tagged_sha" ]] && "$allow_create"; then
  git -c user.name='github-actions[bot]' \
      -c user.email='41898282+github-actions[bot]@users.noreply.github.com' \
      tag -a "$tag" "$sha" -m "Release $tag"
  # Envio sem força: uma tag concorrente nunca é sobrescrita.
  git push origin "$ref:$ref"
  tagged_sha=$(remote_tag_sha) || fail "Não foi possível confirmar a tag criada."
fi
[[ "$tagged_sha" == "$sha" ]] || fail "A tag remota está ausente ou diverge do commit compilado."
