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
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            max_steps: 64,
            compact_at_tokens: 64_000,
            max_tokens_per_call: 8_192,
            budget_tokens: 4_000_000,
            max_repeats: 3,
            keep_after_compaction: 4,
        }
    }
}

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
        effort: Option<String>,
    },
    Notice(String),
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
    /// Rank of the current user turn: the highest turn id in `history` (the
    /// prompt included). A compaction summary is valid up to this point.
    pub turn_rank: i64,
}

#[derive(Debug, Clone, Default)]
pub struct TurnOutcome {
    pub messages: Vec<Message>,
    pub text: String,
    pub usage: Usage,
    pub steps: usize,
    pub summary: Option<String>,
    pub summary_cutoff: Option<i64>,
    pub error: Option<String>,
    pub cancelled: bool,
}

impl TurnOutcome {
    pub fn ok(&self) -> bool {
        self.error.is_none() && !self.cancelled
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
                outcome.summary_cutoff = Some(input.turn_rank - keep as i64);
            }
            None => {
                // Summarizer unavailable: keep the most recent messages rather
                // than dying. History is data, not authority.
                let keep = cfg.keep_after_compaction.max(2).min(messages.len());
                messages = messages.split_off(messages.len() - keep);
                outcome.summary_cutoff = Some(input.turn_rank - keep as i64);
                host.emit(AgentEvent::Notice(
                    "resumo falhou; histórico antigo descartado".into(),
                ));
            }
        }
    }

    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut spent: u64 = 0;
    // What the user saw, kept if the run is cancelled mid-stream.
    let mut live_text = String::new();

    // Routing is decided once per turn: the decision model is asked at most
    // once, and fallback within the chosen chain stays inside that chain.
    let routed = registry.route_turn(&input.meta, &input.prompt);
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
        effort: routed.effort.clone(),
    });
    let targets = routed.chain;

    for step in 0..cfg.max_steps {
        if host.cancelled() {
            outcome.cancelled = true;
            outcome.text = live_text.clone();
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
            reasoning_effort: routed.effort.clone(),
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
                    live_text.push_str(&t);
                    host.emit(AgentEvent::TextDelta(t));
                }
                StreamEvent::ThinkingDelta(t) => {
                    streamed_any = true;
                    host.emit(AgentEvent::ThinkingDelta(t));
                }
            });
            last_provider = target.provider.clone();
            if host.cancelled() {
                outcome.cancelled = true;
                outcome.text = live_text.clone();
                return outcome;
            }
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
                // A cancel requested while streaming is a decision, not a failure.
                if host.cancelled() {
                    outcome.cancelled = true;
                    outcome.text = live_text.clone();
                    return outcome;
                }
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

        if spent > cfg.budget_tokens {
            outcome.error = Some(format!(
                "orçamento de tokens excedido ({spent}/{})",
                cfg.budget_tokens
            ));
            host.emit(AgentEvent::Error(outcome.error.clone().unwrap_or_default()));
            return outcome;
        }

        let calls = completion.tool_calls();
        let text = completion.text();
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
            // The answer arrived after the request and before a cancel was seen:
            // it is still the terminal outcome, distinct from a cancel.
            if host.cancelled() {
                outcome.cancelled = true;
            }
            return outcome;
        }

        // Tool calls are actions. They are classified, maybe approved, then run.
        let mut results: Vec<Block> = Vec::new();
        for (call_id, name, args) in calls {
            let repeat_key = format!("{name}:{}", args);
            let count = seen.entry(repeat_key).or_insert(0);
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
    }

    outcome.error = Some(format!("limite de {} passos atingido", cfg.max_steps));
    host.emit(AgentEvent::Error(outcome.error.clone().unwrap_or_default()));
    outcome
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
    use kai_providers::{
        Completion, DecisionRoute, DecisionRouter, Provider, Registry, RouteTarget, StopReason,
    };
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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

    /// Provedor que registra o `reasoning_effort` recebido em cada chamada.
    #[derive(Clone, Default)]
    struct Recording {
        efforts: Arc<Mutex<Vec<Option<String>>>>,
    }

    impl Provider for Recording {
        fn name(&self) -> &str {
            "rec"
        }
        fn kind(&self) -> &'static str {
            "recording"
        }
        fn chat(
            &self,
            req: &ChatRequest,
            _on_event: &mut dyn FnMut(StreamEvent),
        ) -> Result<Completion, ProviderError> {
            self.efforts
                .lock()
                .unwrap()
                .push(req.reasoning_effort.clone());
            Ok(Completion {
                blocks: vec![Block::text("ok")],
                usage: Usage::default(),
                stop: StopReason::Stop,
            })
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
            turn_rank: 0,
        }
    }

    #[test]
    fn defaults_reforcados() {
        let cfg = AgentConfig::default();
        assert_eq!(cfg.max_steps, 64);
        assert_eq!(cfg.compact_at_tokens, 64_000);
        assert_eq!(cfg.max_tokens_per_call, 8_192);
        assert_eq!(cfg.budget_tokens, 4_000_000);
        assert_eq!(cfg.max_repeats, 3);
        assert_eq!(cfg.keep_after_compaction, 4);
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
    fn routed_effort_is_applied_to_every_chat_request() {
        let rec = Arc::new(Recording::default());
        let mut reg = registry(vec![rec.clone()]);
        reg.router.default_chain = vec![RouteTarget {
            provider: "rec".into(),
            model: "m".into(),
        }];
        reg.decision = DecisionRouter {
            enabled: true,
            routes: vec![DecisionRoute {
                name: "coding".into(),
                chain: vec![RouteTarget {
                    provider: "rec".into(),
                    model: "m".into(),
                }],
                effort: Some("high".into()),
                ..Default::default()
            }],
            efforts: vec!["high".into()],
            ..Default::default()
        };
        let mut host = Host::default();
        let out = run_turn(&AgentConfig::default(), &reg, input("oi"), &mut host);
        assert!(out.ok(), "{out:?}");
        assert_eq!(
            rec.efforts.lock().unwrap().as_slice(),
            [Some("high".into())]
        );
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

    struct CancellingHost {
        flag: Arc<AtomicBool>,
        events: Vec<String>,
    }

    impl TurnHost for CancellingHost {
        fn emit(&mut self, event: AgentEvent) {
            self.events.push(format!("{event:?}"));
        }
        fn approve(&mut self, _action: &ProposedAction, _reason: &str) -> Approval {
            Approval::default()
        }
        fn execute(&mut self, _action: &ProposedAction) -> ToolOutput {
            ToolOutput::ok("nunca")
        }
        fn cancelled(&self) -> bool {
            self.flag.load(Ordering::SeqCst)
        }
    }

    struct CancelsWhileStreaming {
        flag: Arc<AtomicBool>,
    }

    impl Provider for CancelsWhileStreaming {
        fn name(&self) -> &str {
            "slow"
        }
        fn kind(&self) -> &'static str {
            "slow"
        }
        fn chat(
            &self,
            _req: &ChatRequest,
            on_event: &mut dyn FnMut(StreamEvent),
        ) -> Result<Completion, ProviderError> {
            on_event(StreamEvent::TextDelta("parcial".into()));
            self.flag.store(true, Ordering::SeqCst);
            Ok(Completion {
                blocks: vec![Block::text("parcial")],
                usage: Usage {
                    input: 1,
                    output: 1,
                },
                stop: StopReason::Stop,
            })
        }
    }

    #[test]
    fn cancel_seen_after_streaming_is_terminal_not_an_error() {
        let flag = Arc::new(AtomicBool::new(false));
        let p = Arc::new(CancelsWhileStreaming { flag: flag.clone() });
        let mut reg = registry(vec![p]);
        reg.router.default_chain = vec![RouteTarget {
            provider: "slow".into(),
            model: "m".into(),
        }];
        let mut host = CancellingHost {
            flag,
            events: vec![],
        };
        let out = run_turn(&AgentConfig::default(), &reg, input("oi"), &mut host);
        assert!(
            out.cancelled,
            "cancel is a decision, not a provider failure"
        );
        assert!(out.error.is_none(), "{:?}", out.error);
        assert_eq!(out.text, "parcial", "what the user saw is kept");
    }

    #[test]
    fn compaction_reports_the_cutoff_the_next_run_needs() {
        let p = Arc::new(Scripted {
            name: "m".into(),
            responses: Mutex::new(vec![
                Completion {
                    blocks: vec![Block::text("resumo")],
                    usage: Usage::default(),
                    stop: StopReason::Stop,
                },
                Completion {
                    blocks: vec![Block::text("ok")],
                    usage: Usage::default(),
                    stop: StopReason::Stop,
                },
            ]),
        });
        let mut reg = registry(vec![p]);
        reg.router.default_chain = vec![RouteTarget {
            provider: "m".into(),
            model: "m".into(),
        }];
        let cfg = AgentConfig {
            compact_at_tokens: 1,
            keep_after_compaction: 2,
            ..AgentConfig::default()
        };
        let mut i = input("agora");
        i.history = vec![Message::user("a"), Message::user("b")];
        i.turn_rank = 10;
        let mut host = Host::default();
        let out = run_turn(&cfg, &reg, i, &mut host);
        assert!(out.ok(), "{out:?}");
        assert_eq!(out.summary.as_deref(), Some("resumo"));
        assert_eq!(out.summary_cutoff, Some(8), "turn_rank minus kept messages");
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
}
