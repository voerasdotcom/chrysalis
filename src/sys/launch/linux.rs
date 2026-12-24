//! Every process of a session carries a mark in its environment. Children inherit it, also through launchers that end early and
//! into Flatpak, so /proc shows whether the game still runs. Steam marks its games by itself.
use super::*;
use crate::model::LaunchTarget;
use std::{io, process::Child, sync::OnceLock};

pub fn now() -> f64 {
    static T: OnceLock<Instant> = OnceLock::new();
    T.get_or_init(Instant::now).elapsed().as_secs_f64()
}
pub fn spawn(c: &mut Command) -> io::Result<(Child, ())> { Ok((c.spawn()?, ())) }
pub fn kill(child: &mut Child, _: &()) {
    let _ = child.kill();
    let _ = child.wait();
}

pub struct Watch { child: Child, mark: String }

/// Steam, or whatever the desktop opens such links with.
fn opener(uri: &str) -> Command {
    let steam = uri.starts_with("steam://") && on_path("steam");
    let mut c = Command::new(if steam { "steam" } else { "xdg-open" });
    c.arg(uri);
    c
}

fn on_path(name: &str) -> bool { std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file())) }

/// Several emulators on Flathub may not read other folders, so this run also gets the folder of the game.
fn sandboxed(id: &str, args: &[String]) -> Vec<String> {
    let folders = args.iter().filter_map(|a| {
        let p = Path::new(a.strip_prefix("--").and_then(|a| a.split_once('=')).map_or(a.as_str(), |(_, v)| v));
        let d = if p.is_dir() { p } else { p.parent().filter(|_| p.is_file())? };
        d.is_absolute().then(|| format!("--filesystem={}", d.display()))
    });
    ["run".into()].into_iter().chain(folders).chain([id.into()]).chain(args.iter().cloned()).collect()
}

impl Watch {
    pub fn start(spec: &LaunchSpec) -> Result<Self> {
        let own = format!("CHRYSALIS_SESSION={}-{}", std::process::id(), std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis()));
        let (mut c, mark) = match &spec.target {
            LaunchTarget::Exe(exe) if exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) => {
                let runner = ["umu-run", "wine"].into_iter().find(|r| on_path(r)).context("This is a Windows program. Install Wine, or add it to Steam and start it there with Proton")?;
                let mut c = command(Path::new(runner), &LaunchSpec { args: vec![exe.to_string_lossy().into_owned()].into_iter().chain(spec.args.iter().cloned()).collect(), ..spec.clone() });
                if spec.cwd.is_none() && let Some(d) = parent(exe) { c.current_dir(d); }
                (c, own)
            }
            LaunchTarget::Exe(exe) => match crate::library::platforms::flatpak_app(exe) {
                Some(id) => (command(Path::new("flatpak"), &LaunchSpec { args: sandboxed(id, &spec.args), cwd: Some("/".into()), ..spec.clone() }), own),
                None => (command(exe, spec), own),
            },
            LaunchTarget::Shell(uri) => match uri.strip_prefix("steam://rungameid/") {
                Some(id) => (opener(uri), format!("SteamAppId={id}")),
                None => (opener(uri), own),
            },
            LaunchTarget::Aumid(_) => bail!("This is a Windows app"),
        };
        if let Some(v) = mark.strip_prefix("CHRYSALIS_SESSION=") { c.env("CHRYSALIS_SESSION", v); }
        let child = c.stdin(Stdio::null()).spawn().with_context(|| format!("Could not start {}", c.get_program().to_string_lossy()))?;
        Ok(Self { child, mark })
    }

    fn processes(&self) -> Vec<i32> {
        let me = std::process::id() as i32;
        std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let env = std::fs::read(e.path().join("environ")).ok()?;
            (pid != me && env.split(|b| *b == 0).any(|v| v == self.mark.as_bytes())).then_some(pid)
        }).collect()
    }

    /// There is no common way to press a window's close button, so programs get the signal that asks them to end.
    pub fn close(&mut self, force: bool) {
        for pid in self.processes() {
            // SAFETY: only sends a signal, to a process that carries this session's mark.
            unsafe { libc::kill(pid, if force { libc::SIGKILL } else { libc::SIGTERM }) };
        }
    }
    pub fn poll(&mut self) -> (bool, Front) {
        // Collects the child once it has ended.
        let _ = self.child.try_wait();
        (!self.processes().is_empty(), Front::Game)
    }
    pub fn wait(&mut self) { std::thread::sleep(Duration::from_secs(1)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> LaunchSpec { LaunchSpec { target: LaunchTarget::Exe("/bin/sh".into()), args: vec!["-c".into(), script.into()], cwd: Some("/".into()), pre: None, post: None, track_dir: None, env: vec![] } }

    #[test]
    fn follows_a_game_whose_launcher_ends() {
        // The launcher starts the game in a session of its own and is gone at once.
        let mut w = Watch::start(&sh("setsid sleep 30 & exit 0")).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(w.child.try_wait().unwrap().is_some());
        assert_eq!(w.processes().len(), 1);
        assert!(w.poll().0);
        let mut other = Watch::start(&sh("sleep 30")).unwrap();
        w.close(false);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!w.poll().0 && other.poll().0, "only its own processes are closed");
        other.close(true);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!other.poll().0);
    }

    #[test]
    fn flatpaks_get_the_game_folder() {
        let t = tempfile::tempdir().unwrap();
        let rom = t.path().join("a=b.iso");
        std::fs::write(&rom, "").unwrap();
        let (dir, rom) = (t.path().display().to_string(), rom.display().to_string());
        assert_eq!(sandboxed("x.Y", &["-f".into(), "--".into(), rom.clone()]), ["run".to_string(), format!("--filesystem={dir}"), "x.Y".into(), "-f".into(), "--".into(), rom]);
        assert_eq!(sandboxed("x.Y", &[format!("--path={dir}")]), ["run".to_string(), format!("--filesystem={dir}"), "x.Y".into(), format!("--path={dir}")]);
    }

    #[test]
    fn names_what_cannot_start() {
        let e = Watch::start(&LaunchSpec { target: LaunchTarget::Exe("/nonexistent/game".into()), cwd: None, ..sh("") }).err().unwrap();
        assert!(e.to_string().contains("/nonexistent/game"));
    }
}
