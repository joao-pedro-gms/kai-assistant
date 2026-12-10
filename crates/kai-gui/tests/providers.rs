//! Provedores: lista, presets, edição, remoção em dois passos, chaves e teste.

mod common;
use common::{daemon_with_session, exists, press, type_into, H};
use i_slint_backend_testing::ElementHandle;
use kai_gui::ui::ProvidersState;
use serde_json::{json, Value};
use slint::{ComponentHandle, Model};
use std::cell::RefCell;
use std::rc::Rc;

const SECRET: &str = "sk-segredo-de-teste-123";

fn config() -> Value {
    json!({
        "path": "/home/u/.config/kai/config.yaml",
        "providers": [
            {"name": "openai", "kind": "openai", "base_url": null, "model": "gpt-x",
             "api_key_ref": "secret://openai", "auth": null, "header_names": [], "models": []},
            {"name": "local", "kind": "ollama", "base_url": "http://127.0.0.1:11434",
             "model": null, "api_key_ref": "", "auth": null, "header_names": [], "models": []},
            {"name": "velho", "kind": "anthropic", "base_url": null, "model": null,
             "api_key_ref": "literal", "auth": null, "header_names": [], "models": []}
        ],
        "policy": {"rules": []}
    })
}

fn presets() -> Value {
    json!([
        {"id": "openai", "protocol": "openai", "base_url": "https://api.openai.com/v1",
         "key_envs": ["OPENAI_API_KEY"], "auth": "bearer", "secret_name": "openai",
         "secret_configured": true},
        {"id": "anthropic", "protocol": "anthropic", "base_url": "https://api.anthropic.com",
         "key_envs": ["ANTHROPIC_API_KEY"], "auth": "api_key", "secret_name": "anthropic",
         "secret_configured": false},
        {"id": "mock", "protocol": "mock", "base_url": "", "key_envs": [], "auth": "none",
         "secret_name": "", "secret_configured": false}
    ])
}

type Responder = Rc<RefCell<Box<dyn Fn(&kai_gui::backend::Call) -> Option<Result<Value, String>>>>>;

/// Daemon falso com respostas padrão; `over` permite trocar uma resposta.
fn open() -> (H, Responder) {
    let h = H::new();
    let over: Responder = Rc::new(RefCell::new(Box::new(|_| None)));
    let o = over.clone();
    h.fake.respond_with(move |c| {
        if let Some(r) = (o.borrow())(c) {
            return r;
        }
        match c.method.as_str() {
            "config.get" => Ok(config()),
            "provider.presets" => Ok(presets()),
            "secret.status" => Ok(json!({"openai": true})),
            "config.provider_upsert" | "config.provider_remove" => {
                Ok(json!({"ok": true, "reloaded": true, "warnings": [], "restart_required": []}))
            }
            "secret.set" => Ok(json!({"ok": true, "configured": true, "warnings": []})),
            "secret.delete" => Ok(json!({"ok": true, "warnings": []})),
            "provider.test" => {
                Ok(json!({"ok": true, "latency_ms": 42, "detail": "3 modelo(s) listado(s)"}))
            }
            "media.models" => Ok(json!({"provider": "openai", "count": 2, "models": [
                {"id": "gpt-x", "name": "GPT X", "context_length": 128000,
                 "input_modalities": ["text", "image"], "output_modalities": ["text"],
                 "price_in_per_1m": 3.0, "price_out_per_1m": 15.0, "intelligence_index": 55},
                {"id": "gpt-y", "name": "", "context_length": 0,
                 "input_modalities": [], "output_modalities": [],
                 "price_prompt": 0.000001}
            ]})),
            _ => daemon_with_session()(c),
        }
    });
    h.connect();
    h.ctx.navigate("providers");
    h.settle();
    (h, over)
}

fn st(h: &H) -> ProvidersState<'_> {
    h.ui.global::<ProvidersState>()
}

fn row(h: &H, name: &str) -> kai_gui::ui::ProviderRow {
    st(h)
        .get_items()
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("linha {name}"))
}

fn value_of(h: &H, label: &str) -> String {
    ElementHandle::find_by_accessible_label(&h.ui, label)
        .find_map(|e| e.accessible_value())
        .map(|s| s.to_string())
        .unwrap_or_else(|| panic!("campo {label}"))
}

