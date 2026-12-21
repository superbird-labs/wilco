//! The master key of saved logins in the system's own store on macOS (the login Keychain) and
//! Windows (Credential Manager), through the `keyring` crate.
use super::logins::Keyring;

/// The key's service and account names, the same on every system.
pub const SERVICE: &str = "Wilco saved logins";
pub const USER: &str = "master key";

pub struct OsKeyring(keyring::Entry);

impl OsKeyring {
    pub fn new() -> Result<OsKeyring, String> {
        keyring::Entry::new(SERVICE, USER)
            .map(OsKeyring)
            .map_err(|e| format!("The system keychain could not be opened: {e}"))
    }
}

impl Keyring for OsKeyring {
    fn get(&self) -> Result<Option<[u8; 32]>, String> {
        match self.0.get_secret() {
            Ok(b) => b
                .try_into()
                .map(Some)
                .map_err(|_| "The saved logins key in the keychain is not one Wilco made. Remove \"Wilco saved logins\" from the keychain and save the logins again.".into()),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("The system keychain could not be read: {e}")),
        }
    }

    fn put(&self, key: &[u8; 32]) -> Result<(), String> {
        self.0
            .set_secret(key)
            .map_err(|e| format!("The system keychain could not be written: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_os_keyring_names_its_key_the_same_way_everywhere() {
        assert_eq!((SERVICE, USER), ("Wilco saved logins", "master key"));
    }

    #[test]
    fn the_key_is_kept_and_given_back_whole() {
        // never the real Keychain: the crate's own in-memory store
        keyring::set_default_credential_builder(keyring::mock::default_credential_builder());
        let k = OsKeyring::new().unwrap();
        assert_eq!(k.get(), Ok(None));
        k.put(&[7; 32]).unwrap();
        assert_eq!(k.get(), Ok(Some([7; 32])));
        k.0.set_secret(b"short").unwrap();
        assert!(k.get().unwrap_err().contains("not one Wilco made"));
    }
}
