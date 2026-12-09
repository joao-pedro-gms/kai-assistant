//! Sobre: versão (de `daemon.status`, em `AppState.version`), licença e links.
//! Os links abrem pelo `Platform.open-url` do Slint; aqui só avisamos o resultado.

use super::Reply;
use crate::sound::Sfx;
use crate::ui::AboutState;
use crate::{with, Ctx};
use slint::ComponentHandle;
use std::rc::Rc;

pub fn wire(ctx: &Rc<Ctx>) {
    let ui = ctx.ui();
    let st = ui.global::<AboutState>();
    let w = ctx.weak();
    st.on_link_opened(move |url, ok| with(&w, |c| link_opened(c, url.as_str(), ok)));
}

fn link_opened(ctx: &Ctx, url: &str, ok: bool) {
    if ok {
        ctx.toast("info", format!("Abrindo {url} no navegador…"));
    } else {
        ctx.play(Sfx::Error);
        ctx.toast(
            "error",
            format!("Não foi possível abrir o navegador. Endereço: {url}"),
        );
    }
}

#[allow(dead_code)]
pub fn on_enter(_ctx: &Ctx) {}

pub fn on_reply(_ctx: &Ctx, _action: &str, _result: Reply) {}
