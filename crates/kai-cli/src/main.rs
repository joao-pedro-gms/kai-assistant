use anyhow::{anyhow, Context, Result};
use clap::{Parser, Subcommand};
use kai_client::{CallError, Client};
use kai_protocol::{methods, ApprovalInfo, EventEnvelope, SessionInfo, TurnInfo};
use serde_json::{json, Value};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(
    name = "kai",
    version,
    about = "kAI Assistant — agente local, daemon central, CLI/TUI"
)]
struct Cli {
    /// Unix socket do daemon (default: $XDG_RUNTIME_DIR/kai/daemon.sock)
    #[arg(long, global = true)]
    socket: Option<PathBuf>,
    /// Saída JSON estável para scripts
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Controla o daemon local
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
    /// Conversa interativa (aceita /approve, /deny, /cancel, /exit)
    Chat {
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        new: bool,
    },
    /// Um turno e sai
    Run {
        // Flags remain flags after the prompt: `kai run "pergunta" --local` must
        // not silently turn `--local` into prompt text.
        #[arg(required = true, num_args = 1..)]
        prompt: Vec<String>,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        local: bool,
        /// Imagem do workspace anexada ao turno (repetível)
        #[arg(long)]
        image: Vec<String>,
        /// Áudio do workspace anexado ao turno (repetível)
        #[arg(long)]
        audio: Vec<String>,
    },
    /// Envia um turno e retorna imediatamente (para scripts)
    Send {
        session_id: String,
        #[arg(required = true, num_args = 1..)]
        prompt: Vec<String>,
        #[arg(long)]
        image: Vec<String>,
        #[arg(long)]
        audio: Vec<String>,
    },
    /// Lista sessões
    Sessions,
    /// Cria/inspeciona sessões
    Session {
        #[command(subcommand)]
        action: SessionAction,
    },
    /// Aprovações pendentes
    Approvals {
        #[command(subcommand)]
        action: ApprovalAction,
    },
    /// Jobs agendados
    Jobs {
        #[command(subcommand)]
        action: JobAction,
    },
    /// Memória de longo prazo
    Memory {
        #[command(subcommand)]
        action: MemoryAction,
    },
    /// Provedores configurados
    Providers,
    /// Ferramentas disponíveis
    Tools,
    /// Diagnóstico completo
    Doctor,
    /// Expõe o daemon como servidor MCP (stdio)
    McpServe,
    /// Otimização de tokens: Ponytail, RTK e Headroom
    Tokens {
        #[command(subcommand)]
        action: Option<TokensAction>,
    },
    /// Mostra como um turno seria roteado (rota, confiança, cadeia)
    Route {
        #[arg(required = true)]
        prompt: Vec<String>,
        #[arg(long)]
        task_type: Option<String>,
        #[arg(long)]
        local_only: bool,
        #[arg(long)]
        no_tools: bool,
        #[arg(long)]
        vision: bool,
        #[arg(long)]
        audio: bool,
        #[arg(long)]
        image_output: bool,
    },
    /// Mídia e modelos: imagem, TTS, transcrição, embeddings, decisões
    Media {
        #[command(subcommand)]
        action: MediaAction,
    },
    /// Interface gráfica (janela Wayland/X11)
    Gui,
    /// Interface TUI
    Tui {
        #[arg(long)]
        session: Option<String>,
    },
    /// Acompanha eventos de uma sessão
    Events {
        session_id: String,
        #[arg(long, default_value_t = 0)]
        after: i64,
    },
    /// Demonstração offline (provedor mock, sem rede)
    Demo,
    /// Configuração efetiva do daemon (sem valores de segredo)
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Segredos no Secret Service (o valor nunca vai na linha de comando)
    Secret {
        #[command(subcommand)]
        action: SecretAction,
    },
    /// Projetos: pastas nomeadas; o ativo define o workspace (ADR-0017)
    Project {
        #[command(subcommand)]
        action: ProjectAction,
    },
    /// Relê o arquivo de configuração e aplica sem reiniciar
    Reload,
    /// Últimos registros de auditoria
    Audit {
        #[arg(long, default_value_t = 50)]
        limit: u64,
    },
}

#[derive(Subcommand)]
enum ProjectAction {
    /// Cadastra (ou atualiza) uma pasta como projeto
    Add {
        path: String,
        #[arg(long)]
        name: Option<String>,
    },
    /// Lista projetos e o ativo
    List,
    /// Ativa um projeto por nome ou pasta
    Use { name: String },
    /// Mostra um projeto (ou o ativo, sem nome)
    Show { name: Option<String> },
    /// Remove um projeto do cadastro
    Remove { name: String },
}

#[derive(Subcommand)]
enum ConfigAction {
    /// Mostra a configuração (JSON); chaves aparecem só como referência
    Show,
}

#[derive(Subcommand)]
enum SecretAction {
    /// Grava um segredo lido do terminal (sem eco) ou do stdin
    Set { name: String },
    /// Remove um segredo
    Rm { name: String },
}

#[derive(Subcommand)]
enum DaemonAction {
    Start,
    Stop,
    Status,
    Logs,
}

#[derive(Subcommand)]
enum SessionAction {
    New {
        title: Vec<String>,
    },
    Show {
        session_id: String,
    },
    Rename {
        session_id: String,
        title: Vec<String>,
    },
}

#[derive(Subcommand)]
enum ApprovalAction {
    List {
        #[arg(long)]
        session: Option<String>,
    },
    Approve {
        approval_id: String,
        /// vale para esta ação apenas (default)
        #[arg(long, conflicts_with_all = ["session_scope", "always"])]
        once: bool,
        #[arg(long)]
        session_scope: bool,
        #[arg(long)]
        always: bool,
    },
    Deny {
        approval_id: String,
    },
}

#[derive(Subcommand)]
enum JobAction {
    List,
    Add {
        #[arg(long)]
        name: String,
        #[arg(long, default_value_t = 3600)]
        every_secs: i64,
        #[arg(long)]
        prompt: String,
        #[arg(long)]
        session: Option<String>,
    },
    Cancel {
        job_id: String,
    },
}

#[derive(Subcommand)]
enum MemoryAction {
    Index,
    Search { query: Vec<String> },
    Add { file: PathBuf },
}

#[derive(Subcommand)]
enum MediaAction {
    /// Lista modelos do provedor (filtro por modalidade de saída)
    Models {
        #[arg(long)]
        provider: Option<String>,
        /// text|image|embeddings|speech|transcription|decisions|rerank|all
        #[arg(long)]
        modality: Option<String>,
        #[arg(long)]
        query: Option<String>,
        #[arg(long, default_value_t = 60)]
        limit: u64,
    },
    /// Gera imagem e salva no workspace
    Image {
        #[arg(required = true)]
        prompt: Vec<String>,
        #[arg(long, default_value = "generated.png")]
        out: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        aspect: Option<String>,
        #[arg(long)]
        resolution: Option<String>,
        #[arg(long)]
        size: Option<String>,
        #[arg(long)]
        quality: Option<String>,
        #[arg(long, default_value_t = 1)]
        n: u64,
        /// Referência image-to-image: URL ou arquivo do workspace (repetível)
        #[arg(long)]
        reference: Vec<String>,
    },
    /// Síntese de voz (TTS) salva no workspace
    Tts {
        #[arg(required = true)]
        text: Vec<String>,
        #[arg(long, default_value = "speech.mp3")]
        out: String,
        #[arg(long)]
        voice: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long, default_value = "mp3")]
        format: String,
        #[arg(long)]
        speed: Option<f32>,
    },
    /// Transcreve um arquivo de áudio do workspace
    Transcribe {
        path: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        language: Option<String>,
        #[arg(long)]
        verbose: bool,
        /// Também grava a transcrição neste arquivo (relativo ao cwd atual)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Descreve uma imagem do workspace com modelo de visão
    Describe {
        path: String,
        prompt: Vec<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        provider: Option<String>,
    },
    /// Pergunta sobre um áudio do workspace a um modelo de áudio
    Listen {
        path: String,
        prompt: Vec<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        provider: Option<String>,
    },
    /// Calcula embeddings de textos
    Embed {
        #[arg(required = true)]
        text: Vec<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        /// Grava {vetores} neste arquivo JSON (relativo ao cwd atual)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Decisões tipadas (OpenRouter Alpha Decisions: noul/choice/score/box)
    Decide {
        /// Arquivo JSON com as perguntas
        #[arg(long, required = true)]
        questions: PathBuf,
        #[arg(long, conflicts_with = "state_file")]
        state_text: Option<String>,
        /// Arquivo com o estado (JSON se parseável, senão texto)
        #[arg(long)]
        state_file: Option<PathBuf>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        provider: Option<String>,
    },
    /// Rerank de documentos (um por linha no arquivo)
    Rerank {
        #[arg(long, required = true)]
        query: String,
        #[arg(long, required = true)]
        docs: PathBuf,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long, default_value_t = 5)]
        top_n: u64,
    },
}

fn attachments_json(images: &[String], audio: &[String]) -> Vec<Value> {
    let mut out = Vec::new();
    for p in images {
        out.push(json!({"kind": "image", "path": p}));
    }
    for p in audio {
        out.push(json!({"kind": "audio", "path": p}));
    }
    out
}

#[derive(Subcommand)]
enum TokensAction {
    /// Estatísticas de economia (ledger local + ganhos do RTK)
    Stats,
    /// Recupera um original comprimido pelo headroom (id)
    Retrieve { id: String },
    /// Instala o venv do Headroom (Python) gerenciado pelo daemon
    HeadroomInstall,
    /// Instala a skill Ponytail no diretório de skills
    PonytailInstall,
}

