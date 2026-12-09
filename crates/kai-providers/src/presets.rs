//! Provider presets: named subscription plans and gateways mapped to a wire
//! protocol, default base URL and key environment variables.
//!
//! A preset is *convenience*, not a separate adapter: `opencode-go` and
//! `ollama-cloud` speak OpenAI Chat Completions; `kimi` and `claude-agent`
//! speak Anthropic Messages. Every field stays overridable in the config
//! (`base_url`, `auth`, `headers`, `models`), because these plans change
//! endpoints and model line-ups over time.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// OpenAI Chat Completions (`/chat/completions`, Bearer auth).
    OpenAi,
    /// Anthropic Messages (`/v1/messages`, x-api-key or Bearer).
    Anthropic,
}

impl Protocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Protocol::OpenAi => "openai-compatible",
            Protocol::Anthropic => "anthropic",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthHint {
    Bearer,
    ApiKey,
    None,
}

#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub id: &'static str,
    pub protocol: Protocol,
    pub base_url: &'static str,
    /// Environment variables tried in order when `api_key` is not given.
    pub key_envs: &'static [&'static str],
    pub auth: AuthHint,
}

const NONE: &[&str] = &[];

static PRESETS: &[Preset] = &[
    Preset {
        id: "opencode-go",
        protocol: Protocol::OpenAi,
        base_url: "https://opencode.ai/zen/go/v1",
        key_envs: &["OPENCODE_API_KEY", "OPENCODE_GO_API_KEY"],
        auth: AuthHint::Bearer,
    },
    Preset {
        id: "ollama-cloud",
        protocol: Protocol::OpenAi,
        base_url: "https://ollama.com/v1",
        key_envs: &["OLLAMA_API_KEY", "OLLAMA_CLOUD_API_KEY"],
        auth: AuthHint::Bearer,
    },
    Preset {
        id: "minimax",
        protocol: Protocol::OpenAi,
        base_url: "https://api.minimax.io/v1",
        key_envs: &["MINIMAX_API_KEY", "MINIMAX_TOKEN_PLAN_KEY"],
        auth: AuthHint::Bearer,
    },
    Preset {
        id: "kimi",
        protocol: Protocol::Anthropic,
        base_url: "https://api.moonshot.ai/anthropic",
        key_envs: &["MOONSHOT_API_KEY", "KIMI_API_KEY"],
        // Moonshot's Anthropic-compatible endpoint accepts the same key as
        // `ANTHROPIC_AUTH_TOKEN` (Bearer), which is how Claude Code uses it.
        auth: AuthHint::Bearer,
    },
    Preset {
        id: "claude-agent",
        protocol: Protocol::Anthropic,
        base_url: "https://api.anthropic.com",
        key_envs: &[
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_API_KEY",
            "CLAUDE_API_KEY",
        ],
        // Claude Code / Agent SDK style: long-lived token as Bearer.
        auth: AuthHint::Bearer,
    },
    // Existing behaviours kept as presets for symmetry.
    Preset {
        id: "openai",
        protocol: Protocol::OpenAi,
        base_url: "https://api.openai.com/v1",
        key_envs: &["OPENAI_API_KEY"],
        auth: AuthHint::Bearer,
    },
    Preset {
        id: "ollama",
        protocol: Protocol::OpenAi,
        base_url: "http://127.0.0.1:11434/v1",
        key_envs: NONE,
        auth: AuthHint::None,
    },
    Preset {
        id: "anthropic",
        protocol: Protocol::Anthropic,
        base_url: "https://api.anthropic.com",
        key_envs: &["ANTHROPIC_API_KEY"],
        auth: AuthHint::ApiKey,
    },
    Preset {
        id: "gemini",
        protocol: Protocol::OpenAi,
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        key_envs: &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        auth: AuthHint::Bearer,
    },
];

/// Resolve a `kind` (case-insensitive, `_` treated as `-`) to a preset.
pub fn preset(kind: &str) -> Option<Preset> {
    let norm = kind.trim().to_lowercase().replace('_', "-");
    let alias = match norm.as_str() {
        "opencode" | "opencode-go" | "opencodego" => "opencode-go",
        "ollama-cloud" | "ollamacloud" => "ollama-cloud",
        "minimax-token-plan" | "minimax-tokenplan" | "minimax-m-plan" | "minimax" => "minimax",
        "kimi-for-coding" | "kimiforcoding" | "moonshot" | "kimi" => "kimi",
        "claude" | "claude-agent" | "claudeagent" | "claude-code" | "claudecode" => "claude-agent",
        other => other,
    };
    PRESETS.iter().copied().find(|p| p.id == alias)
}

/// Every preset id, for docs and `kai doctor`.
pub fn all() -> Vec<&'static Preset> {
    PRESETS.iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_resolve_to_the_right_protocol() {
        assert_eq!(preset("opencode-go").unwrap().protocol, Protocol::OpenAi);
        assert_eq!(
            preset("opencode_go").unwrap().base_url,
            "https://opencode.ai/zen/go/v1"
        );
        assert_eq!(
            preset("Ollama-Cloud").unwrap().base_url,
            "https://ollama.com/v1"
        );
        assert_eq!(
            preset("minimax-token-plan").unwrap().protocol,
            Protocol::OpenAi
        );
        assert_eq!(
            preset("minimax").unwrap().base_url,
            "https://api.minimax.io/v1"
        );
        let kimi = preset("kimi-for-coding").unwrap();
        assert_eq!(kimi.protocol, Protocol::Anthropic);
        assert_eq!(kimi.base_url, "https://api.moonshot.ai/anthropic");
        assert_eq!(kimi.auth, AuthHint::Bearer);
        let claude = preset("claude-agent").unwrap();
        assert_eq!(claude.protocol, Protocol::Anthropic);
        assert_eq!(claude.base_url, "https://api.anthropic.com");
    }

    #[test]
    fn unknown_kind_is_none_and_local_ollama_needs_no_key() {
        assert!(preset("nope").is_none());
        assert_eq!(preset("ollama").unwrap().auth, AuthHint::None);
        assert!(preset("ollama").unwrap().key_envs.is_empty());
        assert!(preset("ollama-cloud")
            .unwrap()
            .key_envs
            .contains(&"OLLAMA_API_KEY"));
    }
}
