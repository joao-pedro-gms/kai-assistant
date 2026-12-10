//! The agent loop. Pure orchestration: no disk, no sockets, no clock.
//!
//! Everything with side effects arrives through `TurnHost`, which is what makes
//! approval, cancellation, persistence and execution testable without a daemon.

use kai_policy::{Decision, Policy, PolicyContext, ProposedAction, Verdict};
use kai_providers::{
    estimate_request, estimate_tokens, Block, ChatRequest, Completion, Message, ProviderError,
    Registry, Role, RunMeta, StopReason, StreamEvent, Usage,
};
use kai_tools::ToolOutput;
use serde_json::Value;
use std::collections::HashMap;

pub use kai_policy::Profile;
pub use kai_protocol::ToolSpec;

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub max_steps: usize,
    pub compact_at_tokens: u64,
    pub max_tokens_per_call: u32,
    pub budget_tokens: u64,
    pub max_repeats: usize,
    pub keep_after_compaction: usize,
    /// Modo de limites dinâmicos (ver `Limits`): desligado, `max_steps` e
    /// `budget_tokens` são tetos rígidos (comportamento histórico).
    pub dynamic_limits: bool,
    /// Tetos absolutos de segurança no modo dinâmico. Valores menores que
    /// os soft limits são ignorados (nunca encolhem o limite efetivo).
    pub hard_max_steps: usize,
    pub hard_budget_tokens: u64,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            max_steps: 16,
            compact_at_tokens: 24_000,
            max_tokens_per_call: 4_096,
            budget_tokens: 200_000,
            max_repeats: 3,
            keep_after_compaction: 4,
            dynamic_limits: false,
            hard_max_steps: 64,
            hard_budget_tokens: 1_000_000,
        }
    }
}

/// Incremento de cada extensão no modo dinâmico: +8 passos e +50% do
/// orçamento corrente (sempre cortado nos tetos absolutos).
pub const STEP_EXTENSION: usize = 8;

#[derive(Debug, Clone)]
pub enum AgentEvent {
    RunStarted {
        provider: String,
        model: String,
    },
    TextDelta(String),
    ThinkingDelta(String),
    StepStarted(usize),
    ActionProposed {
        tool: String,
        summary: String,
        verdict: String,
        reason: String,
        args: Value,
    },
    ApprovalPending {
        tool: String,
        summary: String,
    },
    ActionDecided {
        tool: String,
        allowed: bool,
        reason: String,
    },
    ToolResult {
        tool: String,
        output: String,
        is_error: bool,
    },
    Fallback {
        from: String,
        to: String,
        error: String,
    },
    Routed {
        route: String,
        source: String,
        confidence: f64,
        chain: String,
    },
    Notice(String),
    /// Um soft limit foi estendido pelo juiz de progresso (modo dinâmico).
    LimitsExtended {
        reason: String,
        step: usize,
        spent: u64,
        steps_limit: usize,
        budget_limit: u64,
    },
    Usage {
        input: u64,
        output: u64,
    },
    Error(String),
}

#[derive(Debug, Clone, Default)]
pub struct Approval {
    pub allowed: bool,
    pub reason: String,
}

pub trait TurnHost {
    fn emit(&mut self, event: AgentEvent);
    /// Called only for verdict `Ask`. Blocks until a human (or a timeout) decides.
    fn approve(&mut self, action: &ProposedAction, reason: &str) -> Approval;
    fn execute(&mut self, action: &ProposedAction) -> ToolOutput;
    fn cancelled(&self) -> bool;
}

pub struct TurnInput {
    pub system: String,
    pub history: Vec<Message>,
    pub summary: String,
    pub prompt: String,
    /// Multimodal attachments (images/audio) riding along with the prompt.
    pub attachments: Vec<Block>,
    pub tools: Vec<ToolSpec>,
    pub meta: RunMeta,
    pub policy: PolicyContext,
    /// Cliente pediu provedor/modelo específicos neste turno
    /// (`(provedor, modelo)`): vira cadeia de um elemento, sobrepondo o
    /// roteamento só aqui. `None` = roteamento normal.
    pub model_override: Option<(String, String)>,
    /// Esforço de raciocínio por turno (`low`/`medium`/`high`), repassado ao
    /// `ChatRequest` onde o adaptador aceitar. `None` = padrão do provedor.
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct TurnOutcome {
    pub messages: Vec<Message>,
    pub text: String,
    pub usage: Usage,
    pub steps: usize,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub cancelled: bool,
}

impl TurnOutcome {
    pub fn ok(&self) -> bool {
        self.error.is_none() && !self.cancelled
    }
}

/// Resultado observável de uma ação executada, para o juiz de progresso.
/// Sem I/O: só o que o loop já viu (ferramenta, chave de repetição, erro,
/// saída não-vazia).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionOutcome {
    pub tool: String,
    /// `nome:args` — mesma chave do detector de laço (`max_repeats`).
    pub repeat_key: String,
    pub is_error: bool,
    pub output_nonempty: bool,
}

/// Visão que o juiz recebe ao atingir um soft limit. Ponto de extensão
/// futuro: um juiz baseado em modelo pode implementar `ProgressJudge`
/// lendo esta mesma visão (nenhum campo novo seria necessário).
#[derive(Debug, Clone)]
pub struct ProgressView<'a> {
    pub step: usize,
    pub spent: u64,
    pub steps_limit: usize,
    pub budget_limit: u64,
    pub hard_max_steps: usize,
    pub hard_budget_tokens: u64,
    pub recent: &'a [ActionOutcome],
    /// A completion corrente produziu texto ou tool calls (evidência de
    /// progresso antes da primeira ação executada, ex. estouro de
    /// orçamento já na primeira chamada).
    pub pending_content: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtendDecision {
    Extend { reason: String },
    Stop { reason: String },
}

