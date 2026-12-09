//! Widgets declarativos que o modelo pode escrever dentro da resposta.
//!
//! O modelo emite um bloco cercado iniciado pela linha ```` ```kai-widget ```` e terminado
//! pela linha ```` ``` ````, contendo um único objeto JSON de um vocabulário **fechado**
//! (gráficos de linha, barra e pizza; tabela; métrica; escolhas; botões).
//!
//! Esta crate é pura: não faz IO, não usa rede e nunca executa nada vindo do modelo.
//! [`split`] separa o texto em segmentos; um bloco que não passa na validação vira
//! texto simples (nunca erro). [`chart_svg`] desenha os gráficos como SVG autocontido.
//!
//! Regra dura: widgets interativos (escolhas e botões) apenas produzem uma mensagem do
//! usuário (`escolhi: <rótulo>`); nunca aprovam uma Ação.

mod format;
mod plain;
mod prompt;
mod svg;

use serde::{Deserialize, Serialize};

pub use plain::{to_plain, PlainStream};
pub use prompt::PROMPT;
pub use svg::{chart_svg, SvgStyle};

/// Linha que abre um bloco de widget.
const FENCE_OPEN: &str = "```kai-widget";
/// Linha que fecha um bloco de widget.
const FENCE_CLOSE: &str = "```";
/// Máximo de widgets aceitos por mensagem; os excedentes viram texto.
pub const MAX_WIDGETS: usize = 8;

const MAX_TITLE: usize = 120;
const MAX_LABEL: usize = 80;
const MAX_TEXT: usize = 200;
const MAX_SERIES: usize = 8;
const MAX_POINTS: usize = 200;
const MAX_SLICES: usize = 12;
const MAX_COLUMNS: usize = 12;
const MAX_ROWS: usize = 200;
const MIN_OPTIONS: usize = 2;
const MAX_OPTIONS: usize = 8;
const MAX_BUTTONS: usize = 6;

/// Pedaço de uma resposta: texto livre ou um widget validado.
#[derive(Debug, Clone, PartialEq)]
pub enum Segment {
    Text(String),
    Widget(Widget),
}

/// Widget do vocabulário fechado. O campo `type` do JSON escolhe a variante.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Widget {
    LineChart(Chart),
    BarChart(Chart),
    PieChart(PieChart),
    Table(Table),
    Metric(Metric),
    Choices(Choices),
    Buttons(Buttons),
}

/// Gráfico de linha ou barra: rótulos do eixo X e uma ou mais séries.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Chart {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub labels: Vec<String>,
    pub series: Vec<Series>,
}

/// Série de um gráfico: nome e um valor por rótulo.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Series {
    pub name: String,
    pub values: Vec<f64>,
}

/// Gráfico de pizza (desenhado como rosca).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PieChart {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub slices: Vec<Slice>,
}

/// Fatia da pizza.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Slice {
    pub label: String,
    pub value: f64,
}

/// Tabela simples de texto e números.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

/// Valor que pode ser texto ou número (células de tabela, valor de métrica).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Cell {
    Number(f64),
    Text(String),
}

impl std::fmt::Display for Cell {
    /// Número formatado no padrão pt-BR ou o texto como veio.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format::fmt_cell(self))
    }
}

impl Metric {
    /// Valor pronto para exibir.
    pub fn value_text(&self) -> String {
        self.value.to_string()
    }

    /// "up" | "down" | "flat" | "" (sem tendência).
    pub fn trend_str(&self) -> &'static str {
        match self.trend {
            Some(Trend::Up) => "up",
            Some(Trend::Down) => "down",
            Some(Trend::Flat) => "flat",
            None => "",
        }
    }
}

/// Cartão de métrica.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Metric {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub label: String,
    pub value: Cell,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trend: Option<Trend>,
}

/// Tendência de uma métrica.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Trend {
    Up,
    Down,
    Flat,
}

/// Lista de opções; clicar envia a opção como mensagem do usuário.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Choices {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    pub options: Vec<String>,
}

/// Grupo de botões; clicar envia o rótulo como mensagem do usuário.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Buttons {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub buttons: Vec<Button>,
}

/// Botão: só um rótulo. Não há campo de ação, de propósito.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Button {
    pub label: String,
}

