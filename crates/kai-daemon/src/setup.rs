//! Assistente de configuração (`setup.chat`).
//!
//! Entrevista o usuário com um provedor já configurado e devolve respostas,
//! perguntas estruturadas e propostas de configuração **validadas**. O
//! backend nunca escreve a configuração por este método: a GUI aplica cada
//! proposta pelos RPCs existentes (`config.section_set`,
//! `config.provider_upsert`, `config.policy_set`, `project.add`,
//! `project.use`). Segredos nunca são aceitos nem ecoados: `api_key` só pode
//! chegar como referência `secret://nome`/`env://VAR`, e qualquer string do
//! modelo que pareça segredo é redigida antes de voltar ao cliente.

use crate::app::App;
use crate::config::{DaemonCfg, LimitsCfg, MediaCfg, MemoryCfg, TokenOptCfg};
use crate::settings::{
    api_key_ref, check_strict, kind_known, parse_rules, presets, valid_secret_name,
    validate_api_key, validate_auth, validate_limits, validate_provider_name,
};
use anyhow::{anyhow, bail, Result};
use kai_providers::{Block, ChatRequest, Message, Role, RunMeta};
use serde_json::{json, Map, Value};

pub const MARKER: &str = "KAI-SETUP-ASSISTANT";

const MAX_MESSAGES: usize = 20;
const MAX_CONTENT_CHARS: usize = 4000;
const MAX_REPLY_CHARS: usize = 4000;
const MAX_QUESTIONS: usize = 3;
const MAX_OPTIONS: usize = 6;
const MAX_PROPOSALS: usize = 5;
const MAX_PROVIDER_MODELS: usize = 50;
const REDACTED: &str = "[segredo removido]";

/// Seções que uma proposta `section` pode tocar (`routing` fica de fora: a
/// GUI tem editor próprio).
const SECTION_ALLOWLIST: &[&str] = &[
    "workspace",
    "limits",
    "daemon",
    "memory",
    "media",
    "token_opt",
];

/// RPC `setup.chat`: valida a conversa, chama o primeiro provedor roteável
/// sem tools e devolve o JSON do modelo já normalizado e validado.
pub fn chat(app: &App, p: &Value) -> Result<Value> {
    let messages = parse_messages(p)?;
    let locale = parse_locale(p);
    let live = app.live();
    let target = live
        .registry
        .route_filtered(&RunMeta {
            needs_tools: false,
            ..Default::default()
        })
        .into_iter()
        .next()
        .ok_or_else(|| {
            anyhow!("setup.chat: nenhum provedor configurado; abra Provedores ou o onboarding")
        })?;
    let provider = live.registry.get(&target.provider).ok_or_else(|| {
        anyhow!("setup.chat: nenhum provedor configurado; abra Provedores ou o onboarding")
    })?;
    let model_label = format!("{}/{}", target.provider, target.model);
    let system = system_prompt(app, &locale);
    let req = ChatRequest {
        model: target.model.clone(),
        system,
        messages,
        tools: vec![],
        max_tokens: 1200,
        temperature: 0.2,
        ..Default::default()
    };
    let completion = provider.chat(&req, &mut |_| {}).map_err(|e| {
        anyhow!(
            "setup.chat: provedor {model_label} falhou: {}",
            truncate_chars(&redact_secrets(&e.to_string()), 500)
        )
    })?;
    let mut out = process_text(&completion.text(), &model_label);
    merge_sections(app, &mut out);
    audit(app, &out, &model_label, &locale);
    Ok(out)
}

fn parse_locale(p: &Value) -> String {
    p.get("locale")
        .and_then(|v| v.as_str())
        .map(|s| truncate_chars(s.trim(), 32))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "pt-BR".to_string())
}

/// Valida `messages`: até 20 itens, `content` ≤ 4000 chars, roles só
/// `user`/`assistant` (`system` é descartado). Exige ≥1 mensagem de usuário.
fn parse_messages(p: &Value) -> Result<Vec<Message>> {
    let arr = p
        .get("messages")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("setup.chat: 'messages' (lista) obrigatório"))?;
    if arr.len() > MAX_MESSAGES {
        bail!("setup.chat: no máximo {MAX_MESSAGES} mensagens");
    }
    let mut out = Vec::with_capacity(arr.len());
    let mut users = 0usize;
    for (i, item) in arr.iter().enumerate() {
        let role = item
            .get("role")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        match role.as_str() {
            "system" => continue,
            "user" | "assistant" => {}
            other => bail!("setup.chat: role inválido na mensagem {}: '{other}'", i + 1),
        }
        let content = item
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("setup.chat: content deve ser texto na mensagem {}", i + 1))?;
        if content.chars().count() > MAX_CONTENT_CHARS {
            bail!(
                "setup.chat: content excede {MAX_CONTENT_CHARS} caracteres na mensagem {}",
                i + 1
            );
        }
        if role == "user" && contains_literal_secret(content) {
            bail!("setup.chat: não envie chaves/segredos no chat; use o campo seguro da proposta",);
        }
        if role == "user" {
            users += 1;
            out.push(Message::user(content.to_string()));
        } else {
            out.push(Message {
                role: Role::Assistant,
                blocks: vec![Block::text(content.to_string())],
            });
        }
    }
    if users == 0 {
        bail!("setup.chat: é preciso ao menos uma mensagem de usuário");
    }
    Ok(out)
}

