fn main() -> anyhow::Result<()> {
    use slint::ComponentHandle;
    let ui = kai_gui::ui::AppWindow::new()?;
    ui.run()?;
    Ok(())
}