/// Juiz de progresso: decide, ao atingir um soft limit, se vale estender.
/// Implementações devem ser puras e testáveis com fakes.
pub trait ProgressJudge {
    fn evaluate(&self, view: &ProgressView<'_>) -> ExtendDecision;
}

/// Heurística determinística padrão (sem modelo):
/// - estende se a janela recente tem mais sucessos não-vazios que erros;
/// - para com erros repetidos, repetição imediata da mesma chamada ou
///   janela sem sucesso algum;
/// - sem nenhuma ação executada, só estende com conteúdo pendente.
#[derive(Debug, Default, Clone, Copy)]
pub struct HeuristicProgressJudge;

impl ProgressJudge for HeuristicProgressJudge {
    fn evaluate(&self, view: &ProgressView<'_>) -> ExtendDecision {
        let window: &[ActionOutcome] = {
            let n = view.recent.len().min(4);
            &view.recent[view.recent.len() - n..]
        };
        if window.is_empty() {
            return if view.pending_content {
                ExtendDecision::Extend {
                    reason: "completion com conteúdo antes da primeira ação".into(),
                }
            } else {
                ExtendDecision::Stop {
                    reason: "nenhuma ação executada e completion vazia".into(),
                }
            };
        }
        // Mesma chamada (ferramenta+args) duas vezes seguidas no fim: laço.
        if window.len() >= 2 {
            let tail = &window[window.len() - 2..];
            if tail[0].repeat_key == tail[1].repeat_key {
                return ExtendDecision::Stop {
                    reason: format!("chamada repetida {} em sequência", tail[1].tool),
                };
            }
        }
        let good = window.iter().filter(|a| !a.is_error && a.output_nonempty).count();
        let bad = window.iter().filter(|a| a.is_error).count();
        if bad >= 2 && bad >= good {
            return ExtendDecision::Stop {
                reason: "erros repetidos sem progresso".into(),
            };
        }
        if good == 0 {
            return ExtendDecision::Stop {
                reason: "sem sucesso com saída não-vazia na janela recente".into(),
            };
        }
        if good > bad {
            ExtendDecision::Extend {
                reason: format!("{good} sucesso(s) não-vazio(s) vs {bad} erro(s) recentes"),
            }
        } else {
            ExtendDecision::Stop {
                reason: "progresso empatado com erros".into(),
            }
        }
    }
}

pub fn run_turn(
    cfg: &AgentConfig,
    registry: &Registry,
    input: TurnInput,
    host: &mut dyn TurnHost,
) -> TurnOutcome {
    let mut outcome = TurnOutcome::default();
    let mut messages = input.history.clone();
    let mut summary = input.summary.clone();
    let mut user_blocks = vec![Block::text(input.prompt.clone())];
    user_blocks.extend(input.attachments.iter().cloned());
    messages.push(Message {
        role: Role::User,
        blocks: user_blocks,
    });

    // Compact before the first call when the prompt plus history already
    // exceeds the working budget.
    let system_with_summary = with_summary(&input.system, &summary);
    if estimate_tokens(&system_with_summary) + request_tokens(&messages, &input.tools)
        > cfg.compact_at_tokens
    {
        match summarize(cfg, registry, &input.meta, &system_with_summary, &messages) {
            Some(s) => {
                summary = s.clone();
                let keep = cfg.keep_after_compaction.min(messages.len());
                messages = messages.split_off(messages.len() - keep);
                host.emit(AgentEvent::Notice(
                    "contexto compactado automaticamente".into(),
                ));
                outcome.summary = Some(s);
            }
            None => {
                // Summarizer unavailable: keep the most recent messages rather
                // than dying. History is data, not authority.
                let keep = cfg.keep_after_compaction.max(2).min(messages.len());
                messages = messages.split_off(messages.len() - keep);
                host.emit(AgentEvent::Notice(
                    "resumo falhou; histórico antigo descartado".into(),
                ));
            }
        }
    }

    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut spent: u64 = 0;

    // Routing is decided once per turn: the decision model is asked at most
    // once, and fallback within the chosen chain stays inside that chain.
    // Um override do cliente (provedor/modelo do turno) vira cadeia de um
    // elemento e pula roteamento/decisão só neste turno.
    let routed = match &input.model_override {
        Some((provider, model)) => kai_providers::RouteOutcome {
            chain: vec![kai_providers::RouteTarget {
                provider: provider.clone(),
                model: model.clone(),
            }],
            route: "manual".into(),
            source: "client".into(),
            confidence: 1.0,
            detail: Value::Null,
        },
        None => registry.route_turn(&input.meta, &input.prompt),
    };
    if routed.chain.is_empty() {
        outcome.error = Some(format!(
            "nenhuma rota de modelo disponível (rota: {}, motivo: {})",
            routed.route,
            routed
                .detail
                .get("reason")
                .and_then(|r| r.as_str())
                .unwrap_or("sem modelo compatível")
        ));
        host.emit(AgentEvent::Error(outcome.error.clone().unwrap_or_default()));
        return outcome;
    }
    host.emit(AgentEvent::Routed {
        route: routed.route.clone(),
        source: routed.source.clone(),
        confidence: routed.confidence,
        chain: routed
            .chain
            .iter()
            .map(|t| format!("{}:{}", t.provider, t.model))
            .collect::<Vec<_>>()
            .join(" -> "),
    });
    let targets = routed.chain;

    // Limites efetivos correntes. No modo fixo nunca mudam (comportamento
    // histórico); no dinâmico o juiz pode estendê-los até os tetos absolutos.
    let mut limit_steps = cfg.max_steps;
    let mut budget_limit = cfg.budget_tokens;
    let hard_steps = cfg.hard_max_steps.max(cfg.max_steps);
    let hard_budget = cfg.hard_budget_tokens.max(cfg.budget_tokens);
    let judge = HeuristicProgressJudge;
    let mut recent: Vec<ActionOutcome> = Vec::new();
    let mut step = 0usize;

    while step < limit_steps {
        if host.cancelled() {
            outcome.cancelled = true;
            outcome.error = Some("run cancelada".into());
            return outcome;
        }
        host.emit(AgentEvent::StepStarted(step + 1));
        let system = with_summary(&input.system, &summary);
        let req = ChatRequest {
            model: String::new(),
            system,
            messages: messages.clone(),
            tools: input.tools.clone(),
            max_tokens: cfg.max_tokens_per_call,
            temperature: 0.0,
            reasoning_effort: input.reasoning_effort.clone(),
            ..ChatRequest::default()
        };

        let mut completion: Option<Completion> = None;
        let mut last_error: Option<ProviderError> = None;
        let mut streamed_any = false;
        let mut last_provider = String::new();

        for (idx, target) in targets.iter().enumerate() {
            if host.cancelled() {
                outcome.cancelled = true;
                outcome.error = Some("run cancelada".into());
                return outcome;
            }
            let provider = match registry.get(&target.provider) {
                Some(p) => p,
                None => {
                    last_error = Some(ProviderError::new(
                        kai_providers::ErrorKind::Transport,
                        format!("provedor '{}' não configurado", target.provider),
                    ));
                    continue;
                }
            };
            host.emit(AgentEvent::RunStarted {
                provider: target.provider.clone(),
                model: target.model.clone(),
            });
            let mut req = req.clone();
            req.model = target.model.clone();
            let mut emitted_here = false;
            let result = provider.chat(&req, &mut |ev| match ev {
                StreamEvent::TextDelta(t) => {
                    emitted_here = true;
                    streamed_any = true;
                    host.emit(AgentEvent::TextDelta(t));
                }
                StreamEvent::ThinkingDelta(t) => {
                    streamed_any = true;
                    host.emit(AgentEvent::ThinkingDelta(t));
                }
            });
            last_provider = target.provider.clone();
            match result {
                Ok(c) => {
                    if let Some(next) = targets.get(idx + 1) {
                        let _ = next; // routed for clarity only
                    }
                    spent += c.usage.input + c.usage.output;
                    host.emit(AgentEvent::Usage {
                        input: c.usage.input,
                        output: c.usage.output,
                    });
                    completion = Some(c);
                    break;
                }
                Err(e) => {
                    let can_fallback = !emitted_here && e.retryable() && idx + 1 < targets.len();
                    if can_fallback {
                        host.emit(AgentEvent::Fallback {
                            from: target.provider.clone(),
                            to: targets[idx + 1].provider.clone(),
                            error: e.to_string(),
                        });
                        last_error = Some(e);
                        continue;
                    }
                    last_error = Some(e);
                    break;
                }
            }
        }

        let completion = match completion {
            Some(c) => c,
            None => {
                // If tokens already went out, keep them: the user saw them.
                let err = last_error
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "sem resposta".into());
                if streamed_any {
                    let partial = Message::assistant(vec![Block::text(
                        "(resposta interrompida por falha de provedor)",
                    )]);
                    messages.push(partial.clone());
                    outcome.messages.push(partial);
                }
                outcome.error = Some(format!("falha de provedor ({last_provider}): {err}"));
                host.emit(AgentEvent::Error(outcome.error.clone().unwrap_or_default()));
                return outcome;
            }
        };

        let calls = completion.tool_calls();
        let text = completion.text();
        if spent > budget_limit {
            let pending = !calls.is_empty() || !text.is_empty();
            let extended = cfg.dynamic_limits
                && maybe_extend(
                    &judge,
                    step + 1,
                    spent,
                    &mut limit_steps,
                    &mut budget_limit,
                    hard_steps,
                    hard_budget,
                    false,
                    true,
                    &recent,
                    pending,
                    host,
                );
            if !extended {
                outcome.error = Some(format!(
                    "orçamento de tokens excedido ({spent}/{budget_limit})"
                ));
                host.emit(AgentEvent::Error(outcome.error.clone().unwrap_or_default()));
                return outcome;
            }
        }
        let assistant = Message::assistant(completion.blocks.clone());
        messages.push(assistant.clone());
        outcome.messages.push(assistant);
        if !text.is_empty() {
            outcome.text = text;
        }
        if calls.is_empty() || completion.stop != StopReason::ToolCalls || calls.is_empty() {
            outcome.usage = Usage {
                input: outcome.usage.input + completion.usage.input,
                output: outcome.usage.output + completion.usage.output,
            };
            outcome.steps = step + 1;
            return outcome;
        }

        // Tool calls are actions. They are classified, maybe approved, then run.
        let mut results: Vec<Block> = Vec::new();
        for (call_id, name, args) in calls {
            let repeat_key = format!("{name}:{}", args);
            let count = seen.entry(repeat_key.clone()).or_insert(0);
            *count += 1;
            if *count > cfg.max_repeats {
                let msg = format!(
                    "laço detectado: {name} repetida {} vezes com os mesmos argumentos",
                    count
                );
                outcome.error = Some(msg.clone());
                host.emit(AgentEvent::Error(msg));
                return outcome;
            }

            let proposed = match ProposedAction::from_tool(&name, &args) {
                Ok(p) => p,
                Err(e) => {
                    let out = ToolOutput::err(format!("argumentos inválidos: {e}"));
                    host.emit(AgentEvent::ToolResult {
                        tool: name.clone(),
                        output: out.content.clone(),
                        is_error: true,
                    });
                    recent.push(ActionOutcome {
                        tool: name.clone(),
                        repeat_key: repeat_key.clone(),
                        is_error: true,
                        output_nonempty: !out.content.trim().is_empty(),
                    });
                    results.push(Block::tool_result(
                        name.clone(),
                        call_id.clone(),
                        out.content,
                        true,
                    ));
                    continue;
                }
            };
            let decision = Policy::classify(&proposed, &input.policy);
            let verdict = match decision.verdict {
                Verdict::Allow => "allow",
                Verdict::Ask => "ask",
                Verdict::Deny => "deny",
            };
            host.emit(AgentEvent::ActionProposed {
                tool: proposed.tool.clone(),
                summary: proposed.summary.clone(),
                verdict: verdict.into(),
                reason: decision.reason.clone(),
                args: proposed.args.clone(),
            });

            let final_decision = match decision.verdict {
                Verdict::Allow => decision,
                Verdict::Deny => decision,
                Verdict::Ask => {
                    host.emit(AgentEvent::ApprovalPending {
                        tool: proposed.tool.clone(),
                        summary: proposed.summary.clone(),
                    });
                    let approval = host.approve(&proposed, &decision.reason);
                    Decision {
                        verdict: if approval.allowed {
                            Verdict::Allow
                        } else {
                            Verdict::Deny
                        },
                        reason: approval.reason,
                    }
                }
            };

            host.emit(AgentEvent::ActionDecided {
                tool: proposed.tool.clone(),
                allowed: final_decision.verdict == Verdict::Allow,
                reason: final_decision.reason.clone(),
            });

            if final_decision.verdict != Verdict::Allow {
                let out = ToolOutput::err(format!("ação negada: {}", final_decision.reason));
                host.emit(AgentEvent::ToolResult {
                    tool: name.clone(),
                    output: out.content.clone(),
                    is_error: true,
                });
                recent.push(ActionOutcome {
                    tool: name.clone(),
                    repeat_key: repeat_key.clone(),
                    is_error: true,
                    output_nonempty: !out.content.trim().is_empty(),
                });
                results.push(Block::tool_result(
                    name.clone(),
                    call_id.clone(),
                    out.content,
                    true,
                ));
                continue;
            }

            let out = host.execute(&proposed);
            host.emit(AgentEvent::ToolResult {
                tool: name.clone(),
                output: out.content.clone(),
                is_error: out.is_error,
            });
            recent.push(ActionOutcome {
                tool: name.clone(),
                repeat_key: repeat_key.clone(),
                is_error: out.is_error,
                output_nonempty: !out.content.trim().is_empty(),
            });
            results.push(Block::tool_result(
                name.clone(),
                call_id,
                out.content,
                out.is_error,
            ));
        }

        let tool_msg = Message::tool(results);
        messages.push(tool_msg.clone());
        outcome.messages.push(tool_msg);
        outcome.usage = Usage {
            input: outcome.usage.input + completion.usage.input,
            output: outcome.usage.output + completion.usage.output,
        };
        outcome.steps = step + 1;
        step += 1;
        if cfg.dynamic_limits && step >= limit_steps {
            maybe_extend(
                &judge,
                step,
                spent,
                &mut limit_steps,
                &mut budget_limit,
                hard_steps,
                hard_budget,
                true,
                false,
                &recent,
                false,
                host,
            );
        }
    }

