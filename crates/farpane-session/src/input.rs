//! Turns what the user does on this PC into what the Mac should receive.
//!
//! The Mac's own rules shape this. It adds or removes Shift and Option to match
//! a character, so typing sends finished characters. It knows VNC's Alt as
//! Command, and Meta as Option.

use farpane_protocol::messages::{
    self, LEFT_BUTTON, MIDDLE_BUTTON, RIGHT_BUTTON, ScrollPhase, move_pointer_protected,
};
use farpane_protocol::record::InputCipher;
use zeroize::Zeroizing;

/// How far a mouse wheel's line goes on the Mac.
const POINTS_PER_LINE: f32 = 16.0;
/// Ctrl with one of these is Command with it on a Mac.
const EDITING: &str = "cxvazyfs";

const SHIFT: u32 = 0xffe1;
const CONTROL: u32 = 0xffe3;
const OPTION: u32 = 0xffe7;
const COMMAND: u32 = 0xffeb;

/// Positions are pixels of the Mac's desktop. Its Debug output leaves out which keys and
/// which text, as they can be part of a password.
#[derive(Clone, PartialEq)]
pub enum Input {
    Move(u16, u16),
    Press {
        button: Button,
        /// 2 for the second click of a double-click, and so on.
        click: u8,
        at: (u16, u16),
    },
    Release {
        button: Button,
        at: (u16, u16),
    },
    /// Left and up are positive.
    Wheel {
        lines: (f32, f32),
        at: (u16, u16),
    },
    /// A touchpad's scroll. Left and up are positive.
    Glide {
        points: (f32, f32),
        ended: bool,
        at: (u16, u16),
    },
    Modifiers(Modifiers),
    /// A key that types nothing by itself, or any key as part of a shortcut.
    /// It is named as GPUI names it.
    KeyDown(String, Modifiers),
    KeyUp(String),
    /// Finished text, after dead keys and input methods.
    Text(String),
    /// Let go of everything, because this PC's keys are going elsewhere.
    ReleaseAll,
    /// Whether Ctrl stays Control, rather than Command for Ctrl+C and the
    /// other editing keys. Nothing is sent for it.
    CtrlThrough(bool),
    /// A shortcut the Mac has for itself, pressed and let go.
    Chord(Chord),
    /// A trackpad pinch: how much larger since the last, as the fraction
    /// GPUI gives. Left and up are positive for scrolling, not here.
    Pinch {
        by: f64,
        ended: bool,
        at: (u16, u16),
    },
}

impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Move(x, y) => write!(f, "Move({x}, {y})"),
            Self::Press { button, click, at } => {
                write!(f, "Press({button:?}, click {click}, at {at:?})")
            }
            Self::Release { button, at } => write!(f, "Release({button:?}, at {at:?})"),
            Self::Wheel { lines, at } => write!(f, "Wheel({lines:?}, at {at:?})"),
            Self::Glide { points, ended, at } => {
                write!(f, "Glide({points:?}, ended {ended}, at {at:?})")
            }
            Self::Modifiers(modifiers) => write!(f, "{modifiers:?}"),
            Self::KeyDown(_, modifiers) => write!(f, "KeyDown(a key, {modifiers:?})"),
            Self::KeyUp(_) => f.write_str("KeyUp(a key)"),
            Self::Text(text) => write!(f, "text of {} bytes", text.len()),
            Self::ReleaseAll => f.write_str("ReleaseAll"),
            Self::CtrlThrough(through) => write!(f, "CtrlThrough({through})"),
            Self::Chord(chord) => write!(f, "{chord:?}"),
            Self::Pinch { by, ended, at } => {
                write!(f, "Pinch({by}, ended {ended}, at {at:?})")
            }
        }
    }
}

/// Shortcuts the Mac has for itself. They are named by the Mac's keys, so no
/// keyboard preset changes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chord {
    CommandTab,
    CommandSpace,
    MissionControl,
    ForceQuit,
    LockScreen,
}

impl Input {
    /// It changes what later keys mean, and sends nothing itself.
    pub(crate) fn is_setting(&self) -> bool {
        matches!(self, Self::CtrlThrough(_))
    }
}

