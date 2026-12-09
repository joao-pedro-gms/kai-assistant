//! Testes de contrato da crate `kai-widgets`: separação de blocos, validação do vocabulário
//! fechado, interação (escolhas/botões) e geração de SVG.

use kai_widgets::{chart_svg, split, Segment, SvgStyle, Widget, PROMPT};

/// Monta um bloco cercado `kai-widget` com o JSON dado.
fn block(json: &str) -> String {
    format!("```kai-widget\n{json}\n```")
}

/// Espera exatamente um widget válido no texto e o devolve.
fn one_widget(json: &str) -> Widget {
    let segs = split(&block(json));
    assert_eq!(segs.len(), 1, "esperava 1 segmento, veio {segs:?}");
    match &segs[0] {
        Segment::Widget(w) => w.clone(),
        other => panic!("esperava widget, veio {other:?}"),
    }
}

/// Espera que o bloco seja rejeitado e vire o próprio texto cru.
fn assert_text(json: &str) {
    let raw = block(json);
    let segs = split(&raw);
    assert_eq!(
        segs,
        vec![Segment::Text(raw.clone())],
        "bloco deveria virar texto"
    );
}

fn style() -> SvgStyle {
    SvgStyle {
        dark: false,
        width: 480,
        height: 280,
    }
}

fn labels(n: usize) -> String {
    let v: Vec<String> = (0..n).map(|i| format!("\"p{i}\"")).collect();
    format!("[{}]", v.join(","))
}

fn values(n: usize) -> String {
    let v: Vec<String> = (0..n).map(|i| format!("{}", i as f64 * 1.5)).collect();
    format!("[{}]", v.join(","))
}

fn strings(n: usize) -> String {
    let v: Vec<String> = (0..n).map(|i| format!("\"op{i}\"")).collect();
    format!("[{}]", v.join(","))
}

// ---------------------------------------------------------------------------
// Tipos válidos
// ---------------------------------------------------------------------------

#[test]
fn line_chart_valido() {
    let w = one_widget(
        r#"{"type":"line_chart","title":"Vendas","labels":["jan","fev","mar"],
            "series":[{"name":"2025","values":[1,2,3]},{"name":"2026","values":[2,-1,4.5]}]}"#,
    );
    assert_eq!(w.kind(), "line_chart");
    assert_eq!(w.title(), Some("Vendas"));
    assert!(w.is_chart());
    assert!(!w.is_interactive());
    assert!(w.options().is_empty());
    assert_eq!(w.reply_for(0), None);
}

#[test]
fn bar_chart_valido() {
    let w = one_widget(
        r#"{"type":"bar_chart","labels":["a","b"],"series":[{"name":"x","values":[3,-2]}]}"#,
    );
    assert_eq!(w.kind(), "bar_chart");
    assert_eq!(w.title(), None);
    assert!(w.is_chart());
}

#[test]
fn pie_chart_valido() {
    let w = one_widget(
        r#"{"type":"pie_chart","title":"Fatia","slices":[{"label":"A","value":3},{"label":"B","value":0}]}"#,
    );
    assert_eq!(w.kind(), "pie_chart");
    assert!(w.is_chart());
}

#[test]
fn table_valida() {
    let w = one_widget(
        r#"{"type":"table","columns":["nome","idade"],"rows":[["Ana",30],["Bia",25.5]]}"#,
    );
    assert_eq!(w.kind(), "table");
    assert!(!w.is_chart());
    assert!(!w.is_interactive());
    let f = w.fallback_text();
    assert!(
        f.contains("nome") && f.contains("Ana") && f.contains("30"),
        "{f}"
    );
}

