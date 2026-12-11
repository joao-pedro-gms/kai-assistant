---
name: check
description: Roda fmt, clippy (-D warnings) e testes do workspace, igual ao CI
disable-model-invocation: true
---

Reproduza localmente o job `check` do `.github/workflows/ci.yml`. Execute em ordem e pare no primeiro erro, mostrando a causa e propondo a correção:

1. `cargo fmt --all -- --check`
2. `cargo clippy --workspace --all-targets --locked -- -D warnings`
3. `cargo test --workspace --locked`
4. `cargo build --release --locked --bins` (apenas se os passos anteriores passaram)

Ao final, resuma o resultado de cada etapa em uma linha.
