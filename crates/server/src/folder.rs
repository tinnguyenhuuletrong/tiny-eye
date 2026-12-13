//! The config folder (CLAUDE.md principle 4): `tiny-eye.yaml` and `dashboards/` in one folder
//! that is a git repository, with `data/` beside them and ignored.
//!
//! - The first start writes the config (and the example dashboards when there are none).
//! - Every save commits the files it names; tiny-eye never commits anything else.
//! - No history when git is missing, or the folder is inside another repository, `/` or your
//!   home folder: saves still work.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// The config a first start writes: comments only, so every value is the built-in default.
pub const STARTER: &str = include_str!("../../../config/starter.yaml");
/// The dashboards a first start writes when the folder has none.
const EXAMPLE_DASHBOARDS: [(&str, &str); 1] = [("self.yaml", include_str!("../../../dashboards/self.yaml"))];

/// Writes the starter config to `file` if it does not exist. Returns whether it did: this is a
/// first start.
pub fn write_starter(file: &Path) -> Result<bool> {
    if file.exists() {
        return Ok(false);
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating the config folder {}", dir.display()))?;
    }
    std::fs::write(file, STARTER).with_context(|| format!("writing {}", file.display()))?;
    Ok(true)
}

/// Writes the example dashboards into `dir` if it does not exist.
pub fn write_examples(dir: &Path) -> Result<()> {
    if dir.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    for (name, text) in EXAMPLE_DASHBOARDS {
        std::fs::write(dir.join(name), text)?;
    }
    Ok(())
}

/// A folder tiny-eye commits to. Commits are serialised: two saves never race on git's index.
#[derive(Debug)]
pub struct Repo {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl Repo {
    /// `dir` as a repository, made with `git init` and a `.gitignore` of `data/` if it is in
    /// none. `Err` says why there is no history.
    pub fn open(dir: &Path) -> Result<Repo, String> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        Self::open_with(dir, home.as_deref(), Path::new("git"))
    }

    fn open_with(dir: &Path, home: Option<&Path>, git: &Path) -> Result<Repo, String> {
        if dir.parent().is_none() || home.is_some_and(|h| same(h, dir)) {
            return Err(format!("{} holds more than tiny-eye: put the config in a folder of its own for git history", dir.display()));
        }
        if git_in(git, dir, &["--version"]).is_err() {
            return Err("git is not installed: saves work, but have no history".into());
        }
        match git_in(git, dir, &["rev-parse", "--show-toplevel"]) {
            Ok(top) if same(Path::new(top.trim()), dir) => {}
            Ok(top) => {
                return Err(format!("{} is inside the git repository {}: tiny-eye does not commit to it", dir.display(), top.trim()));
            }
            Err(_) => {
                git_in(git, dir, &["init", "-q"]).map_err(|e| format!("git init in {} failed: {e:#}", dir.display()))?;
                if !dir.join(".gitignore").exists() {
                    std::fs::write(dir.join(".gitignore"), "data/\n").map_err(|e| format!("writing .gitignore: {e}"))?;
                }
            }
        }
        Ok(Repo { dir: dir.to_path_buf(), lock: Mutex::new(()) })
    }

    /// Commits the changes to `paths` (files or folders, plus `.gitignore`) with `message`. Only
    /// paths inside the folder count: never the folder itself (it would take every file there) or
    /// a path outside it. Returns whether there was anything to commit.
    pub fn commit(&self, paths: &[&Path], message: &str) -> Result<bool> {
        let _one = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::fs::canonicalize(&self.dir)?;
        let inside = |p: &&&Path| std::fs::canonicalize(p).is_ok_and(|p| p.starts_with(&dir) && p != dir);
        let mut add: Vec<String> = paths.iter().filter(inside).map(|p| p.display().to_string()).collect();
        if add.is_empty() {
            return Ok(false);
        }
        if self.dir.join(".gitignore").exists() {
            add.push(".gitignore".into());
        }
        self.git(&[&["add", "-A", "--"][..], &add.iter().map(String::as_str).collect::<Vec<_>>()].concat())?;
        if self.git(&["diff", "--cached", "--quiet"]).is_ok() {
            return Ok(false);
        }
        let who = ["-c", "user.name=tiny-eye", "-c", "user.email=tiny-eye@localhost", "-c", "commit.gpgsign=false"];
        self.git(&[&who[..], &["commit", "-q", "--no-verify", "-m", message]].concat())?;
        Ok(true)
    }

