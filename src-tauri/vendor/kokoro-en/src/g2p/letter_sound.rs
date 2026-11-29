//! Letter-to-sound rules for words no dictionary knows (names, brands, coinages).
//!
//! NovaStars patch: without eSpeak, Misaki spells unknown words letter by letter ("B-A-B-I-T…"),
//! which is the most jarring thing a voice can do with a user's name. These rules read the word
//! the way an English speaker would guess it: vowel teams, silent and "magic" e, soft c/g,
//! digraphs, r-controlled vowels, first-syllable stress and reduced unstressed vowels. A guess is
//! never perfect — the user's pronunciation list overrides it — but it is always a word.

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Consonant,
    /// A full vowel that can carry stress (and is reduced to schwa when unstressed and short).
    Vowel,
    /// Already reduced or r-coloured; never changed by the stress pass.
    Fixed,
}

struct Unit {
    ipa: &'static str,
    kind: Kind,
}

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u')
}

/// IPA for one lowercase ASCII word, or `None` when it is not a plain alphabetic word.
pub(crate) fn word_ipa(word: &str) -> Option<String> {
    let w: Vec<char> = word.chars().filter(|c| *c != '\'' && *c != '’').map(|c| c.to_ascii_lowercase()).collect();
    if w.len() < 2 || w.len() > 32 || !w.iter().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    let n = w.len();
    let at = |i: usize| w.get(i).copied();
    let starts = |i: usize, s: &str| s.chars().enumerate().all(|(k, c)| at(i + k) == Some(c));
    let vowel_count = w.iter().filter(|c| is_vowel(**c)).count();
    // "Magic e": vowel + one consonant + final e (bake, Pete, Mike, Rome, cube).
    let magic = |i: usize| i + 2 == n - 1 && at(n - 1) == Some('e') && at(i + 1).is_some_and(|c| !is_vowel(c)) && vowel_count >= 2;
    let soft = |c: Option<char>| matches!(c, Some('e' | 'i' | 'y'));
    // A vowel right before -tion/-sion is long: nation, motion, completion, fusion.
    let long_before = |i: usize| starts(i + 1, "tion") || starts(i + 1, "sion");

    let mut units: Vec<Unit> = Vec::new();
    let mut push = |ipa: &'static str, kind: Kind| units.push(Unit { ipa, kind });
    let mut i = 0;
    while i < n {
        let c = w[i];
        let next = at(i + 1);
        let end = i + 1 == n;
        // Silent final e after a consonant, when the word has another vowel.
        if c == 'e' && end && n > 2 && vowel_count >= 2 && !is_vowel(w[i - 1]) {
            break;
        }
        let rules: &[(&str, &'static str, Kind, bool)] = &[
            // (letters, ipa, kind, only at the word's end)
            ("tion", "ʃən", Kind::Fixed, false),
            ("sion", "ʒən", Kind::Fixed, false),
            ("ture", "tʃɚ", Kind::Fixed, false),
            ("eau", "oʊ", Kind::Vowel, false),
            ("igh", "aɪ", Kind::Vowel, false),
            ("tch", "tʃ", Kind::Consonant, false),
            ("dge", "dʒ", Kind::Consonant, false),
            ("sch", "sk", Kind::Consonant, false),
            ("air", "ɛɹ", Kind::Fixed, false),
            ("ear", "ɪɹ", Kind::Fixed, false),
            ("eer", "ɪɹ", Kind::Fixed, false),
            ("oor", "ɔɹ", Kind::Fixed, false),
            ("ah", "ɑ", Kind::Fixed, true),
            ("oh", "oʊ", Kind::Vowel, true),
            ("ie", "i", Kind::Vowel, true),
            ("ue", "u", Kind::Vowel, true),
            ("oe", "oʊ", Kind::Vowel, true),
            ("ow", "oʊ", Kind::Vowel, true),
            ("ch", "tʃ", Kind::Consonant, false),
            ("sh", "ʃ", Kind::Consonant, false),
            ("th", "θ", Kind::Consonant, false),
            ("ph", "f", Kind::Consonant, false),
            ("wh", "w", Kind::Consonant, false),
            ("kh", "k", Kind::Consonant, false),
            ("ck", "k", Kind::Consonant, false),
            ("ng", "ŋ", Kind::Consonant, false),
            ("qu", "kw", Kind::Consonant, false),
            ("ai", "eɪ", Kind::Vowel, false),
            ("ay", "eɪ", Kind::Vowel, false),
            ("ei", "eɪ", Kind::Vowel, false),
            ("ey", "eɪ", Kind::Vowel, false),
            ("ee", "i", Kind::Vowel, false),
            ("ea", "i", Kind::Vowel, false),
            ("ie", "i", Kind::Vowel, false),
            ("oa", "oʊ", Kind::Vowel, false),
            ("oi", "ɔɪ", Kind::Vowel, false),
            ("oy", "ɔɪ", Kind::Vowel, false),
            ("oo", "u", Kind::Vowel, false),
            ("ou", "aʊ", Kind::Vowel, false),
            ("ow", "aʊ", Kind::Vowel, false),
            ("au", "ɔ", Kind::Vowel, false),
            ("aw", "ɔ", Kind::Vowel, false),
            ("ew", "u", Kind::Vowel, false),
            ("ui", "u", Kind::Vowel, false),
        ];
        // Word-initial silent letters.
        if i == 0 && (starts(0, "kn") || starts(0, "gn")) {
            push("n", Kind::Consonant);
            i = 2;
            continue;
        }
        if i == 0 && starts(0, "wr") {
            push("ɹ", Kind::Consonant);
            i = 2;
            continue;
        }
        // Word-final silent letters.
        if i + 2 == n && (starts(i, "mb") || starts(i, "gn")) {
            push(if c == 'm' { "m" } else { "n" }, Kind::Consonant);
            break;
        }
        if c == 'g' && next == Some('h') {
            if i == 0 {
                push("ɡ", Kind::Consonant);
            }
            i += 2;
            continue;
        }
        if let Some((letters, ipa, kind, _)) = rules.iter().find(|(letters, _, _, final_only)| {
            starts(i, letters) && (!final_only || i + letters.len() == n)
        }) {
            push(ipa, *kind);
            i += letters.len();
            continue;
        }
        // r-controlled vowels, when the r isn't the start of the next syllable.
        if is_vowel(c) && next == Some('r') && !at(i + 2).is_some_and(|d| is_vowel(d) || d == 'y') {
            let ipa = match c {
                'a' => "ɑɹ",
                'o' => "ɔɹ",
                'e' if i + 2 == n && vowel_count >= 2 => "ɚ",
                _ => "ɝ",
            };
            push(ipa, Kind::Fixed);
            i += 2;
            continue;
        }
        // Doubled consonants sound once.
        if !is_vowel(c) && next == Some(c) {
            i += 1;
            continue;
        }
        let (ipa, kind): (&'static str, Kind) = match c {
            'a' if magic(i) || long_before(i) => ("eɪ", Kind::Vowel),
            'a' if end => (if vowel_count >= 2 { "ə" } else { "ɑ" }, Kind::Fixed),
            'a' => ("æ", Kind::Vowel),
            'e' if magic(i) || long_before(i) => ("i", Kind::Vowel),
            'e' if end => ("i", Kind::Vowel),
            'e' => ("ɛ", Kind::Vowel),
            'i' if magic(i) => ("aɪ", Kind::Vowel),
            'i' if end => ("i", Kind::Vowel),
            'i' => ("ɪ", Kind::Vowel),
            'o' if magic(i) || end || long_before(i) => ("oʊ", Kind::Vowel),
            'o' => ("ɑ", Kind::Vowel),
            'u' if magic(i) || end || long_before(i) => ("u", Kind::Vowel),
            'u' => ("ʌ", Kind::Vowel),
            'y' if i == 0 || next.is_some_and(is_vowel) => ("j", Kind::Consonant),
            'y' if end => (if vowel_count == 0 { "aɪ" } else { "i" }, Kind::Vowel),
            'y' => ("ɪ", Kind::Vowel),
            'c' if soft(next) => ("s", Kind::Consonant),
            'c' | 'k' | 'q' => ("k", Kind::Consonant),
            'g' if soft(next) => ("dʒ", Kind::Consonant),
            'g' => ("ɡ", Kind::Consonant),
            'j' => ("dʒ", Kind::Consonant),
            'r' => ("ɹ", Kind::Consonant),
            'x' if i == 0 => ("z", Kind::Consonant),
            'x' => ("ks", Kind::Consonant),
            's' if i > 0 && is_vowel(w[i - 1]) && next.is_some_and(is_vowel) => ("z", Kind::Consonant),
            's' => ("s", Kind::Consonant),
            'b' => ("b", Kind::Consonant),
            'd' => ("d", Kind::Consonant),
            'f' => ("f", Kind::Consonant),
            'h' => ("h", Kind::Consonant),
            'l' => ("l", Kind::Consonant),
            'm' => ("m", Kind::Consonant),
            'n' => ("n", Kind::Consonant),
            'p' => ("p", Kind::Consonant),
            't' => ("t", Kind::Consonant),
            'v' => ("v", Kind::Consonant),
            'w' => ("w", Kind::Consonant),
            'z' => ("z", Kind::Consonant),
            _ => return None,
        };
        push(ipa, kind);
        i += 1;
    }
    if !units.iter().any(|u| u.kind != Kind::Consonant) {
        return None;
    }
    // English names mostly stress the first syllable; later short vowels relax to schwa.
    let mut out = String::from("ˈ");
    let mut stressed = false;
    for unit in &units {
        let ipa = match unit.kind {
            Kind::Vowel if stressed && matches!(unit.ipa, "æ" | "ɑ" | "ʌ") => "ə",
            _ => unit.ipa,
        };
        if unit.kind != Kind::Consonant {
            stressed = true;
        }
        out.push_str(ipa);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::word_ipa;

    #[test]
    fn names_are_read_as_words_not_letters() {
        assert_eq!(word_ipa("Babitdor").as_deref(), Some("ˈbæbɪtdɔɹ"));
        assert_eq!(word_ipa("Kayang").as_deref(), Some("ˈkeɪəŋ"));
        assert_eq!(word_ipa("Khonglah").as_deref(), Some("ˈkɑŋlɑ"));
        assert_eq!(word_ipa("Tauri").as_deref(), Some("ˈtɔɹi"));
        assert_eq!(word_ipa("Ollama").as_deref(), Some("ˈɑləmə"));
        assert_eq!(word_ipa("Kokoro").as_deref(), Some("ˈkɑkəɹoʊ"));
    }

    #[test]
    fn common_spelling_patterns() {
        assert_eq!(word_ipa("bake").as_deref(), Some("ˈbeɪk"));
        assert_eq!(word_ipa("night").as_deref(), Some("ˈnaɪt"));
        assert_eq!(word_ipa("knot").as_deref(), Some("ˈnɑt"));
        assert_eq!(word_ipa("city").as_deref(), Some("ˈsɪti"));
        assert_eq!(word_ipa("station").as_deref(), Some("ˈsteɪʃən"));
        assert_eq!(word_ipa("O'Brien").is_some(), true);
    }

    #[test]
    fn non_words_are_left_alone() {
        assert!(word_ipa("x").is_none());
        assert!(word_ipa("abc123").is_none());
        assert!(word_ipa("ŝip").is_none());
        assert!(word_ipa("hmm").is_none(), "no vowel sound at all: leave it to the caller");
    }
}
