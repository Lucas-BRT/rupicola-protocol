//! A client of the X server a session starts: just enough of the X11 protocol, and of its XTEST
//! extension, to act as its mouse and keyboard.

use crate::session::CaptureError;
use std::collections::HashMap;
use std::io::{self, Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::Duration;

/// Longest the server may take to answer.
const REPLY_LIMIT: Duration = Duration::from_secs(10);
/// Time a window gets to notice that it has the keyboard: `cosmic-comp` drops keys that come
/// right after.
const FOCUS_SETTLE: Duration = Duration::from_millis(300);
const PROTOCOL_MAJOR: u16 = 11;
/// Sizes in bytes that the protocol fixes.
const MESSAGE_SIZE: usize = 32;
const SETUP_HEAD_SIZE: usize = 8;
const UNIT: usize = 4;
/// Requests of the core protocol.
const GET_WINDOW_ATTRIBUTES: u8 = 3;
const QUERY_TREE: u8 = 15;
const SET_INPUT_FOCUS: u8 = 42;
const GET_INPUT_FOCUS: u8 = 43;
const QUERY_EXTENSION: u8 = 98;
const CHANGE_KEYBOARD_MAPPING: u8 = 100;
const GET_KEYBOARD_MAPPING: u8 = 101;
/// The one request of XTEST used here, and the input it makes up.
const XTEST: &[u8] = b"XTEST";
const FAKE_INPUT: u8 = 2;
const KEY_PRESS: u8 = 2;
const KEY_RELEASE: u8 = 3;
const BUTTON_PRESS: u8 = 4;
const BUTTON_RELEASE: u8 = 5;
const MOTION: u8 = 6;
/// The map state of a window that can be seen: it and everything around it is mapped.
const VIEWABLE: u8 = 2;
/// First bytes of what the server sends that is not an event.
const ERROR: u8 = 0;
const REPLY: u8 = 1;

/// Symbols of keys that write nothing.
pub(crate) const KEY_SHIFT: u32 = 0xffe1;
const KEY_RETURN: u32 = 0xff0d;
const KEY_TAB: u32 = 0xff09;
/// Above Latin-1, a character's symbol is its code point plus this.
const UNICODE_SYMBOL: u32 = 0x0100_0000;
const LATIN_1_END: u32 = 0xff;

/// The key symbol that writes `character`; none for a control character without a key.
pub(crate) fn symbol_of(character: char) -> Option<u32> {
    match character {
        '\n' => Some(KEY_RETURN),
        '\t' => Some(KEY_TAB),
        control if control.is_control() => None,
        other if u32::from(other) <= LATIN_1_END => Some(u32::from(other)),
        other => Some(UNICODE_SYMBOL | u32::from(other)),
    }
}

/// A key of the keyboard, and whether Shift has to be held for the symbol wanted of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    code: u8,
    shift: bool,
}

/// The symbols every key makes.
#[derive(Debug)]
struct Keyboard {
    first: u8,
    per_key: usize,
    symbols: Vec<u32>,
}

impl Keyboard {
    fn keys(&self) -> impl DoubleEndedIterator<Item = (u8, &[u32])> {
        (self.first..=u8::MAX).zip(self.symbols.chunks_exact(self.per_key.max(1)))
    }

    /// The key that makes `symbol`, alone if there is one, or else with Shift.
    fn find(&self, symbol: u32) -> Option<Key> {
        [false, true].into_iter().find_map(|shift| {
            self.keys()
                .find(|(_, symbols)| symbols.get(usize::from(shift)) == Some(&symbol))
                .map(|(code, _)| Key { code, shift })
        })
    }

    /// Keys that make nothing, which can be given a symbol, the last first.
    fn spare(&self) -> impl Iterator<Item = u8> {
        self.keys()
            .rev()
            .filter(|(_, symbols)| symbols.iter().all(|symbol| *symbol == 0))
            .map(|(code, _)| code)
    }
}

