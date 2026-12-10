// Checking for a newer release, and `ram update`, which upgrades ram the way it was installed.
//
// Both ask GitHub with `curl`, the tool the README's install line already needs, rather than
// building an HTTPS client into a 1 MB binary. Without curl, the check finds nothing and stays quiet.

use anyhow::{Context, Result, bail};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

const REPO: &str = "https://github.com/cesarferreira/ram";
const CRATE: &str = "ram-cli";
// How long "no newer release" is trusted before asking GitHub again, in seconds.
const DAY: u64 = 24 * 60 * 60;

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// "0.3.0" or "v0.3.0" as numbers; anything after the patch number, such as "-rc.1", is ignored.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.trim().trim_start_matches('v').splitn(3, '.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch: String = parts
        .next()?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    Some((major, minor, patch.parse().ok()?))
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    matches!((parse_version(latest), parse_version(current)), (Some(latest), Some(current)) if latest > current)
}

/// The version a release URL such as `…/releases/tag/v0.4.0` points at.
pub fn version_from_url(url: &str) -> Option<String> {
    let tag = url.trim().rsplit_once("/tag/")?.1;
    parse_version(tag)?;
    Some(tag.trim_start_matches('v').to_string())
}

/// The latest release, from where GitHub's `releases/latest` redirects to.
fn latest_from_github() -> Option<String> {
    let output = Command::new("curl")
        .args([
            "-fsSLI",
            "--max-time",
            "5",
            "-o",
            "/dev/null",
            "-w",
            "%{url_effective}",
        ])
        .arg(format!("{REPO}/releases/latest"))
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    version_from_url(&String::from_utf8_lossy(&output.stdout))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn cache_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    Some(base.join("ram").join("latest-version"))
}

/// What the cache file written by `remember` already answers.
#[derive(Debug, PartialEq, Eq)]
pub enum Cached {
    /// A newer release than this one: no need to ask again until ram is updated.
    Newer(String),
    /// Nothing newer, as of less than a day ago.
    UpToDate,
    /// Nothing usable: ask GitHub.
    Ask,
}

pub fn read_cache(text: Option<&str>, now: u64, current: &str) -> Cached {
    let Some((stamp, version)) = text.and_then(|text| text.trim().split_once(' ')) else {
        return Cached::Ask;
    };
    let (Ok(stamp), Some(_)) = (stamp.parse::<u64>(), parse_version(version)) else {
        return Cached::Ask;
    };
    if is_newer(version, current) {
        Cached::Newer(version.to_string())
    } else if now.saturating_sub(stamp) < DAY {
        Cached::UpToDate
    } else {
        Cached::Ask
    }
}

fn remember(version: &str) {
    if let Some(path) = cache_path() {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(path, format!("{} {version}\n", now()));
    }
}

/// A newer release than this one, from the cache when it knows, else from GitHub.
fn newer_release() -> Option<String> {
    let text = cache_path().and_then(|path| fs::read_to_string(path).ok());
    match read_cache(text.as_deref(), now(), current()) {
        Cached::Newer(version) => Some(version),
        Cached::UpToDate => None,
        Cached::Ask => {
            let latest = latest_from_github()?;
            remember(&latest);
            is_newer(&latest, current()).then_some(latest)
        }
    }
}

/// Looks for a newer release on a background thread: the receiver gets its version, if there is
/// one. RAM_NO_UPDATE_CHECK turns the check off.
pub fn spawn_check() -> Option<Receiver<String>> {
    if env::var_os("RAM_NO_UPDATE_CHECK").is_some() {
        return None;
    }
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        if let Some(newer) = newer_release() {
            let _ = sender.send(newer);
        }
    });
    Some(receiver)
}

/// How ram got onto this machine, which decides how it updates.
#[derive(Debug, PartialEq, Eq)]
pub enum Install {
    /// `cargo install ram-cli`, from crates.io.
    Crates,
    /// `cargo install --path` (or `make install-release`) from a checkout.
    Source(PathBuf),
    /// A release binary from GitHub, or `make install`: replaced in place.
    Binary(PathBuf),
}

