//! The system's password store, where a sign-in password is kept when the person asks Kligma to
//! remember it (`account.signInPassword` with `remember`): the login Keychain on macOS, Credential
//! Manager on Windows, the Secret Service (GNOME Keyring, KWallet) on Linux and the BSDs. The engine
//! uses `keyring_core`'s default store; without it (no store reachable) nothing is kept and the
//! sign-in says why.

use std::sync::Arc;

/// Make the system's store the default one, once at start. A store that can't be reached is
/// logged: signing in still works, only remembering the password doesn't.
pub fn use_system_store() {
    match system_store() {
        Ok(store) => keyring_core::set_default_store(store),
        Err(e) => log::warn!("keychain: no password store to remember sign-ins in: {e}"),
    }
}

#[cfg(target_os = "macos")]
fn system_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(windows)]
fn system_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn system_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}
