//! Token optimization for the kAI agent, in three layers that compose:
//!
//! 1. **Ponytail** — a system-prompt discipline (levels lite/full/ultra) that
//!    makes the model write the least code that fully works. Fewer output
//!    tokens by construction. Distilled from
//!    `DietrichGebert/ponytail` (MIT), with attribution in `SKILL_MD`.
//! 2. **RTK** — the external Rust Token Killer binary (`rtk <cmd>`), which
//!    compresses shell-command output before it enters the context. We
//!    rewrite eligible shell commands transparently, like RTK's own hooks.
//! 3. **Headroom** — compression of tool outputs before the model reads them
//!    back. Two backends with the same interface: the real `headroom-ai`
//!    Python library driven over a subprocess (when installed), and a native
//!    Rust SmartCrusher-style compressor (JSON statistical crushing, log
//!    error-preserving dedup, diff condensation) that is always available.
//!    Compression is reversible: originals go to a local CCR store and are
//!    retrievable by id.

pub mod headroom;
pub mod ponytail;
pub mod rtk;

pub use headroom::{CompressOutcome, ExternalHeadroom, NativeCfg};
pub use ponytail::PonytailLevel;
pub use rtk::{RtKMode, Rtk};

/// Rough token estimate used across the product (`bytes / 4`, same convention
/// as RTK's own accounting). Good enough for budgets and savings ratios.
pub fn estimate_tokens(text: &str) -> u64 {
    (text.len() as u64).div_ceil(4)
}

/// Aggregate savings recorded by the daemon (mirrors `token_savings` table).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct SavingsStats {
    pub total_before: u64,
    pub total_after: u64,
    pub total_saved: u64,
    pub events: u64,
    /// kind -> saved tokens
    pub by_kind: std::collections::BTreeMap<String, u64>,
}
