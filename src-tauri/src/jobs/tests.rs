use std::sync::atomic::AtomicUsize;

use serde_json::json;

use super::*;

fn queue() -> (Arc<JobQueue>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Db::open(&dir.path().join("t.db")).unwrap());
    (JobQueue::new(db, Box::new(|_: &JobEvent| {})).unwrap(), dir)
}

fn wait_status(q: &JobQueue, id: &str, want: &str) -> JobView {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let j = q.get(id).unwrap();
        if j.status == want {
            return j;
        }
        assert!(Instant::now() < deadline, "job {id} stuck in {} (wanted {want})", j.status);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Sleeps in small steps, tracking how many run at once.
struct Sleeper {
    now: AtomicUsize,
    peak: AtomicUsize,
    ms: u64,
}

impl Sleeper {
    fn new(ms: u64) -> Arc<Self> {
        Arc::new(Self { now: AtomicUsize::new(0), peak: AtomicUsize::new(0), ms })
    }
}

impl JobHandler for Sleeper {
    fn run(&self, ctx: &JobContext) -> AppResult<()> {
        let n = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(n, Ordering::SeqCst);
        let steps = self.ms / 10;
        let result = (|| {
            for i in 0..steps {
                ctx.check_cancelled()?;
                ctx.progress("working", Some(i as f64 / steps as f64));
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        })();
        self.now.fetch_sub(1, Ordering::SeqCst);
        result
    }
}

#[test]
fn gpu_lane_runs_one_at_a_time_io_lane_in_parallel() {
    let (q, _dir) = queue();
    let gpu = Sleeper::new(150);
    let io = Sleeper::new(150);
    q.register(JobKind::Transcribe, gpu.clone());
    q.register(JobKind::Diarize, gpu.clone());
    q.register(JobKind::ModelDownload, io.clone());
    q.start();

    let ids: Vec<String> = [JobKind::Transcribe, JobKind::Diarize, JobKind::Transcribe, JobKind::ModelDownload, JobKind::ModelDownload]
        .into_iter()
        .map(|k| q.enqueue(k, None, None, &json!({})).unwrap().id)
        .collect();
    for id in &ids {
        let j = wait_status(&q, id, "succeeded");
        assert_eq!(j.progress, Some(1.0));
        assert_eq!(j.attempts, 1);
    }
    assert_eq!(gpu.peak.load(Ordering::SeqCst), 1, "GPU jobs must never overlap");
    assert_eq!(io.peak.load(Ordering::SeqCst), 2, "IO jobs share the lane");
}

#[test]
fn cancel_running_and_queued() {
    let (q, _dir) = queue();
    q.register(JobKind::Transcribe, Sleeper::new(5_000));
    q.start();
    let a = q.enqueue(JobKind::Transcribe, None, None, &json!({})).unwrap().id;
    let b = q.enqueue(JobKind::Transcribe, None, None, &json!({})).unwrap().id;
    let running = wait_status(&q, &a, "running");
    assert!(running.started_at.is_some());
    // b waits behind a on the GPU lane.
    assert_eq!(q.get(&b).unwrap().status, "queued");
    q.cancel(&b).unwrap();
    assert_eq!(q.get(&b).unwrap().status, "cancelled");
    q.cancel(&a).unwrap();
    wait_status(&q, &a, "cancelled");
    assert!(q.cancel(&a).is_err(), "finished jobs cannot be cancelled");
}

struct FailsOnce {
    seen_checkpoint: Mutex<Vec<Option<Value>>>,
}

impl JobHandler for FailsOnce {
    fn run(&self, ctx: &JobContext) -> AppResult<()> {
        self.seen_checkpoint.lock().unwrap().push(ctx.checkpoint.clone());
        if ctx.checkpoint.is_none() {
            ctx.save_checkpoint(&json!({ "done": 3 }))?;
            return Err(AppError::coded("NETWORK", "網路連線中斷"));
        }
        Ok(())
    }
}

#[test]
fn failure_is_reported_and_retry_resumes_from_checkpoint() {
    let (q, _dir) = queue();
    let h = Arc::new(FailsOnce { seen_checkpoint: Mutex::default() });
    q.register(JobKind::ModelDownload, h.clone());
    q.start();
    let id = q.enqueue(JobKind::ModelDownload, None, None, &json!({})).unwrap().id;
    let failed = wait_status(&q, &id, "failed");
    assert_eq!(failed.error_code.as_deref(), Some("NETWORK"));
    assert_eq!(failed.error_message.as_deref(), Some("網路連線中斷"));

    q.retry(&id).unwrap();
    let ok = wait_status(&q, &id, "succeeded");
    assert_eq!(ok.attempts, 2);
    assert!(ok.error_code.is_none());
    assert_eq!(*h.seen_checkpoint.lock().unwrap(), [None, Some(json!({ "done": 3 }))]);
    assert!(q.retry(&id).is_err(), "succeeded jobs are not retried");
    q.dismiss(&id).unwrap();
    assert!(q.get(&id).is_err());
}

#[test]
fn dismiss_finished_removes_only_finished_jobs() {
    let (q, _dir) = queue();
    let done = q.enqueue(JobKind::ModelDownload, None, None, &json!({})).unwrap().id;
    let gone = q.enqueue(JobKind::ModelDownload, None, None, &json!({})).unwrap().id;
    let waiting = q.enqueue(JobKind::ModelDownload, None, None, &json!({})).unwrap().id;
    q.db.with(|c| {
        c.execute("UPDATE processing_jobs SET status = 'succeeded' WHERE id = ?1", [&done])?;
        c.execute("UPDATE processing_jobs SET status = 'cancelled' WHERE id = ?1", [&gone])?;
        Ok(())
    })
    .unwrap();

    assert_eq!(q.dismiss_finished().unwrap(), 2);
    assert!(q.get(&done).is_err());
    assert!(q.get(&gone).is_err());
    assert_eq!(q.get(&waiting).unwrap().status, "queued");
    assert_eq!(q.dismiss_finished().unwrap(), 0);
}

struct Panics;
impl JobHandler for Panics {
    fn run(&self, _ctx: &JobContext) -> AppResult<()> {
        panic!("handler bug");
    }
}

#[test]
fn panics_and_unknown_kinds_fail_without_stopping_the_queue() {
    let (q, _dir) = queue();
    q.register(JobKind::Export, Arc::new(Panics));
    q.register(JobKind::ModelDownload, Sleeper::new(20));
    q.start();
    let p = q.enqueue(JobKind::Export, None, None, &json!({})).unwrap().id;
    let u = q.enqueue(JobKind::Backup, None, None, &json!({})).unwrap().id;
    let after = q.enqueue(JobKind::ModelDownload, None, None, &json!({})).unwrap().id;
    assert_eq!(wait_status(&q, &p, "failed").error_code.as_deref(), Some("INTERNAL"));
    assert_eq!(wait_status(&q, &u, "failed").error_code.as_deref(), Some("UNSUPPORTED"));
    wait_status(&q, &after, "succeeded");
}

#[test]
fn running_jobs_from_a_previous_run_become_interrupted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    {
        let db = Arc::new(Db::open(&path).unwrap());
        let q = JobQueue::new(db.clone(), Box::new(|_: &JobEvent| {})).unwrap();
        let id = q.enqueue(JobKind::Transcribe, None, None, &json!({})).unwrap().id;
        db.with(|c| {
            c.execute("UPDATE processing_jobs SET status = 'running' WHERE id = ?1", [&id])?;
            Ok(())
        })
        .unwrap();
    }
    let q = JobQueue::new(Arc::new(Db::open(&path).unwrap()), Box::new(|_: &JobEvent| {})).unwrap();
    let jobs = q.list().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].status, "interrupted");
    assert_eq!(jobs[0].error_code.as_deref(), Some("INTERRUPTED"));
    // Not restarted on its own: it waits for the user.
    q.register(JobKind::Transcribe, Sleeper::new(10));
    q.start();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(q.get(&jobs[0].id).unwrap().status, "interrupted");
    q.retry(&jobs[0].id).unwrap();
    wait_status(&q, &jobs[0].id, "succeeded");
}

#[test]
fn shutdown_leaves_running_jobs_for_recovery() {
    let (q, _dir) = queue();
    q.register(JobKind::ModelDownload, Sleeper::new(5_000));
    q.start();
    let id = q.enqueue(JobKind::ModelDownload, None, None, &json!({})).unwrap().id;
    wait_status(&q, &id, "running");
    q.shutdown();
    std::thread::sleep(Duration::from_millis(200));
    // Still "running" in the database: the next start turns it into "interrupted".
    assert_eq!(q.get(&id).unwrap().status, "running");
}

#[test]
fn a_data_move_is_flagged_among_backup_jobs() {
    let (q, _dir) = queue();
    let mv = q.enqueue(JobKind::Backup, None, None, &json!({ "mode": "relocate", "path": "D:/x" })).unwrap();
    let bk = q.enqueue(JobKind::Backup, None, None, &json!({ "mode": "create", "path": "D:/b.zip" })).unwrap();
    let bare = q.enqueue(JobKind::Backup, None, None, &json!({})).unwrap();
    assert!(mv.is_relocate);
    assert!(!bk.is_relocate && !bare.is_relocate);
}