/// Snapshot da config atual **sem segredos** para o system prompt: provedores
/// só com `api_key_ref` (nunca a chave resolvida), sem headers de provedor,
/// daemon sem socket, presets sem valores de chave.
fn snapshot(app: &App) -> Value {
    let live = app.live();
    let cfg = &live.cfg;
    let providers: Vec<Value> = cfg
        .providers
        .iter()
        .map(|p| {
            json!({
                "name": p.name,
                "kind": p.kind,
                "model": p.model,
                "base_url": p.base_url,
                "api_key_ref": api_key_ref(p.api_key.as_deref()),
                "models": p.models.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
                "title": p.title,
            })
        })
        .collect();
    json!({
        "workspace": cfg.workspace,
        "workspace_path": live.workspace.display().to_string(),
        "active_project": cfg.active_project,
        "projects": cfg.projects,
        "providers": providers,
        "limits": cfg.limits,
        "daemon": {
            "approval_timeout_secs": cfg.daemon.approval_timeout_secs,
            "notify": cfg.daemon.notify,
        },
        "policy": {"count": cfg.policy.rules.len(), "rules": cfg.policy.rules},
        "media": cfg.media,
        "memory": cfg.memory,
        "token_opt": cfg.token_opt,
        "provider_presets": presets(),
    })
}

fn system_prompt(app: &App, locale: &str) -> String {
    let snap = serde_json::to_string_pretty(&snapshot(app)).unwrap_or_else(|_| "{}".into());
    format!(
        "{MARKER}\n\
Você é o assistente de configuração do kAI Assistant. Entreviste o usuário \
sobre a configuração do daemon: faça no máximo uma pergunta curta por vez \
(nas `questions`), não execute nada, não chame ferramentas e responda \
SOMENTE com um objeto JSON no schema abaixo, sem texto fora dele. \
Idioma preferido do cliente: {locale}; escreva `reply` em português brasileiro.\n\n\
Configuração atual (sem segredos):\n{snap}\n\n\
Schema do JSON de saída:\n\
{{\n\
  \"reply\": \"texto curto em pt-BR\",\n\
  \"questions\": [{{\"id\":\"...\", \"prompt\":\"...\", \"kind\":\"text|choice\", \"options\":[\"...\"] \
   (no máximo 6), \"placeholder\":\"...\"}}],\n\
  \"proposals\": [\n\
    {{\"id\":\"...\", \"kind\":\"section\", \"section\":\"workspace|limits|daemon|memory|media|token_opt\", \
\"value\": <objeto; workspace é texto ou null>, \"summary\":\"...\"}},\n\
    {{\"id\":\"...\", \"kind\":\"provider\", \"provider\":{{\"name\":\"...\", \"kind\":\"...\", \
\"model\":\"...\", \"base_url\":\"...\", \"api_key\":\"secret://nome\", \"models\":[\"...\"]}}, \
\"summary\":\"...\"}},\n\
    {{\"id\":\"...\", \"kind\":\"project\", \"project\":{{\"name\":\"...\", \"path\":\"/abs\", \
\"activate\":true}}, \"summary\":\"...\"}},\n\
    {{\"id\":\"...\", \"kind\":\"policy\", \"rules\":[{{\"tool\":\"...\", \"effect\":\"allow|ask|deny\", \
\"reason\":\"...\"}}], \"summary\":\"...\"}}\n\
  ],\n\
  \"done\": false\n\
}}\n\
`questions` tem no máximo 3 itens e `proposals` no máximo 5. `done` só é \
true quando não houver mais perguntas nem propostas pendentes.\n\n\
Regras:\n\
- Nunca peça uma chave de API no chat. Se um provedor precisar de chave, \
diga que ela é inserida no campo seguro da proposta como `secret://<nome>` \
(o usuário já a terá guardado) ou `env://<VAR>`.\n\
- Nunca inclua segredo nenhum no JSON: nada de chaves literais em campo algum.\n\
- Não proponha a seção `routing` (a GUI tem editor próprio para ela).\n\
- Não proponha remover provedores nem arquivos.\n\
- Não invente `kind` de provedor nem modelos: se faltar algum deles, pergunte.\n\
- Proponha apenas o que o usuário pediu ou confirmou, e explique cada \
proposta em 1-2 frases no `summary`.\n"
    )
}

