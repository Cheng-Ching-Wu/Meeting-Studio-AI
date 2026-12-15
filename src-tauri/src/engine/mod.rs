//! The local AI engine: a Python child process speaking JSON lines over
//! stdio (docs/IPC_PROTOCOL.md).
//!
//! One engine process at a time. Requests are matched to replies by id;
//! each caller blocks on its own channel, so callers run on blocking threads
//! (`spawn_blocking`), never on the async runtime. If the process dies,
//! every waiting request fails with ENGINE_EXITED and the state becomes
//! `Failed` until the user restarts it.

mod launch;
pub mod setup;
pub mod types;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub use launch::Launch;
pub use types::{EngineInfo, EngineState, PROTOCOL_VERSION, ProbeReport};

use crate::error::{AppError, AppResult};

const READY_TIMEOUT: Duration = Duration::from_secs(30);
const INFO_TIMEOUT: Duration = Duration::from_secs(15);
const STOP_GRACE: Duration = Duration::from_secs(3);
/// First torch import on a cold disk took ~80 s in Phase 0; leave headroom.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(240);
/// Loading Large-v3 from a cold disk plus a first CUDA context.
pub const LOAD_TEST_TIMEOUT: Duration = Duration::from_secs(300);
/// Engine log lines are capped: a runaway library message must not flood the log.
const MAX_LOG_LINE: usize = 400;
/// After asking the engine to cancel, how long to wait for it to stop at its
/// next safe point (end of a chunk or batch) before giving up on the reply.
const CANCEL_GRACE: Duration = Duration::from_secs(30);
/// How often a waiting caller looks at its cancel flag.
const CANCEL_POLL: Duration = Duration::from_millis(200);

enum Incoming {
    Event { name: String, data: Value },
    Reply(Result<Value, AppError>),
}

type Pending = Arc<Mutex<HashMap<String, (u64, Sender<Incoming>)>>>;
type Listener = Box<dyn Fn(&EngineState) + Send + Sync>;

struct Proc {
    child: Child,
    stdin: ChildStdin,
}

struct Inner {
    state: EngineState,
    proc: Option<Proc>,
    /// Bumped on every start so a dying old process cannot touch the new one.
    generation: u64,
}

pub struct EngineManager {
    /// Replaced when the engine is installed while the app runs.
    launch: RwLock<Result<Launch, String>>,
    inner: Mutex<Inner>,
    pending: Pending,
    next_id: AtomicU64,
    listener: Listener,
    last_probe: RwLock<Option<ProbeReport>>,
    /// Where the last probe is kept across restarts, if anywhere.
    probe_file: Option<PathBuf>,
}

fn load_probe(path: &std::path::Path) -> Option<ProbeReport> {
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice(&bytes) {
        Ok(report) => Some(report),
        Err(e) => {
            tracing::warn!("ignoring unreadable probe report: {e}");
            None
        }
    }
}

fn engine_err(code: &str, message: impl Into<String>) -> AppError {
    AppError::coded(code, message)
}

impl EngineManager {
    pub fn new(launch: Result<Launch, String>, listener: Listener, probe_file: Option<PathBuf>) -> Arc<Self> {
        let state = match &launch {
            Ok(_) => EngineState::Stopped,
            Err(message) => EngineState::NotInstalled { message: message.clone() },
        };
        Arc::new(Self {
            launch: RwLock::new(launch),
            inner: Mutex::new(Inner { state, proc: None, generation: 0 }),
            pending: Arc::default(),
            next_id: AtomicU64::new(1),
            listener,
            last_probe: RwLock::new(probe_file.as_deref().and_then(load_probe)),
            probe_file,
        })
    }

    /// Use a newly installed runtime (or report it missing). The engine must
    /// be stopped; it is left `Stopped` (or `NotInstalled`).
    pub fn set_launch(&self, launch: Result<Launch, String>) {
        let state = match &launch {
            Ok(_) => EngineState::Stopped,
            Err(message) => EngineState::NotInstalled { message: message.clone() },
        };
        *self.launch.write().unwrap_or_else(|e| e.into_inner()) = launch;
        let mut inner = self.lock();
        if inner.proc.is_none() {
            self.set_state(&mut inner, state);
        }
    }

    pub fn state(&self) -> EngineState {
        self.lock().state.clone()
    }

