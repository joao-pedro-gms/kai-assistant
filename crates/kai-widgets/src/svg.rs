//! Geração de SVG autocontido para os gráficos.
//!
//! O SVG não tem scripts, referências externas nem fontes externas (`font-family`
//! genérico `sans-serif`). Todo texto vindo do modelo passa por [`xml_escape`].
//! O fundo é transparente; a superfície fica por conta de quem exibe.

use std::f64::consts::{PI, TAU};
use std::fmt::Write as _;

use crate::format::{ellipsize, fmt_num, fmt_pct, fmt_tick, nice_ticks, xml_escape};
use crate::{Chart, PieChart, Widget};

/// Aparência do SVG: tema e tamanho em pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SvgStyle {
    pub dark: bool,
    pub width: u32,
    pub height: u32,
}

/// Menor tamanho desenhado; tamanhos menores são ampliados para caber o essencial.
const MIN_WIDTH: f64 = 220.0;
const MIN_HEIGHT: f64 = 150.0;
const PAD: f64 = 12.0;
const FONT: f64 = 11.0;
const TITLE_FONT: f64 = 14.0;
/// Largura média estimada de um caractere em `FONT` px.
const CHAR_W: f64 = 6.4;

/// Cores de um tema. Paleta categórica de 8 posições, em ordem fixa, validada para
/// daltonismo nos dois modos (mesmas matizes, passos próprios para fundo escuro).
struct Theme {
    text: &'static str,
    muted: &'static str,
    grid: &'static str,
    grid_opacity: &'static str,
    axis_opacity: &'static str,
    palette: [&'static str; 8],
    /// Tons neutros para fatias além da 8ª (nunca repetir matizes).
    extra: [&'static str; 4],
}

const LIGHT: Theme = Theme {
    text: "#191919",
    muted: "#666666",
    grid: "#191919",
    grid_opacity: "0.08",
    axis_opacity: "0.28",
    palette: [
        "#257de0", "#f47230", "#00b894", "#f2a600", "#ee7fac", "#008a17", "#6a4ce2", "#ec4647",
    ],
    extra: ["#5f6670", "#8a9099", "#b3b8bf", "#3e444c"],
};

const DARK: Theme = Theme {
    text: "#efefef",
    muted: "#9c9c9c",
    grid: "#efefef",
    grid_opacity: "0.10",
    axis_opacity: "0.32",
    palette: [
        "#338ced", "#e76624", "#00a888", "#d28e05", "#e24d8b", "#0aac23", "#9887ef", "#eb6263",
    ],
    extra: ["#8f959e", "#6b717a", "#b9bec5", "#50565e"],
};

impl Theme {
    fn color(&self, i: usize) -> &'static str {
        match self.palette.get(i) {
            Some(c) => c,
            None => self.extra[(i - self.palette.len()) % self.extra.len()],
        }
    }
}

/// Gera o SVG de um gráfico. `None` para widgets que não são gráficos (ou inválidos).
pub fn chart_svg(w: &Widget, style: &SvgStyle) -> Option<String> {
    if !w.is_chart() || !w.is_valid() {
        return None;
    }
    let theme = if style.dark { &DARK } else { &LIGHT };
    let width = f64::from(style.width).max(MIN_WIDTH);
    let height = f64::from(style.height).max(MIN_HEIGHT);
    let mut svg = Svg::new(width, height);
    let top = svg.title(w.title(), theme);
    match w {
        Widget::LineChart(c) => xy_chart(&mut svg, c, theme, top, false),
        Widget::BarChart(c) => xy_chart(&mut svg, c, theme, top, true),
        Widget::PieChart(p) => pie_chart(&mut svg, p, theme, top),
        _ => return None,
    }
    Some(svg.finish())
}

/// Coordenada com uma casa decimal (sempre finita: tamanhos e dados já foram limitados).
fn n(v: f64) -> String {
    let v = if v.is_finite() { v } else { 0.0 };
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

struct Svg {
    w: f64,
    h: f64,
    body: String,
}

impl Svg {
    fn new(w: f64, h: f64) -> Self {
        Svg {
            w,
            h,
            body: String::new(),
        }
    }

    /// Texto já escapado internamente; `content` é texto cru.
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        x: f64,
        y: f64,
        size: f64,
        fill: &str,
        anchor: &str,
        weight: u32,
        content: &str,
    ) {
        let _ = write!(
            self.body,
            r#"<text x="{}" y="{}" font-size="{}" fill="{fill}" text-anchor="{anchor}" font-weight="{weight}">{}</text>"#,
            n(x),
            n(y),
            n(size),
            xml_escape(content)
        );
    }

    fn line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, stroke: &str, opacity: &str) {
        let _ = write!(
            self.body,
            r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{stroke}" stroke-opacity="{opacity}" stroke-width="1"/>"#,
            n(x1),
            n(y1),
            n(x2),
            n(y2)
        );
    }

