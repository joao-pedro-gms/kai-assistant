# Empacotamento (Arch/CachyOS)

## Pré-requisitos

```bash
sudo pacman -S --needed base-devel rust cargo
```

## Gerar o pacote

```bash
cd packaging
chmod +x make-source.sh
./make-source.sh          # cria kai-assistant-0.1.0.tar.gz com o fonte
makepkg -si               # build + instala (roda os testes no check())
```

O `PKGBUILD`:

- compila com `cargo build --release --locked` (workspace inteiro);
- roda `cargo test --workspace` no `check()`;
- instala `kai`, `kai-daemon`, `kai-gui`, a unit `systemd --user`, o `.desktop`, o ícone, a documentação e as licenças (`LICENSE`, `Inter-OFL.txt`, `JetBrainsMono-OFL.txt`);
- declara dependências de GUI (`fontconfig`, `freetype2`, `libxkbcommon`, `wayland`) e opcionais (`pipewire` para áudio da GUI, `kdialog` ou `zenity` para seletor de arquivos);
- não depende de AUR no caminho feliz.

## Depois de instalar

```bash
systemctl --user daemon-reload
systemctl --user enable --now kai-daemon.service   # o pacote NÃO habilita sozinho
kai doctor
```

Config em `~/.config/kai/config.yaml` (gerada no primeiro start com o provedor
mock). Chaves no chaveiro:

```bash
secret-tool store --label="kAI OpenAI" service kai name openai
```

## Notas de hardening

A unit já roda com `NoNewPrivileges`, `ProtectSystem=strict`,
`ProtectHome=read-only` e `ReadWritePaths` restrito a `~/.local/share/kai`,
`~/.config/kai` e `~/.cache/kai`. Se você configurar um workspace fora do home
(ex.: `/srv/repo`), adicione-o em `ReadWritePaths` ou use um drop-in:

```bash
systemctl --user edit kai-daemon.service
```

## Troubleshooting

- **`undefined symbol: sqlite3_*` no link**: o `makepkg` adiciona `-flto=auto` em
  `CFLAGS`/`LDFLAGS`, e o LTO global não combina com o SQLite estático do
  `rusqlite` (feature `bundled`). O `PKGBUILD` já usa `options=('!lto')`; não
  remova essa opção.
- **`cargo test` no `check()` falha por falta de `python3`**: `e2e_mcp` sobe um
  servidor MCP real em Python; `python` já está em `checkdepends`.
- **Daemon não sobe após instalar**: `systemctl --user status kai-daemon` e
  `journalctl --user -u kai-daemon -n 50`. O socket fica em
  `$XDG_RUNTIME_DIR/kai/daemon.sock`; um arquivo órfão é substituído no próximo
  start.
