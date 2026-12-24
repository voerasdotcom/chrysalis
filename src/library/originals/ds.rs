//! DS games. The first 0x800 bytes of their program are scrambled on a cartridge ("secure area", described in GBATEK).
//! Dumps have it unscrambled, but Virtual Console packages may not. melonDS cannot start those without a BIOS from a real DS.
//! Chrysalis does not contain the key. It looks for it in the user's own files, and otherwise leaves the game to DeSmuME.
use super::{MAX, be32, has, le32, read, save, sections};
use crate::{config::Config, library::{archive, wiiu::Title}, scrape::unaccent};
use anyhow::{Context, Result, bail};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// End of the file name of a ROM that is still scrambled.
pub const SCRAMBLED: &str = " (DeSmuME).nds";
/// First 8 bytes of the area, unscrambled, and what dumps have instead.
const ID: &[u8] = b"encryObj";
const DUMPED: [u8; 8] = [0xFF, 0xDE, 0xFF, 0xE7, 0xFF, 0xDE, 0xFF, 0xE7];
const AREA: usize = 0x800;

pub fn convert(t: &Title, cfg: &Config, dir: &Path, name: &str, say: &dyn Fn(String)) -> Result<PathBuf> {
    // Some melonDS versions cannot open other letters from the command line.
    let plain: String = name.chars().map(|c| { let l = unaccent(c.to_lowercase().next().unwrap_or(c)); if c.is_uppercase() { l.to_ascii_uppercase() } else if l.is_ascii() { l } else { ' ' } })
        .filter(char::is_ascii).collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let plain = if plain.is_empty() { "game" } else { &plain };
    let (good, scrambled) = (dir.join(format!("{plain}.nds")), dir.join(format!("{plain}{SCRAMBLED}")));
    if scrambled.is_file() { return Ok(scrambled) }
    if good.is_file() && !is_scrambled(&head(&good)?) { return Ok(good) }
    say(format!("Converting {}", t.name));
    let zip = fs::read_dir(t.dir.join("content"))?.flatten().map(|e| e.path().join("rom.zip")).find(|p| p.is_file()).context("no ROM inside")?;
    let mut rom = rom(&zip)?;
    if unscramble(&mut rom, || keys(t, cfg, &zip)) { save(&good, &rom)?; return Ok(good) }
    // Version 0.4.0 used the other name.
    if good.is_file() { fs::rename(&good, &scrambled)? } else { save(&scrambled, &rom)? }
    Ok(scrambled)
}

fn head(p: &Path) -> Result<Vec<u8>> {
    let mut b = vec![];
    fs::File::open(p)?.take(0x8000 + 8).read_to_end(&mut b)?;
    Ok(b)
}

fn rom(zip: &Path) -> Result<Vec<u8>> {
    let mut z = archive::open_zip(zip)?;
    for i in 0..z.len() {
        let mut rom = vec![];
        z.by_index(i)?.take(MAX).read_to_end(&mut rom)?;
        if !has(&rom, 0xC0, &[0x24, 0xFF, 0xAE, 0x51]) || rom.len() < 0x4000 { continue }
        // Empty in dumps, since a cartridge does not give this part out.
        rom[0x1000..0x4000].fill(0);
        return Ok(rom);
    }
    bail!("no DS ROM inside")
}

/// Where the area is, if this ROM has one.
fn area(rom: &[u8]) -> Option<usize> { le32(rom, 0x20).map(|v| v as usize).filter(|a| (0x4000..0x8000).contains(a)) }
fn is_scrambled(rom: &[u8]) -> bool { area(rom).is_some_and(|a| !has(rom, a, &DUMPED)) }

/// Files that may hold the key: the emulator inside the package, what lies next to the ROM, and a BIOS the user gave to melonDS.
fn keys(t: &Title, cfg: &Config, zip: &Path) -> Vec<Key> {
    let mut data = read(&t.rpx).and_then(|b| sections(&b)).unwrap_or_default();
    let beside = zip.parent().and_then(|d| fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p != zip);
    let bios = cfg.emulators.get("melonds").map(|e| e.with_file_name("bios7.bin"));
    data.extend(beside.chain(bios).filter(|p| p.metadata().is_ok_and(|m| m.is_file() && m.len() < 32 << 20)).filter_map(|p| read(&p).ok()));
    data.iter().flat_map(|b| find_keys(b)).collect()
}

/// False if none of `keys` fits.
fn unscramble(rom: &mut [u8], keys: impl FnOnce() -> Vec<Key>) -> bool {
    let Some(at) = area(rom).filter(|_| is_scrambled(rom)) else { return true };
    let (Some(code), Some(size)) = (le32(rom, 0x0C), rom.len().checked_sub(at)) else { return false };
    if size < AREA { return false }
    if !has(rom, at, ID) {
        let Some(open) = keys().iter().find_map(|k| k.open(code, &rom[at..at + AREA])) else { return false };
        rom[at..at + AREA].copy_from_slice(&open);
    }
    rom[at..at + 8].copy_from_slice(&DUMPED);
    true
}

/// Table of the Blowfish cipher: 18 numbers for the rounds, then four boxes of 256.
#[derive(Clone)]
struct Key(Vec<u32>);
const WORDS: usize = 18 + 4 * 256;
/// The table starts with this. Only used to find it.
const FIRST: u32 = 0x5F20_D599;