/// Separa o texto do assistente em segmentos de texto e widgets, preservando a ordem.
///
/// Blocos inválidos, não fechados ou além do limite de [`MAX_WIDGETS`] permanecem como
/// texto cru. Textos adjacentes são fundidos; texto vazio ou só com espaços é omitido.
pub fn split(text: &str) -> Vec<Segment> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut segments = Vec::new();
    let mut pending = String::new();
    let mut widgets = 0usize;
    let mut i = 0;

    while i < lines.len() {
        if lines[i].trim() == FENCE_OPEN {
            let close = (i + 1..lines.len()).find(|&j| lines[j].trim() == FENCE_CLOSE);
            let Some(end) = close else {
                // Bloco não fechado: o resto inteiro é texto.
                lines[i..].iter().for_each(|l| pending.push_str(l));
                break;
            };
            let parsed = if widgets < MAX_WIDGETS {
                parse_widget(&lines[i + 1..end].concat())
            } else {
                None
            };
            match parsed {
                Some(widget) => {
                    flush_text(&mut segments, &mut pending, true);
                    segments.push(Segment::Widget(widget));
                    widgets += 1;
                }
                None => lines[i..=end].iter().for_each(|l| pending.push_str(l)),
            }
            i = end + 1;
            continue;
        }
        pending.push_str(lines[i]);
        i += 1;
    }
    flush_text(&mut segments, &mut pending, false);
    segments
}

/// Emite o texto acumulado, se não estiver em branco. Antes de um widget, remove a quebra
/// de linha que precedia a cerca.
fn flush_text(segments: &mut Vec<Segment>, pending: &mut String, before_widget: bool) {
    let mut text = std::mem::take(pending);
    if before_widget {
        if text.ends_with("\r\n") {
            text.truncate(text.len() - 2);
        } else if text.ends_with('\n') {
            text.truncate(text.len() - 1);
        }
    }
    if !text.trim().is_empty() {
        segments.push(Segment::Text(text));
    }
}

/// Interpreta e valida o corpo JSON de um bloco. `None` se qualquer regra falhar.
fn parse_widget(body: &str) -> Option<Widget> {
    let widget: Widget = serde_json::from_str(body).ok()?;
    widget.is_valid().then_some(widget)
}

/// Texto permitido: até `max` caracteres e sem nenhum caractere de controle.
fn ok_text(s: &str, max: usize) -> bool {
    s.chars().count() <= max && !s.chars().any(char::is_control)
}

/// Rótulo clicável: texto válido e não vazio.
fn ok_clickable(s: &str) -> bool {
    ok_text(s, MAX_LABEL) && !s.trim().is_empty()
}

fn ok_title(t: &Option<String>) -> bool {
    t.as_deref().is_none_or(|t| ok_text(t, MAX_TITLE))
}

fn ok_cell(c: &Cell) -> bool {
    match c {
        Cell::Number(n) => n.is_finite(),
        Cell::Text(s) => ok_text(s, MAX_TEXT),
    }
}

impl Widget {
    /// Confere todos os limites do vocabulário.
    pub(crate) fn is_valid(&self) -> bool {
        match self {
            Widget::LineChart(c) | Widget::BarChart(c) => {
                let n = c.labels.len();
                ok_title(&c.title)
                    && (1..=MAX_POINTS).contains(&n)
                    && (1..=MAX_SERIES).contains(&c.series.len())
                    && c.labels.iter().all(|l| ok_text(l, MAX_LABEL))
                    && c.series.iter().all(|s| {
                        ok_text(&s.name, MAX_LABEL)
                            && s.values.len() == n
                            && s.values.iter().all(|v| v.is_finite())
                    })
            }
            Widget::PieChart(p) => {
                let sum: f64 = p.slices.iter().map(|s| s.value).sum();
                ok_title(&p.title)
                    && (1..=MAX_SLICES).contains(&p.slices.len())
                    && p.slices.iter().all(|s| {
                        ok_text(&s.label, MAX_LABEL) && s.value.is_finite() && s.value >= 0.0
                    })
                    && sum.is_finite()
                    && sum > 0.0
            }
            Widget::Table(t) => {
                let cols = t.columns.len();
                ok_title(&t.title)
                    && (1..=MAX_COLUMNS).contains(&cols)
                    && t.rows.len() <= MAX_ROWS
                    && t.columns.iter().all(|c| ok_text(c, MAX_LABEL))
                    && t.rows
                        .iter()
                        .all(|r| r.len() == cols && r.iter().all(ok_cell))
            }
            Widget::Metric(m) => {
                ok_title(&m.title)
                    && ok_text(&m.label, MAX_LABEL)
                    && ok_cell(&m.value)
                    && m.delta.as_deref().is_none_or(|d| ok_text(d, MAX_TEXT))
            }
            Widget::Choices(c) => {
                ok_title(&c.title)
                    && c.prompt.as_deref().is_none_or(|p| ok_text(p, MAX_TEXT))
                    && (MIN_OPTIONS..=MAX_OPTIONS).contains(&c.options.len())
                    && c.options.iter().all(|o| ok_clickable(o))
            }
            Widget::Buttons(b) => {
                ok_title(&b.title)
                    && (1..=MAX_BUTTONS).contains(&b.buttons.len())
                    && b.buttons.iter().all(|b| ok_clickable(&b.label))
            }
        }
    }

