//! Takes the original ROM out of an unpacked Virtual Console game, so that an ordinary emulator can play it.
//! The package itself is only read. Games that no ordinary emulator could play from it are refused with the reason.
use super::{watched, wiiu::{self, Title}};
use crate::{config::Config, library::platforms::Platform, model::{Found, Source}};
use anyhow::{Context, Result, bail, ensure};
use md5::{Digest, Md5};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

mod ds;

const MAX: u64 = 512 << 20;

fn be32(b: &[u8], at: usize) -> Option<u32> { Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?)) }
fn le32(b: &[u8], at: usize) -> Option<u32> { be32(b, at).map(u32::swap_bytes) }
fn has(b: &[u8], at: usize, what: &[u8]) -> bool { b.get(at..at + what.len()) == Some(what) }
fn inflate(b: &[u8]) -> Result<Vec<u8>> {
    let mut out = vec![];
    flate2::read::ZlibDecoder::new(b).take(MAX).read_to_end(&mut out).context("its data is damaged")?;
    Ok(out)
}
fn read(p: &Path) -> Result<Vec<u8>> {
    let mut out = vec![];
    fs::File::open(p).with_context(|| format!("open {}", p.display()))?.take(MAX).read_to_end(&mut out)?;
    Ok(out)
}

fn extension(system: &str) -> Option<&'static str> {
    Some(match system { "nes" => "nes", "snes" => "sfc", "n64" => "z64", "nds" => "nds", "gba" => "gba", "tg16" => "pce", _ => return None })
}

/// Points Virtual Console games in `found` at their original ROM below `dir`, making it if needed. Returns what could not be converted.
pub fn apply(found: &mut [Found], platforms: &[Platform], cfg: &Config, dir: &Path, say: &dyn Fn(String)) -> Vec<String> {
    let mut errors = vec![];
    for f in found.iter_mut().filter(|f| f.source == Source::Rom && f.source_key.ends_with(".rpx") && extension(&f.platform).is_some()) {
        let Some((t, p)) = wiiu::of(Path::new(&f.source_key)).zip(watched::by_folder(platforms, &f.platform)) else { continue };
        match convert(&t, cfg, dir, say) {
            Ok(rom) => f.launch = watched::rom(&rom, String::new(), &players(p, &rom), cfg).launch,
            Err(e) => { log::warn!("{} stays a Wii U package: {e:#}", f.title); errors.push(format!("{}: {e}", f.title)) }
        }
    }
    errors
}

