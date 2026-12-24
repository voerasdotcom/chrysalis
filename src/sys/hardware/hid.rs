//! ROG Ally controller over HID: stick lighting and controller mode.
//! Sources: "G-Helper" is app/USB/Aura.cs, app/USB/AsusHid.cs and app/Ally/AllyControl.cs. "HC" is Handheld Companion's
//! Devices/ASUS/ROGAlly.cs. "ally driver" is the out-of-tree Linux hid-asus-ally.{c,h}; mainline has only hid-asus.c.
use super::{Led, LedMode, Model, PadMode};
use anyhow::{Result, bail};

pub const AURA: u8 = 0x5D; // kernel hid-asus.c FEATURE_KBD_LED_REPORT_ID1, G-Helper AURA_ID
pub const INPUT: u8 = 0x5A; // kernel hid-asus.c FEATURE_KBD_REPORT_ID, G-Helper INPUT_ID

/// kernel hid-ids.h ROG_NKEY_ALLY and ROG_NKEY_ALLY_X. The Xbox models use the Ally X controller (hhd rog_ally/base.py).
pub fn product_id(model: Model) -> Option<u16> {
    match model {
        Model::RogAlly => Some(0x1ABE),
        Model::RogAllyX | Model::XboxAlly | Model::XboxAllyX => Some(0x1B4C),
        _ => None,
    }
}

pub trait Pipe {
    fn feature(&self, report: &[u8]) -> Result<()>;
    fn output(&self, report: &[u8]) -> Result<()>;
    fn get_feature(&self, id: u8) -> Result<Vec<u8>>;
}

/// Unlocks the vendor reports. kernel asus_kbd_init, G-Helper InitInput and AuraProbe.
fn hello(id: u8) -> Vec<u8> { [&[id][..], b"ASUS Tech.Inc.\0"].concat() }

fn led_message(led: Led) -> [u8; 17] {
    let [_, r, g, b] = led.rgb.to_be_bytes();
    let (mode, [r, g, b]) = match led.mode {
        LedMode::Off => (0, [0; 3]), // animated modes ignore brightness 0, so also set static black (hhd rog_ally/hid.py)
        LedMode::Static => (0, [r, g, b]),
        LedMode::Breathing => (1, [r, g, b]),
        LedMode::ColorCycle => (2, [r, g, b]),
        // HC, hhd and asusctl aura_support.ron use 3 on the Ally. G-Helper does not offer this mode there.
        LedMode::Rainbow => (3, [r, g, b]),
    };
    let mut m = [0; 17];
    // Zone 0 is all zones. 0xEB is the normal speed in G-Helper and hhd; HC labels it slow.
    m[..8].copy_from_slice(&[AURA, 0xB3, 0, mode, r, g, b, 0xEB]);
    m[9] = u8::from(mode == 1); // G-Helper and HC AuraMessage; the second breathing colour stays black
    m
}

pub fn set_led(pipe: &dyn Pipe, led: Led) -> Result<()> {
    if led.brightness > 3 { bail!("Light brightness must be 0 to 3"); }
    let level = if led.mode == LedMode::Off { 0 } else { led.brightness };
    pipe.feature(&hello(AURA))?;
    pipe.output(&led_message(led))?;
    pipe.output(&[AURA, 0xB5, 0, 0, 0])?; // G-Helper MESSAGE_SET
    pipe.output(&[AURA, 0xB4])?; // G-Helper MESSAGE_APPLY; HC and the ally driver send these two the other way round
    // G-Helper DirectBrightness and HC SetLedBrightness; mainline hid-asus.c sends the same bytes on report 0x5A
    pipe.feature(&[AURA, 0xBA, 0xC5, 0xC4, level])
}

