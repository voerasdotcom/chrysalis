//! Controller-friendly folder and file picker. Directory listings run on a thread so a sleeping or
//! unplugged drive cannot freeze the interface.
use super::{kit::*, *};
use crate::gfx::{draw::*, icons::Icon};
use std::sync::mpsc::{Receiver, channel};

type Entry = (PathBuf, bool);

pub struct Browser { id: &'static str, files: bool, dir: Option<PathBuf>, entries: Vec<Entry>, error: Option<String>, rx: Option<Receiver<Result<Vec<Entry>, String>>>, list: List }

fn listing(dir: Option<&std::path::Path>, files: bool) -> Result<Vec<Entry>, String> {
    let Some(dir) = dir else {
        #[cfg(windows)]
        return Ok(('A'..='Z').map(|c| PathBuf::from(format!("{c}:\\"))).filter(|p| p.exists()).map(|p| (p, true)).collect());
        #[cfg(not(windows))]
        {
            // The user's folder, then memory cards and drives.
            let below = |d: PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect::<Vec<_>>();
            let mut cards: Vec<PathBuf> = below("/run/media".into()).into_iter().flat_map(|p| { let inner = below(p.clone()); if inner.is_empty() { vec![p] } else { inner } }).chain(below("/mnt".into())).collect();
            cards.sort();
            return Ok(std::env::home_dir().into_iter().chain(cards).chain(["/".into()]).map(|p| (p, true)).collect());
        }
    };
    let rd = std::fs::read_dir(dir).map_err(|e| format!("Can't open this folder: {e}"))?;
    let mut v: Vec<Entry> = rd.flatten().filter_map(|e| {
        let hidden = e.file_name().to_string_lossy().starts_with(['.', '$']);
        let d = e.path().is_dir();
        (!hidden && (d || files)).then(|| (e.path(), d))
    }).take(5000).collect();
    v.sort_by_key(|(p, d)| (!d, p.file_name().map(|n| n.to_string_lossy().to_lowercase())));
    Ok(v)
}

impl Browser {
    pub fn new(id: &'static str, files: bool) -> Self {
        let mut b = Self { id, files, dir: None, entries: vec![], error: None, rx: None, list: List::default() };
        b.go(None);
        b
    }
    fn go(&mut self, dir: Option<PathBuf>) {
        let (tx, rx) = channel();
        let (d, files) = (dir.clone(), self.files);
        std::thread::spawn(move || { let _ = tx.send(listing(d.as_deref(), files)); });
        *self = Self { id: self.id, files, dir, entries: vec![], error: None, rx: Some(rx), list: List::default() };
    }
    /// ROMs can be imported one at a time or as a folder.
    fn can_pick(&self) -> bool { (!self.files || self.id == "import") && self.dir.is_some() && self.error.is_none() }
    fn rows(&self) -> Vec<Row> {
        let mut v = vec![];
        if self.can_pick() { v.push(Row::new("Use this folder", Value::None).icon(Icon::Check)) }
        v.extend(self.entries.iter().map(|(p, d)| {
            let name = p.file_name().map_or_else(|| p.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
            Row::new(name, if *d { Value::Chevron } else { Value::None }).icon(if *d { Icon::Folder } else { Icon::Layers })
        }));
        v
    }
}

impl Screen for Browser {
    fn update(&mut self, _: &mut Ctx) {
        if let Some(r) = self.rx.as_ref().and_then(|r| r.try_recv().ok()) {
            self.rx = None;
            match r { Ok(v) => self.entries = v, Err(e) => self.error = Some(e) }
        }
    }
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        if a == Action::B {
            ctx.sfx(Sfx::Back);
            let Some(d) = self.dir.take() else { return Nav::Pop };
            self.go(d.parent().map(Into::into));
            return Nav::Stay;
        }
        let pick = self.can_pick();
        if let ListEvent::Activate(i) = self.list.handle(&a, &self.rows(), ctx) {
            if pick && i == 0 { ctx.picked = self.dir.clone().map(|d| (self.id, d)); return Nav::Pop }
            if let Some((p, d)) = self.entries.get(i - pick as usize).cloned() {
                if d { self.go(Some(p)) } else { ctx.picked = Some((self.id, p)); return Nav::Pop }
            }
        }
        Nav::Stay
    }
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        dl.rect(SCREEN, 0., Color::BLACK.alpha(0.55));
        let r = Rect::new(360., 100., 1200., 860.);
        panel(dl, ctx, r, RADIUS);
        let title = self.dir.as_ref().map_or("Choose a drive".into(), |d| d.to_string_lossy().into_owned());
        dl.text(Rect::new(r.x + 40., r.y + 24., r.w - 80., 60.), title, 32., Weight::Bold, ctx.theme.text, Align::Left);
        let body = Rect::new(r.x + 24., r.y + 100., r.w - 48., r.h - 124.);
        let note = match (&self.error, self.rx.is_some(), self.entries.is_empty()) {
            (Some(e), ..) => Some(e.as_str()), (_, true, _) => Some("Opening…"), (_, _, true) if !self.can_pick() => Some("Nothing here"), _ => None,
        };
        if let Some(n) = note { dl.text(Rect { h: 80., ..body }, n, BODY, Weight::Medium, ctx.theme.text2, Align::Center) }
        self.list.draw(dl, ctx, body, &self.rows()) | self.rx.is_some()
    }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> { vec![(Button::A, "Open".into()), (Button::B, "Up".into())] }
    fn overlay(&self) -> bool { true }
}
