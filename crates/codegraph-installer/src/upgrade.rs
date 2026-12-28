//! `codegraph upgrade` and the update notice, for the single native binary.
//!
//! Ports the version logic of src/upgrade/index.ts and the background check of
//! src/upgrade/update-check.ts. An upgrade re-runs the same installer script a first
//! install uses (install-rust.ps1 / install-rust.sh), pinned to the target release, so
//! download, checksum and PATH handling never drift between install and upgrade. The
//! network goes through `curl` (shipped with Windows 10+, macOS and Linux) rather than a TLS
//! stack in the binary.
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering},
        Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The GitHub repository releases come from.
pub const REPO: &str = "UntaDotMy/codegraphV";
/// The branch the installer scripts are served from: the one releases are tagged from.
pub const INSTALLER_BRANCH: &str = "main";

/// The installer script an upgrade re-runs.
pub fn installer_url(windows: bool) -> String {
    let file = if windows { "install-rust.ps1" } else { "install-rust.sh" };
    format!("https://raw.githubusercontent.com/{REPO}/{INSTALLER_BRANCH}/{file}")
}

/// Release-archive platform (`codegraphV-<tag>-<platform>`) for an OS/architecture pair; `None` fails closed.
/// @param os - `std::env::consts::OS` value. @param arch - `std::env::consts::ARCH` value.
pub fn release_platform(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("windows", "x86_64") => Some("windows-x64"),
        ("windows", "aarch64") => Some("windows-arm64"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("macos", "x86_64") => Some("macos-x64"),
        ("macos", "aarch64") => Some("macos-arm64"),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Versions (pure)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Semver {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

/// `v1.2.3`, `1.2.3-rc.1`: the leading version of the trimmed string (not end-anchored, as
/// the TS regex `^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?`).
pub fn parse_semver(version: &str) -> Option<Semver> {
    fn number(rest: &mut &str) -> Option<u64> {
        let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let n = rest.get(..end).filter(|d| !d.is_empty())?.parse().ok()?;
        *rest = &rest[end..];
        Some(n)
    }
    let trimmed = version.trim();
    let mut rest = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let major = number(&mut rest)?;
    rest = rest.strip_prefix('.')?;
    let minor = number(&mut rest)?;
    rest = rest.strip_prefix('.')?;
    let patch = number(&mut rest)?;
    let pre = rest.strip_prefix('-').and_then(|p| {
        let end = p
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-'))
            .unwrap_or(p.len());
        (end > 0).then(|| p[..end].to_string())
    });
    Some(Semver { major, minor, patch, pre })
}

/// `a` against `b`; None when either is not a version.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let (sa, sb) = (parse_semver(a)?, parse_semver(b)?);
    let core = (sa.major, sa.minor, sa.patch).cmp(&(sb.major, sb.minor, sb.patch));
    if core != Ordering::Equal {
        return Some(core);
    }
    // A prerelease is "less than" its release (1.0.0-rc < 1.0.0).
    Some(match (&sa.pre, &sb.pre) {
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(x), Some(y)) => compare_prerelease(x, y),
        (None, None) => Ordering::Equal,
    })
}

/// SemVer 2.0.0 §11: dot-separated identifiers; numeric identifiers compare numerically and
/// rank below alphanumeric ones; a shorter identifier list ranks below a longer one that
/// starts with it (`rc` < `rc.1`). `rc.2` < `rc.10`, which a lexical comparison gets wrong.
fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut left = a.split('.');
    let mut right = b.split('.');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let order = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

/// Whether `latest` is newer than `current`; differing unparseable strings count as an update
/// so a dev build is never stuck.
pub fn is_update_available(current: &str, latest: &str) -> bool {
    match compare_versions(latest, current) {
        Some(order) => order == Ordering::Greater,
        None => normalize_version(current) != normalize_version(latest),
    }
}

/// `0.9.9` / `v0.9.9` → `v0.9.9` (release tags are v-prefixed).
pub fn normalize_version(v: &str) -> String {
    let t = v.trim();
    if t.starts_with('v') {
        t.to_string()
    } else {
        format!("v{t}")
    }
}

/// `v0.9.9` → `0.9.9`.
pub fn strip_v(v: &str) -> String {
    let t = v.trim();
    t.strip_prefix('v').unwrap_or(t).to_string()
}

/// The release tag in the `Location` GitHub answers `/releases/latest` with.
pub fn parse_latest_tag_from_location(location: &str) -> Option<String> {
    let at = location.find("/releases/tag/")? + "/releases/tag/".len();
    let tail = &location[at..];
    let end = tail.find(['/', '?', '#']).unwrap_or(tail.len());
    let tag = percent_decode(tail[..end].trim());
    (!tag.is_empty()).then_some(tag)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| s.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A canonical `vX.Y.Z[-pre]` rebuilt from the parsed fields, or None. Only this may reach
/// agent-visible text: the raw value comes from the network through an on-disk cache.
pub fn canonical_version_tag(v: &str) -> Option<String> {
    let s = parse_semver(v)?;
    Some(match s.pre {
        Some(pre) => format!("v{}.{}.{}-{pre}", s.major, s.minor, s.patch),
        None => format!("v{}.{}.{}", s.major, s.minor, s.patch),
    })
}

/// The re-index reminder shown after an upgrade. Incremental sync re-extracts only changed
/// files, so it does not apply a new engine's extraction to unchanged source (A14).
pub fn reindex_advisory() -> String {
    [
        "Your existing project indexes keep working, but were built by the previous version.",
        "To pick up this version's extraction improvements, rebuild each project:",
        "  codegraphV index    # full rebuild",
        "(`codegraphV status` flags any index that predates the engine you're running.)",
    ]
    .join("\n")
}

// ---------------------------------------------------------------------------
// Latest release (network, through curl)
// ---------------------------------------------------------------------------

fn curl(args: &[&str]) -> Option<String> {
    let out = Command::new("curl")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The latest release tag. Primary: the `Location` of `github.com/<repo>/releases/latest` (no
/// rate limit); fallback: the API's `tag_name` (60 requests an hour per IP unauthenticated).
pub fn resolve_latest_version(timeout_secs: u64) -> Result<String, String> {
    let max_time = timeout_secs.to_string();
    let page = format!("https://github.com/{REPO}/releases/latest");
    if let Some(headers) = curl(&["-sS", "-I", "--max-time", &max_time, "-A", "codegraph-upgrade", &page]) {
        for line in headers.lines() {
            if let Some((name, value)) = line.split_once(':') {
                if name.trim().eq_ignore_ascii_case("location") {
                    if let Some(tag) = parse_latest_tag_from_location(value.trim()) {
                        return Ok(normalize_version(&tag));
                    }
                }
            }
        }
    }
    let api = format!("https://api.github.com/repos/{REPO}/releases/latest");
    if let Some(body) = curl(&[
        "-sS",
        "--max-time",
        &max_time,
        "-A",
        "codegraph-upgrade",
        "-H",
        "Accept: application/vnd.github+json",
        &api,
    ]) {
        if let Some(tag) = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("tag_name").and_then(|t| t.as_str()).map(String::from))
            .filter(|t| !t.is_empty())
        {
            return Ok(normalize_version(&tag));
        }
    }
    Err("could not resolve the latest version from GitHub. Check your network (curl is needed), or pin a version: `codegraphV upgrade <version>`.".into())
}

// ---------------------------------------------------------------------------
// Update notice (background check, on-disk cache)
// ---------------------------------------------------------------------------

/// Re-check the release feed after this long (successful checks).
pub const UPDATE_CHECK_TTL_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
/// Back off this long after a failed check (offline, rate-limited).
pub const UPDATE_CHECK_FAILURE_BACKOFF_MS: f64 = 60.0 * 60.0 * 1000.0;
const UPDATE_CHECK_NETWORK_TIMEOUT_SECS: u64 = 5;
const NOTICE_MEMO_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckCache {
    pub last_attempt_at: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_success_at: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
}

fn env_truthy(raw: Option<String>) -> bool {
    raw.is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false"))
}

/// The check is off entirely — no network call, no notice — under CODEGRAPHV_NO_UPDATE_CHECK
/// or DO_NOT_TRACK.
pub fn update_check_disabled(env: &dyn Fn(&str) -> Option<String>) -> bool {
    env_truthy(env("CODEGRAPHV_NO_UPDATE_CHECK")) || env_truthy(env("DO_NOT_TRACK"))
}

/// `~/.codegraph`, where the cache lives.
pub fn default_state_dir() -> Option<PathBuf> {
    codegraph_types::paths::home_dir().map(|h| h.join(".codegraphV"))
}

/// Not the TS `update-check.json`: that one names npm versions (v1.6.x), and a machine switched
/// from the npm codegraph still has it.
pub fn update_check_cache_path(dir: &Path) -> PathBuf {
    dir.join("update-check-rust.json")
}

pub fn read_update_check_cache(dir: &Path) -> Option<UpdateCheckCache> {
    let raw = std::fs::read_to_string(update_check_cache_path(dir)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn write_update_check_cache(dir: &Path, cache: &UpdateCheckCache) {
    // Fail silent: a read-only home must not break the server.
    let _ = std::fs::create_dir_all(dir);
    if let Ok(text) = serde_json::to_string(cache) {
        let _ = std::fs::write(update_check_cache_path(dir), text);
    }
}

/// The one sentence every surface (stderr, initialize, status) shows.
pub fn format_update_notice(current: &str, latest: &str) -> String {
    format!("CodeGraphV {latest} is available (this server is running {current}). Update with `codegraphV upgrade`.")
}

fn notice_from(cache: Option<&UpdateCheckCache>, current: &str) -> Option<String> {
    let latest = canonical_version_tag(cache?.latest.as_deref()?)?;
    let current = canonical_version_tag(current)?;
    is_update_available(&current, &latest).then(|| format_update_notice(&current, &latest))
}

fn cache_is_fresh(cache: Option<&UpdateCheckCache>, now_ms: f64) -> bool {
    let Some(cache) = cache else { return false };
    if cache.last_success_at.is_some_and(|t| now_ms - t < UPDATE_CHECK_TTL_MS) {
        return true;
    }
    now_ms - cache.last_attempt_at < UPDATE_CHECK_FAILURE_BACKOFF_MS
}

/// Bring the cache up to date (the network only past the TTL / backoff) and return the
/// notice. A failed check starts the backoff but keeps the last known release.
pub fn refresh_update_check(
    dir: &Path,
    now_ms: f64,
    current: &str,
    resolve_latest: impl FnOnce() -> Result<String, String>,
) -> Option<String> {
    let cached = read_update_check_cache(dir);
    if cache_is_fresh(cached.as_ref(), now_ms) {
        return notice_from(cached.as_ref(), current);
    }
    let next = match resolve_latest().ok().and_then(|tag| canonical_version_tag(&tag)) {
        Some(latest) => UpdateCheckCache {
            last_attempt_at: now_ms,
            last_success_at: Some(now_ms),
            latest: Some(latest),
        },
        None => UpdateCheckCache {
            last_attempt_at: now_ms,
            last_success_at: cached.as_ref().and_then(|c| c.last_success_at),
            latest: cached.and_then(|c| c.latest),
        },
    };
    write_update_check_cache(dir, &next);
    notice_from(Some(&next), current)
}

/// The clock the update check and auto-upgrade decisions read, in milliseconds
/// since the Unix epoch.
pub fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

struct NoticeMemo {
    checked: Instant,
    current: String,
    notice: Option<String>,
}

static NOTICE_MEMO: Mutex<Option<NoticeMemo>> = Mutex::new(None);
static REFRESHING: AtomicBool = AtomicBool::new(false);

/// Release a refresh claim even when the thread cannot start or unwinds.
struct RefreshClaim<'a>(&'a AtomicBool);

impl Drop for RefreshClaim<'_> {
    fn drop(&mut self) {
        self.0.store(false, AtomicOrdering::SeqCst);
    }
}

/// Refresh without blocking initialization.
/// @param dir: cache directory. @param current: running version. @param then: notice callback.
fn spawn_refresh(dir: PathBuf, current: String, then: impl FnOnce(Option<String>) + Send + 'static) {
    if REFRESHING.swap(true, AtomicOrdering::SeqCst) {
        return;
    }
    let claim = RefreshClaim(&REFRESHING);
    let _ = std::thread::Builder::new().name("codegraph-update-check".into()).spawn(move || {
        let notice = refresh_update_check(&dir, now_ms(), &current, || {
            resolve_latest_version(UPDATE_CHECK_NETWORK_TIMEOUT_SECS)
        });
        if let Ok(mut memo) = NOTICE_MEMO.lock() {
            *memo = Some(NoticeMemo { checked: Instant::now(), current, notice: notice.clone() });
        }
        drop(claim);
        then(notice);
    });
}

/// Return the cached notice and refresh stale results in the background.
/// @param current: running version.
pub fn get_update_notice(current: &str) -> Option<String> {
    if update_check_disabled(&process_env) {
        return None;
    }
    if let Ok(memo) = NOTICE_MEMO.lock() {
        if let Some(entry) = memo.as_ref() {
            if entry.current == current && entry.checked.elapsed() < NOTICE_MEMO_TTL {
                return entry.notice.clone();
            }
        }
    }
    let dir = default_state_dir()?;
    let started = Instant::now();
    let cached = read_update_check_cache(&dir);
    let value = notice_from(cached.as_ref(), current);
    if let Ok(mut memo) = NOTICE_MEMO.lock() {
        if memo.as_ref().is_none_or(|entry| entry.checked < started) {
            *memo = Some(NoticeMemo { checked: started, current: current.to_owned(), notice: value.clone() });
        }
    }
    if !cache_is_fresh(cached.as_ref(), now_ms()) {
        spawn_refresh(dir, current.to_string(), |_| {});
    }
    value
}

/// Server start-up: refresh in the background and, when an update exists, print one stderr
/// line (never stdout — that is the MCP channel). Never blocks, never fails.
pub fn check_for_update_in_background(current: &str) {
    if update_check_disabled(&process_env) {
        return;
    }
    let Some(dir) = default_state_dir() else { return };
    spawn_refresh(dir, current.to_string(), |notice| {
        if let Some(notice) = notice {
            eprintln!("[CodeGraphV] {}", notice.trim_start_matches("CodeGraphV "));
        }
    });
}

/// The notice appended to the MCP initialize instructions. `seamless_upgrade` is true
/// only when auto-upgrade is opted in, this session can actually restart into the new
/// binary (a daemon hand-off or the in-process exec self-restart), and the known newer
/// release is not one a rollback suppressed (see [`seamless_upgrade_claim`]): only then
/// may the instructions claim the engine swaps over without reconnecting. Otherwise the
/// server keeps the old binary until the user upgrades, so it gets the plain notice.
pub fn initialize_instructions(base: &str, notice: Option<&str>, seamless_upgrade: bool) -> String {
    match notice {
        None => base.to_string(),
        Some(notice) => {
            if seamless_upgrade {
                format!(
                    "{base}\n\n---\n{notice} Auto-upgrade is on, so this server installs the new version itself at an idle moment and the engine swaps over without reconnecting — no action is needed."
                )
            } else {
                format!(
                    "{base}\n\n---\n{notice} This server keeps running the old version until the user upgrades — mention it when convenient; do not run the upgrade yourself."
                )
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Auto-upgrade (opt-in, Phase 1 of the seamless update)
// ---------------------------------------------------------------------------

/// `CODEGRAPHV_AUTO_UPGRADE=1` opts in. Default off: without it the server keeps the old
/// version and the agent is told not to upgrade. The update check's own off switches
/// (`CODEGRAPHV_NO_UPDATE_CHECK`, `DO_NOT_TRACK`) switch auto-upgrade off too.
/// How often the daemon and in-process serve loops re-check the auto-upgrade trigger
/// at idle moments, so a refreshed update cache is acted on without waiting for the
/// next initialize. The attempt claim makes concurrent checks spawn at most once.
pub const AUTO_UPGRADE_IDLE_CHECK_INTERVAL: Duration = Duration::from_secs(60);

pub fn auto_upgrade_enabled(env: &dyn Fn(&str) -> Option<String>) -> bool {
    env_truthy(env("CODEGRAPHV_AUTO_UPGRADE")) && !update_check_disabled(env)
}

/// Whether the seamless upgrade may be triggered for a session: auto-upgrade opted in
/// AND the session can actually restart into the new binary. That restart is the
/// daemon hand-off for a daemon-hosted session, or the ExeWatch exec self-restart for
/// an in-process session; the caller passes whichever capability it really has, so a
/// session with no restart path neither claims a swap nor triggers one nobody would
/// hand over to.
pub fn seamless_upgrade_available(
    env: &dyn Fn(&str) -> Option<String>,
    restart_available: bool,
) -> bool {
    restart_available && auto_upgrade_enabled(env)
}

/// Whether the initialize instructions may claim the seamless upgrade for `current`
/// at `now` (milliseconds since the Unix epoch): [`seamless_upgrade_available`] and
/// the trigger ([`maybe_auto_upgrade_with`]) would actually run for the newer
/// release the background check already found. That means the cache naming it is
/// still fresh (a stale cache waits for a refresh instead of upgrading), the tag is
/// not suppressed by a rollback, its one-attempt-per-day cooldown is due, and no
/// process has already taken today's attempt claim for it. Anything else gets the
/// plain notice instead of a claim of an automatic swap that will not happen. This
/// only reads: it never takes the claim itself, so checking cannot burn the day's
/// attempt.
pub fn seamless_upgrade_claim(
    env: &dyn Fn(&str) -> Option<String>,
    restart_available: bool,
    current: &str,
    state_dir: Option<&Path>,
    now: f64,
) -> bool {
    if !seamless_upgrade_available(env, restart_available) {
        return false;
    }
    let Some(dir) = state_dir else {
        return false;
    };
    let cached = read_update_check_cache(dir);
    if !cache_is_fresh(cached.as_ref(), now) {
        return false;
    }
    let Some(tag) = cached
        .as_ref()
        .and_then(|cache| latest_update_available_in(cache, current))
    else {
        return false;
    };
    if !matches!(auto_upgrade_tag_suppressed(dir, &tag), Ok(false)) {
        return false;
    }
    let last = read_auto_upgrade_attempt(dir);
    if !auto_upgrade_due(
        last.as_ref().map(|(tag, at)| (tag.as_str(), *at)),
        &tag,
        now,
    ) {
        return false;
    }
    // A claim already taken for this tag (today's bucket, or a neighbouring one
    // still recent enough for the trigger to yield to) means another process owns
    // today's attempt: this session's trigger would lose and spawn nothing.
    let day = claim_day(now);
    for neighbour in [day - 1, day, day + 1] {
        let path = auto_upgrade_claim_path_for_day(dir, &tag, neighbour);
        if path.exists() && claim_is_recent(&path, now) {
            return false;
        }
    }
    true
}

/// The tags a rollback suppressed: one canonical tag per line, appended by
/// `codegraphV upgrade --rollback` for the version it rolled back from. Suppression is
/// persistent and has no expiry — unlike the one-attempt-per-tag-per-day cooldown, a
/// suppressed tag is never auto-installed again, however much time passes; only a
/// different, newer tag (or a manual `codegraphV upgrade <tag>`) moves past it. It
/// lives in its own file so recording an attempt for another tag cannot erase it.
pub fn auto_upgrade_suppressed_path(dir: &Path) -> PathBuf {
    dir.join("auto-upgrade-suppressed.txt")
}

/// The suppressed tags. A missing file is an empty list; a file that cannot be read or
/// holds a line that is not a version is an error, and callers fail closed (no
/// auto-upgrade, no seamless claim) rather than risk reinstalling a rolled-back
/// release because its record was damaged.
pub fn read_suppressed_auto_upgrade_tags(dir: &Path) -> Result<Vec<String>, String> {
    let raw = match std::fs::read_to_string(auto_upgrade_suppressed_path(dir)) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!(
                "could not read {} ({error})",
                auto_upgrade_suppressed_path(dir).display()
            ))
        }
    };
    let mut tags: Vec<String> = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let tag = canonical_version_tag(line).ok_or_else(|| {
            format!(
                "{} is corrupt (\"{line}\" is not a version tag)",
                auto_upgrade_suppressed_path(dir).display()
            )
        })?;
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    Ok(tags)
}

/// Record `tag` as suppressed by a rollback, returning its canonical form. Append-only,
/// so concurrent rollbacks of different tags cannot lose each other's record, and
/// recording the same tag twice is a no-op.
pub fn record_suppressed_auto_upgrade_tag(dir: &Path, tag: &str) -> Result<String, String> {
    let canonical = canonical_version_tag(tag)
        .ok_or_else(|| format!("\"{tag}\" is not a version tag"))?;
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("could not create {} ({error})", dir.display()))?;
    if read_suppressed_auto_upgrade_tags(dir)?.contains(&canonical) {
        return Ok(canonical);
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(auto_upgrade_suppressed_path(dir))
        .map_err(|error| {
            format!(
                "could not open {} ({error})",
                auto_upgrade_suppressed_path(dir).display()
            )
        })?;
    // One write for the whole line, so a concurrent reader never sees a torn tag.
    file.write_all(format!("{canonical}\n").as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|error| {
            format!(
                "could not write {} ({error})",
                auto_upgrade_suppressed_path(dir).display()
            )
        })?;
    Ok(canonical)
}

/// Whether `tag` is suppressed by an earlier rollback. See
/// [`read_suppressed_auto_upgrade_tags`] for the fail-closed error case.
pub fn auto_upgrade_tag_suppressed(dir: &Path, tag: &str) -> Result<bool, String> {
    let Some(canonical) = canonical_version_tag(tag) else {
        return Ok(false);
    };
    Ok(read_suppressed_auto_upgrade_tags(dir)?.contains(&canonical))
}

/// The record of the last auto-upgrade attempt: the tag it tried and when.
pub fn auto_upgrade_attempt_path(dir: &Path) -> PathBuf {
    dir.join("auto-upgrade-attempt.json")
}

pub fn read_auto_upgrade_attempt(dir: &Path) -> Option<(String, f64)> {
    let raw = std::fs::read_to_string(auto_upgrade_attempt_path(dir)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    Some((value["tag"].as_str()?.to_string(), value["at"].as_f64()?))
}

static ATTEMPT_RECORD_COUNTER: AtomicU64 = AtomicU64::new(0);

/// @param dir: the folder the record is kept in; @param tag: the release tried; @param now_ms: the time, in milliseconds.
pub fn record_auto_upgrade_attempt(dir: &Path, tag: &str, now_ms: f64) {
    // Fail silent: a read-only home must not break the server. Written to a unique
    // temp file and renamed, so a concurrent reader never sees a torn record and
    // mistakes it for "no attempt yet".
    let _ = std::fs::create_dir_all(dir);
    let text = serde_json::json!({"tag": tag, "at": now_ms}).to_string();
    let unique = ATTEMPT_RECORD_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
    let tmp = dir.join(format!(
        ".auto-upgrade-attempt-{}-{unique}.tmp",
        std::process::id()
    ));
    if std::fs::write(&tmp, &text).is_ok()
        && std::fs::rename(&tmp, auto_upgrade_attempt_path(dir)).is_err() {
            let _ = std::fs::remove_file(&tmp);
            let _ = std::fs::write(auto_upgrade_attempt_path(dir), text);
        }
}

/// One attempt per tag per day: a new tag is always due; the same tag is due again only
/// after the update-check TTL, so a failed upgrade is retried tomorrow, not on every request.
pub fn auto_upgrade_due(last: Option<(&str, f64)>, tag: &str, now_ms: f64) -> bool {
    match last {
        None => true,
        Some((last_tag, at)) => last_tag != tag || now_ms - at >= UPDATE_CHECK_TTL_MS,
    }
}

fn claim_tag_name(tag: &str) -> String {
    tag.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn claim_day(now_ms: f64) -> i64 {
    (now_ms / UPDATE_CHECK_TTL_MS).floor() as i64
}

fn auto_upgrade_claim_path_for_day(dir: &Path, tag: &str, day: i64) -> PathBuf {
    dir.join(format!(
        "auto-upgrade-claim-{}-{day}.json",
        claim_tag_name(tag)
    ))
}

/// The atomic claim file for one tag on one day: exactly one process creates it, and
/// only that process may spawn the upgrade for that tag that day.
pub fn auto_upgrade_claim_path(dir: &Path, tag: &str, now_ms: f64) -> PathBuf {
    auto_upgrade_claim_path_for_day(dir, tag, claim_day(now_ms))
}

/// Whether a neighbouring day's claim is recent enough to yield to: a claim whose
/// timestamp is within a day of `now_ms` (either way, for clocks straddling midnight),
/// or one that cannot be read at all — yielding is bounded, because tomorrow it is no
/// longer a neighbour.
fn claim_is_recent(path: &Path, now_ms: f64) -> bool {
    let at = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|value| value["at"].as_f64());
    match at {
        Some(at) => (now_ms - at).abs() < UPDATE_CHECK_TTL_MS,
        None => true,
    }
}

/// Claim the one auto-upgrade attempt for `tag` today, atomically: `create_new` on the
/// per-tag-per-day claim file, so concurrent sessions and processes produce exactly
/// one winner and every loser returns false without spawning. The rolling
/// one-per-day cooldown is [`auto_upgrade_due`] on the attempt record; the claim is
/// what makes that decision race-free, and the neighbouring-day check covers two
/// processes whose clocks straddle midnight into different day buckets (the later
/// claim yields and removes itself, so the next idle moment can retry — no permanent
/// deadlock). A winner that crashes after claiming blocks only that tag for that day:
/// tomorrow's bucket is a fresh claim. False also when the state directory cannot be
/// written: without a claim there is no safe spawn.
pub fn claim_auto_upgrade_attempt(dir: &Path, tag: &str, now_ms: f64) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let day = claim_day(now_ms);
    let path = auto_upgrade_claim_path_for_day(dir, tag, day);
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(file) => file,
        Err(_) => return false,
    };
    let text = serde_json::json!({"tag": tag, "at": now_ms, "pid": std::process::id()}).to_string();
    if file.write_all(text.as_bytes()).and_then(|()| file.sync_all()).is_err() {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return false;
    }
    drop(file);
    for neighbour in [day - 1, day + 1] {
        let other = auto_upgrade_claim_path_for_day(dir, tag, neighbour);
        if other.exists() && claim_is_recent(&other, now_ms) {
            let _ = std::fs::remove_file(&path);
            return false;
        }
    }
    // Bound the claim files: this tag's claims from before yesterday can no longer
    // be yielded to, so they are dead weight.
    let prefix = format!("auto-upgrade-claim-{}-", claim_tag_name(tag));
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(claim_day) = name
                .strip_prefix(prefix.as_str())
                .and_then(|rest| rest.strip_suffix(".json"))
                .and_then(|day| day.parse::<i64>().ok())
            else {
                continue;
            };
            if claim_day < day - 1 {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    true
}

/// The newer release the background check already found, from the on-disk cache. Never
/// touches the network: the check refreshes the cache on its own cadence.
pub fn latest_update_available(dir: &Path, current: &str) -> Option<String> {
    latest_update_available_in(&read_update_check_cache(dir)?, current)
}

fn latest_update_available_in(cache: &UpdateCheckCache, current: &str) -> Option<String> {
    let latest = canonical_version_tag(cache.latest.as_deref()?)?;
    let current = canonical_version_tag(current)?;
    is_update_available(&current, &latest).then_some(latest)
}

/// Start a program detached: no wait, stdio discarded, and out of this process's group,
/// so a group SIGINT/SIGTERM (or a closing console) cannot kill a mid-swap upgrade — the
/// upgrade is lost and retried tomorrow, not corrupted, but it need not be lost at all.
/// Unix: its own process group (`process_group(0)`); Windows: `DETACHED_PROCESS`, no
/// console. False when it cannot even start.
pub fn spawn_program(program: &Path, args: &[&str]) -> bool {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS: no console, so console control events never reach it.
        command.creation_flags(0x0000_0008);
    }
    command.spawn().is_ok()
}

/// Everything `maybe_auto_upgrade` reads from the outside world, injected so the trigger
/// is testable without the real home directory, clock, or a spawned process.
pub struct AutoUpgradeDeps<'a> {
    /// `std::env::var`-style lookup; decides the opt-in and the off switches.
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// `~/.codegraphV`, where the update cache, attempt claim and suppression list live.
    pub state_dir: Option<&'a Path>,
    /// This binary's live install path, re-run as `upgrade <tag>`: the path the
    /// caller's binary watch was built from at start, never a fresh `current_exe()`
    /// (after a replace-by-rename that points at the deleted inode on Linux).
    pub exe: &'a Path,
    /// The clock, in milliseconds since the Unix epoch.
    pub now: f64,
    /// `spawn_program`: starts the upgrade detached.
    pub spawn: &'a dyn Fn(&Path, &[&str]) -> bool,
    /// Kicks a background refresh of the update cache when it is stale, so the next idle
    /// moment sees a fresh tag instead of a possibly superseded one.
    pub kick_refresh: &'a dyn Fn(&Path, &str),
}

/// The auto-upgrade decision, with every outside input injected (see [`AutoUpgradeDeps`]):
/// when the opt-in is on and the background check has already found a newer release, run
/// `codegraphV upgrade <tag>` detached, once per tag per day. A tag a rollback
/// suppressed is skipped outright — immediately, after a restart and after the daily
/// cooldown alike — while a different newer tag remains due. The installer replaces the
/// binary by rename; the daemon notices within 2–4 s — two 2 s polls must agree the
/// stamp is stable, then a sync in flight drains — and hands the sessions to the new
/// binary, and an in-process server exec-restarts into it on the same poll. Never
/// blocks, never fails the server. True when an upgrade was started.
///
/// Known limit: the tag comes from the background check's cache. A stale cache waits
/// for a refresh (below), but a fresh cache can still name a release a newer one has
/// since superseded; that tag is installed first and the next check and idle moment
/// then move to the newer one.
pub fn maybe_auto_upgrade_with(current: &str, deps: AutoUpgradeDeps<'_>) -> bool {
    if !auto_upgrade_enabled(deps.env) {
        return false;
    }
    let Some(dir) = deps.state_dir else {
        return false;
    };
    let cached = read_update_check_cache(dir);
    if !cache_is_fresh(cached.as_ref(), deps.now) {
        // A stale cache may name a tag a newer release has superseded: refresh in the
        // background and wait for the next idle moment instead of upgrading to it.
        (deps.kick_refresh)(dir, current);
        return false;
    }
    let Some(tag) = cached
        .as_ref()
        .and_then(|cache| latest_update_available_in(cache, current))
    else {
        return false;
    };
    // A rolled-back tag is suppressed for good, not merely cooled down for a day:
    // skip it without recording an attempt or taking a claim, so the suppression is
    // the only reason it does not run and a newer tag is unaffected. A corrupt
    // suppression record fails closed the same way.
    if !matches!(auto_upgrade_tag_suppressed(dir, &tag), Ok(false)) {
        return false;
    }
    let last = read_auto_upgrade_attempt(dir);
    if !auto_upgrade_due(
        last.as_ref().map(|(tag, at)| (tag.as_str(), *at)),
        &tag,
        deps.now,
    ) {
        return false;
    }
    // No usable binary to re-run — none was supplied, or the path is the deleted
    // inode a fresh `current_exe()` reports on Linux after a replace-by-rename
    // ("... (deleted)"): spawning it cannot work, so do not burn the day's claim
    // or attempt record on it. A caller with the live install path can still win.
    if deps.exe.as_os_str().is_empty()
        || deps.exe.to_string_lossy().ends_with(" (deleted)")
    {
        return false;
    }
    // Exactly one process wins the per-tag-per-day claim and may spawn; every loser
    // returns here without spawning, however many sessions trigger at once.
    if !claim_auto_upgrade_attempt(dir, &tag, deps.now) {
        return false;
    }
    // A winner in a neighbouring day bucket may have recorded its attempt after the
    // cooldown check above: yield to that recent attempt instead of spawning twice.
    let last = read_auto_upgrade_attempt(dir);
    if last
        .as_ref()
        .is_some_and(|(last_tag, at)| last_tag == &tag && deps.now - at < UPDATE_CHECK_TTL_MS)
    {
        let _ = std::fs::remove_file(auto_upgrade_claim_path(dir, &tag, deps.now));
        return false;
    }
    // Record first: a failed spawn is retried tomorrow, not on the next request.
    record_auto_upgrade_attempt(dir, &tag, deps.now);
    eprintln!("[CodeGraphV] Auto-upgrading to {tag} (CODEGRAPHV_AUTO_UPGRADE is on).");
    (deps.spawn)(deps.exe, &["upgrade", tag.as_str()])
}

/// The auto-upgrade trigger, called at idle moments (initialize and the periodic idle
/// checks of the daemon and in-process serve loops). See
/// [`maybe_auto_upgrade_with`] for the decision; this is only the real-world inputs.
/// `exe` is the live install path from the caller's binary watch (captured at start,
/// before any replacement): a fresh `current_exe()` here would point at the deleted
/// inode after a replace-by-rename and burn the day's claim on a spawn that cannot
/// run. An empty path means no live path is known and nothing is claimed.
pub fn maybe_auto_upgrade(current: &str, exe: &Path) -> bool {
    maybe_auto_upgrade_with(
        current,
        AutoUpgradeDeps {
            env: &process_env,
            state_dir: default_state_dir().as_deref(),
            exe,
            now: now_ms(),
            spawn: &spawn_program,
            kick_refresh: &|dir: &Path, current: &str| {
                spawn_refresh(dir.to_path_buf(), current.to_string(), |_| {})
            },
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Upstream 0410b310: sync can't advance the extraction stamp and `index` is always a full
    /// rebuild (`-f` only allows a home or root folder), so the reminder names `index` alone.
    #[test]
    fn reindex_advisory_names_only_codegraphv_index() {
        let advisory = reindex_advisory();
        assert!(advisory.contains("codegraphV index"), "{advisory}");
        assert!(!advisory.contains("index -f"), "{advisory}");
        assert!(!advisory.contains("codegraphV sync"), "{advisory}");
    }

    #[test]
    fn semver_parse_compare_and_normalize() {
        assert_eq!(
            parse_semver(" v1.2.3-rc.1 trailing"),
            Some(Semver { major: 1, minor: 2, patch: 3, pre: Some("rc.1".into()) })
        );
        assert_eq!(parse_semver("0.0.1"), Some(Semver { major: 0, minor: 0, patch: 1, pre: None }));
        assert_eq!(parse_semver("1.2"), None);
        assert_eq!(parse_semver("dev"), None);
        assert_eq!(compare_versions("v0.0.2", "0.0.1"), Some(Ordering::Greater));
        assert_eq!(compare_versions("1.0.0-rc", "1.0.0"), Some(Ordering::Less));
        assert_eq!(compare_versions("1.10.0", "1.9.9"), Some(Ordering::Greater));
        // SemVer 2.0.0 §11 precedence, including numeric prerelease identifiers.
        let chain = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
        ];
        for pair in chain.windows(2) {
            assert_eq!(compare_versions(pair[1], pair[0]), Some(Ordering::Greater), "{pair:?}");
            assert_eq!(compare_versions(pair[0], pair[1]), Some(Ordering::Less), "{pair:?}");
        }
        assert_eq!(compare_versions("1.0.0-rc.10", "1.0.0-rc.2"), Some(Ordering::Greater));
        assert_eq!(compare_versions("1.0.0-rc.2", "1.0.0-rc.2"), Some(Ordering::Equal));
        // Build metadata does not affect precedence, and a malformed tag is not an update.
        assert_eq!(compare_versions("1.0.0+build.5", "1.0.0+build.2"), Some(Ordering::Equal));
        assert_eq!(compare_versions("1.0", "1.0.0"), None);
        assert!(is_update_available("0.0.1", "v0.0.2"));
        assert!(!is_update_available("0.0.2", "v0.0.2"));
        assert!(!is_update_available("0.1.0", "v0.0.9"));
        assert!(is_update_available("dev", "weird"));
        assert_eq!(normalize_version(" 0.9.9"), "v0.9.9");
        assert_eq!(strip_v("v0.9.9"), "0.9.9");
        assert_eq!(canonical_version_tag("1.2.3-x <inject>").as_deref(), Some("v1.2.3-x"));
        assert_eq!(canonical_version_tag("nope"), None);
    }

    #[test]
    fn release_platform_covers_exactly_the_six_archives() {
        for (os, arch, platform) in [
            ("windows", "x86_64", "windows-x64"),
            ("windows", "aarch64", "windows-arm64"),
            ("linux", "x86_64", "linux-x64"),
            ("linux", "aarch64", "linux-arm64"),
            ("macos", "x86_64", "macos-x64"),
            ("macos", "aarch64", "macos-arm64"),
        ] {
            assert_eq!(release_platform(os, arch), Some(platform), "{os}/{arch}");
        }
        for (os, arch) in [
            ("windows", "x86"),
            ("linux", "arm"),
            ("macos", "powerpc"),
            ("freebsd", "x86_64"),
            ("", ""),
        ] {
            assert_eq!(release_platform(os, arch), None, "{os}/{arch}");
        }
    }

    /// The installer an upgrade runs is the current branch script, pinned by `CODEGRAPHV_VERSION`.
    #[test]
    fn installer_url_falls_back_to_the_main_branch() {
        assert_eq!(installer_url(false), "https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.sh");
        assert_eq!(installer_url(true), "https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.ps1");
    }

    #[test]
    fn latest_tag_from_redirect_location() {
        assert_eq!(
            parse_latest_tag_from_location("https://github.com/UntaDotMy/codegraphV/releases/tag/v0.0.2").as_deref(),
            Some("v0.0.2")
        );
        assert_eq!(parse_latest_tag_from_location("https://x/releases/tag/v1.0.0?x=1").as_deref(), Some("v1.0.0"));
        assert_eq!(parse_latest_tag_from_location("https://x/releases/tag/v%31.0.0").as_deref(), Some("v1.0.0"));
        assert_eq!(parse_latest_tag_from_location("https://github.com/x/releases"), None);
    }

    #[test]
    fn dropped_refresh_job_allows_retry() {
        let busy = AtomicBool::new(true);
        let claim = RefreshClaim(&busy);
        let job = move || drop(claim);
        drop(job);
        assert!(!busy.load(AtomicOrdering::SeqCst));
    }

    #[test]
    fn update_check_ttl_backoff_and_notice() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let t0 = 1_000_000_000_000.0;
        // First check: network says v0.0.2 → notice.
        let n = refresh_update_check(d, t0, "0.0.1", || Ok("v0.0.2".into()));
        assert_eq!(n.as_deref(), Some(format_update_notice("v0.0.1", "v0.0.2").as_str()));
        // Within the TTL the network is not asked.
        let n = refresh_update_check(d, t0 + 1000.0, "0.0.1", || panic!("network called inside TTL"));
        assert!(n.is_some());
        // Past the TTL a failure keeps the known release and starts the backoff.
        let later = t0 + UPDATE_CHECK_TTL_MS + 1.0;
        assert!(refresh_update_check(d, later, "0.0.1", || Err("offline".into())).is_some());
        let cache = read_update_check_cache(d).unwrap();
        assert_eq!(cache.latest.as_deref(), Some("v0.0.2"));
        assert_eq!(cache.last_attempt_at, later);
        assert!(refresh_update_check(d, later + 1000.0, "0.0.1", || panic!("network called in backoff")).is_some());
        // Up to date: no notice. A non-version answer is a failure, never text.
        assert!(refresh_update_check(d, later + UPDATE_CHECK_TTL_MS * 2.0, "0.0.2", || Ok("v0.0.2".into())).is_none());
        let d2 = tempfile::tempdir().unwrap();
        assert!(refresh_update_check(d2.path(), t0, "0.0.1", || Ok("<script>".into())).is_none());
    }

    #[test]
    fn off_switches_and_instructions() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert!(update_check_disabled(&env(&[(
            "CODEGRAPHV_NO_UPDATE_CHECK",
            "1"
        )])));
        assert!(update_check_disabled(&env(&[("DO_NOT_TRACK", "true")])));
        assert!(!update_check_disabled(&env(&[("DO_NOT_TRACK", "0")])));
        assert!(!update_check_disabled(&env(&[])));
        assert_eq!(initialize_instructions("base", None, false), "base");
        assert!(initialize_instructions("base", Some("N."), false)
            .starts_with("base\n\n---\nN. This server keeps running"));
    }

    #[test]
    fn auto_upgrade_opt_in_and_off_switches() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert!(auto_upgrade_enabled(&env(&[(
            "CODEGRAPHV_AUTO_UPGRADE",
            "1"
        )])));
        assert!(auto_upgrade_enabled(&env(&[(
            "CODEGRAPHV_AUTO_UPGRADE",
            "true"
        )])));
        assert!(!auto_upgrade_enabled(&env(&[])));
        assert!(!auto_upgrade_enabled(&env(&[(
            "CODEGRAPHV_AUTO_UPGRADE",
            "0"
        )])));
        assert!(!auto_upgrade_enabled(&env(&[(
            "CODEGRAPHV_AUTO_UPGRADE",
            "false"
        )])));
        // The update check's own off switches also switch auto-upgrade off.
        assert!(!auto_upgrade_enabled(&env(&[
            ("CODEGRAPHV_AUTO_UPGRADE", "1"),
            ("CODEGRAPHV_NO_UPDATE_CHECK", "1"),
        ])));
        assert!(!auto_upgrade_enabled(&env(&[
            ("CODEGRAPHV_AUTO_UPGRADE", "1"),
            ("DO_NOT_TRACK", "1"),
        ])));
    }

    #[test]
    fn auto_upgrade_attempt_guard_once_per_tag_per_day() {
        let t0 = 1_000_000_000_000.0;
        assert!(auto_upgrade_due(None, "v0.0.2", t0));
        let last = Some(("v0.0.2", t0));
        assert!(!auto_upgrade_due(last, "v0.0.2", t0 + 1000.0));
        assert!(auto_upgrade_due(last, "v0.0.3", t0 + 1000.0));
        assert!(auto_upgrade_due(
            last,
            "v0.0.2",
            t0 + UPDATE_CHECK_TTL_MS + 1.0
        ));
    }

    #[test]
    fn initialize_instructions_with_seamless_upgrade() {
        let base = "base";
        let notice = "CodeGraphV v0.0.2 is available (this server is running v0.0.1). Update with `codegraphV upgrade`.";
        let off = initialize_instructions(base, Some(notice), false);
        assert!(
            off.contains("keeps running the old version until the user upgrades"),
            "{off}"
        );
        assert!(off.contains("do not run the upgrade yourself"), "{off}");
        // `true` is the seamless case: opted in, restart available, tag not suppressed.
        let on = initialize_instructions(base, Some(notice), true);
        assert!(on.contains("Auto-upgrade is on"), "{on}");
        assert!(on.contains("installs the new version itself"), "{on}");
        assert!(on.contains("without reconnecting"), "{on}");
        assert!(!on.contains("do not run the upgrade yourself"), "{on}");
        assert_eq!(initialize_instructions(base, None, true), "base");
    }

    #[test]
    fn seamless_upgrade_needs_a_restart_path_as_well_as_the_opt_in() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.to_string())
            }
        };
        let on = env(&[("CODEGRAPHV_AUTO_UPGRADE", "1")]);
        // Restart available is the daemon hand-off or the in-process exec self-restart:
        // either path may claim and trigger when opted in.
        assert!(seamless_upgrade_available(&on, true));
        // Opted in but no restart path: no claim, no trigger, on either hosting.
        assert!(!seamless_upgrade_available(&on, false));
        let off = env(&[]);
        assert!(!seamless_upgrade_available(&off, true));
        assert!(!seamless_upgrade_available(&off, false));
        // The update check's off switches turn it off even with a restart path.
        let blocked = env(&[("CODEGRAPHV_AUTO_UPGRADE", "1"), ("DO_NOT_TRACK", "1")]);
        assert!(!seamless_upgrade_available(&blocked, true));
    }

    #[test]
    fn latest_update_available_reads_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        assert!(latest_update_available(d, "0.0.1").is_none());
        let t0 = 1_000_000_000_000.0;
        refresh_update_check(d, t0, "0.0.1", || Ok("v0.0.2".into()));
        assert_eq!(
            latest_update_available(d, "0.0.1").as_deref(),
            Some("v0.0.2")
        );
        assert!(latest_update_available(d, "0.0.2").is_none());
    }

    #[test]
    fn auto_upgrade_attempt_is_recorded_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        assert!(read_auto_upgrade_attempt(d).is_none());
        record_auto_upgrade_attempt(d, "v0.0.2", 1_000_000_000_000.0);
        assert_eq!(
            read_auto_upgrade_attempt(d),
            Some(("v0.0.2".to_string(), 1_000_000_000_000.0))
        );
    }

    #[test]
    fn spawn_program_runs_a_binary_detached() {
        // The test binary itself, asked for its version: harmless on every platform.
        let exe = std::env::current_exe().unwrap();
        assert!(spawn_program(&exe, &["--version"]));
        assert!(!spawn_program(Path::new("/definitely/not/a/binary"), &[]));
    }

    #[cfg(not(windows))]
    #[test]
    fn spawn_program_detaches_from_the_parent_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("child-pgid");
        // The child writes its own pid and process group id: a detached child leads its own
        // group, so the two are equal. A child left in this process's group would report
        // this process's group id instead, which can never equal the child's fresh pid.
        let script = format!(
            "echo $$ $(ps -o pgid= -p $$ | tr -d ' ') > \"{}\"",
            out.display()
        );
        assert!(spawn_program(Path::new("sh"), &["-c", &script]));
        let mut text = String::new();
        for _ in 0..200 {
            if let Ok(read) = std::fs::read_to_string(&out) {
                text = read;
                if text.split_whitespace().count() >= 2 {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut parts = text.split_whitespace();
        let pid: i32 = parts.next().unwrap_or_default().parse().unwrap_or(-1);
        let pgid: i32 = parts.next().unwrap_or_default().parse().unwrap_or(-2);
        assert!(
            pid > 0 && pgid > 0,
            "child did not report pid/pgid: {text:?}"
        );
        assert_eq!(pid, pgid, "spawned child must lead its own process group");
        // Belt and braces: the child's group is not this test process's group either.
        let mine = std::process::Command::new("ps")
            .args(["-o", "pgid=", "-p", &std::process::id().to_string()])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.trim().parse::<i32>().ok());
        if let Some(mine) = mine {
            assert_ne!(pgid, mine, "child must not share the test process's group");
        }
    }

    /// An env lookup answering only `pairs`.
    fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name: &str| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        }
    }

    /// The trigger's inputs, with the spawn and the refresh kick recording their calls.
    fn deps<'a>(
        env: &'a dyn Fn(&str) -> Option<String>,
        dir: Option<&'a Path>,
        exe: &'a Path,
        now: f64,
        spawn: &'a dyn Fn(&Path, &[&str]) -> bool,
        kick_refresh: &'a dyn Fn(&Path, &str),
    ) -> AutoUpgradeDeps<'a> {
        AutoUpgradeDeps {
            env,
            state_dir: dir,
            exe,
            now,
            spawn,
            kick_refresh,
        }
    }

    /// A cache naming `latest` as found at `at`, as the background check would have
    /// written it.
    fn seed_update_cache(dir: &Path, at: f64, latest: &str) {
        refresh_update_check(dir, at, "0.0.1", || Ok(latest.to_string()));
    }

    #[test]
    fn maybe_auto_upgrade_triggers_once_per_tag_per_day() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let t0 = 1_000_000_000_000.0;
        seed_update_cache(d, t0, "v0.0.2");
        let spawned: std::cell::RefCell<Vec<(PathBuf, Vec<String>)>> =
            std::cell::RefCell::new(Vec::new());
        let spawn = |program: &Path, args: &[&str]| {
            spawned.borrow_mut().push((
                program.to_path_buf(),
                args.iter().map(|a| a.to_string()).collect(),
            ));
            true
        };
        let kicked: std::cell::RefCell<Vec<(PathBuf, String)>> =
            std::cell::RefCell::new(Vec::new());
        let kick_refresh = |dir: &Path, current: &str| {
            kicked
                .borrow_mut()
                .push((dir.to_path_buf(), current.to_string()));
        };
        let env = env_of(&[("CODEGRAPHV_AUTO_UPGRADE", "1")]);
        let exe = Path::new("/fake/bin/codegraphV");
        assert!(maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, t0, &spawn, &kick_refresh)
        ));
        assert_eq!(
            spawned.borrow().as_slice(),
            &[(
                exe.to_path_buf(),
                vec!["upgrade".to_string(), "v0.0.2".to_string()]
            )]
        );
        assert_eq!(
            read_auto_upgrade_attempt(d),
            Some(("v0.0.2".to_string(), t0))
        );
        // Same tag, same day: not due again, no second spawn.
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, t0 + 1000.0, &spawn, &kick_refresh)
        ));
        assert_eq!(spawned.borrow().len(), 1);
        // A new tag is due at once.
        write_update_check_cache(
            d,
            &UpdateCheckCache {
                last_attempt_at: t0,
                last_success_at: Some(t0),
                latest: Some("v0.0.3".into()),
            },
        );
        assert!(maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, t0 + 2000.0, &spawn, &kick_refresh)
        ));
        assert_eq!(spawned.borrow().len(), 2);
        assert_eq!(
            spawned.borrow()[1].1,
            vec!["upgrade".to_string(), "v0.0.3".to_string()]
        );
        // The cache was fresh throughout: no refresh was kicked.
        assert!(kicked.borrow().is_empty());
    }

    #[test]
    fn maybe_auto_upgrade_stays_off_without_the_opt_in_or_a_newer_release() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let t0 = 1_000_000_000_000.0;
        seed_update_cache(d, t0, "v0.0.2");
        let spawned: std::cell::RefCell<Vec<(PathBuf, Vec<String>)>> =
            std::cell::RefCell::new(Vec::new());
        let spawn = |program: &Path, args: &[&str]| {
            spawned.borrow_mut().push((
                program.to_path_buf(),
                args.iter().map(|a| a.to_string()).collect(),
            ));
            true
        };
        let kicked: std::cell::RefCell<Vec<(PathBuf, String)>> =
            std::cell::RefCell::new(Vec::new());
        let kick_refresh = |dir: &Path, current: &str| {
            kicked
                .borrow_mut()
                .push((dir.to_path_buf(), current.to_string()));
        };
        let exe = Path::new("/fake/bin/codegraphV");
        // No opt-in: nothing happens and nothing is recorded.
        let env = env_of(&[]);
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, t0, &spawn, &kick_refresh)
        ));
        assert!(spawned.borrow().is_empty());
        assert!(read_auto_upgrade_attempt(d).is_none());
        // The update check's own off switch turns it off too.
        let env = env_of(&[
            ("CODEGRAPHV_AUTO_UPGRADE", "1"),
            ("CODEGRAPHV_NO_UPDATE_CHECK", "1"),
        ]);
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, t0, &spawn, &kick_refresh)
        ));
        assert!(spawned.borrow().is_empty());
        // Opt-in on, but no newer release in the cache: already current.
        let env = env_of(&[("CODEGRAPHV_AUTO_UPGRADE", "1")]);
        assert!(!maybe_auto_upgrade_with(
            "0.0.2",
            deps(&env, Some(d), exe, t0, &spawn, &kick_refresh)
        ));
        assert!(spawned.borrow().is_empty());
        // Opt-in on, but no cache at all (fresh machine, check never ran).
        let empty = tempfile::tempdir().unwrap();
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(empty.path()), exe, t0, &spawn, &kick_refresh)
        ));
        assert!(spawned.borrow().is_empty());
        // No state dir at all (no home): nothing happens.
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, None, exe, t0, &spawn, &kick_refresh)
        ));
        assert!(spawned.borrow().is_empty());
        // Only the no-cache case kicked a refresh (for the empty dir); the off and
        // up-to-date cases never reach the cache.
        assert_eq!(
            kicked.borrow().as_slice(),
            &[(empty.path().to_path_buf(), "0.0.1".to_string())]
        );
    }

    #[test]
    fn maybe_auto_upgrade_records_the_attempt_even_when_the_spawn_fails() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let t0 = 1_000_000_000_000.0;
        seed_update_cache(d, t0, "v0.0.2");
        let env = env_of(&[("CODEGRAPHV_AUTO_UPGRADE", "1")]);
        let exe = Path::new("/fake/bin/codegraphV");
        let kicked: std::cell::RefCell<Vec<(PathBuf, String)>> =
            std::cell::RefCell::new(Vec::new());
        let kick_refresh = |dir: &Path, current: &str| {
            kicked
                .borrow_mut()
                .push((dir.to_path_buf(), current.to_string()));
        };
        let spawn = |_: &Path, _: &[&str]| false;
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, t0, &spawn, &kick_refresh)
        ));
        // Recorded anyway: a failed upgrade is retried tomorrow, not on the next request.
        assert_eq!(
            read_auto_upgrade_attempt(d),
            Some(("v0.0.2".to_string(), t0))
        );
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, t0 + 1000.0, &spawn, &kick_refresh)
        ));
        assert!(kicked.borrow().is_empty());
    }

    #[test]
    fn maybe_auto_upgrade_with_no_usable_exe_burns_no_claim() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let t0 = 1_000_000_000_000.0;
        seed_update_cache(d, t0, "v0.0.2");
        let env = env_of(&[("CODEGRAPHV_AUTO_UPGRADE", "1")]);
        let kicked: std::cell::RefCell<Vec<(PathBuf, String)>> =
            std::cell::RefCell::new(Vec::new());
        let kick_refresh = |dir: &Path, current: &str| {
            kicked
                .borrow_mut()
                .push((dir.to_path_buf(), current.to_string()));
        };
        let spawn = |_: &Path, _: &[&str]| panic!("must not spawn without a usable exe");
        // No exe at all, and the deleted-inode path a fresh current_exe() reports
        // on Linux after a replace-by-rename: neither may burn the day's claim or
        // attempt record, so a caller holding the live install path can still win.
        for exe in [Path::new(""), Path::new("/fake/bin/codegraphV (deleted)")] {
            assert!(!maybe_auto_upgrade_with(
                "0.0.1",
                deps(&env, Some(d), exe, t0, &spawn, &kick_refresh)
            ));
            assert!(read_auto_upgrade_attempt(d).is_none());
            assert!(!auto_upgrade_claim_path(d, "v0.0.2", t0).exists());
        }
        assert!(kicked.borrow().is_empty());
    }

    #[test]
    fn maybe_auto_upgrade_skips_a_stale_cache_and_kicks_a_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let t0 = 1_000_000_000_000.0;
        seed_update_cache(d, t0, "v0.0.2");
        let env = env_of(&[("CODEGRAPHV_AUTO_UPGRADE", "1")]);
        let exe = Path::new("/fake/bin/codegraphV");
        let spawned: std::cell::RefCell<Vec<(PathBuf, Vec<String>)>> =
            std::cell::RefCell::new(Vec::new());
        let spawn = |program: &Path, args: &[&str]| {
            spawned.borrow_mut().push((
                program.to_path_buf(),
                args.iter().map(|a| a.to_string()).collect(),
            ));
            true
        };
        let kicked: std::cell::RefCell<Vec<(PathBuf, String)>> =
            std::cell::RefCell::new(Vec::new());
        let kick_refresh = |dir: &Path, current: &str| {
            kicked
                .borrow_mut()
                .push((dir.to_path_buf(), current.to_string()));
        };
        // A day later the cache is stale: no upgrade to the possibly superseded tag,
        // but a refresh is kicked so the next idle moment sees a fresh tag.
        let stale = t0 + UPDATE_CHECK_TTL_MS + 1.0;
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, stale, &spawn, &kick_refresh)
        ));
        assert!(spawned.borrow().is_empty());
        assert!(read_auto_upgrade_attempt(d).is_none());
        assert_eq!(
            kicked.borrow().as_slice(),
            &[(d.to_path_buf(), "0.0.1".to_string())]
        );
        // Once the refresh lands, the trigger fires on the fresh cache.
        seed_update_cache(d, stale, "v0.0.2");
        assert!(maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, stale, &spawn, &kick_refresh)
        ));
        assert_eq!(spawned.borrow().len(), 1);
    }

    #[test]
    fn seamless_claim_needs_an_unsuppressed_known_release() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let t0 = 1_000_000_000_000.0;
        seed_update_cache(d, t0, "v0.0.2");
        let on = env_of(&[("CODEGRAPHV_AUTO_UPGRADE", "1")]);
        assert!(seamless_upgrade_claim(&on, true, "0.0.1", Some(d), t0));
        // No restart path, no opt-in, no state directory, or already current: no claim.
        assert!(!seamless_upgrade_claim(&on, false, "0.0.1", Some(d), t0));
        assert!(!seamless_upgrade_claim(&env_of(&[]), true, "0.0.1", Some(d), t0));
        assert!(!seamless_upgrade_claim(&on, true, "0.0.1", None, t0));
        assert!(!seamless_upgrade_claim(&on, true, "0.0.2", Some(d), t0));
        // A rollback suppressed the known release: it will not auto-install, so the
        // instructions must not claim it will.
        record_suppressed_auto_upgrade_tag(d, "0.0.2").unwrap();
        assert!(!seamless_upgrade_claim(&on, true, "0.0.1", Some(d), t0));
        // A different newer release is claimable again.
        write_update_check_cache(
            d,
            &UpdateCheckCache {
                last_attempt_at: t0,
                last_success_at: Some(t0),
                latest: Some("v0.0.3".into()),
            },
        );
        assert!(seamless_upgrade_claim(&on, true, "0.0.1", Some(d), t0));
        // The same cache a day later is stale: the trigger waits for a refresh
        // instead of upgrading to a possibly superseded tag, so no claim either.
        assert!(!seamless_upgrade_claim(
            &on,
            true,
            "0.0.1",
            Some(d),
            t0 + UPDATE_CHECK_TTL_MS + 1.0
        ));
    }

    #[test]
    fn seamless_claim_waits_out_the_cooldown_and_an_existing_claim() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let t0 = 1_000_000_000_000.0;
        seed_update_cache(d, t0, "v0.0.2");
        let on = env_of(&[("CODEGRAPHV_AUTO_UPGRADE", "1")]);
        assert!(seamless_upgrade_claim(&on, true, "0.0.1", Some(d), t0));
        // Checking the claim does not take it: the trigger can still claim after.
        assert!(!auto_upgrade_claim_path(d, "v0.0.2", t0).exists());
        // Another process took today's attempt claim: this session's trigger would
        // lose and spawn nothing, so the instructions must not claim a swap.
        assert!(claim_auto_upgrade_attempt(d, "v0.0.2", t0));
        assert!(!seamless_upgrade_claim(
            &on,
            true,
            "0.0.1",
            Some(d),
            t0 + 1000.0
        ));
        // The attempt itself was recorded: inside the one-per-day cooldown there
        // is no claim even once the claim file is gone.
        std::fs::remove_file(auto_upgrade_claim_path(d, "v0.0.2", t0)).unwrap();
        record_auto_upgrade_attempt(d, "v0.0.2", t0);
        assert!(!seamless_upgrade_claim(
            &on,
            true,
            "0.0.1",
            Some(d),
            t0 + 1000.0
        ));
        // A day later, with a fresh cache naming the same tag, the cooldown is due
        // and the claim is available again.
        let later = t0 + UPDATE_CHECK_TTL_MS + 1.0;
        seed_update_cache(d, later, "v0.0.2");
        assert!(seamless_upgrade_claim(&on, true, "0.0.1", Some(d), later));
    }

    #[test]
    fn suppressed_tag_is_never_auto_installed_but_a_newer_tag_is() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let t0 = 1_000_000_000_000.0;
        seed_update_cache(d, t0, "v0.0.2");
        // The rollback of v0.0.2 records it, in canonical form, exactly once.
        assert_eq!(
            record_suppressed_auto_upgrade_tag(d, "0.0.2").unwrap(),
            "v0.0.2"
        );
        assert_eq!(
            record_suppressed_auto_upgrade_tag(d, "v0.0.2").unwrap(),
            "v0.0.2"
        );
        assert_eq!(
            read_suppressed_auto_upgrade_tags(d).unwrap(),
            vec!["v0.0.2".to_string()]
        );
        // One whole line on disk, written in a single write.
        assert_eq!(
            std::fs::read_to_string(auto_upgrade_suppressed_path(d)).unwrap(),
            "v0.0.2\n"
        );
        let spawned: std::cell::RefCell<Vec<Vec<String>>> = std::cell::RefCell::new(Vec::new());
        let spawn = |_: &Path, args: &[&str]| {
            spawned
                .borrow_mut()
                .push(args.iter().map(|a| a.to_string()).collect());
            true
        };
        let kick_refresh = |_: &Path, _: &str| {};
        let env = env_of(&[("CODEGRAPHV_AUTO_UPGRADE", "1")]);
        let exe = Path::new("/fake/bin/codegraphV");
        // Immediately after the rollback: skipped, and no attempt or claim is taken,
        // so suppression — not the daily cooldown — is what stops it.
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, t0, &spawn, &kick_refresh)
        ));
        assert!(spawned.borrow().is_empty());
        assert!(read_auto_upgrade_attempt(d).is_none());
        assert!(!auto_upgrade_claim_path(d, "v0.0.2", t0).exists());
        // After a restart (a fresh decision over the same state) and after 24 hours
        // with a fresh cache naming the same tag: still skipped. Suppression has no
        // expiry, unlike the attempt cooldown.
        let later = t0 + UPDATE_CHECK_TTL_MS + 1.0;
        seed_update_cache(d, later, "v0.0.2");
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, later, &spawn, &kick_refresh)
        ));
        assert!(spawned.borrow().is_empty());
        // A different newer tag is due at once, and attempting it does not erase the
        // suppression.
        write_update_check_cache(
            d,
            &UpdateCheckCache {
                last_attempt_at: later,
                last_success_at: Some(later),
                latest: Some("v0.0.3".into()),
            },
        );
        assert!(maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, later, &spawn, &kick_refresh)
        ));
        assert_eq!(
            spawned.borrow().as_slice(),
            &[vec!["upgrade".to_string(), "v0.0.3".to_string()]]
        );
        assert_eq!(
            read_suppressed_auto_upgrade_tags(d).unwrap(),
            vec!["v0.0.2".to_string()]
        );
        // The suppressed tag stays suppressed even with the v0.0.3 attempt on record.
        write_update_check_cache(
            d,
            &UpdateCheckCache {
                last_attempt_at: later,
                last_success_at: Some(later),
                latest: Some("v0.0.2".into()),
            },
        );
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(&env, Some(d), exe, later + 1000.0, &spawn, &kick_refresh)
        ));
        assert_eq!(spawned.borrow().len(), 1);
    }

    #[test]
    fn corrupt_suppression_record_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let t0 = 1_000_000_000_000.0;
        seed_update_cache(d, t0, "v0.0.2");
        std::fs::write(auto_upgrade_suppressed_path(d), "not-a-version\n").unwrap();
        assert!(read_suppressed_auto_upgrade_tags(d).is_err());
        assert!(record_suppressed_auto_upgrade_tag(d, "v0.0.2").is_err());
        let spawn = |_: &Path, _: &[&str]| panic!("must not spawn with a corrupt suppression record");
        let kick_refresh = |_: &Path, _: &str| {};
        let env = env_of(&[("CODEGRAPHV_AUTO_UPGRADE", "1")]);
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(
                &env,
                Some(d),
                Path::new("/fake/bin/codegraphV"),
                t0,
                &spawn,
                &kick_refresh
            )
        ));
        assert!(!seamless_upgrade_claim(&env, true, "0.0.1", Some(d), t0));
    }

    #[test]
    fn auto_upgrade_claim_is_one_winner_per_tag_per_day() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let day_start = (1_000_000_000_000.0 / UPDATE_CHECK_TTL_MS).floor() * UPDATE_CHECK_TTL_MS;
        let t0 = day_start + 1000.0;
        assert!(claim_auto_upgrade_attempt(d, "v0.0.2", t0));
        // The same tag the same day: every later claim loses.
        assert!(!claim_auto_upgrade_attempt(d, "v0.0.2", t0 + 1000.0));
        // A different tag claims independently.
        assert!(claim_auto_upgrade_attempt(d, "v0.0.3", t0 + 1000.0));
        // Still inside the rolling day, a claim in the next day bucket yields to the
        // recent neighbouring claim and removes itself, so nothing is left blocking.
        assert!(!claim_auto_upgrade_attempt(
            d,
            "v0.0.2",
            t0 + UPDATE_CHECK_TTL_MS - 1000.0
        ));
        assert!(!auto_upgrade_claim_path(d, "v0.0.2", t0 + UPDATE_CHECK_TTL_MS - 1000.0).exists());
        // A full day after the winning claim, the tag can be claimed again: a failed
        // or crashed winner never deadlocks the tag.
        assert!(claim_auto_upgrade_attempt(
            d,
            "v0.0.2",
            t0 + UPDATE_CHECK_TTL_MS
        ));
    }

    #[test]
    fn maybe_auto_upgrade_loser_of_the_claim_does_not_spawn() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let t0 = 1_000_000_000_000.0;
        seed_update_cache(d, t0, "v0.0.2");
        // Another process already won today's claim for this tag.
        assert!(claim_auto_upgrade_attempt(d, "v0.0.2", t0));
        let spawn = |_: &Path, _: &[&str]| panic!("the claim loser must not spawn");
        let kick_refresh = |_: &Path, _: &str| {};
        let env = env_of(&[("CODEGRAPHV_AUTO_UPGRADE", "1")]);
        assert!(!maybe_auto_upgrade_with(
            "0.0.1",
            deps(
                &env,
                Some(d),
                Path::new("/fake/bin/codegraphV"),
                t0 + 1000.0,
                &spawn,
                &kick_refresh
            )
        ));
        // The loser records no attempt of its own.
        assert!(read_auto_upgrade_attempt(d).is_none());
    }

    /// Child-process half of the multi-process claim test: with the environment the
    /// parent sets, wait for the go file, claim once, and report won/lost. Without
    /// that environment (a normal test run) it does nothing.
    #[test]
    fn auto_upgrade_claim_child_process() {
        let Ok(dir) = std::env::var("CODEGRAPHV_TEST_CLAIM_DIR") else {
            return;
        };
        let go = std::env::var("CODEGRAPHV_TEST_CLAIM_GO").unwrap();
        let result = std::env::var("CODEGRAPHV_TEST_CLAIM_RESULT").unwrap();
        let now: f64 = std::env::var("CODEGRAPHV_TEST_CLAIM_NOW")
            .unwrap()
            .parse()
            .unwrap();
        for _ in 0..1000 {
            if Path::new(&go).exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let won = claim_auto_upgrade_attempt(Path::new(&dir), "v0.0.2", now);
        std::fs::write(result, if won { "won" } else { "lost" }).unwrap();
    }

    #[test]
    fn auto_upgrade_claim_has_one_winner_across_processes() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let go = d.join("go");
        let now = 1_000_000_000_000.0;
        let exe = std::env::current_exe().unwrap();
        let mut children = Vec::new();
        for i in 0..8 {
            let child = std::process::Command::new(&exe)
                .arg("auto_upgrade_claim_child_process")
                .env("CODEGRAPHV_TEST_CLAIM_DIR", d)
                .env("CODEGRAPHV_TEST_CLAIM_GO", &go)
                .env(
                    "CODEGRAPHV_TEST_CLAIM_RESULT",
                    d.join(format!("result-{i}")),
                )
                .env("CODEGRAPHV_TEST_CLAIM_NOW", now.to_string())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            children.push(child);
        }
        // Release every child at once so the claims genuinely race.
        std::fs::write(&go, "go").unwrap();
        for child in children {
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "claim child failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let results: Vec<String> = (0..8)
            .map(|i| std::fs::read_to_string(d.join(format!("result-{i}"))).unwrap())
            .collect();
        assert_eq!(
            results.iter().filter(|r| r.as_str() == "won").count(),
            1,
            "{results:?}"
        );
        assert_eq!(
            results.iter().filter(|r| r.as_str() == "lost").count(),
            7,
            "{results:?}"
        );
    }
}