/// Where Cargo says the installed `ram-cli` came from, from `.crates2.json`'s keys, which look
/// like `"ram-cli 0.3.0 (registry+https://…)"` or `"ram-cli 0.3.0 (path+file:///…)"`.
fn cargo_source(crates2: &str) -> Option<&str> {
    let start = crates2.find(&format!("\"{CRATE} "))? + 1;
    let key = &crates2[start..start + crates2[start..].find('"')?];
    key.split_once(" (")?.1.strip_suffix(')')
}

pub fn install_of(exe: &Path, cargo_home: &Path, crates2: Option<&str>) -> Install {
    if exe.parent() != Some(cargo_home.join("bin").as_path()) {
        return Install::Binary(exe.to_path_buf());
    }
    match crates2.and_then(cargo_source) {
        Some(source) => match source.strip_prefix("path+file://") {
            Some(path) => Install::Source(PathBuf::from(path)),
            None => Install::Crates,
        },
        // In Cargo's bin folder but not in its records: installing the crate puts it right.
        None => Install::Crates,
    }
}

/// The release asset for an OS and architecture, as `std::env::consts` names them.
pub fn asset_for(os: &str, arch: &str) -> Option<String> {
    let os = match os {
        "macos" => "darwin",
        "linux" => "linux",
        _ => return None,
    };
    let arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    (format!("{os}-{arch}") != "darwin-x64").then(|| format!("ram-{os}-{arch}"))
}

/// `ram update`: upgrades ram the way it was installed.
pub fn run() -> Result<()> {
    let latest = latest_from_github()
        .context("couldn't find the latest release on GitHub (it needs curl and a connection)")?;
    remember(&latest);
    if !is_newer(&latest, current()) {
        println!("ram {} is the latest version", current());
        return Ok(());
    }
    let exe = env::current_exe()
        .and_then(|exe| exe.canonicalize())
        .context("couldn't find where ram is installed")?;
    let cargo_home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")))
        .unwrap_or_default();
    let crates2 = fs::read_to_string(cargo_home.join(".crates2.json")).ok();
    println!("updating ram {} → {latest}", current());
    match install_of(&exe, &cargo_home, crates2.as_deref()) {
        Install::Crates => {
            println!("installed with cargo: running cargo install {CRATE} --locked");
            let status = Command::new("cargo")
                .args(["install", CRATE, "--locked"])
                .status()
                .context("couldn't run cargo")?;
            if !status.success() {
                bail!("cargo install {CRATE} failed");
            }
        }
        Install::Source(dir) => {
            println!(
                "ram was built from the checkout in {}. To update it, run:",
                dir.display()
            );
            println!("  cd {} && git pull && make install-release", dir.display());
        }
        Install::Binary(path) => {
            replace_binary(&path, &latest)?;
            println!("updated {} to {latest}", path.display());
        }
    }
    Ok(())
}

/// Downloads the release binary next to `path`, checks it runs, and moves it over `path`.
fn replace_binary(path: &Path, version: &str) -> Result<()> {
    let asset = asset_for(env::consts::OS, env::consts::ARCH).with_context(|| {
        format!(
            "there's no release binary for {} {}: try cargo install {CRATE}",
            env::consts::OS,
            env::consts::ARCH
        )
    })?;
    let dir = path.parent().context("ram's folder")?;
    // Next to the binary, so the final move is a rename within one filesystem.
    let staging = dir.join(format!(".ram-update-{}", std::process::id()));
    fs::create_dir_all(&staging).with_context(|| {
        format!("can't write to {}: run it with the permissions it was installed with, e.g. sudo ram update", dir.display())
    })?;
    let result = download_into(&staging, &asset, version).and_then(|binary| {
        fs::rename(&binary, path).with_context(|| format!("couldn't replace {}", path.display()))
    });
    let _ = fs::remove_dir_all(&staging);
    result
}

