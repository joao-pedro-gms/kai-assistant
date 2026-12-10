//! Bandeja do sistema (`StatusNotifierItem` do KDE/freedesktop) via `ksni`.
//!
//! O tray roda em uma thread própria: os callbacks do D-Bus só depositam uma
//! [`Action`] no canal, e a thread de coordenação a entrega à interface pelo
//! *event loop* do Slint. A interface nunca espera pelo D-Bus.
//!
//! Sem `org.kde.StatusNotifierWatcher` (sessão sem host SNI, sandbox, teste) a
//! criação falha: registramos uma única linha e seguimos sem bandeja; o resto da
//! GUI funciona normalmente.

use std::io::Cursor;
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};

/// Ações que o menu (ou o clique no ícone) pede à interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Abrir se estiver oculta, ocultar se estiver visível.
    ToggleWindow,
    /// Mostrar a janela e abrir a tela de estado do daemon.
    OpenDaemon,
    /// Encerrar o aplicativo.
    Quit,
}

enum Msg {
    Action(Action),
    Connected(bool),
    Shutdown,
}

struct Tray {
    tx: Sender<Msg>,
    join: std::thread::JoinHandle<()>,
}

static TRAY: Mutex<Option<Tray>> = Mutex::new(None);

/// Inicia a bandeja em uma thread própria. `dispatch` recebe cada ação já fora
/// do D-Bus (a implementação real reenvia para a thread da interface).
pub fn start<F>(dispatch: F)
where
    F: Fn(Action) + Send + 'static,
{
    shutdown();
    let (tx, rx) = mpsc::channel::<Msg>();
    let thread_tx = tx.clone();
    let join = match std::thread::Builder::new()
        .name("kai-tray".into())
        .spawn(move || {
            let item = KaiTray {
                tx: thread_tx,
                connected: false,
            };
            // `spawn` registra no watcher antes de retornar; o serviço D-Bus em
            // si roda na thread interna do ksni.
            let handle = match ksni::blocking::TrayMethods::spawn(item) {
                Ok(handle) => handle,
                Err(err) => {
                    // Log único: ausência de host SNI não é erro fatal.
                    eprintln!("kai-gui: bandeja indisponível ({err}); seguindo sem tray");
                    return;
                }
            };
            for msg in rx {
                match msg {
                    Msg::Action(action) => dispatch(action),
                    Msg::Connected(connected) => {
                        let _ = handle.update(|item| item.connected = connected);
                    }
                    Msg::Shutdown => break,
                }
            }
            handle.shutdown().wait();
        }) {
        Ok(join) => join,
        Err(err) => {
            eprintln!("kai-gui: não foi possível criar a thread da bandeja ({err})");
            return;
        }
    };
    *TRAY.lock().expect("mutex do tray envenenado") = Some(Tray { tx, join });
}

/// Atualiza o rótulo “Estado do daemon” no menu.
pub fn set_daemon_connected(connected: bool) {
    if let Some(tray) = TRAY.lock().expect("mutex do tray envenenado").as_ref() {
        let _ = tray.tx.send(Msg::Connected(connected));
    }
}

/// Encerra a bandeja e espera a thread terminar (chamado ao fim da GUI).
pub fn shutdown() {
    let tray = TRAY.lock().expect("mutex do tray envenenado").take();
    if let Some(tray) = tray {
        let _ = tray.tx.send(Msg::Shutdown);
        let _ = tray.join.join();
    }
}

struct KaiTray {
    tx: Sender<Msg>,
    connected: bool,
}

impl KaiTray {
    fn send(&self, action: Action) {
        // Canal ilimitado: nunca bloqueia o callback do D-Bus.
        let _ = self.tx.send(Msg::Action(action));
    }

    fn item(&self, label: String, action: Action) -> ksni::MenuItem<Self> {
        let tx = self.tx.clone();
        ksni::menu::StandardItem {
            label,
            activate: Box::new(move |_| {
                let _ = tx.send(Msg::Action(action));
            }),
            ..Default::default()
        }
        .into()
    }
}

impl ksni::Tray for KaiTray {
    fn id(&self) -> String {
        "kai-gui".into()
    }

    fn title(&self) -> String {
        "kAI Assistant".into()
    }

