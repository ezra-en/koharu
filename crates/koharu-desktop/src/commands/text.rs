//! Reading Japanese text aloud in rough Hepburn romaji, for the Story panel.

use std::sync::{Mutex, OnceLock};

use sabiyomi::{Mode, Options, Sabiyomi, Target, Token, convert_tokens};

/// The embedded IPADIC segmenter, loaded once on first use. The dictionary is
/// memory-mapped from the binary, so this is cheap; locking keeps the shared
/// segmenter serial between UI calls.
static ROMAJI: OnceLock<Mutex<Option<Sabiyomi>>> = OnceLock::new();

/// Approximation of Japanese readings as spaced Hepburn romaji. Kana are exact,
/// kanji readings come from IPADIC and can be wrong for names or unusual
/// contexts; kanji IPADIC has no reading for at all fall back to a short
/// common-reading table so names like 哀 still come out as romaji. Latin text
/// passes through unchanged.
#[tauri::command]
#[specta::specta]
pub fn romaji(text: String) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    let engine = ROMAJI.get_or_init(|| Mutex::new(Sabiyomi::new().ok()));
    let guard = engine.lock().unwrap_or_else(|poison| poison.into_inner());
    let Some(engine) = guard.as_ref() else {
        return String::new();
    };
    let Ok(tokens) = engine.tokenize(&text) else {
        return String::new();
    };
    let options = Options {
        to: Target::Romaji,
        mode: Mode::Spaced,
        ..Options::default()
    };
    convert_tokens(tokens.into_iter().map(fill_reading), &options)
}

/// Gives a token `sabiyomi` left unread (kanji absent from IPADIC's entries,
/// such as 哀) a katakana reading from [`kanji_reading`], per character.
fn fill_reading(mut token: Token) -> Token {
    let has_kanji = token.surface.chars().any(is_kanji);
    let unread = token
        .reading
        .as_deref()
        .is_none_or(|reading| reading.is_empty() || reading.chars().any(is_kanji));
    if has_kanji && unread {
        if let Some(reading) = fallback_reading(&token.surface) {
            token.reading = Some(reading);
            token.pronunciation = None;
        }
    }
    token
}

fn fallback_reading(surface: &str) -> Option<String> {
    let mut reading = String::new();
    for c in surface.chars() {
        if is_kanji(c) {
            reading.push_str(kanji_reading(c)?);
        } else if is_kana(c) {
            // Hiragana to katakana, as IPADIC's readings are written.
            let katakana = match c {
                '\u{3041}'..='\u{3096}' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
                _ => c,
            };
            reading.push(katakana);
        } else {
            return None;
        }
    }
    (!reading.is_empty()).then_some(reading)
}

/// Readings for kanji IPADIC has no entry for of their own, mostly names and
/// old-style forms: a common on or kun reading, enough to feel the word.
fn kanji_reading(c: char) -> Option<&'static str> {
    Some(match c {
        '哀' => "アイ",
        '唄' => "ウタ",
        '叶' => "カナ",
        '企' => "キ",
        '圭' => "ケイ",
        '憬' => "ケイ",
        '嵯' => "サ",
        '哉' => "サイ",
        '凪' => "ナギ",
        '丞' => "ジョウ",
        '也' => "ヤ",
        '亀' => "カメ",
        '亘' => "ワタル",
        '冲' => "オキ",
        '彦' => "ヒコ",
        '偵' => "テイ",
        '憧' => "アコガレ",
        '煌' => "コウ",
        '燦' => "サン",
        '爽' => "ソウ",
        '琉' => "リュウ",
        '琥' => "コ",
        '琵' => "ビ",
        '琶' => "ハ",
        '耶' => "ヤ",
        '璃' => "リ",
        '珀' => "ハク",
        '奈' => "ナ",
        '那' => "ナ",
        '凜' => "リン",
        '遙' => "ハルカ",
        '颯' => "ソウ",
        '邊' => "ヘン",
        '齋' => "サイ",
        '彗' => "スイ",
        '汰' => "タ",
        '莉' => "リ",
        '柊' => "ヒイラギ",
        '榊' => "サカキ",
        '橘' => "タチバナ",
        '汐' => "シオ",
        '湊' => "ミナト",
        '瀬' => "セ",
        '楓' => "カエデ",
        '霧' => "キリ",
        '雫' => "シズク",
        '霞' => "カスミ",
        '昴' => "スバル",
        _ => return None,
    })
}

fn is_kanji(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff)
}

fn is_kana(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x309f | 0x30a0..=0x30ff)
}

#[cfg(test)]
mod tests {
    use super::romaji;

    #[test]
    fn romaji_fills_kanji_missing_from_the_dictionary() {
        let reading = romaji("…哀、すまん。".into());
        assert!(reading.contains("ai"), "{reading}");
        assert!(reading.contains("suman"), "{reading}");
        assert!(!reading.contains('哀'), "{reading}");
    }
}