impl Chord {
    /// The key, and what is held with it.
    fn keys(self) -> (u32, Held) {
        let none = Held::default();
        match self {
            Self::CommandTab => (
                0xff09,
                Held {
                    command: true,
                    ..none
                },
            ),
            Self::CommandSpace => (
                0x20,
                Held {
                    command: true,
                    ..none
                },
            ),
            Self::MissionControl => (
                0xff52,
                Held {
                    control: true,
                    ..none
                },
            ),
            Self::ForceQuit => (
                0xff1b,
                Held {
                    option: true,
                    command: true,
                    ..none
                },
            ),
            Self::LockScreen => (
                u32::from('q'),
                Held {
                    control: true,
                    command: true,
                    ..none
                },
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

impl Button {
    fn bit(self) -> u8 {
        match self {
            Self::Left => LEFT_BUTTON,
            Self::Right => RIGHT_BUTTON,
            Self::Middle => MIDDLE_BUTTON,
        }
    }
}

/// The keys held on this PC.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub windows: bool,
}

/// The keys held on the Mac.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Held {
    shift: bool,
    control: bool,
    option: bool,
    command: bool,
}

impl From<Modifiers> for Held {
    fn from(keys: Modifiers) -> Self {
        Self {
            shift: keys.shift,
            control: keys.control,
            option: keys.alt,
            command: keys.windows,
        }
    }
}

/// Everything the Mac believes is held down, and what this PC holds.
#[derive(Default)]
pub struct Hands {
    modifiers: Modifiers,
    held: Held,
    /// Names from this PC with what the Mac was sent for them.
    keys: Vec<(String, u32)>,
    buttons: u8,
    /// The series each button's last press belongs to, for its release.
    clicks: [u8; 3],
    at: Option<(u16, u16)>,
    /// Scrolling too short to send yet.
    rest: (f32, f32),
    gesture: Option<Axis>,
    /// Ctrl with a letter is sent as it is, not as Command.
    ctrl_through: bool,
    /// A pinch has begun on the Mac and has not ended.
    pinching: bool,
}

/// The Mac picks an axis for each scroll by itself, so a sideways swipe that is
/// not quite straight would stall. A gesture therefore keeps to one.
#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Across,
    Along,
}

impl Axis {
    fn of(self, points: i32) -> (i32, i32) {
        match self {
            Self::Across => (points, 0),
            Self::Along => (0, points),
        }
    }
}

/// Messages for the Mac, in order.
type Wire = Vec<Vec<u8>>;

impl Hands {
    /// Where the pointer last was.
    pub fn spot(&self) -> Option<(u16, u16)> {
        self.at
    }

    /// Whether all of these buttons are down on the Mac.
    pub fn holds(&self, buttons: u8) -> bool {
        self.buttons & buttons == buttons
    }

