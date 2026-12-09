# Plano — Reestruturação da GUI em Slint

Spec: `docs/superpowers/specs/2026-12-09-gui-slint-redesign-design.md` (autoridade).
Branch: `gui-slint`. Execução inline + agentes paralelos em worktrees para trabalho sem
sobreposição de arquivos.

## Restrições globais
- Clientes dependem só de `kai-protocol`, `kai-client` (e da nova `kai-widgets`, pura).
- Daemon é dono do estado; a GUI nunca escreve config nem segredos.
- Segredo nunca é devolvido, logado, auditado nem exibido após salvo.
- Texto de interface em pt-BR com acentuação. `cargo fmt`, `clippy -D warnings`, testes verdes.
- Slint `=1.19.1`, renderer Skia (blur), licença Royalty-free 2.0 → tela Sobre com `AboutSlint`
  + selo "Made with Slint" no README.

## Contrato novo do protocolo (Tarefa 1 — produz; Tarefas 2 e 4 consomem)

| Constante | Método | Params | Resultado |
|---|---|---|---|
| CONFIG_GET | `config.get` | — | `{path, workspace, providers:[ProviderView], policy:{rules:[Rule]}, routing, limits, media, memory, token_opt, daemon, mcp_servers:[{name,command,args}]}`; `ProviderView.api_key` vira `api_key_ref` (`secret://x`, `env://X`, `literal` ou `""`) — nunca o valor |
| PROVIDER_PRESETS | `provider.presets` | — | `[{id, protocol, base_url, key_envs, auth, secret_name, secret_configured}]` |
| CONFIG_PROVIDER_UPSERT | `config.provider_upsert` | `{provider:{name,kind,base_url?,model?,api_key?,auth?,headers?,models?}}` | `{ok, reloaded, warnings}`; rejeita `api_key` literal (só `secret://`/`env://`/vazio), kind desconhecido, nome vazio |
| CONFIG_PROVIDER_REMOVE | `config.provider_remove` | `{name}` | `{ok, reloaded}`; recusa remover o último provedor |
| CONFIG_POLICY_SET | `config.policy_set` | `{rules:[Rule]}` | `{ok, reloaded}`; `effect` ∈ allow/ask/deny |
| CONFIG_POLICY_PREVIEW | `config.policy_preview` | `{rules?:[Rule], tool, args}` | `{verdict, reason, class}` com as regras propostas (ou atuais) |
| CONFIG_SECTION_SET | `config.section_set` | `{section, value}` section ∈ limits, media, memory, token_opt, daemon, routing, workspace | `{ok, reloaded, restart_required:[..]}` validado pelo tipo |
| PROVIDER_TEST | `provider.test` | `{name}` | `{ok, latency_ms, detail}` (lista modelos ou chat mínimo) |
| SECRET_SET | `secret.set` | `{name, value}` | `{ok, configured:true}`; nome `[a-z0-9._-]{1,64}` |
| SECRET_DELETE | `secret.delete` | `{name}` | `{ok}` |
| SECRET_STATUS | `secret.status` | `{names:[..]}` | `{name: bool}` |
| DAEMON_RELOAD | `daemon.reload` | — | `{ok, warnings, restart_required}` |
| AUDIT_LIST | `audit.list` | `{limit?}` | `[{ts, actor, action_id, decision, detail}]` |

Toda gravação: lê YAML atual como `serde_yaml::Value`, altera a chave, valida desserializando
`Config` inteiro, grava atômico (tmp + rename, 0600, backup `.bak`), audita (`config.write`,
sem valores de segredo), recarrega ao vivo (cfg, registry, agent_cfg, policy). `token_opt` e
`mcp_servers` → `restart_required`.

## Vocabulário de widgets (Tarefa 3 — produz; Tarefas 2 e 5 consomem)
Bloco cercado ` ```kai-widget ` com um JSON, `type` ∈ `line_chart`, `bar_chart`, `pie_chart`,
`table`, `metric`, `choices`, `buttons`. Campos desconhecidos → inválido → texto simples.
Interativos: `choices`, `buttons` → resposta `escolhi: <rótulo>`. Nunca decide Aprovação.

## Tarefas
1. **Protocolo**: constantes acima em `kai_protocol::methods` + teste de unicidade dos nomes.
2. **Daemon** (agente, worktree): config viva (`RwLock`), métodos acima, `audit.list`,
   e2e `tests/e2e_config.rs` (falha fechada: literal recusado, regra inválida recusada,
   segredo não aparece em audit/log/resposta). CLI: `kai config show`, `kai secret set|rm`,
   `kai reload`, `kai audit`.
3. **kai-widgets** (agente, worktree): crate pura: `split(text) -> Vec<Segment>`,
   `Widget`, validação, `chart_svg(widget, dark, w, h)`, `reply_for(idx)`, `PROMPT`.
4. **GUI base**: Slint+Skia, tokens/tema/reduzir movimento, componentes de vidro, navegação
   adaptativa por breakpoint único, worker de conexão, estado e controladoras testáveis.
5. **Telas**: Conversa (eventos, anexos, cancelar, assumir controle, widgets), Aprovações,
   Sessões, Jobs, Memória, Provedores, Ferramentas e roteamento, Tokens, Mídia, Daemon e
   diagnóstico, Auditoria, Configurações, Sobre, Onboarding.
6. **Sons**: 4 eventos, WAV embutidos, reprodução local, desligável, respeita silenciar.
7. **Integração**: daemon injeta `kai_widgets::PROMPT` no system prompt; remove egui/eframe
   do workspace; PKGBUILD/CI/README/ADR-0016.
8. **Revisão final e auditoria do projeto todo**, correções com teste RED→GREEN.
