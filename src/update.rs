//! Updates: the newest release of Atelier on GitHub that this platform can
//! take, its file downloaded and checked, and how it replaces this version
//! (Windows: the .exe swapped; Flatpak: through the portal; macOS: the
//! disk image opened). Nothing personal is sent: GitHub only sees a
//! request for the public list of releases. The dialog is in
//! `app::updates`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ai::models::Progress;
use crate::i18n::{Message, tm};

/// The releases, newest first (drafts are only listed to the owners).
const RELEASES: &str = "https://api.github.com/repos/Shhu/atelier/releases?per_page=30";
/// Where every release can be downloaded by hand.
pub const RELEASES_PAGE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
/// Nothing but the program and its version.
const USER_AGENT: &str = concat!("Atelier/", env!("CARGO_PKG_VERSION"));

/// Longest wait for a connection, for the server's answer, and for the
/// list of releases.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
/// A download reads for at most this long per request, then goes on with a
/// new request from where it stopped: a connection that stalls is noticed
/// (ureq has no timeout between two reads).
const WINDOW: Duration = Duration::from_secs(20);

/// Slowest download (bytes per second) a server without ranges is
/// waited for; slower for [`SLOW`] windows, any download stops.
const MIN_SPEED: u64 = 16 << 10;
/// Windows (see [`WINDOW`]) a download may stay below [`MIN_SPEED`], and
/// (in halves) without receiving anything.
const SLOW: u32 = 3;
const STALL: u32 = 3;
/// How often a blocked read looks whether its download was stopped.
const POLL: Duration = Duration::from_millis(100);
const MAX_REDIRECTS: usize = 5;
/// No release of Atelier comes near it.
pub const MAX_SIZE: u64 = 500 << 20;

/// A version number: major, minor, patch.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    /// "1.2.3" or "v1.2.3"; anything else (a pre-release "1.2.3-beta") is
    /// no version to update to.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text.split('.').map(|p| {
            (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                .then(|| p.parse().ok())
                .flatten()
        });
        let version = Version(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }

    /// This program's version.
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("valid package version")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// How this copy of Atelier was installed, which says what an update is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Platform {
    /// The single .exe, replaced by the new one.
    Windows,
    /// Updated by Flatpak, through its portal.
    Flatpak,
    /// The disk image, opened for the user to drag the app.
    Mac,
    /// Built by hand or packaged by others: the release page only.
    Other,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::Mac
        } else if crate::system::flatpak() {
            Platform::Flatpak
        } else {
            Platform::Other
        }
    }

    /// The release's file for this platform: a release without it isn't
    /// one this platform can take (the macOS one isn't in every release).
    pub fn asset_name(self) -> Option<&'static str> {
        match self {
            Platform::Windows => Some("atelier.exe"),
            Platform::Flatpak => Some("atelier.flatpak"),
            Platform::Mac => Some("atelier-macos.dmg"),
            Platform::Other => None,
        }
    }
}

/// A published release of Atelier.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    /// What changed, as written for the release (Markdown, shown as is).
    pub notes: String,
    /// Its page on GitHub.
    pub page: String,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn asset(&self, platform: Platform) -> Option<&Asset> {
        let name = platform.asset_name()?;
        self.assets.iter().find(|a| a.name == name)
    }
}

/// A file of a release.
#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// "sha256:…", computed by GitHub on upload.
    pub digest: Option<String>,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// The releases in GitHub's answer, drafts, pre-releases and tags that
/// aren't versions left out.
pub fn parse_releases(json: &[u8]) -> Result<Vec<Release>, Message> {
    let releases: Vec<ApiRelease> =
        serde_json::from_slice(json).map_err(|_| tm!("update-error-answer"))?;
    Ok(releases
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            Some(Release {
                version: Version::parse(&r.tag_name)?,
                notes: r.body.unwrap_or_default().replace("\r\n", "\n"),
                // Opened in the browser: only GitHub's, else the list.
                page: match trusted(&r.html_url) {
                    true => r.html_url,
                    false => RELEASES_PAGE.into(),
                },
                assets: r
                    .assets
                    .into_iter()
                    .map(|a| Asset {
                        name: a.name,
                        url: a.browser_download_url,
                        size: a.size,
                        digest: a.digest,
                    })
                    .collect(),
            })
        })
        .collect())
}

/// The newest release past `current` that `platform` can take (it has its
/// file; any release for the platforms that only get the notice).
pub fn newest(releases: &[Release], current: Version, platform: Platform) -> Option<&Release> {
    releases
        .iter()
        .filter(|r| r.version > current)
        .filter(|r| platform.asset_name().is_none() || r.asset(platform).is_some())
        .max_by_key(|r| r.version)
}

/// Gets the list of releases (GitHub's JSON): the network, or a fake one
/// in tests.
pub type Fetch = Arc<dyn Fn() -> Result<Vec<u8>, Message> + Send + Sync>;

/// The real list of releases, from GitHub.
pub fn github() -> Fetch {
    Arc::new(|| {
        // Never any network in tests.
        if cfg!(test) {
            return Err(Message::from("no network in tests"));
        }
        let agent = agent(Some(RESPONSE_TIMEOUT), &Arc::default());
        let headers = [
            ("Accept", "application/vnd.github+json"),
            ("X-GitHub-Api-Version", "2022-11-28"),
        ];
        let response = get(&agent, RELEASES, 0, &headers, trusted).map_err(Failure::message)?;
        response
            .into_body()
            .with_config()
            .limit(8 << 20)
            .read_to_vec()
            .map_err(|e| network(e).message())
    })
}

/// The newest release `platform` can take, if newer than `current`.
pub fn check(fetch: &Fetch, current: Version, platform: Platform) -> Result<Option<Release>, Message> {
    let json = fetch().map_err(|e| tm!("update-error-check", error = e))?;
    let releases = parse_releases(&json).map_err(|e| tm!("update-error-check", error = e))?;
    Ok(newest(&releases, current, platform).cloned())
}

/// Why an update didn't happen.
#[derive(Debug, PartialEq)]
pub enum Failure {
    Cancelled,
    /// This folder can't be written (the app installed for all users): the
    /// new version is for the user to download.
    NotWritable(PathBuf),
    /// Flatpak: the repository doesn't have the new version yet.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    NotYet,
    Failed(Message),
}