    outcome.error = Some(format!("limite de {limit_steps} passos atingido"));
    host.emit(AgentEvent::Error(outcome.error.clone().unwrap_or_default()));
    outcome
}

/// Ao atingir um soft limit, pergunta ao juiz se estende **esse** limite:
/// +`STEP_EXTENSION` passos ou +50% de orçamento, sempre cortado no teto
/// absoluto correspondente, com um `LimitsExtended` para UI/auditoria.
/// Retorna se o limite efetivamente cresceu.
#[allow(clippy::too_many_arguments)]
fn maybe_extend(
    judge: &dyn ProgressJudge,
    step: usize,
    spent: u64,
    limit_steps: &mut usize,
    budget_limit: &mut u64,
    hard_steps: usize,
    hard_budget: u64,
    extend_steps: bool,
    extend_budget: bool,
    recent: &[ActionOutcome],
    pending_content: bool,
    host: &mut dyn TurnHost,
) -> bool {
    if extend_steps && *limit_steps >= hard_steps {
        return false;
    }
    if extend_budget && *budget_limit >= hard_budget {
        return false;
    }
    let view = ProgressView {
        step,
        spent,
        steps_limit: *limit_steps,
        budget_limit: *budget_limit,
        hard_max_steps: hard_steps,
        hard_budget_tokens: hard_budget,
        recent,
        pending_content,
    };
    let reason = match judge.evaluate(&view) {
        ExtendDecision::Extend { reason } => reason,
        ExtendDecision::Stop { .. } => return false,
    };
    let new_steps = if extend_steps {
        (*limit_steps + STEP_EXTENSION).min(hard_steps)
    } else {
        *limit_steps
    };
    let new_budget = if extend_budget {
        let bump = (*budget_limit / 2).max(1);
        (*budget_limit + bump).min(hard_budget)
    } else {
        *budget_limit
    };
    if new_steps == *limit_steps && new_budget == *budget_limit {
        return false;
    }
    *limit_steps = new_steps;
    *budget_limit = new_budget;
    host.emit(AgentEvent::LimitsExtended {
        reason,
        step,
        spent,
        steps_limit: new_steps,
        budget_limit: new_budget,
    });
    true
}

