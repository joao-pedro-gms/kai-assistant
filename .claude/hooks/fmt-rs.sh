#!/usr/bin/env bash
# PostToolUse (Edit|Write): formata arquivos .rs com rustfmt.
f=$(jq -r '.tool_input.file_path // empty')
case "$f" in
  *.rs) [ -f "$f" ] && rustfmt --edition 2021 "$f" >/dev/null 2>&1 ;;
esac
exit 0
