//! The built-in login: named accounts with Argon2id password hashes (PHC strings, salted), for
//! a single user or a small team, configured without an external identity provider.

use crate::{Begin, Field, IdentityProvider, Principal, Refused};
use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// The default [`Lockout`]: 5 failures in a row lock an account name for 15 minutes.
const MAX_FAILURES: u32 = 5;
const LOCK_S: u64 = 900;

/// Failed sign-ins in a row that lock an account name, and for how long.
#[derive(Debug, Clone, Copy)]
pub struct Lockout {
    pub failures: u32,
    pub duration: std::time::Duration,
}

impl Default for Lockout {
    fn default() -> Lockout {
        Lockout { failures: MAX_FAILURES, duration: std::time::Duration::from_secs(LOCK_S) }
    }
}
/// Password checks running at once. Each Argon2 check takes ~19 MiB and a core for ~50 ms; a
/// flood beyond this is told to retry instead of exhausting the node.
const CHECKS_AT_ONCE: usize = 4;
/// Most names whose attempts are remembered. Every name is treated alike (a real and a made-up
/// name must not be told apart), and the password-check rate bounds how many can be recent.
const MAX_TRACKED: usize = 100_000;
/// How long a sign-in waits for a password-check slot before it is told the server is busy.
const CHECK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// One person who may sign in.
#[derive(Debug, Clone)]
pub struct Account {
    pub name: String,
    /// `$argon2id$v=19$m=…,t=…,p=…$<salt>$<hash>`, from [`hash_password`].
    pub password_hash: String,
    pub scopes: Vec<String>,
}

/// A PHC string for `password`: Argon2id with the default (OWASP) parameters and a random salt.
pub fn hash_password(password: &str) -> anyhow::Result<String> {
    Ok(Argon2::default().hash_password(password.as_bytes()).map_err(|e| anyhow::anyhow!("hashing: {e}"))?.to_string())
}

/// Changes with the account's password hash: a sign-in made with an old password ends at its
/// next refresh. (A hash of the hash: the store never holds anything a password can be checked
/// against.)
fn stamp(a: &Account) -> String {
    crate::sha256(&a.password_hash)[..16].to_string()
}