fn connect(socket: Option<PathBuf>) -> Result<Client> {
    let path = socket.unwrap_or_else(kai_client::paths::socket_path);
    if !path.exists() {
        spawn_daemon()?;
        for _ in 0..60 {
            if path.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Client::connect(&path).with_context(|| {
        format!(
            "não consegui conectar em {}. Inicie com `kai daemon start` e veja `kai daemon logs`.",
            path.display()
        )
    })
}

fn spawn_daemon() -> Result<()> {
    let me = std::env::current_exe()?;
    let candidates = [
        me.parent().map(|p| p.join("kai-daemon")),
        Some(PathBuf::from("kai-daemon")),
    ];
    for cand in candidates.into_iter().flatten() {
        if cand.exists() || cand == *"kai-daemon" {
            let child = std::process::Command::new(&cand)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            if child.is_ok() {
                return Ok(());
            }
        }
    }
    Err(anyhow!(
        "binário kai-daemon não encontrado ao lado de `kai` nem no PATH"
    ))
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let json = cli.json;
    let socket = cli.socket.clone();
    let result = match cli.cmd {
        Cmd::Daemon { action } => daemon_cmd(action, socket, json),
        Cmd::Chat { session, new } => chat(socket, session, new),
        Cmd::Run {
            prompt,
            session,
            local,
            image,
            audio,
        } => run_once(
            socket,
            prompt.join(" "),
            session,
            json,
            local,
            attachments_json(&image, &audio),
        ),
        Cmd::Send {
            session_id,
            prompt,
            image,
            audio,
        } => {
            let c = connect(socket)?;
            let mut params =
                json!({"session_id": session_id, "prompt": prompt.join(" "), "local_only": false});
            let att = attachments_json(&image, &audio);
            if !att.is_empty() {
                params["attachments"] = Value::Array(att);
            }
            let v = c.call(methods::SESSION_SEND, params)?;
            print_json_or(&v, json, |v| {
                println!("{}", v["run_id"].as_str().unwrap_or(""))
            });
            Ok(())
        }
        Cmd::Tokens { action } => tokens_cmd(action, socket, json),
        Cmd::Route {
            prompt,
            task_type,
            local_only,
            no_tools,
            vision,
            audio,
            image_output,
        } => {
            let c = connect(socket)?;
            require_local_capability(&c, local_only)?;
            let v = c.call(
                methods::ROUTING_EXPLAIN,
                json!({
                    "prompt": prompt.join(" "),
                    "task_type": task_type,
                    "local_only": local_only,
                    "needs_tools": !no_tools,
                    "needs_vision": vision,
                    "needs_audio_input": audio,
                    "needs_image_output": image_output
                }),
            )?;
            print_json_or(&v, json, |v| {
                if local_only {
                    println!("modo: somente local");
                }
                println!(
                    "rota: {} (fonte: {}, confiança: {:.2})",
                    v["route"].as_str().unwrap_or(""),
                    v["source"].as_str().unwrap_or(""),
                    v["confidence"].as_f64().unwrap_or(0.0)
                );
                if let Some(effort) = v["effort"].as_str().filter(|e| !e.is_empty()) {
                    println!("esforço: {effort}");
                }
                let chain = v["chain"].as_array().cloned().unwrap_or_default();
                if chain.is_empty() {
                    println!("cadeia: (vazia — o turno falharia fechado)");
                } else {
                    let rendered: Vec<String> = chain
                        .iter()
                        .map(|t| {
                            format!(
                                "{}:{}",
                                t["provider"].as_str().unwrap_or(""),
                                t["model"].as_str().unwrap_or("")
                            )
                        })
                        .collect();
                    println!("cadeia: {}", rendered.join(" -> "));
                }
                if !v["detail"].is_null() {
                    println!(
                        "detalhe: {}",
                        serde_json::to_string(&v["detail"]).unwrap_or_default()
                    );
                }
            });
            Ok(())
        }
        Cmd::Media { action } => media_cmd(action, socket, json),
        Cmd::Sessions => list_sessions(socket, json),
        Cmd::Session { action } => session_cmd(action, socket, json),
        Cmd::Approvals { action } => approval_cmd(action, socket, json),
        Cmd::Jobs { action } => job_cmd(action, socket, json),
        Cmd::Memory { action } => memory_cmd(action, socket, json),
        Cmd::Providers => {
            let c = connect(socket)?;
            print_json_or(&c.call(methods::PROVIDER_LIST, json!({}))?, json, |v| {
                for p in v.as_array().cloned().unwrap_or_default() {
                    println!(
                        "{:<16} {}",
                        p["name"].as_str().unwrap_or(""),
                        p["kind"].as_str().unwrap_or("")
                    );
                }
            });
            Ok(())
        }
        Cmd::Tools => {
            let c = connect(socket)?;
            print_json_or(&c.call(methods::TOOL_LIST, json!({}))?, json, |v| {
                for t in v.as_array().cloned().unwrap_or_default() {
                    println!(
                        "{:<28} {}",
                        t["name"].as_str().unwrap_or(""),
                        t["description"].as_str().unwrap_or("")
                    );
                }
            });
            Ok(())
        }
        Cmd::Doctor => doctor(socket, json),
        Cmd::McpServe => {
            let c = connect(socket)?;
            let expose = std::env::var("KAI_MCP_EXPOSE_ASK")
                .map(|v| v == "1" || v == "true")
                .unwrap_or(false);
            kai_mcp::serve_stdio(c, expose)
        }
        Cmd::Gui => gui_cmd(),
        Cmd::Tui { session } => tui(socket, session),
        Cmd::Events { session_id, after } => events(socket, session_id, after, json),
        Cmd::Demo => demo(socket),
        Cmd::Config {
            action: ConfigAction::Show,
        } => {
            let c = connect(socket)?;
            let v = c.call(methods::CONFIG_GET, json!({}))?;
            println!("{}", serde_json::to_string_pretty(&v)?);
            Ok(())
        }
        Cmd::Project { action } => project_cmd(action, socket, json),
        Cmd::Secret { action } => secret_cmd(action, socket, json),
        Cmd::Reload => {
            let c = connect(socket)?;
            let v = c.call(methods::DAEMON_RELOAD, json!({}))?;
            print_json_or(&v, json, |v| {
                println!("configuração recarregada");
                print_warnings(v);
                print_restart_required(v);
            });
            Ok(())
        }
        Cmd::Audit { limit } => {
            let c = connect(socket)?;
            let v = c.call(methods::AUDIT_LIST, json!({"limit": limit}))?;
            print_json_or(&v, json, |v| {
                for a in v.as_array().cloned().unwrap_or_default() {
                    println!(
                        "{}  {:<14} {:<14} {:<16} {}",
                        a["ts"].as_str().unwrap_or(""),
                        a["actor"].as_str().unwrap_or(""),
                        a["decision"].as_str().unwrap_or(""),
                        truncate(a["action_id"].as_str().unwrap_or(""), 16),
                        truncate(
                            &serde_json::to_string(&a["detail"]).unwrap_or_default(),
                            100
                        )
                    );
                }
            });
            Ok(())
        }
    };
    if let Err(e) = result {
        eprintln!("kai: {e}");
        std::process::exit(1);
    }
    Ok(())
}

fn print_warnings(v: &Value) {
    for w in v["warnings"].as_array().cloned().unwrap_or_default() {
        println!("aviso: {}", w.as_str().unwrap_or(""));
    }
}

fn print_restart_required(v: &Value) {
    let list: Vec<String> = v["restart_required"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect();
    if !list.is_empty() {
        println!(
            "reinicie o daemon para aplicar: {} (`kai daemon stop` e `kai daemon start`)",
            list.join(", ")
        );
    }
}

fn project_cmd(action: ProjectAction, socket: Option<PathBuf>, json: bool) -> Result<()> {
    let c = connect(socket)?;
    match action {
        ProjectAction::Add { path, name } => {
            let v = c.call(methods::PROJECT_ADD, json!({"path": path, "name": name}))?;
            print_json_or(&v, json, |v| {
                println!(
                    "projeto '{}' -> {}",
                    v["project"]["name"].as_str().unwrap_or(""),
                    v["project"]["path"].as_str().unwrap_or("")
                );
                print_warnings(v);
            });
        }
        ProjectAction::List => {
            let v = c.call(methods::PROJECT_LIST, json!({}))?;
            print_json_or(&v, json, |v| {
                let list = v["projects"].as_array().cloned().unwrap_or_default();
                if list.is_empty() {
                    println!("(nenhum projeto cadastrado; use `kai project add <pasta>`)");
                }
                for p in list {
                    let active = if p["active"].as_bool().unwrap_or(false) {
                        " (ativo)"
                    } else {
                        ""
                    };
                    println!(
                        "{} -> {}{}",
                        p["name"].as_str().unwrap_or(""),
                        p["path"].as_str().unwrap_or(""),
                        active
                    );
                }
                println!("workspace: {}", v["workspace"].as_str().unwrap_or(""));
            });
        }
        ProjectAction::Use { name } => {
            let v = c.call(methods::PROJECT_USE, json!({"name": name}))?;
            print_json_or(&v, json, |v| {
                println!(
                    "projeto ativo: {} (workspace {})",
                    v["active_project"].as_str().unwrap_or(""),
                    v["workspace"].as_str().unwrap_or("")
                );
                print_warnings(v);
            });
        }
        ProjectAction::Show { name } => {
            let v = c.call(methods::PROJECT_SHOW, json!({"name": name}))?;
            print_json_or(&v, json, |v| {
                println!(
                    "{} -> {}{}",
                    v["name"].as_str().unwrap_or(""),
                    v["path"].as_str().unwrap_or(""),
                    if v["active"].as_bool().unwrap_or(false) {
                        " (ativo)"
                    } else {
                        ""
                    }
                );
            });
        }
        ProjectAction::Remove { name } => {
            let v = c.call(methods::PROJECT_REMOVE, json!({"name": name}))?;
            print_json_or(&v, json, |v| {
                println!(
                    "projeto '{}' removido",
                    v["removed"].as_str().unwrap_or(&name)
                );
                print_warnings(v);
            });
        }
    }
    Ok(())
}

/// Comando `/...` que o chat da CLI não conhece: palavra única, só letras e
/// hífen depois da barra (um caminho colado como `/home/user/...` não cai
/// aqui). Comandos conhecidos — inclusive os locais do chat e `/skill`,
/// que o daemon expande — nunca são "desconhecidos".
fn is_unknown_slash_command(input: &str) -> bool {
    let Some(word) = input.split_whitespace().next() else {
        return false;
    };
    let Some(cmd) = word.strip_prefix('/') else {
        return false;
    };
    if cmd.is_empty() || !cmd.chars().all(|c| c.is_ascii_alphabetic() || c == '-') {
        return false;
    }
    !matches!(
        word,
        "/help"
            | "/skills"
            | "/projects"
            | "/skill"
            | "/approve"
            | "/deny"
            | "/cancel"
            | "/exit"
            | "/quit"
            | "/attach"
            | "/detach"
            | "/approvals"
    )
}

const CHAT_HELP: &str = r#"Comandos locais (não chamam o modelo):
  /help                  esta ajuda
  /skills                índice de skills (corpo sob demanda)
  /projects              projetos e o ativo
  /approve <id> [uma-vez|sempre|sessao], /deny <id>
  /cancel                solicitar cancelamento durante a execução
  /draft                 mostrar a mensagem ainda não enviada
  /draft <texto>         editar a mensagem antes de reenviar
  /retry                 enviar o rascunho explicitamente
  /reconnect             verificar conexão e última entrega, sem reenviar
  /attach <arquivo>, /detach, /approvals, /exit
Resolvidos pelo daemon antes do envio:
  /skill <nome> <resto...>   injeta o corpo da skill neste turno
  @caminho/arquivo           anexa o arquivo delimitado (máx. 16 KiB)
  @caminho/pasta             lista a pasta (1 nível, máx. 200 entradas)
  @skill:<nome>              injeta o corpo da skill
  @project:<nome>            lista a pasta do projeto
  \@                         @ literal"#;

fn secret_cmd(action: SecretAction, socket: Option<PathBuf>, json: bool) -> Result<()> {
    match action {
        SecretAction::Set { name } => {
            let value = read_secret_value(&name)?;
            if value.is_empty() {
                return Err(anyhow!("valor vazio; nada gravado"));
            }
            let c = connect(socket)?;
            let v = c.call(methods::SECRET_SET, json!({"name": name, "value": value}))?;
            drop(value);
            print_json_or(&v, json, |v| {
                println!("segredo '{name}' configurado");
                print_warnings(v);
            });
        }
        SecretAction::Rm { name } => {
            let c = connect(socket)?;
            let v = c.call(methods::SECRET_DELETE, json!({"name": name}))?;
            print_json_or(&v, json, |_| println!("segredo '{name}' removido"));
        }
    }
    Ok(())
}

/// Remove só a quebra de linha final (de `echo` ou do Enter).
fn strip_newline(mut s: String) -> String {
    if s.ends_with('\n') {
        s.pop();
        if s.ends_with('\r') {
            s.pop();
        }
    }
    s
}

/// Lê o valor do segredo: do terminal sem eco, ou do stdin quando redirecionado.
fn read_secret_value(name: &str) -> Result<String> {
    use std::io::{IsTerminal, Read};
    if !std::io::stdin().is_terminal() {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        return Ok(strip_newline(buf));
    }
    let tty_in = std::fs::File::open("/dev/tty").context("abrir /dev/tty")?;
    let stty = |arg: &str| -> Result<()> {
        let ok = std::process::Command::new("stty")
            .arg(arg)
            .stdin(std::fs::File::open("/dev/tty")?)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            Ok(())
        } else {
            Err(anyhow!("não consegui desligar o eco do terminal (stty)"))
        }
    };
    eprint!("valor de '{name}' (não aparece na tela): ");
    std::io::stderr().flush().ok();
    stty("-echo")?;
    let mut line = String::new();
    let res = std::io::BufReader::new(tty_in).read_line(&mut line);
    let restored = stty("echo");
    eprintln!();
    res?;
    restored?;
    Ok(strip_newline(line))
}

fn print_json_or(v: &Value, json: bool, human: impl FnOnce(&Value)) {
    if json {
        println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
    } else {
        human(v);
    }
}

fn media_call(socket: Option<PathBuf>, method: &str, params: Value, json: bool) -> Result<Value> {
    let c = connect(socket)?;
    let v = c.call(method, params)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&v)?);
    } else if let Some(text) = v.get("text").and_then(|t| t.as_str()) {
        if !text.is_empty() {
            println!("{text}");
        }
    }
    Ok(v)
}