impl Failure {
    fn message(self) -> Message {
        match self {
            Failure::Failed(m) => m,
            Failure::Cancelled => tm!("ai-error-download-cancelled"),
            Failure::NotWritable(dir) => tm!("update-error-folder", folder = dir.display().to_string()),
            Failure::NotYet => tm!("update-flatpak-empty"),
        }
    }
}

/// Network error, in words.
fn network(e: impl Into<ureq::Error>) -> Failure {
    use ureq::Error;
    Failure::Failed(match e.into() {
        Error::Timeout(_) | Error::BodyStalled => tm!("ai-error-stalled"),
        Error::HostNotFound | Error::ConnectionFailed | Error::Io(_) => tm!("fx3-ai-error-offline"),
        Error::StatusCode(code) => tm!("fx3-ai-error-status", code = code.to_string()),
        Error::Tls(_) => tm!("fx3-ai-error-secure"),
        e => Message::from(e.to_string()),
    })
}

/// A file could not be written: why, in words.
fn write_error(e: std::io::Error, dir: &Path) -> Failure {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            Failure::NotWritable(dir.to_path_buf())
        }
        _ => Failure::Failed(Message::of(|| crate::i18n::io_error(&e))),
    }
}

/// An address updates may come from: GitHub's, over HTTPS (its downloads
/// are redirected to githubusercontent.com).
pub fn trusted(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // No user name, no other port.
    if host.contains(['@', ':']) {
        return false;
    }
    let host = host.to_ascii_lowercase();
    host == "github.com" || host == "api.github.com" || host.ends_with(".githubusercontent.com")
}

/// An agent whose reads stop within [`POLL`] once `watch` says so.
fn agent(body: Option<Duration>, watch: &Arc<Watch>) -> ureq::Agent {
    use ureq::unversioned::resolver::DefaultResolver;
    use ureq::unversioned::transport::{Connector, DefaultConnector};
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(RESPONSE_TIMEOUT))
        .timeout_recv_body(body)
        .user_agent(USER_AGENT)
        // Followed here, each address checked.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .build();
    let connector = DefaultConnector::default().chain(Watcher(Arc::clone(watch)));
    ureq::Agent::with_parts(config, connector, DefaultResolver::default())
}

/// What a download's guard tells its reads (see [`guard`]).
#[derive(Debug, Default)]
struct Watch {
    /// Stop now: cancelled, or too slow.
    stop: AtomicBool,
    /// Too slow (or stalled).
    slow: AtomicBool,
    /// Bytes received, by every request.
    received: AtomicU64,
}

/// Wraps each connection (last, around TLS) in a [`Watched`].
#[derive(Debug)]
struct Watcher(Arc<Watch>);

type Transport = Box<dyn ureq::unversioned::transport::Transport>;

impl ureq::unversioned::transport::Connector<Transport> for Watcher {
    type Out = Transport;

    fn connect(
        &self,
        _: &ureq::unversioned::transport::ConnectionDetails,
        chained: Option<Transport>,
    ) -> Result<Option<Transport>, ureq::Error> {
        Ok(chained.map(|inner| Box::new(Watched { inner, watch: Arc::clone(&self.0) }) as Transport))
    }
}

/// A connection whose waits for the server are cut in [`POLL`]s, given up
/// once its [`Watch`] says stop: a stalled server is left at once.
#[derive(Debug)]
struct Watched {
    inner: Transport,
    watch: Arc<Watch>,
}

impl ureq::unversioned::transport::Transport for Watched {
    fn buffers(&mut self) -> &mut dyn ureq::unversioned::transport::Buffers {
        self.inner.buffers()
    }

    fn transmit_output(
        &mut self,
        amount: usize,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<(), ureq::Error> {
        self.inner.transmit_output(amount, timeout)
    }

    fn await_input(&mut self, timeout: ureq::unversioned::transport::NextTimeout) -> Result<bool, ureq::Error> {
        let started = Instant::now();
        loop {
            if self.watch.stop.load(Ordering::Relaxed) {
                let stopped = std::io::Error::new(std::io::ErrorKind::Interrupted, "download stopped");
                return Err(ureq::Error::Io(stopped));
            }
            let left = timeout.after.saturating_sub(started.elapsed());
            let slice = left.min(POLL);
            let after = ureq::unversioned::transport::time::Duration::Exact(slice);
            let next = ureq::unversioned::transport::NextTimeout { after, reason: timeout.reason };
            match self.inner.await_input(next) {
                Err(ureq::Error::Timeout(_)) if slice < left => {}
                result => return result,
            }
        }
    }

    fn is_open(&mut self) -> bool {
        self.inner.is_open()
    }

    fn is_tls(&self) -> bool {
        self.inner.is_tls()
    }
}

/// Watches a download until `done`: stops it once cancelled, when
/// nothing came for [`STALL`] half windows, or less than [`MIN_SPEED`]
/// for [`SLOW`] windows.
fn guard(watch: &Watch, progress: &Progress, done: &AtomicBool, window: Duration) {
    let (stall, slow) = (window * STALL / 2, window * SLOW);
    let mut samples = std::collections::VecDeque::new();
    let mut last = (Instant::now(), 0);
    while !done.load(Ordering::Relaxed) {
        let now = Instant::now();
        let received = watch.received.load(Ordering::Relaxed);
        if received != last.1 {
            last = (now, received);
        }
        samples.push_back((now, received));
        while samples.get(1).is_some_and(|&(t, _)| now.duration_since(t) >= slow) {
            samples.pop_front();
        }
        let crawling = samples.front().is_some_and(|&(t, bytes)| {
            let span = now.duration_since(t);
            span >= slow && ((received - bytes) as f64) < MIN_SPEED as f64 * span.as_secs_f64()
        });
        let cancelled = progress.cancel.load(Ordering::Relaxed);
        if cancelled || crawling || now.duration_since(last.0) > stall {
            watch.slow.store(!cancelled, Ordering::Relaxed);
            watch.stop.store(true, Ordering::Relaxed);
            return;
        }
        std::thread::sleep(POLL / 2);
    }
}

/// GET `url` from byte `from`, following redirects only to addresses
/// `trust` accepts.
fn get(
    agent: &ureq::Agent,
    url: &str,
    from: u64,
    headers: &[(&str, &str)],
    trust: fn(&str) -> bool,
) -> Result<ureq::http::Response<ureq::Body>, Failure> {
    let mut url = url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        // Tests only reach their own local server.
        if cfg!(test) && !url.starts_with("http://127.0.0.1:") {
            return Err(Failure::Failed(Message::from("no network in tests")));
        }
        if !trust(&url) {
            return Err(Failure::Failed(tm!("update-error-source")));
        }
        let mut request = agent.get(url.as_str());
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if from > 0 {
            request = request.header("Range", format!("bytes={from}-"));
        }
        let response = request.call().map_err(network)?;
        if !response.status().is_redirection() {
            return Ok(response);
        }
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| Failure::Failed(tm!("update-error-source")))?;
        url = if location.starts_with('/') {
            // On the same server.
            let scheme_host = url.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
            format!("{scheme_host}{location}")
        } else {
            location.to_owned()
        };
    }
    Err(Failure::Failed(tm!("update-error-source")))
}

