//! Minimal Hugging Face Hub client: list a repo at a pinned commit, download
//! files with resume, verify them against the hashes the Hub publishes.
//!
//! The token is sent to huggingface.co only. Downloads redirect to a CDN
//! with a pre-signed URL; ureq drops the Authorization header on redirects
//! (`RedirectAuthHeaders::Never`, the default), so the token never leaves
//! huggingface.co.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

const HUB: &str = "https://huggingface.co";

#[derive(Debug, thiserror::Error)]
pub enum HfError {
    #[error("需要 Hugging Face Token")]
    TokenRequired,
    #[error("Hugging Face Token 無效或已過期")]
    Unauthorized,
    #[error("尚未在模型頁面接受使用條款")]
    TermsNotAccepted,
    #[error("找不到模型檔案")]
    NotFound,
    #[error("網路連線失敗")]
    Network(String),
    #[error("伺服器回應錯誤（HTTP {0}）")]
    Http(u16),
    #[error("檔案校驗失敗：{0}")]
    Integrity(String),
    #[error("已取消")]
    Cancelled,
    #[error("檔案寫入失敗")]
    Io(#[from] std::io::Error),
}

impl HfError {
    pub fn code(&self) -> &'static str {
        match self {
            HfError::TokenRequired => "HF_TOKEN_REQUIRED",
            HfError::Unauthorized => "HF_TOKEN_INVALID",
            HfError::TermsNotAccepted => "HF_TERMS_NOT_ACCEPTED",
            HfError::NotFound => "HF_NOT_FOUND",
            HfError::Network(_) => "NETWORK",
            HfError::Http(_) => "HTTP_ERROR",
            HfError::Integrity(_) => "INTEGRITY",
            HfError::Cancelled => "CANCELLED",
            HfError::Io(_) => "IO_ERROR",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RemoteFile {
    pub path: String,
    pub size: u64,
    /// SHA-256 of the content for LFS files (the Hub's `lfs.oid`).
    pub sha256: Option<String>,
    /// Git blob id (SHA-1 over "blob <len>\0" + content) for regular files.
    pub git_oid: String,
}

#[derive(Deserialize)]
struct RevisionInfo {
    sha: String,
}

#[derive(Deserialize)]
struct TreeEntry {
    #[serde(rename = "type")]
    kind: String,
    path: String,
    size: u64,
    oid: String,
    lfs: Option<LfsInfo>,
}

#[derive(Deserialize)]
struct LfsInfo {
    oid: String,
}

#[derive(Deserialize)]
struct WhoAmI {
    name: String,
}

pub struct HfClient {
    agent: Agent,
}

impl Default for HfClient {
    fn default() -> Self {
        let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .user_agent(concat!("MeetingStudioAI/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Self { agent }
    }
}

fn status_error(status: u16, has_token: bool) -> HfError {
    match status {
        401 if has_token => HfError::Unauthorized,
        401 => HfError::TokenRequired,
        403 => HfError::TermsNotAccepted,
        404 => HfError::NotFound,
        s => HfError::Http(s),
    }
}

fn net(e: ureq::Error) -> HfError {
    HfError::Network(e.to_string())
}

impl HfClient {
    fn get(&self, url: &str, token: Option<&str>) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        let mut req = self.agent.get(url);
        if let Some(t) = token {
            req = req.header("Authorization", &format!("Bearer {t}"));
        }
        req
    }

    fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str, token: Option<&str>) -> Result<T, HfError> {
        let mut resp = self.get(url, token).call().map_err(net)?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(status_error(status, token.is_some()));
        }
        resp.body_mut().read_json().map_err(net)
    }

    /// Check a token; returns the account name.
    pub fn whoami(&self, token: &str) -> Result<String, HfError> {
        let who: WhoAmI = self.get_json(&format!("{HUB}/api/whoami-v2"), Some(token))?;
        Ok(who.name)
    }

    /// Pin the repo's current commit and list the wanted files at it.
    pub fn resolve(&self, repo: &str, wanted: &[&str], token: Option<&str>) -> Result<(String, Vec<RemoteFile>), HfError> {
        let rev: RevisionInfo = self.get_json(&format!("{HUB}/api/models/{repo}/revision/main"), token)?;
        let tree: Vec<TreeEntry> =
            self.get_json(&format!("{HUB}/api/models/{repo}/tree/{}?recursive=true", rev.sha), token)?;
        let mut files = Vec::with_capacity(wanted.len());
        for want in wanted {
            let entry = tree.iter().find(|e| e.kind == "file" && e.path == *want).ok_or(HfError::NotFound)?;
            let sha256 = entry.lfs.as_ref().map(|l| l.oid.clone());
            // Gated repos hide hashes from anonymous callers ("****").
            let hidden = |s: &str| !s.chars().all(|c| c.is_ascii_hexdigit());
            if sha256.as_deref().is_some_and(hidden) || hidden(&entry.oid) {
                return Err(if token.is_some() { HfError::TermsNotAccepted } else { HfError::TokenRequired });
            }
            files.push(RemoteFile { path: entry.path.clone(), size: entry.size, sha256, git_oid: entry.oid.clone() });
        }
        Ok((rev.sha, files))
    }

    /// Download `file` at `revision` into `part`, resuming from whatever is
    /// already there. Calls `on_bytes` with each chunk's length (negative
    /// when a partial file had to be discarded).
    pub fn download(
        &self,
        repo: &str,
        revision: &str,
        file: &RemoteFile,
        part: &Path,
        token: Option<&str>,
        cancel: &AtomicBool,
        on_bytes: &mut dyn FnMut(i64),
    ) -> Result<(), HfError> {
        if let Some(dir) = part.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut have = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
        if have > file.size {
            fs::remove_file(part)?;
            have = 0;
        }
        if have == file.size {
            return Ok(());
        }

        let url = format!("{HUB}/{repo}/resolve/{revision}/{}", file.path);
        let mut req = self.get(&url, token);
        if have > 0 {
            req = req.header("Range", &format!("bytes={have}-"));
        }
        let resp = req.call().map_err(net)?;
        let status = resp.status().as_u16();
        let append = match status {
            206 => true,
            200 => {
                // Server ignored the range: start over.
                if have > 0 {
                    on_bytes(-(have as i64));
                }
                false
            }
            416 => {
                // Our partial file does not fit the remote one; start clean next time.
                fs::remove_file(part)?;
                return Err(HfError::Http(416));
            }
            s => return Err(status_error(s, token.is_some())),
        };
        let out = OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(part)?;
        let mut out = BufWriter::with_capacity(1 << 20, out);
        let mut body = resp.into_body().into_reader();
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            if cancel.load(Ordering::Relaxed) {
                out.flush()?;
                return Err(HfError::Cancelled);
            }
            let n = body.read(&mut buf).map_err(|e| HfError::Network(e.to_string()))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            on_bytes(n as i64);
        }
        out.flush()?;
        let got = fs::metadata(part)?.len();
        if got != file.size {
            return Err(HfError::Network(format!("下載中斷（{got}/{} bytes）", file.size)));
        }
        Ok(())
    }
}

/// Verify a downloaded file against the hash the Hub published.
pub fn verify(path: &Path, file: &RemoteFile) -> Result<(), HfError> {
    let len = fs::metadata(path)?.len();
    if len != file.size {
        return Err(HfError::Integrity(file.path.clone()));
    }
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    let ok = if let Some(expected) = &file.sha256 {
        let mut h = Sha256::new();
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        hex::encode(h.finalize()) == expected.to_ascii_lowercase()
    } else {
        let mut h = Sha1::new();
        h.update(format!("blob {len}\0").as_bytes());
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        hex::encode(h.finalize()) == file.git_oid.to_ascii_lowercase()
    };
    if ok { Ok(()) } else { Err(HfError::Integrity(file.path.clone())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_git_blob_and_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        fs::write(&p, b"hello\n").unwrap();
        // `git hash-object` of "hello\n"
        let git = RemoteFile { path: "f".into(), size: 6, sha256: None, git_oid: "ce013625030ba8dba906f756967f9e9ca394464a".into() };
        assert!(verify(&p, &git).is_ok());
        let lfs = RemoteFile {
            sha256: Some("5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03".into()),
            ..git.clone()
        };
        assert!(verify(&p, &lfs).is_ok());
        fs::write(&p, b"hellO\n").unwrap();
        assert!(matches!(verify(&p, &git), Err(HfError::Integrity(_))));
        assert!(matches!(verify(&p, &lfs), Err(HfError::Integrity(_))));
    }

    #[test]
    fn status_codes_map_to_actionable_errors() {
        assert!(matches!(status_error(401, false), HfError::TokenRequired));
        assert!(matches!(status_error(401, true), HfError::Unauthorized));
        assert!(matches!(status_error(403, true), HfError::TermsNotAccepted));
        assert!(matches!(status_error(404, true), HfError::NotFound));
    }
}

/// Talks to huggingface.co: run with `cargo test -- --ignored`.
#[cfg(test)]
mod network_tests {
    use super::*;

    #[test]
    #[ignore = "network"]
    fn resolve_resume_and_verify_against_the_hub() {
        let hf = HfClient::default();
        let (rev, files) = hf.resolve("Systran/faster-whisper-small", &["config.json", "vocabulary.txt"], None).unwrap();
        assert_eq!(rev.len(), 40);
        let vocab = files.iter().find(|f| f.path == "vocabulary.txt").unwrap();
        assert!(vocab.size > 100_000);

        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("vocabulary.txt.part");
        let cancel = AtomicBool::new(false);

        // Full download, then keep only the first half to force a resume.
        hf.download("Systran/faster-whisper-small", &rev, vocab, &part, None, &cancel, &mut |_| {}).unwrap();
        verify(&part, vocab).unwrap();
        let full = fs::read(&part).unwrap();
        fs::write(&part, &full[..full.len() / 2]).unwrap();

        let mut resumed = 0i64;
        hf.download("Systran/faster-whisper-small", &rev, vocab, &part, None, &cancel, &mut |n| resumed += n).unwrap();
        assert_eq!(resumed as usize, full.len() - full.len() / 2, "only the missing half is fetched");
        verify(&part, vocab).unwrap();
    }

    #[test]
    #[ignore = "network"]
    fn gated_repo_without_token_asks_for_one() {
        let err = HfClient::default()
            .resolve("pyannote/speaker-diarization-community-1", &["config.yaml", "plda/plda.npz"], None)
            .unwrap_err();
        assert!(matches!(err, HfError::TokenRequired), "{err:?}");
    }

    #[test]
    #[ignore = "network"]
    fn bad_token_is_rejected() {
        let err = HfClient::default().whoami("hf_thisisnotarealtokenatall0000").unwrap_err();
        assert!(matches!(err, HfError::Unauthorized), "{err:?}");
    }
}
