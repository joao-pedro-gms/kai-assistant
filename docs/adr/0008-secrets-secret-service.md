# ADR-0008: Segredos somente no Secret Service; valor nunca entra no contexto do modelo

Status: accepted (default da sabatina, ratificar antes de codar)

API keys e tokens vivem no Secret Service (`org.freedesktop.secrets`, via `oo7`/zbus — KWallet6 no Plasma fala esse protocolo) e são referenciados na configuração por `secret://nome`. O daemon resolve o valor apenas na borda da chamada (provedor/ferramenta) e o mantém em memória quando o chaveiro está destravado; o valor nunca é copiado para contexto, log, auditoria ou arquivo. Fonte por variável de ambiente existe só como opt-in explícito de desenvolvedor, com aviso.

Considered Options: YAML/TOML em texto puro (vaza por backup, Git acidental e leitura pelo próprio agente); arquivo 0600 próprio (melhor que texto puro, mas reinventa cofre e desbloqueio); KWallet em API própria legada (acopla ao KDE sem necessidade, já que o Secret Service é o denominador).

Consequences: daemon sem chaveiro destravado entra em estado degradado explícito (`kai doctor` explica e a GUI pede desbloqueio); scripts/CI que precisem do caminho por ambiente assumem o risco conscientemente; revogação de segredo é operação no chaveiro do sistema, fora do nosso estado.