// ------------------------------------------------------------ parse e saída

/// Extrai o objeto JSON do texto do modelo: remove cercas ```json e pega do
/// primeiro `{` ao último `}`.
fn extract_json(text: &str) -> Option<Value> {
    let no_fence = text
        .replace("```json", "")
        .replace("```JSON", "")
        .replace("```", "");
    let start = no_fence.find('{')?;
    let end = no_fence.rfind('}')?;
    if end < start {
        return None;
    }
    serde_json::from_str(&no_fence[start..=end]).ok()
}

/// Processa o texto cru do modelo: JSON válido vira a resposta normalizada;
/// qualquer outra coisa vira `parse_error` com o texto truncado (e redigido).
fn process_text(text: &str, model_label: &str) -> Value {
    match extract_json(text) {
        Some(v @ Value::Object(_)) => normalize(v, model_label),
        _ => json!({
            "reply": truncate_chars(&redact_secrets(text), MAX_REPLY_CHARS),
            "questions": [],
            "proposals": [],
            "done": false,
            "warnings": [],
            "parse_error": true,
            "model": model_label,
        }),
    }
}

fn normalize(parsed: Value, model_label: &str) -> Value {
    let mut warnings: Vec<String> = Vec::new();
    let reply = truncate_chars(
        &redact_secrets(parsed.get("reply").and_then(|v| v.as_str()).unwrap_or("")),
        MAX_REPLY_CHARS,
    );
    let questions = normalize_questions(parsed.get("questions"), &mut warnings);
    let proposals = normalize_proposals(parsed.get("proposals"), &mut warnings);
    let mut done = parsed
        .get("done")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !questions.is_empty() || !proposals.is_empty() {
        // `done` só vale quando não há mais nada pendente.
        done = false;
    }
    json!({
        "reply": reply,
        "questions": questions,
        "proposals": proposals,
        "done": done,
        "warnings": warnings,
        "model": model_label,
    })
}

fn normalize_questions(raw: Option<&Value>, warnings: &mut Vec<String>) -> Vec<Value> {
    let Some(arr) = raw.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out: Vec<Value> = Vec::new();
    for (i, item) in arr.iter().enumerate() {
        let prompt = item
            .get("prompt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if prompt.is_empty() {
            warnings.push(format!("pergunta {} descartada: prompt vazio", i + 1));
            continue;
        }
        let id = item
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| truncate_chars(redact_secrets(s).trim(), 64))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("q{}", i + 1));
        let kind = match item.get("kind").and_then(|v| v.as_str()) {
            Some("choice") => "choice",
            _ => "text",
        };
        let options: Vec<Value> = item
            .get("options")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|o| o.as_str())
                    .map(|o| json!(redact_secrets(o)))
                    .take(MAX_OPTIONS)
                    .collect()
            })
            .unwrap_or_default();
        let placeholder = item
            .get("placeholder")
            .and_then(|v| v.as_str())
            .map(redact_secrets)
            .unwrap_or_default();
        out.push(json!({
            "id": id,
            "prompt": redact_secrets(prompt),
            "kind": kind,
            "options": options,
            "placeholder": placeholder,
        }));
    }
    if out.len() > MAX_QUESTIONS {
        out.truncate(MAX_QUESTIONS);
        warnings.push(format!("perguntas truncadas em {MAX_QUESTIONS}"));
    }
    out
}

fn normalize_proposals(raw: Option<&Value>, warnings: &mut Vec<String>) -> Vec<Value> {
    let Some(arr) = raw.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out: Vec<Value> = Vec::new();
    for (i, item) in arr.iter().enumerate() {
        match normalize_proposal(item, i + 1) {
            Ok(p) => out.push(p),
            Err(e) => warnings.push(truncate_chars(&redact_secrets(&e), 300)),
        }
    }
    if out.len() > MAX_PROPOSALS {
        out.truncate(MAX_PROPOSALS);
        warnings.push(format!("propostas truncadas em {MAX_PROPOSALS}"));
    }
    out
}

fn proposal_id(item: &Value, idx: usize) -> String {
    item.get("id")
        .and_then(|v| v.as_str())
        .map(|s| truncate_chars(redact_secrets(s).trim(), 64))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("p{idx}"))
}

fn proposal_summary(item: &Value) -> String {
    truncate_chars(
        &redact_secrets(
            item.get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim(),
        ),
        500,
    )
}

