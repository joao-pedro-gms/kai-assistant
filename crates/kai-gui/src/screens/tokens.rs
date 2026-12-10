//! Tokens: estatísticas (`tokens.stats`), recuperação de original
//! (`tokens.retrieve`), instalação do headroom externo e da skill ponytail, e
//! edição da seção `token_opt` (`config.section_set`; o daemon responde
//! `restart_required`, e a tela avisa).

use super::Reply;
use crate::fmt;
use crate::sound::Sfx;
use crate::ui::{KindRow, RecentRow, TokensState};
use crate::{with, Ctx};
use kai_protocol::methods;
use serde_json::{json, Map, Value};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    /// `token_opt` como veio do último `config.get` (para "Desfazer").
    static LOADED: RefCell<Value> = const { RefCell::new(Value::Null) };
}

pub fn wire(ctx: &Rc<Ctx>) {
    LOADED.with(|l| *l.borrow_mut() = Value::Null);
    let ui = ctx.ui();
    let st = ui.global::<TokensState>();
    let w = ctx.weak();
    st.on_refresh(move || with(&w, on_enter));
    let w = ctx.weak();
    st.on_retrieve(move || with(&w, retrieve));
    let w = ctx.weak();
    st.on_install_headroom(move || with(&w, |c| install(c, "headroom")));
    let w = ctx.weak();
    st.on_install_ponytail(move || with(&w, |c| install(c, "ponytail")));
    let w = ctx.weak();
    st.on_save_opt(move || with(&w, save_opt));
    let w = ctx.weak();
    st.on_revert_opt(move || with(&w, revert_opt));
}

pub fn on_enter(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<TokensState>();
    st.set_loading(true);
    st.set_stats_ready(false);
    st.set_error("".into());
    ctx.call("tokens:stats", methods::TOKENS_STATS, json!({}));
    ctx.call("tokens:config", methods::CONFIG_GET, json!({}));
}

fn num(v: &Value) -> u64 {
    v.as_i64().map(|n| n.max(0) as u64).unwrap_or(0)
}

fn show_stats(ctx: &Ctx, v: &Value) {
    ctx.ui().global::<TokensState>().set_stats_ready(true);
    let ui = ctx.ui();
    let st = ui.global::<TokensState>();
    st.set_ponytail(v["ponytail"].as_str().unwrap_or("—").into());

    let rtk = &v["rtk"];
    let mode = rtk["mode"].as_str().unwrap_or("");
    let found = rtk["found"].as_bool().unwrap_or(false);
    st.set_rtk(
        if found {
            format!(
                "{mode} · {}",
                rtk["version"]
                    .as_str()
                    .or(rtk["binary"].as_str())
                    .unwrap_or("encontrado")
            )
        } else {
            format!("{mode} · binário não encontrado")
        }
        .into(),
    );
    let sum = &rtk["gain"]["summary"];
    st.set_rtk_gain(if sum.is_object() {
        let pct = sum["avg_savings_pct"]
            .as_f64()
            .map(|x| format!("{x:.1}%").replace('.', ","))
            .unwrap_or_default();
        format!(
            "{} tokens em {} comandos ({pct})",
            fmt::count(num(&sum["total_saved"])),
            num(&sum["total_commands"])
        )
        .into()
    } else {
        "".into()
    });

    let hr = &v["headroom"];
    let mut headroom = format!(
        "{} · mínimo {} tokens",
        hr["mode"].as_str().unwrap_or(""),
        num(&hr["min_tokens"])
    );
    if hr["mode"] == "external" {
        headroom.push_str(if hr["external_available"].as_bool().unwrap_or(false) {
            " · externo disponível"
        } else {
            " · externo indisponível (instale abaixo)"
        });
    }
    st.set_headroom(headroom.into());

    let sav = &v["savings"];
    st.set_total_before(fmt::count(num(&sav["total_before"])).into());
    st.set_total_after(fmt::count(num(&sav["total_after"])).into());
    st.set_total_saved(fmt::count(num(&sav["total_saved"])).into());
    st.set_events(num(&sav["events"]).to_string().into());
    st.set_ccr_stored(num(&sav["ccr_stored"]).to_string().into());

    let mut kinds: Vec<(String, u64, u64)> = sav["by_kind"]
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, s)| (k.clone(), num(&s["saved"]), num(&s["events"])))
                .collect()
        })
        .unwrap_or_default();
    kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let kinds: Vec<KindRow> = kinds
        .into_iter()
        .map(|(k, s, e)| KindRow {
            kind: k.into(),
            saved: fmt::count(s).into(),
            events: e.to_string().into(),
        })
        .collect();
    st.set_by_kind(ModelRc::new(VecModel::from(kinds)));

    let recent: Vec<RecentRow> = sav["recent"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|r| RecentRow {
                    when: fmt::day_time(r["ts"].as_str().unwrap_or("")).into(),
                    kind: r["kind"].as_str().unwrap_or("").into(),
                    detail: fmt::short(r["detail"].as_str().unwrap_or(""), 80).into(),
                    change: format!(
                        "{} → {}",
                        fmt::count(num(&r["before"])),
                        fmt::count(num(&r["after"]))
                    )
                    .into(),
                })
                .collect()
        })
        .unwrap_or_default();
    st.set_recent(ModelRc::new(VecModel::from(recent)));
}

