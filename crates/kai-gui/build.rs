fn main() {
    // `fluent` mantém os widgets padrão neutros; o visual de vidro vem dos nossos componentes.
    // Debug info sempre ligado: os testes de comportamento localizam controles pelo
    // rótulo acessível (inclusive em `cargo test --release`, usado pelo PKGBUILD).
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_debug_info(true);
    slint_build::compile_with_config("ui/app.slint", config).expect("compilação do Slint falhou");
}