fn media_cmd(action: MediaAction, socket: Option<PathBuf>, json: bool) -> Result<()> {
    match action {
        MediaAction::Models {
            provider,
            modality,
            query,
            limit,
        } => {
            media_call(
                socket,
                methods::MEDIA_MODELS,
                json!({
                    "provider": provider, "modality": modality, "query": query, "limit": limit
                }),
                json,
            )?;
        }
        MediaAction::Image {
            prompt,
            out,
            model,
            provider,
            aspect,
            resolution,
            size,
            quality,
            n,
            reference,
        } => {
            let refs: Vec<Value> = reference.iter().map(|r| json!(r)).collect();
            let _ = media_call(
                socket,
                methods::MEDIA_IMAGE,
                json!({
                    "prompt": prompt.join(" "), "out": out, "model": model, "provider": provider,
                    "aspect_ratio": aspect, "resolution": resolution, "size": size, "quality": quality,
                    "n": n, "references": refs
                }),
                json,
            )?;
        }
        MediaAction::Tts {
            text,
            out,
            voice,
            model,
            provider,
            format,
            speed,
        } => {
            let _ = media_call(
                socket,
                methods::MEDIA_TTS,
                json!({
                    "text": text.join(" "), "out": out, "voice": voice, "model": model,
                    "provider": provider, "format": format, "speed": speed
                }),
                json,
            )?;
        }
        MediaAction::Transcribe {
            path,
            model,
            provider,
            language,
            verbose,
            out,
        } => {
            let c = connect(socket)?;
            let v = c.call(methods::MEDIA_TRANSCRIBE, json!({
                "path": path, "model": model, "provider": provider, "language": language, "verbose": verbose
            }))?;
            let text = v["text"].as_str().unwrap_or("").to_string();
            if let Some(out) = out {
                std::fs::write(&out, &text).with_context(|| format!("gravar {}", out.display()))?;
                println!("transcrição gravada em {}", out.display());
            } else if json {
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                println!("{text}");
            }
        }
        MediaAction::Describe {
            path,
            prompt,
            model,
            provider,
        } => {
            let _ = media_call(
                socket,
                methods::MEDIA_DESCRIBE,
                json!({
                    "path": path,
                    "prompt": if prompt.is_empty() { None } else { Some(prompt.join(" ")) },
                    "model": model, "provider": provider
                }),
                json,
            )?;
        }
        MediaAction::Listen {
            path,
            prompt,
            model,
            provider,
        } => {
            let _ = media_call(
                socket,
                methods::MEDIA_LISTEN,
                json!({
                    "path": path,
                    "prompt": if prompt.is_empty() { None } else { Some(prompt.join(" ")) },
                    "model": model, "provider": provider
                }),
                json,
            )?;
        }
        MediaAction::Embed {
            text,
            model,
            provider,
            out,
        } => {
            let c = connect(socket)?;
            let v = c.call(
                methods::MEDIA_EMBED,
                json!({
                    "text": text.join(" "), "model": model, "provider": provider
                }),
            )?;
            if let Some(out) = out {
                let payload = json!({"model": v["model"], "provider": v["provider"], "vectors": v["vectors"]});
                std::fs::write(&out, serde_json::to_string_pretty(&payload)?)
                    .with_context(|| format!("gravar {}", out.display()))?;
                println!(
                    "{} embeddings (dim {}) gravados em {}",
                    v["count"],
                    v["dim"],
                    out.display()
                );
            } else if json {
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                println!(
                    "{} embedding(s), dimensão {}, prévia: {}",
                    v["count"], v["dim"], v["preview"]
                );
            }
        }
        MediaAction::Decide {
            questions,
            state_text,
            state_file,
            model,
            provider,
        } => {
            let qtext = std::fs::read_to_string(&questions)
                .with_context(|| format!("ler perguntas {}", questions.display()))?;
            let questions_v: Value = serde_json::from_str(&qtext)
                .with_context(|| format!("{} não é JSON válido", questions.display()))?;
            let state: Value = if let Some(f) = &state_file {
                let raw = std::fs::read_to_string(f)
                    .with_context(|| format!("ler estado {}", f.display()))?;
                serde_json::from_str(&raw).unwrap_or_else(|_| json!(raw))
            } else {
                json!(state_text.unwrap_or_default())
            };
            let _ = media_call(
                socket,
                methods::MEDIA_DECIDE,
                json!({
                    "questions": questions_v, "state": state, "model": model, "provider": provider
                }),
                json,
            )?;
        }
        MediaAction::Rerank {
            query,
            docs,
            model,
            provider,
            top_n,
        } => {
            let raw = std::fs::read_to_string(&docs)
                .with_context(|| format!("ler documentos {}", docs.display()))?;
            let documents: Vec<String> = raw
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| l.to_string())
                .collect();
            let _ = media_call(
                socket,
                methods::MEDIA_RERANK,
                json!({
                    "query": query, "documents": documents, "model": model, "provider": provider, "top_n": top_n
                }),
                json,
            )?;
        }
    }
    Ok(())
}