/// Files are never deleted or replaced: some emulators keep saves next to them.
fn convert(t: &Title, cfg: &Config, dir: &Path, say: &dyn Fn(String)) -> Result<PathBuf> {
    let ext = extension(t.system).context("not a Virtual Console game")?;
    let own = if t.id.is_empty() { t.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { t.id.clone() };
    let name = super::downloads::folder_name(&t.name);
    if t.system == "nds" { return ds::convert(t, cfg, &dir.join("nds").join(super::downloads::folder_name(&own)), &name, say) }
    let to = dir.join(t.system).join(super::downloads::folder_name(&own)).join(format!("{}.{ext}", if name.is_empty() { "game" } else { &name }));
    if to.is_file() { return Ok(to) }
    say(format!("Converting {}", t.name));
    let content = t.dir.join("content");
    let rom = match t.system {
        "nes" => sections(&read(&t.rpx)?)?.iter().find_map(|s| nes(s)).context("no NES cartridge inside. Famicom Disk games need Cemu")?,
        "snes" => sections(&read(&t.rpx)?)?.iter().find_map(|s| snes(s)).context("no SNES cartridge inside")??,
        "n64" => n64(&content.join("rom"))?,
        "gba" => gba(&content)?,
        _ => tg16(&read(&content.join("pceemu/pce.pkg"))?)?,
    };
    save(&to, &rom)?;
    Ok(to)
}

fn save(to: &Path, rom: &[u8]) -> Result<()> {
    fs::create_dir_all(to.parent().context("no folder")?)?;
    let part = to.with_extension("part");
    fs::write(&part, rom)?;
    Ok(fs::rename(&part, to)?)
}

/// `p` with only the players that can start `rom`.
pub fn players(p: &Platform, rom: &Path) -> Platform {
    let mut p = p.clone();
    if rom.to_string_lossy().ends_with(ds::SCRAMBLED) { p.players.retain(|x| x.args.iter().any(|a| a.contains("desmume"))) }
    p
}

/// Contents of a Wii U program (an ELF file with compressed sections).
fn sections(b: &[u8]) -> Result<Vec<Vec<u8>>> {
    let be16 = |at: usize| be32(b, at).map(|v| (v >> 16) as usize);
    let (Some(table), Some(size), Some(count), true) = (be32(b, 0x20), be16(0x2E), be16(0x30), b.starts_with(b"\x7FELF")) else { bail!("its program is not readable") };
    let mut out = vec![];
    for at in (0..count).map(|i| table as usize + i * size) {
        let (Some(flags), Some(from), Some(len)) = (be32(b, at + 8), be32(b, at + 16), be32(b, at + 20)) else { bail!("its program is damaged") };
        let Some(data) = b.get(from as usize..from as usize + len as usize).filter(|_| from != 0) else { continue };
        const ZLIB: u32 = 0x0800_0000;
        out.push(if flags & ZLIB == 0 { data.to_vec() } else { inflate(data.get(4..).unwrap_or_default())? });
    }
    Ok(out)
}

fn nes(s: &[u8]) -> Option<Vec<u8>> {
    (0..s.len()).step_by(16).find_map(|at| {
        let h = s.get(at..at + 16)?;
        if !h.starts_with(b"NES") || h[4] == 0 || h[8..] != [0; 8] { return None }
        let mut rom = s.get(at..at + 16 + usize::from(h[4]) * 0x4000 + usize::from(h[5]) * 0x2000)?.to_vec();
        rom[3] = 0x1A;
        Some(rom)
    })
}

/// Title block of a cartridge, found by its checksum and the inverted copy of it.
fn snes_header(rom: &[u8]) -> Option<&[u8]> {
    [0x7FC0, 0xFFC0].into_iter().filter_map(|at| rom.get(at..at + 32)).find(|h| h[28] ^ h[30] == 0xFF && h[29] ^ h[31] == 0xFF && (9..=13).contains(&h[23]))
}

/// The checksum counts a smaller second chip as often as it takes to fill up the first one's size.
fn snes_sum(rom: &[u8]) -> u16 {
    let sum = |b: &[u8]| b.iter().fold(0u16, |s, b| s.wrapping_add(u16::from(*b)));
    if rom.is_empty() { return 0 }
    let first = 1usize << rom.len().ilog2();
    let (a, b) = rom.split_at(first);
    sum(a).wrapping_add(sum(b).wrapping_mul((first / b.len().max(1)) as u16))
}

fn snes(s: &[u8]) -> Option<Result<Vec<u8>>> {
    // The product code ends the 0x30 bytes in front of the ROM.
    let at = (0x30..s.len()).step_by(16).find(|at| has(s, at - 12, b"WUP-J") && has(s, at - 4, &[0; 4]) && snes_header(&s[*at..]).is_some())?;
    let (start, data) = (at - 0x30, &s[at..]);
    let h = snes_header(data)?;
    // Cartridge type 4x: graphics are stored unpacked for this chip, and would have to be packed again.
    if h[22] >> 4 == 4 { return Some(Err(anyhow::anyhow!("it uses the S-DD1 chip"))) }
    let full = 0x400usize << h[23];
    let end = le32(s, start + 0x0C).map(|v| (v as usize).saturating_sub(0x30)).filter(|n| n % 0x8000 == 0 && (0x1_0000..=0x80_0000).contains(n));
    let mut first = None;
    for size in end.into_iter().chain([full, full / 4 * 3, full / 8 * 5]) {
        let Some((rom, rest)) = data.split_at_checked(size) else { continue };
        let rom = snes_sound(rom, rest);
        if snes_header(&rom).is_some_and(|h| snes_sum(&rom) == u16::from_le_bytes([h[30], h[31]])) { return Some(Ok(rom)) }
        first.get_or_insert(rom);
    }
    if first.is_some() { log::info!("a converted SNES game does not match its checksum") }
    first.map(Ok)
}

/// Nintendo moved the sound samples behind the ROM as plain PCM and left "PCMF", the position and two flags in each 9-byte block.
fn snes_sound(rom: &[u8], pcm: &[u8]) -> Vec<u8> {
    let mut out = rom.to_vec();
    let (mut at, mut last, mut history) = (0, 0usize, (0, 0));
    while at + 9 <= rom.len() {
        if !rom[at..].starts_with(b"PCMF") { at += 1; continue }
        let mut from = u32::from_le_bytes([rom[at + 4], rom[at + 5], rom[at + 6], 0]) as usize;
        if from % 16 != 0 || from < last { from = last + 16 }
        last = from;
        if let Some(b) = pcm.get(from * 2..from * 2 + 32) {
            let samples: [i32; 16] = std::array::from_fn(|i| i32::from(i16::from_be_bytes([b[i * 2], b[i * 2 + 1]])));
            let mut block = brr_encode(&samples, &mut history);
            block[0] |= rom[at + 7] & 3;
            out[at..at + 9].copy_from_slice(&block);
        }
        at += 9;
    }
    out
}

/// What the SNES sound chip makes of one 4-bit value. `old` holds the two samples before it, newest first.
fn brr_decode(nibble: i32, shift: i32, filter: i32, old: (i32, i32)) -> i32 {
    let mut s = if shift <= 12 { (nibble << shift) >> 1 } else { (nibble >> 3) << 11 };
    let (p1, p2) = (old.0, old.1 >> 1);
    match filter {
        1 => s += (p1 >> 1) + (-p1 >> 5),
        2 => s += p1 - p2 + (p2 >> 4) + ((p1 * -3) >> 6),
        3 => s += p1 - p2 + ((p1 * -13) >> 7) + ((p2 * 3) >> 4),
        _ => {}
    }
    i32::from((s.clamp(-0x8000, 0x7FFF) << 1) as i16)
}

/// The samples came out of that decoder, so some shift and filter give exactly them. Takes the closest otherwise.
fn brr_encode(samples: &[i32; 16], history: &mut (i32, i32)) -> [u8; 9] {
    let (mut best, mut out, mut after) = (i64::MAX, [0; 9], *history);
    for (shift, filter) in (0..=12).rev().flat_map(|s| (0..4).map(move |f| (s, f))) {
        let (mut old, mut error, mut block) = (*history, 0i64, [0; 9]);
        block[0] = (shift << 4 | filter << 2) as u8;
        for (i, want) in samples.iter().enumerate() {
            let (miss, nibble, got) = (-8..8).map(|n| { let got = brr_decode(n, shift, filter, old); (i64::from(got - want).pow(2), n, got) }).min().unwrap_or_default();
            error += miss;
            if error >= best { break }
            block[1 + i / 2] |= ((nibble & 15) as u8) << if i % 2 == 0 { 4 } else { 0 };
            old = (got, old.0);
        }
        if error < best { (best, out, after) = (error, block, old) }
        if best == 0 { break }
    }
    *history = after;
    out
}

fn n64(dir: &Path) -> Result<Vec<u8>> {
    let file = fs::read_dir(dir)?.flatten().filter(|e| e.path().is_file()).max_by_key(|e| e.metadata().map(|m| m.len()).unwrap_or(0)).context("no ROM inside")?;
    let rom = read(&file.path())?;
    ensure!([[0x80, 0x37, 0x12, 0x40], [0x37, 0x80, 0x40, 0x12], [0x40, 0x12, 0x37, 0x80]].iter().any(|m| rom.starts_with(m)), "its ROM is stored in an unknown way");
    Ok(rom)
}

fn tg16(b: &[u8]) -> Result<Vec<u8>> {
    let word = |at: usize| -> Option<(usize, usize, &str)> {
        let rest = b.get(at + 4..)?;
        let name = rest.split(|c| *c == 0).next()?;
        Some((le32(b, at)? as usize, at + 4 + name.len() + 1, std::str::from_utf8(name).ok()?))
    };
    let (len, from, _) = word(4).context("its package is damaged")?;
    let mut at = from + len;
    while let Some((len, from, name)) = word(at) {
        if name.to_lowercase().ends_with(".pce") { return Ok(b.get(from..from + len).context("its package is damaged")?.to_vec()) }
        at = from + len;
    }
    bail!("it is a CD game")
}

/// GBA games are in an archive by M2: an index (`alldata.psb.m`) and the files (`alldata.bin`), scrambled with a key made from each file's name.
fn gba(content: &Path) -> Result<Vec<u8>> {
    let index = unscramble(&read(&content.join("alldata.psb.m"))?, "alldata.psb.m")?;
    let (name, from, len) = psb_files(&index).context("its index is damaged")?.into_iter().find(|f| f.0.contains("system/roms/")).context("no ROM inside")?;
    let all = read(&content.join("alldata.bin"))?;
    let rom = all.get(from..from.saturating_add(len)).context("its data is damaged")?;
    let rom = unscramble(rom, &name.rsplit('/').next().unwrap_or_default().to_lowercase())?;
    ensure!(has(&rom, 4, &[0x24, 0xFF, 0xAE, 0x51]), "no GBA ROM inside");
    Ok(rom)
}

fn scramble(b: &mut [u8], name: &str) {
    let hash = Md5::new().chain_update(b"MX8wgGEJ2+M47").chain_update(name).finalize();
    let seed: Vec<u32> = hash.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let key: Vec<u8> = twister(&seed, 20).into_iter().flat_map(u32::to_le_bytes).collect();
    for (b, k) in b.iter_mut().zip(key.iter().cycle()) { *b ^= k }
}

fn unscramble(b: &[u8], name: &str) -> Result<Vec<u8>> {
    ensure!(b.starts_with(b"mdf\0") && b.len() > 8, "its data is stored in an unknown way");
    let mut data = b[8..].to_vec();
    scramble(&mut data, name);
    inflate(&data)
}

/// First `n` numbers of the MT19937 generator, seeded with an array. `n` is at most 227.
fn twister(seed: &[u32], n: usize) -> Vec<u32> {
    let mut m = vec![19_650_218u32];
    for i in 1..624u32 { let p = m[i as usize - 1]; m.push((p ^ p >> 30).wrapping_mul(1_812_433_253).wrapping_add(i)) }
    let mut i = 1;
    let mut mix = |f: &dyn Fn(u32, u32, usize) -> u32| { m[i] = f(m[i], m[i - 1] ^ m[i - 1] >> 30, i); i += 1; if i == 624 { m[0] = m[623]; i = 1 } };
    for k in 0..624 { let j = k % seed.len(); mix(&|old, p, _| (old ^ p.wrapping_mul(1_664_525)).wrapping_add(seed[j]).wrapping_add(j as u32)) }
    for _ in 0..623 { mix(&|old, p, i| (old ^ p.wrapping_mul(1_566_083_941)).wrapping_sub(i as u32)) }
    m[0] = 0x8000_0000;
    (0..n.min(227)).map(|k| {
        let y = m[k] & 0x8000_0000 | m[k + 1] & 0x7FFF_FFFF;
        let mut y = m[k + 397] ^ y >> 1 ^ if y & 1 == 1 { 0x9908_B0DF } else { 0 };
        y ^= y >> 11;
        y ^= y << 7 & 0x9D2C_5680;
        y ^= y << 15 & 0xEFC6_0000;
        y ^ y >> 18
    }).collect()
}

struct Psb<'a> { b: &'a [u8], at: usize }
impl Psb<'_> {
    fn number(&mut self, bytes: usize) -> Option<usize> {
        let v = self.b.get(self.at..self.at.checked_add(bytes)?)?.iter().rev().fold(0usize, |v, b| v << 8 | usize::from(*b));
        self.at += bytes;
        Some(v)
    }
    /// Sizes are stored as 12 + the number of bytes.
    fn list(&mut self) -> Option<Vec<usize>> {
        let size = |n: usize| n.checked_sub(12).filter(|n| *n <= 4);
        let bytes = size(self.number(1)?)?;
        let count = self.number(bytes)?;
        let bytes = size(self.number(1)?)?;
        if count > self.b.len() { return None }
        (0..count).map(|_| self.number(bytes)).collect()
    }
    fn expect(&mut self, kind: usize) -> Option<()> { (self.number(1)? == kind).then_some(()) }
    /// Name numbers and value positions of an object.
    fn object(&mut self) -> Option<Vec<(usize, usize)>> {
        self.expect(0x21)?;
        let (names, places) = (self.list()?, self.list()?);
        Some(names.into_iter().zip(places.into_iter().map(|p| p + self.at)).collect())
    }
}

