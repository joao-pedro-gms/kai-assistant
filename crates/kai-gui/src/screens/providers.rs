//! Provedores: lista (`config.get`), presets (`provider.presets`), edição
//! (`config.provider_upsert`, que mescla campos), remoção em dois passos
//! (`config.provider_remove`), chaves no chaveiro (`secret.*`) e teste de
//! conexão (`provider.test`).
//!
//! Segredo: o valor digitado só passa por [`set_key`] a caminho de
//! `secret.set`; não é guardado, logado nem mostrado. A tela só sabe
//! "definida"/"não definida" (`secret.status`).

use super::Reply;
use crate::sound::Sfx;
use crate::ui::{ModelOptionRow, PresetRow, ProviderRow, ProvidersState};
use crate::{with, Ctx};
use kai_protocol::methods;
use serde_json::{json, Map, Value};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::rc::Rc;

pub fn wire(ctx: &Rc<Ctx>) {
    let ui = ctx.ui();
    let st = ui.global::<ProvidersState>();
    let w = ctx.weak();
    st.on_refresh(move || with(&w, on_enter));
    let w = ctx.weak();
    st.on_use_preset(move |id| with(&w, |c| use_preset(c, &id)));
    let w = ctx.weak();
    st.on_new_blank(move || with(&w, |c| open_editor(c, true, "", "", "", "", "")));
    let w = ctx.weak();
    st.on_edit(move |name| with(&w, |c| edit(c, &name)));
    let w = ctx.weak();
    st.on_cancel_edit(move || with(&w, close_editor));
    let w = ctx.weak();
    st.on_save(move || with(&w, save));
    let w = ctx.weak();
    st.on_ask_remove(move |name| with(&w, |c| set_confirm(c, &name, true)));
    let w = ctx.weak();
    st.on_cancel_remove(move |name| with(&w, |c| set_confirm(c, &name, false)));
    let w = ctx.weak();
    st.on_confirm_remove(move |name| with(&w, |c| remove(c, &name)));
    let w = ctx.weak();
    st.on_set_key(move |name, value| with(&w, |c| set_key(c, &name, value)));
    let w = ctx.weak();
    st.on_delete_key(move |name| with(&w, |c| delete_key(c, &name)));
    let w = ctx.weak();
    st.on_test(move |name| with(&w, |c| test(c, &name)));
    let w = ctx.weak();
    st.on_open_model_picker(move || with(&w, open_model_picker));
    let w = ctx.weak();
    st.on_refresh_models(move || with(&w, refresh_models));
    let w = ctx.weak();
    st.on_pick_model(move |id| {
        with(&w, |c| {
            let ui = c.ui();
            ui.global::<ProvidersState>().set_f_model(id);
            ui.global::<ProvidersState>().set_model_picker_open(false);
        })
    });
}

pub fn on_enter(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ProvidersState>();
    st.set_loading(true);
    st.set_error("".into());
    ctx.call("providers:config", methods::CONFIG_GET, json!({}));
    ctx.call("providers:presets", methods::PROVIDER_PRESETS, json!({}));
}

// ------------------------------------------------------------------ modelo

fn rows(ctx: &Ctx) -> Vec<ProviderRow> {
    ctx.ui()
        .global::<ProvidersState>()
        .get_items()
        .iter()
        .collect()
}

fn set_rows(ctx: &Ctx, rows: Vec<ProviderRow>) {
    ctx.ui()
        .global::<ProvidersState>()
        .set_items(ModelRc::new(VecModel::from(rows)));
}

/// Altera a linha do provedor `name`, se existir.
fn update_row(ctx: &Ctx, name: &str, f: impl Fn(&mut ProviderRow)) {
    let model = ctx.ui().global::<ProvidersState>().get_items();
    for i in 0..model.row_count() {
        if let Some(mut r) = model.row_data(i) {
            if r.name == name {
                f(&mut r);
                model.set_row_data(i, r);
            }
        }
    }
}

