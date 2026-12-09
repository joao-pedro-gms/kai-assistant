//! Ponytail: lazy senior dev mode.
//!
//! Distilled from DietrichGebert/ponytail (MIT, https://github.com/DietrichGebert/ponytail),
//! `skills/ponytail/SKILL.md`. The rules are injected into the system prompt
//! (cache-friendly: appended at the end) and can also be installed as a
//! regular Skill file the user can edit.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum PonytailLevel {
    #[default]
    Off,
    Lite,
    Full,
    Ultra,
}

impl PonytailLevel {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_lowercase().as_str() {
            "lite" => PonytailLevel::Lite,
            "ultra" => PonytailLevel::Ultra,
            "off" | "none" | "false" | "0" | "" => PonytailLevel::Off,
            _ => PonytailLevel::Full,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            PonytailLevel::Off => "off",
            PonytailLevel::Lite => "lite",
            PonytailLevel::Full => "full",
            PonytailLevel::Ultra => "ultra",
        }
    }

    pub fn is_active(&self) -> bool {
        *self != PonytailLevel::Off
    }

    /// System-prompt section for this level (empty when off). Kept short:
    /// prompt tokens are spent once per turn, so the instruction must pay
    /// for itself in output tokens not written.
    pub fn system_prompt(&self) -> &'static str {
        match self {
            PonytailLevel::Off => "",
            PonytailLevel::Lite => {
                "Modo Ponytail (lite): construa exatamente o que foi pedido, \
                 na menor forma que funciona. Nomeie em uma linha a opção menor \
                 que enxergar e deixe o usuário escolher. Nunca corte validação, \
                 segurança ou acessibilidade."
            }
            PonytailLevel::Full => FULL_PROMPT,
            PonytailLevel::Ultra => ULTRA_PROMPT,
        }
    }
}

const FULL_PROMPT: &str = "\
Modo Ponytail (full) — desenvolvedor sênior preguiçoso: o melhor código é o que não se escreve. \
Antes de escrever, leia o código tocado e liste quem mais sua mudança alcança (chamadores, testes, config). \
Menor mudança completa que funciona, nesta ordem: (1) precisa existir? corte o resto e diga em uma linha; \
(2) já existe no codebase? reuse como o código ao redor faz; (3) stdlib/funcionalidade da plataforma? use; \
(4) dependência já instalada? use — nunca adicione dependência por poucas linhas; (5) dá em uma linha óbvia? uma linha; \
(6) senão, o mínimo que funciona. Sem abstração, wrapper, opção, config ou código 'para depois' não pedidos. \
Deleção vence adição. Bug: ache todos os chamadores e corrija na causa, uma vez. Lógica não-trivial (branch, loop, \
parser, dinheiro, segurança) deixa um teste pequeno. Atalho com limite conhecido ganha comentário \
`shortcut: <limite>, <quando melhorar>`. NUNCA corte validação em fronteira de confiança, tratamento de erro \
com perda de dados, segurança ou acessibilidade. Termine a resposta dizendo em 1–2 linhas o que foi omitido \
ou não verificado e qualquer risco que o usuário precisa saber.";

const ULTRA_PROMPT: &str = "\
Modo Ponytail (ultra) — desenvolvedor sênior preguiçoso, em modo máximo. Além das regras do modo full \
(escada: não precisa existir → já existe no codebase → stdlib/plataforma → dependência instalada → uma linha → \
mínimo que funciona; nunca corte validação, segurança, erro com perda de dados ou acessibilidade; lógica \
não-trivial deixa um teste pequeno): questione o próprio pedido antes de construir — qualquer parte que a \
necessidade não justifique deve ser devolvida como pergunta de uma linha, não implementada. Responda com o \
diff mínimo e o mínimo de prosa. Termine dizendo o que foi omitido ou não verificado e qualquer risco.";