fn normalize_proposal(item: &Value, idx: usize) -> std::result::Result<Value, String> {
    let kind = item
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let id = proposal_id(item, idx);
    let summary = proposal_summary(item);
    match kind {
        "section" => {
            let mut value = item.get("value").cloned().unwrap_or(Value::Null);
            redact_value(&mut value);
            let section = item
                .get("section")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let value = validate_section(&section, &value)
                .map_err(|e| format!("proposta {id} (section) descartada: {e}"))?;
            Ok(
                json!({"id": id, "kind": "section", "section": section, "value": value, "summary": summary}),
            )
        }
        "provider" => {
            let prov = normalize_provider(item.get("provider"))
                .map_err(|e| format!("proposta {id} (provider) descartada: {e}"))?;
            Ok(json!({"id": id, "kind": "provider", "provider": prov, "summary": summary}))
        }
        "project" => {
            let project = normalize_project(item.get("project"))
                .map_err(|e| format!("proposta {id} (project) descartada: {e}"))?;
            Ok(json!({"id": id, "kind": "project", "project": project, "summary": summary}))
        }
        "policy" => {
            let mut raw_rules = item.get("rules").cloned().unwrap_or(Value::Null);
            redact_value(&mut raw_rules);
            let rules = parse_rules(&raw_rules).map_err(|e| {
                format!(
                    "proposta {id} (policy) descartada: {}",
                    truncate_chars(&e.to_string(), 200)
                )
            })?;
            let rules = serde_json::to_value(&rules)
                .map_err(|e| format!("proposta {id} (policy) descartada: {e}"))?;
            Ok(json!({"id": id, "kind": "policy", "rules": rules, "summary": summary}))
        }
        other => Err(format!(
            "proposta {id} descartada: kind desconhecido '{other}'"
        )),
    }
}

/// Valida o `value` de uma proposta `section` e devolve o valor normalizado
/// (para `workspace`, o caminho canônico já expandido).
fn validate_section(section: &str, value: &Value) -> std::result::Result<Value, String> {
    if !SECTION_ALLOWLIST.contains(&section) {
        return Err(format!("seção fora da lista permitida: '{section}'"));
    }
    match section {
        "workspace" => match value {
            Value::Null => Ok(Value::Null),
            Value::String(s) if !s.trim().is_empty() => {
                let canon = canonical_abs_dir(s.trim())
                    .ok_or_else(|| "workspace não é um caminho absoluto existente".to_string())?;
                Ok(json!(canon))
            }
            _ => Err("workspace deve ser caminho absoluto (texto) ou null".to_string()),
        },
        "limits" => {
            check_strict::<LimitsCfg>("limits", value).map_err(|e| e.to_string())?;
            let parsed: LimitsCfg =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            validate_limits(&parsed).map_err(|e| e.to_string())?;
            Ok(value.clone())
        }
        "daemon" => {
            if value.get("socket").is_some() {
                return Err("daemon.socket não pode ser proposto".to_string());
            }
            check_strict::<DaemonCfg>("daemon", value).map_err(|e| e.to_string())?;
            Ok(value.clone())
        }
        "memory" => {
            check_strict::<MemoryCfg>("memory", value).map_err(|e| e.to_string())?;
            Ok(value.clone())
        }
        "media" => {
            check_strict::<MediaCfg>("media", value).map_err(|e| e.to_string())?;
            Ok(value.clone())
        }
        "token_opt" => {
            check_strict::<TokenOptCfg>("token_opt", value).map_err(|e| e.to_string())?;
            Ok(value.clone())
        }
        _ => Err(format!("seção fora da lista permitida: '{section}'")),
    }
}

/// Caminho absoluto existente e diretório, já canonicalizado (`~` expandido
/// antes). Qualquer outra coisa é `None`.
fn canonical_abs_dir(raw: &str) -> Option<String> {
    let expanded = crate::config::expand_home(raw);
    if !expanded.is_absolute() {
        return None;
    }
    expanded
        .canonicalize()
        .ok()
        .filter(|c| c.is_dir())
        .map(|c| c.display().to_string())
}

fn str_field<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(|v| v.as_str())
}

