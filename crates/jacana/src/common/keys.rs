//! What the browser needs to know about a key press, as the Chrome `DevTools` Protocol's
//! `Input.dispatchKeyEvent` takes it.
//!
//! The protocol defaults the virtual key code to 0 and the text to empty, so an event with only a
//! key name gives the browser nothing to type and no code for default actions such as Enter
//! submitting a form or Tab moving the focus. The keys here follow a US keyboard layout.

use serde_json::{Value, json};

/// The `modifiers` bits of the protocol.
const ALT: u32 = 1;
const CONTROL: u32 = 2;
const META: u32 = 4;
/// Held while a key is pressed to get its shifted character.
pub(crate) const SHIFT: u32 = 8;

/// `location` of a key that exists on both sides of the keyboard, for its left one.
const LEFT: u32 = 1;

/// Keys that print nothing, or only a control character:
/// `(key, DOM code, virtual key code, text)`.
const NAMED: &[(&str, &str, u32, &str)] = &[
    ("Enter", "Enter", 13, "\r"),
    ("Tab", "Tab", 9, ""),
    ("Escape", "Escape", 27, ""),
    ("Backspace", "Backspace", 8, ""),
    ("Delete", "Delete", 46, ""),
    ("Insert", "Insert", 45, ""),
    ("Home", "Home", 36, ""),
    ("End", "End", 35, ""),
    ("PageUp", "PageUp", 33, ""),
    ("PageDown", "PageDown", 34, ""),
    ("ArrowLeft", "ArrowLeft", 37, ""),
    ("ArrowUp", "ArrowUp", 38, ""),
    ("ArrowRight", "ArrowRight", 39, ""),
    ("ArrowDown", "ArrowDown", 40, ""),
    (" ", "Space", 32, " "),
];

/// Other names a key goes by, as `(alias, key)`.
const ALIASES: &[(&str, &str)] = &[
    ("Return", "Enter"),
    ("Esc", "Escape"),
    ("Space", " "),
    ("Ctrl", "Control"),
    ("Cmd", "Meta"),
    ("Command", "Meta"),
];

/// Modifier keys pressed on their own: `(key, DOM code, virtual key code)`.
const MODIFIER_KEYS: &[(&str, &str, u32)] = &[
    ("Shift", "ShiftLeft", 16),
    ("Control", "ControlLeft", 17),
    ("Alt", "AltLeft", 18),
    ("Meta", "MetaLeft", 91),
];

/// Printable keys other than letters: `(plain, shifted, DOM code, virtual key code)`.
const PRINTABLE: &[(char, char, &str, u32)] = &[
    ('0', ')', "Digit0", 48),
    ('1', '!', "Digit1", 49),
    ('2', '@', "Digit2", 50),
    ('3', '#', "Digit3", 51),
    ('4', '$', "Digit4", 52),
    ('5', '%', "Digit5", 53),
    ('6', '^', "Digit6", 54),
    ('7', '&', "Digit7", 55),
    ('8', '*', "Digit8", 56),
    ('9', '(', "Digit9", 57),
    (';', ':', "Semicolon", 186),
    ('=', '+', "Equal", 187),
    (',', '<', "Comma", 188),
    ('-', '_', "Minus", 189),
    ('.', '>', "Period", 190),
    ('/', '?', "Slash", 191),
    ('`', '~', "Backquote", 192),
    ('[', '{', "BracketLeft", 219),
    ('\\', '|', "Backslash", 220),
    (']', '}', "BracketRight", 221),
    ('\'', '"', "Quote", 222),
];

/// First virtual key code of the function keys: F1 is this plus one.
const FUNCTION_KEY_BASE: u32 = 111;
const FUNCTION_KEYS: u32 = 12;

/// One key, described the way the browser takes it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct KeyPress {
    key: String,
    code: String,
    virtual_key: u32,
    text: String,
    location: u32,
}

