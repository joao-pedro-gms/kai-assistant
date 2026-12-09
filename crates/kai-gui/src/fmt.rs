//! Formatação de textos curtos para a interface.

/// "2026-12-09T10:04:05Z" → "10:04"; entrada inesperada volta como veio.
pub fn hhmm(ts: &str) -> String {
    match ts.split_once('T').and_then(|(_, t)| t.get(..5)) {
        Some(hm) if hm.is_ascii() => hm.to_string(),
        _ => ts.to_string(),
    }
}

/// "2026-12-09T10:04:05Z" → "09/12 10:04".
pub fn day_time(ts: &str) -> String {
    match ts.split_once('T') {
        Some((d, t)) if d.len() == 10 && d.is_ascii() => match t.get(..5) {
            Some(hm) if hm.is_ascii() => format!("{}/{} {}", &d[8..10], &d[5..7], hm),
            _ => ts.to_string(),
        },
        _ => ts.to_string(),
    }
}

/// Primeiros `n` caracteres (não bytes), com reticências.
pub fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// 1234 → "1,2 mil"; 999 → "999".
pub fn count(n: u64) -> String {
    if n < 1000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{:.1} mil", n as f64 / 1000.0).replace('.', ",")
    } else {
        format!("{:.1} mi", n as f64 / 1_000_000.0).replace('.', ",")
    }
}

/// Segundos → "2 h 5 min", "45 s".
pub fn duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs} s")
    } else if secs < 3600 {
        format!("{} min", secs / 60)
    } else if secs < 86_400 {
        format!("{} h {} min", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{} d {} h", secs / 86_400, (secs % 86_400) / 3600)
    }
}

/// Texto de um valor JSON para exibição (string sem aspas).
pub fn text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(hhmm("2026-12-09T10:04:05Z"), "10:04");
        assert_eq!(day_time("2026-12-09T10:04:05Z"), "09/12 10:04");
        assert_eq!(short("ação longa", 5), "ação…");
        assert_eq!(count(1234), "1,2 mil");
        assert_eq!(duration(3725), "1 h 2 min");
        assert_eq!(text(&serde_json::json!("a")), "a");
    }
}
