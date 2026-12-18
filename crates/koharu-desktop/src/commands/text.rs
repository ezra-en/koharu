//! Reading Japanese text aloud in rough Hepburn romaji, for the Story panel.

use std::sync::{Mutex, OnceLock};

use sabiyomi::{Mode, Options, Sabiyomi, Target};

/// The embedded IPADIC segmenter, loaded once on first use. The dictionary is
/// memory-mapped from the binary, so this is cheap; locking keeps the shared
/// segmenter serial between UI calls.
static ROMAJI: OnceLock<Mutex<Option<Sabiyomi>>> = OnceLock::new();

/// Approximation of Japanese readings as spaced Hepburn romaji. Kana are exact,
/// kanji readings come from IPADIC and can be wrong for names or unusual
/// contexts; Latin text passes through unchanged.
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
    let options = Options {
        to: Target::Romaji,
        mode: Mode::Spaced,
        ..Options::default()
    };
    engine.convert(&text, &options).unwrap_or_default()
}
