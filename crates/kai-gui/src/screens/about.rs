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
    let ui = ctx.ui();
    let st = ui.global::<AboutState>();
    if ok {
        st.set_link_error("".into());
        ctx.toast("info", format!("Abrindo {url} no navegador…"));
    } else {
        st.set_last_link(url.into());
        st.set_link_error(
            format!("{url} — o endereço continua acima para copiar ou abrir manualmente.").into(),
        );
        ctx.play(Sfx::Error);
        ctx.toast(
            "error",
            format!(
                "Não foi possível abrir o navegador. O endereço continua na tela, pronto para copiar: {url}"
            ),
        );
    }
}

#[allow(dead_code)]
pub fn on_enter(_ctx: &Ctx) {}

pub fn on_reply(_ctx: &Ctx, _action: &str, _result: Reply) {}