fn tokens_cmd(action: Option<TokensAction>, socket: Option<PathBuf>, json: bool) -> Result<()> {
    let c = connect(socket)?;
    match action.unwrap_or(TokensAction::Stats) {
        TokensAction::Stats => {
            let v = c.call(methods::TOKENS_STATS, json!({}))?;
            print_json_or(&v, json, |v| {
                println!("otimização de tokens");
                println!("  ponytail:  {}", v["ponytail"].as_str().unwrap_or(""));
                let rtk = &v["rtk"];
                println!(
                    "  rtk:       mode={} found={} {}",
                    rtk["mode"].as_str().unwrap_or(""),
                    rtk["found"],
                    rtk["version"].as_str().unwrap_or("")
                );
                if let Some(gain) = rtk["gain"].as_object() {
                    let sum = &gain["summary"];
                    println!(
                        "             rtk poupou {} tok em {} comandos ({}%)",
                        sum["total_saved"],
                        sum["total_commands"],
                        sum["avg_savings_pct"]
                            .as_f64()
                            .map(|x| format!("{x:.1}"))
                            .unwrap_or_default()
                    );
                }
                let hr = &v["headroom"];
                println!(
                    "  headroom:  mode={} min={} tok externo={}",
                    hr["mode"].as_str().unwrap_or(""),
                    hr["min_tokens"],
                    hr["external_available"]
                );
                let sav = &v["savings"];
                println!(
                    "  ledger:    {} -> {} tok (economizados {} em {} eventos, CCR: {} originais)",
                    sav["total_before"],
                    sav["total_after"],
                    sav["total_saved"],
                    sav["events"],
                    sav["ccr_stored"]
                );
                if let Some(by_kind) = sav["by_kind"].as_object() {
                    for (kind, st) in by_kind {
                        println!(
                            "             {kind}: {} tok em {} eventos",
                            st["saved"], st["events"]
                        );
                    }
                }
            });
        }
        TokensAction::Retrieve { id } => {
            let v = c.call(methods::TOKENS_RETRIEVE, json!({"id": id}))?;
            print_json_or(&v, json, |v| {
                println!("{}", v["original"].as_str().unwrap_or(""));
            });
        }
        TokensAction::HeadroomInstall => {
            let v = c.call(methods::TOKENS_HEADROOM_INSTALL, json!({}))?;
            print_json_or(&v, json, |v| {
                println!("headroom instalado: {}", v["python"].as_str().unwrap_or(""));
            });
        }
        TokensAction::PonytailInstall => {
            let v = c.call(methods::TOKENS_PONYTAIL_INSTALL, json!({}))?;
            print_json_or(&v, json, |v| {
                println!(
                    "skill ponytail instalada em {} ({} skills ativas)",
                    v["path"].as_str().unwrap_or(""),
                    v["skills"]
                );
            });
        }
    }
    Ok(())
}

fn daemon_cmd(action: DaemonAction, socket: Option<PathBuf>, json: bool) -> Result<()> {
    let path = socket
        .clone()
        .unwrap_or_else(kai_client::paths::socket_path);
    match action {
        DaemonAction::Start => {
            if path.exists() {
                match Client::connect(&path) {
                    Ok(c) => {
                        let s = c.status()?;
                        println!("daemon já em execução (pid {})", s["pid"]);
                        return Ok(());
                    }
                    Err(_) => {
                        let _ = std::fs::remove_file(&path);
                    }
                }
            }
            spawn_daemon()?;
            for _ in 0..60 {
                if let Ok(c) = Client::connect(&path) {
                    let s = c.status()?;
                    println!(
                        "daemon iniciado (pid {}, socket {})",
                        s["pid"],
                        path.display()
                    );
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(anyhow!("daemon não subiu; verifique `kai daemon logs`"))
        }
        DaemonAction::Stop => {
            if let Ok(c) = Client::connect(&path) {
                if c.call(methods::SHUTDOWN, json!({})).is_ok() {
                    for _ in 0..40 {
                        if !path.exists() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    println!("daemon encerrado");
                    return Ok(());
                }
            }
            // Prefer systemd when the unit exists, otherwise signal the process.
            let systemd = std::process::Command::new("systemctl")
                .args(["--user", "stop", "kai-daemon.service"])
                .output();
            if let Ok(o) = systemd {
                if o.status.success() {
                    println!("daemon parado via systemd");
                    return Ok(());
                }
            }
            let out = std::process::Command::new("pkill")
                .args(["-f", "kai-daemon"])
                .status();
            match out {
                Ok(s) if s.success() => {
                    println!("daemon encerrado");
                    Ok(())
                }
                _ => Err(anyhow!("nenhum daemon em execução (ou pkill indisponível)")),
            }
        }
        DaemonAction::Status => {
            let c = connect(socket)?;
            let s = c.status()?;
            print_json_or(&s, json, |v| {
                println!("kAI daemon {}", v["version"].as_str().unwrap_or(""));
                println!("  pid:       {}", v["pid"]);
                println!("  socket:    {}", v["socket"].as_str().unwrap_or(""));
                println!("  workspace: {}", v["workspace"].as_str().unwrap_or(""));
                println!("  uptime:    {}s", v["uptime_secs"]);
                println!("  sessões:   {}", v["counts"]["sessions"]);
                println!("  ações:     {}", v["counts"]["actions"]);
                println!("  pendentes: {}", v["counts"]["pending_approvals"]);
            });
            Ok(())
        }
        DaemonAction::Logs => {
            let status = std::process::Command::new("journalctl")
                .args([
                    "--user",
                    "-u",
                    "kai-daemon.service",
                    "-n",
                    "80",
                    "--no-pager",
                ])
                .status();
            if status.is_ok() {
                Ok(())
            } else {
                Err(anyhow!(
                    "journalctl indisponível; rode o daemon em foreground para ver logs"
                ))
            }
        }
    }
}

fn pick_session(c: &Client, explicit: Option<String>) -> Result<SessionInfo> {
    if let Some(id) = explicit {
        let v = c.call(methods::SESSION_GET, json!({"session_id": id}))?;
        let s: SessionInfo = serde_json::from_value(v["session"].clone())?;
        return Ok(s);
    }
    let v = c.call(methods::SESSION_LIST, json!({}))?;
    let list: Vec<SessionInfo> = serde_json::from_value(v)?;
    if let Some(s) = list.into_iter().next() {
        return Ok(s);
    }
    let v = c.call(methods::SESSION_CREATE, json!({"title": "primeira sessão"}))?;
    Ok(serde_json::from_value(v)?)
}

fn run_once(
    socket: Option<PathBuf>,
    prompt: String,
    session: Option<String>,
    json: bool,
    local_only: bool,
    attachments: Vec<Value>,
) -> Result<()> {
    let c = connect(socket)?;
    require_local_capability(&c, local_only)?;
    let s = pick_session(&c, session)?;
    let mut params = json!({"session_id": s.id, "prompt": prompt, "local_only": local_only});
    if !attachments.is_empty() {
        params["attachments"] = Value::Array(attachments);
    }
    let v = c.call(methods::ASK, params)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&v)?);
    } else {
        println!(
            "{}",
            kai_widgets::to_plain(v["text"].as_str().unwrap_or(""))
        );
    }
    Ok(())
}

fn require_local_capability(c: &Client, required: bool) -> Result<()> {
    if required && c.status()?["capabilities"]["local_only"].as_bool() != Some(true) {
        anyhow::bail!("o daemon não confirma suporte ao modo somente local; execução recusada");
    }
    Ok(())
}