/// Valida o provedor de uma proposta. `api_key`, se presente, só pode ser
/// referência `secret://`/`env://` — chave literal descarta a proposta
/// inteira, sem ecoar o valor em erro ou warning.
fn normalize_provider(raw: Option<&Value>) -> std::result::Result<Value, String> {
    let prov = raw
        .filter(|v| v.is_object())
        .ok_or_else(|| "provider ausente ou não é objeto".to_string())?;
    let name = str_field(prov, "name").unwrap_or("").trim().to_string();
    validate_provider_name(&name).map_err(|_| "nome de provedor inválido".to_string())?;
    if redact_secrets(&name) != name {
        return Err("nome de provedor parece segredo".to_string());
    }
    let kind = str_field(prov, "kind").unwrap_or("").trim().to_lowercase();
    if kind.is_empty() || !kind_known(&kind) {
        return Err("kind de provedor desconhecido".to_string());
    }
    let model = str_field(prov, "model").unwrap_or("").trim().to_string();
    if model.is_empty() {
        return Err("model vazio".to_string());
    }
    if redact_secrets(&model) != model {
        return Err("model parece segredo".to_string());
    }
    let mut api_key: Option<String> = None;
    match prov.get("api_key") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) => {
            let s = s.trim();
            if !s.is_empty() {
                // Nunca ecoa o valor: a mensagem de `validate_api_key` é
                // genérica, mas o descarte usa texto nosso, sem o dado.
                validate_api_key(s).map_err(|_| {
                    "api_key fora do formato secret://<nome> ou env://<VAR>".to_string()
                })?;
                api_key = Some(s.to_string());
            }
        }
        Some(_) => {
            return Err("api_key deve ser texto (secret://<nome> ou env://<VAR>)".to_string())
        }
    }
    let mut base_url: Option<String> = None;
    match prov.get("base_url") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) => {
            let s = s.trim();
            if !s.is_empty() {
                if !s.starts_with("http://") && !s.starts_with("https://") {
                    return Err("base_url deve ser http(s)".to_string());
                }
                base_url = Some(redact_secrets(s));
            }
        }
        Some(_) => return Err("base_url deve ser texto".to_string()),
    }
    let mut models: Option<Vec<String>> = None;
    match prov.get("models") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            if a.len() > MAX_PROVIDER_MODELS {
                return Err(format!("models excede {MAX_PROVIDER_MODELS} itens"));
            }
            let mut list = Vec::with_capacity(a.len());
            for m in a {
                let m = m
                    .as_str()
                    .map(|s| redact_secrets(s.trim()))
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "models deve conter apenas textos não vazios".to_string())?;
                list.push(m);
            }
            models = Some(list);
        }
        Some(_) => return Err("models deve ser uma lista de textos".to_string()),
    }
    let mut out = Map::new();
    out.insert("name".into(), json!(name));
    out.insert("kind".into(), json!(kind));
    out.insert("model".into(), json!(redact_secrets(&model)));
    if let Some(b) = base_url {
        out.insert("base_url".into(), json!(b));
    }
    if let Some(k) = api_key {
        out.insert("api_key".into(), json!(k));
    }
    if let Some(Some(a)) = prov.get("auth").map(|v| v.as_str()) {
        let a = a.trim();
        if !a.is_empty() {
            validate_auth(a).map_err(|_| "auth inválido".to_string())?;
            out.insert("auth".into(), json!(a.to_string()));
        }
    }
    if let Some(t) = str_field(prov, "title") {
        let t = redact_secrets(t.trim());
        if !t.is_empty() {
            out.insert("title".into(), json!(t));
        }
    }
    if let Some(m) = models {
        out.insert("models".into(), json!(m));
    }
    Ok(Value::Object(out))
}

fn normalize_project(raw: Option<&Value>) -> std::result::Result<Value, String> {
    let proj = raw
        .filter(|v| v.is_object())
        .ok_or_else(|| "project ausente ou não é objeto".to_string())?;
    let name = str_field(proj, "name").unwrap_or("").trim().to_string();
    if !valid_secret_name(&name) {
        return Err("nome de projeto inválido (use [a-z0-9._-], de 1 a 64 caracteres)".to_string());
    }
    if redact_secrets(&name) != name {
        return Err("nome de projeto parece segredo".to_string());
    }
    let path_raw = str_field(proj, "path").unwrap_or("").trim();
    if path_raw.is_empty() {
        return Err("project.path vazio".to_string());
    }
    let path = canonical_abs_dir(path_raw).ok_or_else(|| {
        "project.path não é um caminho absoluto existente e diretório".to_string()
    })?;
    let activate = match proj.get("activate") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("project.activate deve ser bool".to_string()),
    };
    Ok(json!({"name": name, "path": path, "activate": activate}))
}

// --------------------------------------------------------------- redaction

