use std::collections::HashMap;

use kbvm::{
    GroupIndex, Keycode, Keysym, ModifierMask,
    xkb::{Context, diagnostic::WriteToStderr},
};

use crate::backend::traits::{BackendError, KeyModifier};

/// Evdev keycodes for common modifiers.
pub const EVDEV_LEFTCTRL: u32 = 29;
pub const EVDEV_LEFTSHIFT: u32 = 42;
pub const EVDEV_LEFTALT: u32 = 56;
pub const EVDEV_RIGHTALT: u32 = 100;
pub const EVDEV_LEFTMETA: u32 = 125;

/// XKB Mod5 / Level3 (AltGr) mask bit.
const MOD_MASK_LEVEL3: u32 = 0x80;

/// Resolved evdev keystroke with optional Shift / AltGr modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedKey {
    pub evdev_code: u32,
    pub needs_shift: bool,
    pub needs_altgr: bool,
}

/// Inverted XKB lookup table mapping keysyms/chars/names to evdev keycodes.
#[derive(Debug, Clone)]
pub struct KeyMapLookup {
    by_keysym: HashMap<u32, ResolvedKey>,
}

impl Default for KeyMapLookup {
    fn default() -> Self {
        Self::us_qwerty_fallback()
    }
}

impl KeyMapLookup {
    /// Parses an XKB text keymap received from `ei_keyboard.keymap`.
    pub fn from_xkb_bytes(bytes: &[u8]) -> Result<Self, BackendError> {
        let mut builder = Context::builder();
        builder.enable_environment(false);
        let ctx = builder.build();
        let keymap = ctx
            .keymap_from_bytes(WriteToStderr, None, bytes)
            .map_err(|e| BackendError::Internal(format!("invalid XKB keymap: {e}")))?;

        let table = keymap.to_builder().build_lookup_table();
        let mut by_keysym = HashMap::new();

        // Check unshifted -> Shift -> Level3 (AltGr) -> Shift+Level3 so base keys win.
        for (mods, needs_shift, needs_altgr) in [
            (ModifierMask::NONE, false, false),
            (ModifierMask::SHIFT, true, false),
            (ModifierMask(MOD_MASK_LEVEL3), false, true),
            (
                ModifierMask(ModifierMask::SHIFT.0 | MOD_MASK_LEVEL3),
                true,
                true,
            ),
        ] {
            for x11_kc in 8..=255u32 {
                let kc = Keycode::from_x11(x11_kc);
                let evdev_code = kc.to_evdev();
                for prop in table.lookup(GroupIndex(0), mods, kc) {
                    by_keysym.entry(prop.keysym().0).or_insert(ResolvedKey {
                        evdev_code,
                        needs_shift,
                        needs_altgr,
                    });
                }
            }
        }

        if by_keysym.is_empty() {
            return Ok(Self::us_qwerty_fallback());
        }
        Ok(Self { by_keysym })
    }

    /// Resolves a single Unicode character to an evdev keycode + shift flag.
    pub fn resolve_char(&self, ch: char) -> Option<ResolvedKey> {
        let keysym = match ch {
            '\n' => Keysym::from_str("Return")?,
            '\t' => Keysym::from_str("Tab")?,
            _ => Keysym::from_char(ch),
        };
        self.by_keysym.get(&keysym.0).copied()
    }

    /// Returns true if any character in `text` cannot be typed directly by the active XKB keymap
    /// (for example emoji, CJK, or non-Latin scripts better entered via clipboard paste).
    pub fn has_unmapped_chars(&self, text: &str) -> bool {
        text.chars().any(|ch| self.resolve_char(ch).is_none())
    }

