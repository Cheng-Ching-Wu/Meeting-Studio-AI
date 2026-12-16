//! Secrets live in Windows Credential Manager, never in the database,
//! settings, LocalStorage or logs. Nothing here returns a secret to the
//! frontend: callers in Rust read it when they need to send it.

use crate::error::{AppError, AppResult};

const SERVICE: &str = "com.meetingstudio.app";
const HF_ACCOUNT: &str = "huggingface-token";

fn entry() -> AppResult<keyring::Entry> {
    keyring::Entry::new(SERVICE, HF_ACCOUNT).map_err(store_error)
}

fn cloud_entry(id: &str) -> AppResult<keyring::Entry> {
    keyring::Entry::new(SERVICE, &format!("summary-provider-{id}")).map_err(store_error)
}

pub fn cloud_key(id: &str) -> AppResult<Option<String>> {
    match cloud_entry(id)?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(store_error(e)),
    }
}

pub fn set_cloud_key(id: &str, key: &str) -> AppResult<()> {
    cloud_entry(id)?.set_password(key).map_err(store_error)
}

pub fn delete_cloud_key(id: &str) -> AppResult<()> {
    match cloud_entry(id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(store_error(e)),
    }
}

fn asr_entry(provider: &str) -> AppResult<keyring::Entry> {
    keyring::Entry::new(SERVICE, &format!("asr-provider-{provider}")).map_err(store_error)
}

/// API key of a cloud transcription provider (`cloud_asr::ProviderId::as_str`).
pub fn asr_key(provider: &str) -> AppResult<Option<String>> {
    match asr_entry(provider)?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(store_error(e)),
    }
}

pub fn set_asr_key(provider: &str, key: &str) -> AppResult<()> {
    asr_entry(provider)?.set_password(key).map_err(store_error)
}

pub fn delete_asr_key(provider: &str) -> AppResult<()> {
    match asr_entry(provider)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(store_error(e)),
    }
}

fn store_error(e: keyring::Error) -> AppError {
    // The error never includes the secret; log the kind only.
    tracing::warn!(kind = ?std::mem::discriminant(&e), "credential store error");
    AppError::coded("CREDENTIAL_STORE", "無法存取 Windows 認證管理員")
}

pub fn hf_token() -> AppResult<Option<String>> {
    match entry()?.get_password() {
        Ok(t) => Ok(Some(t)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(store_error(e)),
    }
}

pub fn set_hf_token(token: &str) -> AppResult<()> {
    entry()?.set_password(token).map_err(store_error)
}

pub fn delete_hf_token() -> AppResult<()> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(store_error(e)),
    }
}

/// Cheap shape check before any network call. HF user access tokens start
/// with `hf_` and contain only ASCII letters and digits.
pub fn looks_like_hf_token(token: &str) -> bool {
    token.len() >= 20 && token.len() <= 200 && token.starts_with("hf_") && token[3..].chars().all(|c| c.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_shape() {
        assert!(looks_like_hf_token("hf_abcdefghijklmnopqrstuvwxyz0123"));
        assert!(!looks_like_hf_token("abcdefghijklmnopqrstuvwxyz0123"));
        assert!(!looks_like_hf_token("hf_short"));
        assert!(!looks_like_hf_token("hf_abcdefghijklmnopqrst uvwxyz0123"));
        assert!(!looks_like_hf_token("hf_abcdefghijklmnopqrst\nuvwxyz0123"));
    }
}