#[test]
fn entering_lists_providers_and_secret_state_without_values() {
    let (h, _) = open();
    let methods = h.fake.methods();
    assert!(methods.contains(&"config.get".to_string()));
    assert!(methods.contains(&"provider.presets".to_string()));
    // Só segredos referenciados por secret:// são consultados.
    assert_eq!(
        h.fake.last("secret.status").unwrap().params,
        json!({"names": ["openai"]})
    );
    assert_eq!(st(&h).get_items().row_count(), 3);
    let o = row(&h, "openai");
    assert_eq!(o.key_ref, "secret://openai");
    assert!(o.key_ok);
    assert_eq!(o.key_state, "definida no chaveiro");
    assert_eq!(row(&h, "local").key_state, "sem chave");
    assert!(row(&h, "velho").key_state.contains("literal"));
    assert_eq!(st(&h).get_config_path(), "/home/u/.config/kai/config.yaml");
    // Só quem usa secret:// ganha o controle de chave; o campo abre sob pedido.
    assert!(!exists(&h.ui, "Nova chave de openai"));
    assert!(!exists(&h.ui, "Definir chave de local"));
    assert!(!exists(&h.ui, "Trocar chave de local"));
    press(&h.ui, "Trocar chave de openai");
    assert!(exists(&h.ui, "Nova chave de openai"));
}

#[test]
fn refresh_reloads_everything() {
    let (h, _) = open();
    h.fake.clear();
    press(&h.ui, "Atualizar");
    h.settle();
    assert_eq!(
        h.fake.methods(),
        vec!["config.get", "provider.presets", "secret.status"]
    );
}

#[test]
fn load_error_is_shown() {
    let (h, over) = open();
    *over.borrow_mut() =
        Box::new(|c| (c.method == "config.get").then(|| Err("sem arquivo".into())));
    press(&h.ui, "Atualizar");
    h.settle();
    assert!(st(&h).get_error().contains("sem arquivo"));
}

#[test]
fn set_key_sends_value_only_to_secret_set_and_clears_field() {
    let (h, _) = open();
    press(&h.ui, "Trocar chave de openai");
    h.fake.clear();
    type_into(&h.ui, "Nova chave de openai", SECRET);
    press(&h.ui, "Salvar chave de openai");
    h.settle();
    let call = h.fake.last("secret.set").expect("secret.set");
    assert_eq!(call.params, json!({"name": "openai", "value": SECRET}));
    // Campo limpo, valor em nenhum outro lugar da interface.
    assert_eq!(value_of(&h, "Nova chave de openai"), "");
    let ui_state = format!(
        "{} {} {} {:?}",
        st(&h).get_error(),
        st(&h).get_warnings(),
        h.ui.global::<kai_gui::ui::AppState>().get_toast(),
        st(&h).get_items().iter().collect::<Vec<_>>()
    );
    assert!(!ui_state.contains(SECRET));
    // Nenhuma outra chamada leva o valor.
    for m in h.fake.methods() {
        if m != "secret.set" {
            let p = h.fake.last(&m).unwrap().params.to_string();
            assert!(!p.contains(SECRET), "{m} levou o segredo");
        }
    }
    // Estado reconsultado após salvar.
    assert!(h.fake.methods().contains(&"secret.status".to_string()));
}

#[test]
fn set_key_error_never_echoes_value() {
    let (h, over) = open();
    press(&h.ui, "Trocar chave de openai");
    *over.borrow_mut() =
        Box::new(|c| (c.method == "secret.set").then(|| Err("secret-tool indisponível".into())));
    type_into(&h.ui, "Nova chave de openai", SECRET);
    press(&h.ui, "Salvar chave de openai");
    h.settle();
    let err = st(&h).get_error().to_string();
    assert!(err.contains("salvar a chave"), "{err}");
    assert!(!err.contains(SECRET));
    assert_eq!(value_of(&h, "Nova chave de openai"), "");
}

#[test]
fn empty_key_is_not_sent() {
    let (h, _) = open();
    press(&h.ui, "Trocar chave de openai");
    h.fake.clear();
    press(&h.ui, "Salvar chave de openai");
    h.settle();
    assert!(h.fake.last("secret.set").is_none());
    assert!(st(&h).get_error().contains("Digite a chave"));
}

#[test]
fn delete_key_needs_two_steps_then_rechecks() {
    let (h, _) = open();
    press(&h.ui, "Trocar chave de openai");
    h.fake.clear();
    press(&h.ui, "Apagar chave de openai");
    h.settle();
    assert!(h.fake.last("secret.delete").is_none());
    press(&h.ui, "Cancelar exclusão da chave de openai");
    h.settle();
    assert!(h.fake.last("secret.delete").is_none());
    press(&h.ui, "Apagar chave de openai");
    press(&h.ui, "Confirmar exclusão da chave de openai");
    h.settle();
    assert_eq!(
        h.fake.last("secret.delete").unwrap().params,
        json!({"name": "openai"})
    );
    assert!(h.fake.methods().contains(&"secret.status".to_string()));
}

#[test]
fn test_button_shows_latency_and_detail() {
    let (h, _) = open();
    press(&h.ui, "Testar openai");
    h.settle();
    assert_eq!(
        h.fake.last("provider.test").unwrap().params,
        json!({"name": "openai"})
    );
    let r = row(&h, "openai");
    assert_eq!(r.test_level, "ok");
    assert!(r.test.contains("42 ms"));
    assert!(r.test.contains("3 modelo(s)"));
}

