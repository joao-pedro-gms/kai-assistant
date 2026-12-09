# ADR-0009: Shell sem sandbox no MVP — política e auditoria, não contenção; contenção é fase de hardening

Status: accepted (default da sabatina, ratificar antes de codar)

No MVP o shell executa como o usuário, fora de qualquer boundary de kernel; o que existe é Política Perguntar-por-padrão, comando exato registrado antes de rodar, cwd no Workspace, ambiente por allowlist, timeout e auditoria completa. Chamar isso de "sandbox" seria desonesto: é governança sobre execução plena. A contenção real (bubblewrap com home somente-leitura exceto Workspace montado e rede desligada por perfil; Landlock para ferramentas embutidas) entra numa fase de hardening nomeada, e só então a comunicação do produto muda.

Considered Options: bubblewrap desde o MVP (perfil certo por tipo de comando é trabalho de hardening, atrasaria o núcleo); containers/namespaces próprios escritos à mão (superfície de manutenção desproporcional); continuar chamando política de sandbox (risco de comunicação e de decisões erradas do usuário).

Consequences: toda a SPEC/UX evita a palavra sandbox para o shell até o hardening; a Política carrega sozinha o peso da segurança do MVP — daí ADR-0004 ser fail-closed; ferramentas de arquivo embutidas ganham confinamento por canonicalização já no MVP, porque fazer direito nelas é barato.
