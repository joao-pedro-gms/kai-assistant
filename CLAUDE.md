@AGENTS.md

# Só Claude Code (o resto fica no AGENTS.md — fonte única)

- Hooks: edição `.rs` → `rustfmt` automático; `Cargo.lock`/`target/` bloqueados (`/.claude/hooks/`, `/.claude/settings.json`).
- Skills locais: `check` (pipeline fmt→clippy→test→build do CI) e `release-notes` em `.claude/skills/`. Agentes: `security-reviewer`, `test-writer` em `.claude/agents/`.
- Graphify: skill `/graphify` registrada; com `graphify-out/` presente, consulte o grafo antes de grep amplo (detalhes no AGENTS.md).
- MCPs do projeto: context7, github (`.mcp.json`).
- Ao concluir entrega pedida: commitar, pushar e instalar (preferência do usuário) — confira `git status` antes e não inclua `.claude/worktrees/`.