#[test]
fn test_failure_and_rpc_error_are_shown() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| {
        (c.method == "provider.test").then(|| match c.params["name"].as_str() {
            Some("local") => {
                Ok(json!({"ok": false, "latency_ms": 7, "detail": "conexão recusada"}))
            }
            _ => Err("provedor não configurado: openai".into()),
        })
    });
    press(&h.ui, "Testar local");
    press(&h.ui, "Testar openai");
    h.settle();
    let l = row(&h, "local");
    assert_eq!(l.test_level, "error");
    assert!(l.test.contains("conexão recusada"));
    let o = row(&h, "openai");
    assert_eq!(o.test_level, "error");
    assert!(o.test.contains("provedor não configurado"));
}

#[test]
fn remove_needs_two_steps() {
    let (h, _) = open();
    h.fake.clear();
    press(&h.ui, "Remover local");
    h.settle();
    assert!(h.fake.last("config.provider_remove").is_none());
    assert!(row(&h, "local").confirm_remove);
    // Cancelar volta ao normal sem chamar o daemon.
    press(&h.ui, "Cancelar remoção de local");
    h.settle();
    assert!(!row(&h, "local").confirm_remove);
    assert!(h.fake.last("config.provider_remove").is_none());
    // Confirmar remove de fato e recarrega.
    press(&h.ui, "Remover local");
    press(&h.ui, "Confirmar remoção de local");
    h.settle();
    assert_eq!(
        h.fake.last("config.provider_remove").unwrap().params,
        json!({"name": "local"})
    );
    assert!(h.fake.methods().contains(&"config.get".to_string()));
}

#[test]
fn remove_refusal_is_shown() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| {
        (c.method == "config.provider_remove")
            .then(|| Err("não é possível remover o último provedor".into()))
    });
    press(&h.ui, "Remover local");
    press(&h.ui, "Confirmar remoção de local");
    h.settle();
    assert!(st(&h).get_error().contains("último provedor"));
}

#[test]
fn add_from_preset_prefills_and_upserts() {
    let (h, _) = open();
    press(&h.ui, "Adicionar provedor");
    assert!(st(&h).get_adding());
    // O nome "openai" já existe: o sugerido ganha sufixo.
    press(&h.ui, "Usar preset openai");
    assert!(st(&h).get_editing());
    assert!(st(&h).get_is_new());
    assert_eq!(st(&h).get_f_name(), "openai-2");
    assert_eq!(st(&h).get_f_kind(), "openai");
    assert_eq!(st(&h).get_f_base_url(), "https://api.openai.com/v1");
    assert_eq!(st(&h).get_f_key_ref(), "secret://openai");
    press(&h.ui, "Digitar modelo manualmente");
    type_into(&h.ui, "Modelo", "gpt-y");
    press(&h.ui, "Salvar provedor");
    h.settle();
    assert_eq!(
        h.fake.last("config.provider_upsert").unwrap().params,
        json!({"provider": {"name": "openai-2", "kind": "openai", "model": "gpt-y",
            "base_url": "https://api.openai.com/v1", "api_key": "secret://openai"}})
    );
    assert!(!st(&h).get_editing());
}

#[test]
fn blank_provider_and_cancel() {
    let (h, _) = open();
    press(&h.ui, "Adicionar provedor");
    press(&h.ui, "Novo provedor em branco");
    assert!(st(&h).get_editing());
    assert_eq!(st(&h).get_f_name(), "");
    // Sem nome: validação local, nenhuma chamada.
    h.fake.clear();
    press(&h.ui, "Salvar provedor");
    h.settle();
    assert!(h.fake.last("config.provider_upsert").is_none());
    assert!(st(&h).get_f_error().contains("nome"));
    press(&h.ui, "Cancelar edição");
    assert!(!st(&h).get_editing());
}

#[test]
fn edit_merges_and_empty_fields_become_null() {
    let (h, _) = open();
    press(&h.ui, "Editar openai");
    assert!(!st(&h).get_is_new());
    assert_eq!(st(&h).get_f_model(), "gpt-x");
    press(&h.ui, "Digitar modelo manualmente");
    type_into(&h.ui, "Modelo", "");
    type_into(&h.ui, "URL base", "https://proxy.local/v1");
    press(&h.ui, "Salvar provedor");
    h.settle();
    assert_eq!(
        h.fake.last("config.provider_upsert").unwrap().params,
        json!({"provider": {"name": "openai", "kind": "openai", "model": null,
            "base_url": "https://proxy.local/v1", "api_key": "secret://openai"}})
    );
}

