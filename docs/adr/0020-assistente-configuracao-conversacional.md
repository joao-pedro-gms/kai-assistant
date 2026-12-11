# ADR-0020: assistente de configuração conversacional (`setup.chat`)

Status: accepted

Estende o ADR-0019 (configuração por GUI/daemon) sem quebrar os invariantes
do AGENTS: clientes só falam protocolo, `kai-core` não faz I/O, segredos nunca
em texto puro, política fail-closed e protocolo aditivo.

## Contexto

Configurar o kAI Assistant exige percorrer provedores, workspace, limites,
projetos e política; os formulários são densos e o onboarding guiado é linear.
O usuário pediu uma integração direta para **conversar com o próprio agente**,
ser entrevistado e ter as configurações preenchidas de forma autônoma.

A GUI não pode falar com provedores nem escrever config: isso pertence ao
daemon. Também não pode enviar chaves de API ao modelo: o chaveiro do sistema é
o único destino de um segredo.

## Decisão

1. **RPC aditivo `setup.chat`.** Recebe `messages` (até 20, só `user`/
   `assistant`, 4.000 chars cada) e `locale`. O daemon escolhe a rota padrão do
   `Registry` (`route_filtered`, sem ferramentas), monta um system prompt com um
   **snapshot da config atual sem segredos** (provedores só com `api_key_ref`,
   presets sem valores, sem headers, daemon sem socket) e chama o modelo com
   `tools=[]`, `max_tokens=1200`, `temperature=0.2`.
2. **Contrato JSON estrito.** O modelo responde
   `{reply, questions[], proposals[], done}`; `questions` (`text|choice`,
   ≤3, opções ≤6) conduzem a entrevista; `proposals` (≤5) são de quatro tipos:
   `section` (`workspace|limits|daemon|memory|media|token_opt`), `provider`,
   `project` e `policy`. A GUI só aplica depois de o usuário confirmar cada
   cartão, usando os RPCs existentes (`config.section_set`,
   `config.provider_upsert`, `config.policy_set`, `project.add`, `project.use`).
3. **Validação no daemon.** Seções passam por `check_strict`/`validate_limits`;
   `workspace` precisa ser caminho absoluto existente e diretório (com `~`
   expandido); `limits`/`daemon`/`memory`/`media`/`token_opt` parciais são
   **mesclados com a seção atual** antes de voltar (aplicar não apaga campos
   não citados); `daemon.socket` nunca é editável por essa via. Provedor exige
   `name`/`kind`/`model` e `api_key` só como `secret://`/`env://`; projeto exige
   nome válido e pasta existente; política reutiliza o parser de regras.
   Propostas inválidas são descartadas com `warnings`, nunca aplicadas.
4. **Segredos fora do chat.** O system prompt proíbe pedir/incluir chaves; o
   daemon rejeita mensagens de usuário com prefixos de credencial (`sk-`,
   `AIza`, `ghp_`, `xoxb-`, PEM) e redige segredos no reply. A GUI bloqueia o
   mesmo padrão antes do envio e oferece, no cartão do provedor, um campo
   `password` que chama `secret.set` — o valor não entra no histórico nem em
   `messages`.
5. **Entrevista com fallback explícito.** Sem provedor configurado,
   `setup.chat` falha com mensagem clara (o usuário abre Provedores/onboarding);
   com provedor, cada turno é uma chamada curta. `parse_error` devolve o texto
   como reply para a GUI mostrar, sem inventar proposta. `routing` não é
   proposto por essa via (o editor de rotas continua sendo a fonte).
6. **GUI.** Nova tela **Assistente** (Ctrl+G), com conversa, perguntas
   clicáveis, cartões de proposta com diff/JSON e "Aplicar/Descartar", campo
   seguro de chave, checklist da config atual e links para Configurações/
   Projetos/Provedores. A mesma tela é oferecida no Onboarding e em
   Configurações. Propostas idênticas à config atual mostram "já configurado" e
   não oferecem Aplicar.

## Consequências

- O fluxo é **conversacional, mas não auto-aplicado**: o agente preenche; o
  usuário confirma. Isso preserva a política fail-closed e dá diff auditável.
- O assistente depende de um provedor já configurado; sem nenhum, o caminho é
  o formulário. O mock offline permite exercitar a entrevista em demonstração.
- `setup.chat` é somente leitura da config; toda escrita continua nos RPCs de
  configuração já auditados. Novos clientes (CLI/TUI) podem consumir o mesmo
  contrato sem depender da GUI.
- Limitação conhecida: a proposta de `routing` fica fora do contrato para não
  sobrescrever `rules`/`decision`; o editor estruturado do ADR-0019 cobre isso.