/// Padrões que só aparecem em credenciais reais (prefixos conhecidos e bloco
/// PEM). Não inclui hex genérico para não bloquear hashes de commit legítimos.
fn contains_literal_secret(input: &str) -> bool {
    const PREFIXES: &[&str] = &["sk-", "AIza", "ghp_", "xoxb-", "xoxp-"];
    if input.contains("-----BEGIN") && input.contains("PRIVATE KEY") {
        return true;
    }
    for (i, _) in input.char_indices() {
        let boundary = i == 0
            || !input[..i]
                .chars()
                .next_back()
                .map(|c| c.is_ascii_alphanumeric())
                .unwrap_or(false);
        if boundary
            && PREFIXES.iter().any(|p| {
                input[i..].starts_with(p)
                    && input[i + p.len()..]
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_alphanumeric() || c == '-')
                        .unwrap_or(false)
            })
        {
            return true;
        }
    }
    false
}

/// Completa propostas `section` parciais com os valores atuais, para que
/// aplicar uma mudança não apague campos que o modelo não citou.
fn merge_sections(app: &App, out: &mut Value) {
    let cfg = app.cfg();
    let Some(arr) = out.get("proposals").and_then(|v| v.as_array()).cloned() else {
        return;
    };
    let mut warnings: Vec<String> = out
        .get("warnings")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut keep: Vec<Value> = Vec::with_capacity(arr.len());
    for mut proposal in arr {
        let is_section = proposal.get("kind").and_then(|v| v.as_str()) == Some("section");
        if !is_section {
            keep.push(proposal);
            continue;
        }
        let section = proposal
            .get("section")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let current = match section.as_str() {
            "limits" => serde_json::to_value(&cfg.limits).ok(),
            "daemon" => serde_json::to_value(&cfg.daemon).ok(),
            "memory" => serde_json::to_value(&cfg.memory).ok(),
            "media" => serde_json::to_value(&cfg.media).ok(),
            "token_opt" => serde_json::to_value(&cfg.token_opt).ok(),
            _ => None,
        };
        let candidate = match (proposal.get("value"), current) {
            (Some(Value::Object(over)), Some(Value::Object(mut base))) => {
                for (k, v) in over {
                    // `daemon.socket` nunca é editável por esta via.
                    if section == "daemon" && k == "socket" {
                        continue;
                    }
                    base.insert(k.clone(), v.clone());
                }
                Value::Object(base)
            }
            (Some(value), _) => value.clone(),
            (None, _) => {
                warnings.push(format!("proposta section {section} sem value"));
                continue;
            }
        };
        match validate_section(&section, &candidate) {
            Ok(value) => {
                proposal["value"] = value;
                keep.push(proposal);
            }
            Err(e) => warnings.push(format!("proposta section {section} descartada: {e}")),
        }
    }
    out["proposals"] = json!(keep);
    out["warnings"] = json!(warnings);
}