/// Key code groups. ally driver btn_mapping, G-Helper DecodeBinding.
#[derive(Clone, Copy)]
enum Key { Empty, Pad(u8), Keyboard(u8), Mouse(u8), Combo(&'static [u8]), Media(u8) }
use Key::*;

impl Key {
    fn bytes(self) -> [u8; 11] {
        let mut b = [0; 11];
        match self {
            Empty => {}
            Pad(c) => (b[0], b[1]) = (1, c),
            Keyboard(c) => (b[0], b[2]) = (2, c),
            Mouse(c) => (b[0], b[4]) = (3, c),
            Combo(keys) => {
                (b[0], b[5]) = (4, keys.len() as u8);
                for (slot, key) in b[6..].iter_mut().zip(keys) { *slot = *key; }
            }
            Media(c) => (b[0], b[3]) = (5, c),
        }
        b
    }
}

/// Button pair, then each button's gamepad key, desktop key and the key it sends while a back button is held.
type Row = (u8, [Key; 3], [Key; 3]);
/// Pair 8, the back buttons, is left alone: other tools remap it.
/// Gamepad and held keys: HC's *Default buffers and the ally driver's XPAD_DEF blocks. Desktop keys: G-Helper BindZone only.
/// Desktop left arrow is 0x9A in G-Helper; the ally driver has 0x91 there, which both also use for Pause.
const ROWS: [Row; 8] = [
    (1, [Pad(0x09), Keyboard(0x98), Media(0x19)], [Pad(0x0A), Keyboard(0x99), Combo(&[0x8C, 0x88, 0x76])]), // D-pad up, down
    (2, [Pad(0x0B), Keyboard(0x9A), Combo(&[0x82, 0x23])], [Pad(0x0C), Keyboard(0x9B), Combo(&[0x82, 0x0D])]), // D-pad left, right
    (3, [Pad(0x07), Keyboard(0x88), Empty], [Pad(0x08), Mouse(1), Empty]), // stick clicks: Shift, left click
    (4, [Pad(0x05), Keyboard(0x0D), Empty], [Pad(0x06), Mouse(1), Empty]), // bumpers: Tab, left click
    (5, [Pad(0x01), Keyboard(0x5A), Media(0x16)], [Pad(0x02), Keyboard(0x76), Combo(&[0x82, 0x31])]), // A, B: Enter, Esc
    (6, [Pad(0x03), Keyboard(0x97), Combo(&[0x82, 0x4D])], [Pad(0x04), Keyboard(0x96), Media(0x1E)]), // X, Y: Page Down, Page Up
    (7, [Pad(0x11), Pad(0x11), Empty], [Pad(0x12), Pad(0x12), Empty]), // View, Menu
    (9, [Pad(0x0D), Combo(&[0x88, 0x0D]), Empty], [Pad(0x0E), Mouse(2), Empty]), // triggers: Shift+Tab, right click
];

fn mapping((pair, left, right): Row, desktop: bool) -> Vec<u8> {
    let main = |k: [Key; 3]| if desktop { k[1] } else { k[0] };
    let mut b = vec![INPUT, 0xD1, 0x02, pair, 0x2C];
    for key in [main(left), left[2], main(right), right[2]] { b.extend(key.bytes()); }
    b
}

/// The ally driver asks this before every write. It also carries on when the controller never says yes.
fn wait_ready(pipe: &dyn Pipe) {
    for _ in 0..3 {
        let asked = pipe.feature(&[INPUT, 0xD1, 0x0A, 0x01]);
        if asked.is_ok() && pipe.get_feature(INPUT).is_ok_and(|r| r.get(2) == Some(&0x0A)) { return; }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

pub fn set_pad_mode(pipe: &dyn Pipe, mode: PadMode) -> Result<()> {
    // G-Helper ControllerMode, HC modeGame and modeMouse, ally driver xpad_mode
    let (code, desktop) = match mode {
        PadMode::Gamepad => (1, false),
        PadMode::Desktop => (3, true),
        // The controller has no automatic mode: G-Helper's Auto polls the GPU and sends one of the two above.
        PadMode::Auto => bail!("The controller cannot switch by itself. Choose Gamepad or Desktop"),
    };
    pipe.feature(&hello(INPUT))?;
    wait_ready(pipe);
    pipe.feature(&[INPUT, 0xD1, 0x01, 0x01, code])?;
    for row in ROWS {
        wait_ready(pipe);
        pipe.feature(&mapping(row, desktop))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Log(RefCell<Vec<(char, Vec<u8>)>>);
    impl Pipe for Log {
        fn feature(&self, r: &[u8]) -> Result<()> { self.0.borrow_mut().push(('f', r.to_vec())); Ok(()) }
        fn output(&self, r: &[u8]) -> Result<()> { self.0.borrow_mut().push(('o', r.to_vec())); Ok(()) }
        fn get_feature(&self, _: u8) -> Result<Vec<u8>> { Ok(vec![INPUT, 0xD1, 0x0A, 1]) }
    }

    fn led(mode: LedMode) -> Led { Led { mode, rgb: 0x11_22_33, brightness: 2 } }

    #[test]
    fn led_encoding() {
        assert_eq!(led_message(led(LedMode::Static))[..10], [0x5D, 0xB3, 0, 0, 0x11, 0x22, 0x33, 0xEB, 0, 0]);
        assert_eq!(led_message(led(LedMode::Breathing))[3..10], [1, 0x11, 0x22, 0x33, 0xEB, 0, 1]);
        assert_eq!(led_message(led(LedMode::ColorCycle))[3], 2);
        assert_eq!(led_message(led(LedMode::Rainbow))[3], 3);
        assert_eq!(led_message(led(LedMode::Off))[3..7], [0, 0, 0, 0]);
    }

    #[test]
    fn led_sequence() {
        let log = Log::default();
        set_led(&log, led(LedMode::Static)).unwrap();
        let sent = log.0.borrow();
        assert_eq!(sent.first().unwrap().1, b"\x5DASUS Tech.Inc.\0");
        assert_eq!(sent.last().unwrap(), &('f', vec![0x5D, 0xBA, 0xC5, 0xC4, 2]));
        assert!(sent.iter().all(|(_, r)| r[0] == AURA));
        let off = Log::default();
        set_led(&off, led(LedMode::Off)).unwrap();
        assert_eq!(off.0.borrow().last().unwrap().1[4], 0);
        let bad = Log::default();
        assert!(set_led(&bad, Led { brightness: 4, ..led(LedMode::Static) }).is_err());
        assert!(bad.0.borrow().is_empty());
    }

    #[test]
    fn mapping_encoding() {
        let up_down = mapping(ROWS[0], false);
        assert_eq!(up_down.len(), 49);
        assert_eq!(up_down[..7], [0x5A, 0xD1, 2, 1, 0x2C, 1, 9]);
        assert_eq!(up_down[16..20], [5, 0, 0, 0x19]);
        assert_eq!(up_down[27..29], [1, 0x0A]);
        assert_eq!(up_down[38..47], [4, 0, 0, 0, 0, 3, 0x8C, 0x88, 0x76]);
        let triggers = mapping(ROWS[7], true);
        assert_eq!(triggers[5..13], [4, 0, 0, 0, 0, 2, 0x88, 0x0D]);
        assert_eq!(triggers[27..32], [3, 0, 0, 0, 2]);
        assert!(ROWS.iter().all(|r| r.0 != 8));
    }

    #[test]
    fn pad_modes() {
        let log = Log::default();
        set_pad_mode(&log, PadMode::Desktop).unwrap();
        assert!(log.0.borrow().contains(&('f', vec![0x5A, 0xD1, 1, 1, 3])));
        assert_eq!(log.0.borrow().iter().filter(|(_, r)| r[..3] == [0x5A, 0xD1, 2]).count(), 8);
        let auto = Log::default();
        assert!(set_pad_mode(&auto, PadMode::Auto).is_err());
        assert!(auto.0.borrow().is_empty());
    }

    #[test]
    fn only_the_ally_has_a_product_id() {
        assert_eq!(product_id(Model::RogAlly), Some(0x1ABE));
        assert_eq!(product_id(Model::RogAllyX), Some(0x1B4C));
        assert!([Model::LegionGo, Model::MsiClaw, Model::Unknown].iter().all(|m| product_id(*m).is_none()));
    }
}