#[test]
fn metric_valida() {
    let w = one_widget(
        r#"{"type":"metric","label":"Receita","value":"R$ 10 mil","delta":"+5%","trend":"up"}"#,
    );
    assert_eq!(w.kind(), "metric");
    let f = w.fallback_text();
    assert!(
        f.contains("Receita") && f.contains("R$ 10 mil") && f.contains("+5%"),
        "{f}"
    );
    let w = one_widget(r#"{"type":"metric","label":"Usuários","value":1234}"#);
    assert!(w.fallback_text().contains("1234"));
}

#[test]
fn choices_validas_e_resposta() {
    let w =
        one_widget(r#"{"type":"choices","prompt":"Qual plano?","options":["Plano A","Plano B"]}"#);
    assert_eq!(w.kind(), "choices");
    assert!(w.is_interactive());
    assert!(!w.is_chart());
    assert_eq!(
        w.options(),
        vec!["Plano A".to_string(), "Plano B".to_string()]
    );
    assert_eq!(w.reply_for(1).as_deref(), Some("escolhi: Plano B"));
    assert_eq!(w.reply_for(2), None);
    assert_eq!(w.reply_for(usize::MAX), None);
    assert!(chart_svg(&w, &style()).is_none());
}

#[test]
fn buttons_validos_e_resposta() {
    let w = one_widget(r#"{"type":"buttons","buttons":[{"label":"Sim"},{"label":"Não"}]}"#);
    assert_eq!(w.kind(), "buttons");
    assert!(w.is_interactive());
    assert_eq!(w.options(), vec!["Sim".to_string(), "Não".to_string()]);
    assert_eq!(w.reply_for(0).as_deref(), Some("escolhi: Sim"));
    assert_eq!(w.reply_for(5), None);
    let f = w.fallback_text();
    assert!(f.contains("Sim") && f.contains("Não"));
}

#[test]
fn widget_serializa_e_desserializa_ida_e_volta() {
    let w = one_widget(r#"{"type":"choices","options":["a","b"]}"#);
    let json = serde_json::to_string(&w).unwrap();
    assert!(json.contains("\"type\":\"choices\""), "{json}");
    let back: Widget = serde_json::from_str(&json).unwrap();
    assert_eq!(back, w);
}

// ---------------------------------------------------------------------------
// Rejeições → texto
// ---------------------------------------------------------------------------

#[test]
fn tipo_desconhecido_vira_texto() {
    assert_text(r#"{"type":"html","content":"<b>oi</b>"}"#);
}

#[test]
fn campo_desconhecido_vira_texto() {
    assert_text(r#"{"type":"metric","label":"x","value":1,"onclick":"rm -rf"}"#);
    assert_text(r#"{"type":"buttons","buttons":[{"label":"ok","action":"approve"}]}"#);
    assert_text(
        r#"{"type":"line_chart","labels":["a"],"series":[{"name":"s","values":[1],"color":"red"}]}"#,
    );
    assert_text(r#"{"type":"pie_chart","slices":[{"label":"a","value":1,"x":1}]}"#);
}

#[test]
fn json_quebrado_vira_texto() {
    assert_text(r#"{"type":"metric","label":"x","value":1"#);
    assert_text("isto não é json");
    assert_text("");
}

#[test]
fn bloco_nao_fechado_vira_texto() {
    let raw = "antes\n```kai-widget\n{\"type\":\"metric\",\"label\":\"x\",\"value\":1}\n";
    assert_eq!(split(raw), vec![Segment::Text(raw.to_string())]);
}

#[test]
fn nan_e_infinito_rejeitados() {
    assert_text(r#"{"type":"line_chart","labels":["a"],"series":[{"name":"s","values":[NaN]}]}"#);
    assert_text(r#"{"type":"bar_chart","labels":["a"],"series":[{"name":"s","values":[1e999]}]}"#);
    assert_text(r#"{"type":"pie_chart","slices":[{"label":"a","value":Infinity}]}"#);
    assert_text(r#"{"type":"metric","label":"x","value":-1e400}"#);
}

#[test]
fn limites_de_series_e_pontos() {
    // 0 séries.
    assert_text(r#"{"type":"line_chart","labels":["a"],"series":[]}"#);
    // 9 séries.
    let series: Vec<String> = (0..9)
        .map(|i| format!(r#"{{"name":"s{i}","values":[1]}}"#))
        .collect();
    assert_text(&format!(
        r#"{{"type":"line_chart","labels":["a"],"series":[{}]}}"#,
        series.join(",")
    ));
    // 8 séries: válido.
    let series: Vec<String> = (0..8)
        .map(|i| format!(r#"{{"name":"s{i}","values":[1]}}"#))
        .collect();
    one_widget(&format!(
        r#"{{"type":"bar_chart","labels":["a"],"series":[{}]}}"#,
        series.join(",")
    ));
    // 0 pontos.
    assert_text(r#"{"type":"line_chart","labels":[],"series":[{"name":"s","values":[]}]}"#);
    // 200 pontos: válido; 201: inválido.
    one_widget(&format!(
        r#"{{"type":"line_chart","labels":{},"series":[{{"name":"s","values":{}}}]}}"#,
        labels(200),
        values(200)
    ));
    assert_text(&format!(
        r#"{{"type":"line_chart","labels":{},"series":[{{"name":"s","values":{}}}]}}"#,
        labels(201),
        values(201)
    ));
    // Comprimento de valores diferente do de rótulos.
    assert_text(r#"{"type":"bar_chart","labels":["a","b"],"series":[{"name":"s","values":[1]}]}"#);
}

#[test]
fn limites_da_pizza() {
    assert_text(r#"{"type":"pie_chart","slices":[]}"#);
    assert_text(
        r#"{"type":"pie_chart","slices":[{"label":"a","value":0},{"label":"b","value":0}]}"#,
    );
    assert_text(
        r#"{"type":"pie_chart","slices":[{"label":"a","value":-1},{"label":"b","value":5}]}"#,
    );
    let slices: Vec<String> = (0..13)
        .map(|i| format!(r#"{{"label":"f{i}","value":1}}"#))
        .collect();
    assert_text(&format!(
        r#"{{"type":"pie_chart","slices":[{}]}}"#,
        slices.join(",")
    ));
    let slices: Vec<String> = (0..12)
        .map(|i| format!(r#"{{"label":"f{i}","value":1}}"#))
        .collect();
    one_widget(&format!(
        r#"{{"type":"pie_chart","slices":[{}]}}"#,
        slices.join(",")
    ));
}

#[test]
fn limites_da_tabela() {
    assert_text(r#"{"type":"table","columns":[],"rows":[]}"#);
    assert_text(&format!(
        r#"{{"type":"table","columns":{},"rows":[]}}"#,
        strings(13)
    ));
    one_widget(&format!(
        r#"{{"type":"table","columns":{},"rows":[]}}"#,
        strings(12)
    ));
    // Linha com número errado de células.
    assert_text(r#"{"type":"table","columns":["a","b"],"rows":[["x"]]}"#);
    // Célula de tipo não permitido.
    assert_text(r#"{"type":"table","columns":["a"],"rows":[[true]]}"#);
    assert_text(r#"{"type":"table","columns":["a"],"rows":[[null]]}"#);
    // 200 linhas ok, 201 não.
    let rows = |n: usize| {
        let r: Vec<&str> = (0..n).map(|_| "[\"x\"]").collect();
        format!("[{}]", r.join(","))
    };
    one_widget(&format!(
        r#"{{"type":"table","columns":["a"],"rows":{}}}"#,
        rows(200)
    ));
    assert_text(&format!(
        r#"{{"type":"table","columns":["a"],"rows":{}}}"#,
        rows(201)
    ));
}

#[test]
fn limites_de_escolhas_e_botoes() {
    assert_text(r#"{"type":"choices","options":["só uma"]}"#);
    assert_text(&format!(r#"{{"type":"choices","options":{}}}"#, strings(9)));
    one_widget(&format!(r#"{{"type":"choices","options":{}}}"#, strings(8)));
    assert_text(r#"{"type":"buttons","buttons":[]}"#);
    let b: Vec<String> = (0..7).map(|i| format!(r#"{{"label":"b{i}"}}"#)).collect();
    assert_text(&format!(
        r#"{{"type":"buttons","buttons":[{}]}}"#,
        b.join(",")
    ));
    let b: Vec<String> = (0..6).map(|i| format!(r#"{{"label":"b{i}"}}"#)).collect();
    one_widget(&format!(
        r#"{{"type":"buttons","buttons":[{}]}}"#,
        b.join(",")
    ));
    // Rótulo clicável vazio não tem significado.
    assert_text(r#"{"type":"buttons","buttons":[{"label":"  "}]}"#);
    assert_text(r#"{"type":"choices","options":["a",""]}"#);
}

#[test]
fn metric_trend_invalida() {
    assert_text(r#"{"type":"metric","label":"x","value":1,"trend":"sideways"}"#);
    assert_text(r#"{"type":"metric","label":"x","value":[1]}"#);
    assert_text(r#"{"type":"metric","value":1}"#);
}

#[test]
fn limites_de_strings() {
    let t121 = "t".repeat(121);
    let t120 = "t".repeat(120);
    assert_text(&format!(
        r#"{{"type":"metric","title":"{t121}","label":"x","value":1}}"#
    ));
    one_widget(&format!(
        r#"{{"type":"metric","title":"{t120}","label":"x","value":1}}"#
    ));
    // Rótulos: até 80.
    let l81 = "é".repeat(81);
    let l80 = "é".repeat(80);
    assert_text(&format!(r#"{{"type":"choices","options":["{l81}","b"]}}"#));
    one_widget(&format!(r#"{{"type":"choices","options":["{l80}","b"]}}"#));
    assert_text(&format!(r#"{{"type":"metric","label":"{l81}","value":1}}"#));
    // Demais strings: até 200.
    let s201 = "s".repeat(201);
    let s200 = "s".repeat(200);
    assert_text(&format!(
        r#"{{"type":"table","columns":["a"],"rows":[["{s201}"]]}}"#
    ));
    one_widget(&format!(
        r#"{{"type":"table","columns":["a"],"rows":[["{s200}"]]}}"#
    ));
    assert_text(&format!(
        r#"{{"type":"choices","prompt":"{s201}","options":["a","b"]}}"#
    ));
}

#[test]
fn caracteres_de_controle_rejeitados() {
    assert_text(r#"{"type":"metric","label":"a\nb","value":1}"#);
    assert_text(r#"{"type":"metric","label":"a","value":"x\u0007"}"#);
    assert_text(r#"{"type":"table","columns":["a\tb"],"rows":[]}"#);
    assert_text(r#"{"type":"buttons","buttons":[{"label":"ok\u001b[31m"}]}"#);
    assert_text(
        r#"{"type":"line_chart","title":"t\r","labels":["a"],"series":[{"name":"s","values":[1]}]}"#,
    );
}

// ---------------------------------------------------------------------------
// Separação de segmentos
// ---------------------------------------------------------------------------

#[test]
fn texto_sem_blocos_fica_intacto() {
    let t = "Olá!\n\n```rust\nfn main() {}\n```\nfim";
    assert_eq!(split(t), vec![Segment::Text(t.to_string())]);
    assert!(split("").is_empty());
    assert!(split("  \n ").is_empty());
}

#[test]
fn multiplos_blocos_intercalados_com_texto() {
    let t = format!(
        "Veja:\n{}\nEntre os dois.\n{}\n{}\nFim.",
        block(r#"{"type":"metric","label":"A","value":1}"#),
        block(r#"{"type":"choices","options":["x","y"]}"#),
        block(r#"{"type":"buttons","buttons":[{"label":"ok"}]}"#),
    );
    let segs = split(&t);
    assert_eq!(segs.len(), 6, "{segs:?}");
    assert!(matches!(&segs[0], Segment::Text(s) if s.contains("Veja:")));
    assert!(matches!(&segs[1], Segment::Widget(w) if w.kind() == "metric"));
    assert!(matches!(&segs[2], Segment::Text(s) if s.contains("Entre os dois.")));
    assert!(matches!(&segs[3], Segment::Widget(w) if w.kind() == "choices"));
    // Só uma quebra de linha entre os blocos: texto em branco omitido.
    assert!(matches!(&segs[4], Segment::Widget(w) if w.kind() == "buttons"));
    assert!(matches!(&segs[5], Segment::Text(s) if s.trim() == "Fim."));
}

#[test]
fn ultimo_texto_apos_bloco_preservado() {
    let t = format!(
        "{}\nFim.",
        block(r#"{"type":"metric","label":"A","value":1}"#)
    );
    let segs = split(&t);
    assert_eq!(segs.len(), 2, "{segs:?}");
    assert!(matches!(&segs[1], Segment::Text(s) if s.trim() == "Fim."));
}

#[test]
fn bloco_invalido_entre_textos_preserva_texto_original() {
    let t = format!("antes\n{}\ndepois", block(r#"{"type":"nope"}"#));
    let segs = split(&t);
    assert_eq!(segs, vec![Segment::Text(t.clone())]);
}

#[test]
fn no_maximo_oito_widgets_por_mensagem() {
    let b = block(r#"{"type":"metric","label":"A","value":1}"#);
    let t: Vec<String> = (0..10).map(|_| b.clone()).collect();
    let segs = split(&t.join("\n"));
    let widgets = segs
        .iter()
        .filter(|s| matches!(s, Segment::Widget(_)))
        .count();
    assert_eq!(widgets, 8);
    let text: String = segs
        .iter()
        .filter_map(|s| match s {
            Segment::Text(t) => Some(t.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(text.matches("```kai-widget").count(), 2, "{segs:?}");
}

#[test]
fn bloco_com_crlf_e_espacos_na_cerca() {
    let t = "a\r\n```kai-widget  \r\n{\"type\":\"metric\",\"label\":\"A\",\"value\":1}\r\n```\r\nb";
    let segs = split(t);
    assert_eq!(segs.len(), 3, "{segs:?}");
    assert!(matches!(&segs[1], Segment::Widget(_)));
}

#[test]
fn cerca_de_outra_linguagem_nao_e_widget() {
    let t = "```kai-widgets\n{\"type\":\"metric\",\"label\":\"A\",\"value\":1}\n```";
    assert_eq!(split(t), vec![Segment::Text(t.to_string())]);
}

// ---------------------------------------------------------------------------
// SVG
// ---------------------------------------------------------------------------

fn assert_svg_seguro(svg: &str) {
    assert!(svg.starts_with("<svg"), "{svg}");
    assert!(svg.trim_end().ends_with("</svg>"));
    let lower = svg.to_lowercase();
    for proibido in [
        "<script",
        "href",
        "xlink",
        "<foreignobject",
        "url(",
        "@import",
        "<image",
    ] {
        assert!(!lower.contains(proibido), "SVG contém {proibido}: {svg}");
    }
    assert!(lower.contains("sans-serif"));
}

#[test]
fn svg_de_todos_os_graficos_e_seguro() {
    let ws = [
        r#"{"type":"line_chart","title":"L","labels":["a","b","c"],"series":[{"name":"s","values":[1,5,3]},{"name":"t","values":[-2,0,8]}]}"#,
        r#"{"type":"bar_chart","title":"B","labels":["a","b"],"series":[{"name":"s","values":[-3,4]}]}"#,
        r#"{"type":"pie_chart","title":"P","slices":[{"label":"a","value":1},{"label":"b","value":3}]}"#,
        r#"{"type":"pie_chart","slices":[{"label":"tudo","value":10}]}"#,
        r#"{"type":"line_chart","labels":["a"],"series":[{"name":"s","values":[0]}]}"#,
    ];
    for json in ws {
        let w = one_widget(json);
        for dark in [false, true] {
            let svg = chart_svg(
                &w,
                &SvgStyle {
                    dark,
                    width: 520,
                    height: 300,
                },
            )
            .expect("gráfico deve gerar SVG");
            assert_svg_seguro(&svg);
        }
    }
}

#[test]
fn svg_escapa_rotulos_maliciosos() {
    let w = one_widget(
        r#"{"type":"bar_chart","title":"<script>alert(1)</script>","labels":["a&b","\"x\"","'y'"],
            "series":[{"name":"<img src=x>","values":[1,2,3]},{"name":"ok","values":[3,2,1]}]}"#,
    );
    let svg = chart_svg(&w, &style()).unwrap();
    assert_svg_seguro(&svg);
    assert!(svg.contains("&lt;script&gt;"), "{svg}");
    assert!(svg.contains("a&amp;b"));
    assert!(svg.contains("&quot;x&quot;"));
    assert!(svg.contains("&apos;y&apos;"));
    assert!(svg.contains("&lt;img src=x&gt;"));
    assert!(!svg.contains("<img"));

    let p = one_widget(
        r#"{"type":"pie_chart","slices":[{"label":"<script>","value":1},{"label":"x\" onload=\"y","value":1}]}"#,
    );
    let svg = chart_svg(&p, &style()).unwrap();
    assert_svg_seguro(&svg);
    assert!(svg.contains("&lt;script&gt;"));
    assert!(!svg.contains("\" onload"));
}

#[test]
fn svg_legenda_so_com_mais_de_uma_serie() {
    let um = one_widget(
        r#"{"type":"line_chart","labels":["a","b"],"series":[{"name":"ÚNICA","values":[1,2]}]}"#,
    );
    let svg = chart_svg(&um, &style()).unwrap();
    assert!(
        !svg.contains("ÚNICA"),
        "série única não deveria ter legenda"
    );
    let dois = one_widget(
        r#"{"type":"line_chart","labels":["a","b"],"series":[{"name":"PRIMEIRA","values":[1,2]},{"name":"SEGUNDA","values":[2,1]}]}"#,
    );
    let svg = chart_svg(&dois, &style()).unwrap();
    assert!(svg.contains("PRIMEIRA") && svg.contains("SEGUNDA"));
}

#[test]
fn svg_amostra_rotulos_do_eixo_x() {
    let w = one_widget(&format!(
        r#"{{"type":"line_chart","labels":{},"series":[{{"name":"s","values":{}}}]}}"#,
        labels(200),
        values(200)
    ));
    let svg = chart_svg(&w, &style()).unwrap();
    let mostrados = (0..200)
        .filter(|i| svg.contains(&format!(">p{i}<")))
        .count();
    assert!(
        (2..=20).contains(&mostrados),
        "rótulos mostrados: {mostrados}"
    );
}

#[test]
fn svg_tem_tema_claro_e_escuro_diferentes() {
    let w =
        one_widget(r#"{"type":"bar_chart","labels":["a"],"series":[{"name":"s","values":[1]}]}"#);
    let claro = chart_svg(&w, &style()).unwrap();
    let escuro = chart_svg(
        &w,
        &SvgStyle {
            dark: true,
            ..style()
        },
    )
    .unwrap();
    assert_ne!(claro, escuro);
}

#[test]
fn svg_ausente_para_nao_graficos() {
    for json in [
        r#"{"type":"table","columns":["a"],"rows":[["x"]]}"#,
        r#"{"type":"metric","label":"x","value":1}"#,
        r#"{"type":"buttons","buttons":[{"label":"ok"}]}"#,
    ] {
        assert!(chart_svg(&one_widget(json), &style()).is_none());
    }
}

#[test]
fn svg_com_tamanho_minusculo_nao_quebra() {
    let w = one_widget(
        r#"{"type":"line_chart","labels":["a","b"],"series":[{"name":"s","values":[1,2]}]}"#,
    );
    let svg = chart_svg(
        &w,
        &SvgStyle {
            dark: false,
            width: 1,
            height: 1,
        },
    )
    .unwrap();
    assert_svg_seguro(&svg);
    assert!(!svg.contains("NaN") && !svg.contains("inf"));
}

// ---------------------------------------------------------------------------
// PROMPT
// ---------------------------------------------------------------------------

#[test]
fn prompt_descreve_formato_e_regras() {
    for termo in [
        "```kai-widget",
        "line_chart",
        "bar_chart",
        "pie_chart",
        "table",
        "metric",
        "choices",
        "buttons",
        "opcional",
        "escolhi:",
        "aprova",
    ] {
        assert!(PROMPT.contains(termo), "PROMPT deveria mencionar {termo}");
    }
}

#[test]
fn exemplos_do_prompt_sao_validos() {
    // Todo bloco de exemplo no PROMPT deve ser aceito pelo próprio validador.
    let segs = split(PROMPT);
    let n = segs
        .iter()
        .filter(|s| matches!(s, Segment::Widget(_)))
        .count();
    assert!(n >= 1, "PROMPT deveria trazer ao menos um exemplo válido");
    for s in &segs {
        if let Segment::Text(t) = s {
            assert!(
                !t.lines().any(|l| l.trim() == "```kai-widget"),
                "exemplo inválido no PROMPT: {t}"
            );
        }
    }
}