    /// What to send for `input`.
    pub fn handle(&mut self, input: Input, cipher: &InputCipher) -> Wire {
        let mut wire = Wire::new();
        let out = &mut wire;
        match input {
            Input::Move(x, y) => {
                if self.at.replace((x, y)) != Some((x, y)) {
                    out.push(messages::move_pointer(self.buttons, x, y).into());
                }
            }
            Input::Press { button, click, at } => {
                self.end_gesture(out);
                self.hold(self.modifiers.into(), out);
                self.buttons |= button.bit();
                self.clicks[button as usize] = click;
                self.click(button, at, cipher, out);
            }
            Input::Release { button, at } => {
                // One that was pressed elsewhere is none of the Mac's business.
                if self.buttons & button.bit() != 0 {
                    self.buttons &= !button.bit();
                    self.click(button, at, cipher, out);
                }
            }
            Input::Wheel { lines, at } => {
                self.end_gesture(out);
                self.hold(self.modifiers.into(), out);
                self.at = Some(at);
                self.rest.0 += lines.0 * POINTS_PER_LINE;
                self.rest.1 += lines.1 * POINTS_PER_LINE;
                let points = (self.rest.0.trunc() as i32, self.rest.1.trunc() as i32);
                self.rest = (self.rest.0.fract(), self.rest.1.fract());
                if points != (0, 0) {
                    out.push(messages::scroll(points, ScrollPhase::None, at.0, at.1).into());
                }
            }
            Input::Glide { points, ended, at } => {
                self.at = Some(at);
                self.glide(points, at, out);
                if ended {
                    self.end_gesture(out);
                }
            }
            Input::Modifiers(modifiers) => {
                self.modifiers = modifiers;
                let mut held = Held::from(modifiers);
                // Ctrl may be about to become Command, and with Alt it may be
                // AltGr. Nothing is lost by waiting for what comes next, unless
                // the Mac has it already or something is being dragged.
                if modifiers.control && !self.held.control && self.buttons == 0 {
                    held.control = false;
                    held.option &= self.held.option;
                }
                self.hold(held, out);
            }
            Input::KeyDown(name, modifiers) => {
                self.modifiers = modifiers;
                if let Some((keysym, held)) = meaning(&name, modifiers, self.ctrl_through) {
                    self.hold(held, out);
                    out.push(messages::key(keysym, true).into());
                    if !self.keys.iter().any(|(_, old)| *old == keysym) {
                        self.keys.push((name, keysym));
                    }
                }
            }
            Input::KeyUp(name) => {
                for (_, keysym) in self.keys.extract_if(.., |(held, _)| *held == name) {
                    out.push(messages::key(keysym, false).into());
                }
            }
            Input::Text(text) => {
                let shift = self.modifiers.shift;
                self.hold(
                    Held {
                        shift,
                        ..Held::default()
                    },
                    out,
                );
                for keysym in normalize_breaks(&text).chars().filter_map(character) {
                    out.push(messages::key(keysym, true).into());
                    out.push(messages::key(keysym, false).into());
                }
            }
            Input::CtrlThrough(on) => self.ctrl_through = on,
            Input::Pinch { by, ended, at } => {
                self.end_gesture(out);
                self.at = Some(at);
                let phase = match (self.pinching, ended) {
                    // A pinch that ends before the Mac heard it began is none.
                    (false, true) => None,
                    (false, false) => Some(ScrollPhase::Began),
                    (true, false) => Some(ScrollPhase::Changed),
                    (true, true) => Some(ScrollPhase::Ended),
                };
                self.pinching = !ended;
                if let Some(phase) = phase {
                    out.push(messages::pinch(by, phase, at.0, at.1).into());
                }
            }
            Input::Chord(chord) => {
                let (keysym, held) = chord.keys();
                let before = self.held;
                self.hold(held, out);
                out.push(messages::key(keysym, true).into());
                out.push(messages::key(keysym, false).into());
                self.hold(before, out);
            }
            Input::ReleaseAll => {
                self.end_gesture(out);
                if std::mem::take(&mut self.pinching) {
                    let (x, y) = self.at.unwrap_or_default();
                    out.push(messages::pinch(0.0, ScrollPhase::Ended, x, y).into());
                }
                for (_, keysym) in self.keys.drain(..) {
                    out.push(messages::key(keysym, false).into());
                }
                for button in [Button::Left, Button::Right, Button::Middle] {
                    if let Some(at) = self.at
                        && self.buttons & button.bit() != 0
                    {
                        self.buttons &= !button.bit();
                        self.click(button, at, cipher, out);
                    }
                }
                self.modifiers = Modifiers::default();
                self.hold(Held::default(), out);
            }
        }
        wire
    }

    /// Tell the Mac that `button` changed.
    fn click(&mut self, button: Button, at: (u16, u16), cipher: &InputCipher, out: &mut Wire) {
        self.at = Some(at);
        let click = Some(self.clicks[button as usize]);
        out.push(move_pointer_protected(cipher, self.buttons, click, at.0, at.1).into());
    }

    /// Have the Mac hold exactly these.
    fn hold(&mut self, wanted: Held, out: &mut Wire) {
        let old = std::mem::replace(&mut self.held, wanted);
        let keys = [
            (SHIFT, old.shift, wanted.shift),
            (CONTROL, old.control, wanted.control),
            (OPTION, old.option, wanted.option),
            (COMMAND, old.command, wanted.command),
        ];
        // Releases first, so that no unwanted combination exists in between.
        for down in [false, true] {
            for (keysym, before, after) in keys {
                if before != after && after == down {
                    out.push(messages::key(keysym, down).into());
                }
            }
        }
    }

    fn glide(&mut self, by: (f32, f32), at: (u16, u16), out: &mut Wire) {
        let axis = self.gesture.unwrap_or(if by.0.abs() > by.1.abs() {
            Axis::Across
        } else {
            Axis::Along
        });
        let (rest, by) = match axis {
            Axis::Across => (&mut self.rest.0, by.0),
            Axis::Along => (&mut self.rest.1, by.1),
        };
        *rest += by;
        let points = rest.trunc() as i32;
        *rest = rest.fract();
        if points == 0 {
            return;
        }
        let phase = match self.gesture.replace(axis) {
            None => {
                self.hold(self.modifiers.into(), out);
                ScrollPhase::Began
            }
            Some(_) => ScrollPhase::Changed,
        };
        out.push(messages::scroll(axis.of(points), phase, at.0, at.1).into());
    }

