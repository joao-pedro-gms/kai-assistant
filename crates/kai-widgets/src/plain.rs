//! Versão em texto dos widgets, para clientes de terminal (TUI e CLI).
//!
//! [`PlainStream`] recebe o texto em pedaços (como chega em `text.delta`) e devolve
//! o que já pode ser impresso: texto comum sai na hora; um bloco ```kai-widget fica
//! retido até fechar e então sai como [`crate::Widget::fallback_text`]. Bloco
//! inválido (ou além de [`crate::MAX_WIDGETS`]) sai cru, como em [`crate::split`].

use crate::{parse_widget, FENCE_CLOSE, FENCE_OPEN, MAX_WIDGETS};

/// Converte uma resposta inteira.
pub fn to_plain(text: &str) -> String {
    let mut s = PlainStream::default();
    let mut out = s.push(text);
    out.push_str(&s.finish());
    out
}

#[derive(Debug, Default)]
pub struct PlainStream {
    /// Linha corrente fora de bloco, ainda retida (pode virar cerca de abertura).
    line: String,
    /// A linha corrente já está sendo impressa (não pode mais ser cerca).
    line_out: bool,
    /// Bloco aberto, incluindo a linha da cerca.
    block: Option<String>,
    widgets: usize,
}

fn could_open(line: &str) -> bool {
    let t = line.trim_start();
    FENCE_OPEN.starts_with(t)
        || (t.starts_with(FENCE_OPEN) && t[FENCE_OPEN.len()..].trim().is_empty())
}

impl PlainStream {
    pub fn push(&mut self, delta: &str) -> String {
        let mut out = String::new();
        for c in delta.chars() {
            if let Some(block) = self.block.as_mut() {
                block.push(c);
                if c == '\n' && last_line(block).trim() == FENCE_CLOSE {
                    let block = self.block.take().unwrap();
                    out.push_str(&self.close(&block));
                }
                continue;
            }
            self.line.push(c);
            if self.line_out {
                out.push(c);
                if c == '\n' {
                    self.line.clear();
                    self.line_out = false;
                }
            } else if c == '\n' {
                let line = std::mem::take(&mut self.line);
                if line.trim() == FENCE_OPEN {
                    self.block = Some(line);
                } else {
                    out.push_str(&line);
                }
            } else if !could_open(&self.line) {
                out.push_str(&self.line);
                self.line_out = true;
            }
        }
        out
    }

    /// Fim da resposta: libera o que estiver retido.
    pub fn finish(&mut self) -> String {
        let mut out = String::new();
        if !self.line_out {
            out.push_str(&self.line);
        }
        self.line.clear();
        self.line_out = false;
        if let Some(block) = self.block.take() {
            if last_line(&block).trim() == FENCE_CLOSE {
                out.push_str(&self.close(&block));
            } else {
                out.push_str(&block);
            }
        }
        out
    }

    fn close(&mut self, block: &str) -> String {
        let lines: Vec<&str> = block.split_inclusive('\n').collect();
        let body = lines[1..lines.len() - 1].concat();
        let parsed = if self.widgets < MAX_WIDGETS {
            parse_widget(&body)
        } else {
            None
        };
        match parsed {
            Some(w) => {
                self.widgets += 1;
                let mut t = w.fallback_text();
                if block.ends_with('\n') && !t.ends_with('\n') {
                    t.push('\n');
                }
                t
            }
            None => block.to_string(),
        }
    }
}

fn last_line(s: &str) -> &str {
    let body = s.strip_suffix('\n').unwrap_or(s);
    match body.rfind('\n') {
        Some(i) => &s[i + 1..],
        None => s,
    }
}
