# ADR-0005: Verdade dividida — SQLite operacional × arquivos de conhecimento, escrita com CAS

Status: accepted (default da sabatina, ratificar antes de codar)

SQLite (WAL, writer único = daemon) é a verdade operacional: sessões, runs, ações, aprovações, jobs, auditoria e o índice de busca. Arquivos Markdown/YAML em diretório do usuário (versionáveis em Git) são a verdade de conhecimento: Memória de Longo Prazo e Skills, editáveis à mão. O daemon indexa os arquivos (manifesto path+sha256, watcher) mas nunca os reescreve automaticamente; escrita do agente em arquivo é Ação governada com compare-and-swap por hash — se o usuário editou entre a leitura e a escrita, o agente relê e propõe mescla.

Considered Options: tudo no SQLite (conhecimento preso num binário, edição à mão impossível); tudo em arquivos (sessões/jobs/auditoria viram sincronização frágil e lenta); escrita dupla com reconciliação automática (dois escritores, divergência garantida).

Consequences: Git é ferramenta do usuário, o daemon não commita nada no MVP; edição manual concorrente é cenário normal de teste; backup tem duas pernas independentes (cópia do banco + arquivos já estão em disco/Git).
