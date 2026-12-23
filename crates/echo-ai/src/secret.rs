//! Keys, kept where the system keeps passwords: the keychain of a Mac, the Credential Manager of Windows.
//!
//! The system may ask the user before it hands a key over, so nothing here belongs on an interface thread.

use anyhow::{Context as _, Result};
use keyring::{Entry, Error};

use crate::Service;

fn entry(service: Service) -> Result<Entry> {
    let account = serde_json::to_value(service)?.as_str().unwrap_or_default().to_owned();
    Entry::new("Echo", &account).context("the system's password store cannot be opened")
}

pub fn load(service: Service) -> Result<Option<String>> {
    match entry(service)?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(Error::NoEntry) => Ok(None),
        Err(error) => Err(error).context("the system did not hand over the key"),
    }
}

/// An empty key removes the old one.
pub fn save(service: Service, key: &str) -> Result<()> {
    let entry = entry(service)?;
    if key.is_empty() {
        return match entry.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(error).context("the key could not be removed"),
        };
    }
    entry.set_password(key).context("the key could not be saved")
}
