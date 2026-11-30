//! Read-only credential access shared by monitoring adapters. Never opens a login UI.
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeychainError {
    /// OS Keychain is locked or ACL denies Trogdor read access; report the failure without launching a tool.
    Locked(String),
    /// Keychain returned a readable but oversized or malformed payload (must fail closed).
    Invalid(String),
}
impl std::fmt::Display for KeychainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Locked(msg) | Self::Invalid(msg) => f.write_str(msg),
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn keychain(
    service: &str,
    account: &str,
) -> Result<Option<Zeroizing<String>>, KeychainError> {
    use security_framework::{os::macos::keychain::SecKeychain, passwords::get_generic_password};
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = LOCK
        .lock()
        .map_err(|_| KeychainError::Invalid("Credential reader stopped.".into()))?;
    let _quiet = SecKeychain::disable_user_interaction()
        .map_err(|_| KeychainError::Locked("Keychain is unavailable.".into()))?;
    match get_generic_password(service, account) {
        Ok(bytes) => {
            let bytes = Zeroizing::new(bytes);
            if bytes.len() > 256 * 1024 {
                return Err(KeychainError::Invalid(
                    "Saved credential is too large.".into(),
                ));
            }
            std::str::from_utf8(&bytes)
                .map(|v| Some(Zeroizing::new(v.to_string())))
                .map_err(|_| KeychainError::Invalid("Saved credential is invalid.".into()))
        }
        Err(e) if e.code() == -25300 => Ok(None),
        Err(_) => Err(KeychainError::Locked(
            "Credential access is locked or not granted to Trogdor. Unlock it and grant access, then refresh."
                .into(),
        )),
    }
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn keychain(
    service: &str,
    account: &str,
) -> Result<Option<Zeroizing<String>>, KeychainError> {
    let entry = keyring::v1::Entry::new(service, account)
        .map_err(|_| KeychainError::Locked("Credential store is unavailable.".into()))?;
    match entry.get_password() {
        Ok(key) if key.len() <= 256 * 1024 => Ok(Some(Zeroizing::new(key))),
        Ok(_) => Err(KeychainError::Invalid(
            "Saved credential is too large.".into(),
        )),
        Err(keyring::v1::Error::NoEntry) => Ok(None),
        Err(_) => Err(KeychainError::Locked(
            "Credential store could not be read. Unlock it, then refresh.".into(),
        )),
    }
}