/// What an update's file must be, checked before downloading it: newer
/// than this version, from GitHub, of a sane size, with its SHA-256.
/// Returns the digest (hexadecimal).
pub fn verify(asset: &Asset, version: Version, current: Version) -> Result<String, Failure> {
    if version <= current {
        return Err(Failure::Failed(tm!("update-error-older")));
    }
    if !trusted(&asset.url) {
        return Err(Failure::Failed(tm!("update-error-source")));
    }
    if asset.size == 0 || asset.size > MAX_SIZE {
        return Err(Failure::Failed(tm!("update-error-size")));
    }
    asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| Failure::Failed(tm!("update-error-no-digest")))
}

/// A file being downloaded, removed unless completed.
struct Partial(PathBuf);

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Downloads `asset` of release `version` to `dest`, checked (see
/// [`verify`]) on the way: only a complete file with its digest ends there.
pub fn download(
    asset: &Asset,
    version: Version,
    current: Version,
    dest: &Path,
    progress: &Progress,
) -> Result<(), Failure> {
    let sha256 = verify(asset, version, current)?;
    fetch_to(&asset.url, asset.size, &sha256, dest, progress, WINDOW, trusted)
}

/// `url` (`size` bytes, `sha256`) to `dest`, through a partial file
/// renamed once checked; requests of `window` at most, each going on from
/// where the last stopped; stopped at once when cancelled, stalled or too
/// slow (see [`guard`]), even in the middle of a read.
fn fetch_to(
    url: &str,
    size: u64,
    sha256: &str,
    dest: &Path,
    progress: &Progress,
    window: Duration,
    trust: fn(&str) -> bool,
) -> Result<(), Failure> {
    let watch = Arc::new(Watch::default());
    let done = AtomicBool::new(false);
    let result = std::thread::scope(|s| {
        s.spawn(|| guard(&watch, progress, &done, window));
        let result = transfer(url, size, sha256, dest, progress, window, trust, &watch);
        done.store(true, Ordering::Relaxed);
        result
    });
    match result {
        Err(_) if progress.cancel.load(Ordering::Relaxed) => Err(Failure::Cancelled),
        Err(_) if watch.slow.load(Ordering::Relaxed) => {
            Err(Failure::Failed(tm!("ai-error-download-interrupted")))
        }
        result => result,
    }
}

/// [`fetch_to`] under `watch`.
#[allow(clippy::too_many_arguments)]
fn transfer(
    url: &str,
    size: u64,
    sha256: &str,
    dest: &Path,
    progress: &Progress,
    window: Duration,
    trust: fn(&str) -> bool,
    watch: &Arc<Watch>,
) -> Result<(), Failure> {
    let dir = dest.parent().unwrap_or(Path::new("."));
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    let partial = Partial(dest.with_file_name(format!("{name}.{}.part", std::process::id())));
    let mut out = std::fs::File::create(&partial.0).map_err(|e| write_error(e, dir))?;
    progress.total.store(size, Ordering::Relaxed);
    progress.downloading.store(true, Ordering::Relaxed);
    // The whole file at a crawl (a server without ranges) still ends; a
    // stalled or crawling one is stopped by the guard.
    let crawl = Duration::from_secs(60 + size / MIN_SPEED);
    let (windowed, whole) = (agent(Some(window), watch), agent(Some(crawl), watch));
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    let mut total = 0u64;
    // Does the server send the rest of a file (HTTP range)? Otherwise, the
    // file is read in one request, without time limit.
    let mut ranges = true;
    while total < size {
        let start = total;
        let response = get(if ranges { &windowed } else { &whole }, url, start, &[], trust)?;
        let resumed = response.status() == 206
            && response
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with(&format!("bytes {start}-")));
        if start > 0 && !resumed {
            // From the start again, in one request without the window (not
            // this answer's, which has it).
            ranges = false;
            total = 0;
            hasher = Sha256::new();
            out = std::fs::File::create(&partial.0).map_err(|e| write_error(e, dir))?;
            continue;
        }
        let start = total;
        let mut reader = response.into_body().into_reader();
        let mut lost = None;
        loop {
            if progress.cancel.load(Ordering::Relaxed) {
                return Err(Failure::Cancelled);
            }
            let n = match reader.read(&mut buffer) {
                Ok(n) => n,
                Err(e) => {
                    lost = Some(e);
                    break;
                }
            };
            if n == 0 {
                break;
            }
            total += n as u64;
            watch.received.fetch_add(n as u64, Ordering::Relaxed);
            if total > size {
                return Err(Failure::Failed(tm!("update-error-damaged")));
            }
            hasher.update(&buffer[..n]);
            out.write_all(&buffer[..n]).map_err(|e| write_error(e, dir))?;
            progress.downloaded.store(total, Ordering::Relaxed);
        }
        // End of the request's time, connection lost or closed early: goes
        // on with another request if this one brought something.
        if total == start || (lost.is_some() && !ranges) {
            return Err(lost.map_or_else(
                || Failure::Failed(tm!("ai-error-download-interrupted")),
                network,
            ));
        }
    }
    out.sync_all().map_err(|e| write_error(e, dir))?;
    drop(out);
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if digest != sha256 {
        return Err(Failure::Failed(tm!("update-error-damaged")));
    }
    rename(&partial.0, dest).map_err(|e| write_error(e, dir))
}

