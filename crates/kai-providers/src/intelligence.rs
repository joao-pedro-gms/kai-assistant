//! Artificial Analysis Intelligence Index: tabela estática verificada.
//!
//! Fonte: Artificial Analysis Intelligence Index v5.0.2 (snapshot público de
//! 2026-12-09, via espelhos llmbenchmarks.io e atlas.village.dev; valores no
//! esforço máximo/comparável). Índices de versões diferentes NÃO são
//! comparáveis entre si — por isso só entram modelos com valor publicado
//! nesta versão. Modelo sem valor verificado retorna `None` (a interface
//! mostra "—"). Não inventar números: modelo não confirmado fica fora.

/// Fonte/versão dos valores abaixo, para exibição e auditoria.
pub const INTELLIGENCE_INDEX_SOURCE: &str =
    "Artificial Analysis Intelligence Index v5.0.2 (snapshot 2026-12-09)";

/// `(agulha normalizada, índice)` em ordem de especificidade: a primeira
/// agulha contida no id/nome normalizado vence (ex.: "deepseek v4.1 flash"
/// antes de "deepseek v4 pro").
const TABLE: &[(&str, f64)] = &[
    ("claude fable 5.2", 64.8),
    ("gpt 6.2 astra", 62.2),
    ("gemini 4 neon", 61.5),
    ("gemini 4 carbon", 60.1),
    ("claude opus 5.5", 59.1),
    ("gpt 6.2 sol", 57.3),
    ("claude sonnet 5.5", 54.7),
    ("gemini 4 hydrogen", 54.1),
    ("gpt 6.1 terra", 51.4),
    ("minimax m4", 46.7),
    ("kimi k3.1 pro", 46.6),
    ("qwen4 max", 42.8),
    ("qwen 4 max", 42.8),
    ("claude haiku 5.5", 36.5),
    ("muse ember", 36.1),
    ("grok 4.7", 35.4),
    ("deepseek v4.1 flash", 32.4),
    ("gpt 6 luna", 27.9),
    ("deepseek v4 pro", 23.1),
];

/// Normaliza id/nome para comparação: minúsculas, separadores viram espaço,
/// sufixos de variante (`:free`, datas) somem por ficarem após o nome.
fn normalize(model: &str) -> String {
    let mut out = String::with_capacity(model.len());
    for c in model.chars() {
        if c.is_alphanumeric() || c == '.' {
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Intelligence Index (AA v5.0.2) de um id ou nome de modelo, quando
/// verificado na fonte. `None` = desconhecido/sem valor publicado.
pub fn intelligence_index_for(model: &str) -> Option<f64> {
    let normalized = normalize(model);
    TABLE
        .iter()
        .find(|(needle, _)| normalized.contains(needle))
        .map(|(_, v)| *v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_verified_models_by_id_or_name() {
        assert_eq!(
            intelligence_index_for("anthropic/claude-opus-5.5"),
            Some(59.1)
        );
        assert_eq!(
            intelligence_index_for("Claude Sonnet 5.5 (max)"),
            Some(54.7)
        );
        assert_eq!(
            intelligence_index_for("openai/gpt-6.2-sol-max"),
            Some(57.3)
        );
        assert_eq!(
            intelligence_index_for("google/gemini-4-neon"),
            Some(61.5)
        );
        assert_eq!(
            intelligence_index_for("deepseek/deepseek-v4.1-flash-1017"),
            Some(32.4),
            "v4.1 flash casa antes de v4 pro"
        );
        assert_eq!(
            intelligence_index_for("deepseek/deepseek-v4-pro-0813"),
            Some(23.1)
        );
        assert_eq!(
            intelligence_index_for("moonshotai/kimi-k3.1-pro"),
            Some(46.6)
        );
        assert_eq!(intelligence_index_for("qwen/qwen4-max"), Some(42.8));
    }

    #[test]
    fn unknown_models_return_none() {
        assert_eq!(intelligence_index_for("mock"), None);
        assert_eq!(intelligence_index_for("google/gemini-2.5-flash"), None);
        assert_eq!(intelligence_index_for(""), None);
    }
}
