//! The built-in login: named accounts with Argon2id password hashes (PHC strings, salted), for
//! a single user or a small team, configured without an external identity provider.

use crate::{Begin, Field, IdentityProvider, Principal};
use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Failures in a row that lock an account name for [`LOCK_S`].
const MAX_FAILURES: u32 = 5;
const LOCK_S: u64 = 900;
/// Password checks running at once. Each Argon2 check takes ~19 MiB and a core for ~50 ms; a
/// flood beyond this is told to retry instead of exhausting the node.
const CHECKS_AT_ONCE: usize = 4;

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

fn verify(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

/// Accounts from configuration. A wrong name costs the same time as a wrong password (a dummy
/// hash is checked), and an account name is locked after repeated failures.
#[derive(Clone)]
pub struct Accounts {
    accounts: Arc<Vec<Account>>,
    dummy: Arc<String>,
    /// name → (attempts not yet succeeded, locked until, unix s)
    failures: Arc<Mutex<HashMap<String, (u32, u64)>>>,
    checks: Arc<tokio::sync::Semaphore>,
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
        })
    }

    /// Counts an attempt *before* the password is checked, so parallel guesses cannot all pass
    /// the lock; `false` when the name is locked. A success clears the count ([`Self::succeeded`]).
    fn attempt(&self, name: &str, now: u64) -> bool {
        let mut f = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        // Bound the table: names are attacker-chosen.
        if f.len() > 10_000 {
            f.retain(|_, (n, until)| *n >= MAX_FAILURES && *until > now);
        }
        let e = f.entry(name.to_string()).or_insert((0, 0));
        if e.0 >= MAX_FAILURES {
            if e.1 > now {
                return false;
            }
            *e = (0, 0); // the lock ran out: count again
        }
        e.0 += 1;
        if e.0 >= MAX_FAILURES {
            e.1 = now + LOCK_S;
        }
        true
    }

    fn succeeded(&self, name: &str) {
        self.failures.lock().unwrap_or_else(|e| e.into_inner()).remove(name);
    }
}

impl IdentityProvider for Accounts {
    fn begin(&self, _login: &str) -> Begin {
        Begin::Form(vec![
            Field { name: "username", label: "Account", secret: false },
            Field { name: "password", label: "Password", secret: true },
        ])
    }

    async fn finish(&self, input: &HashMap<String, String>) -> Result<Principal, String> {
        let name = input.get("username").map(|s| s.trim().to_string()).unwrap_or_default();
        let password = input.get("password").cloned().unwrap_or_default();
        let Ok(_permit) = self.checks.clone().try_acquire_owned() else {
            return Err("The server is busy. Try again in a moment.".into());
        };
        if !self.attempt(&name, crate::now_s()) {
            return Err("Too many failed attempts for this account. Try again in 15 minutes.".into());
        }
        let account = self.accounts.iter().find(|a| a.name == name).cloned();
        let hash = account.as_ref().map_or_else(|| self.dummy.as_ref().clone(), |a| a.password_hash.clone());
        // Argon2 is deliberately slow: off the async workers.
        let ok = tokio::task::spawn_blocking(move || verify(&password, &hash)).await.unwrap_or(false) && account.is_some();
        if ok {
            self.succeeded(&name);
        }
        match account {
            Some(a) if ok => Ok(Principal { subject: a.name, scopes: a.scopes }),
            _ => Err("Wrong account or password.".into()),
        }
    }

    fn refresh(&self, p: &Principal) -> Option<Principal> {
        let a = self.accounts.iter().find(|a| a.name == p.subject)?;
        Some(Principal { subject: a.name.clone(), scopes: a.scopes.clone() })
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
        assert_eq!(acc.finish(&input("me", "correct horse")).await, Ok(Principal { subject: "me".into(), scopes: vec!["query".into()] }));
        assert!(acc.finish(&input("me", "wrong")).await.is_err());
        assert!(acc.finish(&input("nobody", "correct horse")).await.is_err(), "an unknown name fails like a wrong password");
    }

    #[tokio::test]
    async fn repeated_failures_lock_the_account() {
        let acc = Accounts::new(vec![Account { name: "me".into(), password_hash: hash_password("pw").unwrap(), scopes: vec![] }]).unwrap();
        for _ in 0..MAX_FAILURES {
            assert_eq!(acc.finish(&input("me", "guess")).await.unwrap_err(), "Wrong account or password.");
        }
        let e = acc.finish(&input("me", "pw")).await.unwrap_err();
        assert!(e.contains("Too many failed attempts"), "even the right password waits out the lock: {e}");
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
            let e = t.await.unwrap();
            match e.as_str() {
                "Wrong account or password." => wrong += 1,
                "The server is busy. Try again in a moment." => busy += 1,
                e => assert!(e.contains("Too many"), "{e}"),
            }
        }
        assert!(wrong <= MAX_FAILURES as usize, "{wrong} passwords were checked; at most {MAX_FAILURES} may be");
        assert!(busy > 0, "at most {CHECKS_AT_ONCE} Argon2 checks run at once; the rest are turned away");
    }

    #[test]
    fn an_attempt_counts_before_its_password_is_checked() {
        let acc = Accounts::new(vec![]).unwrap();
        for _ in 0..MAX_FAILURES {
            assert!(acc.attempt("me", 1000), "attempts in flight, none finished");
        }
        assert!(!acc.attempt("me", 1000), "the next is refused before any check finished");
        assert!(acc.attempt("me", 1000 + LOCK_S + 1), "until the lock runs out");
    }
}