/// `std::fs::rename`, tried again for a moment: on Windows, an antivirus
/// often holds a file that was just written.
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(e) if tries < 8 && e.kind() != std::io::ErrorKind::NotFound => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50 * tries));
            }
            result => return result,
        }
    }
}

/// `exe` with `suffix` added to its name.
fn beside(exe: &Path, suffix: &str) -> PathBuf {
    let name = exe.file_name().unwrap_or_default().to_string_lossy();
    exe.with_file_name(format!("{name}{suffix}"))
}

/// Puts `new` in the place of the running `exe`: the running one is renamed
/// (Windows allows it) to "….old", removed at the next start. If the new
/// one can't take its place, the old one goes back.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn swap(exe: &Path, new: &Path) -> std::io::Result<()> {
    let old = beside(exe, ".old");
    // Left by an update whose old version was still running at the start.
    let _ = std::fs::remove_file(&old);
    rename(exe, &old)?;
    if let Err(e) = rename(new, exe) {
        let _ = rename(&old, exe);
        return Err(e);
    }
    Ok(())
}

/// At every start: what an update left beside the .exe (the replaced
/// version, a download that didn't end).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn clean_up(exe: &Path) {
    for suffix in [".old", ".new"] {
        let _ = std::fs::remove_file(beside(exe, suffix));
    }
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else {
        return;
    };
    let prefix = format!("{}.new.", name.to_string_lossy());
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = entry.file_name();
        let file = file.to_string_lossy();
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > Duration::from_secs(3600));
        if file.starts_with(&prefix) && file.ends_with(".part") && stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// What an update did.
#[derive(Debug, PartialEq)]
pub enum Installed {
    /// The new version runs at the next start (or now, see [`Relaunch`]).
    Replaced(Relaunch),
    /// macOS: the disk image, downloaded and opened.
    DiskImage(PathBuf),
}

/// Installs `release` the way `platform` does (on a worker thread: it
/// downloads).
pub fn install(release: &Release, platform: Platform, progress: &Progress) -> Result<Installed, Failure> {
    let current = Version::current();
    let missing = || Failure::Failed(tm!("update-error-no-file"));
    match platform {
        Platform::Windows => {
            let asset = release.asset(platform).ok_or_else(missing)?;
            let exe = std::env::current_exe()
                .map_err(|e| Failure::Failed(Message::of(|| crate::i18n::io_error(&e))))?;
            let new = beside(&exe, ".new");
            download(asset, release.version, current, &new, progress)?;
            let dir = exe.parent().unwrap_or(Path::new("."));
            swap(&exe, &new).map_err(|e| {
                let _ = std::fs::remove_file(&new);
                write_error(e, dir)
            })?;
            Ok(Installed::Replaced(Relaunch::Exe(exe)))
        }
        Platform::Mac => {
            let asset = release.asset(platform).ok_or_else(missing)?;
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            let dmg = home
                .join("Downloads")
                .join(format!("Atelier {}.dmg", release.version));
            download(asset, release.version, current, &dmg, progress)?;
            std::process::Command::new("open")
                .arg(&dmg)
                .spawn()
                .map_err(|e| Failure::Failed(Message::of(|| crate::i18n::io_error(&e))))?;
            Ok(Installed::DiskImage(dmg))
        }
        Platform::Flatpak => flatpak_update(progress).map(|()| Installed::Replaced(Relaunch::Flatpak)),
        Platform::Other => Err(missing()),
    }
}

#[cfg(target_os = "linux")]
fn flatpak_update(progress: &Progress) -> Result<(), Failure> {
    portal::update(progress)
}

#[cfg(not(target_os = "linux"))]
fn flatpak_update(_: &Progress) -> Result<(), Failure> {
    Err(Failure::Failed(tm!("update-error-no-file")))
}

/// How the new version starts once this one has quit.
#[derive(Clone, Debug, PartialEq)]
pub enum Relaunch {
    /// The .exe, by its full path.
    Exe(PathBuf),
    /// The portal starts the app's newest version.
    Flatpak,
}

#[cfg(not(test))]
static RELAUNCH: std::sync::Mutex<Option<Relaunch>> = std::sync::Mutex::new(None);

#[cfg(not(test))]
fn relaunch<R>(f: impl FnOnce(&mut Option<Relaunch>) -> R) -> R {
    f(&mut RELAUNCH.lock().unwrap_or_else(|e| e.into_inner()))
}

// One per test thread.
#[cfg(test)]
thread_local! {
    static RELAUNCH: std::cell::RefCell<Option<Relaunch>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn relaunch<R>(f: impl FnOnce(&mut Option<Relaunch>) -> R) -> R {
    RELAUNCH.with_borrow_mut(f)
}

/// The window closes for good: `how` starts the new version once the
/// program has ended (see [`relaunch_now`]).
pub fn relaunch_after_exit(how: Relaunch) {
    relaunch(|r| *r = Some(how));
}

/// What [`relaunch_after_exit`] asked, if anything.
#[cfg(test)]
pub fn relaunch_asked() -> Option<Relaunch> {
    relaunch(|r| r.clone())
}

/// Once the window is gone: starts the new version if asked.
pub fn relaunch_now() {
    let Some(how) = relaunch(Option::take) else {
        return;
    };
    let started = match &how {
        Relaunch::Exe(exe) => std::process::Command::new(exe)
            .spawn()
            .map(drop)
            .map_err(|e| Message::of(|| crate::i18n::io_error(&e))),
        #[cfg(target_os = "linux")]
        Relaunch::Flatpak => portal::spawn_latest(),
        #[cfg(not(target_os = "linux"))]
        Relaunch::Flatpak => Ok(()),
    };
    if let Err(e) = started {
        crate::diag::error(tm!("update-log-restart-failed", error = e));
    }
}

/// The user's choices about updates, and the last automatic check.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Checks by itself, at most once a day.
    pub automatic: bool,
    /// Seconds since 1970 of the last automatic check.
    pub last_check: u64,
    /// "Skip This Version": the automatic checks don't show it.
    pub skipped: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            automatic: true,
            last_check: 0,
            skipped: None,
        }
    }
}

/// A day, in seconds.
const DAY: u64 = 24 * 3600;

impl Settings {
    /// Whether an automatic check is due at `now` (seconds since 1970).
    pub fn due(&self, now: u64) -> bool {
        // A clock set back counts as due.
        self.automatic && (now < self.last_check || now - self.last_check >= DAY)
    }

