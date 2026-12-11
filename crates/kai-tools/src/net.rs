//! Fetch outbound com validação anti-SSRF (issue #13).
//!
//! `validate_fetch_url` só aceita `http`/`https` com host público: resolve o
//! host e recusa se **qualquer** IP resolvido for loopback, privado,
//! link-local, unique-local, não-especificado, multicast ou broadcast.
//! `fetch_limited` não usa o redirect automático do `ureq`: o `agent` deve
//! ser construído com `.redirects(0)` e cada salto é refeito à mão (até 5),
//! revalidando a URL de destino — inclusive URLs relativas — antes do GET.
//! Assim um redirect para `http://169.254.169.254/` ou `http://127.0.0.1:…`
//! é recusado antes de qualquer conexão ao destino.
//!
//! Limitação conhecida: a validação resolve o DNS e o `ureq` resolve de
//! novo ao conectar (TOCTOU/rebinding entre as duas resoluções não é
//! fechado sem pinning de IP); o loop manual fecha o vetor de redirect.

use anyhow::{anyhow, bail, Result};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use url::{Host, Url};

/// Máximo de redirects seguidos por `fetch_limited`.
const MAX_REDIRECT_HOPS: usize = 5;

/// Recusa (fail-closed) qualquer URL que não seja `http`/`https` para um
/// host público. Hosts literais são checados sem DNS; domínios são
/// resolvidos (porta explícita ou 80/443) e **todos** os IPs resolvidos
/// precisam ser públicos. `localhost` e sufixos `.local`/`.internal` são
/// recusados pelo nome, sem DNS reverso.
pub fn validate_fetch_url(raw: &str) -> Result<()> {
    let url = Url::parse(raw).map_err(|e| anyhow!("URL inválida: {e}"))?;
    validate_parsed_url(&url)
}

fn validate_parsed_url(url: &Url) -> Result<()> {
    match url.scheme() {
        "http" | "https" => {}
        other => bail!("somente http/https (esquema '{other}'): {url}"),
    }
    let port = url
        .port_or_known_default()
        .unwrap_or(if url.scheme() == "https" { 443 } else { 80 });
    match url.host() {
        Some(Host::Ipv4(ip)) => reject_disallowed(IpAddr::V4(ip), url),
        Some(Host::Ipv6(ip)) => reject_disallowed(IpAddr::V6(ip), url),
        Some(Host::Domain(domain)) => validate_domain(domain, port, url),
        None => bail!("URL sem host: {url}"),
    }
}

fn reject_disallowed(ip: IpAddr, url: &Url) -> Result<()> {
    if is_disallowed_ip(ip) {
        bail!("fetch recusado: IP não público {ip} em {url}");
    }
    Ok(())
}

fn validate_domain(domain: &str, port: u16, url: &Url) -> Result<()> {
    let name = domain.trim_end_matches('.').to_lowercase();
    if name.is_empty() {
        bail!("URL sem host: {url}");
    }
    if name == "localhost"
        || name.ends_with(".localhost")
        || name.ends_with(".local")
        || name.ends_with(".internal")
    {
        bail!("fetch recusado: host local '{name}' em {url}");
    }
    let resolved: Vec<IpAddr> = (domain, port)
        .to_socket_addrs()
        .map_err(|e| anyhow!("fetch recusado: não foi possível resolver host '{name}': {e}"))?
        .map(|sa| sa.ip())
        .collect();
    if resolved.is_empty() {
        bail!("fetch recusado: não foi possível resolver host '{name}' (sem endereços)");
    }
    if let Some(ip) = resolved.iter().find(|ip| is_disallowed_ip(**ip)) {
        bail!("fetch recusado: host '{name}' resolve para IP não público {ip} em {url}");
    }
    Ok(())
}

/// `true` para IPs que nunca são destino legítimo de um fetch público:
/// loopback, privados (10/8, 172.16/12, 192.168/16, 100.64/10), link-local
/// (169.254/16, fe80::/10), unique-local (fc00::/7), não-especificados
/// (0.0.0.0/8, ::), multicast, broadcast e reservados (240/4). IPv6
/// mapeado (`::ffff:a.b.c.d`) é julgado pelo IPv4 embutido.
fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_disallowed_ipv4(v4),
        IpAddr::V6(v6) => is_disallowed_ipv6(v6),
    }
}

fn is_disallowed_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || o[0] == 0
        || (o[0] == 100 && (64..=127).contains(&o[1]))
        || o[0] >= 240
}

