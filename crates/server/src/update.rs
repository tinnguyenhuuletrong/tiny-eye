//! `tiny-eye update`: replaces this install with another release, as install.sh does and from the
//! same files: `tiny-eye-<os>-<arch>.tar.gz`, checked against the release's `SHA256SUMS`.
//!
//! Only an install made from a release can update itself: the binary's directory holds
//! `duckdb_ext`. A container pulls a new image instead, and a source checkout pulls and rebuilds.
//! Before anything is replaced, the archive must hold only plain files and directories, and the new
//! binary must start and report the expected version. The extensions go in first, next to the old
//! ones (they are per DuckDB version), and the binary is swapped last by a rename: that is the one
//! step that commits the update, and a running node keeps its file until it restarts. Data and
//! dashboards are not touched.
//!
//! The checksum proves the download is the release's file, not who made the release: like
//! install.sh, this trusts whoever can publish releases on GitHub (or the mirror).

use anyhow::{Context, Result, anyhow, bail, ensure};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `owner/name` of the GitHub repository, from the workspace's `repository` (one source of truth).
fn repo() -> &'static str {
    env!("CARGO_PKG_REPOSITORY").trim_start_matches("https://github.com/")
}

/// A release tarball is a few hundred MB at most; a larger answer is not one.
const MAX_DOWNLOAD: usize = 1 << 30;
/// `SHA256SUMS` lists a handful of files.
const MAX_SUMS: usize = 64 << 10;
/// What a tarball may unpack to, next to the node's data.
const MAX_UNPACKED: u64 = 4 << 30;

/// Where releases are looked up and downloaded from.
pub struct Source {
    /// GitHub's API, to find the newest release.
    pub api: String,
    /// A mirror holding the files directly (`TINY_EYE_DOWNLOAD_URL`, as for install.sh).
    pub mirror: Option<String>,
}

impl Source {
    pub fn from_env() -> Source {
        Source { api: "https://api.github.com".into(), mirror: std::env::var("TINY_EYE_DOWNLOAD_URL").ok().filter(|u| !u.is_empty()) }
    }
}

/// The release file for this build: `tiny-eye-<os>-<arch>`, as `make dist` names it.
pub fn asset() -> Result<String> {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "darwin",
        o => bail!("there is no prebuilt release for {o}"),
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        a => bail!("there is no prebuilt release for {a}"),
    };
    Ok(format!("tiny-eye-{os}-{arch}"))
}

/// Refuses a binary that is not in a release install, with what to do instead.
pub fn check_install(exe: &Path) -> Result<()> {
    let dir = exe.parent().context("the binary has no directory")?;
    if !dir.join("duckdb_ext").is_dir() {
        bail!(
            "{} was not installed from a release (no duckdb_ext next to it), so it cannot update itself: \
             in a container, pull the new image; in a source checkout, git pull && make build",
            exe.display()
        );
    }
    Ok(())
}

/// A release tag as install.sh accepts it: `v`, a digit, then `[A-Za-z0-9.+-]` (it goes into a URL).
fn valid_tag(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() > 1 && b[0] == b'v' && b[1].is_ascii_digit() && b.iter().all(|c| c.is_ascii_alphanumeric() || b".+-".contains(c))
}

fn is_http(url: &str) -> bool {
    url.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://"))
}

/// A URL for messages: credentials in it (`https://user:token@mirror/…`) are hidden.
fn redact(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(mut u) if !u.username().is_empty() || u.password().is_some() => {
            let _ = u.set_username("***");
            let _ = u.set_password(None);
            u.to_string()
        }
        _ => url.to_string(),
    }
}

/// What the new binary must report before it is installed.
struct Expect {
    /// The release tag, when one was asked for or looked up.
    tag: Option<String>,
    /// The running version: from a mirror without a tag, only a newer one is installed.
    current: String,
}