fn retrieve(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<TokensState>();
    if st.get_retrieving() {
        return;
    }
    let id = st.get_retrieve_id().trim().to_string();
    if id.is_empty() {
        st.set_retrieve_error("Informe o ID do original.".into());
        return;
    }
    st.set_retrieve_error("".into());
    st.set_retrieving(true);
    ctx.call(
        "tokens:retrieved",
        methods::TOKENS_RETRIEVE,
        json!({ "id": id }),
    );
}

fn install(ctx: &Ctx, what: &str) {
    let ui = ctx.ui();
    let st = ui.global::<TokensState>();
    if st.get_installing() {
        return;
    }
    st.set_installing(true);
    st.set_install_target(
        if what == "headroom" {
            "headroom externo (venv Python)"
        } else {
            "skill ponytail"
        }
        .into(),
    );
    st.set_install_note("".into());
    st.set_install_error("".into());
    if what == "headroom" {
        ctx.call(
            "tokens:installed_headroom",
            methods::TOKENS_HEADROOM_INSTALL,
            json!({}),
        );
    } else {
        ctx.call(
            "tokens:installed_ponytail",
            methods::TOKENS_PONYTAIL_INSTALL,
            json!({}),
        );
    }
}

fn load_opt(ctx: &Ctx, v: &Value) {
    let ui = ctx.ui();
    let st = ui.global::<TokensState>();
    let s = |k: &str, default: &str| v[k].as_str().unwrap_or(default).to_string();
    // Padrões iguais aos de TokenOptCfg::default() no daemon.
    st.set_o_ponytail(s("ponytail", "full").into());
    st.set_o_rtk(s("rtk", "auto").into());
    st.set_o_rtk_binary(s("rtk_binary", "").into());
    st.set_o_headroom(s("headroom", "native").into());
    st.set_o_headroom_python(s("headroom_python", "").into());
    st.set_o_headroom_model(s("headroom_model", "").into());
    st.set_o_headroom_min(
        v["headroom_min_tokens"]
            .as_u64()
            .map(|n| n.to_string())
            .unwrap_or_default()
            .into(),
    );
}

fn revert_opt(ctx: &Ctx) {
    let v = LOADED.with(|l| l.borrow().clone());
    load_opt(ctx, &v);
    let ui = ctx.ui();
    ui.global::<TokensState>().set_opt_error("".into());
}

/// Valor da seção a partir dos campos. Vazio = omitido (padrão do daemon).
pub fn opt_value(
    ponytail: &str,
    rtk: &str,
    rtk_binary: &str,
    headroom: &str,
    headroom_python: &str,
    headroom_model: &str,
    headroom_min: &str,
) -> Result<Value, String> {
    let mut m = Map::new();
    let mut put = |k: &str, v: &str| {
        let v = v.trim();
        if !v.is_empty() {
            m.insert(k.into(), json!(v));
        }
    };
    put("ponytail", ponytail);
    put("rtk", rtk);
    put("rtk_binary", rtk_binary);
    put("headroom", headroom);
    put("headroom_python", headroom_python);
    put("headroom_model", headroom_model);
    let min = headroom_min.trim();
    if !min.is_empty() {
        let n: u64 = min
            .parse()
            .map_err(|_| "Mínimo de tokens do headroom deve ser um número inteiro.".to_string())?;
        m.insert("headroom_min_tokens".into(), json!(n));
    }
    Ok(Value::Object(m))
}

