//! File logging. Policy (docs/ARCHITECTURE.md, "隱私"): logs never contain credentials or
//! transcript / summary text; only ids, stages, timings and error codes.
//!
//! Paths still appear (where the engine runtime or a backup is). The user's
//! profile folder in them names the Windows account, so every line has it
//! replaced with `~` before it reaches the file.

use std::io::{self, Write};
use std::path::Path;

use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

pub fn init(logs_dir: &Path) -> Option<WorkerGuard> {
    let appender = tracing_appender::rolling::daily(logs_dir, "meeting-studio.log");
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let writer = Redacting { inner: writer, home: std::env::var("USERPROFILE").ok().and_then(|h| Home::new(&h)) };
    let filter = EnvFilter::try_from_env("MEETING_STUDIO_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    // HTTP wire logging can include URLs and remote error bodies even in debug builds.
    let application_logs = filter_fn(|metadata| {
        !["ureq", "ureq_proto", "native_tls", "keyring", "tauri_plugin_opener", "open"].iter().any(|target|
            metadata.target() == *target || metadata.target().strip_prefix(target).is_some_and(|rest| rest.starts_with("::")))
    });
    let file_layer = fmt::layer().with_writer(writer).with_ansi(false).with_target(true).with_filter(application_logs.clone());
    let console = cfg!(debug_assertions).then(|| fmt::layer().with_target(false).with_filter(application_logs));
    tracing_subscriber::registry().with(filter).with(file_layer).with(console).try_init().ok()?;
    Some(guard)
}

/// The profile folder, in the spellings a log line may carry it.
#[derive(Clone)]
struct Home {
    /// Lower-case, with `\` and with `/`.
    forms: [String; 2],
}

impl Home {
    fn new(home: &str) -> Option<Self> {
        let home = home.trim_end_matches(['\\', '/']);
        // A drive root or an empty value would redact far too much.
        if home.len() < 4 {
            return None;
        }
        let lower = home.to_lowercase();
        Some(Self { forms: [lower.replace('/', "\\"), lower.replace('\\', "/")] })
    }

    /// `line` with every occurrence of the folder (any letter case) replaced by `~`.
    fn redact(&self, line: &str) -> String {
        // Lower-casing can change byte lengths outside ASCII, and positions
        // must line up between the two strings; otherwise match exactly only.
        let aligned = line.chars().all(|c| c.to_lowercase().map(char::len_utf8).sum::<usize>() == c.len_utf8());
        let lower = line.to_lowercase();
        if !aligned {
            return self.forms.iter().fold(line.to_string(), |s, f| s.replace(f.as_str(), "~"));
        }
        let mut out = String::with_capacity(line.len());
        let mut i = 0;
        while i < line.len() {
            match self.forms.iter().find(|f| lower[i..].starts_with(f.as_str())) {
                Some(f) => {
                    out.push('~');
                    i += f.len();
                }
                None => {
                    let ch = line[i..].chars().next().unwrap_or(' ');
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
        out
    }
}

#[derive(Clone)]
struct Redacting {
    inner: NonBlocking,
    home: Option<Home>,
}

/// One formatted event per `write` (the fmt layer writes each event whole).
struct RedactingWriter {
    inner: NonBlocking,
    home: Option<Home>,
}

impl Write for RedactingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match (&self.home, std::str::from_utf8(buf)) {
            (Some(home), Ok(text)) => {
                self.inner.write_all(home.redact(text).as_bytes())?;
                Ok(buf.len())
            }
            _ => self.inner.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<'a> MakeWriter<'a> for Redacting {
    type Writer = RedactingWriter;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter { inner: self.inner.clone(), home: self.home.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_folder_is_replaced_in_any_spelling() {
        let h = Home::new(r"C:\Users\Someone\").unwrap();
        assert_eq!(
            h.redact(r#"python=C:\Users\Someone\app\.venv\python.exe kept=c:/users/someone/backup.zip"#),
            r"python=~\app\.venv\python.exe kept=~/backup.zip"
        );
        assert_eq!(h.redact("job=abc stage=prepare"), "job=abc stage=prepare");
        // Non-ASCII text around it survives.
        assert_eq!(h.redact(r"錄音 C:\Users\Someone\x"), r"錄音 ~\x");
    }

    #[test]
    fn a_root_is_never_redacted() {
        assert!(Home::new(r"C:\").is_none());
        assert!(Home::new("").is_none());
    }
}