impl Expect {
    fn check(&self, reported: &str) -> Result<()> {
        match &self.tag {
            Some(t) => ensure!(reported == t.trim_start_matches('v'), "release {t} holds tiny-eye {reported}; nothing was changed"),
            None => ensure!(
                newer(&format!("v{reported}"), &self.current),
                "the mirror has tiny-eye {reported}, not newer than {}; nothing was changed (--to v{reported} installs it anyway)",
                self.current
            ),
        }
        Ok(())
    }
}

/// Updates the install whose binary is `exe` (running version `current`) to `to`, or to the newest
/// release. Returns what to tell the person.
pub async fn run(exe: &Path, current: &str, to: Option<&str>, src: &Source) -> Result<String> {
    check_install(exe)?;
    if let Some(t) = to
        && !valid_tag(t)
    {
        bail!("--to takes a release tag such as v0.1.0, not {t:?}");
    }
    let asset = asset()?;
    if let Some(m) = src.mirror.as_deref().filter(|m| is_http(m)) {
        eprintln!("warning: {} is plain HTTP: the checksum then only catches a broken download", redact(m));
    }
    let http = client(src.mirror.as_deref().is_some_and(is_http) || is_http(&src.api))?;
    let github = |t: &str| format!("https://github.com/{}/releases/download/{t}", repo());
    let (base, tag) = match (&src.mirror, to) {
        (Some(m), t) => (m.trim_end_matches('/').to_string(), t.map(str::to_string)),
        (None, Some(t)) => (github(t), Some(t.to_string())),
        (None, None) => {
            let newest = newest_tag(&http, &src.api).await?;
            ensure!(valid_tag(&newest), "the newest release has an unexpected tag {newest:?}");
            if !newer(&newest, current) {
                return Ok(format!("tiny-eye {current} is up to date (newest release: {newest})"));
            }
            (github(&newest), Some(newest))
        }
    };
    let file = format!("{asset}.tar.gz");
    eprintln!("downloading {}/{file}", redact(&base));
    let tarball = get(&http, &format!("{base}/{file}"), MAX_DOWNLOAD).await?;
    let sums = String::from_utf8(get(&http, &format!("{base}/SHA256SUMS"), MAX_SUMS).await?).context("SHA256SUMS is not text")?;
    let expect = Expect { tag, current: current.to_string() };
    let exe2 = exe.to_path_buf();
    let new = tokio::task::spawn_blocking(move || {
        verify(&sums, &file, &tarball)?;
        install(&exe2, &asset, &tarball, &expect)
    })
    .await??;
    let dir = exe.parent().map(|d| d.display().to_string()).unwrap_or_default();
    Ok(format!("updated tiny-eye {current} → {} in {dir}; restart the node to run it", new.trim_start_matches("tiny-eye ")))
}