    fn swatch(&mut self, x: f64, y: f64, color: &str) {
        let _ = write!(
            self.body,
            r#"<rect x="{}" y="{}" width="10" height="10" rx="2" fill="{color}"/>"#,
            n(x),
            n(y)
        );
    }

    /// Desenha o título (se houver) e devolve o `y` onde o conteúdo começa.
    fn title(&mut self, title: Option<&str>, theme: &Theme) -> f64 {
        match title {
            Some(t) if !t.trim().is_empty() => {
                let max = ((self.w - 2.0 * PAD) / (TITLE_FONT * 0.6)) as usize;
                let t = ellipsize(t, max);
                self.text(
                    PAD,
                    PAD + TITLE_FONT,
                    TITLE_FONT,
                    theme.text,
                    "start",
                    600,
                    &t,
                );
                PAD + TITLE_FONT + 10.0
            }
            _ => PAD,
        }
    }

    /// Legenda horizontal com quebra de linha; devolve o `y` abaixo dela.
    fn legend(&mut self, names: &[&str], theme: &Theme, top: f64) -> f64 {
        let mut x = PAD;
        let mut y = top;
        for (i, name) in names.iter().enumerate() {
            let name = ellipsize(name, 24);
            let item_w = 10.0 + 6.0 + name.chars().count() as f64 * CHAR_W + 14.0;
            if x > PAD && x + item_w > self.w - PAD {
                x = PAD;
                y += 16.0;
            }
            self.swatch(x, y, theme.color(i));
            self.text(x + 16.0, y + 9.0, FONT, theme.muted, "start", 400, &name);
            x += item_w;
        }
        y + 20.0
    }

    fn finish(self) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" font-family="sans-serif">{body}</svg>"#,
            w = n(self.w),
            h = n(self.h),
            body = self.body
        )
    }
}

/// Limita valores extremos para que a escala nunca transborde.
fn clampv(v: f64) -> f64 {
    v.clamp(-1e300, 1e300)
}