    /// Resolves a key name (e.g., `"Return"`, `"BackSpace"`, `"a"`, `"F3"`, `"super"`).
    pub fn resolve_key_name(&self, name: &str) -> Option<ResolvedKey> {
        let trimmed = name.trim();
        let normalized = match trimmed.to_ascii_lowercase().as_str() {
            "enter" | "return" => "Return",
            "esc" | "escape" => "Escape",
            "tab" => "Tab",
            "space" => "space",
            "backspace" => "BackSpace",
            "del" | "delete" => "Delete",
            "ins" | "insert" => "Insert",
            "up" => "Up",
            "down" => "Down",
            "left" => "Left",
            "right" => "Right",
            "home" => "Home",
            "end" => "End",
            "pgup" | "pageup" | "page_up" | "prior" => "Prior",
            "pgdn" | "pagedown" | "page_down" | "next" => "Next",
            "capslock" | "caps_lock" => "Caps_Lock",
            "print" | "printscreen" | "prtsc" => "Print",
            "plus" => "plus",
            "minus" => "minus",
            "equal" | "equals" => "equal",
            "slash" => "slash",
            "backslash" => "backslash",
            "comma" => "comma",
            "period" | "dot" => "period",
            "semicolon" => "semicolon",
            "bracketleft" => "bracketleft",
            "bracketright" => "bracketright",
            "super" | "meta" | "command" | "cmd" | "win" => "Super_L",
            "ctrl" | "control" => "Control_L",
            "alt" => "Alt_L",
            "shift" => "Shift_L",
            _ => trimmed,
        };

        if let Some(sym) =
            Keysym::from_str(normalized).or_else(|| Keysym::from_str_insensitive(normalized))
            && let Some(resolved) = self.by_keysym.get(&sym.0)
        {
            return Some(*resolved);
        }

        let mut chars = trimmed.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            return self.resolve_char(ch);
        }
        None
    }

    /// Parses a chord like `"ctrl+shift+t"`, `"ctrl++"`, or `"Return"` into `(modifiers, main_key)`.
    pub fn parse_chord(
        &self,
        chord: &str,
    ) -> Result<(Vec<KeyModifier>, ResolvedKey), BackendError> {
        let trimmed = chord.trim();
        if trimmed.is_empty() {
            return Err(BackendError::InvalidTarget(
                "empty key specification".into(),
            ));
        }

        // Preserve trailing `+` as the literal plus key (e.g. `"+"` or `"ctrl++"`).
        let (mod_prefix, key_part) = if trimmed == "+" {
            ("", "+")
        } else if let Some(prefix) = trimmed.strip_suffix("++") {
            (prefix, "+")
        } else if let Some((prefix, last)) = trimmed.rsplit_once('+') {
            (prefix, last.trim())
        } else {
            ("", trimmed)
        };

        if key_part.is_empty() {
            return Err(BackendError::InvalidTarget(format!(
                "missing main key in chord '{chord}'"
            )));
        }

        let mut modifiers = Vec::new();
        for part in mod_prefix
            .split('+')
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => modifiers.push(KeyModifier::Ctrl),
                "shift" => modifiers.push(KeyModifier::Shift),
                "alt" => modifiers.push(KeyModifier::Alt),
                "super" | "meta" | "command" | "cmd" | "win" => modifiers.push(KeyModifier::Super),
                other => {
                    return Err(BackendError::InvalidTarget(format!(
                        "unknown modifier '{other}' in chord '{chord}'"
                    )));
                }
            }
        }

        let resolved = self.resolve_key_name(key_part).ok_or_else(|| {
            BackendError::InvalidTarget(format!("unknown key '{key_part}' in chord '{chord}'"))
        })?;
        Ok((modifiers, resolved))
    }

    /// Minimal US-QWERTY fallback if an EIS server omits an XKB keymap.
    pub fn us_qwerty_fallback() -> Self {
        let mut by_keysym = HashMap::new();
        let mut insert = |sym_name: &str, ch: Option<char>, evdev_code: u32, needs_shift: bool| {
            if let Some(sym) = Keysym::from_str(sym_name) {
                by_keysym.insert(
                    sym.0,
                    ResolvedKey {
                        evdev_code,
                        needs_shift,
                        needs_altgr: false,
                    },
                );
            }
            if let Some(c) = ch {
                by_keysym.insert(
                    Keysym::from_char(c).0,
                    ResolvedKey {
                        evdev_code,
                        needs_shift,
                        needs_altgr: false,
                    },
                );
            }
        };

        let rows: &[(&str, u32)] = &[
            ("1234567890-=", 2),
            ("qwertyuiop[]", 16),
            ("asdfghjkl;'`", 30),
            ("zxcvbnm,./", 44),
        ];
        let shifted_rows: &[(&str, u32)] = &[
            ("!@#$%^&*()_+", 2),
            ("QWERTYUIOP{}", 16),
            ("ASDFGHJKL:\"~", 30),
            ("ZXCVBNM<>?", 44),
        ];

        for &(chars, base) in rows {
            for (offset, ch) in chars.chars().enumerate() {
                insert("", Some(ch), base + offset as u32, false);
            }
        }
        // Fix non-contiguous evdev code for backtick (` = 41) & backslash (\ = 43)
        insert("grave", Some('`'), 41, false);
        insert("asciitilde", Some('~'), 41, true);
        insert("backslash", Some('\\'), 43, false);
        insert("bar", Some('|'), 43, true);

        for &(chars, base) in shifted_rows {
            for (offset, ch) in chars.chars().enumerate() {
                if ch != '~' {
                    insert("", Some(ch), base + offset as u32, true);
                }
            }
        }

        for (name, ch, code) in [
            ("space", Some(' '), 57),
            ("Return", Some('\n'), 28),
            ("Tab", Some('\t'), 15),
            ("BackSpace", None, 14),
            ("Escape", None, 1),
            ("Delete", None, 111),
            ("Control_L", None, EVDEV_LEFTCTRL),
            ("Shift_L", None, EVDEV_LEFTSHIFT),
            ("Alt_L", None, EVDEV_LEFTALT),
            ("Super_L", None, EVDEV_LEFTMETA),
            ("Up", None, 103),
            ("Down", None, 108),
            ("Left", None, 105),
            ("Right", None, 106),
            ("Home", None, 102),
            ("End", None, 107),
            ("Prior", None, 104),
            ("Next", None, 109),
        ] {
            insert(name, ch, code, false);
        }

        for i in 1..=10u32 {
            let fname = format!("F{i}");
            insert(&fname, None, 58 + i, false);
        }
        insert("F11", None, 87, false);
        insert("F12", None, 88, false);

        Self { by_keysym }
    }
}

