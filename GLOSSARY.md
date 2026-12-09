# kAI Assistant

Vocabulário do domínio: um agente pessoal de IA local-first que executa tarefas no desktop do usuário (CachyOS/KDE Plasma, Wayland), com supervisão humana e sem elevação silenciosa de privilégios. Termos gerais de programação não entram aqui; só conceitos próprios deste contexto.

## Execução e tempo de vida

**Sessão (Session)**:
Conversa persistente e retomável: sequência de turnos, contexto compactado e aprovações. Vive no daemon, não numa janela.
_Avoid_: chat (isso é a interface), thread

**Turno (Turn)**:
Uma fala do usuário e tudo o que ela provoca até a resposta final: ciclos de modelo, tool calls e aprovações.
_Avoid_: mensagem, prompt (prompt é o texto enviado ao modelo)

**Execução (Run)**:
O processamento assíncrono de um turno pelo daemon. É o que aparece em background; pode ser acompanhada, cancelada ou retomada.
_Avoid_: tarefa (ambíguo com Job)

**Job**:
Uma Run criada sem presença do usuário: agendamento (timer/cron), gatilho de arquivo ou evento. Nasce sempre com um perfil de política mais estreito que o modo interativo.
_Avoid_: tarefa agendada quando o termo preciso importa, daemon job

**Ação (Action)**:
Uma proposta concreta e auditável de efeito colateral: executar um comando, escrever um arquivo, acessar a rede, chamar uma ferramenta externa. Toda Ação tem autor, justificativa, decisão de política e resultado registrados.
_Avoid_: tool call quando se fala do ponto de vista de governança (tool call é o mecanismo do modelo; Ação é o ato governado)

## Governança

**Política (Policy)**:
Conjunto ordenado de regras que classifica cada Ação como Permitir, Negar ou Perguntar, por padrão Perguntar para ações sensíveis.
_Avoid_: permissões (genérico demais), ACL

**Aprovação (Approval)**:
Decisão humana registrada sobre uma Ação classificada como Perguntar, com escopo explícito: uma vez, nesta sessão, ou sempre para um padrão.
_Avoid_: confirmação (um clique sem escopo não é Aprovação)

**Capacidade (Capability)**:
Autoridade mínima e enumerável concedida a uma Extensão ou Job (um diretório, um domínio, uma variável de ambiente nomeada). Quem não recebeu a capacidade não tem autoridade ambiente.
_Avoid_: permissão de plugin (ambíguo com Política)

**Área de trabalho (Workspace)**:
A raiz de projeto autorizada para leitura/escrita sem Perguntar. Fora dela, efeito colateral é Perguntar ou Negar.
_Avoid_: pasta atual, cwd

## Inteligência e ferramentas

**Ferramenta (Tool)**:
Função chamável pelo modelo com nome, descrição e esquema de entrada: embutida, vinda de servidor MCP ou de Extensão WASM. Na governança, toda invocação vira uma Ação.
_Avoid_: função (colide com function calling do provedor)

**CCR (Compress-Cache-Retrieve)**:
O armazenamento local dos originais de resultados comprimidos. Comprimir é reversível: o id no marcador (`hr_…`) recupera o texto integral depois, sob demanda.
_Avoid_: cache (genérico), backup

**Ledger de tokens**:
O registro local append-only de economia: antes/depois por evento, por camada (Ponytail via saída menor não se mede aqui; RTK e Headroom sim). É a evidência, não o marketing.
_Avoid_: telemetria (nada sai da máquina)

**Provedor (Provider)**:
Fonte de modelos: nuvem ou local. Expõe capacidades declaradas (tool calling, visão, contexto) que o roteamento consulta sem presumir.
_Avoid_: API de IA (genérico)

**Preset (de provedor)**:
Um atalho nomeado para um plano ou gateway (`opencode-go`, `ollama-cloud`, `minimax`, `kimi`, `claude-agent`) que fixa protocolo, base URL e variáveis de chave — nunca esconde o protocolo: tudo continua sobrescrevível no config.
_Avoid_: "integração" (vago), "driver" (sugere código específico por marca)

**Rota (Route)**:
A lista ordenada de tentativas (provedor + modelo) escolhida para uma Run a partir de regras: tipo de tarefa, privacidade, custo, latência, janela de contexto. Fallback é andar na Rota em falhas seguras, nunca repetir efeito colateral já executado.
_Avoid_: balanceador, dispatcher

**Compactação (Compaction)**:
Substituição dos turnos antigos por um resumo persistido dentro da Sessão, preservando pares conclusão/resultado e os trechos recentes.
_Avoid_: truncamento (truncar quebra pares e perde decisões silenciosamente)

## Conhecimento e extensão

**Memória de Longo Prazo**:
Conhecimento durável em arquivos Markdown/YAML versionáveis (perfil do usuário, notas, regras), editável à mão pelo usuário. Não é o histórico da Sessão.
_Avoid_: memória (sozinho, ambíguo), banco de conhecimento

**Skill**:
Pacote declarativo em Markdown/YAML (instruções, workflow, política de uso) que orienta uma Run; não executa código por si só.
_Avoid_: plugin (isso sugere código executável)

**Extensão**:
Módulo WebAssembly carregado sob demanda, com Capacidades explícitas no manifesto e execução limitada pelo host. Só entra com manifesto aprovado e hash fixado.
_Avoid_: skill programável, plugin nativo

**Modalidade**:
A natureza da entrada ou saída de um modelo: texto, imagem, áudio, embeddings, speech, transcription, decisions, rerank. Um turno só pode ir para um modelo que declara a modalidade de que ele precisa.
_Avoid_: tipo de modelo (vago)

**Anexo**:
Um arquivo de imagem ou áudio do Workspace (ou uma URL de imagem) que acompanha um turno como entrada multimodal. Virar contexto do modelo é Ação de leitura+envio governada, não um arrastar-e-soltar inocente.
_Avoid_: upload (sugere destino em nuvem genérico)

**Cliente MCP / Servidor MCP**:
O kAI é cliente dos servidores MCP externos (consome ferramentas) e servidor para clientes externos (expõe leitura e ações governadas). Os dois papéis nunca se chamam em ciclo sem limite de recursão e registro de proveniência.
_Avoid_: integração MCP (vago)