#[test]
fn literal_key_ref_is_not_resent() {
    let (h, _) = open();
    press(&h.ui, "Editar velho");
    press(&h.ui, "Salvar provedor");
    h.settle();
    let p = h.fake.last("config.provider_upsert").unwrap().params;
    assert!(p["provider"].get("api_key").is_none(), "{p}");
}

#[test]
fn key_pasted_in_ref_field_is_refused_locally_without_echo() {
    let (h, _) = open();
    press(&h.ui, "Editar openai");
    type_into(&h.ui, "Referência da chave", SECRET);
    h.fake.clear();
    press(&h.ui, "Salvar provedor");
    h.settle();
    assert!(h.fake.last("config.provider_upsert").is_none());
    let e = st(&h).get_f_error().to_string();
    assert!(e.contains("secret://"));
    assert!(!e.contains(SECRET));
}

#[test]
fn upsert_refusal_keeps_editor_open() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| {
        (c.method == "config.provider_upsert").then(|| Err("kind desconhecido: 'xyz'".into()))
    });
    press(&h.ui, "Editar openai");
    type_into(&h.ui, "Tipo", "xyz");
    press(&h.ui, "Salvar provedor");
    h.settle();
    assert!(st(&h).get_editing());
    assert!(st(&h).get_f_error().contains("kind desconhecido"));
}

#[test]
fn warnings_and_restart_are_shown() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| {
        (c.method == "config.provider_upsert").then(|| {
            Ok(
                json!({"ok": true, "reloaded": true, "warnings": ["provedor x sem chave"],
                "restart_required": ["mcp_servers"]}),
            )
        })
    });
    press(&h.ui, "Editar openai");
    press(&h.ui, "Salvar provedor");
    h.settle();
    assert!(st(&h).get_warnings().contains("provedor x sem chave"));
    assert!(st(&h).get_restart().contains("mcp_servers"));
}

#[test]
fn model_picker_lists_endpoint_models_with_meta_and_picks_one() {
    let (h, _) = open();
    h.ui.window()
        .set_size(slint::LogicalSize::new(1300.0, 3000.0));
    press(&h.ui, "Editar openai");
    h.fake.clear();
    press(&h.ui, "Escolher modelo do provedor");
    h.settle();
    // Consultou o catálogo do endpoint pelo nome registrado do provedor.
    let call = h.fake.last("media.models").expect("media.models");
    assert_eq!(call.params["provider"], "openai");
    assert_eq!(call.params["modality"], "text");
    let opts = st(&h).get_model_options();
    assert_eq!(opts.row_count(), 2);
    let first = opts.row_data(0).unwrap();
    assert_eq!(first.id, "gpt-x");
    assert_eq!(first.label, "GPT X");
    assert!(first.meta.contains("128000"), "{}", first.meta);
    assert!(first.meta.contains("image"), "{}", first.meta);
    // Fatores do modelo: preço por 1M (contrato novo) e inteligência.
    assert!(
        first.meta.contains("US$ 3,00/15,00 por 1M"),
        "{}",
        first.meta
    );
    assert!(first.meta.contains("inteligência 55"), "{}", first.meta);
    // Sem o contrato novo: deriva de price_prompt (por token); inteligência "—".
    let second = opts.row_data(1).unwrap();
    assert!(second.meta.contains("US$ 1,00/— por 1M"), "{}", second.meta);
    assert!(second.meta.contains("inteligência —"), "{}", second.meta);
    // Escolher grava no campo e fecha o seletor.
    press(&h.ui, "Usar modelo gpt-y");
    assert_eq!(st(&h).get_f_model(), "gpt-y");
    assert!(st(&h).get_model_options().row_count() > 0);
    assert!(!st(&h).get_model_picker_open());
    press(&h.ui, "Salvar provedor");
    h.settle();
    assert_eq!(
        h.fake.last("config.provider_upsert").unwrap().params["provider"]["model"],
        "gpt-y"
    );
}

#[test]
fn model_picker_error_keeps_manual_fallback() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| {
        (c.method == "media.models").then(|| Err("provedor não configurado: openai".to_string()))
    });
    h.ui.window()
        .set_size(slint::LogicalSize::new(1300.0, 3000.0));
    press(&h.ui, "Editar openai");
    press(&h.ui, "Escolher modelo do provedor");
    h.settle();
    assert!(
        st(&h).get_models_error().contains("não configurado"),
        "{}",
        st(&h).get_models_error()
    );
    // Fallback manual continua acessível e salva normalmente.
    press(&h.ui, "Digitar modelo manualmente");
    type_into(&h.ui, "Modelo", "gpt-manual");
    press(&h.ui, "Salvar provedor");
    h.settle();
    assert_eq!(
        h.fake.last("config.provider_upsert").unwrap().params["provider"]["model"],
        "gpt-manual"
    );
}
