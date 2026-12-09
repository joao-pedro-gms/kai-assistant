//! Formatação de números (pt-BR), escape XML, escala "bonita" e texto alternativo.

use crate::{Cell, Trend, Widget};

/// Escapa texto para XML (conteúdo e atributos): `& < > " '`.
pub(crate) fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// Corta o texto em `max` caracteres, terminando com reticências quando cortado.
pub(crate) fn ellipsize(s: &str, max: usize) -> String {
    let max = max.max(1);
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Número legível em pt-BR: inteiros sem casas, decimais com vírgula e até 4 casas.
pub(crate) fn fmt_num(v: f64) -> String {
    if !v.is_finite() {
        return "—".to_string();
    }
    if v == 0.0 {
        return "0".to_string();
    }
    if v.abs() >= 1e15 || v.abs() < 1e-4 {
        return format!("{v:e}").replace('.', ",");
    }
    if v.fract() == 0.0 {
        return format!("{v:.0}");
    }
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.replace('.', ",")
}

/// Percentual com no máximo uma casa decimal ("52", "33,3"), sem o símbolo.
pub(crate) fn fmt_pct(pct: f64) -> String {
    fmt_num((pct * 10.0).round() / 10.0)
}

/// Rótulo compacto para ticks do eixo, com casas decimais coerentes com o passo.
/// `magnitude` (o maior valor absoluto do eixo) escolhe um sufixo único para todo o eixo.
pub(crate) fn fmt_tick(v: f64, step: f64, magnitude: f64) -> String {
    let abs = magnitude.abs().max(v.abs()).max(step.abs());
    if abs >= 1e15 {
        return format!("{v:e}").replace('.', ",");
    }
    let (div, suffix) = if abs >= 1e9 {
        (1e9, " bi")
    } else if abs >= 1e6 {
        (1e6, " mi")
    } else if abs >= 1e4 {
        (1e3, " mil")
    } else {
        (1.0, "")
    };
    let (v, step) = (v / div, step / div);
    let mut decimals = 0usize;
    while decimals < 8 {
        let scaled = step * 10f64.powi(decimals as i32);
        if (scaled - scaled.round()).abs() <= 1e-6 * scaled.abs().max(1.0) {
            break;
        }
        decimals += 1;
    }
    if v.abs() < step.abs() * 1e-9 {
        return "0".to_string();
    }
    let s = format!("{v:.decimals$}").replace('.', ",");
    format!("{s}{suffix}")
}

/// Passo "bonito" (1, 2, 2,5, 5 × 10ⁿ) próximo de `raw`.
fn nice_step(raw: f64) -> f64 {
    if !(raw.is_finite() && raw > 0.0) {
        return 1.0;
    }
    let mag = 10f64.powf(raw.log10().floor());
    let norm = raw / mag;
    let m = if norm <= 1.0 {
        1.0
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 2.5 {
        2.5
    } else if norm <= 5.0 {
        5.0
    } else {
        10.0
    };
    m * mag
}

/// Ticks "bonitos" cobrindo `[min, max]`, com cerca de `target` intervalos.
/// Devolve os ticks em ordem crescente (ao menos dois) e o passo.
pub(crate) fn nice_ticks(min: f64, max: f64, target: usize) -> (Vec<f64>, f64) {
    let (mut lo, mut hi) = if min.is_finite() && max.is_finite() {
        (min.min(max), min.max(max))
    } else {
        (0.0, 1.0)
    };
    if hi - lo <= f64::EPSILON * hi.abs().max(lo.abs()).max(1.0) {
        if lo == 0.0 {
            hi = 1.0;
        } else {
            let d = lo.abs() * 0.1;
            lo -= d;
            hi += d;
        }
    }
    let step = nice_step((hi - lo) / target.max(1) as f64);
    let start = (lo / step).floor() * step;
    let end = (hi / step).ceil() * step;
    let count = ((end - start) / step).round().clamp(1.0, 50.0) as usize;
    let ticks = (0..=count)
        .map(|i| {
            let t = start + i as f64 * step;
            if t.abs() < step * 1e-9 {
                0.0
            } else {
                t
            }
        })
        .collect();
    (ticks, step)
}

pub(crate) fn fmt_cell(c: &Cell) -> String {
    match c {
        Cell::Number(n) => fmt_num(*n),
        Cell::Text(s) => s.clone(),
    }
}

fn header(kind: &str, title: Option<&str>) -> String {
    match title {
        Some(t) => format!("{kind}: {t}"),
        None => kind.to_string(),
    }
}

/// Texto alternativo de qualquer widget.
pub(crate) fn fallback_text(w: &Widget) -> String {
    let mut lines: Vec<String> = Vec::new();
    match w {
        Widget::LineChart(c) | Widget::BarChart(c) => {
            let kind = if matches!(w, Widget::LineChart(_)) {
                "Gráfico de linhas"
            } else {
                "Gráfico de barras"
            };
            lines.push(header(kind, c.title.as_deref()));
            for s in &c.series {
                let pts: Vec<String> = c
                    .labels
                    .iter()
                    .zip(&s.values)
                    .map(|(l, v)| format!("{l} = {}", fmt_num(*v)))
                    .collect();
                lines.push(format!("- {}: {}", s.name, pts.join("; ")));
            }
        }
        Widget::PieChart(p) => {
            lines.push(header("Gráfico de pizza", p.title.as_deref()));
            let total: f64 = p.slices.iter().map(|s| s.value).sum();
            for s in &p.slices {
                let pct = if total > 0.0 {
                    s.value / total * 100.0
                } else {
                    0.0
                };
                lines.push(format!(
                    "- {}: {} ({}%)",
                    s.label,
                    fmt_num(s.value),
                    fmt_pct(pct)
                ));
            }
        }
        Widget::Table(t) => {
            if let Some(title) = &t.title {
                lines.push(title.clone());
            }
            let row = |cells: Vec<String>| {
                let cells: Vec<String> = cells.into_iter().map(|c| c.replace('|', "\\|")).collect();
                format!("| {} |", cells.join(" | "))
            };
            lines.push(row(t.columns.clone()));
            lines.push(row(t.columns.iter().map(|_| "---".to_string()).collect()));
            for r in &t.rows {
                lines.push(row(r.iter().map(fmt_cell).collect()));
            }
        }
        Widget::Metric(m) => {
            if let Some(title) = &m.title {
                lines.push(title.clone());
            }
            let mut line = format!("{}: {}", m.label, fmt_cell(&m.value));
            let trend = m.trend.map(|t| match t {
                Trend::Up => "em alta",
                Trend::Down => "em queda",
                Trend::Flat => "estável",
            });
            let extra: Vec<&str> = m.delta.as_deref().into_iter().chain(trend).collect();
            if !extra.is_empty() {
                line.push_str(&format!(" ({})", extra.join(", ")));
            }
            lines.push(line);
        }
        Widget::Choices(c) => {
            if let Some(title) = &c.title {
                lines.push(title.clone());
            }
            if let Some(prompt) = &c.prompt {
                lines.push(prompt.clone());
            }
            for (i, o) in c.options.iter().enumerate() {
                lines.push(format!("{}. {o}", i + 1));
            }
        }
        Widget::Buttons(b) => {
            if let Some(title) = &b.title {
                lines.push(title.clone());
            }
            let labels: Vec<String> = b.buttons.iter().map(|b| format!("[{}]", b.label)).collect();
            lines.push(labels.join(" "));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_xml_cobre_os_cinco_caracteres() {
        assert_eq!(
            xml_escape(r#"<a href="x">&'</a>"#),
            "&lt;a href=&quot;x&quot;&gt;&amp;&apos;&lt;/a&gt;"
        );
    }

    #[test]
    fn numeros_em_pt_br() {
        assert_eq!(fmt_num(30.0), "30");
        assert_eq!(fmt_num(-0.0), "0");
        assert_eq!(fmt_num(25.5), "25,5");
        assert_eq!(fmt_num(1.0 / 3.0), "0,3333");
        assert_eq!(fmt_num(-1234.0), "-1234");
        assert!(fmt_num(1e300).contains('e'));
        assert_eq!(fmt_pct(52.0), "52");
        assert_eq!(fmt_pct(100.0 / 3.0), "33,3");
    }

    #[test]
    fn ticks_bonitos_positivos() {
        let (t, step) = nice_ticks(0.0, 97.0, 5);
        assert_eq!(step, 20.0);
        assert_eq!(t, vec![0.0, 20.0, 40.0, 60.0, 80.0, 100.0]);
    }

    #[test]
    fn ticks_bonitos_com_negativos() {
        let (t, step) = nice_ticks(-3.0, 8.0, 5);
        assert_eq!(step, 2.5);
        assert_eq!(t.first().copied(), Some(-5.0));
        assert_eq!(t.last().copied(), Some(10.0));
        assert!(t.contains(&0.0));
    }

    #[test]
    fn ticks_com_valor_constante_ou_extremo() {
        let (t, _) = nice_ticks(0.0, 0.0, 5);
        assert!(t.len() >= 2 && t[0] == 0.0);
        let (t, _) = nice_ticks(7.0, 7.0, 5);
        assert!(t[0] <= 7.0 && *t.last().unwrap() >= 7.0 && t.len() >= 2);
        let (t, step) = nice_ticks(-1e300, 1e300, 5);
        assert!(step.is_finite() && t.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn rotulos_de_tick() {
        assert_eq!(fmt_tick(2.5, 2.5, 10.0), "2,5");
        assert_eq!(fmt_tick(-5.0, 2.5, 10.0), "-5,0");
        assert_eq!(fmt_tick(20000.0, 5000.0, 20000.0), "20 mil");
        // Mesmo sufixo em todo o eixo.
        assert_eq!(fmt_tick(5000.0, 5000.0, 20000.0), "5 mil");
        assert_eq!(fmt_tick(0.0, 5000.0, 20000.0), "0");
        assert_eq!(fmt_tick(2_500_000.0, 500_000.0, 3e6), "2,5 mi");
        assert_eq!(fmt_tick(0.0, 0.25, 1.0), "0");
    }

    #[test]
    fn reticencias() {
        assert_eq!(ellipsize("abcdef", 4), "abc…");
        assert_eq!(ellipsize("abc", 4), "abc");
    }
}