fn client(allow_http: bool) -> Result<reqwest::Client> {
    let policy = reqwest::redirect::Policy::custom(move |a| {
        if a.previous().len() > 5 {
            a.error("too many redirects")
        } else if a.url().scheme() == "https" || allow_http {
            a.follow()
        } else {
            a.error("a redirect away from HTTPS")
        }
    });
    Ok(reqwest::Client::builder()
        .redirect(policy)
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        // GitHub's API refuses requests without a User-Agent.
        .user_agent(concat!("tiny-eye/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

/// The newest release's tag: the latest full release, or before there is one, the newest
/// pre-release (GitHub's `releases/latest` skips pre-releases).
pub async fn newest_tag(http: &reqwest::Client, api: &str) -> Result<String> {
    let tag = |v: &serde_json::Value| v["tag_name"].as_str().map(str::to_string);
    let ask = |path: String| http.get(format!("{api}/repos/{}/{path}", repo())).header("accept", "application/vnd.github+json").send();
    let latest = ask("releases/latest".into()).await.context("looking up the latest release")?;
    if latest.status().is_success() {
        let v: serde_json::Value = serde_json::from_slice(&latest.bytes().await?)?;
        return tag(&v).context("the latest release has no tag");
    }
    ensure!(latest.status() == reqwest::StatusCode::NOT_FOUND, "looking up the latest release: HTTP {}", latest.status());
    let list = ask("releases?per_page=1".into()).await.context("listing releases")?;
    ensure!(list.status().is_success(), "listing releases: HTTP {}", list.status());
    let v: serde_json::Value = serde_json::from_slice(&list.bytes().await?)?;
    v.get(0).and_then(tag).context("there is no release yet")
}

/// Whether release tag `tag` is a newer version than `current` (semver; an unreadable one counts as newer).
fn newer(tag: &str, current: &str) -> bool {
    match (semver::Version::parse(tag.trim_start_matches('v')), semver::Version::parse(current)) {
        (Ok(t), Ok(c)) => t > c,
        _ => tag.trim_start_matches('v') != current,
    }
}

async fn get(http: &reqwest::Client, url: &str, limit: usize) -> Result<Vec<u8>> {
    let shown = redact(url);
    let mut r = http.get(url).send().await.map_err(|e| anyhow!("downloading {shown}: {}", e.without_url()))?;
    ensure!(r.status().is_success(), "downloading {shown}: HTTP {}", r.status());
    let mut body = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|e| anyhow!("downloading {shown}: {}", e.without_url()))? {
        body.extend_from_slice(&chunk);
        ensure!(body.len() <= limit, "downloading {shown}: larger than {limit} bytes");
    }
    Ok(body)
}

/// Checks `bytes` against the `file` line of a `SHA256SUMS` file (`<hex>  <file>`).
pub fn verify(sums: &str, file: &str, bytes: &[u8]) -> Result<()> {
    use sha2::Digest;
    let want = sums
        .lines()
        .filter_map(|l| l.split_once(char::is_whitespace))
        .find(|(_, f)| f.trim().trim_start_matches('*') == file)
        .map(|(h, _)| h.to_ascii_lowercase())
        .with_context(|| format!("SHA256SUMS has no entry for {file}"))?;
    let got: String = sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
    ensure!(got == want, "checksum mismatch for {file}: expected {want}, got {got}; nothing was changed");
    eprintln!("checksum ok ({got})");
    Ok(())
}

/// Unpacks `tarball` next to the install, checks it, and swaps it in: extensions first, the binary
/// last. Returns the new binary's `--version` line.
fn install(exe: &Path, asset: &str, tarball: &[u8], expect: &Expect) -> Result<String> {
    let dir = exe.parent().context("the binary has no directory")?;
    let lock = std::fs::File::create(dir.join(".update.lock")).with_context(|| format!("{} is not writable", dir.display()))?;
    lock.try_lock().map_err(|_| anyhow!("another tiny-eye update is running in {}", dir.display()))?;
    // In the install directory, so every move below is a rename on one file system.
    let work = tempfile::Builder::new().prefix(".update-").tempdir_in(dir).with_context(|| format!("{} is not writable", dir.display()))?;
    #[cfg(unix)]
    {
        // Files are written as the user running this: with sudo, root would own the install after.
        use std::os::unix::fs::MetadataExt;
        let (me, owner) = (std::fs::metadata(work.path())?.uid(), std::fs::metadata(exe)?.uid());
        ensure!(me == owner, "{} belongs to another user: run tiny-eye update as that user", exe.display());
    }
    unpack(tarball, work.path())?;
    let src = work.path().join(asset);
    let (bin, new_ext) = (src.join("tiny-eye"), src.join("duckdb_ext"));
    let kind = |p: &Path| std::fs::symlink_metadata(p).map(|m| m.file_type()).ok();
    ensure!(
        kind(&bin).is_some_and(|k| k.is_file()) && kind(&new_ext).is_some_and(|k| k.is_dir()),
        "unexpected archive layout (no {asset}/tiny-eye); nothing was changed"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))?;
    }
    let out = std::process::Command::new(&bin).arg("--version").output().context("starting the new binary")?;
    let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !(out.status.success() && version.starts_with("tiny-eye ")) {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(3).collect();
        bail!(
            "the new binary does not start on this system{}; nothing was changed\n{}",
            if cfg!(target_os = "linux") { " (Linux needs glibc 2.35 or newer)" } else { "" },
            tail.into_iter().rev().collect::<Vec<_>>().join("\n")
        );
    }
    expect.check(version.trim_start_matches("tiny-eye "))?;

    // 1. Extensions, one DuckDB version directory at a time, next to the ones the running binary
    //    uses; a version the release also ships is replaced (put back if that fails).
    let ext = dir.join("duckdb_ext");
    let old_ext = work.path().join("old-ext");
    std::fs::create_dir_all(&old_ext)?;
    let mut shipped = Vec::new();
    for v in std::fs::read_dir(&new_ext)? {
        let v = v?;
        let (to, old) = (ext.join(v.file_name()), old_ext.join(v.file_name()));
        if to.exists() {
            std::fs::rename(&to, &old).with_context(|| format!("moving aside {}", to.display()))?;
        }
        if let Err(e) = std::fs::rename(v.path(), &to) {
            if old.exists() {
                let _ = std::fs::rename(&old, &to);
            }
            return Err(e).with_context(|| format!("adding {}; nothing else was changed", to.display()));
        }
        shipped.push(v.file_name());
    }
    // 2. The binary: this rename commits the update.
    std::fs::rename(&bin, exe).with_context(|| format!("replacing {}; the old binary is still in place", exe.display()))?;
    // 3. Housekeeping: the update is done, so a failure here only warns.
    let warn = |what: &str, e: std::io::Error| eprintln!("warning: {what}: {e}");
    if let Ok(entries) = std::fs::read_dir(&ext) {
        for e in entries.flatten().filter(|e| !shipped.contains(&e.file_name())) {
            if let Err(err) = std::fs::remove_dir_all(e.path()) {
                warn(&format!("could not remove the old extensions {}", e.path().display()), err);
            }
        }
    }
    for f in ["LICENSE", "README.md"] {
        if src.join(f).is_file()
            && let Err(e) = std::fs::rename(src.join(f), dir.join(f))
        {
            warn(&format!("could not update {f}"), e);
        }
    }
    if !dir.join("dashboards").exists()
        && src.join("dashboards").is_dir()
        && let Err(e) = std::fs::rename(src.join("dashboards"), dir.join("dashboards"))
    {
        warn("could not add the example dashboards", e);
    }
    Ok(version)
}

/// Unpacks only plain files and directories, inside `dst`, up to [`MAX_UNPACKED`] bytes.
fn unpack(tarball: &[u8], dst: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(tarball));
    let mut total = 0u64;
    for entry in archive.entries().context("reading the release")? {
        let mut entry = entry.context("reading the release")?;
        let kind = entry.header().entry_type();
        let path = entry.path()?.display().to_string();
        if kind == tar::EntryType::XGlobalHeader {
            continue;
        }
        ensure!(kind.is_file() || kind.is_dir(), "the release holds a {kind:?} entry ({path}); nothing was changed");
        total += entry.size();
        ensure!(total <= MAX_UNPACKED, "the release unpacks to more than {MAX_UNPACKED} bytes; nothing was changed");
        ensure!(entry.unpack_in(dst)?, "the release holds an unsafe path ({path}); nothing was changed");
    }
    Ok(())
}

