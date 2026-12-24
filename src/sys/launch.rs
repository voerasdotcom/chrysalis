//! Start a game, follow its process tree, report the session.
use crate::model::LaunchSpec;
use anyhow::{Context, Result, bail, ensure};
use std::{sync::atomic::{AtomicBool, AtomicU8, AtomicU16, Ordering}, path::Path, process::{Command, Stdio}, time::{Duration, Instant}};

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The game's own process was seen (a launcher starting does not count).
    Started,
    /// Sent about every 30 s and used for crash-safe checkpoints. Only foreground time counts.
    Tick { active_s: i64 },
    Ended { active_s: i64 },
    Failed(String),
}

/// Generous because Steam may update the game first.
const START_TIMEOUT: f64 = 180.;
/// How long no game process may exist before the session is over: covers a launcher handing over and a game restarting itself.
const GRACE: f64 = 8.;
const TICK: f64 = 30.;
/// Longest time one check may add, so sleep the clock did not exclude is not counted as play.
const MAX_STEP: f64 = 5.;
const SCRIPT_LIMIT: Duration = Duration::from_secs(30);

/// 0 nothing, 1 ask the game to close, 2 end its processes.
static CLOSE: AtomicU8 = AtomicU8::new(0);

/// Closes the running game: politely, like its own X button, or by force. Takes up to two seconds to be noticed.
pub fn close(force: bool) { CLOSE.store(if force { 2 } else { 1 }, Ordering::Relaxed) }

/// Calls `open` each time every button in `mask` was held for a moment, until `done`. Only while `watching`.
pub fn watch_button(mask: &AtomicU16, watching: impl Fn() -> bool, done: &AtomicBool, mut open: impl FnMut()) {
    let mut held = 0;
    while !done.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
        let m = mask.load(Ordering::Relaxed);
        held = if m != 0 && watching() && super::pad::poll().buttons & m == m { held + 1 } else { 0 };
        if held == HOLD_CHECKS { open() }
    }
}
/// 0.7 s: longer than a press meant for the game.
const HOLD_CHECKS: u32 = 14;

/// Blocks for the whole session; run on its own thread. Always finishes with `Ended` or `Failed`.
pub fn run(spec: &LaunchSpec, mut on: impl FnMut(Event)) -> Result<()> {
    let end = script(spec.pre.as_deref(), SCRIPT_LIMIT).context("The script before the game failed").and_then(|()| session(spec, &mut on));
    if let Err(e) = script(spec.post.as_deref(), SCRIPT_LIMIT) { log::warn!("The script after the game failed: {e:#}") }
    on(end.unwrap_or_else(|e| Event::Failed(format!("{e:#}"))));
    Ok(())
}

fn session(spec: &LaunchSpec, on: &mut impl FnMut(Event)) -> Result<Event> {
    let mut watch = os::Watch::start(spec)?;
    let mut t = Tracker::new(os::now());
    CLOSE.store(0, Ordering::Relaxed);
    loop {
        match CLOSE.swap(0, Ordering::Relaxed) { 0 => {} how => watch.close(how == 2) }
        let (alive, front) = watch.poll();
        match t.step(os::now(), alive, front) {
            Some(e @ (Event::Ended { .. } | Event::Failed(_))) => return Ok(e),
            Some(e) => on(e),
            None => {}
        }
        watch.wait();
    }
}