    pub fn skips(&self, version: Version) -> bool {
        self.skipped.as_deref().and_then(Version::parse) == Some(version)
    }
}

/// Seconds since 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Where the settings are kept (shared by every window of Atelier).
pub fn settings_file() -> PathBuf {
    crate::config::dir().join("updates.json")
}

/// The settings in `store` (the defaults if it has none).
pub fn load(store: &mut crate::store::Store) -> Settings {
    match store.read() {
        crate::store::Found::Value(v) => serde_json::from_value(v).unwrap_or_default(),
        _ => {
            // What another window saves meanwhile is merged with them.
            if let Ok(defaults) = serde_json::to_value(Settings::default()) {
                store.adopt(&defaults);
            }
            Settings::default()
        }
    }
}

/// Saves `settings` in `store`, merged with another window's changes;
/// returns what is now kept.
pub fn save(store: &mut crate::store::Store, settings: &Settings) -> Option<Settings> {
    let value = serde_json::to_value(settings).ok()?;
    let merged = store.save(value).ok()?;
    store.adopt(&merged);
    serde_json::from_value(merged).ok()
}

/// The Flatpak portal (org.freedesktop.portal.Flatpak): the app updates
/// itself, and starts its new version, without any permission of its own.
#[cfg(target_os = "linux")]
mod portal {
    use std::collections::HashMap;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::Duration;

    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    use super::{Failure, Progress};
    use crate::i18n::{Message, tm};

    const PORTAL: &str = "org.freedesktop.portal.Flatpak";
    const PATH: &str = "/org/freedesktop/portal/Flatpak";
    const MONITOR: &str = "org.freedesktop.portal.Flatpak.UpdateMonitor";
    /// Spawn's flag: the newest installed version, not this one.
    const SPAWN_LATEST_VERSION: u32 = 2;

    fn failed(e: zbus::Error) -> Failure {
        Failure::Failed(tm!("update-error-portal", error = e.to_string()))
    }

    /// A Progress signal of the update monitor.
    #[derive(Debug, PartialEq)]
    pub(super) enum Step {
        /// Operation `op` of `ops`, at `percent` of it.
        Running { op: u32, ops: u32, percent: u32 },
        /// Nothing to update to.
        Empty,
        Done,
        Failed(String),
    }

    pub(super) fn step(info: &HashMap<String, OwnedValue>) -> Step {
        let number = |key: &str| info.get(key).and_then(|v| v.downcast_ref::<u32>().ok());
        let text = |key: &str| {
            info.get(key)
                .and_then(|v| v.downcast_ref::<&str>().ok().map(str::to_owned))
                .unwrap_or_default()
        };
        match number("status").unwrap_or(0) {
            0 => Step::Running {
                op: number("op").unwrap_or(0),
                ops: number("n_ops").unwrap_or(1).max(1),
                percent: number("progress").unwrap_or(0).min(100),
            },
            1 => Step::Empty,
            2 => Step::Done,
            _ => Step::Failed(match text("error_message") {
                m if m.is_empty() => text("error"),
                m => m,
            }),
        }
    }

    /// Updates the app through the portal, its progress in `progress`.
    pub(super) fn update(progress: &Progress) -> Result<(), Failure> {
        let connection = Connection::session().map_err(failed)?;
        let portal = Proxy::new(&connection, PORTAL, PATH, PORTAL).map_err(failed)?;
        let options: HashMap<&str, Value> = HashMap::new();
        let handle: OwnedObjectPath = portal
            .call("CreateUpdateMonitor", &(options,))
            .map_err(failed)?;
        let monitor =
            Proxy::new(&connection, PORTAL, handle.into_inner(), MONITOR).map_err(failed)?;
        // Listened to before the update starts.
        let signals = monitor.receive_signal("Progress").map_err(failed)?;
        let (send, steps) = mpsc::channel();
        std::thread::spawn(move || {
            for message in signals {
                let Ok((info,)) = message.body().deserialize::<(HashMap<String, OwnedValue>,)>()
                else {
                    continue;
                };
                if send.send(step(&info)).is_err() {
                    break;
                }
            }
        });
        let options: HashMap<&str, Value> = HashMap::new();
        monitor
            .call_method("Update", &("", options))
            .map_err(failed)?;
        progress.total.store(1000, Ordering::Relaxed);
        progress.downloading.store(true, Ordering::Relaxed);
        let result = loop {
            if progress.cancel.load(Ordering::Relaxed) {
                break Err(Failure::Cancelled);
            }
            match steps.recv_timeout(Duration::from_millis(200)) {
                Ok(Step::Running { op, ops, percent }) => {
                    let done = (op.min(ops) as u64 * 100 + percent as u64) * 10 / ops as u64;
                    progress.downloaded.store(done.min(1000), Ordering::Relaxed);
                }
                Ok(Step::Empty) => break Err(Failure::NotYet),
                Ok(Step::Done) => break Ok(()),
                Ok(Step::Failed(why)) => {
                    break Err(Failure::Failed(tm!("update-error-portal", error = why)));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Err(Failure::Failed(tm!("ai-error-download-interrupted")));
                }
            }
        };
        // Cancels an update under way; the listening thread ends with the
        // connection.
        let _ = monitor.call_method("Close", &());
        let _ = connection.close();
        result
    }

    /// Starts the app's newest installed version, in a sandbox of its own.
    pub(super) fn spawn_latest() -> Result<(), Message> {
        let failed = |e: zbus::Error| Message::from(e.to_string());
        let connection = Connection::session().map_err(failed)?;
        let portal = Proxy::new(&connection, PORTAL, PATH, PORTAL).map_err(failed)?;
        // Byte strings, ending with NUL as the portal wants them.
        let bytes = |s: &str| s.bytes().chain([0]).collect::<Vec<u8>>();
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| p.to_str().map(str::to_owned))
            .unwrap_or_else(|| "atelier".to_owned());
        let cwd = std::env::var("HOME").unwrap_or_else(|_| "/".to_owned());
        let fds: HashMap<u32, zbus::zvariant::Fd> = HashMap::new();
        let envs: HashMap<&str, &str> = HashMap::new();
        let options: HashMap<&str, Value> = HashMap::new();
        let _pid: u32 = portal
            .call(
                "Spawn",
                &(
                    bytes(&cwd),
                    vec![bytes(&exe)],
                    fds,
                    envs,
                    SPAWN_LATEST_VERSION,
                    options,
                ),
            )
            .map_err(failed)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    const SAMPLE: &[u8] = include_bytes!("../tests/fixtures/update/releases.json");