/// A number the server sent, in the byte order asked of it.
fn number(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .rev()
        .fold(0, |number, byte| (number << 8) | u32::from(*byte))
}

/// A request about one window.
fn about(request: u8, window: u32) -> Vec<u8> {
    let mut message = vec![request, 0, 2, 0];
    message.extend(window.to_le_bytes());
    message
}

/// A connection to an X server.
#[derive(Debug)]
pub(crate) struct X11 {
    stream: UnixStream,
    root: u32,
    xtest: u8,
    first_key: u8,
    last_key: u8,
}

impl X11 {
    /// Connects to display `:display_num`.
    pub(crate) fn connect(display_num: u16) -> Result<Self, CaptureError> {
        Self::open(display_num).map_err(|e| Self::failed(&e))
    }

    fn failed(error: &io::Error) -> CaptureError {
        CaptureError::environment(format!("talk to the X server: {error}"))
    }

    fn open(display_num: u16) -> io::Result<Self> {
        let mut stream = UnixStream::connect(format!("/tmp/.X11-unix/X{display_num}"))?;
        stream.set_read_timeout(Some(REPLY_LIMIT))?;
        stream.set_write_timeout(Some(REPLY_LIMIT))?;
        // Little-endian, version 11.0, and no authorization: the server is the session's own.
        let mut hello = vec![b'l', 0];
        hello.extend(PROTOCOL_MAJOR.to_le_bytes());
        hello.resize(12, 0);
        stream.write_all(&hello)?;
        let mut head = [0; SETUP_HEAD_SIZE];
        stream.read_exact(&mut head)?;
        let mut setup = vec![0; usize::from(u16::from_le_bytes([head[6], head[7]])) * UNIT];
        stream.read_exact(&mut setup)?;
        if head[0] != 1 || setup.len() < MESSAGE_SIZE {
            return Err(io::Error::other("it refused the connection"));
        }
        // The first screen comes after the name of the vendor and the pixel formats.
        let vendor = usize::from(u16::from_le_bytes([setup[16], setup[17]]));
        let screen = MESSAGE_SIZE + vendor.next_multiple_of(UNIT) + usize::from(setup[21]) * 8;
        let root = setup
            .get(screen..screen + UNIT)
            .ok_or_else(|| io::Error::other("it has no screen"))?;
        let mut client = Self {
            root: number(root),
            stream,
            xtest: 0,
            first_key: setup[26],
            last_key: setup[27],
        };
        let mut query = vec![QUERY_EXTENSION, 0, 4, 0, 5, 0, 0, 0];
        query.extend(XTEST);
        query.resize(16, 0);
        let reply = client.ask(&query)?;
        if reply[8] == 0 {
            return Err(io::Error::other("it has no XTEST extension"));
        }
        client.xtest = reply[9];
        Ok(client)
    }

    /// Sends a request that has a reply, and waits for it.
    fn ask(&mut self, request: &[u8]) -> io::Result<Vec<u8>> {
        self.stream.write_all(request)?;
        loop {
            let mut message = vec![0; MESSAGE_SIZE];
            self.stream.read_exact(&mut message)?;
            match message[0] {
                ERROR => {
                    return Err(io::Error::other(format!(
                        "it refused request {} with error {}",
                        message[10], message[1]
                    )));
                }
                REPLY => {
                    let extra =
                        usize::try_from(number(&message[4..8])).map_err(io::Error::other)? * UNIT;
                    message.resize(MESSAGE_SIZE + extra, 0);
                    self.stream.read_exact(&mut message[MESSAGE_SIZE..])?;
                    return Ok(message);
                }
                // An event, such as the news that the keyboard changed.
                _ => {}
            }
        }
    }

    /// Waits until the server has done everything asked so far.
    fn sync(&mut self) -> io::Result<()> {
        self.ask(&[GET_INPUT_FOCUS, 0, 1, 0]).map(|_| ())
    }