    fn icon_name(&self) -> String {
        "kai".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        icons()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "kAI Assistant".into(),
            description: "Agente de IA local".into(),
            icon_name: "kai".into(),
            icon_pixmap: icons(),
        }
    }

    /// Clique esquerdo no ícone alterna a janela principal.
    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Action::ToggleWindow);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        vec![
            self.item("Abrir/ocultar janela".into(), Action::ToggleWindow),
            self.item(
                if self.connected {
                    "Estado do daemon: conectado".into()
                } else {
                    "Estado do daemon: desconectado".into()
                },
                Action::OpenDaemon,
            ),
            ksni::MenuItem::Separator,
            self.item("Sair".into(), Action::Quit),
        ]
    }
}

/// Ícones embutidos (renderizados de `packaging/kai.svg`), decodificados uma vez.
fn icons() -> Vec<ksni::Icon> {
    static ICONS: OnceLock<Vec<ksni::Icon>> = OnceLock::new();
    ICONS
        .get_or_init(|| {
            [
                include_bytes!("../assets/tray/kai-22.png").as_slice(),
                include_bytes!("../assets/tray/kai-32.png").as_slice(),
                include_bytes!("../assets/tray/kai-64.png").as_slice(),
            ]
            .into_iter()
            .filter_map(decode_icon)
            .collect()
        })
        .clone()
}

/// PNG RGBA → ARGB32 (ordem de bytes da rede), como o SNI exige.
fn decode_icon(bytes: &[u8]) -> Option<ksni::Icon> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (width, height) = (info.width, info.height);
    let pixels = &buf[..info.buffer_size()];
    let mut argb = Vec::with_capacity((width * height * 4) as usize);
    match info.color_type {
        png::ColorType::Rgba => {
            for px in pixels.chunks_exact(4) {
                argb.extend_from_slice(&[px[3], px[0], px[1], px[2]]);
            }
        }
        png::ColorType::Rgb => {
            for px in pixels.chunks_exact(3) {
                argb.extend_from_slice(&[0xff, px[0], px[1], px[2]]);
            }
        }
        _ => return None,
    }
    Some(ksni::Icon {
        width: width as i32,
        height: height as i32,
        data: argb,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ksni::Tray as _;
    use std::time::Duration;

    fn tray() -> (KaiTray, mpsc::Receiver<Msg>) {
        let (tx, rx) = mpsc::channel();
        (
            KaiTray {
                tx,
                connected: false,
            },
            rx,
        )
    }

    fn labels(menu: &[ksni::MenuItem<KaiTray>]) -> Vec<String> {
        menu.iter()
            .filter_map(|item| match item {
                ksni::MenuItem::Standard(item) => Some(item.label.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn embedded_icons_are_argb32() {
        let icons = icons();
        assert_eq!(icons.len(), 3);
        for icon in &icons {
            assert!(icon.width > 0 && icon.height > 0);
            assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);
        }
        assert_eq!(
            icons.iter().map(|i| i.width).collect::<Vec<_>>(),
            [22, 32, 64]
        );
    }

    #[test]
    fn menu_has_the_three_contract_items() {
        let (tray, _rx) = tray();
        let menu = tray.menu();
        assert_eq!(
            labels(&menu),
            [
                "Abrir/ocultar janela",
                "Estado do daemon: desconectado",
                "Sair"
            ]
        );
        let mut tray = tray;
        tray.connected = true;
        assert_eq!(labels(&tray.menu())[1], "Estado do daemon: conectado");
    }

    #[test]
    fn menu_callbacks_send_actions_without_blocking() {
        let (mut tray, rx) = tray();
        for (index, expected) in [
            (0, Action::ToggleWindow),
            (1, Action::OpenDaemon),
            (3, Action::Quit),
        ] {
            let ksni::MenuItem::Standard(item) = &mut tray.menu()[index] else {
                panic!("item {index} não é padrão");
            };
            (item.activate)(&mut tray);
            match rx
                .recv_timeout(Duration::from_secs(1))
                .expect("ação no canal")
            {
                Msg::Action(action) => assert_eq!(action, expected),
                _ => panic!("mensagem inesperada"),
            }
        }
        tray.activate(0, 0);
        match rx
            .recv_timeout(Duration::from_secs(1))
            .expect("ação no canal")
        {
            Msg::Action(action) => assert_eq!(action, Action::ToggleWindow),
            _ => panic!("mensagem inesperada"),
        }
    }
}
