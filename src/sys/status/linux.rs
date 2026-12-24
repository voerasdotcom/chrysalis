//! Reads /sys, and asks PipeWire, NetworkManager, BlueZ, logind and media players through the tools that come with SteamOS.
//! What is missing is left out.
use super::*;
use anyhow::{Context, bail, ensure};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn ask(program: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}
fn tell(program: &str, args: &[&str]) -> Result<()> {
    let s = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().with_context(|| format!("{program} is not installed"))?;
    ensure!(s.success(), "{program} refused");
    Ok(())
}
fn text(p: impl AsRef<Path>) -> Option<String> { std::fs::read_to_string(p).ok().map(|s| s.trim().to_owned()) }
fn list(dir: &Path) -> Vec<PathBuf> { let mut v: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect(); v.sort(); v }

fn battery(sys: &Path) -> (Option<u8>, bool) {
    // Controllers and headsets have batteries too, with the scope "Device".
    let main = list(&sys.join("class/power_supply")).into_iter().find(|d| text(d.join("type")).as_deref() == Some("Battery") && text(d.join("scope")).as_deref() != Some("Device"));
    let Some(d) = main else { return (None, false) };
    (text(d.join("capacity")).and_then(|s| s.parse().ok()).filter(|p| *p <= 100), matches!(text(d.join("status")).as_deref(), Some("Charging")))
}

/// Whether a kind of radio exists, and whether it is on.
fn radio(sys: &Path, kind: &str) -> Radio {
    let all: Vec<_> = list(&sys.join("class/rfkill")).into_iter().filter(|d| text(d.join("type")).as_deref() == Some(kind)).collect();
    if all.is_empty() { Radio::Absent } else if all.iter().any(|d| ["soft", "hard"].iter().all(|f| text(d.join(f)).as_deref() == Some("0"))) { Radio::On } else { Radio::Off }
}

fn wifi(sys: &Path) -> Radio {
    let up = list(&sys.join("class/net")).iter().any(|d| d.join("wireless").exists() && text(d.join("operstate")).as_deref() == Some("up"));
    match radio(sys, "wlan") { Radio::On if up => Radio::Connected, r => r }
}

fn backlight(sys: &Path) -> Option<(String, u32, u32)> {
    list(&sys.join("class/backlight")).into_iter().find_map(|d| {
        let n = |f: &str| text(d.join(f))?.parse::<u32>().ok();
        Some((d.file_name()?.to_string_lossy().into_owned(), n("brightness")?, n("max_brightness").filter(|m| *m > 0)?))
    })
}

/// "Volume: 0.45 [MUTED]"
fn volume(s: &str) -> Option<(f32, bool)> { Some((s.strip_prefix("Volume:")?.split_whitespace().next()?.parse::<f32>().ok()?.clamp(0., 1.), s.contains("[MUTED]"))) }

const PLAYER: [&str; 2] = ["/org/mpris/MediaPlayer2", "org.mpris.MediaPlayer2.Player"];

fn players() -> Vec<String> {
    ask("busctl", &["--user", "--no-pager", "--no-legend", "--acquired", "list"]).unwrap_or_default().lines()
        .filter_map(|l| l.split_whitespace().next()).filter(|n| n.starts_with("org.mpris.MediaPlayer2.")).map(str::to_owned).collect()
}

/// Two lines of JSON: the state and what is playing.
fn media_in(answer: &str) -> Option<Media> {
    let mut l = answer.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok());
    let (state, meta) = (l.next()?, l.next()?);
    let title = meta["data"]["xesam:title"]["data"].as_str().filter(|t| !t.is_empty())?.to_owned();
    let artist = meta["data"]["xesam:artist"]["data"].as_array().into_iter().flatten().filter_map(|a| a.as_str()).collect::<Vec<_>>().join(", ");
    Some(Media { title, artist, playing: state["data"] == "Playing" })
}

/// The one that plays, else the first with a title.
fn media() -> Option<(String, Media)> {
    let all: Vec<_> = players().into_iter().filter_map(|n| {
        let m = media_in(&ask("busctl", &["--user", "--json=short", "get-property", &n, PLAYER[0], PLAYER[1], "PlaybackStatus", "Metadata"])?)?;
        Some((n, m))
    }).collect();
    let at = all.iter().position(|(_, m)| m.playing).unwrap_or(0);
    all.into_iter().nth(at)
}