    fn fake(&mut self, kind: u8, detail: u8, at: [i16; 2]) -> io::Result<()> {
        let mut request = [0; 36];
        request[0] = self.xtest;
        request[1] = FAKE_INPUT;
        request[2] = 9;
        request[4] = kind;
        request[5] = detail;
        request[24..26].copy_from_slice(&at[0].to_le_bytes());
        request[26..28].copy_from_slice(&at[1].to_le_bytes());
        self.stream.write_all(&request)
    }

    /// Moves the pointer to `at`, then presses `button` `repeats` times (0 = only move).
    pub(crate) fn click(
        &mut self,
        at: [i16; 2],
        button: u8,
        repeats: u32,
    ) -> Result<(), CaptureError> {
        let mut act = || {
            self.fake(MOTION, 0, at)?;
            for _ in 0..repeats {
                self.fake(BUTTON_PRESS, button, [0, 0])?;
                self.fake(BUTTON_RELEASE, button, [0, 0])?;
            }
            self.sync()
        };
        act().map_err(|e| Self::failed(&e))
    }

    /// Holds `button` while the pointer goes through `path`.
    pub(crate) fn drag(&mut self, path: &[[i16; 2]], button: u8) -> Result<(), CaptureError> {
        let mut act = || {
            for (index, at) in path.iter().enumerate() {
                self.fake(MOTION, 0, *at)?;
                if index == 0 {
                    self.fake(BUTTON_PRESS, button, [0, 0])?;
                }
            }
            self.fake(BUTTON_RELEASE, button, [0, 0])?;
            self.sync()
        };
        act().map_err(|e| Self::failed(&e))
    }

    /// Gives the keyboard to the topmost window when no window has it. Without a window manager
    /// nothing else does, and some toolkits ignore keys until then.
    pub(crate) fn focus(&mut self) -> Result<(), CaptureError> {
        self.try_focus().map_err(|e| Self::failed(&e))
    }

    fn try_focus(&mut self) -> io::Result<()> {
        let focus = number(&self.ask(&[GET_INPUT_FOCUS, 0, 1, 0])?[8..12]);
        // 0 is no window, and 1 whichever is under the pointer.
        if focus > 1 && focus != self.root {
            return Ok(());
        }
        let tree = self.ask(&about(QUERY_TREE, self.root))?;
        let count = usize::from(u16::from_le_bytes([tree[16], tree[17]]));
        for window in tree[MESSAGE_SIZE..].chunks(UNIT).take(count).rev() {
            let window = number(window);
            // A window may be gone by now.
            let Ok(state) = self.ask(&about(GET_WINDOW_ATTRIBUTES, window)) else {
                continue;
            };
            let is_popup = state[27] != 0;
            if state[26] == VIEWABLE && !is_popup {
                let mut request = vec![SET_INPUT_FOCUS, 0, 3, 0];
                request.extend(window.to_le_bytes());
                request.resize(12, 0);
                self.stream.write_all(&request)?;
                self.sync()?;
                thread::sleep(FOCUS_SETTLE);
                return Ok(());
            }
        }
        Ok(())
    }

    fn keyboard(&mut self) -> io::Result<Keyboard> {
        let count = self
            .last_key
            .saturating_sub(self.first_key)
            .saturating_add(1);
        let reply = self.ask(&[GET_KEYBOARD_MAPPING, 0, 2, 0, self.first_key, count, 0, 0])?;
        Ok(Keyboard {
            first: self.first_key,
            per_key: usize::from(reply[1]),
            symbols: reply[MESSAGE_SIZE..].chunks(UNIT).map(number).collect(),
        })
    }

    /// Makes the key `code` write `symbol`, with and without Shift.
    fn teach(&mut self, code: u8, symbol: u32) -> io::Result<()> {
        let mut request = vec![CHANGE_KEYBOARD_MAPPING, 1, 4, 0, code, 2, 0, 0];
        request.extend(symbol.to_le_bytes());
        request.extend(symbol.to_le_bytes());
        self.stream.write_all(&request)
    }

