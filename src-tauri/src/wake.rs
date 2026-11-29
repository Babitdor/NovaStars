//! "Hey Nova": the wake phrase. The panel cuts the mic into short speech segments while the
//! wake word is on; each one is transcribed locally with Canary (nothing leaves the PC) and
//! matched here. A greeting must come right before the name, so "Nova" alone in a sentence
//! never wakes it; near-misses the recogniser writes ("Hey Nover", "Hi, Nova.") still count.

use base64::Engine;

const GREETINGS: [&str; 7] = ["hey", "hi", "hay", "heya", "hiya", "okay", "ok"];
const NAME: &str = "nova";

fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let current = row[j + 1];
            row[j + 1] = (previous + usize::from(ca != *cb)).min(row[j] + 1).min(row[j + 1] + 1);
            previous = current;
        }
    }
    row[b.len()]
}

/// "nova", one slip from it, or two when it clearly starts the same ("nover") — but not "now".
fn heard_name(word: &str) -> bool {
    let distance = edits(word, NAME);
    word.len() >= 3 && (distance <= 1 || (distance <= 2 && word.starts_with("nov")))
}

/// What was said after "Hey Nova", or `None` when the phrase isn't there. `Some("")` means the
/// phrase alone: open the mic for the question.
pub fn match_rest(text: &str) -> Option<String> {
    let words: Vec<(String, &str)> = text
        .split_whitespace()
        .map(|raw| (raw.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>(), raw))
        .collect();
    for i in 0..words.len().saturating_sub(1) {
        let (greeting, name) = (&words[i].0, &words[i + 1].0);
        // A greeting at the start of something said: the text's start or after a sentence end.
        let starts = i == 0 || words[i - 1].1.ends_with(['.', '!', '?']);
        if starts && GREETINGS.contains(&greeting.as_str()) && heard_name(name) {
            let rest = words[i + 2..].iter().map(|(_, raw)| *raw).collect::<Vec<_>>().join(" ");
            return Some(rest.trim_start_matches([',', '.', '!', ' ']).trim().to_string());
        }
    }
    None
}

/// One speech segment from the panel → what followed the wake phrase, or `None`.
#[tauri::command]
pub async fn wake_check(app: tauri::AppHandle, wav: String) -> Result<Option<String>, String> {
    // Segments are a few seconds; anything longer is not a wake phrase.
    if wav.len() > 300_000 {
        return Ok(None);
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(wav).map_err(|e| e.to_string())?;
    let settings = crate::current_settings(&app);
    if !settings.wake_word || settings.canary_model.trim().is_empty() {
        return Ok(None);
    }
    let text = tauri::async_runtime::spawn_blocking(move || {
        crate::voice::transcribe(std::path::Path::new(settings.canary_model.trim()), &bytes)
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(match_rest(&text))
}

#[cfg(test)]
mod tests {
    use super::match_rest;

    #[test]
    fn the_phrase_its_near_misses_and_what_follows() {
        assert_eq!(match_rest("Hey Nova"), Some(String::new()));
        assert_eq!(match_rest("Hey, Nova. What's the weather?"), Some("What's the weather?".into()));
        assert_eq!(match_rest("hi nover set a timer"), Some("set a timer".into()));
        assert_eq!(match_rest("Okay. Hey Nova, open my notes"), Some("open my notes".into()));
        assert_eq!(match_rest("I read about Nova yesterday"), None);
        assert_eq!(match_rest("they said hey nova"), None, "only at the start of something said");
        assert_eq!(match_rest("hey no"), None);
        assert_eq!(match_rest("hey now"), None);
        assert_eq!(match_rest("hey Novak"), Some(String::new()), "one edit away still counts");
    }
}