fn chat(socket: Option<PathBuf>, session: Option<String>, new: bool) -> Result<()> {
    let mut c = connect(socket.clone())?;
    let s = if new {
        let v = c.call(methods::SESSION_CREATE, json!({"title": "chat"}))?;
        serde_json::from_value::<SessionInfo>(v)?
    } else {
        pick_session(&c, session)?
    };
    println!("kAI Assistant — sessão {} ({})", s.id, s.title);
    let v = c.call(methods::SESSION_GET, json!({"session_id": s.id}))?;
    let turns: Vec<TurnInfo> = serde_json::from_value(v["turns"].clone())?;
    for t in &turns {
        println!(
            "\n[{}] {}",
            t.role,
            format_turn_content(&t.role, &t.content)
        );
    }
    println!("\nDigite sua mensagem. /help para comandos; /cancel durante a execução.");
    let mut pending_attachments: Vec<Value> = Vec::new();
    let mut draft = None::<String>;
    let mut uncertain = None::<String>;
    let mut request_number = 0u64;
    let interactive = std::io::stdin().is_terminal();
    let lines = chat_input();
    let mut waiting = None;
    loop {
        print!("\nvocê> ");
        std::io::stdout().flush()?;
        let line = match waiting.take() {
            Some(line) => line,
            None => match lines.recv() {
                Ok(line) => line?.0,
                Err(_) => break,
            },
        };
        let input = line.trim().to_string();
        if input.is_empty() {
            continue;
        }
        if input == "/exit" || input == "/quit" {
            break;
        }
        if let Some(rest) = input.strip_prefix("/approve ") {
            if !interactive {
                println!("aprovação exige um terminal interativo");
                continue;
            }
            let Some((id, scope)) = approval_command(rest) else {
                println!("uso: /approve <id> [uma-vez|sessao|sempre]");
                continue;
            };
            match c.call(
                methods::APPROVAL_DECIDE,
                json!({"approval_id": id, "decision": "approve", "scope": scope}),
            ) {
                Ok(_) => println!("aprovado ({scope})"),
                Err(e) => println!("falhou: {e}"),
            }
            continue;
        }
        if let Some(id) = input.strip_prefix("/deny ") {
            match c.call(
                methods::APPROVAL_DECIDE,
                json!({"approval_id": id.trim(), "decision": "deny"}),
            ) {
                Ok(_) => println!("negado"),
                Err(e) => println!("falhou: {e}"),
            }
            continue;
        }
        if let Some(path) = input.strip_prefix("/attach ") {
            let path = path.trim();
            let kind = if path
                .rsplit('.')
                .next()
                .map(|e| {
                    matches!(
                        e.to_lowercase().as_str(),
                        "png" | "jpg" | "jpeg" | "webp" | "gif"
                    )
                })
                .unwrap_or(false)
            {
                "image"
            } else {
                "audio"
            };
            pending_attachments.push(json!({"kind": kind, "path": path}));
            println!("anexo enfileirado para a próxima mensagem: {path}");
            continue;
        }
        if input == "/detach" {
            pending_attachments.clear();
            println!("anexos limpos");
            continue;
        }
        if input == "/cancel" {
            request_cancel(&c, &s.id, None);
            continue;
        }
        if input == "/approvals" {
            let list: Vec<ApprovalInfo> = match c
                .call(methods::APPROVAL_LIST, json!({"session_id": s.id}))
                .and_then(|v| Ok(serde_json::from_value(v)?))
            {
                Ok(list) => list,
                Err(error) => {
                    println!("falhou: {error}");
                    continue;
                }
            };
            if list.is_empty() {
                println!("nenhuma aprovação pendente");
            }
            for a in list {
                println!("{}  {}  [{}]", a.id, a.summary, a.tool);
            }
            continue;
        }
        if input == "/help" {
            println!("\n{CHAT_HELP}");
            continue;
        }
        if input == "/reconnect" {
            match connect(socket.clone()).and_then(|client| {
                let state = client.call(methods::SESSION_GET, json!({"session_id": s.id}))?;
                Ok((client, state))
            }) {
                Ok((client, state)) => {
                    c = client;
                    let run = &state["run"];
                    if let Some(id) = uncertain.take() {
                        if run["request_id"].as_str() == Some(&id) {
                            pending_attachments.clear();
                            draft = None;
                            println!("envio confirmado");
                        } else {
                            println!("envio não confirmado; revise o histórico antes de /retry");
                        }
                    }
                    if let Some(status) = run["status"].as_str() {
                        println!("última execução: {status}");
                        if matches!(status, "running" | "cancelling") {
                            if let Some(id) = run["run_id"].as_str() {
                                waiting = stream_events(&c, &s.id, id, interactive, &lines)?;
                            }
                        }
                    }
                }
                Err(error) => println!("falhou: {error}"),
            }
            continue;
        }
        if input == "/draft" {
            println!("{}", draft.as_deref().unwrap_or("(sem rascunho)"));
            continue;
        }
        if let Some(text) = input.strip_prefix("/draft ") {
            if uncertain.is_some() {
                println!("verifique a entrega com /reconnect antes de alterar o rascunho");
            } else {
                draft = Some(text.to_owned());
            }
            continue;
        }
        if input == "/skills" {
            match c.call(methods::SKILLS_LIST, json!({})) {
                Ok(v) => {
                    let list = v.as_array().cloned().unwrap_or_default();
                    if list.is_empty() {
                        println!("(nenhuma skill cadastrada)");
                    }
                    for sk in list {
                        println!(
                            "- {} (tarefa: {}): {}",
                            sk["name"].as_str().unwrap_or(""),
                            sk["task_type"].as_str().unwrap_or("geral"),
                            sk["description"].as_str().unwrap_or("")
                        );
                    }
                }
                Err(e) => println!("falhou: {e}"),
            }
            continue;
        }
        if input == "/projects" {
            match c.call(methods::PROJECT_LIST, json!({})) {
                Ok(v) => {
                    let list = v["projects"].as_array().cloned().unwrap_or_default();
                    if list.is_empty() {
                        println!("(nenhum projeto cadastrado; use `kai project add <pasta>`)");
                    }
                    for p in list {
                        let active = if p["active"].as_bool().unwrap_or(false) {
                            " (ativo)"
                        } else {
                            ""
                        };
                        println!(
                            "{} -> {}{}",
                            p["name"].as_str().unwrap_or(""),
                            p["path"].as_str().unwrap_or(""),
                            active
                        );
                    }
                    println!("workspace: {}", v["workspace"].as_str().unwrap_or(""));
                }
                Err(e) => println!("falhou: {e}"),
            }
            continue;
        }
        if input != "/retry" && is_unknown_slash_command(&input) {
            let word = input.split_whitespace().next().unwrap_or(&input);
            println!(
                "comando desconhecido: {word}. Disponíveis: /help, /skills, /projects, \
                 /skill <nome> <resto>, /approve, /deny, /cancel, /attach, /detach, /approvals, /draft, /retry, /reconnect, /exit"
            );
            continue;
        }
        if uncertain.is_some() {
            println!("entrega anterior incerta; use /reconnect antes de enviar");
            continue;
        }
        if input != "/retry" {
            draft = Some(input);
        }
        let Some(text) = draft.as_deref() else {
            println!("sem rascunho");
            continue;
        };
        request_number += 1;
        let request_id = format!("{}:{request_number}", c.client_id);
        let mut params = json!({"session_id": s.id, "prompt": text, "local_only": false, "request_id": request_id});
        if !pending_attachments.is_empty() {
            params["attachments"] = Value::Array(pending_attachments.clone());
        }
        let run = match c.call_timeout(methods::SESSION_SEND, params, Duration::from_secs(15)) {
            Ok(run) => run,
            Err(error) => {
                if matches!(
                    error.downcast_ref(),
                    Some(CallError::DeliveryUncertain | CallError::Timeout)
                ) {
                    uncertain = Some(request_id);
                }
                println!("falha ao enviar: {error}. Mensagem e anexos preservados; /draft, /retry ou /reconnect.");
                continue;
            }
        };
        draft = None;
        pending_attachments.clear();
        let run_id = run["run_id"].as_str().unwrap_or("").to_string();
        if run_id.is_empty() {
            // Resposta local sem run (ex.: texto de ajuda de um daemon novo).
            if let Some(text) = run["text"].as_str() {
                println!("\n{text}");
            }
            continue;
        }
        waiting = stream_events(&c, &s.id, &run_id, interactive, &lines)?;
    }
    Ok(())
}

type ChatInput = Receiver<std::io::Result<(String, Instant)>>;

fn chat_input() -> ChatInput {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            if tx.send(line.map(|line| (line, Instant::now()))).is_err() {
                break;
            }
        }
    });
    rx
}

fn approval_command(command: &str) -> Option<(&str, &str)> {
    let mut parts = command.split_whitespace();
    let id = parts.next()?;
    let scope = match parts.next() {
        None | Some("uma-vez" | "once") => "once",
        Some("sempre" | "always") => "always",
        Some("sessao" | "sessão" | "session") => "session",
        _ => return None,
    };
    parts.next().is_none().then_some((id, scope))
}

fn approval_answer(answer: &str) -> Option<(&'static str, &'static str)> {
    match answer {
        "s" | "sim" => Some(("approve", "once")),
        "m" | "sessao" | "sessão" => Some(("approve", "session")),
        "a" | "sempre" => Some(("approve", "always")),
        "n" | "nao" | "não" | "no" => Some(("deny", "once")),
        _ => None,
    }
}

fn approval_hint() {
    println!("  s: uma vez · m: esta sessão · a: sempre · n: negar · /cancel");
}

fn request_cancel(c: &Client, session_id: &str, run_id: Option<&str>) -> bool {
    let mut params = json!({"session_id": session_id});
    if let Some(run_id) = run_id {
        params["run_id"] = json!(run_id);
    }
    match c.call_timeout(methods::SESSION_CANCEL, params, Duration::from_secs(3)) {
        Ok(value)
            if matches!(
                value["status"].as_str(),
                Some("completed" | "failed" | "cancelled")
            ) =>
        {
            println!(
                "\nexecução já terminou: {}",
                value["status"].as_str().unwrap_or("")
            );
            false
        }
        Ok(_) => {
            println!("\ncancelamento solicitado; aguardando desfecho");
            true
        }
        Err(error) => {
            println!("\npedido de cancelamento não confirmado: {error}");
            false
        }
    }
}

fn write_final(raw_preview: &str, final_text: Option<&str>, preview_visible: bool) -> String {
    let text = final_text.unwrap_or(raw_preview);
    if preview_visible && final_text == Some(raw_preview) {
        "\n[resposta confirmada]\n".to_string()
    } else {
        format!("\n[resposta final]\n{}\n", kai_widgets::to_plain(text))
    }
}

