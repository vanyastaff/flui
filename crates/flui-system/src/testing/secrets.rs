//! A simulated system's store of secrets: [`ScriptedSecrets`] over a
//! [`SecretVault`] that outlives the providers, as a keychain outlives the
//! process.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use flui_platform::capability::Resolver;

use crate::secrets::{
    SecretBackend, SecretBytes, SecretChange, SecretError, SecretName, SecretRead,
};

/// What a simulated system keeps for the application.
///
/// Cheap to clone; clones share the vault. A test that drops its host and
/// registers a new [`ScriptedSecrets`] over the same vault is a restart.
#[derive(Clone, Debug, Default)]
pub struct SecretVault(Rc<RefCell<BTreeMap<String, StoredSecret>>>);

#[derive(Clone, Debug)]
enum StoredSecret {
    Secret(SecretBytes),
    /// The system can no longer open it.
    Damaged,
}

impl SecretVault {
    /// A vault that keeps nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep `secret` under `name`, as an earlier run of the application did.
    pub fn put(&self, name: &SecretName, secret: impl Into<SecretBytes>) {
        self.keep(name, StoredSecret::Secret(secret.into()));
    }

    /// Lose the key of what is kept under `name`, as a device restored from a
    /// backup does: it reads as [`SecretError::Unreadable`] until it is
    /// written anew or removed.
    pub fn damage(&self, name: &SecretName) {
        self.keep(name, StoredSecret::Damaged);
    }

    /// What is kept under `name`, `None` for nothing and for what the system
    /// cannot open.
    #[must_use]
    pub fn get(&self, name: &SecretName) -> Option<SecretBytes> {
        match self.0.borrow().get(name.as_str()) {
            Some(StoredSecret::Secret(secret)) => Some(secret.clone()),
            Some(StoredSecret::Damaged) | None => None,
        }
    }

    /// The names something is kept under, in order.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.0.borrow().keys().cloned().collect()
    }

    fn keep(&self, name: &SecretName, kept: StoredSecret) {
        self.0.borrow_mut().insert(name.as_str().to_owned(), kept);
    }

    fn read(&self, name: &SecretName) -> SecretRead {
        match self.0.borrow().get(name.as_str()) {
            Some(StoredSecret::Secret(secret)) => Ok(Some(secret.clone())),
            Some(StoredSecret::Damaged) => Err(SecretError::Unreadable),
            None => Ok(None),
        }
    }
}

/// Secrets whose system is a vault in memory, which answers at the owner's
/// next turn. Cheap to clone; clones share the vault and what refuses it.
#[derive(Clone, Debug, Default)]
pub struct ScriptedSecrets {
    vault: Rc<RefCell<SecretVault>>,
    refusal: Rc<Cell<Option<SecretError>>>,
}

impl ScriptedSecrets {
    /// The vault it answers from.
    #[must_use]
    pub fn vault(&self) -> SecretVault {
        self.vault.borrow().clone()
    }

    /// Answer from `vault` from now on: an earlier run's, for a restart.
    pub fn set_vault(&self, vault: SecretVault) {
        self.vault.replace(vault);
    }

    /// Answer every request with `refusal` from now on and change nothing, as
    /// a store the user left locked does ([`SecretError::Locked`]); `None`
    /// answers from the vault again.
    pub fn refuse(&self, refusal: impl Into<Option<SecretError>>) {
        self.refusal.set(refusal.into());
    }

    fn change(&self, answer: Resolver<SecretChange>, change: impl FnOnce(&SecretVault)) {
        let answered = self.refusal.get().map_or(Ok(()), Err);
        if answered.is_ok() {
            change(&self.vault());
        }
        // A retired owner has nobody left to answer.
        let _ = answer.resolve(answered);
    }
}

impl SecretBackend for ScriptedSecrets {
    fn read(&self, name: SecretName, answer: Resolver<SecretRead>) {
        let read = match self.refusal.get() {
            Some(refusal) => Err(refusal),
            None => self.vault().read(&name),
        };
        let _ = answer.resolve(read);
    }

    fn write(&self, name: SecretName, secret: SecretBytes, answer: Resolver<SecretChange>) {
        self.change(answer, |vault| vault.put(&name, secret));
    }

    fn remove(&self, name: SecretName, answer: Resolver<SecretChange>) {
        self.change(answer, |vault| {
            vault.0.borrow_mut().remove(name.as_str());
        });
    }
}