/// Mesmo contrato do daemon: `[a-z0-9._-]{1,64}`.
fn valid_secret_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

fn key_state_for_ref(key_ref: &str) -> (String, String) {
    // (nome do segredo, texto do estado antes de consultar secret.status)
    if let Some(name) = key_ref.strip_prefix("secret://") {
        (name.to_string(), "consultando…".into())
    } else if let Some(var) = key_ref.strip_prefix("env://") {
        (String::new(), format!("lida da variável {var}"))
    } else if key_ref == "literal" {
        (
            String::new(),
            "chave literal no arquivo — mova para o chaveiro".into(),
        )
    } else {
        (String::new(), "sem chave".into())
    }
}

/// Número > 0 de `m[key]` (preço/inteligência opcionais do contrato novo).
fn positive(m: &Value, key: &str) -> Option<f64> {
    m[key].as_f64().filter(|v| *v > 0.0)
}

/// Preço por 1M: prefere `price_in_per_1m`/`price_out_per_1m` (contrato com a
/// frente de mídia); sem eles, deriva de `price_prompt`/`price_completion`
/// (USD por token) que o `ModelInfo` atual já publica.
fn price_per_1m(m: &Value) -> (Option<f64>, Option<f64>) {
    let pin = positive(m, "price_in_per_1m")
        .or_else(|| positive(m, "price_prompt").map(|v| v * 1_000_000.0));
    let pout = positive(m, "price_out_per_1m")
        .or_else(|| positive(m, "price_completion").map(|v| v * 1_000_000.0));
    (pin, pout)
}

/// Índice de inteligência (`intelligence_index_for` na frente de mídia;
/// chave tolerante a variantes enquanto o campo não chega).
fn intelligence(m: &Value) -> Option<f64> {
    ["intelligence_index", "intelligence", "intelligence_score"]
        .iter()
        .find_map(|k| positive(m, k))
}

/// "3,00" / "15,00" em pt-BR, sem agrupar milhares (preço por 1M costuma ser pequeno).
fn brl2(v: f64) -> String {
    format!("{v:.2}").replace('.', ",")
}

/// "ctx 128000 · entrada: text,image · saída: text · US$ 3,00/15,00 por 1M ·
/// inteligência 55" — preço/inteligência viram "—" quando o backend não publica.
fn model_meta(m: &Value, ctx_len: u64, input: &[String], output: &[String]) -> String {
    let mut parts: Vec<String> = Vec::new();
    if ctx_len > 0 {
        parts.push(format!("ctx {ctx_len}"));
    }
    if !input.is_empty() {
        parts.push(format!("entrada: {}", input.join(",")));
    }
    if !output.is_empty() {
        parts.push(format!("saída: {}", output.join(",")));
    }
    let (pin, pout) = price_per_1m(m);
    let price = match (pin, pout) {
        (Some(i), Some(o)) => format!("US$ {}/{} por 1M", brl2(i), brl2(o)),
        (Some(i), None) => format!("US$ {}/— por 1M", brl2(i)),
        (None, Some(o)) => format!("US$ —/{} por 1M", brl2(o)),
        (None, None) => "preço —".to_string(),
    };
    parts.push(price);
    parts.push(match intelligence(m) {
        Some(v) if v.fract() == 0.0 => format!("inteligência {}", v as i64),
        Some(v) => format!("inteligência {:.1}", v).replace('.', ","),
        None => "inteligência —".to_string(),
    });
    parts.join(" · ")
}

