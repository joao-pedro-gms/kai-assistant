#!/usr/bin/env bash
# PreToolUse (Edit|Write): bloqueia edição manual de Cargo.lock e target/.
f=$(jq -r '.tool_input.file_path // empty')
case "$f" in
  */Cargo.lock|*/target/*)
    echo "Bloqueado: $f é gerado pelo cargo. Use comandos cargo em vez de editar à mão." >&2
    exit 2 ;;
esac
exit 0