pub fn read() -> Status {
    let sys = Path::new("/sys");
    let ((battery_pct, charging), sound) = (battery(sys), ask("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]).as_deref().and_then(volume));
    Status {
        battery_pct, charging, wifi: wifi(sys), bluetooth: radio(sys, "bluetooth"),
        volume: sound.map(|s| s.0), muted: sound.is_some_and(|s| s.1),
        brightness: backlight(sys).map(|(_, now, max)| (u64::from(now) * 100 / u64::from(max)).min(100) as u8),
        media: media().map(|m| m.1), ..Default::default()
    }
}

pub fn set(s: Set) -> Result<()> {
    match s {
        Set::Media(key) => {
            let (name, _) = media().context("Nothing is playing")?;
            tell("busctl", &["--user", "call", &name, PLAYER[0], PLAYER[1], match key { MediaKey::Toggle => "PlayPause", MediaKey::Next => "Next", MediaKey::Previous => "Previous" }])
        }
        Set::Wifi(on) => tell("nmcli", &["radio", "wifi", if on { "on" } else { "off" }]),
        Set::Bluetooth(on) => tell("bluetoothctl", &["power", if on { "on" } else { "off" }]),
        Set::Volume(v) => tell("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{:.2}", v.clamp(0., 1.))]),
        Set::Mute(on) => tell("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", if on { "1" } else { "0" }]),
        Set::Brightness(pct) => {
            let (name, _, max) = backlight(Path::new("/sys")).context("This screen has no brightness control")?;
            // Never quite dark.
            let value = (u64::from(max) * u64::from(pct.clamp(1, 100)) / 100).max(1).to_string();
            tell("busctl", &["call", "org.freedesktop.login1", "/org/freedesktop/login1/session/auto", "org.freedesktop.login1.Session", "SetBrightness", "ssu", "backlight", &name, &value])
        }
        Set::Refresh(_) | Set::Dnd(_) => bail!("Not available on Linux"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readings() {
        let t = tempfile::tempdir().unwrap();
        let put = |p: &str, v: &str| { let p = t.path().join("class").join(p); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, format!("{v}\n")).unwrap() };
        assert_eq!((battery(t.path()), wifi(t.path()), backlight(t.path())), ((None, false), Radio::Absent, None));
        for (p, v) in [("power_supply/A/type", "Battery"), ("power_supply/A/scope", "Device"), ("power_supply/A/capacity", "5"), ("power_supply/B/type", "Battery"), ("power_supply/B/capacity", "76"), ("power_supply/B/status", "Charging"),
            ("rfkill/r0/type", "wlan"), ("rfkill/r0/soft", "0"), ("rfkill/r0/hard", "0"), ("rfkill/r1/type", "bluetooth"), ("rfkill/r1/soft", "1"), ("rfkill/r1/hard", "0"),
            ("net/wlan0/wireless/x", ""), ("net/wlan0/operstate", "up"), ("backlight/amdgpu/brightness", "50"), ("backlight/amdgpu/max_brightness", "200")] { put(p, v) }
        assert_eq!(battery(t.path()), (Some(76), true));
        assert_eq!((wifi(t.path()), radio(t.path(), "bluetooth")), (Radio::Connected, Radio::Off));
        assert_eq!(backlight(t.path()), Some(("amdgpu".into(), 50, 200)));
        assert_eq!((volume("Volume: 0.45\n"), volume("Volume: 1.20 [MUTED]\n"), volume("error")), (Some((0.45, false)), Some((1., true)), None));
        let m = "{\"type\":\"s\",\"data\":\"Playing\"}\n{\"type\":\"a{sv}\",\"data\":{\"xesam:title\":{\"type\":\"s\",\"data\":\"Song\"},\"xesam:artist\":{\"type\":\"as\",\"data\":[\"A\",\"B\"]}}}\n";
        assert_eq!(media_in(m), Some(Media { title: "Song".into(), artist: "A, B".into(), playing: true }));
        assert_eq!(media_in("{\"type\":\"s\",\"data\":\"Stopped\"}\n{\"type\":\"a{sv}\",\"data\":{}}"), None);
    }
}