fn strings_of(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// Linha do seletor a partir de um `ModelInfo`/`ModelCfg` serializado.
fn model_option(m: &Value) -> Option<ModelOptionRow> {
    let id = m["id"].as_str().unwrap_or("").trim().to_string();
    if id.is_empty() {
        return None;
    }
    let name = m["name"].as_str().unwrap_or("").trim().to_string();
    let ctx_len = m["context_length"]
        .as_u64()
        .or_else(|| m["context"].as_u64())
        .unwrap_or(0);
    let input = strings_of(&m["input_modalities"]);
    let output = strings_of(&m["output_modalities"]);
    // ModelCfg usa input/output em vez de *_modalities.
    let input = if input.is_empty() {
        strings_of(&m["input"])
    } else {
        input
    };
    let output = if output.is_empty() {
        strings_of(&m["output"])
    } else {
        output
    };
    Some(ModelOptionRow {
        id: id.clone().into(),
        label: if name.is_empty() || name == id {
            id.into()
        } else {
            name.into()
        },
        meta: model_meta(m, ctx_len, &input, &output).into(),
    })
}

fn row_from(v: &Value) -> ProviderRow {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let key_ref = s("api_key_ref");
    let (secret_name, key_state) = key_state_for_ref(&key_ref);
    let declared: Vec<ModelOptionRow> = v["models"]
        .as_array()
        .map(|a| a.iter().filter_map(model_option).collect())
        .unwrap_or_default();
    ProviderRow {
        name: s("name").into(),
        kind: s("kind").into(),
        model: s("model").into(),
        base_url: s("base_url").into(),
        key_ref: key_ref.into(),
        secret_name: secret_name.into(),
        key_state: key_state.into(),
        key_ok: false,
        test: SharedString::new(),
        test_level: SharedString::new(),
        confirm_remove: false,
        declared_models: ModelRc::new(VecModel::from(declared)),
    }
}

fn query_secrets(ctx: &Ctx) {
    let mut names: Vec<String> = rows(ctx)
        .iter()
        .map(|r| r.secret_name.to_string())
        .filter(|n| valid_secret_name(n))
        .collect();
    names.sort();
    names.dedup();
    names.truncate(64);
    if !names.is_empty() {
        ctx.call(
            "providers:secret_status",
            methods::SECRET_STATUS,
            json!({ "names": names }),
        );
    }
}

/// Avisos e `restart_required` de uma gravação.
fn show_outcome(ctx: &Ctx, v: &Value) {
    let ui = ctx.ui();
    let st = ui.global::<ProvidersState>();
    let list = |k: &str| -> Vec<String> {
        v[k].as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default()
    };
    let warnings = list("warnings");
    st.set_warnings(if warnings.is_empty() {
        "".into()
    } else {
        format!("Avisos do daemon: {}", warnings.join(" · ")).into()
    });
    let restart = list("restart_required");
    st.set_restart(if restart.is_empty() {
        "".into()
    } else {
        format!(
            "Exige reiniciar o daemon para valer: {}",
            restart.join(", ")
        )
        .into()
    });
}

// ------------------------------------------------------------------ editor

fn open_editor(ctx: &Ctx, is_new: bool, name: &str, kind: &str, model: &str, url: &str, key: &str) {
    let ui = ctx.ui();
    let st = ui.global::<ProvidersState>();
    st.set_is_new(is_new);
    st.set_f_name(name.into());
    st.set_f_kind(kind.into());
    st.set_f_model(model.into());
    st.set_f_base_url(url.into());
    st.set_f_key_ref(key.into());
    st.set_f_error("".into());
    st.set_model_picker_open(false);
    st.set_manual_model(false);
    st.set_models_error("".into());
    st.set_models_loading(false);
    st.set_model_options(ModelRc::default());
    st.set_adding(false);
    st.set_editing(true);
}

fn close_editor(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ProvidersState>();
    st.set_editing(false);
    st.set_model_picker_open(false);
    st.set_f_error("".into());
}

/// Nome registrado no daemon para consultar `media.models`: ao editar é o
/// nome do provedor; ao criar, o tipo (preset) costuma ser o nome registrado
/// (o nome novo ainda não existe no daemon). Se nenhum dos dois existir, o
/// daemon responde erro e a digitação manual continua disponível.
fn picker_provider_name(st: &ProvidersState) -> String {
    if !st.get_is_new() && !st.get_f_name().is_empty() {
        st.get_f_name().to_string()
    } else if !st.get_f_kind().is_empty() {
        st.get_f_kind().to_string()
    } else {
        st.get_f_name().to_string()
    }
}

fn open_model_picker(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ProvidersState>();
    st.set_model_picker_open(true);
    // Semeia com os modelos declarados no config (sem rede) e depois busca
    // o catálogo do endpoint; a resposta mescla sem duplicar.
    let name = st.get_f_name().to_string();
    let seeded: Vec<ModelOptionRow> = rows(ctx)
        .iter()
        .find(|r| r.name == name)
        .map(|r| r.declared_models.iter().collect::<Vec<_>>())
        .unwrap_or_default();
    st.set_model_options(ModelRc::new(VecModel::from(seeded)));
    refresh_models(ctx);
}

fn refresh_models(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ProvidersState>();
    let target = picker_provider_name(&st);
    if target.trim().is_empty() {
        st.set_models_error(
            "Informe o nome/tipo do provedor antes de listar os modelos; ou digite o modelo manualmente."
                .into(),
        );
        return;
    }
    st.set_models_provider(target.clone().into());
    st.set_models_loading(true);
    st.set_models_error("".into());
    ctx.call(
        "providers:models",
        methods::MEDIA_MODELS,
        json!({"provider": target, "modality": "text", "limit": 200}),
    );
}

fn use_preset(ctx: &Ctx, id: &str) {
    let ui = ctx.ui();
    let st = ui.global::<ProvidersState>();
    let Some(p) = st.get_presets().iter().find(|p| p.id == id) else {
        return;
    };
    // Nome sugerido: o id; se já existir, acrescenta um sufixo livre.
    let taken: Vec<String> = rows(ctx).iter().map(|r| r.name.to_string()).collect();
    let mut name = p.id.to_string();
    let mut n = 2;
    while taken.contains(&name) {
        name = format!("{}-{n}", p.id);
        n += 1;
    }
    let key = if p.secret_name.is_empty() {
        String::new()
    } else {
        format!("secret://{}", p.secret_name)
    };
    open_editor(ctx, true, &name, &p.id, "", &p.base_url, &key);
}

fn edit(ctx: &Ctx, name: &str) {
    if let Some(r) = rows(ctx).into_iter().find(|r| r.name == name) {
        open_editor(
            ctx,
            false,
            &r.name,
            &r.kind,
            &r.model,
            &r.base_url,
            &r.key_ref,
        );
    }
}

/// Monta `{provider:{...}}` do editor. Campo vazio vira `null` (o daemon
/// remove a chave e volta ao padrão); a referência "literal" não é reenviada
/// (o daemon a recusaria e a mescla preserva o que já está no arquivo).
pub fn provider_params(
    name: &str,
    kind: &str,
    model: &str,
    url: &str,
    key_ref: &str,
) -> Result<Value, String> {
    let name = name.trim();
    let kind = kind.trim().to_lowercase();
    if name.is_empty() {
        return Err("Informe o nome do provedor.".into());
    }
    if kind.is_empty() {
        return Err("Informe o tipo do provedor.".into());
    }
    let key_ref = key_ref.trim();
    if !(key_ref.is_empty()
        || key_ref == "literal"
        || key_ref.starts_with("secret://")
        || key_ref.starts_with("env://"))
    {
        // Não ecoa o que foi digitado: pode ser uma chave colada no campo errado.
        return Err(
            "Referência da chave inválida: use secret://nome ou env://VAR. A chave em si vai \
             no campo de chave do cartão, depois de salvar."
                .into(),
        );
    }
    let opt = |s: &str| {
        let s = s.trim();
        if s.is_empty() {
            Value::Null
        } else {
            json!(s)
        }
    };
    let mut p = Map::new();
    p.insert("name".into(), json!(name));
    p.insert("kind".into(), json!(kind));
    p.insert("model".into(), opt(model));
    p.insert("base_url".into(), opt(url));
    if key_ref != "literal" {
        p.insert("api_key".into(), json!(key_ref));
    }
    Ok(json!({ "provider": Value::Object(p) }))
}

fn save(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ProvidersState>();
    match provider_params(
        &st.get_f_name(),
        &st.get_f_kind(),
        &st.get_f_model(),
        &st.get_f_base_url(),
        &st.get_f_key_ref(),
    ) {
        Ok(params) => {
            st.set_f_error("".into());
            ctx.call("providers:upsert", methods::CONFIG_PROVIDER_UPSERT, params);
        }
        Err(e) => st.set_f_error(e.into()),
    }
}

// ------------------------------------------------------------------ ações

fn set_confirm(ctx: &Ctx, name: &str, on: bool) {
    update_row(ctx, name, |r| r.confirm_remove = on);
}

fn remove(ctx: &Ctx, name: &str) {
    set_confirm(ctx, name, false);
    ctx.call(
        &format!("providers:remove:{name}"),
        methods::CONFIG_PROVIDER_REMOVE,
        json!({ "name": name }),
    );
}

fn set_key(ctx: &Ctx, name: &str, value: SharedString) {
    let ui = ctx.ui();
    let st = ui.global::<ProvidersState>();
    if !valid_secret_name(name) {
        st.set_error("Nome de segredo inválido na referência da chave.".into());
        return;
    }
    if value.is_empty() {
        st.set_error("Digite a chave antes de salvar.".into());
        return;
    }
    st.set_error("".into());
    // O valor só existe nesta chamada; o controlador não o guarda.
    ctx.call(
        &format!("providers:secret_set:{name}"),
        methods::SECRET_SET,
        json!({ "name": name, "value": value.as_str() }),
    );
}

fn delete_key(ctx: &Ctx, name: &str) {
    if !valid_secret_name(name) {
        return;
    }
    ctx.call(
        &format!("providers:secret_delete:{name}"),
        methods::SECRET_DELETE,
        json!({ "name": name }),
    );
}

fn test(ctx: &Ctx, name: &str) {
    update_row(ctx, name, |r| {
        r.test = "Testando…".into();
        r.test_level = "running".into();
    });
    ctx.call(
        &format!("providers:test:{name}"),
        methods::PROVIDER_TEST,
        json!({ "name": name }),
    );
}

// ------------------------------------------------------------------ respostas

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let ui = ctx.ui();
    let st = ui.global::<ProvidersState>();
    let (action, item) = action.split_once(':').unwrap_or((action, ""));
    match (action, result) {
        ("config", Ok(v)) => {
            st.set_loading(false);
            st.set_config_path(v["path"].as_str().unwrap_or("").into());
            let list: Vec<ProviderRow> = v["providers"]
                .as_array()
                .map(|a| a.iter().map(row_from).collect())
                .unwrap_or_default();
            set_rows(ctx, list);
            query_secrets(ctx);
        }
        ("presets", Ok(v)) => {
            let list: Vec<PresetRow> = v
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|p| PresetRow {
                            id: p["id"].as_str().unwrap_or("").into(),
                            protocol: p["protocol"].as_str().unwrap_or("").into(),
                            base_url: p["base_url"].as_str().unwrap_or("").into(),
                            auth: p["auth"].as_str().unwrap_or("").into(),
                            secret_name: p["secret_name"].as_str().unwrap_or("").into(),
                            secret_configured: p["secret_configured"].as_bool().unwrap_or(false),
                        })
                        .collect()
                })
                .unwrap_or_default();
            st.set_presets(ModelRc::new(VecModel::from(list)));
        }
        ("models", Ok(v)) => {
            st.set_models_loading(false);
            st.set_models_error("".into());
            let mut opts: Vec<ModelOptionRow> = st.get_model_options().iter().collect();
            if let Some(list) = v["models"].as_array() {
                for m in list.iter().filter_map(model_option) {
                    if !opts.iter().any(|o| o.id == m.id) {
                        opts.push(m);
                    }
                    if opts.len() >= 200 {
                        break;
                    }
                }
            }
            st.set_model_options(ModelRc::new(VecModel::from(opts)));
        }
        ("models", Err(e)) => {
            st.set_models_loading(false);
            st.set_models_error(
                format!(
                    "Não foi possível listar os modelos: {e} Digite o modelo manualmente abaixo."
                )
                .into(),
            );
            ctx.play(Sfx::Error);
        }
        ("secret_status", Ok(v)) => {
            let model = st.get_items();
            for i in 0..model.row_count() {
                let Some(mut r) = model.row_data(i) else {
                    continue;
                };
                if let Some(ok) = v[r.secret_name.as_str()].as_bool() {
                    r.key_ok = ok;
                    r.key_state = if ok {
                        "definida no chaveiro"
                    } else {
                        "não definida"
                    }
                    .into();
                    model.set_row_data(i, r);
                }
            }
        }
        ("upsert", Ok(v)) => {
            show_outcome(ctx, &v);
            close_editor(ctx);
            ctx.toast("success", "Provedor salvo.");
            on_enter(ctx);
        }
        ("upsert", Err(e)) => {
            st.set_f_error(format!("O daemon recusou: {e}").into());
            ctx.play(Sfx::Error);
        }
        ("remove", Ok(v)) => {
            show_outcome(ctx, &v);
            ctx.toast("success", format!("Provedor {item} removido."));
            on_enter(ctx);
        }
        ("secret_set", Ok(v)) => {
            show_outcome(ctx, &v);
            ctx.toast("success", format!("Chave {item} salva no chaveiro."));
            query_secrets(ctx);
        }
        ("secret_delete", Ok(v)) => {
            show_outcome(ctx, &v);
            ctx.toast("info", format!("Chave {item} apagada do chaveiro."));
            query_secrets(ctx);
        }
        ("test", Ok(v)) => {
            let ok = v["ok"].as_bool().unwrap_or(false);
            let ms = v["latency_ms"].as_u64().unwrap_or(0);
            let detail = v["detail"].as_str().unwrap_or("");
            let text = if ok {
                format!("Funcionou em {ms} ms · {detail}")
            } else {
                format!("Falhou após {ms} ms · {detail}")
            };
            update_row(ctx, item, |r| {
                r.test = text.clone().into();
                r.test_level = if ok { "ok" } else { "error" }.into();
            });
            if !ok {
                ctx.play(Sfx::Error);
            }
        }
        ("test", Err(e)) => {
            update_row(ctx, item, |r| {
                r.test = format!("Erro: {e}").into();
                r.test_level = "error".into();
            });
            ctx.play(Sfx::Error);
        }
        ("config" | "presets", Err(e)) => {
            st.set_loading(false);
            st.set_error(format!("Não foi possível carregar: {e}").into());
            ctx.play(Sfx::Error);
        }
        ("secret_status", Err(e)) => {
            for r in rows(ctx) {
                if !r.secret_name.is_empty() {
                    update_row(ctx, &r.name, |r| r.key_state = "estado desconhecido".into());
                }
            }
            st.set_error(format!("Não foi possível consultar o chaveiro: {e}").into());
        }
        (_, Err(e)) => {
            let what = match action {
                "remove" => "remover o provedor",
                "secret_set" => "salvar a chave",
                "secret_delete" => "apagar a chave",
                _ => "concluir",
            };
            st.set_error(format!("Não foi possível {what}: {e}").into());
            ctx.play(Sfx::Error);
        }
        _ => {}
    }
}
