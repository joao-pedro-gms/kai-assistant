//! kai-gui: cliente gráfico do daemon kAI (Slint + Skia).

fn main() -> anyhow::Result<()> {
    let mut socket = kai_client::paths::socket_path();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--socket" => {
                if let Some(p) = args.next() {
                    socket = p.into();
                }
            }
            "-h" | "--help" => {
                println!("kai-gui [--socket CAMINHO]\n\nInterface gráfica do kAI. Conecta ao daemon pelo socket Unix.");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("kai-gui {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            other => anyhow::bail!("argumento desconhecido: {other} (use --help)"),
        }
    }
    kai_gui::run_app(socket)
}
