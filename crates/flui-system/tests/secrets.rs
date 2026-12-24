//! The handle of the application's secrets over its scripted system, on every
//! platform: what it refuses before asking, what it hands back, and what a
//! restart finds.

use flui_platform::capability::scripted::Scenario;
use flui_system::secrets::{SecretBytes, SecretCapability, SecretError, SecretName, Secrets};
use flui_system::testing::{ScriptedSystem, SecretVault};
use flui_testing::host::{HeadlessHost, HeadlessWindow};

use crate::{acquire_on, settled};

const SESSION: SecretName = SecretName::from_static("session");

fn over(vault: &SecretVault) -> (HeadlessHost, ScriptedSystem, Secrets) {
    let scenario = Scenario::new();
    let plugin = ScriptedSystem::on(&scenario);
    plugin.secrets().set_vault(vault.clone());
    let mut host = HeadlessHost::with_scenario(HeadlessWindow::new(10, 10), &scenario, &plugin);
    let secrets = acquire_on::<SecretCapability>(&mut host).expect("scripted");
    (host, plugin, secrets)
}

fn read(host: &mut HeadlessHost, secrets: &Secrets) -> Result<Option<String>, SecretError> {
    let read = settled(host, secrets.read(&SESSION)).expect("answered");
    read.map(|secret| secret.map(|secret| secret.expose_str().expect("text").to_owned()))
}

/// What one run writes the next one reads, and what is removed is gone.
#[test]
fn a_secret_outlives_the_run_that_wrote_it() {
    let vault = SecretVault::new();
    let (mut host, _, secrets) = over(&vault);
    assert_eq!(read(&mut host, &secrets), Ok(None));
    let written = secrets.write(&SESSION, "token".to_owned());
    // Asked before the write is answered: it reads what was written.
    assert_eq!(read(&mut host, &secrets), Ok(Some("token".to_owned())));
    assert_eq!(settled(&mut host, written), Ok(Ok(())));
    drop((host, secrets));

    let (mut host, _, secrets) = over(&vault);
    assert_eq!(read(&mut host, &secrets), Ok(Some("token".to_owned())));
    let removed = secrets.remove(&SESSION);
    assert_eq!(settled(&mut host, removed), Ok(Ok(())));
    assert_eq!(read(&mut host, &secrets), Ok(None));
    assert_eq!(vault.names(), Vec::<String>::new());
}

/// A secret too long for the store is refused without asking it, and leaves
/// what is stored.
#[test]
fn a_secret_past_the_bound_is_refused_and_the_old_one_stays() {
    let vault = SecretVault::new();
    vault.put(&SESSION, "old".to_owned());
    let (mut host, _, secrets) = over(&vault);
    let len = SecretBytes::MAX_LEN + 1;
    let long = secrets.write(&SESSION, vec![b'x'; len]);
    assert_eq!(
        settled(&mut host, long),
        Ok(Err(SecretError::TooLong { len }))
    );
    assert_eq!(read(&mut host, &secrets), Ok(Some("old".to_owned())));
    let longest = secrets.write(&SESSION, vec![b'x'; SecretBytes::MAX_LEN]);
    assert_eq!(settled(&mut host, longest), Ok(Ok(())));
}

/// A store that is locked and a secret whose key is gone are two answers: the
/// first leaves the secret for later, the second for the application to
/// replace.
#[test]
fn a_locked_store_and_a_lost_key_are_told_apart() {
    let vault = SecretVault::new();
    vault.put(&SESSION, "token".to_owned());
    let (mut host, system, secrets) = over(&vault);
    system.secrets().refuse(SecretError::Locked);
    assert_eq!(read(&mut host, &secrets), Err(SecretError::Locked));
    let refused = secrets.remove(&SESSION);
    assert_eq!(settled(&mut host, refused), Ok(Err(SecretError::Locked)));
    system.secrets().refuse(None);
    assert_eq!(read(&mut host, &secrets), Ok(Some("token".to_owned())));

    vault.damage(&SESSION);
    assert_eq!(read(&mut host, &secrets), Err(SecretError::Unreadable));
    let anew = secrets.write(&SESSION, "new token".to_owned());
    assert_eq!(settled(&mut host, anew), Ok(Ok(())));
    assert_eq!(read(&mut host, &secrets), Ok(Some("new token".to_owned())));
}

#[test]
fn a_name_holds_only_what_every_store_takes() {
    let longest = "a".repeat(SecretName::MAX_LEN);
    for taken in ["a", "7", "con", "account-7.token", "a_b", &longest] {
        let name = SecretName::try_new(taken).expect(taken);
        assert_eq!(name.as_str(), taken);
    }
    let long = "a".repeat(SecretName::MAX_LEN + 1);
    for refused in [
        "", "Session", ".hidden", "-a", "a/b", "a\\b", "a b", "é", &long,
    ] {
        assert!(SecretName::try_new(refused).is_err(), "{refused:?}");
    }
}
