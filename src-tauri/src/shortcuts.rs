//! Custom shortcuts. Each chord is text in settings ("Ctrl+Alt+N", "Ctrl+Shift+Space", "F9"),
//! parsed once here and read every frame by the hotkey threads. A changed chord bumps a version,
//! which tells the thread that owns the registered hotkeys to re-register them.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Windows virtual-key code.
    pub key: u16,
}

/// The chords as the user typed them; blank means the default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shortcuts {
    pub summon: String,
    pub ask: String,
    pub snip: String,
    pub voice: String,
    pub generate: String,
    pub live: String,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            summon: "Ctrl+Alt+N".into(),
            ask: "Ctrl+Alt+A".into(),
            snip: "Ctrl+Alt+S".into(),
            voice: "Ctrl+Alt+V".into(),
            generate: "Ctrl+Alt+G".into(),
            live: "Ctrl+Alt+L".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys {
    pub summon: Chord,
    pub ask: Chord,
    pub snip: Chord,
    pub voice: Chord,
    pub generate: Chord,
    pub live: Chord,
}

pub fn parse(text: &str) -> Result<Chord, String> {
    let mut chord = Chord::default();
    let mut key = None;
    for part in text.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => chord.ctrl = true,
            "alt" | "option" => chord.alt = true,
            "shift" => chord.shift = true,
            "win" | "windows" | "super" | "meta" => chord.win = true,
            other => {
                if key.is_some() {
                    return Err(format!("\"{text}\" has more than one key besides Ctrl, Alt, Shift and Win."));
                }
                key = Some(vk(other).ok_or_else(|| format!("\"{part}\" is not a key Nova can listen for."))?);
            }
        }
    }
    chord.key = key.ok_or_else(|| format!("\"{text}\" needs a key, like Ctrl+Alt+N."))?;
    let function_key = (0x70..=0x7b).contains(&chord.key);
    if !function_key && !(chord.ctrl || chord.alt || chord.win) {
        return Err(format!("\"{text}\" needs Ctrl, Alt or Win, or it would fire while you type."));
    }
    Ok(chord)
}

pub(crate) fn vk(name: &str) -> Option<u16> {
    let bytes = name.as_bytes();
    if bytes.len() == 1 && bytes[0].is_ascii_alphanumeric() {
        return Some(bytes[0].to_ascii_uppercase() as u16);
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=12).contains(&n).then_some(0x6f + n);
    }
    Some(match name {
        "space" => 0x20,
        "enter" | "return" => 0x0d,
        "tab" => 0x09,
        "`" | "backquote" => 0xc0,
        "," => 0xbc,
        "." => 0xbe,
        "/" => 0xbf,
        ";" => 0xba,
        _ => return None,
    })
}

pub fn label(chord: &Chord) -> String {
    let mut parts = Vec::new();
    for (on, name) in [(chord.ctrl, "Ctrl"), (chord.alt, "Alt"), (chord.shift, "Shift"), (chord.win, "Win")] {
        if on {
            parts.push(name.to_string());
        }
    }
    parts.push(match chord.key {
        0x20 => "Space".into(),
        0x70..=0x7b => format!("F{}", chord.key - 0x6f),
        k if k < 0x80 => (k as u8 as char).to_string(),
        k => format!("key {k:#x}"),
    });
    parts.join("+")
}

/// Every chord parsed and distinct, or the first problem.
pub fn resolve(shortcuts: &Shortcuts) -> Result<Keys, String> {
    let defaults = Shortcuts::default();
    let pick = |typed: &str, fallback: &str| parse(if typed.trim().is_empty() { fallback } else { typed });
    let keys = Keys {
        summon: pick(&shortcuts.summon, &defaults.summon)?,
        ask: pick(&shortcuts.ask, &defaults.ask)?,
        snip: pick(&shortcuts.snip, &defaults.snip)?,
        voice: pick(&shortcuts.voice, &defaults.voice)?,
        generate: pick(&shortcuts.generate, &defaults.generate)?,
        live: pick(&shortcuts.live, &defaults.live)?,
    };
    let all = [keys.summon, keys.ask, keys.snip, keys.voice, keys.generate, keys.live];
    for (i, a) in all.iter().enumerate() {
        if all[i + 1..].contains(a) {
            return Err(format!("{} is used for two actions.", label(a)));
        }
    }
    Ok(keys)
}

static KEYS: RwLock<Option<Keys>> = RwLock::new(None);
static VERSION: AtomicU64 = AtomicU64::new(0);

pub fn get() -> Keys {
    KEYS.read().unwrap().unwrap_or_else(|| resolve(&Shortcuts::default()).expect("the defaults parse"))
}

pub fn version() -> u64 {
    VERSION.load(Ordering::Acquire)
}

/// Applies the saved chords; a bad set keeps the old ones and says why.
pub fn apply(shortcuts: &Shortcuts) -> Result<(), String> {
    let keys = resolve(shortcuts)?;
    let mut current = KEYS.write().unwrap();
    if *current != Some(keys) {
        *current = Some(keys);
        VERSION.fetch_add(1, Ordering::AcqRel);
    }
    Ok(())
}

#[cfg(windows)]
mod win {
    use super::Chord;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VK_CONTROL,
        VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };

    fn down(key: u16) -> bool {
        unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
    }

    impl Chord {
        /// The modifiers are held exactly as the chord says (extra Shift breaks Ctrl+Alt+V).
        pub fn mods_down(&self) -> bool {
            down(VK_CONTROL.0) == self.ctrl
                && down(VK_MENU.0) == self.alt
                && down(VK_SHIFT.0) == self.shift
                && (down(VK_LWIN.0) || down(VK_RWIN.0)) == self.win
        }

        pub fn held(&self) -> bool {
            down(self.key) && self.mods_down()
        }

        pub fn hot_mods(&self) -> HOT_KEY_MODIFIERS {
            let mut mods = MOD_NOREPEAT;
            for (on, flag) in [(self.ctrl, MOD_CONTROL), (self.alt, MOD_ALT), (self.shift, MOD_SHIFT), (self.win, MOD_WIN)] {
                if on {
                    mods |= flag;
                }
            }
            mods
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_parse_label_and_refuse_bare_keys_and_clashes() {
        let chord = parse("ctrl + alt + n").unwrap();
        assert_eq!((chord.ctrl, chord.alt, chord.shift, chord.key), (true, true, false, b'N' as u16));
        assert_eq!(label(&chord), "Ctrl+Alt+N");
        assert_eq!(label(&parse("Ctrl+Shift+Space").unwrap()), "Ctrl+Shift+Space");
        assert_eq!(parse("F9").unwrap().key, 0x78);
        assert!(parse("N").is_err());
        assert!(parse("Shift+N").is_err());
        assert!(parse("Ctrl+N+M").is_err());
        assert!(parse("Ctrl+Alt+Banana").is_err());
        let clash = Shortcuts { ask: "Ctrl+Alt+N".into(), ..Shortcuts::default() };
        assert!(resolve(&clash).unwrap_err().contains("two actions"));
        let blank = Shortcuts { summon: String::new(), ..Shortcuts::default() };
        assert_eq!(resolve(&blank).unwrap().summon, parse("Ctrl+Alt+N").unwrap());
    }
}