pub const fn modifier_to_evdev(modifier: KeyModifier) -> u32 {
    match modifier {
        KeyModifier::Ctrl => EVDEV_LEFTCTRL,
        KeyModifier::Shift => EVDEV_LEFTSHIFT,
        KeyModifier::Alt => EVDEV_LEFTALT,
        KeyModifier::Super => EVDEV_LEFTMETA,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_resolves_text_and_chords() {
        let map = KeyMapLookup::us_qwerty_fallback();

        let lower = map.resolve_char('a').unwrap();
        assert_eq!(lower.evdev_code, 30);
        assert!(!lower.needs_shift);

        let upper = map.resolve_char('A').unwrap();
        assert_eq!(upper.evdev_code, 30);
        assert!(upper.needs_shift);

        let (mods, key) = map.parse_chord("ctrl+shift+t").unwrap();
        assert_eq!(mods, vec![KeyModifier::Ctrl, KeyModifier::Shift]);
        assert_eq!(key.evdev_code, 20);

        let (mods2, ret) = map.parse_chord("Return").unwrap();
        assert!(mods2.is_empty());
        assert_eq!(ret.evdev_code, 28);

        let (mods3, plus_key) = map.parse_chord("ctrl++").unwrap();
        assert_eq!(mods3, vec![KeyModifier::Ctrl]);
        assert!(plus_key.needs_shift);

        let (mods4, solo_plus) = map.parse_chord("+").unwrap();
        assert!(mods4.is_empty());
        assert_eq!(solo_plus.evdev_code, plus_key.evdev_code);

        assert!(!map.has_unmapped_chars("hello world 123\n"));
        assert!(map.has_unmapped_chars("BMW E46 🚗"));
        assert!(map.has_unmapped_chars("こんにちは"));

        assert!(map.parse_chord("bogus+x").is_err());
    }
}