/// Gráfico de linha (`bars == false`) ou de barras agrupadas.
fn xy_chart(svg: &mut Svg, c: &Chart, theme: &Theme, top: f64, bars: bool) {
    let mut top = top;
    if c.series.len() > 1 {
        let names: Vec<&str> = c.series.iter().map(|s| s.name.as_str()).collect();
        top = svg.legend(&names, theme, top);
    }

    // Escala Y.
    let all = c
        .series
        .iter()
        .flat_map(|s| s.values.iter().copied().map(clampv));
    let (mut lo, mut hi) = all.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
        (lo.min(v), hi.max(v))
    });
    if bars {
        // Barras sempre partem do zero.
        lo = lo.min(0.0);
        hi = hi.max(0.0);
    }
    let (ticks, step) = nice_ticks(lo, hi, 5);
    let y_min = ticks[0];
    let y_max = ticks[ticks.len() - 1];
    let magnitude = y_min.abs().max(y_max.abs());
    let tick_labels: Vec<String> = ticks
        .iter()
        .map(|t| fmt_tick(*t, step, magnitude))
        .collect();
    let label_w = tick_labels
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(1) as f64
        * CHAR_W;

    let x0 = PAD + label_w + 8.0;
    let x1 = svg.w - PAD - if bars { 0.0 } else { 10.0 };
    let y0 = top + 6.0;
    let y1 = (svg.h - PAD - FONT - 8.0).max(y0 + 20.0);
    let (pw, ph) = ((x1 - x0).max(1.0), y1 - y0);
    let span = y_max - y_min;
    let sy = |v: f64| y1 - (clampv(v) - y_min) / span * ph;

    // Grade horizontal discreta e rótulos do eixo Y.
    for (t, label) in ticks.iter().zip(&tick_labels) {
        let y = sy(*t);
        let opacity = if *t == 0.0 {
            theme.axis_opacity
        } else {
            theme.grid_opacity
        };
        svg.line(x0, y, x1, y, theme.grid, opacity);
        svg.text(x0 - 8.0, y + 4.0, FONT, theme.muted, "end", 400, label);
    }
    // Linha de base na parte de baixo, se o zero não estiver lá.
    if y_min != 0.0 {
        svg.line(x0, y1, x1, y1, theme.grid, theme.axis_opacity);
    }

    let count = c.labels.len();
    let band = pw / count as f64;
    let x_at = |i: usize| -> f64 {
        if bars {
            x0 + band * (i as f64 + 0.5)
        } else if count == 1 {
            x0 + pw / 2.0
        } else {
            x0 + pw * i as f64 / (count - 1) as f64
        }
    };

    // Rótulos do eixo X, amostrados para não colidirem.
    let shown: Vec<String> = c.labels.iter().map(|l| ellipsize(l, 12)).collect();
    let widest = shown
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(1)
        .max(1) as f64
        * CHAR_W
        + 10.0;
    let max_labels = ((pw / widest).floor() as usize).max(1);
    let every = count.div_ceil(max_labels).max(1);
    for (i, label) in shown.iter().enumerate() {
        if i % every == 0 {
            svg.text(
                x_at(i),
                y1 + FONT + 6.0,
                FONT,
                theme.muted,
                "middle",
                400,
                label,
            );
        }
    }

    if bars {
        let groups = c.series.len() as f64;
        let inner = band * 0.72;
        let gap = if groups > 1.0 { 2.0 } else { 0.0 };
        let bw = ((inner - gap * (groups - 1.0)) / groups).max(1.0);
        let zero = sy(0.0);
        for (si, s) in c.series.iter().enumerate() {
            let color = theme.color(si);
            for (i, v) in s.values.iter().enumerate() {
                let x = x_at(i) - inner / 2.0 + si as f64 * (bw + gap);
                bar(svg, x, bw, zero, sy(*v), color);
            }
        }
    } else {
        let markers = count <= 30;
        for (si, s) in c.series.iter().enumerate() {
            let color = theme.color(si);
            let points: Vec<String> = s
                .values
                .iter()
                .enumerate()
                .map(|(i, v)| format!("{},{}", n(x_at(i)), n(sy(*v))))
                .collect();
            if count > 1 {
                let _ = write!(
                    svg.body,
                    r#"<polyline points="{}" fill="none" stroke="{color}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>"#,
                    points.join(" ")
                );
            }
            if markers {
                let r = if count == 1 { 4.0 } else { 3.0 };
                for (i, v) in s.values.iter().enumerate() {
                    let _ = write!(
                        svg.body,
                        r#"<circle cx="{}" cy="{}" r="{}" fill="{color}"/>"#,
                        n(x_at(i)),
                        n(sy(*v)),
                        n(r)
                    );
                }
            }
        }
    }
}

