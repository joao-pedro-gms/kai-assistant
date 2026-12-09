//! Versão em texto para clientes de terminal (TUI e CLI).

use kai_widgets::{to_plain, PlainStream};

const BLOCK: &str =
    "Resumo:\n```kai-widget\n{\"type\":\"metric\",\"label\":\"Receita\",\"value\":10}\n```\nfim";

#[test]
fn to_plain_replaces_valid_widgets_and_keeps_text() {
    let out = to_plain(BLOCK);
    assert!(out.starts_with("Resumo:\n"));
    assert!(out.contains("Receita"));
    assert!(!out.contains("kai-widget"));
    assert!(out.trim_end().ends_with("fim"));
}

#[test]
fn to_plain_keeps_invalid_block_raw() {
    let bad = "```kai-widget\n{\"type\":\"approve\"}\n```";
    assert!(to_plain(bad).contains("approve"));
}

#[test]
fn stream_in_tiny_chunks_matches_to_plain() {
    let mut s = PlainStream::default();
    let mut out = String::new();
    for ch in BLOCK.chars() {
        out.push_str(&s.push(&ch.to_string()));
    }
    out.push_str(&s.finish());
    assert_eq!(out, to_plain(BLOCK));
}

#[test]
fn stream_emits_plain_text_immediately() {
    let mut s = PlainStream::default();
    assert_eq!(s.push("olá, mun"), "olá, mun");
    assert_eq!(s.push("do\n"), "do\n");
}

#[test]
fn unclosed_widget_is_flushed_raw_on_finish() {
    let mut s = PlainStream::default();
    let mut out = s.push("```kai-widget\n{\"type\":");
    out.push_str(&s.finish());
    assert!(out.contains("{\"type\":"));
}
