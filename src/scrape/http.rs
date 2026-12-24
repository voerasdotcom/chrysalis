//! The one HTTP agent. Errors never carry a URL: ScreenScraper puts credentials in the query string.
use super::Fail;
use std::{
    io::Cursor,
    path::{Path, PathBuf},
    sync::{OnceLock, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};

const MAX_JSON: u64 = 8 << 20;
const MAX_IMAGE: u64 = 16 << 20;
const MAX_DIMENSION: u32 = 4096;
const RETRIES: u32 = 2;

pub fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .https_only(true)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent(concat!("Chrysalis/", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    })
}

/// Sleeps in slices so a cancel is noticed. False if cancelled.
pub fn pause(d: Duration, cancel: &AtomicBool) -> bool {
    let end = Instant::now() + d;
    loop {
        if cancel.load(Ordering::Relaxed) { return false }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() { return true }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

fn retry_after(header: Option<&str>, attempt: u32) -> Duration {
    Duration::from_secs(header.and_then(|h| h.trim().parse().ok()).unwrap_or(2 << attempt).min(60))
}

/// Send, waiting out 429s. Returns the status and the size-capped body.
pub fn send(
    cancel: &AtomicBool,
    cap: u64,
    request: impl Fn() -> Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<(u16, Vec<u8>), Fail> {
    let fail = |e: ureq::Error| Fail::soft(match e {
        ureq::Error::Timeout(_) => "the request timed out",
        ureq::Error::BodyExceedsLimit(_) => "the reply was too large",
        _ => "network error",
    });
    for attempt in 0.. {
        if cancel.load(Ordering::Relaxed) { return Err(Fail::soft("cancelled")) }
        let mut res = request().map_err(fail)?;
        let status = res.status().as_u16();
        if status == 429 && attempt < RETRIES {
            let wait = retry_after(res.headers().get("retry-after").and_then(|v| v.to_str().ok()), attempt);
            if pause(wait, cancel) { continue }
        }
        let body = res.body_mut().with_config().limit(cap).read_to_vec().map_err(fail)?;
        return Ok((status, body));
    }
    Err(Fail::soft("too many requests"))
}

/// Turn a reply into JSON. 404 is "nothing found"; a rejected key stops the source.
pub fn json((status, body): (u16, Vec<u8>)) -> Result<Option<serde_json::Value>, Fail> {
    match status {
        200..300 => serde_json::from_slice(&body).map(Some).map_err(|_| Fail::soft("unreadable reply")),
        404 => Ok(None),
        401 | 403 => Err(Fail::fatal("the API key was rejected")),
        429 => Err(Fail::fatal("too many requests, try again later")),
        s => Err(Fail::soft(format!("server error {s}"))),
    }
}

pub fn get_json(cancel: &AtomicBool, request: impl Fn() -> Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Option<serde_json::Value>, Fail> {
    json(send(cancel, MAX_JSON, request)?)
}

/// The extension for a real image of sane size, judged by its header and never by the URL.
fn image_ext(data: &[u8]) -> Option<&'static str> {
    use image::ImageFormat as F;
    let reader = image::ImageReader::new(Cursor::new(data)).with_guessed_format().ok()?;
    let ext = match reader.format()? { F::Png => "png", F::Jpeg => "jpg", F::WebP => "webp", F::Gif => "gif", F::Ico => "ico", _ => return None };
    let (w, h) = reader.into_dimensions().ok()?;
    (w > 0 && h > 0 && w <= MAX_DIMENSION && h <= MAX_DIMENSION).then_some(ext)
}

fn save_image(data: &[u8], dir: &Path, stem: &str) -> Result<PathBuf, Fail> {
    let ext = image_ext(data).ok_or_else(|| Fail::soft("a download was not a usable image"))?;
    let path = dir.join(format!("{stem}.{ext}"));
    let tmp = dir.join(format!("{stem}.tmp"));
    std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&tmp, data))
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| { let _ = std::fs::remove_file(&tmp); Fail::soft(format!("could not save an image: {}", e.kind())) })?;
    Ok(path)
}

pub fn download_image(url: &str, dir: &Path, stem: &str, cancel: &AtomicBool) -> Result<PathBuf, Fail> {
    let (status, body) = send(cancel, MAX_IMAGE, || agent().get(url).call())?;
    if status != 200 { return Err(Fail::soft(format!("image download failed ({status})"))) }
    save_image(&body, dir, stem)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_images_of_sane_size_are_saved() {
        let d = tempfile::tempdir().unwrap();
        let png = |w, h| {
            let mut out = Cursor::new(vec![]);
            image::DynamicImage::new_rgb8(w, h).write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        assert!(save_image(&png(2, 3), d.path(), "grid").unwrap().ends_with("grid.png"));
        assert!(save_image(&png(MAX_DIMENSION + 1, 1), d.path(), "wide").is_err());
        assert!(save_image(b"<html>nope</html>", d.path(), "page").is_err());
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[test]
    fn statuses_and_retry_header() {
        assert_eq!(retry_after(Some("7"), 0), Duration::from_secs(7));
        assert_eq!(retry_after(Some("9999"), 0), Duration::from_secs(60));
        assert_eq!(retry_after(None, 1), Duration::from_secs(4));
        assert!(json((404, vec![])).unwrap().is_none());
        assert!(json((401, vec![])).unwrap_err().fatal);
        assert!(!json((500, vec![])).unwrap_err().fatal);
    }
}