    #[test]
    fn versions_compare_by_number() {
        assert_eq!(Version::parse("v0.5.3"), Some(Version(0, 5, 3)));
        assert_eq!(Version::parse("0.10.0"), Some(Version(0, 10, 0)));
        assert!(Version(0, 10, 0) > Version(0, 9, 12));
        assert!(Version(1, 0, 0) > Version(0, 99, 99));
        for bad in ["0.5", "0.5.3.1", "0.5.3-beta", "v", "", "x.y.z", "0..1", "+1.2.3"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert_eq!(Version(1, 2, 3).to_string(), "1.2.3");
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn releases_are_read_from_githubs_answer() {
        let releases = parse_releases(SAMPLE).unwrap();
        // The draft, the pre-release and the tag that isn't a version are
        // left out.
        let versions: Vec<_> = releases.iter().map(|r| r.version).collect();
        assert_eq!(
            versions,
            [Version(0, 6, 1), Version(0, 6, 0), Version(0, 5, 3)]
        );
        let r = &releases[1];
        assert_eq!(r.page, "https://github.com/Shhu/atelier/releases/tag/v0.6.0");
        assert!(r.notes.starts_with("## Atelier 0.6.0\n"), "{:?}", r.notes);
        assert!(!r.notes.contains('\r'));
        let exe = r.asset(Platform::Windows).unwrap();
        assert_eq!(
            exe.url,
            "https://github.com/Shhu/atelier/releases/download/v0.6.0/atelier.exe"
        );
        assert_eq!(exe.size, 61_234_688);
        assert!(exe.digest.as_deref().unwrap().starts_with("sha256:"));
        assert!(parse_releases(b"{\"message\": \"Not Found\"}").is_err());
        // A page elsewhere is never opened: the releases' list instead.
        let elsewhere = String::from_utf8(SAMPLE.to_vec())
            .unwrap()
            .replace("https://github.com/Shhu/atelier/releases/tag/v0.6.0", "file:///etc/passwd");
        let r = &parse_releases(elsewhere.as_bytes()).unwrap()[1];
        assert_eq!(r.page, RELEASES_PAGE);
        assert!(parse_releases(b"[").is_err());
    }

    /// Each platform takes the newest release that has its file: 0.6.1
    /// came without the Mac's.
    #[test]
    fn each_platform_takes_the_newest_release_with_its_file() {
        let releases = parse_releases(SAMPLE).unwrap();
        let pick = |platform, current| newest(&releases, current, platform).map(|r| r.version);
        let current = Version(0, 5, 3);
        assert_eq!(pick(Platform::Windows, current), Some(Version(0, 6, 1)));
        assert_eq!(pick(Platform::Flatpak, current), Some(Version(0, 6, 1)));
        assert_eq!(pick(Platform::Mac, current), Some(Version(0, 6, 0)));
        assert_eq!(pick(Platform::Other, current), Some(Version(0, 6, 1)));
        // Up to date, or newer than every release.
        assert_eq!(pick(Platform::Windows, Version(0, 6, 1)), None);
        assert_eq!(pick(Platform::Mac, Version(0, 6, 0)), None);
        assert_eq!(pick(Platform::Other, Version(1, 0, 0)), None);
        assert_eq!(
            releases[0].asset(Platform::Flatpak).map(|a| a.name.as_str()),
            Some("atelier.flatpak")
        );
        assert_eq!(releases[0].asset(Platform::Other), None);
    }

    #[test]
    fn check_goes_through_the_fetcher() {
        let fetch: Fetch = Arc::new(|| Ok(SAMPLE.to_vec()));
        let found = check(&fetch, Version(0, 6, 0), Platform::Windows).unwrap();
        assert_eq!(found.map(|r| r.version), Some(Version(0, 6, 1)));
        let offline: Fetch = Arc::new(|| Err(Message::from("offline")));
        let error = check(&offline, Version(0, 6, 0), Platform::Windows).unwrap_err();
        assert!(error.english.contains("offline"), "{error:?}");
        // The real one never reaches the network in tests.
        assert!(github()().is_err());
    }

    #[test]
    fn only_github_addresses_are_trusted() {
        for good in [
            "https://github.com/Shhu/atelier/releases/download/v0.6.0/atelier.exe",
            "https://api.github.com/repos/Shhu/atelier/releases",
            "https://release-assets.githubusercontent.com/github-production-release-asset/1?sig=x",
            "https://objects.githubusercontent.com/x",
        ] {
            assert!(trusted(good), "{good}");
        }
        for bad in [
            "http://github.com/Shhu/atelier/releases/download/v0.6.0/atelier.exe",
            "https://github.com.example.com/atelier.exe",
            "https://example.com/github.com/atelier.exe",
            "https://evilgithubusercontent.com/x",
            "https://user@github.com/x",
            "https://github.com:8443/x",
            "ftp://github.com/x",
            "github.com/x",
        ] {
            assert!(!trusted(bad), "{bad}");
        }
    }

    #[test]
    fn a_file_without_digest_too_large_or_older_is_refused() {
        let digest = format!("sha256:{}", "ab".repeat(32));
        let asset = Asset {
            name: "atelier.exe".into(),
            url: "https://github.com/Shhu/atelier/releases/download/v0.6.0/atelier.exe".into(),
            size: 1000,
            digest: Some(digest.clone()),
        };
        let (new, current) = (Version(0, 6, 0), Version(0, 5, 3));
        assert_eq!(verify(&asset, new, current), Ok("ab".repeat(32)));
        let refused = |asset: &Asset, version| match verify(asset, version, current) {
            Err(Failure::Failed(m)) => m.english,
            other => panic!("{other:?}"),
        };
        let english = |key| crate::i18n::tr_en(key, None);
        assert_eq!(refused(&asset, current), english("update-error-older"));
        assert_eq!(refused(&asset, Version(0, 4, 0)), english("update-error-older"));
        let no_digest = Asset { digest: None, ..asset.clone() };
        assert_eq!(refused(&no_digest, new), english("update-error-no-digest"));
        let md5 = Asset { digest: Some(format!("md5:{}", "ab".repeat(16))), ..asset.clone() };
        assert_eq!(refused(&md5, new), english("update-error-no-digest"));
        let short = Asset { digest: Some("sha256:abcd".into()), ..asset.clone() };
        assert_eq!(refused(&short, new), english("update-error-no-digest"));
        let huge = Asset { size: MAX_SIZE + 1, ..asset.clone() };
        assert_eq!(refused(&huge, new), english("update-error-size"));
        let empty = Asset { size: 0, ..asset.clone() };
        assert_eq!(refused(&empty, new), english("update-error-size"));
        let elsewhere = Asset { url: "https://example.com/atelier.exe".into(), ..asset };
        assert_eq!(refused(&elsewhere, new), english("update-error-source"));
    }

    /// Serves `body` on 127.0.0.1: at most `cut` bytes per request (from
    /// the requested range), or a redirect to `/f` from `/r`.
    fn serve(body: Vec<u8>, cut: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let body = body.clone();
                std::thread::spawn(move || answer(stream.unwrap(), &body, cut));
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    fn answer(mut s: TcpStream, body: &[u8], cut: usize) {
        let mut request = Vec::new();
        let mut byte = [0u8];
        while !request.ends_with(b"\r\n\r\n") && s.read(&mut byte).is_ok_and(|n| n == 1) {
            request.push(byte[0]);
        }
        let request = String::from_utf8_lossy(&request).to_lowercase();
        if request.starts_with("get /r ") {
            let _ = write!(s, "HTTP/1.1 302 Found\r\nLocation: /f\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        let start = request
            .lines()
            .find_map(|l| l.strip_prefix("range: bytes="))
            .and_then(|r| r.trim_end_matches('-').parse::<usize>().ok())
            .unwrap_or(0);
        let rest = &body[start..];
        let head = if start > 0 {
            let range = format!("bytes {start}-{}/{}", body.len() - 1, body.len());
            format!("HTTP/1.1 206 Partial Content\r\nContent-Range: {range}\r\n")
        } else {
            "HTTP/1.1 200 OK\r\n".to_owned()
        };
        // Each answer closes its connection: none is reused from the pool.
        let _ = write!(s, "{head}Content-Length: {}\r\nConnection: close\r\n\r\n", rest.len());
        let _ = s.write_all(&rest[..rest.len().min(cut)]);
        let _ = s.flush();
    }

    fn sha256(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    fn parts(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".part"))
            .count()
    }

    /// Streamed through a redirect, cut and resumed, checked: the file
    /// lands whole; a wrong digest or size leaves nothing.
    #[test]
    fn downloads_are_checked_before_they_land() {
        let data: Vec<u8> = (0..300_000).map(|i| (i * 7 % 251) as u8).collect();
        let server = serve(data.clone(), 70_000);
        let dir = crate::testing::test_dir("update-download");
        let dest = dir.join("atelier.exe.new");
        let progress = Progress::default();
        let any = |_: &str| true;
        let url = format!("{server}/r");
        fetch_to(&url, data.len() as u64, &sha256(&data), &dest, &progress, WINDOW, any).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        assert_eq!(progress.fraction(), 1.0);
        assert_eq!(parts(&dir), 0);

        std::fs::remove_file(&dest).unwrap();
        let wrong = sha256(b"something else");
        let result = fetch_to(&url, data.len() as u64, &wrong, &dest, &progress, WINDOW, any);
        let damaged = Failure::Failed(tm!("update-error-damaged"));
        assert_eq!(result, Err(damaged));
        let small = fetch_to(&url, 1000, &sha256(&data), &dest, &progress, WINDOW, any);
        assert!(matches!(small, Err(Failure::Failed(_))), "{small:?}");
        assert!(!dest.exists());
        assert_eq!(parts(&dir), 0);

        // An address refused, even through a redirect.
        let only_f = |url: &str| url.ends_with("/f");
        let refused = fetch_to(&url, 1, &wrong, &dest, &progress, WINDOW, only_f);
        assert_eq!(refused, Err(Failure::Failed(tm!("update-error-source"))));

        let cancelled = Progress::default();
        cancelled.cancel.store(true, Ordering::Relaxed);
        let result = fetch_to(&url, data.len() as u64, &wrong, &dest, &cancelled, WINDOW, any);
        assert_eq!(result, Err(Failure::Cancelled));
        assert_eq!(parts(&dir), 0);
    }

    /// A server without ranges whose answer lasts longer than the
    /// window: the file is read again in one request without it.
    #[test]
    fn a_server_without_ranges_is_read_in_one_request() {
        let data: Vec<u8> = (0..300_000).map(|i| (i * 7 % 251) as u8).collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let body = data.clone();
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let body = body.clone();
                std::thread::spawn(move || {
                    let mut s = stream.unwrap();
                    let mut request = Vec::new();
                    let mut byte = [0u8];
                    while !request.ends_with(b"\r\n\r\n") && s.read(&mut byte).is_ok_and(|k| k == 1) {
                        request.push(byte[0]);
                    }
                    let len = body.len();
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n");
                    // The first answer cut, then the whole file, slowly.
                    if n == 0 {
                        let _ = s.write_all(&body[..70_000]);
                        return;
                    }
                    for chunk in body.chunks(60_000) {
                        let _ = s.write_all(chunk);
                        let _ = s.flush();
                        std::thread::sleep(Duration::from_millis(400));
                    }
                });
            }
        });
        let dir = crate::testing::test_dir("update-no-ranges");
        let dest = dir.join("atelier.exe.new");
        let progress = Progress::default();
        let url = format!("http://127.0.0.1:{port}/f");
        let window = Duration::from_secs(1);
        let any = |_: &str| true;
        fetch_to(&url, data.len() as u64, &sha256(&data), &dest, &progress, window, any).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);
    }

