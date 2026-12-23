//! The keys a plan can name, and what a browser, an X server and Android call them.
//!
//! A browser takes a press as the Chrome `DevTools` Protocol's `Input.dispatchKeyEvent` does.
//! The protocol defaults the virtual key code to 0 and the text to empty, so an event with only a
//! key name gives the browser nothing to type and no code for default actions such as Enter
//! submitting a form or Tab moving the focus. The keys here follow a US keyboard layout.

use crate::session::CaptureError;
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
    ("Del", "Delete"),
    ("Space", " "),
    ("Left", "ArrowLeft"),
    ("Up", "ArrowUp"),
    ("Right", "ArrowRight"),
    ("Down", "ArrowDown"),
    ("Ctrl", "Control"),
    ("Cmd", "Meta"),
    ("Command", "Meta"),
    ("Super", "Meta"),
];

/// Keys by their X11 symbol and the end of their Android key code: `(key, symbol, KEYCODE_...)`.
const DEVICE: &[(&str, u32, &str)] = &[
    ("Enter", 0xff0d, "ENTER"),
    ("Tab", 0xff09, "TAB"),
    ("Escape", 0xff1b, "ESCAPE"),
    ("Backspace", 0xff08, "DEL"),
    ("Delete", 0xffff, "FORWARD_DEL"),
    ("Insert", 0xff63, "INSERT"),
    ("Home", 0xff50, "MOVE_HOME"),
    ("End", 0xff57, "MOVE_END"),
    ("PageUp", 0xff55, "PAGE_UP"),
    ("PageDown", 0xff56, "PAGE_DOWN"),
    ("ArrowLeft", 0xff51, "DPAD_LEFT"),
    ("ArrowUp", 0xff52, "DPAD_UP"),
    ("ArrowRight", 0xff53, "DPAD_RIGHT"),
    ("ArrowDown", 0xff54, "DPAD_DOWN"),
    (" ", 0x20, "SPACE"),
    ("Shift", 0xffe1, "SHIFT_LEFT"),
    ("Control", 0xffe3, "CTRL_LEFT"),
    ("Alt", 0xffe9, "ALT_LEFT"),
    ("Meta", 0xffeb, "META_LEFT"),
];

/// Buttons only a phone has, by the names the DOM gives them.
const PHONE: &[(&str, &str)] = &[
    ("GoBack", "BACK"),
    ("GoHome", "HOME"),
    ("AppSwitch", "APP_SWITCH"),
];

/// X11 symbol of F1; the others follow.
#[cfg(all(unix, feature = "ffmpeg"))]
const FUNCTION_SYMBOL: u32 = 0xffbe;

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

/// The name this module knows `key` by: names are matched in any case, characters as they are.
pub(crate) fn canonical(key: &str) -> &str {
    if key.chars().count() == 1 {
        return key;
    }
    let key = ALIASES
        .iter()
        .find(|(alias, _)| alias.eq_ignore_ascii_case(key))
        .map_or(key, |(_, key)| key);
    DEVICE
        .iter()
        .map(|(name, ..)| *name)
        .chain(PHONE.iter().map(|(name, _)| *name))
        .find(|name| name.eq_ignore_ascii_case(key))
        .unwrap_or(key)
}

/// The names of the modifier keys that `modifiers` lists.
///
/// # Errors
///
/// A target error for a name that is not one.
pub(crate) fn modifiers(modifiers: &[String]) -> Result<Vec<&'static str>, CaptureError> {
    modifiers
        .iter()
        .map(|name| {
            MODIFIER_KEYS
                .iter()
                .find(|(key, ..)| *key == canonical(name))
                .map(|(key, ..)| *key)
                .ok_or_else(|| CaptureError::target(format!("`{name}` is not a modifier key")))
        })
        .collect()
}

/// The number of a function key, from 1.
fn function_number(key: &str) -> Option<u32> {
    let number = key.strip_prefix(['F', 'f'])?.parse().ok()?;
    (1..=FUNCTION_KEYS).contains(&number).then_some(number)
}

fn not_a_key(key: &str) -> CaptureError {
    CaptureError::target(format!("`{key}` is not a key this backend has"))
}

/// The X11 symbol of `key`, a name or a character.
///
/// # Errors
///
/// A target error for a name that is not a key.
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) fn x11_symbol(key: &str) -> Result<u32, CaptureError> {
    let name = canonical(key);
    let mut characters = name.chars();
    let only = characters.next().filter(|_| characters.next().is_none());
    DEVICE
        .iter()
        .find(|(known, ..)| *known == name)
        .map(|(_, symbol, _)| *symbol)
        .or_else(|| function_number(name).map(|number| FUNCTION_SYMBOL + number - 1))
        .or_else(|| only.and_then(crate::common::x11::symbol_of))
        .ok_or_else(|| not_a_key(key))
}

/// The Windows virtual key code of `key`, a name or a character of a US keyboard.
#[cfg(all(windows, feature = "ffmpeg"))]
pub(crate) fn virtual_key(key: &str) -> Option<u16> {
    let code = KeyPress::parse(key, false)?.virtual_key;
    u16::try_from(code).ok().filter(|code| *code != 0)
}

