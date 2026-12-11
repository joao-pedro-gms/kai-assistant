---
name: release-notes
description: Gera notas de release a partir do git log e confere a consistência de versão entre Cargo.toml e PKGBUILD
disable-model-invocation: true
---

1. Descubra a última tag (`git describe --tags --abbrev=0`) ou, se não houver, use o primeiro commit.
2. Liste os commits desde então (`git log <ref>..HEAD --oneline`) e agrupe por tipo (`feat`, `fix`, `docs`, `ci`, outros).
3. Confira se a versão em `Cargo.toml` (`[workspace.package]`) é a mesma de `packaging/PKGBUILD` (`pkgver`) e aponte divergências.
4. Gere as notas em português, com seções por tipo e um resumo curto no topo.
5. Não crie tags, commits nem releases: apenas mostre o texto.