fn script(path: Option<&Path>, limit: Duration) -> Result<()> {
    let Some(p) = path else { return Ok(()) };
    let mut c = if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ps1")) {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "RemoteSigned", "-File"]).arg(p);
        c
    } else {
        Command::new(p)
    };
    if let Some(d) = parent(p) { c.current_dir(d); }
    let (mut child, job) = os::spawn(c.stdin(Stdio::null()))?;
    let until = Instant::now() + limit;
    loop {
        if let Some(s) = child.try_wait()? {
            ensure!(s.success(), "{s}");
            return Ok(());
        }
        if Instant::now() >= until {
            os::kill(&mut child, &job);
            bail!("It did not finish within {} s", limit.as_secs());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn parent(p: &Path) -> Option<&Path> { p.parent().filter(|d| !d.as_os_str().is_empty()) }

/// Whose window is in front.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Front { Game, #[cfg(any(windows, test))] Overlay, #[cfg(any(windows, test))] Other }

/// Decides what a session is from one observation at a time. Times are seconds.
struct Tracker {
    started: bool,
    /// Start of the wait for the first game process, then the last time one existed.
    since: f64,
    last: f64,
    tick: f64,
    active: f64,
    playing: bool,
}

impl Tracker {
    fn new(now: f64) -> Self { Self { started: false, since: now, last: now, tick: now, active: 0., playing: false } }

    fn step(&mut self, now: f64, alive: bool, front: Front) -> Option<Event> {
        let dt = (now - self.last).clamp(0., MAX_STEP);
        self.last = now;
        self.playing = alive && match front {
            Front::Game => true,
            #[cfg(any(windows, test))]
            Front::Overlay => self.playing,
            #[cfg(any(windows, test))]
            Front::Other => false,
        };
        if !self.started {
            if alive {
                self.started = true;
                (self.since, self.tick) = (now, now);
                return Some(Event::Started);
            }
            return (now - self.since >= START_TIMEOUT).then(|| Event::Failed("The game did not start within 3 minutes".into()));
        }
        if self.playing { self.active += dt }
        if alive { self.since = now }
        let active_s = self.active as i64;
        if now - self.since >= GRACE { return Some(Event::Ended { active_s }) }
        if now - self.tick < TICK { return None }
        self.tick = now;
        Some(Event::Tick { active_s })
    }
}

/// Launchers and tools that run beside games. They never count as play.
#[cfg(any(windows, test))]
const HELPERS: &[&str] = &[
    "steam.exe", "steamwebhelper.exe", "steamservice.exe", "steamerrorreporter.exe", "steamerrorreporter64.exe",
    "epicgameslauncher.exe", "epicwebhelper.exe", "epiconlineservicesuserhelper.exe", "eosoverlayrenderer-win64-shipping.exe",
    "eadesktop.exe", "ealauncher.exe", "ealaunchhelper.exe", "eabackgroundservice.exe", "ealocalhostsvc.exe", "eacefsubprocess.exe", "link2ea.exe",
    "origin.exe", "originwebhelperservice.exe",
    "upc.exe", "uplay.exe", "uplayservice.exe", "uplaywebcore.exe", "ubisoftconnect.exe", "ubisoftextension.exe",
    "ubisoftgamelauncher.exe", "ubisoftgamelauncher64.exe",
    "galaxyclient.exe", "galaxyclient helper.exe", "galaxyclientservice.exe", "galaxycommunication.exe",
    "battle.net.exe", "rockstarservice.exe", "socialclubhelper.exe", "launcherpatcher.exe",
    "gamelaunchhelper.exe", "gamingservices.exe", "runtimebroker.exe", "backgroundtaskhost.exe", "applicationframehost.exe",
    "cmd.exe", "conhost.exe", "openconsole.exe", "powershell.exe", "werfault.exe", "wermgr.exe",
    "dxsetup.exe", "dxwebsetup.exe", "oalinst.exe", "easyanticheat_setup.exe", "easyanticheat_eos_setup.exe",
];

#[cfg(any(windows, test))]
fn is_helper(name: &str, path: &str) -> bool {
    let (n, p) = (name.to_ascii_lowercase(), path.to_ascii_lowercase());
    HELPERS.contains(&n.as_str())
        || ["crashhandler", "crashreport", "crashpad", "crashsender", "crashdump", "redist", "prereq", "uninstall"].iter().any(|s| n.contains(s))
        || n.starts_with("unins0") || n.starts_with("dotnet") || n.starts_with("gameoverlayui")
        || p.contains(r"\_commonredist\") || p.contains(r"\_redist\")
}

/// Is `path` below `dir`? A drive root is refused, because it would match everything.
#[cfg(any(windows, test))]
fn under(dir: &str, path: &str) -> bool {
    let norm = |s: &str| s.trim_start_matches(r"\\?\").replace('/', r"\").to_lowercase();
    let (dir, path) = (norm(dir), norm(path));
    let dir = dir.trim_end_matches('\\');
    dir.len() > 2 && path.strip_prefix(dir).is_some_and(|rest| rest.starts_with('\\'))
}

/// Which processes are the game.
#[cfg(any(windows, test))]
#[derive(Default)]
struct Rules {
    dirs: Vec<String>,
    /// Name of the exe the user picked, when nothing else identifies the game: it counts even if it is a launcher.
    chosen: Option<String>,
}
#[cfg(any(windows, test))]
impl Rules {
    /// `member`: started by us, in our job, or in the launched package.
    fn is_game(&self, name: &str, path: &str, member: bool) -> bool {
        member && self.chosen.as_ref().is_some_and(|c| c.eq_ignore_ascii_case(name))
            || !is_helper(name, path) && (member || self.dirs.iter().any(|d| under(d, path)))
    }
}

/// Joins arguments so CommandLineToArgvW and the C runtime split them back unchanged. `Command` does this
/// itself for programs and for batch files; this is for the shell APIs, which take one string.
#[cfg(any(windows, test))]
fn join_args(args: &[String]) -> Result<String> {
    let mut out = String::new();
    for a in args {
        ensure!(!a.contains('\0'), "An argument contains a NUL character");
        if !out.is_empty() { out.push(' ') }
        if !a.is_empty() && !a.contains([' ', '\t', '\n', '\u{b}', '"']) { out.push_str(a); continue }
        out.push('"');
        let mut slashes = 0;
        for c in a.chars() {
            // Backslashes are literal unless a quote follows them.
            if c == '"' { out.extend(std::iter::repeat_n('\\', slashes + 1)) }
            slashes = if c == '\\' { slashes + 1 } else { 0 };
            out.push(c);
        }
        out.extend(std::iter::repeat_n('\\', slashes));
        out.push('"');
    }
    Ok(out)
}

fn command(exe: &Path, spec: &LaunchSpec) -> Command {
    let mut c = Command::new(exe);
    c.args(&spec.args).envs(spec.env.iter().map(|(k, v)| (k, v)));
    if let Some(d) = spec.cwd.as_deref().or_else(|| parent(exe)) { c.current_dir(d); }
    c
}

#[cfg(windows)]
mod os {
    use super::*;
    use crate::{model::LaunchTarget, sys::desktop};
    use std::{collections::{HashMap, HashSet}, io, os::windows::{io::{AsRawHandle, IntoRawHandle}, process::CommandExt}, process::Child};
    use windows::Win32::{
        Foundation::{ERROR_CANCELLED, ERROR_ELEVATION_REQUIRED, ERROR_SUCCESS, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT, WIN32_ERROR},
        System::{Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance}, Diagnostics::ToolHelp::*, JobObjects::*, Threading::*},
        UI::{Shell::{AO_NOERRORUI, ApplicationActivationManager, IApplicationActivationManager}, WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow}},
    };
    use windows::core::{HSTRING, Owned, PCWSTR, PWSTR, w};

    windows::core::link!("kernel32.dll" "system" fn QueryUnbiasedInterruptTime(time: *mut u64) -> windows::core::BOOL);
    windows::core::link!("kernel32.dll" "system" fn GetPackageFamilyName(process: HANDLE, len: *mut u32, name: PWSTR) -> WIN32_ERROR);

    /// Seconds since boot without the time spent asleep.
    pub fn now() -> f64 {
        let mut t = 0;
        let _ = unsafe { QueryUnbiasedInterruptTime(&mut t) };
        t as f64 / 1e7
    }

    /// Starts without a console window, in a new job that follows child processes but never kills them.
    pub fn spawn(c: &mut Command) -> io::Result<(Child, Owned<HANDLE>)> {
        let job = new_job()?;
        // Suspended, so that nothing the program starts can escape the job.
        let mut child = c.creation_flags((CREATE_NO_WINDOW | CREATE_SUSPENDED).0).spawn()?;
        if let Err(e) = unsafe { AssignProcessToJobObject(*job, HANDLE(child.as_raw_handle())) } { log::warn!("Job object: {e}") }
        if let Err(e) = resume(child.id()) {
            let _ = child.kill();
            return Err(e.into());
        }
        Ok((child, job))
    }

    pub fn kill(child: &mut Child, job: &Owned<HANDLE>) {
        let _ = unsafe { TerminateJobObject(**job, 1) };
        let _ = child.kill();
        let _ = child.wait();
    }

    fn new_job() -> windows::core::Result<Owned<HANDLE>> {
        unsafe {
            let job = Owned::new(CreateJobObjectW(None, PCWSTR::null())?);
            // Without this a game that asks for a breakaway child would fail to start it.
            let limits = JOBOBJECT_BASIC_LIMIT_INFORMATION { LimitFlags: JOB_OBJECT_LIMIT_BREAKAWAY_OK, ..Default::default() };
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation = limits;
            SetInformationJobObject(*job, JobObjectExtendedLimitInformation, (&raw const info).cast(), size_of_val(&info) as u32)?;
            Ok(job)
        }
    }

    /// `Command` does not expose the main thread, so find it. A suspended new process has only that one.
    fn resume(pid: u32) -> windows::core::Result<()> {
        unsafe {
            let snap = Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)?);
            let mut e = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
            Thread32First(*snap, &mut e)?;
            while e.th32OwnerProcessID != pid { Thread32Next(*snap, &mut e)? }
            let thread = Owned::new(OpenThread(THREAD_SUSPEND_RESUME, false, e.th32ThreadID)?);
            if ResumeThread(*thread) == u32::MAX { return Err(windows::core::Error::from_thread()) }
            Ok(())
        }
    }

    fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<Owned<HANDLE>> {
        unsafe { OpenProcess(access, false, pid).ok().map(|h| Owned::new(h)) }
    }
    fn exited(h: &Owned<HANDLE>) -> bool { unsafe { WaitForSingleObject(**h, 0) == WAIT_OBJECT_0 } }

    fn family_of(pid: u32) -> Option<String> {
        let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let mut b = [0u16; 128];
        let mut n = b.len() as u32;
        let r = unsafe { GetPackageFamilyName(*h, &mut n, PWSTR(b.as_mut_ptr())) };
        // The length includes the terminator.
        (r == ERROR_SUCCESS).then(|| String::from_utf16_lossy(b.get(..(n as usize).saturating_sub(1)).unwrap_or_default()))
    }

    fn processes() -> Option<Vec<(u32, String)>> {
        unsafe {
            let snap = Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?);
            let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            Process32FirstW(*snap, &mut e).ok()?;
            let mut v = vec![];
            loop {
                let name = e.szExeFile.split(|c| *c == 0).next().unwrap_or_default();
                v.push((e.th32ProcessID, String::from_utf16_lossy(name)));
                if Process32NextW(*snap, &mut e).is_err() { return Some(v) }
            }
        }
    }

    struct Image { name: String, path: String, family: Option<String> }

    pub struct Watch {
        rules: Rules,
        family: Option<String>,
        job: Option<Owned<HANDLE>>,
        root: u32,
        /// Keeps the root's process id from being reused.
        _root: Option<Owned<HANDLE>>,
        /// Processes older than the launch. Set only when neither a directory nor a package identifies the game.
        before: Option<HashSet<u32>>,
        adopted: HashSet<u32>,
        images: HashMap<u32, Image>,
        /// None when the process could not be opened.
        games: HashMap<u32, Option<Owned<HANDLE>>>,
        scanned: f64,
        stale: bool,
    }

    impl Watch {
        pub fn start(spec: &LaunchSpec) -> Result<Self> {
            let mut rules = Rules::default();
            if let Some(d) = &spec.track_dir {
                rules.dirs.push(d.to_string_lossy().into_owned());
                // Windows reports image paths with junctions resolved.
                if let Ok(d) = d.canonicalize() { rules.dirs.push(d.to_string_lossy().into_owned()) }
            }
            let mut w = Self {
                rules, family: None, job: None, root: 0, _root: None, before: None, adopted: HashSet::new(),
                images: HashMap::new(), games: HashMap::new(), scanned: 0., stale: true,
            };
            // We are in front now and may pass that right on, so the game does not open behind us.
            let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            match &spec.target {
                LaunchTarget::Exe(exe) => {
                    if spec.track_dir.is_none() { w.rules.chosen = exe.file_name().map(|n| n.to_string_lossy().into_owned()) }
                    let mut c = command(exe, spec);
                    match spawn(&mut c) {
                        Ok((child, job)) => {
                            w.root = child.id();
                            w._root = Some(unsafe { Owned::new(HANDLE(child.into_raw_handle())) });
                            w.job = Some(job);
                        }
                        Err(e) if e.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED.0 as i32) => {
                            // An elevated process cannot join our job, so its folder identifies the children.
                            if spec.track_dir.is_none() && let Some(d) = parent(exe) { w.rules.dirs.push(d.to_string_lossy().into_owned()) }
                            let h = desktop::shell_execute(w!("runas"), &exe.to_string_lossy(), &join_args(&spec.args)?, c.get_current_dir());
                            w.set_root(h.map_err(|e| {
                                if e.code() == ERROR_CANCELLED.to_hresult() { anyhow::anyhow!("Administrator permission was declined") } else { e.into() }
                            })?);
                        }
                        Err(e) => return Err(e).with_context(|| format!("Could not start {}", exe.display())),
                    }
                }
                LaunchTarget::Shell(s) => {
                    if spec.track_dir.is_none() { w.before = Some(processes().unwrap_or_default().into_iter().map(|p| p.0).collect()) }
                    let h = desktop::shell_execute(PCWSTR::null(), s, &join_args(&spec.args)?, spec.cwd.as_deref()).with_context(|| format!("Could not open {s}"))?;
                    // The handler of a URI is a launcher that outlives the game; a shortcut starts the program itself.
                    if !s.contains("://") && !s.to_ascii_lowercase().ends_with(".url") && let Some(h) = h {
                        let job = new_job()?;
                        match unsafe { AssignProcessToJobObject(*job, *h) } {
                            Ok(()) => w.job = Some(job),
                            Err(e) => log::warn!("Job object: {e}"),
                        }
                        w.set_root(Some(h));
                    }
                }
                LaunchTarget::Aumid(id) => {
                    w.family = id.split('!').next().map(Into::into);
                    let _com = desktop::Sta::new();
                    unsafe {
                        let m: IApplicationActivationManager = CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
                        w.root = m.ActivateApplication(&HSTRING::from(id), &HSTRING::from(join_args(&spec.args)?), AO_NOERRORUI).with_context(|| format!("Could not start {id}"))?;
                    }
                    w._root = open(w.root, PROCESS_QUERY_LIMITED_INFORMATION);
                }
            }
            Ok(w)
        }

        fn set_root(&mut self, h: Option<Owned<HANDLE>>) {
            self.root = h.as_ref().map_or(0, |h| unsafe { GetProcessId(**h) });
            self._root = h;
        }

        /// Is any game process alive, and whose window is in front?
        pub fn poll(&mut self) -> (bool, Front) {
            let (front, t) = (desktop::foreground_pid(), now());
            // Listing processes is the expensive part: skip it while the player is in a known game process.
            if self.stale || !self.games.contains_key(&front) || t - self.scanned > 10. { self.scan(front, t) }
            let who = if self.games.contains_key(&front) { Front::Game }
                else if self.images.get(&front).is_some_and(|i| desktop::is_overlay(&i.name)) { Front::Overlay }
                else { Front::Other };
            (!self.games.is_empty(), who)
        }

        fn scan(&mut self, front: u32, t: f64) {
            // A failed listing says nothing about the game, so keep what is known.
            let Some(list) = processes() else { return };
            (self.scanned, self.stale) = (t, false);
            let live: HashSet<u32> = list.iter().map(|p| p.0).collect();
            self.images.retain(|pid, _| live.contains(pid));
            self.adopted.retain(|pid| live.contains(pid));
            let job = self.job.as_ref().map(members).unwrap_or_default();
            let mut old = std::mem::take(&mut self.games);
            for (pid, name) in list {
                if self.images.get(&pid).is_none_or(|i| i.name != name) {
                    let path = desktop::image_path(pid).unwrap_or_default();
                    let family = self.family.as_ref().and_then(|_| family_of(pid));
                    self.images.insert(pid, Image { name, path, family });
                }
                let Some(i) = self.images.get(&pid) else { continue };
                // shortcut: a link with no known folder is followed by the first new program that takes the foreground;
                // set track_dir when that picks the wrong one.
                if pid == front && self.before.as_ref().is_some_and(|b| !b.contains(&pid)) && !desktop::is_overlay(&i.name)
                    && !i.path.is_empty() && !i.path.to_ascii_lowercase().contains(r":\windows\") { self.adopted.insert(pid); }
                let member = pid == self.root || job.contains(&pid) || self.adopted.contains(&pid)
                    || self.family.as_ref().zip(i.family.as_ref()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
                if !self.rules.is_game(&i.name, &i.path, member) { continue }
                let h = old.remove(&pid).flatten().or_else(|| open(pid, PROCESS_SYNCHRONIZE));
                if !h.as_ref().is_some_and(exited) { self.games.insert(pid, h); }
            }
        }

        /// Only processes that belong to the game.
        pub fn close(&mut self, force: bool) {
            use windows::Win32::{Foundation::{HWND, LPARAM, WPARAM}, UI::WindowsAndMessaging::*};
            use windows::core::BOOL;
            self.scan(desktop::foreground_pid(), now());
            if force {
                for pid in self.games.keys() {
                    let ended = open(*pid, PROCESS_TERMINATE).is_some_and(|h| unsafe { TerminateProcess(*h, 1) }.is_ok());
                    if !ended { log::warn!("game process {pid} could not be ended") }
                }
                return;
            }
            unsafe extern "system" fn ask(h: HWND, pids: LPARAM) -> BOOL {
                let pids = unsafe { &*(pids.0 as *const Vec<u32>) };
                let mut pid = 0;
                unsafe {
                    GetWindowThreadProcessId(h, Some(&mut pid));
                    if pids.contains(&pid) && IsWindowVisible(h).as_bool() { let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)); }
                }
                true.into()
            }
            let pids: Vec<u32> = self.games.keys().copied().collect();
            let _ = unsafe { EnumWindows(Some(ask), LPARAM(&raw const pids as isize)) };
        }

        /// Until a game process exits, or it is time to look again.
        pub fn wait(&mut self) {
            let handles: Vec<HANDLE> = self.games.values().flatten().take(64).map(|h| **h).collect();
            if handles.is_empty() { return std::thread::sleep(Duration::from_secs(1)) }
            let r = unsafe { WaitForMultipleObjects(&handles, false, 2000) };
            if r == WAIT_TIMEOUT { return }
            self.stale = true;
            // Keeps a wait that fails at once, or many processes exiting together, from spinning.
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    fn members(job: &Owned<HANDLE>) -> HashSet<u32> {
        // Two u32 counts, then the process ids. A list that is too long is cut, not refused.
        let mut b = vec![0usize; 1025];
        let _ = unsafe { QueryInformationJobObject(Some(**job), JobObjectBasicProcessIdList, b.as_mut_ptr().cast(), size_of_val(&*b) as u32, None) };
        b.into_iter().skip(1).take_while(|p| *p != 0).map(|p| p as u32).collect()
    }
}

