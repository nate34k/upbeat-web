//! Asynchronous job manager: every long-running task (transcodes, uploads,
//! spectrograms, tidal-dl-ng commands …) runs as a tracked, cancellable job
//! whose progress and logs are persisted and broadcast to the browser.

use std::collections::HashMap;
use std::future::Future;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Result};
use common::{Event, Job, JobKind, JobLog, JobStatus};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{broadcast, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::db::{now, Db};

#[derive(Clone)]
pub struct Jobs {
    db: Db,
    events: broadcast::Sender<Event>,
    semaphore: Arc<Semaphore>,
    permits: Arc<Mutex<u32>>,
    cancels: Arc<Mutex<HashMap<i64, CancellationToken>>>,
    release_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
}

impl Jobs {
    pub fn new(db: Db, events: broadcast::Sender<Event>, max_concurrent: u32) -> Jobs {
        let n = max_concurrent.max(1);
        Jobs {
            db,
            events,
            semaphore: Arc::new(Semaphore::new(n as usize)),
            permits: Arc::new(Mutex::new(n)),
            cancels: Arc::new(Mutex::new(HashMap::new())),
            release_locks: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Change the number of jobs allowed to run at the same time.
    pub fn set_concurrency(&self, n: u32) {
        let n = n.clamp(1, 32);
        let mut cur = self.permits.lock().unwrap();
        if n > *cur {
            self.semaphore.add_permits((n - *cur) as usize);
        } else if n < *cur {
            let sem = self.semaphore.clone();
            let take = *cur - n;
            tokio::spawn(async move {
                if let Ok(p) = sem.acquire_many(take).await {
                    p.forget();
                }
            });
        }
        *cur = n;
    }

    pub fn active_count(&self) -> usize {
        self.cancels.lock().unwrap().len()
    }

    pub fn cancel(&self, id: i64) -> bool {
        if let Some(tok) = self.cancels.lock().unwrap().get(&id) {
            tok.cancel();
            true
        } else {
            false
        }
    }

    fn release_lock(&self, release_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.release_locks
            .lock()
            .unwrap()
            .entry(release_id.to_string())
            .or_default()
            .clone()
    }

    fn new_ctx(&self, job: Job) -> JobCtx {
        let token = CancellationToken::new();
        self.cancels.lock().unwrap().insert(job.id, token.clone());
        JobCtx {
            job: Arc::new(Mutex::new(job)),
            db: self.db.clone(),
            events: self.events.clone(),
            cancel: token,
            jobs: self.clone(),
        }
    }

    /// Queue a job. It waits for a free slot (and for any other job touching
    /// the same release), then runs `f`.
    pub fn spawn<F, Fut>(&self, kind: JobKind, title: String, release_id: Option<String>, f: F) -> Result<Job>
    where
        F: FnOnce(JobCtx) -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let job = self.db.insert_job(kind, &title, release_id.as_deref())?;
        let _ = self.events.send(Event::Job { job: job.clone() });
        let ctx = self.new_ctx(job.clone());
        let this = self.clone();
        tokio::spawn(async move {
            let lock = release_id.as_deref().map(|r| this.release_lock(r));
            // Take the release lock *before* a concurrency slot: a job queued
            // behind another job on the same release must not sit on a slot,
            // or a few queued actions on one release starve every other job.
            let waiting = async {
                let guard = match &lock {
                    Some(l) => Some(l.clone().lock_owned().await),
                    None => None,
                };
                let permit = this.semaphore.clone().acquire_owned().await;
                (permit, guard)
            };
            let (_permit, _guard) = tokio::select! {
                r = waiting => r,
                _ = ctx.cancel.cancelled() => {
                    ctx.finish(Err(anyhow!("cancelled")));
                    return;
                }
            };
            ctx.start();
            let res = f(ctx.clone()).await;
            ctx.finish(res);
        });
        Ok(job)
    }

    /// Create a job that is driven manually (e.g. an interactive terminal command).
    pub fn start_manual(&self, kind: JobKind, title: String) -> Result<JobCtx> {
        let job = self.db.insert_job(kind, &title, None)?;
        let ctx = self.new_ctx(job);
        ctx.start();
        Ok(ctx)
    }
}

#[derive(Clone)]
pub struct JobCtx {
    job: Arc<Mutex<Job>>,
    db: Db,
    events: broadcast::Sender<Event>,
    pub cancel: CancellationToken,
    jobs: Jobs,
}

impl JobCtx {
    pub fn id(&self) -> i64 {
        self.job.lock().unwrap().id
    }

    fn update(&self, f: impl FnOnce(&mut Job)) {
        let snapshot = {
            let mut j = self.job.lock().unwrap();
            f(&mut j);
            j.clone()
        };
        if let Err(e) = self.db.update_job(&snapshot) {
            tracing::warn!("failed to persist job: {e}");
        }
        let _ = self.events.send(Event::Job { job: snapshot });
    }

    fn start(&self) {
        self.update(|j| {
            j.status = JobStatus::Running;
            j.started_at = Some(now());
            j.step = "Starting".into();
        });
    }

    pub fn finish(&self, res: Result<()>) {
        let cancelled = self.cancel.is_cancelled();
        match &res {
            Ok(()) => self.log("info", "Job finished successfully"),
            Err(e) if cancelled => self.log("warn", &format!("Job cancelled ({e})")),
            Err(e) => self.log("error", &format!("{e:#}")),
        }
        self.update(|j| {
            j.finished_at = Some(now());
            match &res {
                Ok(()) => {
                    j.status = JobStatus::Succeeded;
                    j.progress = 1.0;
                    j.step = "Done".into();
                }
                Err(_) if cancelled => {
                    j.status = JobStatus::Cancelled;
                    j.step = "Cancelled".into();
                }
                Err(e) => {
                    j.status = JobStatus::Failed;
                    j.step = "Failed".into();
                    j.error = Some(format!("{e:#}"));
                }
            }
        });
        self.jobs.cancels.lock().unwrap().remove(&self.id());
    }

    pub fn set_release(&self, release_id: String) {
        self.update(|j| j.release_id = Some(release_id));
    }

    pub fn progress(&self, p: f32, step: impl Into<String>) {
        let step = step.into();
        self.update(|j| {
            j.progress = p.clamp(0.0, 1.0);
            j.step = step;
        });
    }

    pub fn log(&self, level: &str, msg: &str) {
        let log = JobLog { job_id: self.id(), ts: now(), level: level.into(), message: msg.to_string() };
        if let Err(e) = self.db.insert_log(&log) {
            tracing::warn!("failed to persist log: {e}");
        }
        tracing::debug!(job = log.job_id, "{}", log.message);
        let _ = self.events.send(Event::Log { log });
    }

    pub fn info(&self, msg: impl AsRef<str>) {
        self.log("info", msg.as_ref());
    }
    pub fn warn(&self, msg: impl AsRef<str>) {
        self.log("warn", msg.as_ref());
    }
    pub fn error(&self, msg: impl AsRef<str>) {
        self.log("error", msg.as_ref());
    }

    pub fn check_cancelled(&self) -> Result<()> {
        if self.cancel.is_cancelled() {
            bail!("cancelled by user");
        }
        Ok(())
    }

    pub fn emit(&self, ev: Event) {
        let _ = self.events.send(ev);
    }

    /// Run an external command, streaming stderr/stdout lines into the job log.
    /// Returns (success, stdout, stderr). Killed if the job is cancelled.
    pub async fn run(&self, cmd: &mut Command, quiet: bool) -> Result<(bool, String, String)> {
        let prog = format!("{:?}", cmd.as_std().get_program());
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null()).kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| anyhow!("failed to start {prog}: {e}"))?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let this = self.clone();
        let out_task = tokio::spawn(async move {
            let mut buf = String::new();
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if !quiet && !l.trim().is_empty() {
                    this.log("debug", &l);
                }
                buf.push_str(&l);
                buf.push('\n');
            }
            buf
        });
        let this = self.clone();
        let err_task = tokio::spawn(async move {
            let mut buf = String::new();
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if !quiet && !l.trim().is_empty() {
                    this.log("debug", &l);
                }
                buf.push_str(&l);
                buf.push('\n');
            }
            buf
        });
        let status = tokio::select! {
            s = child.wait() => s?,
            _ = self.cancel.cancelled() => {
                let _ = child.kill().await;
                bail!("cancelled by user");
            }
        };
        let out = out_task.await.unwrap_or_default();
        let err = err_task.await.unwrap_or_default();
        Ok((status.success(), out, err))
    }
}