fn is_disallowed_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_disallowed_ipv4(v4);
    }
    let seg = ip.segments();
    if ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg[0] & 0xffc0) == 0xfe80
        || (seg[0] & 0xfe00) == 0xfc00
        || (seg[0] & 0xffc0) == 0xfec0
    {
        return true;
    }
    // IPv4-compatível `::a.b.c.d` (fora `::`/`::1`, já recusados acima):
    // julga pelo IPv4 embutido nos últimos 32 bits.
    seg[..6] == [0, 0, 0, 0, 0, 0] && is_disallowed_ipv4(ipv4_from_last_32(seg[6], seg[7]))
}

fn ipv4_from_last_32(hi: u16, lo: u16) -> Ipv4Addr {
    Ipv4Addr::new(
        (hi >> 8) as u8,
        (hi & 0xff) as u8,
        (lo >> 8) as u8,
        (lo & 0xff) as u8,
    )
}

/// GET com redirects manuais e corpo limitado.
///
/// O `agent` **deve** ter sido criado com `.redirects(0)` — com o redirect
/// automático do `ureq` nenhum destino intermediário seria revalidado.
/// Cada salto (inclusive o inicial) passa por `validate_fetch_url` antes
/// do GET; URLs relativas são resolvidas contra a URL corrente. O corpo é
/// lido até `max_bytes`; exceder o teto é erro (nada é devolvido truncado).
pub fn fetch_limited(agent: &ureq::Agent, url: &str, max_bytes: u64) -> Result<Vec<u8>> {
    fetch_with_validator(agent, url, max_bytes, validate_fetch_url)
}

