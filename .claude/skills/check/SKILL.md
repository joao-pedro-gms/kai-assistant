---
name: check
description: Roda fmt, clippy (-D warnings) e testes do workspace, igual ao CI
disable-model-invocation: true
---

Execute `bash scripts/check.sh` (gate completo local/CI) e pare no primeiro erro, mostrando a causa e propondo a correção.
Ao final, resuma o resultado de cada etapa em uma linha.