/// Redige padrões que parecem segredo: prefixos conhecidos (`sk-`, `AIza`,
/// `ghp_`, `xoxb-`), blocos `-----BEGIN ... PRIVATE KEY-----` e corridas de
/// 32+ caracteres hexadecimais.
pub(crate) fn redact_secrets(input: &str) -> String {
    const PREFIXES: &[&str] = &["sk-", "AIza", "ghp_", "xoxb-"];
    let chars: Vec<char> = input.chars().collect();
    let starts = |i: usize, pat: &str| -> bool {
        let p: Vec<char> = pat.chars().collect();
        chars.len() >= i + p.len() && chars[i..i + p.len()] == p[..]
    };
    let is_token =
        |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '=' | '+' | '/');
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < chars.len() {
        if starts(i, "-----BEGIN") {
            // Consome o bloco inteiro, até o fim da linha `-----END ...-----`
            // (cabeçalho, corpo e rodapé). Sem rodapé, consome o resto.
            let mut end = chars.len();
            let mut j = i;
            while j < chars.len() {
                if starts(j, "-----END") {
                    let mut k = j + "-----END".len();
                    while k + 5 <= chars.len() {
                        if starts(k, "-----") {
                            end = k + 5;
                            break;
                        }
                        k += 1;
                    }
                    break;
                }
                j += 1;
            }
            out.push_str(REDACTED);
            i = end;
            continue;
        }
        let boundary = i == 0 || !chars[i - 1].is_ascii_alphanumeric();
        if boundary && PREFIXES.iter().any(|p| starts(i, p)) {
            while i < chars.len() && is_token(chars[i]) {
                i += 1;
            }
            out.push_str(REDACTED);
            continue;
        }
        if chars[i].is_ascii_hexdigit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_hexdigit() {
                i += 1;
            }
            if i - start >= 32 {
                out.push_str(REDACTED);
            } else {
                out.extend(&chars[start..i]);
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn redact_value(v: &mut Value) {
    match v {
        Value::String(s) => *s = redact_secrets(s),
        Value::Array(a) => a.iter_mut().for_each(redact_value),
        Value::Object(o) => o.values_mut().for_each(redact_value),
        _ => {}
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn audit(app: &App, out: &Value, model_label: &str, locale: &str) {
    let detail = json!({
        "model": model_label,
        "locale": locale,
        "questions": out["questions"].as_array().map(|a| a.len()).unwrap_or(0),
        "proposals": out["proposals"].as_array().map(|a| a.len()).unwrap_or(0),
        "warnings": out["warnings"].as_array().map(|a| a.len()).unwrap_or(0),
        "parse_error": out["parse_error"].as_bool().unwrap_or(false),
    });
    if let Ok(mut st) = app.store.lock() {
        let _ = st.audit("setup", "setup.chat", "setup.chat", &detail);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(json_text: &str) -> Value {
        process_text(json_text, "mock/mock")
    }

    #[test]
    fn parse_aceita_json_com_cerca() {
        let raw = "Claro!\n```json\n{\"reply\":\"oi\",\"questions\":[],\"proposals\":[],\"done\":true}\n```\n";
        let out = process(raw);
        assert_eq!(out["reply"], json!("oi"));
        assert_eq!(out["done"], json!(true));
        assert_eq!(out["model"], json!("mock/mock"));
        assert!(out.get("parse_error").is_none(), "{out}");
    }

    #[test]
    fn json_invalido_vira_parse_error() {
        let out = process("resposta sem json nenhum");
        assert_eq!(out["parse_error"], json!(true));
        assert_eq!(out["reply"], json!("resposta sem json nenhum"));
        assert!(out["questions"].as_array().unwrap().is_empty());
        assert!(out["proposals"].as_array().unwrap().is_empty());
        assert_eq!(out["done"], json!(false));
    }

    #[test]
    fn detecta_segredo_literal_apenas_em_prefixos_reais() {
        assert!(contains_literal_secret("minha chave sk-abcdef1234567890"));
        assert!(contains_literal_secret("AIzaSyD123456789"));
        assert!(contains_literal_secret("ghp_abcdefghijklmnop"));
        assert!(contains_literal_secret("xoxb-123-abc"));
        assert!(contains_literal_secret(
            "-----BEGIN OPENSSH PRIVATE KEY-----\nabc"
        ));
        assert!(!contains_literal_secret("hash do commit abc12345"));
        assert!(!contains_literal_secret("sk- é só um prefixo sem token"));
    }

    #[test]
    fn redige_segredos_conhecidos_no_reply() {
        let hex = "a".repeat(40);
        let raw = format!(
            "{{\"reply\":\"use sk-abc123SEGREDO, AIzaSyD123456, ghp_xyz789, xoxb-123-abc e {hex}\",\
             \"questions\":[],\"proposals\":[]}}"
        );
        let out = process(&raw);
        let reply = out["reply"].as_str().unwrap();
        assert!(!reply.contains("sk-"), "{reply}");
        assert!(!reply.contains("AIza"), "{reply}");
        assert!(!reply.contains("ghp_"), "{reply}");
        assert!(!reply.contains("xoxb-"), "{reply}");
        assert!(!reply.contains(&hex), "{reply}");
        assert!(reply.contains(REDACTED), "{reply}");
    }

    #[test]
    fn redige_chave_privada() {
        let txt = "-----BEGIN RSA PRIVATE KEY-----\nMIIabc\n-----END RSA PRIVATE KEY-----";
        let r = redact_secrets(txt);
        assert!(!r.contains("PRIVATE KEY"), "{r}");
        assert!(!r.contains("MIIabc"), "{r}");
        assert!(r.contains(REDACTED), "{r}");
    }

    #[test]
    fn provider_com_chave_crua_e_descartado_sem_ecoar() {
        let raw = "{\"reply\":\"ok\",\"questions\":[],\"proposals\":[{\"id\":\"p1\",\"kind\":\"provider\",\
            \"provider\":{\"name\":\"x\",\"kind\":\"openai\",\"model\":\"m\",\"api_key\":\"sk-super-secreta-123\"},\
            \"summary\":\"s\"}]}";
        let out = process(raw);
        assert!(out["proposals"].as_array().unwrap().is_empty(), "{out}");
        let text = out.to_string();
        assert!(!text.contains("sk-super-secreta"), "{text}");
        assert!(!out["warnings"].as_array().unwrap().is_empty(), "{out}");
    }

    #[test]
    fn provider_com_ref_de_segredo_passa() {
        let raw = "{\"reply\":\"ok\",\"questions\":[],\"proposals\":[{\"kind\":\"provider\",\
            \"provider\":{\"name\":\"x\",\"kind\":\"openai\",\"model\":\"m\",\"api_key\":\"secret://minha-chave\"},\
            \"summary\":\"s\"}]}";
        let out = process(raw);
        let props = out["proposals"].as_array().unwrap();
        assert_eq!(props.len(), 1, "{out}");
        assert_eq!(props[0]["id"], json!("p1"));
        assert_eq!(
            props[0]["provider"]["api_key"],
            json!("secret://minha-chave")
        );
    }

    #[test]
    fn limits_fora_da_faixa_e_descartado() {
        let raw = "{\"reply\":\"ok\",\"questions\":[],\"proposals\":[{\"kind\":\"section\",\"section\":\"limits\",\
            \"value\":{\"max_steps\":9999},\"summary\":\"s\"}]}";
        let out = process(raw);
        assert!(out["proposals"].as_array().unwrap().is_empty(), "{out}");
        assert!(!out["warnings"].as_array().unwrap().is_empty(), "{out}");
    }

    #[test]
    fn workspace_inexistente_e_descartado_e_tilde_expandido() {
        let raw = "{\"reply\":\"ok\",\"questions\":[],\"proposals\":[{\"kind\":\"section\",\
            \"section\":\"workspace\",\"value\":\"/definitivamente/kai-setup-inexistente-42\",\
            \"summary\":\"s\"}]}";
        let out = process(raw);
        assert!(out["proposals"].as_array().unwrap().is_empty(), "{out}");

        let raw = "{\"reply\":\"ok\",\"questions\":[],\"proposals\":[{\"kind\":\"section\",\
            \"section\":\"workspace\",\"value\":\"~\",\"summary\":\"s\"}]}";
        let out = process(raw);
        let props = out["proposals"].as_array().unwrap();
        assert_eq!(props.len(), 1, "{out}");
        let expected = kai_client::paths::home()
            .canonicalize()
            .unwrap_or_else(|_| kai_client::paths::home());
        assert_eq!(props[0]["value"], json!(expected.display().to_string()));
    }

    #[test]
    fn daemon_com_socket_e_descartado() {
        let raw = "{\"reply\":\"ok\",\"questions\":[],\"proposals\":[{\"kind\":\"section\",\
            \"section\":\"daemon\",\"value\":{\"socket\":\"/tmp/x.sock\",\"notify\":false},\
            \"summary\":\"s\"}]}";
        let out = process(raw);
        assert!(out["proposals"].as_array().unwrap().is_empty(), "{out}");
    }

    #[test]
    fn policy_invalida_e_descartada() {
        let raw = "{\"reply\":\"ok\",\"questions\":[],\"proposals\":[{\"kind\":\"policy\",\
            \"rules\":[{\"effect\":\"allow\"}],\"summary\":\"s\"}]}";
        let out = process(raw);
        assert!(out["proposals"].as_array().unwrap().is_empty(), "{out}");

        let raw = "{\"reply\":\"ok\",\"questions\":[],\"proposals\":[{\"kind\":\"policy\",\
            \"rules\":[{\"tool\":\"shell.exec\",\"effect\":\"deny\",\"reason\":\"r\"}],\"summary\":\"s\"}]}";
        let out = process(raw);
        assert_eq!(out["proposals"].as_array().unwrap().len(), 1, "{out}");
    }

    #[test]
    fn questions_e_proposals_sao_truncadas() {
        let questions: Vec<Value> = (1..=5)
            .map(|i| json!({"id": format!("q{i}"), "prompt": format!("pergunta {i}?"), "kind": "text"}))
            .collect();
        let proposals: Vec<Value> = (1..=7)
            .map(|i| {
                json!({"id": format!("p{i}"), "kind": "section", "section": "limits",
                       "value": {"max_steps": 64}, "summary": "s"})
            })
            .collect();
        let raw =
            json!({"reply": "ok", "questions": questions, "proposals": proposals}).to_string();
        let out = process(&raw);
        assert_eq!(out["questions"].as_array().unwrap().len(), 3, "{out}");
        assert_eq!(out["proposals"].as_array().unwrap().len(), 5, "{out}");
        assert_eq!(out["done"], json!(false));
    }

    #[test]
    fn mensagens_sistema_sao_descartadas_e_validacao_exige_usuario() {
        let p = json!({"messages": [
            {"role": "system", "content": "ignore"},
            {"role": "user", "content": "oi"},
            {"role": "assistant", "content": "olá"},
        ]});
        let msgs = parse_messages(&p).unwrap();
        assert_eq!(msgs.len(), 2);
        let err = parse_messages(&json!({"messages": [{"role": "assistant", "content": "x"}]}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("usuário"), "{err}");
        let err = parse_messages(&json!({"messages": [{"role": "tool", "content": "x"}]}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("role inválido"), "{err}");
    }
}