/// (name, position, length) of every file in the index.
fn psb_files(b: &[u8]) -> Option<Vec<(String, usize, usize)>> {
    if !b.starts_with(b"PSB\0") { return None }
    let mut r = Psb { b, at: le32(b, 12)? as usize };
    // Names are a tree of letters, read from the last one back to the root.
    let (offsets, parents, starts) = (r.list()?, r.list()?, r.list()?);
    let name = |i: usize| -> Option<String> {
        let (mut node, mut s) = (*parents.get(*starts.get(i)?)?, vec![]);
        while node != 0 {
            if s.len() > 1024 { return None }
            let parent = *parents.get(node)?;
            s.push(u8::try_from(node.checked_sub(*offsets.get(parent)?)?).ok()?);
            node = parent;
        }
        s.reverse();
        String::from_utf8(s).ok()
    };
    r.at = le32(b, 36)? as usize;
    r.at = r.object()?.into_iter().find(|(n, _)| name(*n).as_deref() == Some("file_info"))?.1;
    r.object()?.into_iter().map(|(n, at)| {
        r.at = at;
        r.expect(0x20)?;
        let places = r.list()?;
        let base = r.at;
        let mut value = |i: usize| -> Option<usize> { r.at = base + places.get(i)?; let kind = r.number(1)?; r.number(kind.checked_sub(4).filter(|n| *n <= 4)?) };
        Some((name(n)?, value(0)?, value(1)?))
    }).collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::Write;

    fn deflate(b: &[u8]) -> Vec<u8> { let mut e = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::fast()); e.write_all(b).unwrap(); e.finish().unwrap() }
    pub fn noise(len: usize) -> Vec<u8> { let mut x = 1u32; (0..len).map(|_| { x = x.wrapping_mul(1_103_515_245).wrapping_add(12345); (x >> 16) as u8 }).collect() }

    /// A program with one compressed section.
    fn rpx(section: &[u8]) -> Vec<u8> {
        let mut data = (section.len() as u32).to_be_bytes().to_vec();
        data.extend(deflate(section));
        let mut b = vec![0; 0x40 + 40];
        b[..4].copy_from_slice(b"\x7FELF");
        b[0x20..0x24].copy_from_slice(&0x40u32.to_be_bytes());
        b[0x2E..0x32].copy_from_slice(&[0, 40, 0, 1]);
        for (at, v) in [(8, 0x0800_0000u32), (16, 0x68), (20, data.len() as u32)] { b[0x40 + at..0x44 + at].copy_from_slice(&v.to_be_bytes()) }
        b.extend(data);
        b
    }

    /// A 1 MB cartridge with two sound blocks, and the same as Nintendo stores it.
    fn snes_game() -> (Vec<u8>, Vec<u8>) {
        let mut rom = noise(1 << 20);
        let blocks: [[u8; 9]; 2] = [[0x80, 0x17, 0x2F, 0x93, 0x5C, 0xE1, 0x7A, 0x04, 0xBD], [0x87, 0x31, 0x0F, 0x12, 0xE4, 0x2D, 0x1C, 0xF3, 0x21]];
        let (mut pcm, mut old) = (vec![], (0, 0));
        for (i, b) in blocks.iter().enumerate() {
            rom[0x20000 + i * 9..][..9].copy_from_slice(b);
            for n in b[1..].iter().flat_map(|b| [b >> 4, b & 15]) {
                let s = brr_decode(i32::from((n << 4) as i8 >> 4), i32::from(b[0] >> 4), i32::from(b[0] >> 2 & 3), old);
                old = (s, old.0);
                pcm.extend((s as i16).to_be_bytes());
            }
        }
        rom[0x7FC0..0x7FE0].copy_from_slice(b"TEST GAME            \x20\x00\x0A\x00\x01\x33\x00\xFF\xFF\x00\x00");
        let sum = snes_sum(&rom);
        rom[0x7FDC..0x7FDE].copy_from_slice(&(!sum).to_le_bytes());
        rom[0x7FDE..0x7FE0].copy_from_slice(&sum.to_le_bytes());
        let mut packed = vec![0; 0x70];
        packed[0x4C..0x50].copy_from_slice(&(0x30u32 + (1 << 20)).to_le_bytes());
        packed[0x64..0x6C].copy_from_slice(b"WUP-JTES");
        packed.extend(&rom);
        for (i, b) in blocks.iter().enumerate() { packed[0x70 + 0x20000 + i * 9..][..9].copy_from_slice(&[b'P', b'C', b'M', b'F', i as u8 * 16, 0, 0, b[0] & 3, 0]) }
        packed.extend(pcm);
        (rom, packed)
    }

    /// An M2 archive with two files.
    fn m2(rom: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mdf = |b: &[u8], name: &str| { let mut d = deflate(b); scramble(&mut d, name); [&b"mdf\0"[..], &(b.len() as u32).to_le_bytes(), &d].concat() };
        let list = |v: &[usize]| { let mut b = vec![14, v.len() as u8, (v.len() >> 8) as u8, 16]; for x in v { b.extend((*x as u32).to_le_bytes()) } b };
        let (mut offsets, mut parents, mut starts) = (vec![1usize], vec![0usize; 257], vec![]);
        for name in ["file_info", "config/a.txt", "system/roms/AGB-Test.GBA"] {
            let mut node = 0;
            for c in name.bytes().chain([0]) {
                offsets.resize(offsets.len().max(node + 1), 0);
                if node != 0 && offsets[node] == 0 { offsets[node] = parents.len(); parents.resize(parents.len() + 256, 0) }
                let child = offsets[node] + usize::from(c);
                parents[child] = node;
                node = child;
            }
            starts.push(node);
        }
        let (text, rom) = (mdf(b"hello", "a.txt"), mdf(rom, "agb-test.gba"));
        let entry = |at: usize, len: usize| { let mut e = vec![0x20]; e.extend(list(&[0, 5])); for v in [at, len] { e.push(8); e.extend((v as u32).to_le_bytes()) } e };
        let (a, b) = (entry(0, text.len()), entry(text.len(), rom.len()));
        let files = [&[0x21][..], &list(&[1, 2]), &list(&[0, a.len()]), &a, &b].concat();
        let mut psb = vec![0; 40];
        psb[..4].copy_from_slice(b"PSB\0");
        psb[12..16].copy_from_slice(&40u32.to_le_bytes());
        for l in [&offsets, &parents, &starts] { psb.extend(list(l)) }
        let at = psb.len() as u32;
        psb[36..40].copy_from_slice(&at.to_le_bytes());
        psb.extend([&[0x21][..], &list(&[0]), &list(&[0]), &files].concat());
        (mdf(&psb, "alldata.psb.m"), [text, rom].concat())
    }

    #[test]
    fn known_random_numbers() {
        assert_eq!(twister(&[0x123, 0x234, 0x345, 0x456], 5), [1_067_595_299, 955_945_823, 477_289_528, 4_107_218_783, 4_228_976_476]);
    }

    #[test]
    fn every_kind_gives_its_rom_back() {
        let t = tempfile::tempdir().unwrap();
        let put = |rel: &str, b: &[u8]| { let p = t.path().join("in").join(rel); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, b).unwrap() };
        let mut nes = noise(16 + 2 * 0x4000 + 0x2000);
        nes[..16].copy_from_slice(b"NES\x1A\x02\x01\x01\0\0\0\0\0\0\0\0\0");
        let mut stored = [vec![7; 0x20], nes.clone(), vec![9; 50]].concat();
        stored[0x23] = 0;
        put("NES/code/WUP-FTES.rpx", &rpx(&stored));
        let (snes, stored) = snes_game();
        put("SNES/code/WUP-JTES.rpx", &rpx(&stored));
        let mut n64 = noise(5000);
        n64[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        put("N64/content/rom/Utest.000", &n64);
        put("N64/content/config/Utest.000.ini", b"");
        let (nds, stored_nds) = ds::tests::game();
        for g in ["NDS", "Pokémon™ X"] {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
            z.start_file("WUP-N-DTES.srl", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(&stored_nds).unwrap();
            put(&format!("{g}/content/0010/rom.zip"), &z.finish().unwrap().into_inner());
        }
        put("NDS/content/0010/emulator.bin", &ds::tests::table());
        // What 0.4.0 made of them.
        for g in ["NDS/NDS", "Pokémon™ X/Pokemon X"] { put(&format!("../out/nds/{g}.nds"), &stored_nds) }
        let mut gba = noise(5000);
        gba[4..8].copy_from_slice(&[0x24, 0xFF, 0xAE, 0x51]);
        let (index, all) = m2(&gba);
        put("GBA/content/alldata.psb.m", &index);
        put("GBA/content/alldata.bin", &all);
        let pce = noise(3000);
        let entry = |name: &str, b: &[u8]| [&(b.len() as u32).to_le_bytes()[..], name.as_bytes(), &[0], b].concat();
        let pkg = |files: &[Vec<u8>]| [vec![0; 4], entry("pceconfig.bin", &[1; 160]), files.concat()].concat();
        put("TG16/content/pceemu/pce.pkg", &pkg(&[entry("a.txt", b"x"), entry("Game.PCE", &pce)]));
        put("CD/content/pceemu/pce.pkg", &pkg(&[entry("Game.hcd", b"x")]));
        for g in ["NES", "SNES"] { put(&format!("{g}/content/config.ini"), b"") }
        for g in ["N64", "NDS", "Pokémon™ X", "GBA", "TG16", "CD"] { put(&format!("{g}/code/main.rpx"), b"x") }

        let (all, _) = crate::library::platforms::load(Path::new("/nonexistent"));
        let mut cfg = Config::default();
        for e in ["cemu", "retroarch", "melonds"] { cfg.emulators.insert(e.into(), format!("/{e}.exe").into()); }
        let root = crate::model::WatchedRoot { id: 1, path: t.path().join("in"), rule: crate::model::WatchRule { mode: crate::model::ScanMode::RomPlatform, platform: None, ignore: vec![], exe_override: Default::default() } };
        let mut found = watched::scan(&root, &[], &all, &cfg).unwrap();
        assert_eq!(found.len(), 8);
        let before = found.clone();
        let out = t.path().join("out");
        let errors = apply(&mut found, &all, &cfg, &out, &|_| {});
        assert_eq!(errors, ["CD: it is a CD game"]);
        for (title, rom) in [("NES", &nes), ("SNES", &snes), ("N64", &n64), ("NDS", &nds), ("Pokémon™ X", &stored_nds), ("GBA", &gba), ("TG16", &pce)] {
            let f = found.iter().find(|f| f.title == title).unwrap();
            let file = f.launch.args.last().unwrap();
            assert!(fs::read(file).unwrap() == *rom, "{title}");
            assert_eq!(wiiu::runs_on(&f.platform, &f.launch), f.platform);
            assert!(f.source_key.ends_with(".rpx"));
        }
        let args = |t: &str| found.iter().find(|f| f.title == t).unwrap().launch.args.join(" ");
        assert!(args("NDS").ends_with("NDS.nds") && !args("NDS").contains("desmume"));
        assert!(args("Pokémon™ X").contains("desmume") && args("Pokémon™ X").ends_with("Pokemon X (DeSmuME).nds"), "{}", args("Pokémon™ X"));
        let cd = |v: &[Found]| v.iter().find(|f| f.title == "CD").unwrap().launch.clone();
        assert_eq!(cd(&found), cd(&before), "still starts in Cemu");
        // Nothing is converted twice, and damaged input never panics.
        apply(&mut found, &all, &cfg, &out, &|s| assert!(s.contains("CD"), "{s}"));
        for i in 0..index.len().min(300) { let _ = psb_files(&unscramble(&index, "alldata.psb.m").unwrap()[..i * 5]); }
        for i in 0..200 { let _ = (sections(&rpx(&stored)[..i]), tg16(&pkg(&[])[..i.min(180)])); }
    }
}