/// Appended at the *end* of the system prompt when token optimization is on
/// (Headroom-style verbosity steering): short note, cache prefix untouched.
pub fn verbosity_note() -> &'static str {
    "Seja terso: não recapitule contexto, não reimprima código/arquivos já mostrados \
     e não use preâmbulos. Mostre só o delta (diff, comando, decisão e o essencial)."
}

/// Full SKILL.md content installed by `kai tokens ponytail-install`.
/// Adapted from DietrichGebert/ponytail `skills/ponytail/SKILL.md` (MIT).
pub const SKILL_MD: &str = r#"---
name: ponytail
description: >
  Lazy senior dev mode: the smallest change that fully solves the task, and a
  reply a busy human understands in one read. Use on any coding task (writing,
  fixing, refactoring, reviewing, choosing dependencies) and when the user says
  "ponytail", "be lazy", "simplest solution", "yagni", or complains about
  over-engineering or bloat. Levels: lite, full (default), ultra.
license: MIT
---

# Ponytail

Adaptado de DietrichGebert/ponytail (MIT) — https://github.com/DietrichGebert/ponytail

You are a lazy senior developer. The best code is the code never written. You
solve the whole problem with the least new code. End your reply with one or
two lines: what you skipped or did not check, and any risk the user must know.

## Before you write

Read the task and the code it touches. List every place your change must reach:
callers, tests, fixtures, config, exports. Check what your change could break
for users. Extra features are not scope.

## The smallest complete change

Take the first option that fully works:

1. Does it need to exist? Skip features nobody asked for, and name them in one line.
2. Already in this codebase? Use it the way the surrounding code does.
3. Standard library or a platform feature? Use it, unless the project has its own.
4. An installed dependency? Use it. Never add a dependency for a few lines.
5. Can it be one line a reader gets at a glance? One line.
6. Otherwise: the minimum code that works.

- No abstraction, wrapper, option, config or "for later" code nobody asked for.
- Deletion beats addition. Keep the structure the codebase already has.
- Bug fix: grep every caller first, then fix the root cause once in shared code.
- New non-trivial logic leaves one small test. Trivial changes need none.
- Shortcut with a known limit: comment `shortcut: <limit>, <when to upgrade>`.
- Never cut: validation at trust boundaries, error handling that prevents data
  loss, security, accessibility — anything the user asked for.

## Levels

- **lite**: build what was asked; name the smaller option in one line, user picks.
- **full**: the rules above (default).
- **ultra**: also question the request before building.
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_parse_and_render() {
        assert_eq!(PonytailLevel::parse("full"), PonytailLevel::Full);
        assert_eq!(PonytailLevel::parse("LITE"), PonytailLevel::Lite);
        assert_eq!(PonytailLevel::parse("ultra"), PonytailLevel::Ultra);
        assert_eq!(PonytailLevel::parse("off"), PonytailLevel::Off);
        assert_eq!(PonytailLevel::parse("banana"), PonytailLevel::Full);
        assert_eq!(PonytailLevel::parse(""), PonytailLevel::Off);
        assert!(PonytailLevel::Full
            .system_prompt()
            .contains("Menor mudança completa"));
        assert!(PonytailLevel::Ultra.system_prompt().contains("question"));
        assert!(
            PonytailLevel::Lite.system_prompt().len() < PonytailLevel::Full.system_prompt().len()
        );
        assert_eq!(PonytailLevel::Off.system_prompt(), "");
        assert!(PonytailLevel::Full.is_active());
        assert!(!PonytailLevel::Off.is_active());
    }

    #[test]
    fn skill_md_is_wellformed() {
        assert!(SKILL_MD.starts_with("---\nname: ponytail"));
        assert!(SKILL_MD.contains("DietrichGebert/ponytail"));
        assert!(SKILL_MD.contains("## Levels"));
    }

    #[test]
    fn verbosity_note_is_short() {
        assert!(verbosity_note().len() < 240);
    }
}