    /// Serves the length of `size` bytes then only `bytes` every `pace`
    /// (never ending if `bytes` is 0), ranges ignored.
    fn trickle(size: usize, first: usize, bytes: usize, pace: Duration) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                std::thread::spawn(move || {
                    let mut s = stream.unwrap();
                    let mut request = Vec::new();
                    let mut byte = [0u8];
                    while !request.ends_with(b"\r\n\r\n") && s.read(&mut byte).is_ok_and(|k| k == 1) {
                        request.push(byte[0]);
                    }
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n");
                    let _ = s.write_all(&vec![7; first]);
                    let _ = s.flush();
                    for _ in 0..600 {
                        std::thread::sleep(pace);
                        if bytes > 0 && (s.write_all(&vec![7; bytes]).is_err() || s.flush().is_err()) {
                            return;
                        }
                    }
                });
            }
        });
        format!("http://127.0.0.1:{port}/f")
    }

    /// A server that stops sending, or sends too slowly, is left after a
    /// few windows (it was waited for 60 s plus 1 s per 16 KB); Cancel
    /// stops a read waiting for it at once (it waited for the window).
    #[test]
    fn stalled_or_crawling_downloads_stop() {
        let dir = crate::testing::test_dir("update-stalled");
        let dest = dir.join("atelier.exe.new");
        let any = |_: &str| true;
        let digest = sha256(b"never");
        let interrupted = Err(Failure::Failed(tm!("ai-error-download-interrupted")));
        let window = Duration::from_millis(200);
        for (bytes, pace) in [(0, Duration::from_secs(1)), (100, Duration::from_millis(50))] {
            let url = trickle(300_000, 70_000, bytes, pace);
            let started = Instant::now();
            let result = fetch_to(&url, 300_000, &digest, &dest, &Progress::default(), window, any);
            assert_eq!(result, interrupted, "{bytes} bytes per {pace:?}");
            assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());
        }
        let url = trickle(300_000, 70_000, 0, Duration::from_secs(1));
        let progress = Progress::default();
        let started = Instant::now();
        let result = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                progress.cancel.store(true, Ordering::Relaxed);
            });
            fetch_to(&url, 300_000, &digest, &dest, &progress, WINDOW, any)
        });
        assert_eq!(result, Err(Failure::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        assert_eq!(parts(&dir), 0);
    }

    /// The running .exe is renamed "….old" and the new one takes its
    /// place; if it can't, the old one is put back.
    #[test]
    fn the_exe_is_swapped_or_put_back() {
        let dir = crate::testing::test_dir("update-swap");
        let exe = dir.join("atelier.exe");
        let new = dir.join("atelier.exe.new");
        std::fs::write(&exe, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        std::fs::write(dir.join("atelier.exe.old"), b"older").unwrap();
        swap(&exe, &new).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(std::fs::read(dir.join("atelier.exe.old")).unwrap(), b"old");
        assert!(!new.exists());

        // The new file is gone: the running one comes back in place.
        let rollback = swap(&exe, &dir.join("missing.new"));
        assert!(rollback.is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
    }

    #[test]
    fn what_an_update_left_is_cleaned_up_at_start() {
        let dir = crate::testing::test_dir("update-clean");
        let exe = dir.join("atelier.exe");
        std::fs::write(&exe, b"exe").unwrap();
        let file = |name: &str, age: u64| {
            let path = dir.join(name);
            let f = std::fs::File::create(&path).unwrap();
            f.set_modified(std::time::SystemTime::now() - Duration::from_secs(age))
                .unwrap();
            path
        };
        let old = file("atelier.exe.old", 0);
        let new = file("atelier.exe.new", 0);
        let stale = file("atelier.exe.new.123.part", 7200);
        let recent = file("atelier.exe.new.456.part", 5);
        let other = file("notes.old", 7200);
        clean_up(&exe);
        assert!(!old.exists() && !new.exists() && !stale.exists());
        assert!(exe.exists() && recent.exists() && other.exists());
    }

    #[test]
    fn automatic_checks_are_once_a_day_and_skip_a_version() {
        let mut s = Settings::default();
        assert!(s.automatic && s.due(1_000_000));
        s.last_check = 1_000_000;
        assert!(!s.due(1_000_000 + DAY - 1));
        assert!(s.due(1_000_000 + DAY));
        assert!(s.due(999_000), "clock set back");
        s.automatic = false;
        assert!(!s.due(1_000_000 + 2 * DAY));
        s.skipped = Some("0.6.0".into());
        assert!(s.skips(Version(0, 6, 0)) && !s.skips(Version(0, 6, 1)));
    }

    /// Kept in their file, merged with another window's.
    #[test]
    fn settings_are_kept() {
        let dir = crate::testing::test_dir("update-settings");
        let path = dir.join("updates.json");
        let mut a = crate::store::Store::new(path.clone(), crate::store::JSON);
        assert_eq!(load(&mut a), Settings::default());
        let mut b = crate::store::Store::new(path.clone(), crate::store::JSON);
        load(&mut b);
        let skipped = Settings { skipped: Some("0.6.0".into()), ..Settings::default() };
        save(&mut a, &skipped).unwrap();
        let checked = Settings { last_check: 42, ..Settings::default() };
        let kept = save(&mut b, &checked).unwrap();
        assert_eq!(kept.skipped.as_deref(), Some("0.6.0"));
        assert_eq!(kept.last_check, 42);
        let mut c = crate::store::Store::new(path, crate::store::JSON);
        assert_eq!(load(&mut c), kept);
    }

    #[test]
    fn relaunch_is_asked_once() {
        relaunch_after_exit(Relaunch::Flatpak);
        assert_eq!(relaunch_asked(), Some(Relaunch::Flatpak));
        relaunch(|r| *r = None);
        assert_eq!(relaunch_asked(), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn portal_progress_is_read() {
        use portal::Step;
        use zbus::zvariant::{OwnedValue, Value};
        let info = |pairs: &[(&str, Value)]| {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), OwnedValue::try_from(v.clone()).unwrap()))
                .collect::<std::collections::HashMap<_, _>>()
        };
        let running = info(&[
            ("status", Value::U32(0)),
            ("op", Value::U32(1)),
            ("n_ops", Value::U32(2)),
            ("progress", Value::U32(40)),
        ]);
        assert_eq!(portal::step(&running), Step::Running { op: 1, ops: 2, percent: 40 });
        assert_eq!(portal::step(&info(&[("status", Value::U32(1))])), Step::Empty);
        assert_eq!(portal::step(&info(&[("status", Value::U32(2))])), Step::Done);
        let failed = info(&[
            ("status", Value::U32(3)),
            ("error", Value::from("org.freedesktop.DBus.Error.Failed")),
            ("error_message", Value::from("needs new permissions")),
        ]);
        assert_eq!(portal::step(&failed), Step::Failed("needs new permissions".into()));
    }
}
