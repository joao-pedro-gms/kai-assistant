# ADR-0004: Política de três vias fail-closed; ausência do usuário nunca concede privilégio

Status: accepted (default da sabatina, ratificar antes de codar)

Toda Ação é classificada antes de executar como Permitir, Perguntar ou Negar, com defaults seguros por classe de efeito e regras ordenadas do usuário por cima; timeout sem resposta vira Negar. Jobs nascem com perfil mais estreito: o que no modo interativo seria Perguntar, em modo autônomo é Negar + item de revisão. Regras de Negar duro (segredos conhecidos, destruição ampla, sudo, escrita fora do Workspace) não são contornáveis por Aprovação, e "lembrar decisão" grava padrão granular (uma vez/sessão/sempre neste padrão), nunca um "permitir tudo".

Considered Options: permitir-com-log como default para shell/escrita (irreversível quando errado); aprovação com timeout-que-libera (transforma ausência em bypass); um único perfil de política para interativo e jobs (jobs herdariam privilégios que dependem de presença).

Consequences: jobs podem "travar" em revisão — comportamento desejado e visível; a UX de aprovação precisa mostrar efeito exato (comando/diff/domínio) para não virar carimbo; auditoria append-only é o substrato probatório de todas as decisões.