    pub fn last_probe(&self) -> Option<ProbeReport> {
        self.last_probe.read().ok().and_then(|p| p.clone())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A panic while holding the lock leaves plain data behind; keep going.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_state(&self, inner: &mut Inner, state: EngineState) {
        inner.state = state;
        (self.listener)(&inner.state);
    }

    /// Start the engine and wait until it has answered `info`. Blocking.
    pub fn start(self: &Arc<Self>) -> AppResult<EngineInfo> {
        let launch = match &*self.launch.read().unwrap_or_else(|e| e.into_inner()) {
            Ok(l) => l.clone(),
            Err(message) => return Err(engine_err("ENGINE_NOT_INSTALLED", message.clone())),
        };

        let (generation, ready_rx) = {
            let mut inner = self.lock();
            match &inner.state {
                EngineState::Ready { info } => return Ok(info.clone()),
                EngineState::Starting => return Err(engine_err("ENGINE_BUSY", "AI 引擎正在啟動中")),
                _ => {}
            }
            inner.generation += 1;
            let generation = inner.generation;
            self.set_state(&mut inner, EngineState::Starting);

            let mut child = match launch.command().spawn() {
                Ok(c) => c,
                Err(e) => {
                    tracing::error!("engine spawn failed: {e}");
                    let message = format!("無法啟動 AI 引擎：{e}");
                    self.set_state(&mut inner, EngineState::Failed { message: message.clone() });
                    return Err(engine_err("ENGINE_START_FAILED", message));
                }
            };
            tracing::info!(pid = child.id(), generation, "engine process started");
            let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
            else {
                let _ = child.kill();
                let message = "無法建立與 AI 引擎的連線".to_string();
                self.set_state(&mut inner, EngineState::Failed { message: message.clone() });
                return Err(engine_err("ENGINE_START_FAILED", message));
            };

            thread::Builder::new().name("engine-stderr".into()).spawn(move || forward_logs(stderr))?;
            let (ready_tx, ready_rx) = mpsc::channel();
            let this = Arc::clone(self);
            thread::Builder::new()
                .name("engine-stdout".into())
                .spawn(move || this.read_loop(generation, BufReader::new(stdout), ready_tx))?;
            inner.proc = Some(Proc { child, stdin });
            (generation, ready_rx)
        };

        let result = self.handshake(ready_rx);
        let mut inner = self.lock();
        if inner.generation != generation {
            return Err(engine_err("ENGINE_EXITED", "AI 引擎已重新啟動"));
        }
        match result {
            Ok(info) => {
                tracing::info!(engine = %info.engine_version, python = %info.python, "engine ready");
                self.drop_stale_probe(&info);
                self.set_state(&mut inner, EngineState::Ready { info: info.clone() });
                Ok(info)
            }
            Err(e) => {
                if let Some(mut p) = inner.proc.take() {
                    let _ = p.child.kill();
                    let _ = p.child.wait();
                }
                self.set_state(&mut inner, EngineState::Failed { message: e.to_string() });
                Err(e)
            }
        }
    }

    fn handshake(&self, ready_rx: Receiver<Value>) -> AppResult<EngineInfo> {
        let ready = ready_rx.recv_timeout(READY_TIMEOUT).map_err(|_| {
            engine_err("ENGINE_START_FAILED", "AI 引擎沒有在時限內完成啟動，請查看記錄檔")
        })?;
        let protocol = ready.get("protocolVersion").and_then(Value::as_u64);
        if protocol != Some(PROTOCOL_VERSION as u64) {
            return Err(engine_err(
                "ENGINE_PROTOCOL",
                format!("AI 引擎版本不相容（通訊協定 {protocol:?}，需要 {PROTOCOL_VERSION}），請重新安裝 AI 引擎"),
            ));
        }
        let value = self.request_inner("info", json!({}), INFO_TIMEOUT, None, &mut |_, _| {}, true)?;
        serde_json::from_value(value).map_err(|e| {
            tracing::error!("engine info has unexpected shape: {e}");
            engine_err("ENGINE_PROTOCOL", "AI 引擎回傳的資料格式不正確")
        })
    }

    /// Ask the engine to exit, then make sure it does. Blocking, at most a few seconds.
    pub fn stop(&self) {
        let proc = {
            let mut inner = self.lock();
            let proc = inner.proc.take();
            if proc.is_some() || matches!(inner.state, EngineState::Failed { .. }) {
                self.set_state(&mut inner, EngineState::Stopped);
            }
            proc
        };
        let Some(Proc { mut child, mut stdin }) = proc else { return };
        let _ = writeln!(stdin, r#"{{"id":"shutdown","method":"shutdown"}}"#).and_then(|_| stdin.flush());
        drop(stdin); // EOF also stops the engine
        let deadline = Instant::now() + STOP_GRACE;
        while Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                tracing::info!("engine stopped");
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        tracing::warn!("engine did not exit in time; killing");
        let _ = child.kill();
        let _ = child.wait();
    }

    pub fn restart(self: &Arc<Self>) -> AppResult<EngineInfo> {
        self.stop();
        self.start()
    }

    /// Send a request and wait for its reply, passing progress events to
    /// `on_event`. On timeout the engine is asked to cancel the request.
    pub fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        on_event: &mut dyn FnMut(&str, &Value),
    ) -> AppResult<Value> {
        self.request_inner(method, params, timeout, None, on_event, false)
    }

    /// Like `request`, but also stops when `cancel` is set: the engine is
    /// asked to cancel and the call returns CANCELLED once it has stopped
    /// (or after a grace period).
    pub fn request_cancellable(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&str, &Value),
    ) -> AppResult<Value> {
        self.request_inner(method, params, timeout, Some(cancel), on_event, false)
    }