/// Enough to exercise the app during development.
#[cfg(not(windows))]
mod os {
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

    pub struct Watch(Child);
    impl Watch {
        pub fn start(spec: &LaunchSpec) -> Result<Self> {
            let LaunchTarget::Exe(exe) = &spec.target else { return crate::sys::unsupported() };
            Ok(Self(command(exe, spec).spawn().with_context(|| format!("Could not start {}", exe.display()))?))
        }
        pub fn close(&mut self, _force: bool) { let _ = self.0.kill(); }
        pub fn poll(&mut self) -> (bool, Front) { (matches!(self.0.try_wait(), Ok(None)), Front::Game) }
        pub fn wait(&mut self) { std::thread::sleep(Duration::from_secs(1)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Front::*;

    /// Feeds one observation per second for `secs` seconds, starting after `*now`.
    fn feed(t: &mut Tracker, now: &mut f64, secs: u32, alive: bool, front: Front) -> Vec<Event> {
        (0..secs).filter_map(|_| { *now += 1.; t.step(*now, alive, front) }).collect()
    }
    fn begin() -> (Tracker, f64) {
        let mut t = Tracker::new(0.);
        assert_eq!(t.step(0., true, Game), Some(Event::Started));
        (t, 0.)
    }

    #[test]
    fn plain_session_ticks_and_ends_once() {
        let (mut t, mut now) = begin();
        assert_eq!(feed(&mut t, &mut now, 65, true, Game), [Event::Tick { active_s: 30 }, Event::Tick { active_s: 60 }]);
        assert_eq!(feed(&mut t, &mut now, GRACE as u32, false, Other), [Event::Ended { active_s: 65 }]);
    }

    #[test]
    fn handover_and_restart_do_not_end_it() {
        // The launcher runs for a minute before the game appears.
        let (mut t, mut now) = (Tracker::new(0.), 0.);
        assert!(feed(&mut t, &mut now, 60, false, Other).is_empty());
        assert_eq!(feed(&mut t, &mut now, 1, true, Game), [Event::Started]);
        // Gone for less than the grace period, twice.
        for _ in 0..2 {
            assert!(feed(&mut t, &mut now, 5, true, Game).is_empty());
            assert!(feed(&mut t, &mut now, 5, false, Other).is_empty());
        }
        assert_eq!(feed(&mut t, &mut now, 1, true, Game), []);
        assert_eq!(feed(&mut t, &mut now, 8, false, Other), [Event::Ended { active_s: 11 }]);
    }

    #[test]
    fn crash_at_start_ends_with_nothing_played() {
        let (mut t, mut now) = begin();
        assert_eq!(feed(&mut t, &mut now, 20, false, Other).first(), Some(&Event::Ended { active_s: 0 }));
    }

    #[test]
    fn never_started_fails_after_the_timeout() {
        let (mut t, mut now) = (Tracker::new(0.), 0.);
        assert!(feed(&mut t, &mut now, 179, false, Other).is_empty());
        assert!(matches!(feed(&mut t, &mut now, 1, false, Other).as_slice(), [Event::Failed(_)]));
    }

    #[test]
    fn sleep_adds_at_most_one_step() {
        let (mut t, mut now) = begin();
        feed(&mut t, &mut now, 10, true, Game);
        now += 8. * 3600.;
        assert_eq!(t.step(now, true, Game), Some(Event::Tick { active_s: 15 }));
    }

    #[test]
    fn only_the_game_or_an_overlay_over_it_counts() {
        let (mut t, mut now) = begin();
        feed(&mut t, &mut now, 5, true, Game);
        feed(&mut t, &mut now, 5, true, Overlay);
        feed(&mut t, &mut now, 5, true, Other);
        // An overlay over the frontend is not play.
        feed(&mut t, &mut now, 5, true, Overlay);
        assert_eq!(feed(&mut t, &mut now, 10, true, Other), [Event::Tick { active_s: 10 }]);
    }

    #[test]
    fn launchers_and_tools_are_not_the_game() {
        let r = Rules { dirs: vec![r"D:\Steam\steamapps\common\Hades\".into()], chosen: None };
        assert!(r.is_game("Hades.exe", r"d:\steam\SteamApps\common\hades\x64\Hades.exe", false));
        assert!(!r.is_game("Hades.exe", r"D:\Steam\steamapps\common\Hades II\Hades.exe", false));
        assert!(!r.is_game("UnityCrashHandler64.exe", r"D:\Steam\steamapps\common\Hades\UnityCrashHandler64.exe", false));
        assert!(!r.is_game("setup.exe", r"D:\Steam\steamapps\common\Hades\_CommonRedist\x\setup.exe", false));
        for n in ["steam.exe", "EpicGamesLauncher.exe", "VC_redist.x64.exe", "cmd.exe", "unins000.exe"] { assert!(!r.is_game(n, "", true), "{n}") }
        assert!(r.is_game("CrashBandicootNSaneTrilogy.exe", "", true));
        // The user added a launcher as an app of its own.
        let r = Rules { dirs: vec![], chosen: Some("Steam.exe".into()) };
        assert!(r.is_game("steam.exe", r"C:\Steam\steam.exe", true) && !r.is_game("steam.exe", r"C:\Steam\steam.exe", false));
    }

    #[test]
    fn directory_match() {
        assert!(under(r"\\?\C:\Games\A", r"c:\games\a\b.exe") && under("C:/Games", r"C:\Games\b.exe"));
        assert!(!under(r"C:\", r"C:\Windows\explorer.exe") && !under("", r"C:\a.exe") && !under(r"C:\Games", r"C:\Games"));
    }

    /// CommandLineToArgvW rules for everything after the program name.
    fn split(s: &str) -> Vec<String> {
        let (mut out, mut cur, mut quoted, mut any) = (vec![], String::new(), false, false);
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            match c {
                '\\' => {
                    let mut n = 1;
                    while it.next_if_eq(&'\\').is_some() { n += 1 }
                    let quote = it.peek() == Some(&'"');
                    cur.extend(std::iter::repeat_n('\\', if quote { n / 2 } else { n }));
                    if quote && n % 2 == 1 { it.next(); cur.push('"') }
                    any = true;
                }
                '"' => { quoted = !quoted; any = true }
                ' ' | '\t' if !quoted => if std::mem::take(&mut any) { out.push(std::mem::take(&mut cur)) },
                c => { cur.push(c); any = true }
            }
        }
        if any { out.push(cur) }
        out
    }

    #[test]
    fn arguments_survive_quoting() {
        let args = ["-w", "", "a b", r"C:\dir with space\", r#"say "hi""#, r#"\"#, r#"a\\"b"#, r"tail\\ ", "&|%PATH%^", "tab\there"].map(String::from);
        let joined = join_args(&args).unwrap();
        assert_eq!(split(&joined), args, "{joined}");
        assert_eq!(join_args(&[r"C:\a b\".into(), "x".into()]).unwrap(), r#""C:\a b\\" x"#);
        assert!(join_args(&["a\0b".into()]).is_err());
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use crate::model::LaunchTarget;
        use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

        fn sh(dir: &Path, name: &str, body: &str) -> PathBuf {
            let p = dir.join(name);
            fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
            p
        }
        fn events(spec: &LaunchSpec) -> Vec<Event> {
            let mut v = vec![];
            run(spec, |e| v.push(e)).unwrap();
            v
        }
        fn spec(exe: PathBuf) -> LaunchSpec {
            LaunchSpec { target: LaunchTarget::Exe(exe), args: vec![], cwd: None, pre: None, post: None, track_dir: None, env: vec![] }
        }

        #[test]
        fn failing_pre_script_stops_the_game_but_post_runs() {
            let d = tempfile::tempdir().unwrap();
            let mut s = spec(sh(d.path(), "game", "touch played"));
            s.pre = Some(sh(d.path(), "pre", "exit 3"));
            s.post = Some(sh(d.path(), "post", "touch cleaned"));
            assert!(matches!(events(&s).as_slice(), [Event::Failed(_)]));
            assert!(!d.path().join("played").exists() && d.path().join("cleaned").exists());
        }
        #[test]
        fn missing_program_fails() {
            assert!(matches!(events(&spec("/nonexistent/game".into())).as_slice(), [Event::Failed(_)]));
        }
        #[test]
        fn slow_script_is_stopped() {
            let d = tempfile::tempdir().unwrap();
            let p = sh(d.path(), "slow", "exec sleep 20");
            let t = Instant::now();
            assert!(script(Some(&p), Duration::from_millis(200)).is_err());
            assert!(t.elapsed() < Duration::from_secs(5));
        }
        #[test]
        #[ignore = "waits for the grace period"]
        fn whole_session() {
            let d = tempfile::tempdir().unwrap();
            let mut s = spec(sh(d.path(), "game", "echo \"$1\" > arg; sleep 2"));
            s.args = vec!["a b".into()];
            assert!(matches!(events(&s).as_slice(), [Event::Started, Event::Ended { active_s: 1..=3 }]));
            assert_eq!(fs::read_to_string(d.path().join("arg")).unwrap(), "a b\n");
        }
    }
}