fn request_tokens(messages: &[Message], tools: &[ToolSpec]) -> u64 {
    let req = ChatRequest {
        model: String::new(),
        system: String::new(),
        messages: messages.to_vec(),
        tools: tools.to_vec(),
        max_tokens: 0,
        temperature: 0.0,
        ..ChatRequest::default()
    };
    estimate_request(&req)
}

pub fn with_summary(system: &str, summary: &str) -> String {
    if summary.trim().is_empty() {
        system.to_string()
    } else {
        format!("{system}\n\n## Resumo da conversa até aqui\n{summary}")
    }
}

/// Ask the first route target to compress older history. Failure is not fatal:
/// the caller falls back to dropping old messages.
fn summarize(
    cfg: &AgentConfig,
    registry: &Registry,
    meta: &RunMeta,
    _system: &str,
    messages: &[Message],
) -> Option<String> {
    let target = registry.route_filtered(meta).into_iter().next()?;
    let provider = registry.get(&target.provider)?;
    let mut digest = String::new();
    for m in messages {
        let role = match m.role {
            Role::User => "Usuário",
            Role::Assistant => "Assistente",
            Role::Tool => "Ferramenta",
            Role::System => "Sistema",
        };
        digest.push_str(&format!("{role}: {}\n", m.text()));
    }
    let req = ChatRequest {
        model: target.model,
        system: "Você compacta histórico de conversa. Preserve decisões, fatos, restrições, \
                 resultados de ferramentas e pendências. Responda apenas com o resumo em Markdown, \
                 em terceira pessoa, no máximo 40 linhas."
            .into(),
        messages: vec![Message::user(digest)],
        tools: vec![],
        max_tokens: 1200.min(cfg.max_tokens_per_call.max(256)),
        temperature: 0.0,
        ..ChatRequest::default()
    };
    let out = provider.chat(&req, &mut |_| {}).ok()?;
    let text = out.text();
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kai_policy::PolicyContext;
    use kai_providers::{Completion, Provider, Registry, RouteTarget, StopReason};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    struct Scripted {
        name: String,
        responses: Mutex<Vec<Completion>>,
    }

    impl Provider for Scripted {
        fn name(&self) -> &str {
            &self.name
        }
        fn kind(&self) -> &'static str {
            "scripted"
        }
        fn chat(
            &self,
            _req: &ChatRequest,
            on_event: &mut dyn FnMut(StreamEvent),
        ) -> Result<Completion, ProviderError> {
            let mut q = self.responses.lock().unwrap();
            if q.is_empty() {
                return Ok(Completion {
                    blocks: vec![Block::text("fim")],
                    usage: Usage {
                        input: 1,
                        output: 1,
                    },
                    stop: StopReason::Stop,
                });
            }
            let c = q.remove(0);
            for b in &c.blocks {
                if let Block::Text { text } = b {
                    on_event(StreamEvent::TextDelta(text.clone()));
                }
            }
            Ok(c)
        }
    }

    struct Flaky;
    impl Provider for Flaky {
        fn name(&self) -> &str {
            "flaky"
        }
        fn kind(&self) -> &'static str {
            "flaky"
        }
        fn chat(
            &self,
            _req: &ChatRequest,
            _on_event: &mut dyn FnMut(StreamEvent),
        ) -> Result<Completion, ProviderError> {
            Err(ProviderError::new(
                kai_providers::ErrorKind::Transport,
                "conexão recusada",
            ))
        }
    }

    #[derive(Default)]
    struct Host {
        approvals: usize,
        allow: bool,
        executed: Arc<AtomicUsize>,
        events: Vec<String>,
        cancelled: bool,
        output: Option<ToolOutput>,
    }

    impl TurnHost for Host {
        fn emit(&mut self, event: AgentEvent) {
            self.events.push(format!("{event:?}"));
        }
        fn approve(&mut self, _action: &ProposedAction, _reason: &str) -> Approval {
            self.approvals += 1;
            Approval {
                allowed: self.allow,
                reason: if self.allow {
                    "aprovado no teste"
                } else {
                    "negado no teste"
                }
                .into(),
            }
        }
        fn execute(&mut self, _action: &ProposedAction) -> ToolOutput {
            self.executed.fetch_add(1, Ordering::SeqCst);
            self.output
                .clone()
                .unwrap_or_else(|| ToolOutput::ok("executado"))
        }
        fn cancelled(&self) -> bool {
            self.cancelled
        }
    }

    fn registry(providers: Vec<Arc<dyn Provider>>) -> Registry {
        let mut r = Registry::new();
        for p in providers {
            r.add(p);
        }
        r
    }

    fn input(prompt: &str) -> TurnInput {
        TurnInput {
            system: "sys".into(),
            history: vec![],
            summary: String::new(),
            prompt: prompt.into(),
            attachments: vec![],
            tools: vec![],
            meta: RunMeta::default(),
            policy: PolicyContext::interactive("/tmp/kai-ws", "/home/u"),
            model_override: None,
            reasoning_effort: None,
        }
    }

    #[test]
    fn plain_text_turn_finishes_in_one_step() {
        let p = Arc::new(Scripted {
            name: "s".into(),
            responses: Mutex::new(vec![Completion {
                blocks: vec![Block::text("olá")],
                usage: Usage {
                    input: 3,
                    output: 2,
                },
                stop: StopReason::Stop,
            }]),
        });
        let mut reg = registry(vec![p]);
        reg.router.default_chain = vec![RouteTarget {
            provider: "s".into(),
            model: "m".into(),
        }];
        let mut host = Host::default();
        let out = run_turn(&AgentConfig::default(), &reg, input("oi"), &mut host);
        assert!(out.ok(), "{out:?}");
        assert_eq!(out.text, "olá");
        assert_eq!(out.steps, 1);
    }

    #[test]
    fn allowed_tool_runs_and_result_is_fed_back() {
        let p = Arc::new(Scripted {
            name: "s".into(),
            responses: Mutex::new(vec![
                Completion {
                    blocks: vec![Block::tool_call(
                        "fs.read",
                        "c1",
                        json!({"path":"src/lib.rs"}),
                    )],
                    usage: Usage {
                        input: 1,
                        output: 1,
                    },
                    stop: StopReason::ToolCalls,
                },
                Completion {
                    blocks: vec![Block::text("li o arquivo")],
                    usage: Usage {
                        input: 1,
                        output: 1,
                    },
                    stop: StopReason::Stop,
                },
            ]),
        });
        let mut reg = registry(vec![p]);
        reg.router.default_chain = vec![RouteTarget {
            provider: "s".into(),
            model: "m".into(),
        }];
        let executed = Arc::new(AtomicUsize::new(0));
        let mut host = Host {
            allow: true,
            executed: executed.clone(),
            ..Default::default()
        };
        let out = run_turn(&AgentConfig::default(), &reg, input("leia"), &mut host);
        assert!(out.ok(), "{out:?}");
        assert_eq!(executed.load(Ordering::SeqCst), 1);
        assert_eq!(out.steps, 2);
        assert_eq!(out.text, "li o arquivo");
        // second call must include the tool result
        assert!(out.messages.iter().any(|m| m.role == Role::Tool));
    }

    #[test]
    fn denied_approval_never_executes() {
        let p = Arc::new(Scripted {
            name: "s".into(),
            responses: Mutex::new(vec![
                Completion {
                    blocks: vec![Block::tool_call(
                        "shell.exec",
                        "c1",
                        json!({"command":"pwd"}),
                    )],
                    usage: Usage {
                        input: 1,
                        output: 1,
                    },
                    stop: StopReason::ToolCalls,
                },
                Completion {
                    blocks: vec![Block::text("não fiz")],
                    usage: Usage {
                        input: 1,
                        output: 1,
                    },
                    stop: StopReason::Stop,
                },
            ]),
        });
        let mut reg = registry(vec![p]);
        reg.router.default_chain = vec![RouteTarget {
            provider: "s".into(),
            model: "m".into(),
        }];
        let executed = Arc::new(AtomicUsize::new(0));
        let mut host = Host {
            allow: false,
            executed: executed.clone(),
            ..Default::default()
        };
        let out = run_turn(&AgentConfig::default(), &reg, input("roda pwd"), &mut host);
        assert!(out.ok(), "{out:?}");
        assert_eq!(executed.load(Ordering::SeqCst), 0);
        assert_eq!(host.approvals, 1);
        assert!(
            out.messages.iter().any(|m| m.text().contains("negada"))
                || out.messages.iter().any(|m| matches!(m.role, Role::Tool))
        );
    }

    #[test]
    fn falls_back_before_first_token() {
        let good = Arc::new(Scripted {
            name: "good".into(),
            responses: Mutex::new(vec![Completion {
                blocks: vec![Block::text("ok")],
                usage: Usage {
                    input: 1,
                    output: 1,
                },
                stop: StopReason::Stop,
            }]),
        });
        let mut reg = registry(vec![Arc::new(Flaky), good]);
        reg.router.default_chain = vec![
            RouteTarget {
                provider: "flaky".into(),
                model: "m".into(),
            },
            RouteTarget {
                provider: "good".into(),
                model: "m".into(),
            },
        ];
        let mut host = Host::default();
        let out = run_turn(&AgentConfig::default(), &reg, input("oi"), &mut host);
        assert!(out.ok(), "{out:?}");
        assert_eq!(out.text, "ok");
        assert!(host.events.iter().any(|e| e.contains("Fallback")));
    }

    #[test]
    fn privacy_route_never_touches_cloud() {
        let cloud = Arc::new(Scripted {
            name: "cloud".into(),
            responses: Mutex::new(vec![Completion {
                blocks: vec![Block::text("vazou")],
                usage: Usage::default(),
                stop: StopReason::Stop,
            }]),
        });
        let mut reg = registry(vec![cloud]);
        reg.router.default_chain = vec![RouteTarget {
            provider: "cloud".into(),
            model: "m".into(),
        }];
        reg.router.local_chain = vec![];
        let mut i = input("segredo");
        i.meta.local_only = true;
        let mut host = Host::default();
        let out = run_turn(&AgentConfig::default(), &reg, i, &mut host);
        assert!(out.error.is_some());
        assert_eq!(out.text, "");
    }

    #[test]
    fn repetition_is_stopped() {
        let mk = || Completion {
            blocks: vec![Block::tool_call("fs.read", "c1", json!({"path":"x"}))],
            usage: Usage {
                input: 1,
                output: 1,
            },
            stop: StopReason::ToolCalls,
        };
        let p = Arc::new(Scripted {
            name: "s".into(),
            responses: Mutex::new(vec![mk(), mk(), mk(), mk(), mk(), mk()]),
        });
        let mut reg = registry(vec![p]);
        reg.router.default_chain = vec![RouteTarget {
            provider: "s".into(),
            model: "m".into(),
        }];
        let mut host = Host {
            allow: true,
            ..Default::default()
        };
        let out = run_turn(&AgentConfig::default(), &reg, input("loop"), &mut host);
        assert!(out.error.unwrap().contains("laço"));
    }

    fn tool_completion(path: &str) -> Completion {
        Completion {
            blocks: vec![Block::tool_call(
                "fs.read",
                "c1",
                json!({"path": path}),
            )],
            usage: Usage {
                input: 1,
                output: 1,
            },
            stop: StopReason::ToolCalls,
        }
    }

    fn reg_scripted(comps: Vec<Completion>) -> Registry {
        let p = Arc::new(Scripted {
            name: "s".into(),
            responses: Mutex::new(comps),
        });
        let mut reg = registry(vec![p]);
        reg.router.default_chain = vec![RouteTarget {
            provider: "s".into(),
            model: "m".into(),
        }];
        reg
    }

    fn dyn_cfg(max_steps: usize) -> AgentConfig {
        AgentConfig {
            max_steps,
            dynamic_limits: true,
            hard_max_steps: 64,
            hard_budget_tokens: 1_000_000,
            ..AgentConfig::default()
        }
    }

    #[test]
    fn dynamic_extends_past_soft_step_limit_with_progress() {
        let mut comps: Vec<Completion> =
            (0..3).map(|i| tool_completion(&format!("p{i}.txt"))).collect();
        comps.push(Completion {
            blocks: vec![Block::text("pronto")],
            usage: Usage { input: 1, output: 1 },
            stop: StopReason::Stop,
        });
        let reg = reg_scripted(comps);
        let executed = Arc::new(AtomicUsize::new(0));
        let mut host = Host {
            allow: true,
            executed: executed.clone(),
            ..Default::default()
        };
        let out = run_turn(&dyn_cfg(2), &reg, input("trabalhe"), &mut host);
        assert!(out.ok(), "{out:?}");
        assert_eq!(out.text, "pronto");
        assert_eq!(out.steps, 4);
        assert_eq!(executed.load(Ordering::SeqCst), 3);
        assert!(
            host.events.iter().any(|e| e.contains("LimitsExtended")),
            "{:?}",
            host.events
        );
    }

    #[test]
    fn dynamic_stops_at_soft_limit_without_progress() {
        let comps: Vec<Completion> =
            (0..6).map(|i| tool_completion(&format!("p{i}.txt"))).collect();
        let reg = reg_scripted(comps);
        let executed = Arc::new(AtomicUsize::new(0));
        let mut host = Host {
            allow: true,
            executed: executed.clone(),
            output: Some(ToolOutput::err("falha repetida")),
            ..Default::default()
        };
        let out = run_turn(&dyn_cfg(2), &reg, input("trabalhe"), &mut host);
        assert!(out.error.as_ref().unwrap().contains("limite de 2 passos"), "{out:?}");
        assert_eq!(executed.load(Ordering::SeqCst), 2);
        assert!(
            !host.events.iter().any(|e| e.contains("LimitsExtended")),
            "{:?}",
            host.events
        );
    }

    #[test]
    fn dynamic_hard_cap_is_respected() {
        let comps: Vec<Completion> =
            (0..10).map(|i| tool_completion(&format!("p{i}.txt"))).collect();
        let reg = reg_scripted(comps);
        let executed = Arc::new(AtomicUsize::new(0));
        let mut host = Host {
            allow: true,
            executed: executed.clone(),
            ..Default::default()
        };
        let cfg = AgentConfig {
            hard_max_steps: 3,
            ..dyn_cfg(2)
        };
        let out = run_turn(&cfg, &reg, input("trabalhe"), &mut host);
        assert!(out.error.as_ref().unwrap().contains("limite de 3 passos"), "{out:?}");
        assert_eq!(executed.load(Ordering::SeqCst), 3);
        let extensions: Vec<&String> = host
            .events
            .iter()
            .filter(|e| e.contains("LimitsExtended"))
            .collect();
        assert_eq!(extensions.len(), 1, "{:?}", host.events);
        assert!(extensions[0].contains("steps_limit: 3"), "{extensions:?}");
    }

    #[test]
    fn fixed_mode_ignores_hard_caps_entirely() {
        let comps: Vec<Completion> =
            (0..6).map(|i| tool_completion(&format!("p{i}.txt"))).collect();
        let reg = reg_scripted(comps);
        let executed = Arc::new(AtomicUsize::new(0));
        let mut host = Host {
            allow: true,
            executed: executed.clone(),
            ..Default::default()
        };
        let cfg = AgentConfig {
            max_steps: 2,
            ..AgentConfig::default()
        };
        let out = run_turn(&cfg, &reg, input("trabalhe"), &mut host);
        assert!(out.error.as_ref().unwrap().contains("limite de 2 passos"), "{out:?}");
        assert_eq!(executed.load(Ordering::SeqCst), 2);
        assert!(
            !host.events.iter().any(|e| e.contains("LimitsExtended")),
            "{:?}",
            host.events
        );
    }

    #[test]
    fn dynamic_extends_budget_with_progress() {
        let pricey = |blocks: Vec<Block>, stop: StopReason| Completion {
            blocks,
            usage: Usage {
                input: 60,
                output: 60,
            },
            stop,
        };
        let comps = vec![
            pricey(
                vec![Block::tool_call("fs.read", "c1", json!({"path":"a.txt"}))],
                StopReason::ToolCalls,
            ),
            pricey(
                vec![Block::tool_call("fs.read", "c1", json!({"path":"b.txt"}))],
                StopReason::ToolCalls,
            ),
            pricey(vec![Block::text("fim")], StopReason::Stop),
        ];
        let reg = reg_scripted(comps);
        let mut host = Host {
            allow: true,
            ..Default::default()
        };
        let cfg = AgentConfig {
            budget_tokens: 100,
            hard_budget_tokens: 1_000,
            dynamic_limits: true,
            ..AgentConfig::default()
        };
        let out = run_turn(&cfg, &reg, input("trabalhe"), &mut host);
        assert!(out.ok(), "{out:?}");
        assert_eq!(out.text, "fim");
        assert!(
            host.events.iter().any(|e| e.contains("LimitsExtended")),
            "{:?}",
            host.events
        );
    }

    fn outcome(key: &str, is_error: bool, nonempty: bool) -> ActionOutcome {
        ActionOutcome {
            tool: "fs.read".into(),
            repeat_key: key.into(),
            is_error,
            output_nonempty: nonempty,
        }
    }

    fn view<'a>(recent: &'a [ActionOutcome], pending: bool) -> ProgressView<'a> {
        ProgressView {
            step: 2,
            spent: 0,
            steps_limit: 2,
            budget_limit: 100,
            hard_max_steps: 64,
            hard_budget_tokens: 1_000_000,
            recent,
            pending_content: pending,
        }
    }

    #[test]
    fn heuristic_judge_decisions() {
        let j = HeuristicProgressJudge;
        let ok2 = vec![outcome("a", false, true), outcome("b", false, true)];
        assert!(matches!(
            j.evaluate(&view(&ok2, false)),
            ExtendDecision::Extend { .. }
        ));
        let errs = vec![outcome("a", true, true), outcome("b", true, true)];
        assert!(matches!(
            j.evaluate(&view(&errs, false)),
            ExtendDecision::Stop { .. }
        ));
        let dup = vec![outcome("a", false, true), outcome("a", false, true)];
        assert!(matches!(
            j.evaluate(&view(&dup, false)),
            ExtendDecision::Stop { .. }
        ));
        let empty_err = vec![outcome("a", false, false)];
        assert!(matches!(
            j.evaluate(&view(&empty_err, false)),
            ExtendDecision::Stop { .. }
        ));
        assert!(matches!(
            j.evaluate(&view(&[], true)),
            ExtendDecision::Extend { .. }
        ));
        assert!(matches!(
            j.evaluate(&view(&[], false)),
            ExtendDecision::Stop { .. }
        ));
    }

    #[test]
    fn budget_is_a_hard_stop() {
        let p = Arc::new(Scripted {
            name: "s".into(),
            responses: Mutex::new(vec![Completion {
                blocks: vec![Block::text("caro")],
                usage: Usage {
                    input: 10_000,
                    output: 10_000,
                },
                stop: StopReason::Stop,
            }]),
        });
        let mut reg = registry(vec![p]);
        reg.router.default_chain = vec![RouteTarget {
            provider: "s".into(),
            model: "m".into(),
        }];
        let cfg = AgentConfig {
            budget_tokens: 100,
            ..AgentConfig::default()
        };
        let mut host = Host::default();
        let out = run_turn(&cfg, &reg, input("oi"), &mut host);
        assert!(out.error.unwrap().contains("orçamento"));
    }

    /// Gravador mínimo: memoriza (modelo, esforço) de cada pedido.
    struct Recorder {
        name: String,
        seen: Arc<Mutex<Vec<(String, Option<String>)>>>,
    }

    impl Provider for Recorder {
        fn name(&self) -> &str {
            &self.name
        }
        fn kind(&self) -> &'static str {
            "scripted"
        }
        fn chat(
            &self,
            req: &ChatRequest,
            _on_event: &mut dyn FnMut(StreamEvent),
        ) -> Result<Completion, ProviderError> {
            self.seen
                .lock()
                .unwrap()
                .push((req.model.clone(), req.reasoning_effort.clone()));
            Ok(Completion {
                blocks: vec![Block::text("ok")],
                usage: Usage::default(),
                stop: StopReason::Stop,
            })
        }
    }

    #[test]
    fn model_override_routes_to_the_chosen_provider_and_effort_reaches_it() {
        let seen_a = Arc::new(Mutex::new(Vec::new()));
        let seen_b = Arc::new(Mutex::new(Vec::new()));
        let a = Arc::new(Recorder {
            name: "a".into(),
            seen: seen_a.clone(),
        });
        let b = Arc::new(Recorder {
            name: "b".into(),
            seen: seen_b.clone(),
        });
        let mut reg = registry(vec![a, b]);
        // A rota padrão apontaria para "a"; o override deve vencer.
        reg.router.default_chain = vec![RouteTarget {
            provider: "a".into(),
            model: "ma".into(),
        }];
        let mut inp = input("oi");
        inp.model_override = Some(("b".into(), "mb/x".into()));
        inp.reasoning_effort = Some("high".into());
        let mut host = Host::default();
        let out = run_turn(&AgentConfig::default(), &reg, inp, &mut host);
        assert!(out.ok(), "{out:?}");
        assert!(
            seen_a.lock().unwrap().is_empty(),
            "padrão não deveria ser usado"
        );
        assert_eq!(
            *seen_b.lock().unwrap(),
            vec![("mb/x".to_string(), Some("high".to_string()))]
        );
        assert!(
            host.events.iter().any(|e| e.contains("manual")),
            "{:?}",
            host.events
        );
    }

    #[test]
    fn no_override_keeps_default_routing_without_effort() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let p = Arc::new(Recorder {
            name: "a".into(),
            seen: seen.clone(),
        });
        let mut reg = registry(vec![p]);
        reg.router.default_chain = vec![RouteTarget {
            provider: "a".into(),
            model: "ma".into(),
        }];
        let mut host = Host::default();
        let out = run_turn(&AgentConfig::default(), &reg, input("oi"), &mut host);
        assert!(out.ok(), "{out:?}");
        assert_eq!(*seen.lock().unwrap(), vec![("ma".to_string(), None)]);
    }
}