    fn request_inner(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
        on_event: &mut dyn FnMut(&str, &Value),
        during_start: bool,
    ) -> AppResult<Value> {
        let id = format!("r{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = mpsc::channel();
        {
            let mut inner = self.lock();
            let allowed = match inner.state {
                EngineState::Ready { .. } => true,
                EngineState::Starting => during_start,
                _ => false,
            };
            let generation = inner.generation;
            let Some(proc) = inner.proc.as_mut().filter(|_| allowed) else {
                return Err(engine_err("ENGINE_NOT_RUNNING", "AI 引擎尚未啟動"));
            };
            self.pending_lock().insert(id.clone(), (generation, tx));
            let line = json!({ "id": id, "method": method, "params": params });
            if let Err(e) = writeln!(proc.stdin, "{line}").and_then(|_| proc.stdin.flush()) {
                self.pending_lock().remove(&id);
                tracing::warn!("engine write failed: {e}");
                return Err(engine_err("ENGINE_EXITED", "AI 引擎已停止回應"));
            }
        }

        let mut deadline = Instant::now() + timeout;
        let mut cancel_sent = false;
        loop {
            let now = Instant::now();
            let remaining = deadline.saturating_duration_since(now);
            let wait = if cancel.is_some() { remaining.min(CANCEL_POLL) } else { remaining };
            match rx.recv_timeout(wait) {
                Ok(Incoming::Event { name, data }) => {
                    if !cancel_sent {
                        on_event(&name, &data);
                    }
                }
                Ok(Incoming::Reply(result)) => {
                    return if cancel_sent { Err(crate::jobs::cancelled()) } else { result };
                }
                Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => {
                    if !cancel_sent && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        tracing::info!(method, "cancelling engine request");
                        self.send_cancel(&id);
                        cancel_sent = true;
                        deadline = Instant::now() + CANCEL_GRACE;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.pending_lock().remove(&id);
                    if cancel_sent {
                        tracing::warn!(method, "engine did not confirm the cancel in time");
                        return Err(crate::jobs::cancelled());
                    }
                    self.send_cancel(&id);
                    tracing::warn!(method, "engine request timed out");
                    return Err(engine_err("ENGINE_TIMEOUT", "AI 引擎處理逾時，已要求中止"));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(engine_err("ENGINE_EXITED", "AI 引擎在處理過程中結束，請重新啟動 AI 引擎"));
                }
            }
        }
    }

    fn send_cancel(&self, target: &str) {
        let id = format!("r{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let mut inner = self.lock();
        if let Some(proc) = inner.proc.as_mut() {
            let line = json!({ "id": id, "method": "cancel", "params": { "target": target } });
            let _ = writeln!(proc.stdin, "{line}").and_then(|_| proc.stdin.flush());
        }
    }

    pub fn probe(&self) -> AppResult<ProbeReport> {
        let value = self.request("probe", json!({}), PROBE_TIMEOUT, &mut |_, _| {})?;
        let mut report: ProbeReport = serde_json::from_value(value).map_err(|e| {
            tracing::error!("probe report has unexpected shape: {e}");
            engine_err("ENGINE_PROTOCOL", "AI 引擎回傳的資料格式不正確")
        })?;
        report.probed_at = Some(chrono::Local::now().to_rfc3339());
        if let Ok(mut slot) = self.last_probe.write() {
            *slot = Some(report.clone());
        }
        if let Some(path) = &self.probe_file {
            let saved = serde_json::to_vec_pretty(&report)
                .map_err(std::io::Error::other)
                .and_then(|bytes| std::fs::write(path, bytes));
            if let Err(e) = saved {
                tracing::warn!("could not save probe report: {e}");
            }
        }
        Ok(report)
    }

    /// A saved probe describes the torch build that ran it; after the engine
    /// is updated it no longer says anything about this one.
    fn drop_stale_probe(&self, info: &EngineInfo) {
        let Ok(mut slot) = self.last_probe.write() else { return };
        let current = info.packages.get("torch").cloned().flatten();
        let stale = slot.as_ref().is_some_and(|p| current.as_deref() != Some(p.torch.version.as_str()));
        if stale {
            tracing::info!("saved probe is from another torch build; discarding it");
            *slot = None;
            if let Some(path) = &self.probe_file {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    fn pending_lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (u64, Sender<Incoming>)>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read_loop(self: Arc<Self>, generation: u64, stdout: impl BufRead, ready_tx: Sender<Value>) {
        for line in stdout.lines() {
            let line = match line {
                Ok(l) => l,
                Err(e) => {
                    tracing::warn!("engine stdout read failed: {e}");
                    break;
                }
            };
            match serde_json::from_str::<Value>(&line) {
                Ok(msg) => self.route(msg, &ready_tx),
                // Never log the line itself: it may carry transcript text.
                Err(_) => tracing::warn!(len = line.len(), "engine sent a non-JSON line"),
            }
        }
        self.on_exit(generation);
    }

    fn route(&self, mut msg: Value, ready_tx: &Sender<Value>) {
        let id = msg.get("id").and_then(Value::as_str).map(str::to_owned);
        if let Some(event) = msg.get("event").and_then(Value::as_str).map(str::to_owned) {
            let data = msg.get_mut("data").map(Value::take).unwrap_or(Value::Null);
            match id {
                Some(id) => {
                    if let Some((_, tx)) = self.pending_lock().get(&id) {
                        let _ = tx.send(Incoming::Event { name: event, data });
                    }
                }
                None if event == "ready" => {
                    let _ = ready_tx.send(data);
                }
                None => tracing::debug!(event, "unrouted engine event"),
            }
            return;
        }

        let Some(id) = id else {
            let code = msg.pointer("/error/code").and_then(Value::as_str).unwrap_or("?");
            tracing::warn!(code, "engine reported an error without request id");
            return;
        };
        let Some((_, tx)) = self.pending_lock().remove(&id) else { return };
        let reply = if let Some(err) = msg.get("error") {
            let code = err.get("code").and_then(Value::as_str).unwrap_or("ENGINE_ERROR");
            let message = err.get("message").and_then(Value::as_str).unwrap_or("AI 引擎發生錯誤");
            Err(engine_err(code, message))
        } else {
            Ok(msg.get_mut("result").map(Value::take).unwrap_or(Value::Null))
        };
        let _ = tx.send(Incoming::Reply(reply));
    }

    fn on_exit(&self, generation: u64) {
        // Fail everything this process was working on: dropping the senders
        // wakes the waiters with Disconnected.
        self.pending_lock().retain(|_, (g, _)| *g != generation);

        let mut inner = self.lock();
        if inner.generation != generation {
            return;
        }
        let Some(mut proc) = inner.proc.take() else { return }; // stopped on purpose
        let status = proc.child.wait().ok().and_then(|s| s.code());
        tracing::error!(?status, "engine exited unexpectedly");
        let message = match status {
            Some(code) => format!("AI 引擎意外結束（結束代碼 {code}），請重新啟動 AI 引擎"),
            None => "AI 引擎意外結束，請重新啟動 AI 引擎".to_string(),
        };
        self.set_state(&mut inner, EngineState::Failed { message });
    }
}

/// Engine stderr is its log (Python `logging`). By policy it carries no
/// transcript text or credentials; lines are still capped in length.
fn forward_logs(stderr: impl std::io::Read) {
    for line in BufReader::new(stderr).lines() {
        let Ok(line) = line else { break };
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        let short: String = line.chars().take(MAX_LOG_LINE).collect();
        if line.starts_with("ERROR") || line.starts_with("CRITICAL") || line.starts_with("Traceback") {
            tracing::error!(target: "engine", "{short}");
        } else if line.starts_with("WARNING") {
            tracing::warn!(target: "engine", "{short}");
        } else {
            tracing::info!(target: "engine", "{short}");
        }
    }
}

#[cfg(test)]
mod tests;