fn stream_events(
    c: &Client,
    session_id: &str,
    run_id: &str,
    interactive: bool,
    lines: &ChatInput,
) -> Result<Option<String>> {
    println!("execução em andamento — /cancel para solicitar cancelamento");
    let mut cancel_requested = false;
    let mut raw_preview = String::new();
    let mut preview_visible = false;
    let mut plain = kai_widgets::PlainStream::default();
    let mut approval: Option<(String, Instant)> = None;
    let mut next_draft = None;
    let mut input_open = interactive;
    let mut deadline = Instant::now() + Duration::from_secs(600);
    loop {
        let ev = match c.poll_event() {
            Ok(Some(ev)) => ev,
            Ok(None) if Instant::now() >= deadline => {
                println!("\n[tempo limite] desfecho desconhecido; use /reconnect");
                print!("{}", plain.finish());
                break;
            }
            Ok(None) => {
                let tick = Duration::from_millis(60);
                if input_open {
                    match lines.recv_timeout(tick) {
                        Ok(Ok((line, at))) => {
                            let input = line.trim();
                            if input == "/cancel" {
                                if !cancel_requested {
                                    cancel_requested = request_cancel(c, session_id, Some(run_id));
                                }
                            } else if let Some((id, shown)) = &approval {
                                if at < *shown {
                                    println!("responda após o pedido de aprovação ser exibido");
                                    approval_hint();
                                } else if let Some((decision, scope)) = approval_answer(input) {
                                    match c.call_timeout(
                                        methods::APPROVAL_DECIDE,
                                        json!({"approval_id": id, "decision": decision, "scope": scope}),
                                        Duration::from_secs(3),
                                    ) {
                                        Ok(_) => approval = None,
                                        Err(error) => println!("decisão não confirmada: {error}"),
                                    }
                                } else {
                                    println!("resposta inválida; nenhuma decisão enviada");
                                    approval_hint();
                                }
                            } else if !input.is_empty() {
                                if next_draft.is_none() {
                                    next_draft = Some(line);
                                    println!("mensagem guardada como rascunho; use /retry após o desfecho");
                                } else {
                                    println!("já há um rascunho guardado; aguarde o desfecho");
                                }
                            }
                        }
                        Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => input_open = false,
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                } else {
                    std::thread::sleep(tick);
                }
                continue;
            }
            Err(_) => {
                println!("\n[desconexão] desfecho desconhecido; use /reconnect");
                print!("{}", plain.finish());
                break;
            }
        };
        if ev.session_id != session_id {
            continue;
        }
        // Ignore events left over from previous runs on this client.
        if let Some(rid) = ev.payload.get("run_id").and_then(|v| v.as_str()) {
            if rid != run_id {
                continue;
            }
        }
        deadline = Instant::now() + Duration::from_secs(600);
        match ev.kind.as_str() {
            "text.delta" => {
                let delta = ev.payload["text"].as_str().unwrap_or("");
                raw_preview.push_str(delta);
                let visible = plain.push(delta);
                if !visible.is_empty() && !preview_visible {
                    println!("\n[prévia — pode mudar]");
                    preview_visible = true;
                }
                print!("{visible}");
                std::io::stdout().flush().ok();
            }
            "tool.proposed" => {
                println!(
                    "\n[ação] {} — {} ({})",
                    ev.payload
                        .get("tool")
                        .and_then(|t| t.as_str())
                        .unwrap_or(""),
                    ev.payload
                        .get("summary")
                        .and_then(|t| t.as_str())
                        .unwrap_or(""),
                    ev.payload
                        .get("verdict")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                );
            }
            "approval.requested" => {
                let id = ev
                    .payload
                    .get("approval_id")
                    .and_then(|t| t.as_str())
                    .unwrap_or("");
                let summary = ev
                    .payload
                    .get("summary")
                    .and_then(|t| t.as_str())
                    .unwrap_or("");
                println!("\n? aprovação necessária na sessão {session_id}: {summary} ({id})");
                if input_open && !id.is_empty() {
                    approval_hint();
                    std::io::stdout().flush()?;
                    approval = Some((id.to_owned(), Instant::now()));
                } else {
                    println!("nenhuma decisão enviada: aprovação requer um terminal interativo");
                }
            }
            "tool.result" => {
                let out = ev
                    .payload
                    .get("output")
                    .and_then(|t| t.as_str())
                    .unwrap_or("");
                let err = ev
                    .payload
                    .get("is_error")
                    .and_then(|t| t.as_bool())
                    .unwrap_or(false);
                println!("\n[{}]\n{}", if err { "erro" } else { "resultado" }, out);
            }
            "provider.fallback" => {
                println!(
                    "\n[fallback] {} -> {} ({})",
                    ev.payload
                        .get("from")
                        .and_then(|t| t.as_str())
                        .unwrap_or(""),
                    ev.payload.get("to").and_then(|t| t.as_str()).unwrap_or(""),
                    ev.payload
                        .get("error")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                );
            }
            "notice" => {
                println!(
                    "\n[aviso] {}",
                    ev.payload
                        .get("message")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                );
            }
            "run.finished" if ev.payload["status"].as_str() == Some("cancelled") => {
                let retained = plain.finish();
                if !retained.is_empty() {
                    println!("\n[prévia parcial]\n{retained}");
                }
                println!("\n[cancelado] execução encerrada");
                break;
            }
            "run.finished" => {
                let final_text = ev.payload["text"].as_str();
                if preview_visible && final_text.unwrap_or(&raw_preview) == raw_preview {
                    print!("{}", plain.finish());
                }
                print!("{}", write_final(&raw_preview, final_text, preview_visible));
                break;
            }
            "run.cancelling" if !cancel_requested => {
                cancel_requested = true;
                println!("\ncancelamento solicitado; aguardando desfecho");
            }
            "run.cancelled" | "run.error" => {
                let retained = plain.finish();
                if !retained.is_empty() {
                    println!("\n[prévia parcial]\n{retained}");
                }
                if ev.kind == "run.cancelled" || ev.payload["status"] == "cancelled" {
                    println!("\n[cancelado] execução encerrada");
                } else {
                    println!("\n[erro] {}", ev.payload["error"].as_str().unwrap_or(""));
                }
                break;
            }
            "job.ran" => {}
            _ => {}
        }
    }
    Ok(next_draft.map(|text| format!("/draft {}", text.trim())))
}

fn list_sessions(socket: Option<PathBuf>, json: bool) -> Result<()> {
    let c = connect(socket)?;
    let v = c.call(methods::SESSION_LIST, json!({}))?;
    print_json_or(&v, json, |v| {
        let list: Vec<SessionInfo> = serde_json::from_value(v.clone()).unwrap_or_default();
        if list.is_empty() {
            println!("nenhuma sessão; crie com `kai session new <título>`");
        }
        for s in list {
            println!(
                "{}  {:<30} turns={:<3} {}",
                s.id,
                truncate(&s.title, 30),
                s.turn_count,
                s.updated_at
            );
        }
    });
    Ok(())
}

fn session_cmd(action: SessionAction, socket: Option<PathBuf>, json: bool) -> Result<()> {
    let c = connect(socket)?;
    match action {
        SessionAction::New { title } => {
            let title = if title.is_empty() {
                "nova sessão".to_string()
            } else {
                title.join(" ")
            };
            let v = c.call(methods::SESSION_CREATE, json!({"title": title}))?;
            print_json_or(&v, json, |v| {
                println!(
                    "{}  {}",
                    v["id"].as_str().unwrap_or(""),
                    v["title"].as_str().unwrap_or("")
                )
            });
        }
        SessionAction::Show { session_id } => {
            let v = c.call(methods::SESSION_GET, json!({"session_id": session_id}))?;
            print_json_or(&v, json, |v| {
                println!(
                    "sessão {} — {}",
                    v["session"]["id"].as_str().unwrap_or(""),
                    v["session"]["title"].as_str().unwrap_or("")
                );
                let turns: Vec<TurnInfo> =
                    serde_json::from_value(v["turns"].clone()).unwrap_or_default();
                for t in turns {
                    println!(
                        "\n[{}] {}\n{}",
                        t.role,
                        t.created_at,
                        format_turn_content(&t.role, &t.content)
                    );
                }
                let approvals: Vec<ApprovalInfo> =
                    serde_json::from_value(v["pending_approvals"].clone()).unwrap_or_default();
                if !approvals.is_empty() {
                    println!("\nPendentes:");
                    for a in approvals {
                        println!("  {}  {}", a.id, a.summary);
                    }
                }
            });
        }
        SessionAction::Rename { session_id, title } => {
            c.call(
                methods::SESSION_RENAME,
                json!({"session_id": session_id, "title": title.join(" ")}),
            )?;
            println!("renomeada");
        }
    }
    Ok(())
}

fn approval_cmd(action: ApprovalAction, socket: Option<PathBuf>, json: bool) -> Result<()> {
    let c = connect(socket)?;
    match action {
        ApprovalAction::List { session } => {
            let v = c.call(methods::APPROVAL_LIST, json!({"session_id": session}))?;
            print_json_or(&v, json, |v| {
                let list: Vec<ApprovalInfo> = serde_json::from_value(v.clone()).unwrap_or_default();
                if list.is_empty() {
                    println!("nenhuma aprovação pendente");
                }
                for a in list {
                    println!(
                        "{}  [{}]  {}\n    ação: {}  sessão: {}",
                        a.id, a.tool, a.summary, a.action_id, a.session_id
                    );
                }
            });
        }
        ApprovalAction::Approve {
            approval_id,
            once: _,
            session_scope,
            always,
        } => {
            let scope = if always {
                "always"
            } else if session_scope {
                "session"
            } else {
                "once"
            };
            c.call(
                methods::APPROVAL_DECIDE,
                json!({"approval_id": approval_id, "decision": "approve", "scope": scope}),
            )?;
            println!("aprovado ({scope})");
        }
        ApprovalAction::Deny { approval_id } => {
            c.call(
                methods::APPROVAL_DECIDE,
                json!({"approval_id": approval_id, "decision": "deny"}),
            )?;
            println!("negado");
        }
    }
    Ok(())
}

fn job_cmd(action: JobAction, socket: Option<PathBuf>, json: bool) -> Result<()> {
    let c = connect(socket)?;
    match action {
        JobAction::List => {
            let v = c.call(methods::JOB_LIST, json!({}))?;
            print_json_or(&v, json, |v| {
                let list = v.as_array().cloned().unwrap_or_default();
                if list.is_empty() {
                    println!("nenhum job");
                }
                for j in list {
                    println!(
                        "{}  {:<20} a cada {}s  enabled={}  {}",
                        j["id"].as_str().unwrap_or(""),
                        j["name"].as_str().unwrap_or(""),
                        j["interval_secs"],
                        j["enabled"],
                        j["prompt"].as_str().unwrap_or("")
                    );
                }
            });
        }
        JobAction::Add {
            name,
            every_secs,
            prompt,
            session,
        } => {
            let v = c.call(
                methods::JOB_ADD,
                json!({"name": name, "interval_secs": every_secs, "prompt": prompt, "session_id": session}),
            )?;
            print_json_or(&v, json, |v| {
                println!(
                    "job {} criado, próxima execução em {}",
                    v["id"].as_str().unwrap_or(""),
                    v["next_run_at"]
                );
            });
        }
        JobAction::Cancel { job_id } => {
            let v = c.call(methods::JOB_CANCEL, json!({"job_id": job_id}))?;
            println!(
                "{}",
                if v["ok"].as_bool().unwrap_or(false) {
                    "cancelado"
                } else {
                    "job não encontrado"
                }
            );
        }
    }
    Ok(())
}

fn memory_cmd(action: MemoryAction, socket: Option<PathBuf>, json: bool) -> Result<()> {
    let c = connect(socket)?;
    match action {
        MemoryAction::Index => {
            let v = c.call(methods::MEMORY_INDEX, json!({}))?;
            print_json_or(&v, json, |v| {
                println!("indexado: {} arquivos, {} trechos", v["files"], v["chunks"])
            });
        }
        MemoryAction::Search { query } => {
            let q = query.join(" ");
            let v = c.call(methods::MEMORY_SEARCH, json!({"query": q, "limit": 8}))?;
            print_json_or(&v, json, |v| {
                let hits = v.as_array().cloned().unwrap_or_default();
                if hits.is_empty() {
                    println!("nada encontrado");
                }
                for h in hits {
                    println!(
                        "{}#{}: {}",
                        h["path"].as_str().unwrap_or(""),
                        h["heading"].as_str().unwrap_or(""),
                        h["snippet"].as_str().unwrap_or("")
                    );
                }
            });
        }
        MemoryAction::Add { file } => {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("ler {}", file.display()))?;
            let dir = kai_client::paths::memory_dir();
            std::fs::create_dir_all(&dir)?;
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "nota.md".into());
            let dest = dir.join(name);
            std::fs::write(&dest, text)?;
            let v = c.call(methods::MEMORY_INDEX, json!({}))?;
            println!(
                "memória atualizada em {} ({} trechos indexados)",
                dest.display(),
                v["chunks"]
            );
        }
    }
    Ok(())
}