impl KeyPress {
    /// The press of `key`, a name such as `Enter`, `ArrowDown` or `F5`, or a character, with
    /// `shift` held. `None` for a name that is not a key.
    pub(crate) fn parse(key: &str, shift: bool) -> Option<Self> {
        let key = ALIASES
            .iter()
            .find(|(alias, _)| *alias == key)
            .map_or(key, |(_, key)| key);
        if let Some((key, code, virtual_key, text)) = NAMED.iter().find(|named| named.0 == key) {
            return Some(Self::new(key, code, *virtual_key, text, 0));
        }
        if let Some((key, code, virtual_key)) = MODIFIER_KEYS.iter().find(|named| named.0 == key) {
            return Some(Self::new(key, code, *virtual_key, "", LEFT));
        }
        if let Some(number) = key.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
            && (1..=FUNCTION_KEYS).contains(&number)
        {
            let code = format!("F{number}");
            return Some(Self::new(key, &code, FUNCTION_KEY_BASE + number, "", 0));
        }
        let mut chars = key.chars();
        let (Some(character), None) = (chars.next(), chars.next()) else {
            return None;
        };
        Some(Self::character(character, shift))
    }

    fn new(key: &str, code: &str, virtual_key: u32, text: &str, location: u32) -> Self {
        Self {
            key: key.to_owned(),
            code: code.to_owned(),
            virtual_key,
            text: text.to_owned(),
            location,
        }
    }

    /// The key that prints `character`, or its shifted form when `shift` is held.
    fn character(character: char, shift: bool) -> Self {
        let (printed, code, virtual_key) = if character.is_ascii_alphabetic() {
            let upper = character.to_ascii_uppercase();
            let printed = if shift { upper } else { character };
            (printed, format!("Key{upper}"), u32::from(upper))
        } else if let Some((plain, shifted, code, virtual_key)) = PRINTABLE
            .iter()
            .find(|entry| entry.0 == character || entry.1 == character)
        {
            let printed = if shift && character == *plain {
                *shifted
            } else {
                character
            };
            (printed, (*code).to_owned(), *virtual_key)
        } else {
            // Not on the layout: the browser can still type it from its text.
            (character, String::new(), 0)
        };
        let text = printed.to_string();
        Self {
            key: text.clone(),
            code,
            virtual_key,
            text,
            location: 0,
        }
    }

    /// The `Input.dispatchKeyEvent` parameters for pressing the key down with `modifiers`.
    ///
    /// A key that prints something is a `keyDown` with its text, which is what makes the browser
    /// type it. Alt, Control and Meta turn that text off, as on a real keyboard, so Ctrl+A is a
    /// shortcut and does not type an `a`. Other keys are `rawKeyDown`.
    pub(crate) fn down(&self, modifiers: u32) -> Value {
        let text = if modifiers & (ALT | CONTROL | META) == 0 {
            self.text.as_str()
        } else {
            ""
        };
        let mut event = json!({
            "type": if text.is_empty() { "rawKeyDown" } else { "keyDown" },
            "modifiers": modifiers,
            "windowsVirtualKeyCode": self.virtual_key,
            "code": self.code,
            "key": self.key,
            "location": self.location,
        });
        if !text.is_empty() {
            event["text"] = Value::from(text);
            event["unmodifiedText"] = Value::from(text);
        }
        event
    }

