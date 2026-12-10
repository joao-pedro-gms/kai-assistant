//! kai-gui: cliente gráfico do daemon kAI (Slint + Skia).

fn main() -> anyhow::Result<()> {
    let mut socket = kai_client::paths::socket_path();
    let mut explicit_socket = false;
    let mut gallery_dir: Option<std::path::PathBuf> = None;
    let (mut themes, mut widths, mut screens) = (Vec::new(), Vec::new(), Vec::new());
    let list = |v: Option<String>| -> Vec<String> {
        v.unwrap_or_default()
            .split(',')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--socket" => {
                socket = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--socket exige caminho"))?
                    .into();
                explicit_socket = true;
            }
            // Ferramenta de desenvolvimento: capturas PNG da janela real.
            "--gallery" => gallery_dir = args.next().map(Into::into),
            "--themes" => themes = list(args.next()),
            "--widths" => {
                widths = list(args.next())
                    .iter()
                    .filter_map(|w| w.parse().ok())
                    .collect()
            }
            "--screens" => screens = list(args.next()),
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
    let gallery =
        gallery_dir.map(|d| kai_gui::gallery::Gallery::new(d, &themes, &widths, &screens));
    kai_gui::run_app_with_socket(socket, explicit_socket, gallery)
}