    /// Whether the repository has a commit yet.
    pub fn has_history(&self) -> bool {
        self.git(&["rev-parse", "--verify", "-q", "HEAD"]).is_ok()
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn git(&self, args: &[&str]) -> Result<String> {
        git_in(Path::new("git"), &self.dir, args)
    }
}

/// Whether two paths name the same folder.
fn same(a: &Path, b: &Path) -> bool {
    matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Runs git in `dir`: its stdout, or an error with its stderr.
fn git_in(git: &Path, dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new(git)
        .arg("-C")
        .arg(dir)
        .args(args)
        // A parent repository's variables must not point git elsewhere.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .output()
        .with_context(|| format!("running {}", git.display()))?;
    if !out.status.success() {
        bail!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) -> Vec<String> {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
    }

    #[test]
    fn a_first_start_writes_the_config_and_dashboards_and_commits_only_them() {
        let d = tempfile::tempdir().unwrap();
        let (file, boards) = (d.path().join("tiny-eye.yaml"), d.path().join("dashboards"));
        assert!(write_starter(&file).unwrap());
        assert!(!write_starter(&file).unwrap(), "only once");
        write_examples(&boards).unwrap();
        std::fs::create_dir_all(d.path().join("data")).unwrap();
        std::fs::write(d.path().join("data/catalog.ducklake"), "x").unwrap();
        std::fs::write(d.path().join("tiny-eye.env"), "TOKEN=secret").unwrap();
        let r = Repo::open(d.path()).unwrap();
        assert!(!r.has_history());
        assert!(r.commit(&[&file, &boards], "first start").unwrap());
        assert_eq!(git(d.path(), &["ls-files"]), [".gitignore", "dashboards/self.yaml", "tiny-eye.yaml"], "data and secrets stay out");
        assert_eq!(git(d.path(), &["status", "--porcelain", "--ignored"]), ["?? tiny-eye.env", "!! data/"]);
        assert!(!r.commit(&[&file], "again").unwrap(), "nothing changed, no commit");
        std::fs::write(&file, "query: { workers: 8 }\n").unwrap();
        assert!(r.commit(&[&file, &boards], "edited").unwrap());
        assert_eq!(git(d.path(), &["log", "--format=%s"]), ["edited", "first start"]);
    }

    #[test]
    fn the_starter_config_is_all_defaults() {
        let d = tempfile::tempdir().unwrap();
        let c = engine::config::Config::load_text(Some(STARTER), &d.path().join("tiny-eye.yaml")).unwrap();
        let dflt = engine::config::Config::from_layers(None, &[]).unwrap();
        assert_eq!(c.server.listen, dflt.server.listen);
        assert_eq!(c.catalog.url, d.path().join("data/catalog.ducklake").display().to_string(), "paths land in the folder");
    }

    #[test]
    fn an_existing_dashboards_folder_gets_no_examples_and_does_not_stop_a_commit() {
        let d = tempfile::tempdir().unwrap();
        let (file, boards) = (d.path().join("tiny-eye.yaml"), d.path().join("dashboards"));
        std::fs::create_dir_all(&boards).unwrap();
        write_starter(&file).unwrap();
        write_examples(&boards).unwrap();
        assert!(!boards.join("self.yaml").exists());
        let r = Repo::open(d.path()).unwrap();
        assert!(r.commit(&[&file, &boards], "first").unwrap());
        std::fs::write(&file, "query: { workers: 8 }\n").unwrap();
        assert!(r.commit(&[&file, &boards], "edited").unwrap(), "an empty folder is no reason to fail");
    }

    #[test]
    fn no_history_inside_another_repository_without_git_or_in_a_home_folder() {
        let d = tempfile::tempdir().unwrap();
        Repo::open(d.path()).unwrap();
        let inner = d.path().join("examples/demo");
        std::fs::create_dir_all(&inner).unwrap();
        let why = Repo::open(&inner).unwrap_err();
        assert!(why.contains("inside the git repository"), "{why}");
        assert!(!inner.join(".git").exists(), "no nested repository");

        let e = tempfile::tempdir().unwrap();
        let why = Repo::open_with(e.path(), None, Path::new("/no/such/git")).unwrap_err();
        assert!(why.contains("not installed"), "{why}");
        let why = Repo::open_with(e.path(), Some(e.path()), Path::new("git")).unwrap_err();
        assert!(why.contains("a folder of its own"), "{why}");
        assert!(!e.path().join(".git").exists(), "~/tiny-eye.yaml never makes the home folder a repository");
    }

    #[test]
    fn only_the_given_paths_inside_the_folder_are_committed() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".gitignore"), "*.env\n").unwrap();
        std::fs::write(d.path().join("tiny-eye.env"), "TOKEN=secret").unwrap();
        std::fs::write(d.path().join("notes.txt"), "mine").unwrap();
        std::fs::write(d.path().join("tiny-eye.yaml"), "").unwrap();
        let r = Repo::open(d.path()).unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join(".gitignore")).unwrap(), "*.env\n", "your .gitignore stays");
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(other.path().join("boards")).unwrap();
        std::fs::write(other.path().join("boards/x.yaml"), "x").unwrap();
        let outside = d.path().join("..").join(other.path().file_name().unwrap()).join("boards");
        // dashboards.dir `.` (the folder itself) or `../boards` (outside): never added.
        assert!(!r.commit(&[d.path(), &outside], "nothing of ours").unwrap());
        assert!(r.commit(&[&d.path().join("tiny-eye.yaml"), d.path(), &outside], "config").unwrap());
        assert_eq!(git(d.path(), &["ls-files"]), [".gitignore", "tiny-eye.yaml"], "notes.txt and tiny-eye.env stay out");
    }
}
