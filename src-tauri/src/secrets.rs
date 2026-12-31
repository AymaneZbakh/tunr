//! Credential storage backed by the OS vault (Windows Credential Manager).
//! Provider passwords and portal tokens go here, never into SQLite, logs,
//! or IPC responses.

use crate::error::AppResult;

pub const SERVICE: &str = "app.tunr.player";

pub struct SecretStore {
    service: String,
}

impl Default for SecretStore {
    fn default() -> Self {
        Self::new(SERVICE)
    }
}

impl SecretStore {
    pub fn new(service: &str) -> Self {
        Self { service: service.to_owned() }
    }

    fn entry(&self, account: &str) -> AppResult<keyring::Entry> {
        Ok(keyring::Entry::new(&self.service, account)?)
    }

    pub fn set(&self, account: &str, secret: &str) -> AppResult<()> {
        self.entry(account)?.set_password(secret)?;
        Ok(())
    }

    pub fn get(&self, account: &str) -> AppResult<Option<String>> {
        match self.entry(account)?.get_password() {
            Ok(s) => Ok(Some(s)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn delete(&self, account: &str) -> AppResult<()> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Names of the stored accounts that start with `prefix`; the secrets
    /// themselves are not looked at.
    #[cfg(windows)]
    pub fn accounts(&self, prefix: &str) -> AppResult<Vec<String>> {
        use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
        use windows_sys::Win32::Security::Credentials::{CredEnumerateW, CredFree, CREDENTIALW};
        // The credential crate names an entry "<account>.<service>".
        let suffix = format!(".{}", self.service);
        let filter: Vec<u16> = format!("{prefix}*").encode_utf16().chain([0]).collect();
        let mut count = 0u32;
        let mut list: *mut *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: a null-terminated filter and valid out-pointers; the list is
        // read only for the count returned, and freed once.
        unsafe {
            if CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut list) == 0 {
                let e = std::io::Error::last_os_error();
                return if e.raw_os_error() == Some(ERROR_NOT_FOUND as i32) { Ok(Vec::new()) } else { Err(e.into()) };
            }
            let names = std::slice::from_raw_parts(list, count as usize).iter().filter_map(|&c| {
                let name = (*c).TargetName;
                if name.is_null() {
                    return None;
                }
                let len = (0..).take_while(|&i| *name.add(i) != 0).count();
                let name = String::from_utf16(std::slice::from_raw_parts(name, len)).ok()?;
                name.strip_suffix(&suffix).filter(|a| a.starts_with(prefix)).map(str::to_owned)
            });
            let names = names.collect();
            CredFree(list.cast());
            Ok(names)
        }
    }

    #[cfg(not(windows))]
    pub fn accounts(&self, _prefix: &str) -> AppResult<Vec<String>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Touches the real OS credential vault; run with `cargo test -- --ignored`.
    #[test]
    #[ignore = "uses the OS credential store"]
    fn round_trips_through_os_vault() {
        let store = SecretStore::new("app.tunr.player.test");
        let account = format!("test-{}", uuid::Uuid::new_v4());
        assert_eq!(store.get(&account).unwrap(), None);
        store.set(&account, "s3cret").unwrap();
        assert_eq!(store.get(&account).unwrap().as_deref(), Some("s3cret"));
        store.delete(&account).unwrap();
        assert_eq!(store.get(&account).unwrap(), None);
    }
}