    fn end_gesture(&mut self, out: &mut Wire) {
        if self.gesture.take().is_some() {
            self.rest = (0.0, 0.0);
            let (x, y) = self.at.unwrap_or_default();
            out.push(messages::scroll((0, 0), ScrollPhase::Ended, x, y).into());
        }
    }
}

/// What to send for a key, and what to hold with it.
fn meaning(name: &str, modifiers: Modifiers, ctrl_through: bool) -> Option<(u32, Held)> {
    let mut held = Held::from(modifiers);
    if let Some(keysym) = named(name) {
        return Some((keysym, held));
    }
    let mut letters = name.chars();
    let (Some(mut letter), None) = (letters.next(), letters.next()) else {
        return None;
    };
    let editing = modifiers.control && !modifiers.alt && !modifiers.windows;
    if !ctrl_through && editing && EDITING.contains(letter) {
        (held.control, held.command) = (false, true);
        if letter == 'y' {
            // Redo.
            (letter, held.shift) = ('z', true);
        }
    }
    if held.shift {
        // The Mac takes Shift away from a small letter.
        letter = letter.to_ascii_uppercase();
    }
    Some((character(letter)?, held))
}

/// Keys that do something other than type. The Mac has none for the rest.
fn named(name: &str) -> Option<u32> {
    Some(match name {
        "space" => 0x20,
        "backspace" => 0xff08,
        "tab" => 0xff09,
        "enter" => 0xff0d,
        "escape" => 0xff1b,
        "home" => 0xff50,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "end" => 0xff57,
        "delete" => 0xffff,
        _ => {
            let number: u32 = name.strip_prefix('f')?.parse().ok()?;
            (1..=20).contains(&number).then_some(0xffbd + number)?
        }
    })
}

/// Every line break, of any kind, as one `\n`, which the Mac takes as Return.
/// Windows ends a line with CRLF, some programs with CR alone, and vertical
/// tab, form feed and the Unicode separators end one too. Counting and typing
/// both use this, so a break that is counted is also a Return that is sent.
pub fn normalize_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(letter) = chars.next() {
        match letter {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\u{b}' | '\u{c}' | '\u{2028}' | '\u{2029}' => out.push('\n'),
            other => out.push(other),
        }
    }
    out
}

/// What of `text` the Mac can type, and how many characters it cannot. Each
/// line break is one Return. Emoji and control characters are counted, never
/// sent.
pub fn typable(text: &str) -> (String, usize) {
    // The text may be a password, so no copy of it is left in memory.
    let text = Zeroizing::new(normalize_breaks(text));
    let mut out = String::with_capacity(text.len());
    let mut skipped = 0;
    for letter in text.chars() {
        match character(letter) {
            Some(_) => out.push(letter),
            None => skipped += 1,
        }
    }
    (out, skipped)
}

/// Whether a saved password can be typed, and why not. It is never typed in
/// part: a Tab or a line break would move the focus or submit the form, so a
/// password with one is refused as a whole.
pub fn check_password(password: &str) -> Result<(), &'static str> {
    for letter in password.chars() {
        if matches!(
            letter,
            '\t' | '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{2028}' | '\u{2029}'
        ) {
            return Err("The saved password has a Tab or a line break, so it was not typed.");
        }
        if character(letter).is_none() {
            return Err(
                "The saved password has a character the Mac cannot type, so it was not typed.",
            );
        }
    }
    Ok(())
}

