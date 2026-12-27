//! The words of a song, read from Spotify's JSON. They are never logged and kept nowhere.

use carlink_core::music::{LyricLine, Lyrics};
use serde_json::Value;

use crate::spotify::text_at;

/// Most lines, and most letters of one. A song has fewer: this only bounds the message.
const MAX_LINES: usize = 600;
const MAX_LETTERS: usize = 300;

/// The words in an answer; `None` when there are none in it.
pub fn read(answer: &Value, uri: &str) -> Option<Lyrics> {
    let all = answer.get("lyrics").unwrap_or(answer);
    let kind = text_at(all, &["syncType"]).unwrap_or_default();
    let time = |line: &Value| {
        let at = line.get("startTimeMs")?;
        at.as_u64().or_else(|| at.as_str()?.parse().ok())
    };
    let lines = all.get("lines").and_then(Value::as_array)?;
    let mut lines: Vec<LyricLine> = lines
        .iter()
        .take(MAX_LINES)
        .map(|line| {
            let words = text_at(line, &["words"]).unwrap_or_default();
            // A note stands for a part without words.
            let words = words.trim().trim_matches('\u{266a}').trim();
            LyricLine {
                at_ms: time(line),
                text: words.chars().take(MAX_LETTERS).collect(),
            }
        })
        .collect();
    if lines.iter().all(|line| line.text.is_empty()) {
        return None;
    }
    // Times that jump back would let the wrong line shine.
    let timed = kind.ends_with("_SYNCED")
        && lines.iter().all(|line| line.at_ms.is_some())
        && lines.is_sorted_by_key(|line| line.at_ms);
    if !timed {
        lines.iter_mut().for_each(|line| line.at_ms = None);
    }
    let provider = text_at(all, &["providerDisplayName"]).or_else(|| text_at(all, &["provider"]));
    Some(Lyrics {
        uri: uri.into(),
        lines,
        timed,
        provider: provider.filter(|name| !name.trim().is_empty()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn words_are_read_with_their_times() {
        // Made up for this test.
        let line = |at: Value, words: &str| json!({"startTimeMs": at, "words": words});
        let answer = |kind: &str, lines: Vec<Value>| {
            json!({"lyrics": {"syncType": kind, "lines": lines,
                "provider": "x", "providerDisplayName": "Made Up Words"}, "colors": {}})
        };
        let lines = || {
            vec![
                line(json!("960"), "The first made-up line"),
                line(json!(4000), "\u{266a}"),
                line(json!("9000"), " and the second "),
            ]
        };
        let read_as = |kind, lines| read(&answer(kind, lines), "spotify:track:x");
        let words = read_as("LINE_SYNCED", lines()).unwrap();
        assert!(words.timed && words.lines[1].text.is_empty());
        assert_eq!(words.lines[2].text, "and the second");
        assert_eq!(words.provider.as_deref(), Some("Made Up Words"));
        assert_eq!(words.line_at(5000), Some(1));
        // Without times, or with times that make no sense, they are only read.
        for (kind, lines) in [
            ("UNSYNCED", lines()),
            ("LINE_SYNCED", lines().into_iter().rev().collect()),
        ] {
            let words = read_as(kind, lines).unwrap();
            assert!(!words.timed && words.lines.iter().all(|line| line.at_ms.is_none()));
        }
        assert!(read_as("UNSYNCED", vec![line(json!("0"), "\u{266a}")]).is_none());
        assert!(read(&json!({}), "x").is_none());
    }
}
