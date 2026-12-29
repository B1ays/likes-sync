//! The desktop's password store (Secret Service). Entries are found by the attributes the
//! `keyring` crate gave them: the keys earlier versions stored must be found.

use std::collections::HashMap;

use anyhow::{Result, bail};
use dbus_secret_service::{EncryptionType, Item, SecretService};

pub struct Entry<'a> {
    pub service: &'a str,
    pub account: &'a str,
}

impl Entry<'_> {
    pub fn get(&self) -> Result<Option<Vec<u8>>> {
        self.with_item(|item| item.get_secret())
    }

    /// Stores a secret where there is none yet.
    pub fn create(&self, secret: &[u8]) -> Result<()> {
        let store = connect()?;
        let collection = store.get_default_collection()?;
        if collection.is_locked()? {
            collection.unlock()?;
        }
        let mut attributes = self.attributes();
        attributes.insert("application", "rust-keyring");
        let label = format!("{}@{}", self.account, self.service);
        collection.create_item(&label, attributes, secret, true, "text/plain")?;
        Ok(())
    }

    #[cfg(test)]
    pub fn delete(&self) -> Result<Option<()>> {
        self.with_item(|item| item.delete())
    }

    fn attributes(&self) -> HashMap<&str, &str> {
        [("target", "default"), ("service", self.service), ("username", self.account)].into()
    }

    /// None: there is no such entry.
    fn with_item<T>(
        &self,
        act: impl FnOnce(&Item) -> Result<T, dbus_secret_service::Error>,
    ) -> Result<Option<T>> {
        let store = connect()?;
        let found = store.search_items(self.attributes())?;
        let mut items = found.unlocked.iter().chain(&found.locked);
        let Some(item) = items.next() else { return Ok(None) };
        if items.next().is_some() {
            bail!("several entries for {} in the password store", self.service);
        }
        if item.is_locked()? {
            item.unlock()?;
        }
        Ok(Some(act(item)?))
    }
}

fn connect() -> Result<SecretService> {
    // the secret does not cross the bus as plain text
    Ok(SecretService::connect(EncryptionType::Dh)?)
}
