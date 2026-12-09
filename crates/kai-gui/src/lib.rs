//! kAI GUI em Slint: núcleo testável (estado, intenções, transporte) separado
//! do binário. Ver `docs/adr/0016-gui-slint.md`.

pub mod ui {
    slint::include_modules!();
}

pub mod backend;