/// The Mac takes no character beyond the first 65,536, such as most emoji.
fn character(letter: char) -> Option<u32> {
    match u32::from(letter) {
        0x0a | 0x0d => named("enter"),
        0x09 => named("tab"),
        code @ (0x20..=0x7e | 0xa0..=0xff) => Some(code),
        code @ 0x100..=0xffff => Some(0x0100_0000 | code),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farpane_protocol::record::Keys;

    fn cipher() -> InputCipher {
        InputCipher::new(&Keys {
            key: [3; 16],
            iv: [5; 16],
        })
    }

    /// The key messages in `wire`, as (keysym, down).
    fn keys_sent(wire: &Wire) -> Vec<(u32, bool)> {
        wire.iter()
            .filter(|message| message[0] == 4)
            .map(|message| {
                let keysym = u32::from_be_bytes([message[4], message[5], message[6], message[7]]);
                (keysym, message[1] != 0)
            })
            .collect()
    }

    fn ctrl() -> Modifiers {
        Modifiers {
            control: true,
            ..Modifiers::default()
        }
    }

    #[test]
    fn keys_and_text_stay_out_of_the_log() {
        let typed = [
            Input::KeyDown("secret".into(), ctrl()),
            Input::KeyUp("secret".into()),
            Input::Text("secret".into()),
        ];
        let said = format!("{typed:?}");
        assert!(!said.contains("secret"), "{said}");
        assert!(said.ends_with("KeyUp(a key), text of 6 bytes]"), "{said}");
    }

    fn press(hands: &mut Hands, name: &str, modifiers: Modifiers) -> Wire {
        hands.handle(Input::KeyDown(name.into(), modifiers), &cipher())
    }

    #[test]
    fn windows_preset_sends_ctrl_letters_as_command() {
        let mut hands = Hands::default();
        let sent = keys_sent(&press(&mut hands, "c", ctrl()));
        assert!(sent.contains(&(COMMAND, true)));
        assert!(!sent.contains(&(CONTROL, true)));
        // Ctrl+Y is redo on a Mac: Command+Shift+Z.
        let mut hands = Hands::default();
        let sent = keys_sent(&press(&mut hands, "y", ctrl()));
        assert!(sent.contains(&(SHIFT, true)));
        assert!(sent.contains(&(u32::from('Z'), true)));
    }

    #[test]
    fn mac_preset_and_terminal_send_ctrl_as_control() {
        let mut hands = Hands::default();
        hands.handle(Input::CtrlThrough(true), &cipher());
        let sent = keys_sent(&press(&mut hands, "c", ctrl()));
        assert!(sent.contains(&(CONTROL, true)));
        assert!(sent.contains(&(u32::from('c'), true)));
        assert!(!sent.contains(&(COMMAND, true)));
    }

    #[test]
    fn switching_back_maps_ctrl_again() {
        let mut hands = Hands::default();
        hands.handle(Input::CtrlThrough(true), &cipher());
        hands.handle(Input::CtrlThrough(false), &cipher());
        let sent = keys_sent(&press(&mut hands, "v", ctrl()));
        assert!(sent.contains(&(COMMAND, true)));
    }

    #[test]
    fn altgr_text_sends_no_control_or_option() {
        // AltGr is Control and Alt together. The text that comes is the finished
        // character, so nothing of those two may reach the Mac.
        let altgr = Modifiers {
            control: true,
            alt: true,
            ..Modifiers::default()
        };
        for through in [false, true] {
            let mut hands = Hands::default();
            hands.handle(Input::CtrlThrough(through), &cipher());
            let mut wire = hands.handle(Input::Modifiers(altgr), &cipher());
            wire.extend(hands.handle(Input::Text("@".into()), &cipher()));
            wire.extend(hands.handle(Input::KeyUp("q".into()), &cipher()));
            let sent = keys_sent(&wire);
            assert!(
                sent.iter()
                    .all(|&(keysym, _)| keysym != CONTROL && keysym != OPTION)
            );
            assert!(sent.contains(&(u32::from('@'), true)));
        }
    }

    #[test]
    fn a_repeat_and_a_dead_key_text_are_typed_once_each() {
        let mut hands = Hands::default();
        let first = keys_sent(&press(&mut hands, "a", Modifiers::default()));
        assert_eq!(first, [(u32::from('a'), true)]);
        // A held key repeats, and the Mac takes the repeat as another press.
        let repeat = keys_sent(&press(&mut hands, "a", Modifiers::default()));
        assert_eq!(repeat, [(u32::from('a'), true)]);
        // A finished character from a dead key is one press and one release.
        let text = keys_sent(&hands.handle(Input::Text("é".into()), &cipher()));
        assert_eq!(text, [(0xe9, true), (0xe9, false)]);
    }

    #[test]
    fn a_chord_is_the_same_under_every_mapping() {
        for chord in [Chord::LockScreen, Chord::CommandTab, Chord::ForceQuit] {
            let mut sent = Vec::new();
            for through in [false, true] {
                let mut hands = Hands::default();
                hands.handle(Input::CtrlThrough(through), &cipher());
                // Held Shift is put back afterwards and is not part of the chord.
                let shift = Modifiers {
                    shift: true,
                    ..Modifiers::default()
                };
                hands.handle(Input::Modifiers(shift), &cipher());
                sent.push(keys_sent(&hands.handle(Input::Chord(chord), &cipher())));
            }
            assert_eq!(sent[0], sent[1]);
        }
        let mut hands = Hands::default();
        let lock = keys_sent(&hands.handle(Input::Chord(Chord::LockScreen), &cipher()));
        let q = u32::from('q');
        assert_eq!(
            lock,
            [
                (CONTROL, true),
                (COMMAND, true),
                (q, true),
                (q, false),
                (CONTROL, false),
                (COMMAND, false),
            ]
        );
    }

    #[test]
    fn typable_keeps_one_return_per_line_and_counts_the_rest() {
        assert_eq!(typable("a\r\nb\nc"), ("a\nb\nc".into(), 0));
        assert_eq!(typable("x\u{1f600}y\u{7}"), ("xy".into(), 2));
        assert_eq!(typable("\u{e9} ok"), ("\u{e9} ok".into(), 0));
    }

    #[test]
    fn every_kind_of_line_break_is_one_return_and_one_count() {
        // A bare CR used to press Return without being counted.
        assert_eq!(typable("A\rB"), ("A\nB".into(), 0));
        assert_eq!(typable("a\u{b}b\u{c}c"), ("a\nb\nc".into(), 0));
        assert_eq!(typable("a\u{2028}b\u{2029}c"), ("a\nb\nc".into(), 0));
        assert_eq!(typable("a\r\r\nb"), ("a\n\nb".into(), 0));
        let (typed, _) = typable("x\r\ny\rz");
        assert_eq!(typed.matches('\n').count(), 2);
        assert_eq!(normalize_breaks("\r\n"), "\n");
    }

    #[test]
    fn a_password_with_a_tab_or_a_break_is_refused_whole() {
        assert!(check_password("ab1!").is_ok());
        for password in ["ab\tc", "ab\nc", "ab\rc", "ab\u{2028}c"] {
            assert!(check_password(password).is_err(), "{password:?}");
        }
    }

    #[test]
    fn a_password_with_a_character_the_mac_cannot_type_is_refused_whole() {
        for password in ["ab\u{7}c", "ab\u{1f600}c", "ab\u{85}c", "ab\u{7f}c"] {
            assert!(check_password(password).is_err(), "{password:?}");
        }
        assert!(check_password("p\u{e9}ss w0rd").is_ok());
    }

    #[test]
    fn a_pinch_is_begun_changed_and_ended_once() {
        let mut hands = Hands::default();
        let at = (10, 20);
        let mut phases = Vec::new();
        for (by, ended) in [(0.1, false), (0.2, false), (0.0, true)] {
            let wire = hands.handle(Input::Pinch { by, ended, at }, &cipher());
            assert_eq!(wire.len(), 1);
            phases.push(u64::from_be_bytes(wire[0][20..28].try_into().unwrap()));
        }
        assert_eq!(phases, [1, 2, 4]);
        // A pinch that ends without a start sends nothing.
        assert!(
            hands
                .handle(
                    Input::Pinch {
                        by: 0.0,
                        ended: true,
                        at
                    },
                    &cipher()
                )
                .is_empty()
        );
    }

    #[test]
    fn release_all_ends_a_pinch_that_is_still_going() {
        let mut hands = Hands::default();
        hands.handle(
            Input::Pinch {
                by: 0.1,
                ended: false,
                at: (1, 2),
            },
            &cipher(),
        );
        let wire = hands.handle(Input::ReleaseAll, &cipher());
        assert_eq!(u64::from_be_bytes(wire[0][20..28].try_into().unwrap()), 4);
        assert!(hands.handle(Input::ReleaseAll, &cipher()).is_empty());
    }

    #[test]
    fn characters_the_mac_cannot_take_are_left_out() {
        // Emoji are above U+FFFF, which the Mac cannot take by a key event.
        assert_eq!(character('\u{1f600}'), None);
        assert_eq!(character('\u{1}'), None);
        assert_eq!(character('a'), Some(u32::from('a')));
    }
}