fn fetch_with_validator<F>(
    agent: &ureq::Agent,
    url: &str,
    max_bytes: u64,
    validate: F,
) -> Result<Vec<u8>>
where
    F: Fn(&str) -> Result<()>,
{
    // Valida já no parse: URL inválida nem entra no loop.
    let mut current = Url::parse(url).map_err(|e| anyhow!("URL inválida: {e}"))?;
    let mut hops = 0usize;
    loop {
        validate(current.as_str())?;
        let resp = agent
            .get(current.as_str())
            .set("User-Agent", "kai-assistant/0.1")
            .call()?;
        let status = resp.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = resp
                .header("location")
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("redirect HTTP {status} sem Location em {current}"))?;
            if hops >= MAX_REDIRECT_HOPS {
                bail!("fetch recusado: mais de {MAX_REDIRECT_HOPS} redirects (para '{location}')");
            }
            hops += 1;
            // `join` resolve Location relativo; a validação do próximo
            // salto acontece no topo do loop, antes do GET.
            current = current
                .join(&location)
                .map_err(|e| anyhow!("Location de redirect inválida '{location}': {e}"))?;
            continue;
        }
        if (300..400).contains(&status) {
            bail!("fetch falhou: status HTTP {status} sem redirect utilizável em {current}");
        }
        let mut bytes = Vec::new();
        resp.into_reader()
            .take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max_bytes {
            bail!("corpo excede o limite de {max_bytes} bytes em {current}");
        }
        return Ok(bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn rejeita_urls_obrigatorias() {
        for url in [
            "http://127.0.0.1/",
            "http://127.0.0.1:8080/admin",
            "http://10.0.0.1/",
            "http://10.255.255.255/",
            "http://172.16.0.1/",
            "http://172.31.255.255/",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::1]/",
            "http://[::]/",
            "http://[fe80::1]/",
            "http://[fc00::1]/",
            "http://[fd12:3456::1]/",
            "http://[ff02::1]/",
            "http://0.0.0.0/",
            "http://224.0.0.1/",
            "http://255.255.255.255/",
            "http://localhost/",
            "http://localhost:11434/api",
            "http://servico.local/",
            "http://banco.internal/",
            "file:///etc/passwd",
            "ftp://x/",
            "gopher://127.0.0.1/",
        ] {
            assert!(validate_fetch_url(url).is_err(), "deveria recusar {url}");
        }
    }

    #[test]
    fn rejeita_formas_obfudscadas_de_ip_na_url() {
        // Formas numéricas alternativas que o parser WHATWG lê como IPv4:
        // decimal, hex, abreviada e userinfo são vetores clássicos de SSRF.
        for url in [
            "http://2130706433/", // 127.0.0.1 em decimal
            "http://0x7f000001/", // 127.0.0.1 em hex
            "http://127.1/",      // 127.0.0.1 abreviado
            "http://example.com@127.0.0.1/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:7f00:1]/",
            "http://[0:0:0:0:0:ffff:10.0.0.1]/",
        ] {
            assert!(validate_fetch_url(url).is_err(), "deveria recusar {url}");
        }
    }

    #[test]
    fn esquemas_e_hosts_invalidos_sao_recusados() {
        for url in [
            "",
            "example.com",
            "//example.com/",
            "https://",
            "http:///path",
        ] {
            assert!(validate_fetch_url(url).is_err(), "deveria recusar '{url}'");
        }
    }

    #[test]
    fn aceita_ip_literal_publico_sem_dns() {
        for url in [
            "https://8.8.8.8/",
            "http://1.1.1.1/path?q=1",
            "https://8.8.4.4:8443/",
            "http://[2606:4700:4700::1111]/",
        ] {
            assert!(validate_fetch_url(url).is_ok(), "deveria aceitar {url}");
        }
    }

    #[test]
    fn aceita_dominio_publico_se_dns_disponivel() {
        match validate_fetch_url("https://example.com/") {
            Ok(()) => {}
            Err(e) if e.to_string().contains("resolver") => {
                // DNS indisponível neste ambiente: o caso literal público
                // acima cobre a checagem de IP; não é falha do validador.
                eprintln!("skip condicional (DNS indisponível): {e}");
            }
            Err(e) => panic!("example.com deveria ser aceito: {e}"),
        }
    }

    #[test]
    fn tabela_is_disallowed_ip() {
        let recusados: &[IpAddr] = &[
            "127.0.0.1".parse().unwrap(),
            "127.5.0.9".parse().unwrap(),
            "10.0.0.1".parse().unwrap(),
            "172.16.0.1".parse().unwrap(),
            "172.31.0.1".parse().unwrap(),
            "192.168.0.1".parse().unwrap(),
            "169.254.169.254".parse().unwrap(),
            "100.64.0.1".parse().unwrap(),
            "100.127.255.255".parse().unwrap(),
            "0.0.0.0".parse().unwrap(),
            "0.1.2.3".parse().unwrap(),
            "224.0.0.1".parse().unwrap(),
            "239.255.255.255".parse().unwrap(),
            "255.255.255.255".parse().unwrap(),
            "240.0.0.1".parse().unwrap(),
            "::1".parse().unwrap(),
            "::".parse().unwrap(),
            "fe80::1".parse().unwrap(),
            "febf::1".parse().unwrap(),
            "fc00::1".parse().unwrap(),
            "fdff::1".parse().unwrap(),
            "ff02::1".parse().unwrap(),
            "::ffff:127.0.0.1".parse().unwrap(),
            "::ffff:10.0.0.1".parse().unwrap(),
            "::127.0.0.1".parse().unwrap(),
        ];
        for ip in recusados {
            assert!(is_disallowed_ip(*ip), "deveria recusar {ip}");
        }
        let aceitos: &[IpAddr] = &[
            "8.8.8.8".parse().unwrap(),
            "1.1.1.1".parse().unwrap(),
            "172.15.0.1".parse().unwrap(),
            "172.32.0.1".parse().unwrap(),
            "192.167.0.1".parse().unwrap(),
            "100.63.0.1".parse().unwrap(),
            "100.128.0.1".parse().unwrap(),
            "169.253.0.1".parse().unwrap(),
            "2606:4700:4700::1111".parse().unwrap(),
            "::ffff:8.8.8.8".parse().unwrap(),
            "2001:4860:4860::8888".parse().unwrap(),
        ];
        for ip in aceitos {
            assert!(!is_disallowed_ip(*ip), "deveria aceitar {ip}");
        }
    }

    /// Servidor HTTP mínimo em 127.0.0.1: responde via `handler` (path →
    /// resposta HTTP completa) e conta conexões recebidas.
    struct TestServer {
        origin: String,
        hits: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl TestServer {
        fn start<F>(handler: F) -> Self
        where
            F: Fn(&str) -> String + Send + 'static,
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let hits = Arc::new(AtomicUsize::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let thread_hits = Arc::clone(&hits);
            let thread_stop = Arc::clone(&stop);
            let handle = std::thread::spawn(move || {
                while !thread_stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            thread_hits.fetch_add(1, Ordering::SeqCst);
                            stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
                            let mut req = Vec::new();
                            let mut chunk = [0u8; 1024];
                            loop {
                                match stream.read(&mut chunk) {
                                    Ok(0) => break,
                                    Ok(n) => {
                                        req.extend_from_slice(&chunk[..n]);
                                        if req.windows(4).any(|w| w == b"\r\n\r\n") {
                                            break;
                                        }
                                    }
                                    Err(_) => break,
                                }
                            }
                            let text = String::from_utf8_lossy(&req);
                            let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
                            let _ = stream.write_all(handler(&path).as_bytes());
                            let _ = stream.flush();
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                origin: format!("http://127.0.0.1:{port}"),
                hits,
                stop,
                handle: Some(handle),
            }
        }

        fn hits(&self) -> usize {
            self.hits.load(Ordering::SeqCst)
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn http_response(status: &str, headers: &[(&str, &str)], body: &str) -> String {
        let mut out = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (k, v) in headers {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
        out.push_str("\r\n");
        out.push_str(body);
        out
    }

    fn agent_redirects_off() -> ureq::Agent {
        ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(5))
            .timeout_read(Duration::from_secs(5))
            .build()
    }

    /// Regressão (issue #13): redirect para IP privado é recusado **antes**
    /// do GET ao destino — o servidor privado nunca recebe conexão.
    ///
    /// O servidor local faz o papel de redirector público: o validador de
    /// teste libera só a origem dele (127.0.0.1:<porta-redirecionador>) e
    /// delega todo o resto ao `validate_fetch_url` real — é o destino do
    /// redirect (outra porta, IP privado) que precisa ser recusado.
    #[test]
    fn redirect_para_ip_privado_eh_recusado_antes_do_get() {
        let target = TestServer::start(|_path| http_response("200 OK", &[], "segredo"));
        let target_origin = target.origin.clone();
        let redirector = TestServer::start(move |_path| {
            http_response(
                "302 Found",
                &[("Location", &format!("{target_origin}/secret"))],
                "",
            )
        });
        let initial_origin = redirector.origin.clone();
        let allow_redirector_only = move |url: &str| -> Result<()> {
            if url.starts_with(&initial_origin) {
                Ok(())
            } else {
                validate_fetch_url(url)
            }
        };
        let initial = format!("{}/redir", redirector.origin);
        let result = fetch_with_validator(
            &agent_redirects_off(),
            &initial,
            1024,
            allow_redirector_only,
        );
        let err = result.expect_err("redirect para loopback deveria ser recusado");
        assert!(
            err.to_string().contains("não público"),
            "erro inesperado: {err}"
        );
        assert_eq!(
            redirector.hits(),
            1,
            "redirector deveria ter sido consultado"
        );
        assert_eq!(
            target.hits(),
            0,
            "destino privado nunca deveria receber GET"
        );
    }

    /// O caminho público (sem validador de teste) recusa a URL inicial
    /// privada sem tocar o servidor.
    #[test]
    fn fetch_limited_publico_recusa_loopback_inicial_sem_conectar() {
        let server = TestServer::start(|_path| http_response("200 OK", &[], "oi"));
        let url = format!("{}/", server.origin);
        let result = fetch_limited(&agent_redirects_off(), &url, 1024);
        assert!(result.is_err(), "loopback inicial deveria ser recusado");
        assert_eq!(server.hits(), 0);
    }

    /// Redirect relativo é resolvido contra a URL corrente e seguido.
    #[test]
    fn fetch_segue_redirect_relativo_validando_cada_salto() {
        let server = TestServer::start(|path| match path {
            "/redir" => http_response("302 Found", &[("Location", "/final")], ""),
            "/final" => http_response("200 OK", &[], "conteudo-final"),
            _ => http_response("404 Not Found", &[], ""),
        });
        let origin = server.origin.clone();
        let allow_origin_only = move |url: &str| -> Result<()> {
            if url.starts_with(&origin) {
                Ok(())
            } else {
                validate_fetch_url(url)
            }
        };
        let initial = format!("{}/redir", server.origin);
        let body = fetch_with_validator(&agent_redirects_off(), &initial, 1024, allow_origin_only)
            .expect("redirect relativo para mesma origem deveria funcionar");
        assert_eq!(String::from_utf8(body).unwrap(), "conteudo-final");
        assert_eq!(server.hits(), 2);
    }

    /// Corpo acima do teto falha em vez de voltar truncado.
    #[test]
    fn fetch_falha_se_corpo_excede_o_teto() {
        let server = TestServer::start(|_path| http_response("200 OK", &[], "123456789"));
        let origin = server.origin.clone();
        let allow_origin_only = move |url: &str| -> Result<()> {
            if url.starts_with(&origin) {
                Ok(())
            } else {
                validate_fetch_url(url)
            }
        };
        let initial = format!("{}/", server.origin);
        let result = fetch_with_validator(&agent_redirects_off(), &initial, 4, allow_origin_only);
        let err = result.expect_err("corpo acima do teto deveria falhar");
        assert!(err.to_string().contains("excede o limite"), "{err}");
    }
}