fn verify(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

/// Accounts from configuration. A wrong name costs the same time as a wrong password (a dummy
/// hash is checked), and an account name is locked after repeated failures.
#[derive(Clone)]
pub struct Accounts {
    accounts: Arc<Vec<Account>>,
    dummy: Arc<String>,
    failures: Arc<Mutex<HashMap<String, Tries>>>,
    checks: Arc<tokio::sync::Semaphore>,
    lockout: Lockout,
}

impl Accounts {
    /// Checks every hash is an Argon2 PHC string and names are unique.
    pub fn new(accounts: Vec<Account>) -> anyhow::Result<Accounts> {
        let mut seen = std::collections::HashSet::new();
        for a in &accounts {
            anyhow::ensure!(!a.name.trim().is_empty(), "an account needs a name");
            anyhow::ensure!(seen.insert(a.name.clone()), "account {:?} is listed twice", a.name);
            let h = PasswordHash::new(&a.password_hash).map_err(|e| {
                anyhow::anyhow!("account {:?}: password_hash is not a PHC string ({e}); make one with `hash-password`", a.name)
            })?;
            anyhow::ensure!(
                h.algorithm.as_str().starts_with("argon2"),
                "account {:?}: password_hash must be Argon2 (got {})",
                a.name,
                h.algorithm
            );
        }
        Ok(Accounts {
            accounts: Arc::new(accounts),
            dummy: Arc::new(hash_password("not a password of anyone")?),
            failures: Default::default(),
            checks: Arc::new(tokio::sync::Semaphore::new(CHECKS_AT_ONCE)),
            lockout: Lockout::default(),
        })
    }

    /// The same accounts with another lockout policy (at least one failure).
    pub fn with_lockout(mut self, lockout: Lockout) -> Accounts {
        self.lockout = Lockout { failures: lockout.failures.max(1), ..lockout };
        self
    }

    /// Counts an attempt *before* the password is checked, so parallel guesses cannot all pass
    /// the lock. A success clears the count ([`Self::succeeded`]).
    fn attempt(&self, name: &str, now: u64) -> Attempt {
        let mut f = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        // Bound the table: names are attacker-chosen. Only entries that no longer matter go: not
        // locked and not tried within the lock duration. The old bound dropped every unlocked
        // entry, so locked made-up names reset a real account's count on each attempt (#72).
        // Real and made-up names are treated alike, so the answers cannot tell them apart.
        let window = self.lockout.duration.as_secs();
        if f.len() >= MAX_TRACKED {
            f.retain(|_, (_, until, last)| *until > now || *last + window > now);
        }
        if f.len() >= MAX_TRACKED && !f.contains_key(name) {
            return Attempt::Full;
        }
        let e = f.entry(name.to_string()).or_insert((0, 0, now));
        e.2 = now;
        if e.0 >= self.lockout.failures {
            if e.1 > now {
                return Attempt::Locked;
            }
            *e = (0, 0, now); // the lock ran out: count again
        }
        e.0 += 1;
        if e.0 >= self.lockout.failures {
            e.1 = now + window;
        }
        Attempt::Allowed
    }

    fn succeeded(&self, name: &str) {
        self.failures.lock().unwrap_or_else(|e| e.into_inner()).remove(name);
    }
}

/// Per name: (attempts not yet succeeded, locked until, last attempt), unix s.
type Tries = (u32, u64, u64);

/// What [`Accounts::attempt`] allows.
#[derive(Debug, PartialEq)]
enum Attempt {
    Allowed,
    /// Too many failures in a row for this name.
    Locked,
    /// Too many names were tried recently to remember one more: the same answer as busy.
    Full,
}

impl IdentityProvider for Accounts {
    fn begin(&self, _login: &str) -> Begin {
        Begin::Form(vec![
            Field { name: "username", label: "Account", secret: false },
            Field { name: "password", label: "Password", secret: true },
        ])
    }

    async fn finish(&self, input: &HashMap<String, String>) -> Result<Principal, Refused> {
        let name = input.get("username").map(|s| s.trim().to_string()).unwrap_or_default();
        let password = input.get("password").cloned().unwrap_or_default();
        // Waiters are served in arrival order, so a flood of sign-ins delays a real one instead
        // of always taking the slots before it (security #72).
        let Ok(Ok(_permit)) = tokio::time::timeout(CHECK_WAIT, self.checks.clone().acquire_owned()).await else {
            return Err(Refused::Busy("The server is busy. Try again in a moment.".into()));
        };
        let attempt = self.attempt(&name, crate::now_s());
        if attempt == Attempt::Full {
            return Err(Refused::Busy("The server is busy. Try again in a moment.".into()));
        }
        if attempt == Attempt::Locked {
            let minutes = self.lockout.duration.as_secs().div_ceil(60).max(1);
            return Err(Refused::Denied(format!(
                "Too many failed attempts for this account. Try again in {minutes} minute{}.",
                if minutes == 1 { "" } else { "s" }
            )));
        }
        let account = self.accounts.iter().find(|a| a.name == name).cloned();
        let hash = account.as_ref().map_or_else(|| self.dummy.as_ref().clone(), |a| a.password_hash.clone());
        // Argon2 is deliberately slow: off the async workers.
        let ok = tokio::task::spawn_blocking(move || verify(&password, &hash)).await.unwrap_or(false) && account.is_some();
        if ok {
            self.succeeded(&name);
        }
        match account {
            Some(a) if ok => Ok(Principal { stamp: stamp(&a), subject: a.name, scopes: a.scopes }),
            _ => Err(Refused::Denied("Wrong account or password.".into())),
        }
    }

    fn refresh(&self, p: &Principal) -> Option<Principal> {
        let a = self.accounts.iter().find(|a| a.name == p.subject)?;
        Some(Principal { subject: a.name.clone(), scopes: a.scopes.clone(), stamp: stamp(a) })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn input(u: &str, p: &str) -> HashMap<String, String> {
        HashMap::from([("username".to_string(), u.to_string()), ("password".to_string(), p.to_string())])
    }

    #[tokio::test]
    async fn passwords_are_salted_argon2id_and_checked() {
        let h1 = hash_password("correct horse").unwrap();
        let h2 = hash_password("correct horse").unwrap();
        assert!(h1.starts_with("$argon2id$"), "{h1}");
        assert_ne!(h1, h2, "a random salt per hash");
        let acc = Accounts::new(vec![Account { name: "me".into(), password_hash: h1, scopes: vec!["query".into()] }]).unwrap();
        let me = acc.finish(&input("me", "correct horse")).await.unwrap();
        assert_eq!((me.subject.as_str(), me.scopes), ("me", vec!["query".to_string()]));
        assert_eq!(me.stamp.len(), 16, "a fingerprint of the password hash");
        assert!(acc.finish(&input("me", "wrong")).await.is_err());
        assert!(acc.finish(&input("nobody", "correct horse")).await.is_err(), "an unknown name fails like a wrong password");
    }

    #[tokio::test]
    async fn repeated_failures_lock_the_account() {
        let acc = Accounts::new(vec![Account { name: "me".into(), password_hash: hash_password("pw").unwrap(), scopes: vec![] }]).unwrap();
        for _ in 0..MAX_FAILURES {
            assert_eq!(acc.finish(&input("me", "guess")).await.unwrap_err(), Refused::Denied("Wrong account or password.".into()));
        }
        let e = acc.finish(&input("me", "pw")).await.unwrap_err();
        assert_eq!(
            e,
            Refused::Denied("Too many failed attempts for this account. Try again in 15 minutes.".into()),
            "even the right password waits out the lock"
        );
    }

    /// Security #72: once the table held more than 10,000 names, every attempt dropped the
    /// half-way count of a real account, so a full table of locked fillers turned the lock off.
    #[test]
    fn a_full_table_never_forgets_a_real_account() {
        let acc = Accounts::new(vec![Account { name: "me".into(), password_hash: hash_password("pw").unwrap(), scopes: vec![] }]).unwrap();
        let now = crate::now_s();
        for i in 0..10_001 {
            for _ in 0..MAX_FAILURES {
                acc.attempt(&format!("filler{i}"), now);
            }
        }
        for _ in 0..MAX_FAILURES {
            assert_eq!(acc.attempt("me", now), Attempt::Allowed, "attempts before the lock are allowed");
        }
        assert_eq!(acc.attempt("me", now), Attempt::Locked, "the real account is locked after {MAX_FAILURES} failures");
    }

    /// A table full of recent names answers the same for a real and a made-up name (no way to
    /// tell them apart), and makes room once those names are no longer recent.
    #[test]
    fn a_full_table_treats_every_name_alike() {
        let acc = Accounts::new(vec![Account { name: "me".into(), password_hash: hash_password("pw").unwrap(), scopes: vec![] }]).unwrap();
        let now = 1_000_000;
        for i in 0..MAX_TRACKED {
            acc.attempt(&format!("filler{i}"), now);
        }
        assert_eq!(acc.attempt("me", now), Attempt::Full);
        assert_eq!(acc.attempt("nobody", now), Attempt::Full);
        let later = now + LOCK_S;
        assert_eq!(acc.attempt("me", later), Attempt::Allowed, "old unlocked names are dropped");
        assert_eq!(acc.attempt("nobody", later), Attempt::Allowed);
    }

    #[tokio::test]
    async fn the_lockout_is_configurable() {
        let acc = Accounts::new(vec![Account { name: "me".into(), password_hash: hash_password("pw").unwrap(), scopes: vec![] }])
            .unwrap()
            .with_lockout(Lockout { failures: 2, duration: std::time::Duration::from_secs(60) });
        for _ in 0..2 {
            assert!(matches!(acc.finish(&input("me", "guess")).await, Err(Refused::Denied(m)) if m.starts_with("Wrong")));
        }
        assert_eq!(
            acc.finish(&input("me", "pw")).await.unwrap_err(),
            Refused::Denied("Too many failed attempts for this account. Try again in 1 minute.".into())
        );
    }

    #[tokio::test]
    async fn a_new_password_changes_the_stamp() {
        let account = |h: String| Account { name: "me".into(), password_hash: h, scopes: vec!["query".into()] };
        let old = Accounts::new(vec![account(hash_password("old password").unwrap())]).unwrap();
        let signed_in = old.finish(&input("me", "old password")).await.unwrap();
        assert_eq!(old.refresh(&signed_in).unwrap().stamp, signed_in.stamp, "same password, same stamp");
        let new = Accounts::new(vec![account(hash_password("new password").unwrap())]).unwrap();
        assert_ne!(new.refresh(&signed_in).unwrap().stamp, signed_in.stamp, "the grant made with the old password ends");
    }

    #[test]
    fn configuration_mistakes_are_refused() {
        let a = |n: &str, h: &str| Account { name: n.into(), password_hash: h.into(), scopes: vec![] };
        assert!(Accounts::new(vec![a("me", "plaintext")]).is_err());
        let h = hash_password("x").unwrap();
        assert!(Accounts::new(vec![a("me", &h), a("me", &h)]).is_err(), "duplicate names");
        assert!(Accounts::new(vec![a(" ", &h)]).is_err());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod concurrency {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn parallel_guesses_cannot_pass_the_lock_or_the_check_limit() {
        let acc = Accounts::new(vec![Account { name: "me".into(), password_hash: hash_password("pw").unwrap(), scopes: vec![] }]).unwrap();
        let input = HashMap::from([("username".to_string(), "me".to_string()), ("password".to_string(), "guess".to_string())]);
        let tries: Vec<_> = (0..40)
            .map(|_| {
                let (acc, input) = (acc.clone(), input.clone());
                tokio::spawn(async move { acc.finish(&input).await.unwrap_err() })
            })
            .collect();
        let (mut wrong, mut busy) = (0, 0);
        for t in tries {
            match t.await.unwrap() {
                Refused::Denied(m) if m == "Wrong account or password." => wrong += 1,
                Refused::Busy(_) => busy += 1,
                Refused::Denied(m) => assert!(m.contains("Too many"), "{m}"),
            }
        }
        assert!(wrong <= MAX_FAILURES as usize, "{wrong} passwords were checked; at most {MAX_FAILURES} may be");
        assert!(busy <= 40, "busy only after waiting {CHECK_WAIT:?} for a slot");
    }

    /// Security #72: with every slot taken, a sign-in waits its turn instead of being refused at
    /// once, so four flooding requests cannot keep everyone else out.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sign_ins_wait_for_a_free_check() {
        let acc = Accounts::new(vec![Account { name: "me".into(), password_hash: hash_password("pw").unwrap(), scopes: vec![] }]).unwrap();
        let held = acc.checks.clone().acquire_many_owned(CHECKS_AT_ONCE as u32).await.unwrap();
        let input = HashMap::from([("username".to_string(), "me".to_string()), ("password".to_string(), "pw".to_string())]);
        let waiting = tokio::spawn({
            let acc = acc.clone();
            async move { acc.finish(&input).await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(!waiting.is_finished(), "waits for a slot instead of answering busy");
        drop(held);
        assert!(waiting.await.unwrap().is_ok(), "signs in once a slot is free");
    }

    #[test]
    fn an_attempt_counts_before_its_password_is_checked() {
        let acc = Accounts::new(vec![]).unwrap();
        for _ in 0..MAX_FAILURES {
            assert_eq!(acc.attempt("me", 1000), Attempt::Allowed, "attempts in flight, none finished");
        }
        assert_eq!(acc.attempt("me", 1000), Attempt::Locked, "the next is refused before any check finished");
        assert_eq!(acc.attempt("me", 1000 + LOCK_S + 1), Attempt::Allowed, "until the lock runs out");
    }
}