/// The binary that is running, through any symlink (`~/.local/bin/tiny-eye` → the install).
pub fn current_exe() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.canonicalize()?)
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;

    /// Serves `files` by path; anything else is a 404.
    async fn serve(files: Vec<(String, Vec<u8>)>) -> String {
        let files: Arc<HashMap<String, Vec<u8>>> = Arc::new(files.into_iter().collect());
        let app = axum::Router::new().fallback(move |uri: axum::http::Uri| {
            let files = files.clone();
            async move {
                use axum::response::IntoResponse;
                match files.get(uri.path()) {
                    Some(b) => b.clone().into_response(),
                    None => axum::http::StatusCode::NOT_FOUND.into_response(),
                }
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        url
    }

    /// A release tarball whose binary is a script printing `tiny-eye <version>`; `link` adds a
    /// symlink entry.
    fn tarball(asset: &str, version: &str, link: bool) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        let mut add = |path: &str, body: &[u8], mode: u32| {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(mode);
            h.set_cksum();
            b.append_data(&mut h, format!("{asset}/{path}"), body).unwrap();
        };
        add("tiny-eye", format!("#!/bin/sh\necho tiny-eye {version}\n").as_bytes(), 0o755);
        add("duckdb_ext/v9/new.duckdb_extension", b"new", 0o644);
        add("LICENSE", b"license", 0o644);
        add("README.md", b"readme", 0o644);
        add("dashboards/self.yaml", b"theirs", 0o644);
        if link {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            h.set_cksum();
            b.append_link(&mut h, format!("{asset}/README.md.link"), "/etc/passwd").unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    /// An install made by install.sh, with data and an edited dashboard.
    fn installed() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("tiny-eye");
        std::fs::write(&exe, "old binary").unwrap();
        std::fs::create_dir_all(d.path().join("duckdb_ext/v1")).unwrap();
        std::fs::write(d.path().join("duckdb_ext/v1/old.duckdb_extension"), "old").unwrap();
        std::fs::create_dir_all(d.path().join("data")).unwrap();
        std::fs::write(d.path().join("data/keep"), "data").unwrap();
        std::fs::create_dir_all(d.path().join("dashboards")).unwrap();
        std::fs::write(d.path().join("dashboards/self.yaml"), "mine").unwrap();
        (d, exe)
    }

    fn sums(asset: &str, body: &[u8]) -> Vec<u8> {
        use sha2::Digest;
        let h: String = sha2::Sha256::digest(body).iter().map(|b| format!("{b:02x}")).collect();
        format!("{h}  {asset}.tar.gz\n").into_bytes()
    }

    /// A mirror serving `tarball` with a correct `SHA256SUMS`.
    async fn mirror(t: Vec<u8>) -> Source {
        let asset = asset().unwrap();
        let url = serve(vec![("/SHA256SUMS".into(), sums(&asset, &t)), (format!("/{asset}.tar.gz"), t)]).await;
        Source { api: "http://unused.invalid".into(), mirror: Some(url) }
    }

    fn unchanged(d: &Path, exe: &Path) {
        assert_eq!(std::fs::read_to_string(exe).unwrap(), "old binary");
        assert!(d.join("duckdb_ext/v1/old.duckdb_extension").exists() && !d.join("duckdb_ext/v9").exists());
    }

    #[tokio::test]
    async fn updates_an_install_and_keeps_data_and_dashboards() {
        let src = mirror(tarball(&asset().unwrap(), "9.9.9", false)).await;
        let (d, exe) = installed();
        let msg = run(&exe, "0.1.0", None, &src).await.unwrap();
        assert!(msg.contains("0.1.0 → 9.9.9"), "{msg}");
        assert!(std::fs::read_to_string(&exe).unwrap().contains("tiny-eye 9.9.9"), "the binary is replaced");
        assert!(d.path().join("duckdb_ext/v9/new.duckdb_extension").exists() && !d.path().join("duckdb_ext/v1").exists());
        assert_eq!(std::fs::read_to_string(d.path().join("data/keep")).unwrap(), "data");
        assert_eq!(std::fs::read_to_string(d.path().join("dashboards/self.yaml")).unwrap(), "mine", "edited dashboards stay");
        assert_eq!(std::fs::read_to_string(d.path().join("LICENSE")).unwrap(), "license");
        let left: Vec<_> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(!left.iter().any(|n| n.to_string_lossy().starts_with(".update-")), "no work directory left: {left:?}");
    }

    #[tokio::test]
    async fn a_wrong_checksum_changes_nothing() {
        let asset = asset().unwrap();
        let t = tarball(&asset, "9.9.9", false);
        let url = serve(vec![(format!("/{asset}.tar.gz"), t), ("/SHA256SUMS".into(), sums(&asset, b"something else"))]).await;
        let (d, exe) = installed();
        let e = run(&exe, "0.1.0", None, &Source { api: String::new(), mirror: Some(url) }).await.unwrap_err().to_string();
        assert!(e.contains("checksum mismatch"), "{e}");
        unchanged(d.path(), &exe);
    }

    #[tokio::test]
    async fn the_version_must_be_the_tag_or_newer() {
        let src = mirror(tarball(&asset().unwrap(), "9.9.9", false)).await;
        let (d, exe) = installed();
        let e = run(&exe, "10.0.0", None, &src).await.unwrap_err().to_string();
        assert!(e.contains("not newer than 10.0.0"), "a mirror never downgrades unasked: {e}");
        let e = run(&exe, "0.1.0", Some("v9.9.8"), &src).await.unwrap_err().to_string();
        assert!(e.contains("release v9.9.8 holds tiny-eye 9.9.9"), "{e}");
        unchanged(d.path(), &exe);
        assert!(run(&exe, "10.0.0", Some("v9.9.9"), &src).await.unwrap().contains("10.0.0 → 9.9.9"), "--to goes back on purpose");
    }

    #[tokio::test]
    async fn links_in_the_archive_change_nothing() {
        let src = mirror(tarball(&asset().unwrap(), "9.9.9", true)).await;
        let (d, exe) = installed();
        let e = run(&exe, "0.1.0", None, &src).await.unwrap_err().to_string();
        assert!(e.contains("Symlink"), "{e}");
        unchanged(d.path(), &exe);
    }

    #[tokio::test]
    async fn the_newest_release_falls_back_to_a_pre_release_and_up_to_date_downloads_nothing() {
        let list = format!("/repos/{}/releases", repo());
        let pre = serve(vec![(list, br#"[{"tag_name": "v0.1.0-beta.2"}]"#.to_vec())]).await;
        let http = client(true).unwrap();
        assert_eq!(newest_tag(&http, &pre).await.unwrap(), "v0.1.0-beta.2", "no full release: the newest pre-release");
        let full = serve(vec![(format!("/repos/{}/releases/latest", repo()), br#"{"tag_name": "v0.1.0"}"#.to_vec())]).await;
        assert_eq!(newest_tag(&http, &full).await.unwrap(), "v0.1.0");

        let (_d, exe) = installed();
        let msg = run(&exe, "0.1.0-beta.2", None, &Source { api: pre, mirror: None }).await.unwrap();
        assert!(msg.contains("up to date"), "{msg}");
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old binary");
        assert!(newer("v0.1.0", "0.1.0-beta.2") && newer("v0.1.0-beta.10", "0.1.0-beta.2") && !newer("v0.1.0-beta.1", "0.1.0-beta.2"));
    }

    #[tokio::test]
    async fn only_a_release_install_updates_itself_and_only_to_a_tag() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("tiny-eye");
        std::fs::write(&exe, "built from source").unwrap();
        let e = run(&exe, "0.1.0", None, &Source::from_env()).await.unwrap_err().to_string();
        assert!(e.contains("pull the new image") && e.contains("make build"), "{e}");
        let (_d, exe) = installed();
        for bad in ["latest; rm -rf /", "vfoo", "v", "0.1.0", "v1/../../x"] {
            let e = run(&exe, "0.1.0", Some(bad), &Source::from_env()).await.unwrap_err().to_string();
            assert!(e.contains("--to takes a release tag"), "{bad}: {e}");
        }
        assert!(valid_tag("v0.1.0-beta.1") && valid_tag("v1.2.3+build.4"));
        assert_eq!(redact("https://me:secret@mirror.example/r"), "https://***@mirror.example/r");
        assert!(is_http("HTTP://mirror") && !is_http("https://mirror"));
    }
}