/// Barra com a ponta de dados arredondada e a base reta no zero.
fn bar(svg: &mut Svg, x: f64, w: f64, zero: f64, yv: f64, color: &str) {
    let h = (zero - yv).abs();
    if h < 0.5 {
        let _ = write!(
            svg.body,
            r#"<rect x="{}" y="{}" width="{}" height="1" fill="{color}"/>"#,
            n(x),
            n(zero - 0.5),
            n(w)
        );
        return;
    }
    let r = 3.0f64.min(w / 2.0).min(h);
    // Positivo: ponta em cima; negativo: ponta embaixo.
    let a = if yv < zero { yv + r } else { yv - r };
    let d = format!(
        "M{x0} {z} V{a} Q{x0} {yv} {b} {yv} H{c} Q{x1} {yv} {x1} {a} V{z} Z",
        x0 = n(x),
        x1 = n(x + w),
        z = n(zero),
        a = n(a),
        yv = n(yv),
        b = n(x + r),
        c = n(x + w - r)
    );
    let _ = write!(svg.body, r#"<path d="{d}" fill="{color}"/>"#);
}

/// Ponto no círculo de raio `r` no ângulo `a` (radianos, 0 = topo, sentido horário).
fn polar(cx: f64, cy: f64, r: f64, a: f64) -> (f64, f64) {
    (cx + r * a.sin(), cy - r * a.cos())
}

/// Pizza desenhada como rosca, com legenda e total no centro.
fn pie_chart(svg: &mut Svg, p: &PieChart, theme: &Theme, top: f64) {
    let total: f64 = p.slices.iter().map(|s| s.value).sum();
    let avail_h = svg.h - top - PAD;
    // Legenda à direita: reserva cerca de 45% da largura.
    let legend_w = (svg.w * 0.45).min(240.0);
    let ring_area = svg.w - 2.0 * PAD - legend_w;
    let outer = (avail_h.min(ring_area) / 2.0 - 2.0).max(20.0);
    let inner = outer * 0.62;
    let cx = PAD + ring_area / 2.0;
    let cy = top + avail_h / 2.0;

    let visible = p.slices.iter().filter(|s| s.value > 0.0).count();
    let gap = if visible > 1 { 0.02 } else { 0.0 };
    let mut angle = 0.0f64;
    for (i, s) in p.slices.iter().enumerate() {
        if s.value <= 0.0 {
            continue;
        }
        let frac = s.value / total;
        let sweep = frac * TAU;
        let color = theme.color(i);
        if frac >= 0.9999 {
            // Anel completo: dois círculos com regra par-ímpar.
            let d = format!(
                "M{a} {cy} A{o} {o} 0 1 1 {b} {cy} A{o} {o} 0 1 1 {a} {cy} Z M{c} {cy} A{r} {r} 0 1 0 {e} {cy} A{r} {r} 0 1 0 {c} {cy} Z",
                a = n(cx + outer),
                b = n(cx - outer),
                c = n(cx + inner),
                e = n(cx - inner),
                cy = n(cy),
                o = n(outer),
                r = n(inner)
            );
            let _ = write!(
                svg.body,
                r#"<path d="{d}" fill="{color}" fill-rule="evenodd"/>"#
            );
        } else {
            let (a0, a1) = if sweep > 2.0 * gap {
                (angle + gap / 2.0, angle + sweep - gap / 2.0)
            } else {
                (angle, angle + sweep)
            };
            let large = if a1 - a0 > PI { 1 } else { 0 };
            let (ox0, oy0) = polar(cx, cy, outer, a0);
            let (ox1, oy1) = polar(cx, cy, outer, a1);
            let (ix1, iy1) = polar(cx, cy, inner, a1);
            let (ix0, iy0) = polar(cx, cy, inner, a0);
            let d = format!(
                "M{} {} A{o} {o} 0 {large} 1 {} {} L{} {} A{r} {r} 0 {large} 0 {} {} Z",
                n(ox0),
                n(oy0),
                n(ox1),
                n(oy1),
                n(ix1),
                n(iy1),
                n(ix0),
                n(iy0),
                o = n(outer),
                r = n(inner)
            );
            let _ = write!(svg.body, r#"<path d="{d}" fill="{color}"/>"#);
        }
        angle += sweep;
    }

    // Total no centro da rosca.
    svg.text(
        cx,
        cy + 2.0,
        TITLE_FONT,
        theme.text,
        "middle",
        600,
        &fmt_num(total),
    );
    svg.text(
        cx,
        cy + 16.0,
        FONT - 1.0,
        theme.muted,
        "middle",
        400,
        "total",
    );

    // Legenda com percentuais.
    let rows = p.slices.len() as f64;
    let row_h = ((avail_h - 4.0) / rows).clamp(12.0, 20.0);
    let lx = svg.w - PAD - legend_w + 12.0;
    let mut ly = cy - rows * row_h / 2.0;
    let max_chars = ((legend_w - 70.0) / CHAR_W).max(4.0) as usize;
    for (i, s) in p.slices.iter().enumerate() {
        let pct = s.value / total * 100.0;
        svg.swatch(lx, ly + (row_h - 10.0) / 2.0, theme.color(i));
        svg.text(
            lx + 16.0,
            ly + row_h / 2.0 + 4.0,
            FONT,
            theme.text,
            "start",
            400,
            &ellipsize(&s.label, max_chars),
        );
        svg.text(
            svg.w - PAD,
            ly + row_h / 2.0 + 4.0,
            FONT,
            theme.muted,
            "end",
            400,
            &format!("{}%", fmt_pct(pct)),
        );
        ly += row_h;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordenadas_compactas_e_finitas() {
        assert_eq!(n(3.0), "3");
        assert_eq!(n(3.26), "3.3");
        assert_eq!(n(f64::NAN), "0");
    }

    #[test]
    fn cores_alem_da_paleta_sao_neutras() {
        assert_eq!(LIGHT.color(0), "#257de0");
        assert_eq!(LIGHT.color(8), LIGHT.extra[0]);
        assert_ne!(DARK.color(1), LIGHT.color(1));
    }
}