/// The character `WebDriver` knows a key by, for the ones that print nothing: `(key, character)`.
const WEBDRIVER: &[(&str, char)] = &[
    ("Backspace", '\u{e003}'),
    ("Tab", '\u{e004}'),
    ("Enter", '\u{e006}'),
    ("Shift", '\u{e008}'),
    ("Control", '\u{e009}'),
    ("Alt", '\u{e00a}'),
    ("Escape", '\u{e00c}'),
    ("PageUp", '\u{e00e}'),
    ("PageDown", '\u{e00f}'),
    ("End", '\u{e010}'),
    ("Home", '\u{e011}'),
    ("ArrowLeft", '\u{e012}'),
    ("ArrowUp", '\u{e013}'),
    ("ArrowRight", '\u{e014}'),
    ("ArrowDown", '\u{e015}'),
    ("Insert", '\u{e016}'),
    ("Delete", '\u{e017}'),
    ("F1", '\u{e031}'),
    ("F2", '\u{e032}'),
    ("F3", '\u{e033}'),
    ("F4", '\u{e034}'),
    ("F5", '\u{e035}'),
    ("F6", '\u{e036}'),
    ("F7", '\u{e037}'),
    ("F8", '\u{e038}'),
    ("F9", '\u{e039}'),
    ("F10", '\u{e03a}'),
    ("F11", '\u{e03b}'),
    ("F12", '\u{e03c}'),
    ("Meta", '\u{e03d}'),
];

/// The character that stands for `key` in `WebDriver`, with `shift` held.
///
/// # Errors
///
/// A target error for a name that is not a key.
pub(crate) fn webdriver(key: &str, shift: bool) -> Result<char, CaptureError> {
    let press = KeyPress::parse(key, shift).ok_or_else(|| not_a_key(key))?;
    WEBDRIVER
        .iter()
        .find(|(known, _)| *known == press.key)
        .map(|(_, character)| *character)
        .or_else(|| press.key.chars().next())
        .ok_or_else(|| not_a_key(key))
}

/// The Android key code of `key`: a name, a letter or a digit.
///
/// # Errors
///
/// A target error for a key Android has no code for.
pub(crate) fn android_code(key: &str) -> Result<String, CaptureError> {
    let name = canonical(key);
    let word = DEVICE
        .iter()
        .find(|(known, ..)| *known == name)
        .map(|(_, _, code)| (*code).to_owned())
        .or_else(|| {
            let phone = PHONE.iter().find(|(known, _)| *known == name);
            phone.map(|(_, code)| (*code).to_owned())
        })
        .or_else(|| function_number(name).map(|number| format!("F{number}")))
        .or_else(|| {
            let plain = name.len() == 1 && name.bytes().all(|byte| byte.is_ascii_alphanumeric());
            plain.then(|| name.to_ascii_uppercase())
        })
        .ok_or_else(|| not_a_key(key))?;
    Ok(format!("KEYCODE_{word}"))
}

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
        let key = canonical(key);
        if let Some((key, code, virtual_key, text)) = NAMED.iter().find(|named| named.0 == key) {
            return Some(Self::new(key, code, *virtual_key, text, 0));
        }
        if let Some((key, code, virtual_key)) = MODIFIER_KEYS.iter().find(|named| named.0 == key) {
            return Some(Self::new(key, code, *virtual_key, "", LEFT));
        }
        if let Some(number) = function_number(key) {
            let code = format!("F{number}");
            return Some(Self::new(&code, &code, FUNCTION_KEY_BASE + number, "", 0));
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
    fn a_key_goes_by_its_names_in_any_case_on_every_backend() {
        assert_eq!(press("enter"), press("Return"));
        assert_eq!(press("left"), press("ArrowLeft"));
        assert_eq!(press("f5"), press("F5"));
        assert_eq!(android_code("Backspace").unwrap(), "KEYCODE_DEL");
        assert_eq!(android_code("GoBack").unwrap(), "KEYCODE_BACK");
        assert_eq!(android_code("a").unwrap(), "KEYCODE_A");
        assert!(android_code("é").is_err());
        let held = modifiers(&["ctrl".to_owned(), "SHIFT".to_owned()]).unwrap();
        assert_eq!(held, ["Control", "Shift"]);
        assert!(modifiers(&["Enter".to_owned()]).is_err());
    }

    #[cfg(all(unix, feature = "ffmpeg"))]
    #[test]
    fn x11_symbols_of_names_and_characters() {
        for (key, symbol) in [
            ("Escape", 0xff1b),
            ("F12", 0xffc9),
            ("Space", 0x20),
            ("k", 0x6b),
            ("K", 0x4b),
            ("cmd", 0xffeb),
        ] {
            assert_eq!(x11_symbol(key).unwrap(), symbol, "{key}");
        }
        assert!(x11_symbol("NoSuchKey").is_err());
    }

    #[test]
    fn webdriver_has_a_character_for_every_key() {
        assert_eq!(webdriver("return", false).unwrap(), '\u{e006}');
        assert_eq!(webdriver("Space", false).unwrap(), ' ');
        assert_eq!(webdriver("a", true).unwrap(), 'A');
        let named = NAMED.iter().map(|(key, ..)| *key);
        for key in named.chain(MODIFIER_KEYS.iter().map(|(key, ..)| *key)) {
            let character = webdriver(key, false).unwrap();
            assert!(character == ' ' || character > '\u{e000}', "{key}");
        }
        assert!(webdriver("F13", false).is_err());
    }

    #[test]
    fn names_that_are_not_keys_are_refused() {
        for name in ["", "Entr", "F13", "F0", "Fx", "ab"] {
            assert_eq!(KeyPress::parse(name, false), None, "`{name}`");
        }
    }
}
