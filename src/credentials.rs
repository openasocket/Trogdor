//! Read-only credential access shared by monitoring adapters. Never opens a login UI.
use zeroize::Zeroizing;
#[cfg(target_os = "macos")]
pub(crate) fn keychain(service: &str, account: &str) -> Result<Option<Zeroizing<String>>, String> {
    use security_framework::{os::macos::keychain::SecKeychain, passwords::get_generic_password};
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = LOCK.lock().map_err(|_| "Credential reader stopped.")?;
    let _quiet = SecKeychain::disable_user_interaction().map_err(|_| "Keychain is unavailable.")?;
    match get_generic_password(service, account) {
        Ok(bytes) => {
            let bytes = Zeroizing::new(bytes);
            if bytes.len() > 256 * 1024 { return Err("Saved credential is too large.".into()); }
            std::str::from_utf8(&bytes).map(|v| Some(Zeroizing::new(v.to_string()))).map_err(|_| "Saved credential is invalid.".into())
        }
        Err(e) if e.code() == -25300 => Ok(None),
        Err(_) => Err("Credential access is locked or not granted to Trogdor. Unlock it and grant access, then refresh.".into()),
    }
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn keychain(service: &str, account: &str) -> Result<Option<Zeroizing<String>>, String> {
    let entry = keyring::v1::Entry::new(service, account)
        .map_err(|_| "Credential store is unavailable.")?;
    match entry.get_password() {
        Ok(key) if key.len() <= 256 * 1024 => Ok(Some(Zeroizing::new(key))),
        Err(keyring::v1::Error::NoEntry) => Ok(None),
        _ => Err("Credential store could not be read. Unlock it, then refresh.".into()),
    }
}
