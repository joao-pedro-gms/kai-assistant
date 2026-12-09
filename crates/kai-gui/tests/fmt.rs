//! Regressão de formatação (`kai_gui::fmt`).

use kai_gui::fmt::{day_time, hhmm};

#[test]
fn unexpected_utf8_timestamps_do_not_panic() {
    let a = hhmm("2026-12-09T10:0ç!");
    assert!(!a.is_empty());
    let b = day_time("2026-1-ç1T10:04:05Z");
    assert!(!b.is_empty());
    let c = day_time("2026-12-09T10:0ç!");
    assert!(!c.is_empty());
}
