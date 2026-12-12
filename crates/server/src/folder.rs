//! The config folder (CLAUDE.md principle 4): `tiny-eye.yaml` and `dashboards/` in one folder
//! that is a git repository, `data/` beside them ignored. The first start writes the config and
//! the example dashboards; every save after that is a commit. Git is the `git` program: without
//! it, or in a folder inside another repository, saves still work and nothing is committed.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// The config a first start writes: comments only, so every value is the built-in default.
pub const STARTER: &str = include_str!("../../../config/starter.yaml");
/// The first line of the `.gitignore` tiny-eye writes (and so may rewrite).
const IGNORE_HEADER: &str = "# tiny-eye keeps only its config and dashboards in git; data/ and secrets stay out.";
/// The dashboards a first start writes when the folder has none.
const EXAMPLE_DASHBOARDS: [(&str, &str); 1] = [("self.yaml", include_str!("../../../dashboards/self.yaml"))];

/// Writes `file` (and the example dashboards, if `dashboards_dir` does not exist) when `file`
/// does not exist yet. Returns whether it did: this is a first start. A file named with
/// `--config` (not `default`) starts a folder only where there is none yet, or an empty one: a
/// mistyped path next to other files fails instead of starting an empty node.
pub fn first_start(file: &Path, default: bool, dashboards_dir: impl Fn() -> Result<PathBuf>) -> Result<bool> {
    if file.exists() {
        return Ok(false);
    }
    let dir = engine::config::folder_of(file);
    if !default && std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_some()) {
        bail!(
            "no config file {}: check the path (a new config folder starts in a new or empty folder; \
             to use this one, create the file, empty or not)",
            file.display()
        );
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("creating the config folder {}", dir.display()))?;
    std::fs::write(file, STARTER).with_context(|| format!("writing {}", file.display()))?;
    let dashboards = dashboards_dir()?;
    if !dashboards.exists() {
        std::fs::create_dir_all(&dashboards).with_context(|| format!("creating {}", dashboards.display()))?;
        for (name, text) in EXAMPLE_DASHBOARDS {
            std::fs::write(dashboards.join(name), text)?;
        }
    }
    Ok(true)
}

/// A folder tiny-eye commits to. Commits are serialised: two saves never race on git's index.
#[derive(Debug)]
pub struct Repo {
    dir: PathBuf,
    git: PathBuf,
    lock: Mutex<()>,
}

/// What [`Repo::open`] found.
#[derive(Debug)]
pub enum Opened {
    Repo(Repo),
    /// No history, with the reason to log.
    Off(String),
}

impl Repo {
    /// `dir` as a repository: `git init` (with a `.gitignore` that keeps only `keep`, names
    /// relative to `dir`) when it is in none; off when git is missing or `dir` lies inside
    /// another repository, which is left alone. A home folder or `/` is never made a repository.
    pub fn open(dir: &Path, keep: &[&str]) -> Opened {
        Self::open_with(Path::new("git"), dir, keep, std::env::var_os("HOME").map(PathBuf::from).as_deref())
    }

    fn open_with(git: &Path, dir: &Path, keep: &[&str], home: Option<&Path>) -> Opened {
        let repo = Repo { dir: dir.to_path_buf(), git: git.to_path_buf(), lock: Mutex::new(()) };
        let canon = |p: &Path| std::fs::canonicalize(p).ok();
        if dir.parent().is_none() || home.is_some_and(|h| canon(h) == canon(dir)) {
            return Opened::Off(format!(
                "{} holds more than tiny-eye: put the config in a folder of its own for git history",
                dir.display()
            ));
        }
        if repo.run(&["--version"]).is_err() {
            return Opened::Off("git is not installed: saves work, but have no history".into());
        }
        let mut ours = false;
        match repo.run(&["rev-parse", "--show-toplevel"]) {
            Ok(top) => {
                let same = |a: &Path| std::fs::canonicalize(a).ok();
                if same(Path::new(top.trim())) != same(dir) {
                    return Opened::Off(format!(
                        "{} is inside the git repository {}: tiny-eye does not commit to it",
                        dir.display(),
                        top.trim()
                    ));
                }
            }
            Err(_) => {
                if let Err(e) = repo.run(&["init", "-q"]) {
                    return Opened::Off(format!("git init in {} failed: {e:#}", dir.display()));
                }
                ours = true;
            }
        }
        if let Err(e) = repo.write_ignore(keep, ours) {
            return Opened::Off(format!("writing {}/.gitignore failed: {e:#}", dir.display()));
        }
        Opened::Repo(repo)
    }