fn download_into(staging: &Path, asset: &str, version: &str) -> Result<PathBuf> {
    let url = format!("{REPO}/releases/download/v{version}/{asset}.tar.gz");
    let mut curl = Command::new("curl")
        .args(["-fsSL", "--max-time", "120", &url])
        .stdout(Stdio::piped())
        .spawn()
        .context("couldn't run curl")?;
    let tar = Command::new("tar")
        .args(["-xz", "-C"])
        .arg(staging)
        .stdin(curl.stdout.take().context("curl's output")?)
        .status()
        .context("couldn't run tar")?;
    if !curl.wait()?.success() || !tar.success() {
        bail!("couldn't download {url}");
    }
    let binary = staging.join("ram");
    let output = Command::new(&binary)
        .arg("--version")
        .output()
        .context("the download doesn't run")?;
    if !String::from_utf8_lossy(&output.stdout).contains(version) {
        bail!("the downloaded binary isn't ram {version}");
    }
    Ok(binary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert_eq!(parse_version("v0.10.2"), Some((0, 10, 2)));
        assert_eq!(parse_version("1.2.3-rc.1"), Some((1, 2, 3)));
        assert_eq!(parse_version("latest"), None);
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.3.0"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.2.9", "0.3.0"));
        assert!(!is_newer("garbage", "0.3.0"));
    }

    #[test]
    fn the_latest_version_comes_from_the_release_redirect() {
        let url = "https://github.com/cesarferreira/ram/releases/tag/v0.5.0";
        assert_eq!(version_from_url(url).as_deref(), Some("0.5.0"));
        assert_eq!(
            version_from_url("https://github.com/cesarferreira/ram/releases"),
            None
        );
    }

    #[test]
    fn a_known_newer_release_is_never_asked_for_again_until_ram_is_updated() {
        // Found a month ago and still not installed: show it without asking.
        let month = 30 * DAY;
        let newer = read_cache(Some("1000 0.5.0\n"), 1000 + month, "0.3.0");
        assert_eq!(newer, Cached::Newer("0.5.0".into()));
        // Up to date: trusted for a day, then asked again.
        assert_eq!(
            read_cache(Some("1000 0.3.0"), 1000 + DAY - 1, "0.3.0"),
            Cached::UpToDate
        );
        assert_eq!(
            read_cache(Some("1000 0.3.0"), 1000 + DAY, "0.3.0"),
            Cached::Ask
        );
        // Updated to what the cache knows: that counts as up to date for a day.
        assert_eq!(
            read_cache(Some("1000 0.5.0"), 1000, "0.5.0"),
            Cached::UpToDate
        );
        assert_eq!(read_cache(Some("nonsense"), 1000, "0.3.0"), Cached::Ask);
        assert_eq!(read_cache(None, 1000, "0.3.0"), Cached::Ask);
    }

    #[test]
    fn the_install_method_comes_from_where_ram_lives() {
        let cargo = Path::new("/home/me/.cargo");
        let exe = Path::new("/home/me/.cargo/bin/ram");
        let registry = r#"{"installs":{"other 1.0.0 (registry+x)":{},"ram-cli 0.3.0 (registry+https://github.com/rust-lang/crates.io-index)":{"bins":["ram"]}}}"#;
        let path =
            r#"{"installs":{"ram-cli 0.3.0 (path+file:///home/me/code/ram)":{"bins":["ram"]}}}"#;
        assert_eq!(install_of(exe, cargo, Some(registry)), Install::Crates);
        assert_eq!(
            install_of(exe, cargo, Some(path)),
            Install::Source(PathBuf::from("/home/me/code/ram"))
        );
        assert_eq!(install_of(exe, cargo, None), Install::Crates);
        let local = Path::new("/home/me/.local/bin/ram");
        assert_eq!(
            install_of(local, cargo, Some(registry)),
            Install::Binary(local.to_path_buf())
        );
    }

    #[test]
    fn release_assets_match_the_published_names() {
        assert_eq!(
            asset_for("macos", "aarch64").as_deref(),
            Some("ram-darwin-arm64")
        );
        assert_eq!(
            asset_for("linux", "x86_64").as_deref(),
            Some("ram-linux-x64")
        );
        assert_eq!(
            asset_for("linux", "aarch64").as_deref(),
            Some("ram-linux-arm64")
        );
        // No Intel Mac or Windows builds.
        assert_eq!(asset_for("macos", "x86_64"), None);
        assert_eq!(asset_for("windows", "x86_64"), None);
    }

    #[test]
    #[ignore = "downloads the real release from GitHub"]
    fn a_release_binary_is_downloaded_checked_and_moved_into_place() {
        let dir = env::temp_dir().join(format!("ram-update-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ram");
        fs::write(&path, "an old binary").unwrap();
        replace_binary(&path, "0.3.0").unwrap();
        let output = Command::new(&path).arg("--version").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ram 0.3.0");
        // Nothing left behind but the binary.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
