//! Geometria: controles visíveis dentro da janela e compositor com largura útil,
//! em várias larguras (pega escala zero, laços de layout e transbordo).

mod common;
use common::{daemon_with_session, sized, H};
use i_slint_backend_testing::ElementHandle;

fn assert_inside(h: &H, width: f32) {
    for t in ["Btn", "IconBtn"] {
        for e in ElementHandle::find_by_element_type_name(&h.ui, t) {
            let p = e.absolute_position();
            let s = e.size();
            let label = e.accessible_label().unwrap_or_default();
            assert!(
                s.width > 0.0 && s.height > 0.0,
                "{label} sem tamanho em {width}"
            );
            assert!(
                p.x >= -0.5 && p.x + s.width <= width + 0.5,
                "{label} fora da janela em {width}: x={} w={}",
                p.x,
                s.width
            );
        }
    }
}

#[test]
fn chat_controls_fit_at_every_width() {
    for width in [420.0, 760.0, 1000.0, 1400.0] {
        let h = H::new();
        sized(&h.ui, width);
        h.fake.respond_with(daemon_with_session());
        h.connect();
        assert_inside(&h, width);
        let input = ElementHandle::find_by_accessible_label(&h.ui, "Mensagem")
            .find(|e| e.accessible_value().is_some())
            .expect("campo de mensagem");
        assert!(
            input.size().width > width * 0.4,
            "compositor estreito demais em {width}: {}",
            input.size().width
        );
    }
}