    /// The `.gitignore` tiny-eye owns: everything out but `keep`, rewritten at each start so a
    /// moved or nested dashboards folder stays in. It is created only in a repository tiny-eye
    /// made (`new`); a repository of yours keeps its own rules, and so does a `.gitignore` you wrote.
    fn write_ignore(&self, keep: &[&str], new: bool) -> Result<()> {
        let path = self.dir.join(".gitignore");
        match std::fs::read_to_string(&path) {
            Ok(t) if !t.starts_with(IGNORE_HEADER) => return Ok(()),
            Err(_) if !new => return Ok(()),
            _ => {}
        }
        let mut lines = vec![IGNORE_HEADER.to_string(), "/*".into(), "!/.gitignore".into()];
        for k in keep {
            // git cannot re-include a path whose parent is excluded: open each parent first.
            let parts: Vec<&str> = k.trim_matches('/').split('/').collect();
            for i in 1..parts.len() {
                let parent = parts[..i].join("/");
                for l in [format!("!/{parent}/"), format!("/{parent}/*")] {
                    if !lines.contains(&l) {
                        lines.push(l);
                    }
                }
            }
            lines.push(format!("!/{}", parts.join("/")));
        }
        let text = lines.join("\n") + "\n";
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&path, text)?;
        }
        Ok(())
    }

    /// Commits the changes to `paths` (inside the folder; others are skipped) with `message`.
    /// Returns whether there was anything to commit.
    pub fn commit(&self, paths: &[&Path], message: &str) -> Result<bool> {
        let _one = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut spec: Vec<String> = vec![];
        for p in std::iter::once(&self.dir.join(".gitignore").as_path()).chain(paths) {
            let p = if p.is_absolute() { p.to_path_buf() } else { self.dir.join(p) };
            let inside = std::fs::canonicalize(p.parent().unwrap_or(&p)).ok().zip(std::fs::canonicalize(&self.dir).ok());
            if p.exists() && inside.is_some_and(|(a, d)| a.starts_with(&d)) {
                spec.push(p.display().to_string());
            }
        }
        // Without a path git would stage the whole worktree: data and secrets included.
        if spec.is_empty() {
            return Ok(false);
        }
        let on = |args: &[&str]| -> Result<String> {
            let all: Vec<&str> = args.iter().copied().chain(["--"]).chain(spec.iter().map(String::as_str)).collect();
            self.run(&all)
        };
        on(&["add", "-A"])?;
        if on(&["diff", "--cached", "--quiet"]).is_ok() {
            return Ok(false);
        }
        let who = ["-c", "user.name=tiny-eye", "-c", "user.email=tiny-eye@localhost", "-c", "commit.gpgsign=false"];
        on(&[&who[..], &["commit", "-q", "--no-verify", "-m", message]].concat())?;
        Ok(true)
    }

    /// Whether the repository has a commit yet.
    pub fn has_history(&self) -> bool {
        self.run(&["rev-parse", "--verify", "-q", "HEAD"]).is_ok()
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Runs git in the folder; its stdout, or an error with its stderr.
    fn run(&self, args: &[&str]) -> Result<String> {
        let out = Command::new(&self.git)
            .arg("-C")
            .arg(&self.dir)
            .args(args)
            // A hook or a parent repository's variables must not point git elsewhere.
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .with_context(|| format!("running {}", self.git.display()))?;
        if !out.status.success() {
            bail!("git {}: {}", args.first().unwrap_or(&""), String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn repo(dir: &Path) -> Repo {
        match Repo::open(dir, &["tiny-eye.yaml", "dashboards"]) {
            Opened::Repo(r) => r,
            Opened::Off(why) => panic!("{why}"),
        }
    }

    fn log(dir: &Path) -> Vec<String> {
        let out = Command::new("git").arg("-C").arg(dir).args(["log", "--format=%s"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
    }

    fn files(dir: &Path) -> Vec<String> {
        let out = Command::new("git").arg("-C").arg(dir).args(["ls-files"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
    }

    #[test]
    fn a_first_start_writes_the_config_and_dashboards_and_commits_only_them() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("tiny-eye.yaml");
        assert!(first_start(&file, true, || Ok(d.path().join("dashboards"))).unwrap());
        assert!(!first_start(&file, true, || Ok(d.path().join("dashboards"))).unwrap(), "only once");
        std::fs::create_dir_all(d.path().join("data")).unwrap();
        std::fs::write(d.path().join("data/catalog.ducklake"), "x").unwrap();
        std::fs::write(d.path().join("tiny-eye.env"), "TOKEN=secret").unwrap();
        let r = repo(d.path());
        assert!(!r.has_history());
        assert!(r.commit(&[&file, &d.path().join("dashboards")], "first start").unwrap());
        assert_eq!(files(d.path()), [".gitignore", "dashboards/self.yaml", "tiny-eye.yaml"], "data and secrets stay out");
        let status = Command::new("git").arg("-C").arg(d.path()).args(["status", "--porcelain"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&status.stdout), "", "and a `git add .` by hand would not pick them up either");
        assert!(!r.commit(&[&file], "again").unwrap(), "nothing changed, no commit");
        std::fs::write(&file, "query: { workers: 8 }\n").unwrap();
        assert!(r.commit(&[&file], "edited").unwrap());
        assert_eq!(log(d.path()), ["edited", "first start"]);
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
    fn a_folder_inside_another_repository_is_left_alone() {
        let d = tempfile::tempdir().unwrap();
        let outer = repo(d.path());
        assert!(!outer.has_history());
        let inner = d.path().join("examples/demo");
        std::fs::create_dir_all(&inner).unwrap();
        match Repo::open(&inner, &["tiny-eye.yaml"]) {
            Opened::Off(why) => assert!(why.contains("inside the git repository"), "{why}"),
            Opened::Repo(_) => panic!("must not commit to the enclosing repository"),
        }
        assert!(!inner.join(".git").exists(), "no nested repository");
    }

    #[test]
    fn without_git_saves_have_no_history() {
        let d = tempfile::tempdir().unwrap();
        match Repo::open_with(Path::new("/no/such/git"), d.path(), &[], None) {
            Opened::Off(why) => assert!(why.contains("not installed"), "{why}"),
            Opened::Repo(_) => panic!("no git, no repository"),
        }
    }

    #[test]
    fn a_home_folder_is_never_made_a_repository() {
        let d = tempfile::tempdir().unwrap();
        match Repo::open_with(Path::new("git"), d.path(), &[], Some(d.path())) {
            Opened::Off(why) => assert!(why.contains("a folder of its own"), "{why}"),
            Opened::Repo(_) => panic!("~/tiny-eye.yaml must not turn the home folder into a repository"),
        }
        assert!(!d.path().join(".git").exists());
    }

    #[test]
    fn a_mistyped_config_path_fails_instead_of_starting_empty() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("tiny-eye.yaml"), "").unwrap();
        let typo = d.path().join("tiny-eye.yml");
        let e = first_start(&typo, false, || Ok(d.path().join("dashboards"))).unwrap_err();
        assert!(format!("{e:#}").contains("check the path"), "{e:#}");
        assert!(!typo.exists());
        let new = d.path().join("new/tiny-eye.yaml");
        assert!(first_start(&new, false, || Ok(d.path().join("new/dashboards"))).unwrap(), "a new folder starts");
    }

    #[test]
    fn a_moved_or_nested_dashboards_folder_stays_in_git() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("tiny-eye.yaml"), "").unwrap();
        repo(d.path()).commit(&[&d.path().join("tiny-eye.yaml")], "first").unwrap();
        let boards = d.path().join("ui/boards");
        std::fs::create_dir_all(&boards).unwrap();
        std::fs::write(boards.join("x.yaml"), "x").unwrap();
        std::fs::write(d.path().join("ui/other.txt"), "x").unwrap();
        let r = match Repo::open(d.path(), &["tiny-eye.yaml", "ui/boards"]) {
            Opened::Repo(r) => r,
            Opened::Off(why) => panic!("{why}"),
        };
        assert!(r.commit(&[&boards], "moved").unwrap());
        assert_eq!(files(d.path()), [".gitignore", "tiny-eye.yaml", "ui/boards/x.yaml"]);
        let status = Command::new("git").arg("-C").arg(d.path()).args(["status", "--porcelain"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&status.stdout), "", "ui/other.txt stays ignored");
    }

    #[test]
    fn a_repository_of_your_own_is_never_swept_in_whole() {
        let d = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| Command::new("git").arg("-C").arg(d.path()).args(args).output().unwrap();
        git(&["init", "-q"]);
        std::fs::write(d.path().join("tiny-eye.env"), "TOKEN=secret").unwrap();
        let r = repo(d.path());
        assert!(!d.path().join(".gitignore").exists(), "your repository keeps its own ignore rules");
        let elsewhere = tempfile::tempdir().unwrap();
        assert!(!r.commit(&[&elsewhere.path().join("x.yaml")], "nothing of ours").unwrap());
        assert!(files(d.path()).is_empty(), "no path, no commit: tiny-eye.env stays untracked");
    }

    #[test]
    fn files_outside_the_folder_are_not_committed() {
        let d = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("x.yaml"), "x").unwrap();
        let r = repo(d.path());
        assert!(r.commit(&[&other.path().join("x.yaml")], "outside").unwrap(), "the .gitignore is committed");
        assert_eq!(files(d.path()), [".gitignore"]);
    }
}