fn find_keys(b: &[u8]) -> Vec<Key> {
    let table = |at: usize, word: fn(&[u8], usize) -> Option<u32>| (0..WORDS).map(|i| word(b, at + i * 4)).collect::<Option<Vec<_>>>().map(Key);
    (0..b.len().saturating_sub(3)).step_by(4).filter_map(|at| match be32(b, at)? {
        FIRST => table(at, be32),
        w if w.swap_bytes() == FIRST => table(at, le32),
        _ => None,
    }).collect()
}

impl Key {
    /// Unscrambling is scrambling with the round numbers in reverse.
    fn crypt(&self, [mut y, mut x]: [u32; 2], back: bool) -> [u32; 2] {
        let k = &self.0;
        let round = |i: usize| k[if back { 17 - i } else { i }];
        for i in 0..16 {
            let z = round(i) ^ x;
            let [a, b, c, d] = z.to_be_bytes().map(usize::from);
            x = (k[18 + a].wrapping_add(k[274 + b]) ^ k[530 + c]).wrapping_add(k[786 + d]) ^ y;
            y = z;
        }
        [x ^ round(16), y ^ round(17)]
    }

    /// Mixes the game's code into the table.
    fn mix(&mut self, code: &mut [u32; 3]) {
        [code[1], code[2]] = self.crypt([code[1], code[2]], false);
        [code[0], code[1]] = self.crypt([code[0], code[1]], false);
        for i in 0..18 { self.0[i] ^= code[i % 2].swap_bytes() }
        let mut v = [0; 2];
        for i in (0..WORDS).step_by(2) { v = self.crypt(v, false); (self.0[i], self.0[i + 1]) = (v[1], v[0]) }
    }

    /// Tables for the first 8 bytes, and for all of it.
    fn levels(&self, code: u32) -> (Key, Key) {
        let (mut two, mut code) = (self.clone(), [code, code >> 1, code << 1]);
        two.mix(&mut code);
        two.mix(&mut code);
        let mut three = two.clone();
        code[1] <<= 1;
        code[2] >>= 1;
        three.mix(&mut code);
        (two, three)
    }

    fn open(&self, code: u32, area: &[u8]) -> Option<Vec<u8>> {
        let (two, three) = self.levels(code);
        let mut words: Vec<[u32; 2]> = area.chunks_exact(8).map(|c| [le32(c, 0).unwrap_or(0), le32(c, 4).unwrap_or(0)]).collect();
        *words.first_mut()? = two.crypt(words[0], true);
        let out: Vec<u8> = words.into_iter().flat_map(|w| three.crypt(w, true)).flat_map(u32::to_le_bytes).collect();
        out.starts_with(ID).then_some(out)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use super::super::tests::noise;
    use md5::{Digest, Md5};

    pub fn table() -> Vec<u8> { let mut b = noise(WORDS * 4); b[..4].copy_from_slice(&FIRST.to_le_bytes()); b }

    /// A game as a dump has it, and scrambled with `table()`.
    pub fn game() -> (Vec<u8>, Vec<u8>) {
        let mut rom = noise(0x9000);
        rom[0x0C..0x10].copy_from_slice(b"ATES");
        rom[0x20..0x24].copy_from_slice(&0x4000u32.to_le_bytes());
        rom[0xC0..0xC4].copy_from_slice(&[0x24, 0xFF, 0xAE, 0x51]);
        rom[0x1000..0x4000].fill(0);
        rom[0x4000..0x4800].copy_from_slice(&noise(AREA));
        let mut scrambled = rom.clone();
        rom[0x4000..0x4008].copy_from_slice(&DUMPED);
        scrambled[0x4000..0x4008].copy_from_slice(ID);
        let (two, three) = find_keys(&table())[0].levels(u32::from_le_bytes(*b"ATES"));
        let mut words: Vec<[u32; 2]> = scrambled[0x4000..0x4800].chunks_exact(8).map(|c| three.crypt([le32(c, 0).unwrap(), le32(c, 4).unwrap()], false)).collect();
        words[0] = two.crypt(words[0], false);
        scrambled[0x4000..0x4800].copy_from_slice(&words.into_iter().flatten().flat_map(u32::to_le_bytes).collect::<Vec<_>>());
        (rom, scrambled)
    }

    #[test]
    fn unscrambles_with_the_right_key_only() {
        let (rom, scrambled) = game();
        // From a separate program written after ndstool's description.
        assert_eq!(Md5::digest(&scrambled[0x4000..0x4800]).iter().map(|b| format!("{b:02x}")).collect::<String>(), "2079595d0c97c181dcc3009ac1012cb7");
        let big: Vec<u8> = table().chunks(4).flat_map(|c| [c[3], c[2], c[1], c[0]]).collect();
        for t in [table(), big] {
            let mut r = scrambled.clone();
            assert!(unscramble(&mut r, || find_keys(&[vec![1; 12], t].concat())) && r == rom);
        }
        let mut other = table();
        other[8] ^= 1;
        let mut r = scrambled.clone();
        assert!(!unscramble(&mut r, || find_keys(&other)) && r == scrambled);
        let mut r = rom.clone();
        assert!(unscramble(&mut r, || panic!("needs no key")) && r == rom);
        r[0x4000..0x4008].copy_from_slice(ID);
        assert!(unscramble(&mut r, Vec::new) && r == rom);
        for cut in [0, 0x10, 0x22, 0x4000, 0x4100] { unscramble(&mut scrambled[..cut].to_vec(), Vec::new); }
    }
}