fn doctor(socket: Option<PathBuf>, json: bool) -> Result<()> {
    let c = connect(socket)?;
    let v = c.call(methods::DOCTOR, json!({}))?;
    print_json_or(&v, json, |v| {
        println!("kAI Assistant {}", v["version"].as_str().unwrap_or(""));
        println!("  daemon:    pid {} uptime {}s", v["pid"], v["uptime_secs"]);
        println!(
            "  socket:    {} ({})",
            v["socket"].as_str().unwrap_or(""),
            if v["socket_exists"].as_bool().unwrap_or(false) {
                "ok"
            } else {
                "ausente"
            }
        );
        println!(
            "  workspace: {} ({})",
            v["workspace"].as_str().unwrap_or(""),
            if v["workspace_exists"].as_bool().unwrap_or(false) {
                "ok"
            } else {
                "ausente"
            }
        );
        println!("  banco:     {}", v["db"].as_str().unwrap_or(""));
        println!(
            "  sessões={} runs={} ações={} pendentes={} jobs={}",
            v["counts"]["sessions"],
            v["counts"]["runs"],
            v["counts"]["actions"],
            v["counts"]["pending_approvals"],
            v["counts"]["jobs"]
        );
        println!(
            "  memória:   {} arquivos, {} trechos",
            v["memory"]["files"], v["memory"]["chunks"]
        );
        println!("  skills:    {}", v["skills"]);
        println!("  MCP:       {:?}", v["mcp_servers"]);
        for p in v["providers"].as_array().cloned().unwrap_or_default() {
            println!(
                "  provedor:  {:<14} {:<18} segredo={}",
                p["name"].as_str().unwrap_or(""),
                p["kind"].as_str().unwrap_or(""),
                p["configured_secret"]
            );
        }
        for w in v["warnings"].as_array().cloned().unwrap_or_default() {
            println!("  aviso:     {}", w.as_str().unwrap_or(""));
        }
        println!("  regras de política: {}", v["policy_rules"]);
    });
    Ok(())
}

fn gui_cmd() -> Result<()> {
    let me = std::env::current_exe()?;
    let candidates = [
        me.parent().map(|p| p.join("kai-gui")),
        Some(PathBuf::from("/usr/bin/kai-gui")),
        Some(PathBuf::from("kai-gui")),
    ];
    for cand in candidates.into_iter().flatten() {
        if cand.exists() || cand == *"kai-gui" {
            let status = std::process::Command::new(&cand).status();
            return match status {
                Ok(st) => {
                    if st.success() {
                        Ok(())
                    } else {
                        Err(anyhow!("kai-gui saiu com status {st}"))
                    }
                }
                Err(e) => Err(anyhow!("não consegui iniciar {}: {e}", cand.display())),
            };
        }
    }
    Err(anyhow!(
        "binário kai-gui não encontrado ao lado de `kai` nem em /usr/bin"
    ))
}

fn tui(socket: Option<PathBuf>, session: Option<String>) -> Result<()> {
    let c = connect(socket)?;
    kai_tui::run(c, session)
}

fn events(socket: Option<PathBuf>, session_id: String, after: i64, json: bool) -> Result<()> {
    let c = connect(socket)?;
    let backlog: Vec<EventEnvelope> = c.subscribe(Some(&session_id), after)?;
    let mut last = after;
    for ev in backlog {
        last = ev.seq;
        if json {
            println!("{}", serde_json::to_string(&ev)?);
        } else {
            println!("#{:<6} {:<22} {}", ev.seq, ev.kind, ev.payload);
        }
    }
    while let Some(ev) = c.next_event(Duration::from_secs(3600)) {
        if ev.session_id != session_id || ev.seq <= last {
            continue;
        }
        last = ev.seq;
        if json {
            println!("{}", serde_json::to_string(&ev)?);
        } else {
            println!("#{:<6} {:<22} {}", ev.seq, ev.kind, ev.payload);
        }
    }
    Ok(())
}

fn demo(socket: Option<PathBuf>) -> Result<()> {
    let c = connect(socket)?;
    let v = c.call(methods::SESSION_CREATE, json!({"title": "demo offline"}))?;
    let sid = v["id"].as_str().unwrap_or("").to_string();
    println!("sessão de demonstração: {sid}");
    println!("\n1) texto simples:");
    let v = c.call(
        methods::ASK,
        json!({"session_id": sid, "prompt": "Olá, o que você é?", "local_only": false}),
    )?;
    println!("{}\n", v["text"].as_str().unwrap_or(""));
    println!("2) ação de shell (vai exigir aprovação):");
    let v = c.call(
        methods::SESSION_SEND,
        json!({"session_id": sid, "prompt": "SHELL: echo ola do agente", "local_only": false}),
    )?;
    let run_id = v["run_id"].as_str().unwrap_or("").to_string();
    println!("run: {run_id}");
    let (_keep_open, rx) = mpsc::channel();
    stream_events(&c, &sid, &run_id, false, &rx)?;
    println!("\nDemonstração concluída. Use `kai chat` para conversar de verdade.");
    Ok(())
}

fn format_turn_content(role: &str, content: &str) -> String {
    if role == "assistant" {
        kai_widgets::to_plain(content)
    } else {
        content.to_string()
    }
}

