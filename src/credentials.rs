//! Read-only credential access. Monitoring is silent; only an explicit account action
//! may ask macOS for Keychain consent. No login, credential writes, or ACL changes.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum KeychainAccess {
    #[default]
    Silent,
    UserInitiated,
}

pub(crate) const KEYCHAIN_ACCESS_REQUIRED: &str = "Keychain access required";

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

pub(crate) fn keychain(
    service: &str,
    account: &str,
) -> Result<Option<Zeroizing<String>>, KeychainError> {
    keychain_with_access(service, account, KeychainAccess::Silent)
}

#[cfg(target_os = "macos")]
fn keychain_error(code: i32) -> KeychainError {
    let message = if code == -128 {
        format!(
            "{KEYCHAIN_ACCESS_REQUIRED}: authorization was cancelled. Choose Allow Keychain access to retry."
        )
    } else {
        format!(
            "{KEYCHAIN_ACCESS_REQUIRED} (macOS {code}). Choose Allow Keychain access, then approve the macOS dialog."
        )
    };
    KeychainError::Locked(message)
}

#[cfg(target_os = "macos")]
pub(crate) fn keychain_with_access(
    service: &str,
    account: &str,
    access: KeychainAccess,
) -> Result<Option<Zeroizing<String>>, KeychainError> {
    with_keychain_interaction(access, || {
        use security_framework::passwords::get_generic_password;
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
            Err(e) => Err(keychain_error(e.code())),
        }
    })
}

#[cfg(target_os = "macos")]
static KEYCHAIN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(target_os = "macos")]
pub(crate) fn with_keychain_interaction<T>(
    access: KeychainAccess,
    read: impl FnOnce() -> Result<T, KeychainError>,
) -> Result<T, KeychainError> {
    use security_framework::os::macos::keychain::SecKeychain;
    // macOS's interaction setting is process-global. All readers share this lock,
    // so consent for one account cannot accidentally enable a background prompt.
    let _lock = KEYCHAIN_LOCK
        .lock()
        .map_err(|_| KeychainError::Invalid("Credential reader stopped.".into()))?;
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainSetUserInteractionAllowed(state: u8) -> i32;
    }
    struct Interaction(bool);
    impl Drop for Interaction {
        fn drop(&mut self) {
            unsafe {
                SecKeychainSetUserInteractionAllowed(u8::from(self.0));
            }
        }
    }
    let previous = SecKeychain::user_interaction_allowed().map_err(|e| keychain_error(e.code()))?;
    let status = unsafe {
        SecKeychainSetUserInteractionAllowed(u8::from(access == KeychainAccess::UserInitiated))
    };
    if status != 0 {
        return Err(keychain_error(status));
    }
    let _interaction = Interaction(previous);
    read()
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn keychain_with_access(
    service: &str,
    account: &str,
    _access: KeychainAccess,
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    #[test]
    fn native_consent_is_serialized_and_restores_silent_reader_policy() {
        use security_framework::os::macos::keychain::SecKeychain;
        use std::{sync::mpsc, time::Duration};
        let before = {
            let _guard = KEYCHAIN_LOCK.lock().unwrap();
            SecKeychain::user_interaction_allowed().unwrap()
        };
        let (entered, wait_entered) = mpsc::channel();
        let (release, wait_release) = mpsc::channel();
        let interactive = std::thread::spawn(move || {
            with_keychain_interaction(KeychainAccess::UserInitiated, || {
                assert!(SecKeychain::user_interaction_allowed().unwrap());
                entered.send(()).unwrap();
                wait_release.recv().unwrap();
                Err::<(), _>(keychain_error(-128))
            })
        });
        wait_entered.recv().unwrap();
        let (silent_entered, wait_silent) = mpsc::channel();
        let silent = std::thread::spawn(move || {
            with_keychain_interaction(KeychainAccess::Silent, || {
                assert!(!SecKeychain::user_interaction_allowed().unwrap());
                silent_entered.send(()).unwrap();
                Ok(())
            })
            .unwrap();
        });
        assert!(wait_silent.recv_timeout(Duration::from_millis(50)).is_err());
        release.send(()).unwrap();
        assert!(interactive.join().unwrap().is_err());
        wait_silent.recv_timeout(Duration::from_secs(2)).unwrap();
        silent.join().unwrap();
        let _guard = KEYCHAIN_LOCK.lock().unwrap();
        assert_eq!(SecKeychain::user_interaction_allowed().unwrap(), before);
    }

    #[test]
    fn os_access_failures_preserve_diagnostic_codes_and_offer_native_consent() {
        for code in [-25293, -25308, -25291] {
            let message = keychain_error(code).to_string();
            assert!(message.contains(KEYCHAIN_ACCESS_REQUIRED));
            assert!(message.contains(&code.to_string()));
            assert!(message.contains("Allow Keychain access"));
        }
        assert!(keychain_error(-128).to_string().contains("cancelled"));
        assert_eq!(KeychainAccess::default(), KeychainAccess::Silent);
    }
}