    /// The `Input.dispatchKeyEvent` parameters for releasing the key.
    pub(crate) fn up(&self, modifiers: u32) -> Value {
        json!({
            "type": "keyUp",
            "modifiers": modifiers,
            "windowsVirtualKeyCode": self.virtual_key,
            "code": self.code,
            "key": self.key,
            "location": self.location,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: &str) -> KeyPress {
        KeyPress::parse(key, false).unwrap_or_else(|| panic!("`{key}` should be a key"))
    }

    #[test]
    fn enter_types_a_carriage_return_so_forms_submit() {
        let event = press("Enter").down(0);
        assert_eq!(event["type"], "keyDown");
        assert_eq!(event["text"], "\r");
        assert_eq!(event["windowsVirtualKeyCode"], 13);
        assert_eq!(event["code"], "Enter");
        assert_eq!(press("Return"), press("Enter"));
    }

    #[test]
    fn keys_that_print_nothing_are_raw_with_a_virtual_key_code() {
        let tab = press("Tab").down(0);
        assert_eq!(tab["type"], "rawKeyDown");
        assert_eq!(tab["windowsVirtualKeyCode"], 9);
        assert!(tab.get("text").is_none());
        assert_eq!(press("ArrowDown").down(0)["windowsVirtualKeyCode"], 40);
        assert_eq!(press("F5").down(0)["windowsVirtualKeyCode"], 116);
        assert_eq!(press("F12").down(0)["code"], "F12");
    }

    #[test]
    fn letters_and_digits_carry_their_text_and_physical_key() {
        let a = press("a").down(0);
        assert_eq!(a["type"], "keyDown");
        assert_eq!(a["text"], "a");
        assert_eq!(a["code"], "KeyA");
        assert_eq!(a["windowsVirtualKeyCode"], 65);
        let seven = press("7").down(0);
        assert_eq!(
            (
                seven["code"].as_str(),
                seven["windowsVirtualKeyCode"].as_u64()
            ),
            (Some("Digit7"), Some(55))
        );
        assert_eq!(press(" ").down(0)["code"], "Space");
        assert_eq!(press("Space"), press(" "));
    }

    #[test]
    fn shift_gives_the_shifted_character_of_the_same_physical_key() {
        let upper = KeyPress::parse("a", true).unwrap().down(SHIFT);
        assert_eq!(
            (upper["text"].as_str(), upper["code"].as_str()),
            (Some("A"), Some("KeyA"))
        );
        let bang = KeyPress::parse("1", true).unwrap().down(SHIFT);
        assert_eq!(
            (bang["text"].as_str(), bang["code"].as_str()),
            (Some("!"), Some("Digit1"))
        );
        // A character that is already the shifted one keeps its physical key.
        let direct = press("!").down(0);
        assert_eq!(
            (direct["text"].as_str(), direct["code"].as_str()),
            (Some("!"), Some("Digit1"))
        );
        assert_eq!(press("A").down(0)["text"], "A");
    }

    #[test]
    fn control_alt_and_meta_turn_the_text_off() {
        for modifier in [ALT, CONTROL, META] {
            let event = press("a").down(modifier);
            assert_eq!(event["type"], "rawKeyDown", "modifier {modifier}");
            assert!(event.get("text").is_none());
            assert_eq!(event["modifiers"], modifier);
            assert_eq!(event["code"], "KeyA");
        }
        // Shift alone still types.
        assert_eq!(press("a").down(SHIFT)["type"], "keyDown");
    }

    #[test]
    fn a_character_off_the_layout_is_typed_from_its_text() {
        let event = press("é").down(0);
        assert_eq!(event["type"], "keyDown");
        assert_eq!(event["text"], "é");
        assert_eq!(event["windowsVirtualKeyCode"], 0);
    }

    #[test]
    fn modifier_keys_are_left_raw_keys() {
        let shift = press("Shift").down(SHIFT);
        assert_eq!(shift["type"], "rawKeyDown");
        assert_eq!(shift["windowsVirtualKeyCode"], 16);
        assert_eq!(shift["location"], LEFT);
        assert_eq!(press("Ctrl"), press("Control"));
    }

    #[test]
    fn key_up_repeats_the_key_without_text() {
        let up = press("Enter").up(0);
        assert_eq!(up["type"], "keyUp");
        assert_eq!(up["windowsVirtualKeyCode"], 13);
        assert!(up.get("text").is_none());
    }

    #[test]
    fn names_that_are_not_keys_are_refused() {
        for name in ["", "Entr", "F13", "F0", "Fx", "ab"] {
            assert_eq!(KeyPress::parse(name, false), None, "`{name}`");
        }
    }
}