    /// Nome do tipo, igual ao campo `type` do JSON.
    pub fn kind(&self) -> &'static str {
        match self {
            Widget::LineChart(_) => "line_chart",
            Widget::BarChart(_) => "bar_chart",
            Widget::PieChart(_) => "pie_chart",
            Widget::Table(_) => "table",
            Widget::Metric(_) => "metric",
            Widget::Choices(_) => "choices",
            Widget::Buttons(_) => "buttons",
        }
    }

    /// Título opcional do widget.
    pub fn title(&self) -> Option<&str> {
        match self {
            Widget::LineChart(c) | Widget::BarChart(c) => c.title.as_deref(),
            Widget::PieChart(p) => p.title.as_deref(),
            Widget::Table(t) => t.title.as_deref(),
            Widget::Metric(m) => m.title.as_deref(),
            Widget::Choices(c) => c.title.as_deref(),
            Widget::Buttons(b) => b.title.as_deref(),
        }
    }

    /// Escolhas e botões: aceitam um clique do usuário.
    pub fn is_interactive(&self) -> bool {
        matches!(self, Widget::Choices(_) | Widget::Buttons(_))
    }

    /// Gráficos de linha, barra e pizza: desenhados por [`chart_svg`].
    pub fn is_chart(&self) -> bool {
        matches!(
            self,
            Widget::LineChart(_) | Widget::BarChart(_) | Widget::PieChart(_)
        )
    }

    /// Rótulos clicáveis, na ordem. Vazio se o widget não for interativo.
    pub fn options(&self) -> Vec<String> {
        match self {
            Widget::Choices(c) => c.options.clone(),
            Widget::Buttons(b) => b.buttons.iter().map(|b| b.label.clone()).collect(),
            _ => Vec::new(),
        }
    }

    /// Mensagem do usuário correspondente ao clique na opção `index`.
    pub fn reply_for(&self, index: usize) -> Option<String> {
        self.options()
            .get(index)
            .map(|label| format!("escolhi: {label}"))
    }

    /// Representação em texto, para TUI/CLI e acessibilidade.
    pub fn fallback_text(&self) -> String {
        format::fallback_text(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chart(values: Vec<f64>) -> Widget {
        Widget::LineChart(Chart {
            title: None,
            labels: (0..values.len()).map(|i| i.to_string()).collect(),
            series: vec![Series {
                name: "s".into(),
                values,
            }],
        })
    }

    #[test]
    fn validacao_rejeita_nao_finitos_construidos_a_mao() {
        assert!(chart(vec![1.0, 2.0]).is_valid());
        assert!(!chart(vec![1.0, f64::NAN]).is_valid());
        assert!(!chart(vec![f64::INFINITY]).is_valid());
        assert!(!chart(vec![f64::NEG_INFINITY]).is_valid());
        let pie = Widget::PieChart(PieChart {
            title: None,
            slices: vec![
                Slice {
                    label: "a".into(),
                    value: f64::MAX,
                },
                Slice {
                    label: "b".into(),
                    value: f64::MAX,
                },
            ],
        });
        assert!(!pie.is_valid(), "soma infinita deve ser rejeitada");
        let m = Widget::Metric(Metric {
            title: None,
            label: "x".into(),
            value: Cell::Number(f64::NAN),
            delta: None,
            trend: None,
        });
        assert!(!m.is_valid());
    }

    #[test]
    fn chart_svg_recusa_widget_invalido() {
        let style = SvgStyle {
            dark: false,
            width: 400,
            height: 200,
        };
        assert!(chart_svg(&chart(vec![f64::NAN]), &style).is_none());
        assert!(chart_svg(&chart(vec![1.0]), &style).is_some());
    }

    #[test]
    fn ok_text_conta_caracteres_e_nao_bytes() {
        assert!(ok_text(&"ç".repeat(80), 80));
        assert!(!ok_text(&"ç".repeat(81), 80));
        assert!(!ok_text("a\u{0085}b", 80), "controle C1 também é recusado");
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    #[test]
    fn metric_helpers() {
        let m = Metric {
            title: None,
            label: "Receita".into(),
            value: Cell::Number(1234.5),
            delta: Some("+3%".into()),
            trend: Some(Trend::Up),
        };
        assert_eq!(m.trend_str(), "up");
        assert!(!m.value_text().is_empty());
        assert_eq!(Cell::Text("a".into()).to_string(), "a");
    }
}
