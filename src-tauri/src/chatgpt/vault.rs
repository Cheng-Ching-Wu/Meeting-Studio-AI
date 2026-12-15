use std::fs::{self, File, OpenOptions};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{Tokens, storage_error};
use crate::error::AppResult;

const CHUNK: usize = 2048;
const MAX_CHUNKS: usize = 128;

#[derive(Serialize, Deserialize)]
struct Manifest {
    generation: uuid::Uuid,
    count: usize,
}

#[cfg(windows)]
mod platform {
    use std::{ptr, slice};
    use windows::Win32::Foundation::ERROR_NOT_FOUND;
    use windows::Win32::Security::Credentials::{
        CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW,
        CredDeleteW, CredFree, CredReadW, CredWriteW,
    };
    use windows::core::{PCWSTR, PWSTR};

    use super::{AppResult, storage_error};

    fn target(name: &str) -> Vec<u16> {
        format!("com.meetingstudio.app/chatgpt/{name}")
            .encode_utf16()
            .chain(Some(0))
            .collect()
    }

    pub(super) fn read(name: &str) -> AppResult<Option<Vec<u8>>> {
        let target = target(name);
        let mut raw = ptr::null_mut();
        // CredReadW allocates the result, including its blob, until CredFree.
        match unsafe { CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut raw) } {
            Ok(()) if !raw.is_null() => {
                let bytes = unsafe {
                    let credential = &*raw;
                    let size = credential.CredentialBlobSize as usize;
                    let bytes = if size == 0 {
                        Some(Vec::new())
                    } else if size <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize
                        && !credential.CredentialBlob.is_null()
                    {
                        Some(slice::from_raw_parts(credential.CredentialBlob, size).to_vec())
                    } else {
                        None
                    };
                    CredFree(raw.cast());
                    bytes
                };
                bytes.map(Some).ok_or_else(storage_error)
            }
            Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => Ok(None),
            _ => Err(storage_error()),
        }
    }

    pub(super) fn write(name: &str, bytes: &[u8]) -> AppResult<()> {
        if bytes.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
            return Err(storage_error());
        }
        let mut target = target(name);
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            CredentialBlobSize: bytes.len() as u32,
            CredentialBlob: bytes.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // The input pointers are valid for the call. CredWriteW copies them.
        unsafe { CredWriteW(&credential, 0) }.map_err(|_| storage_error())
    }

    pub(super) fn delete(name: &str) -> AppResult<()> {
        let target = target(name);
        match unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) } {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
            Err(_) => Err(storage_error()),
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{AppResult, storage_error};
    pub(super) fn read(_: &str) -> AppResult<Option<Vec<u8>>> {
        Err(storage_error())
    }
    pub(super) fn write(_: &str, _: &[u8]) -> AppResult<()> {
        Err(storage_error())
    }
    pub(super) fn delete(_: &str) -> AppResult<()> {
        Err(storage_error())
    }
}

use platform::{delete, read, write};

fn manifest(account: &str) -> AppResult<Option<Manifest>> {
    read(account)?
        .map(|bytes| {
            let pointer: Manifest = serde_json::from_slice(&bytes).map_err(|_| storage_error())?;
            if !(1..=MAX_CHUNKS).contains(&pointer.count) {
                return Err(storage_error());
            }
            Ok(pointer)
        })
        .transpose()
}

fn chunk_name(account: &str, manifest: &Manifest, index: usize) -> String {
    format!("{account}-{}-{index}", manifest.generation)
}

fn clean(account: &str, manifest: &Manifest) {
    for index in 0..manifest.count {
        if let Err(error) = delete(&chunk_name(account, manifest, index)) {
            tracing::warn!(code = error.code(), "ChatGPT credential cleanup incomplete");
        }
    }
}

/// Serialize rotating token writes even when another instance uses a different data folder.
pub(super) fn lock() -> AppResult<File> {
    let directory = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(storage_error)?
        .join("com.meetingstudio.app")
        .join("chatgpt");
    fs::create_dir_all(&directory)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(directory.join("credentials.lock"))?;
    file.lock()?;
    Ok(file)
}

pub(super) fn host_id() -> AppResult<String> {
    if let Some(bytes) = read("host")? {
        let id = String::from_utf8(bytes).map_err(|_| storage_error())?;
        let valid = id
            .strip_prefix("urn:uuid:")
            .and_then(|value| uuid::Uuid::parse_str(value).ok())
            .is_some_and(|value| value.get_version() == Some(uuid::Version::Random));
        return if valid { Ok(id) } else { Err(storage_error()) };
    }
    let id = format!("urn:uuid:{}", uuid::Uuid::new_v4());
    write("host", id.as_bytes())?;
    Ok(id)
}

pub(super) fn load(account: &str) -> AppResult<Option<Tokens>> {
    let Some(pointer) = manifest(account)? else {
        return Ok(None);
    };
    let mut bytes = Vec::with_capacity(pointer.count * CHUNK);
    for index in 0..pointer.count {
        let chunk = read(&chunk_name(account, &pointer, index))?.ok_or_else(storage_error)?;
        bytes.extend(chunk);
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| storage_error())
}

/// Windows generic credentials limit the size of one secret. Publish a
/// generation only after all its chunks have been saved.
pub(super) fn replace(account: &str, tokens: &Tokens) -> AppResult<()> {
    let bytes = serde_json::to_vec(tokens).map_err(|_| storage_error())?;
    let count = bytes.len().div_ceil(CHUNK);
    if count > MAX_CHUNKS {
        return Err(storage_error());
    }
    let previous = manifest(account)?;
    let next = Manifest {
        generation: uuid::Uuid::new_v4(),
        count,
    };
    let result = (|| {
        for (index, chunk) in bytes.chunks(CHUNK).enumerate() {
            write(&chunk_name(account, &next, index), chunk)?;
        }
        write(
            account,
            &serde_json::to_vec(&next).map_err(|_| storage_error())?,
        )
    })();
    if result.is_err() {
        clean(account, &next);
    } else if let Some(previous) = previous {
        clean(account, &previous);
    }
    result
}

pub(super) fn clear(account: &str) -> AppResult<()> {
    if let Some(pointer) = manifest(account)? {
        delete(account)?;
        clean(account, &pointer);
    }
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "writes and removes a temporary record containing only synthetic data in Windows Credential Manager"]
fn native_credential_round_trip_replaces_large_token_set() {
    let id = format!("test-{}", uuid::Uuid::new_v4());
    struct Cleanup<'a>(&'a str);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let _ = clear(self.0);
        }
    }
    let _cleanup = Cleanup(&id);
    let mut tokens = Tokens {
        client: "oaiapp_fixture".into(),
        subject: "fixture-subject".into(),
        access: Some("A".repeat(3500)),
        refresh: Some("fixture-refresh".into()),
        id_token: "B".repeat(4000),
        scopes: "fixture".into(),
        expires: 1800000000,
        refresh_after: None,
    };
    replace(&id, &tokens).unwrap();
    let stored = load(&id).unwrap().unwrap();
    assert_eq!(stored.access, tokens.access);
    assert_eq!(stored.id_token, tokens.id_token);
    tokens.refresh = Some("rotated-fixture-refresh".into());
    replace(&id, &tokens).unwrap();
    assert_eq!(load(&id).unwrap().unwrap().refresh, tokens.refresh);
    clear(&id).unwrap();
    assert!(load(&id).unwrap().is_none());
}