fn truncate(s: &str, n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n - 1).collect::<String>() + "…"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_slash_commands_are_local_only_for_bare_command_words() {
        assert!(is_unknown_slash_command("/desconhecido agora"));
        assert!(is_unknown_slash_command("/foo-bar"));
        assert!(!is_unknown_slash_command("/help"));
        assert!(!is_unknown_slash_command("/skills"));
        assert!(!is_unknown_slash_command("/projects"));
        assert!(!is_unknown_slash_command("/skill revisao corrija"));
        assert!(!is_unknown_slash_command("/approve abc"));
        assert!(!is_unknown_slash_command("/home/user/erro.log: falhou"));
        assert!(!is_unknown_slash_command("texto comum /foo"));
        assert!(Cli::try_parse_from(["kai", "project", "add", "src", "--name", "demo"]).is_ok());
        assert!(Cli::try_parse_from(["kai", "project", "list"]).is_ok());
        assert!(Cli::try_parse_from(["kai", "project", "use", "demo"]).is_ok());
        assert!(Cli::try_parse_from(["kai", "project", "show"]).is_ok());
        assert!(Cli::try_parse_from(["kai", "project", "remove", "demo"]).is_ok());
        for args in [
            vec!["kai", "run", "pergunta", "--local"],
            vec!["kai", "run", "--local", "pergunta"],
            vec!["kai", "run", "duas", "palavras", "--local"],
        ] {
            let parsed = Cli::try_parse_from(args).unwrap();
            assert!(
                matches!(parsed.cmd, Cmd::Run { local: true, .. }),
                "--local precisa chegar ao despacho sem virar prompt"
            );
        }
        let parsed = Cli::try_parse_from(["kai", "run", "pergunta"]).unwrap();
        assert!(
            matches!(parsed.cmd, Cmd::Run { local: false, prompt, .. } if prompt.join(" ") == "pergunta")
        );
    }

    #[test]
    fn secret_set_never_accepts_value_in_argv() {
        assert!(Cli::try_parse_from(["kai", "secret", "set", "openrouter"]).is_ok());
        assert!(Cli::try_parse_from(["kai", "secret", "set", "openrouter", "sk-xyz"]).is_err());
        assert!(Cli::try_parse_from(["kai", "secret", "set", "x", "--value", "sk"]).is_err());
        assert!(Cli::try_parse_from(["kai", "secret", "rm", "openrouter"]).is_ok());
    }

    #[test]
    fn config_reload_and_audit_parse() {
        assert!(Cli::try_parse_from(["kai", "config", "show"]).is_ok());
        assert!(Cli::try_parse_from(["kai", "reload"]).is_ok());
        assert!(Cli::try_parse_from(["kai", "audit"]).is_ok());
        let cli = Cli::try_parse_from(["kai", "audit", "--limit", "5"]).unwrap();
        assert!(matches!(cli.cmd, Cmd::Audit { limit: 5 }));
    }

    #[test]
    fn piped_secret_drops_only_the_trailing_newline() {
        assert_eq!(strip_newline("abc\n".into()), "abc");
        assert_eq!(strip_newline("abc\r\n".into()), "abc");
        assert_eq!(strip_newline(" a b ".into()), " a b ");
        assert_eq!(strip_newline("abc".into()), "abc");
    }

    #[test]
    fn chat_history_replay_formats_assistant_widgets_as_plain_text() {
        let raw = "Veja:\n```kai-widget\n{\"type\":\"metric\",\"label\":\"CPU\",\"value\":42}\n```\nPronto.";
        let assistant = format_turn_content("assistant", raw);
        assert!(!assistant.contains("```kai-widget"));
        assert!(assistant.contains("CPU"));
        assert!(assistant.contains("42"));
        // Turno de usuário preserva texto original.
        assert_eq!(format_turn_content("user", raw), raw);
    }

    struct StreamServer {
        dir: PathBuf,
        sock: PathBuf,
        calls: std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>,
        events: mpsc::Sender<EventEnvelope>,
    }

    impl Drop for StreamServer {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn stream_server() -> StreamServer {
        use std::io::BufReader;
        use std::os::unix::net::UnixListener;
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kai-cli-test-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("daemon.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let calls2 = calls.clone();
        let (event_tx, event_rx) = mpsc::channel::<EventEnvelope>();
        std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let writer =
                    std::sync::Arc::new(std::sync::Mutex::new(stream.try_clone().unwrap()));
                let writer_events = writer.clone();
                std::thread::spawn(move || {
                    while let Ok(ev) = event_rx.recv() {
                        let frame = kai_protocol::Frame::notification(
                            "event",
                            serde_json::to_value(ev).unwrap(),
                        );
                        let mut w = writer_events.lock().unwrap();
                        if kai_protocol::write_frame(&mut *w, &frame).is_err() {
                            break;
                        }
                    }
                });
                let mut reader = BufReader::new(stream);
                while let Ok(Some(kai_protocol::Frame::Request(req))) =
                    kai_protocol::read_frame(&mut reader)
                {
                    calls2
                        .lock()
                        .unwrap()
                        .push((req.method.clone(), req.params.clone()));
                    let result = match req.method.as_str() {
                        methods::SESSION_CANCEL => json!({
                            "cancelled": req.params["run_id"].clone(),
                            "status": "cancelling"
                        }),
                        methods::APPROVAL_DECIDE => json!({"ok": true}),
                        methods::SESSION_GET => json!({"run": null}),
                        _ => json!({"ok": true}),
                    };
                    let response =
                        kai_protocol::Frame::Response(kai_protocol::Response::ok(req.id, result));
                    let mut w = writer.lock().unwrap();
                    if kai_protocol::write_frame(&mut *w, &response).is_err() {
                        break;
                    }
                }
            }
        });
        StreamServer {
            dir,
            sock,
            calls,
            events: event_tx,
        }
    }

    impl StreamServer {
        fn decisions(&self) -> Vec<Value> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(method, _)| method == methods::APPROVAL_DECIDE)
                .map(|(_, params)| params.clone())
                .collect()
        }
    }

    #[test]
    fn approval_answers_are_a_closed_list() {
        assert_eq!(approval_answer("s"), Some(("approve", "once")));
        assert_eq!(approval_answer("m"), Some(("approve", "session")));
        assert_eq!(approval_answer("a"), Some(("approve", "always")));
        assert_eq!(approval_answer("n"), Some(("deny", "once")));
        for invalid in ["", "sim por favor", "S", "talvez", "yes", "1"] {
            assert_eq!(approval_answer(invalid), None, "{invalid:?}");
        }
        assert_eq!(approval_command("ap1"), Some(("ap1", "once")));
        assert_eq!(approval_command("ap1 sempre"), Some(("ap1", "always")));
        assert_eq!(approval_command("ap1 sessao"), Some(("ap1", "session")));
        assert_eq!(approval_command("ap1 depois"), None);
        assert_eq!(approval_command("ap1 sempre extra"), None);
        assert_eq!(approval_command(""), None);
    }

    #[test]
    fn final_output_distinguishes_confirmed_preview_from_revision() {
        let same = write_final("abc", Some("abc"), true);
        assert!(same.contains("[resposta confirmada]"));
        let revised = write_final("abc", Some("def"), true);
        assert!(revised.contains("[resposta final]"));
        assert!(revised.contains("def"));
        let missing = write_final("abc", None, true);
        assert!(missing.contains("[resposta final]"));
    }

    #[test]
    fn invalid_approval_answer_never_authorizes_and_valid_one_decides_once() {
        let server = stream_server();
        let client = Client::connect(&server.sock).unwrap();
        let (tx, rx) = mpsc::channel();
        let events = server.events.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            let _ = events.send(EventEnvelope::new(
                1,
                "s1",
                "approval.requested",
                json!({"run_id": "r1", "approval_id": "ap1", "summary": "rodar ls"}),
                "2026-01-01",
            ));
            std::thread::sleep(Duration::from_millis(400));
            let _ = events.send(EventEnvelope::new(
                2,
                "s1",
                "run.finished",
                json!({"run_id": "r1", "status": "completed", "text": "ok"}),
                "2026-01-01",
            ));
        });
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(140));
            let _ = tx.send(Ok(("x".to_string(), Instant::now())));
            std::thread::sleep(Duration::from_millis(60));
            let _ = tx.send(Ok(("s".to_string(), Instant::now())));
        });
        stream_events(&client, "s1", "r1", true, &rx).unwrap();
        let decisions = server.decisions();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0]["decision"], "approve");
        assert_eq!(decisions[0]["scope"], "once");
    }

    #[test]
    fn non_interactive_input_never_approves() {
        let server = stream_server();
        let client = Client::connect(&server.sock).unwrap();
        let (_tx, rx) = mpsc::channel();
        let events = server.events.clone();
        std::thread::spawn(move || {
            let _ = events.send(EventEnvelope::new(
                1,
                "s1",
                "approval.requested",
                json!({"run_id": "r1", "approval_id": "ap1", "summary": "rodar ls"}),
                "2026-01-01",
            ));
            std::thread::sleep(Duration::from_millis(80));
            let _ = events.send(EventEnvelope::new(
                2,
                "s1",
                "run.finished",
                json!({"run_id": "r1", "status": "completed", "text": "ok"}),
                "2026-01-01",
            ));
        });
        stream_events(&client, "s1", "r1", false, &rx).unwrap();
        assert!(server.decisions().is_empty());
    }

    #[test]
    fn cancel_is_sent_once_and_cancelled_is_terminal() {
        let server = stream_server();
        let client = Client::connect(&server.sock).unwrap();
        let (tx, rx) = mpsc::channel();
        let events = server.events.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            let _ = events.send(EventEnvelope::new(
                2,
                "s1",
                "run.cancelling",
                json!({"run_id": "r1"}),
                "2026-01-01",
            ));
            std::thread::sleep(Duration::from_millis(80));
            let _ = events.send(EventEnvelope::new(
                3,
                "s1",
                "run.cancelled",
                json!({"run_id": "r1", "status": "cancelled"}),
                "2026-01-01",
            ));
        });
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            let _ = tx.send(Ok(("/cancel".to_string(), Instant::now())));
            std::thread::sleep(Duration::from_millis(300));
            let _ = tx.send(Ok(("/cancel".to_string(), Instant::now())));
        });
        let started = Instant::now();
        stream_events(&client, "s1", "r1", true, &rx).unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        let cancels: Vec<Value> = server
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| method == methods::SESSION_CANCEL)
            .map(|(_, params)| params.clone())
            .collect();
        assert_eq!(cancels.len(), 1, "segundo /cancel não repete o pedido");
        assert_eq!(cancels[0]["run_id"], "r1");
    }

    #[test]
    fn eof_without_terminal_state_returns_instead_of_erroring() {
        use std::os::unix::net::UnixListener;
        let dir = std::env::temp_dir().join(format!("kai-cli-eof-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("daemon.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                drop(stream);
            }
        });
        let client = Client::connect(&sock).unwrap();
        let (_tx, rx) = mpsc::channel();
        let started = Instant::now();
        stream_events(&client, "s1", "r1", false, &rx).unwrap();
        assert!(started.elapsed() < Duration::from_secs(3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncate_handles_zero_and_utf8() {
        assert_eq!(truncate("olá mundo", 0), "");
        assert_eq!(truncate("olá", 3), "olá");
        assert_eq!(truncate("ação longa", 4), "açã…");
    }
}
