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

#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    )
)))]
compile_error!(
    "Trogdor requires an OS-backed credential store (macOS Keychain, Windows Credential Manager, or Unix Secret Service / Linux keyutils)."
);

/// Install the process-wide `aws-lc-rs` rustls `CryptoProvider` (advertising hybrid post-quantum
/// `X25519MLKEM768` as the preferred TLS 1.3 key-exchange group) before building any HTTPS client.
pub(crate) fn ensure_tls_provider() {
    static TLS_PROVIDER: std::sync::Once = std::sync::Once::new();
    TLS_PROVIDER.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

/// Identifier of the compiled OS-backed credential store for the active target platform.
pub(crate) const fn compiled_credential_backend() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "macos-security-framework"
    }
    #[cfg(target_os = "windows")]
    {
        "windows-native-keyring-store"
    }
    #[cfg(target_os = "linux")]
    {
        "linux-secret-service-or-keyutils"
    }
    #[cfg(all(
        unix,
        not(any(
            target_os = "macos",
            target_os = "linux",
            target_os = "ios",
            target_os = "android"
        ))
    ))]
    {
        "unix-zbus-secret-service"
    }
}

pub(crate) fn is_real_os_store_vendor(vendor: &str, ephemeral: bool) -> bool {
    let trimmed = vendor.trim();
    if trimmed.is_empty() || ephemeral {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    !lower.contains("mock") && !lower.contains("sample") && !lower.contains("noop")
}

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
    debug_assert!(is_real_os_store_vendor(
        compiled_credential_backend(),
        false
    ));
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
static OS_KEYRING_INIT: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

#[cfg(not(target_os = "macos"))]
fn validate_os_credential_store(
    store: &keyring_core::CredentialStore,
) -> Result<(), KeychainError> {
    let ephemeral = matches!(
        store.persistence(),
        keyring_core::CredentialPersistence::EntryOnly
            | keyring_core::CredentialPersistence::ProcessOnly
    );
    if !is_real_os_store_vendor(&store.vendor(), ephemeral) {
        return Err(KeychainError::Locked(
            "OS-backed credential store is required; ephemeral or mock stores are not permitted."
                .into(),
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn ensure_non_macos_os_store() -> Result<(), KeychainError> {
    let mut ready = OS_KEYRING_INIT
        .lock()
        .map_err(|_| KeychainError::Invalid("Credential reader stopped.".into()))?;
    if *ready {
        if let Some(existing) = keyring_core::get_default_store() {
            validate_os_credential_store(&*existing)?;
            return Ok(());
        }
    }
    #[cfg(target_os = "windows")]
    let store: std::sync::Arc<keyring_core::CredentialStore> =
        windows_native_keyring_store::Store::new().map_err(|_| {
            KeychainError::Locked("Windows Credential Manager is unavailable.".into())
        })?;

    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    let store: std::sync::Arc<keyring_core::CredentialStore> = {
        match zbus_secret_service_keyring_store::Store::new() {
            Ok(secret_service) => secret_service,
            Err(_) => {
                #[cfg(target_os = "linux")]
                {
                    linux_keyutils_keyring_store::Store::new().map_err(|_| {
                        KeychainError::Locked(
                            "Linux Secret Service and kernel keyutils credential stores are unavailable."
                                .into(),
                        )
                    })?
                }
                #[cfg(not(target_os = "linux"))]
                {
                    return Err(KeychainError::Locked(
                        "Secret Service credential store is unavailable.".into(),
                    ));
                }
            }
        }
    };

    validate_os_credential_store(&*store)?;
    keyring_core::set_default_store(store);
    *ready = true;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn keychain_with_access(
    service: &str,
    account: &str,
    _access: KeychainAccess,
) -> Result<Option<Zeroizing<String>>, KeychainError> {
    ensure_non_macos_os_store()?;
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

#[cfg(test)]
mod common_tests {
    use super::*;

    #[test]
    fn compiled_backend_is_os_backed_and_rejects_mock_or_ephemeral_stores() {
        let backend = compiled_credential_backend();
        assert!(!backend.is_empty());
        assert!(is_real_os_store_vendor(backend, false));
        assert!(!is_real_os_store_vendor("", false));
        assert!(!is_real_os_store_vendor("keyring-core::mock", false));
        assert!(!is_real_os_store_vendor("Sample store", false));
        assert!(!is_real_os_store_vendor("windows-native", true));
        #[cfg(not(target_os = "macos"))]
        {
            // Verify non-macOS targets link real OS store constructors and never install a mock store.
            let _ = ensure_non_macos_os_store();
            if let Some(store) = keyring_core::get_default_store() {
                assert!(validate_os_credential_store(&*store).is_ok());
            }
        }
    }

    #[test]
    fn tls_provider_installs_aws_lc_rs_with_hybrid_pqc_kx_first() {
        ensure_tls_provider();
        let provider = rustls::crypto::CryptoProvider::get_default()
            .expect("aws-lc-rs CryptoProvider must be installed");
        let first_kx = provider
            .kx_groups
            .first()
            .expect("CryptoProvider must expose key-exchange groups");
        assert_eq!(first_kx.name(), rustls::NamedGroup::X25519MLKEM768);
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