    /// Presses the keys that make `symbols`, one after the other, while `held` are down.
    ///
    /// The keyboard is a US one. With `teach`, a symbol it lacks is given to a key that has none;
    /// without, or when no such key is left, nothing is pressed.
    ///
    /// # Errors
    ///
    /// A target error for a symbol that no key makes.
    pub(crate) fn press(
        &mut self,
        symbols: &[u32],
        held: &[u32],
        teach: bool,
    ) -> Result<(), CaptureError> {
        self.focus()?;
        let keyboard = self.keyboard().map_err(|e| Self::failed(&e))?;
        let mut spare = keyboard.spare();
        let mut keys: HashMap<u32, Key> = HashMap::new();
        for symbol in symbols.iter().chain(held).copied().chain([KEY_SHIFT]) {
            if keys.contains_key(&symbol) {
                continue;
            }
            let key = if let Some(key) = keyboard.find(symbol) {
                key
            } else {
                let code = spare.next().filter(|_| teach).ok_or_else(|| {
                    CaptureError::target(match char::from_u32(symbol & !UNICODE_SYMBOL) {
                        Some(character) => format!("no key of this backend writes '{character}'"),
                        None => format!("no key of this backend makes the symbol {symbol:#x}"),
                    })
                })?;
                self.teach(code, symbol).map_err(|e| Self::failed(&e))?;
                Key { code, shift: false }
            };
            keys.insert(symbol, key);
        }
        let mut act = || {
            for symbol in held {
                self.fake(KEY_PRESS, keys[symbol].code, [0, 0])?;
            }
            let shift = keys[&KEY_SHIFT].code;
            for symbol in symbols {
                let key = keys[symbol];
                let shifted = key.shift && !held.contains(&KEY_SHIFT);
                if shifted {
                    self.fake(KEY_PRESS, shift, [0, 0])?;
                }
                self.fake(KEY_PRESS, key.code, [0, 0])?;
                self.fake(KEY_RELEASE, key.code, [0, 0])?;
                if shifted {
                    self.fake(KEY_RELEASE, shift, [0, 0])?;
                }
            }
            for symbol in held.iter().rev() {
                self.fake(KEY_RELEASE, keys[symbol].code, [0, 0])?;
            }
            self.sync()
        };
        act().map_err(|e| Self::failed(&e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LETTER_A: u32 = 0x61;
    const CAPITAL_A: u32 = 0x41;

    /// Keys 8 to 11: `a`, nothing, Shift, nothing.
    fn keyboard() -> Keyboard {
        Keyboard {
            first: 8,
            per_key: 2,
            symbols: vec![LETTER_A, CAPITAL_A, 0, 0, KEY_SHIFT, 0, 0, 0],
        }
    }

    #[test]
    fn a_symbol_is_found_with_the_shift_it_needs() {
        let key = |code, shift| Some(Key { code, shift });
        assert_eq!(keyboard().find(LETTER_A), key(8, false));
        assert_eq!(keyboard().find(CAPITAL_A), key(8, true));
        assert_eq!(keyboard().find(KEY_SHIFT), key(10, false));
        assert_eq!(keyboard().find(KEY_TAB), None);
        assert_eq!(keyboard().spare().collect::<Vec<_>>(), [11, 9]);
    }

    #[test]
    fn characters_have_the_symbols_x11_gives_them() {
        assert_eq!(symbol_of('a'), Some(LETTER_A));
        assert_eq!(symbol_of('é'), Some(0xe9));
        assert_eq!(symbol_of('€'), Some(0x0100_20ac));
        assert_eq!(symbol_of('\n'), Some(KEY_RETURN));
        assert_eq!(symbol_of('\0'), None);
    }
}