fn save_opt(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<TokensState>();
    match opt_value(
        &st.get_o_ponytail(),
        &st.get_o_rtk(),
        &st.get_o_rtk_binary(),
        &st.get_o_headroom(),
        &st.get_o_headroom_python(),
        &st.get_o_headroom_model(),
        &st.get_o_headroom_min(),
    ) {
        Ok(value) => {
            st.set_opt_error("".into());
            st.set_opt_notice("".into());
            ctx.call(
                "tokens:opt_saved",
                methods::CONFIG_SECTION_SET,
                json!({ "section": "token_opt", "value": value }),
            );
        }
        Err(e) => st.set_opt_error(e.into()),
    }
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let ui = ctx.ui();
    let st = ui.global::<TokensState>();
    match (action, result) {
        ("stats", Ok(v)) => {
            st.set_loading(false);
            show_stats(ctx, &v);
        }
        ("config", Ok(v)) => {
            let opt = v["token_opt"].clone();
            LOADED.with(|l| *l.borrow_mut() = opt.clone());
            load_opt(ctx, &opt);
        }
        ("retrieved", Ok(v)) => {
            st.set_retrieving(false);
            st.set_r_meta(
                format!(
                    "{} · {} · {}",
                    v["id"].as_str().unwrap_or(""),
                    v["tool"].as_str().unwrap_or(""),
                    fmt::day_time(v["ts"].as_str().unwrap_or(""))
                )
                .into(),
            );
            st.set_r_original(v["original"].as_str().unwrap_or("").into());
            st.set_retrieved(true);
        }
        ("retrieved", Err(e)) => {
            st.set_retrieving(false);
            st.set_retrieved(false);
            st.set_retrieve_error(format!("Não foi possível recuperar: {e}").into());
            ctx.play(Sfx::Error);
        }
        ("installed_headroom", Ok(v)) => {
            st.set_installing(false);
            st.set_install_target("".into());
            st.set_install_note(
                format!(
                    "Headroom instalado em {}. Use o modo external para ativá-lo.",
                    v["python"].as_str().unwrap_or("")
                )
                .into(),
            );
            ctx.call("tokens:stats", methods::TOKENS_STATS, json!({}));
        }
        ("installed_ponytail", Ok(v)) => {
            st.set_installing(false);
            st.set_install_target("".into());
            st.set_install_note(
                format!(
                    "Skill ponytail gravada em {} ({} skills carregadas).",
                    v["path"].as_str().unwrap_or(""),
                    num(&v["skills"])
                )
                .into(),
            );
            ctx.call("tokens:stats", methods::TOKENS_STATS, json!({}));
        }
        ("installed_headroom" | "installed_ponytail", Err(e)) => {
            st.set_installing(false);
            st.set_install_target("".into());
            st.set_install_error(format!("A instalação falhou: {e}").into());
            ctx.play(Sfx::Error);
        }
        ("opt_saved", Ok(v)) => {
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
            let mut notes = vec!["Configuração salva.".to_string()];
            let restart = list("restart_required");
            if !restart.is_empty() {
                notes.push(format!(
                    "Exige reiniciar o daemon para valer: {}.",
                    restart.join(", ")
                ));
            }
            let warnings = list("warnings");
            if !warnings.is_empty() {
                notes.push(format!("Avisos: {}", warnings.join(" · ")));
            }
            st.set_opt_notice(notes.join(" ").into());
            ctx.call("tokens:config", methods::CONFIG_GET, json!({}));
        }
        ("opt_saved", Err(e)) => {
            st.set_opt_error(format!("O daemon recusou: {e}").into());
            ctx.play(Sfx::Error);
        }
        (_, Err(e)) => {
            st.set_loading(false);
            st.set_retrieving(false);
            st.set_installing(false);
            st.set_error(format!("Não foi possível carregar: {e}").into());
            ctx.play(Sfx::Error);
        }
        _ => {}
    }
}
