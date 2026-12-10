//! SQLite persistence: settings, jobs, job logs and upload history.

use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use common::{Job, JobKind, JobLog, JobStatus, Settings, UploadRecord};
use rusqlite::{params, Connection, OptionalExtension, Row};

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

const JOB_COLS: &str =
    "id, kind, title, status, progress, step, release_id, created_at, started_at, finished_at, error";

fn job_from_row(r: &Row) -> rusqlite::Result<Job> {
    let kind: String = r.get(1)?;
    let status: String = r.get(3)?;
    Ok(Job {
        id: r.get(0)?,
        kind: JobKind::parse(&kind).unwrap_or(JobKind::Upload),
        title: r.get(2)?,
        status: JobStatus::parse(&status),
        progress: r.get::<_, f64>(4)? as f32,
        step: r.get(5)?,
        release_id: r.get(6)?,
        created_at: r.get(7)?,
        started_at: r.get(8)?,
        finished_at: r.get(9)?,
        error: r.get(10)?,
    })
}

const UPLOAD_COLS: &str = "id, job_id, created_at, tracker, artist, title, version, dry_run, success, url, torrent_path, cover_url, error, form";

fn upload_from_row(r: &Row) -> rusqlite::Result<UploadRecord> {
    let form: String = r.get(13)?;
    Ok(UploadRecord {
        id: r.get(0)?,
        job_id: r.get(1)?,
        created_at: r.get(2)?,
        tracker: r.get(3)?,
        artist: r.get(4)?,
        title: r.get(5)?,
        version: r.get(6)?,
        dry_run: r.get(7)?,
        success: r.get(8)?,
        url: r.get(9)?,
        torrent_path: r.get(10)?,
        cover_url: r.get(11)?,
        error: r.get(12)?,
        form: serde_json::from_str(&form).unwrap_or_default(),
    })
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS settings (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS jobs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL,
                title TEXT NOT NULL,
                status TEXT NOT NULL,
                progress REAL NOT NULL DEFAULT 0,
                step TEXT NOT NULL DEFAULT '',
                release_id TEXT,
                created_at TEXT NOT NULL,
                started_at TEXT,
                finished_at TEXT,
                error TEXT
            );
            CREATE TABLE IF NOT EXISTS job_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
                ts TEXT NOT NULL,
                level TEXT NOT NULL,
                message TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS job_logs_job ON job_logs(job_id);
            CREATE TABLE IF NOT EXISTS uploads (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id INTEGER,
                created_at TEXT NOT NULL,
                tracker TEXT NOT NULL,
                artist TEXT NOT NULL,
                title TEXT NOT NULL,
                version TEXT NOT NULL,
                dry_run INTEGER NOT NULL,
                success INTEGER NOT NULL,
                url TEXT,
                torrent_path TEXT,
                cover_url TEXT,
                error TEXT,
                form TEXT NOT NULL DEFAULT '[]',
                folder TEXT
            );
            "#,
        )?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // Anything still marked active was interrupted by a restart.
        conn.execute(
            "UPDATE jobs SET status='interrupted', finished_at=?1, error=COALESCE(error,'Server restarted while the job was running') WHERE status IN ('queued','running')",
            params![now()],
        )?;
        Ok(Db { conn: Arc::new(Mutex::new(conn)) })
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Ok(f(&conn)?)
    }

    // -- settings ----------------------------------------------------------

    pub fn load_settings(&self) -> Result<Option<Settings>> {
        let json: Option<String> = self.with(|c| {
            c.query_row("SELECT json FROM settings WHERE id=1", [], |r| r.get(0)).optional()
        })?;
        Ok(match json {
            Some(j) => Some(serde_json::from_str(&j)?),
            None => None,
        })
    }

    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        let json = serde_json::to_string(s)?;
        self.with(|c| {
            c.execute(
                "INSERT INTO settings(id,json) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET json=excluded.json",
                params![json],
            )
        })?;
        Ok(())
    }

    // -- jobs --------------------------------------------------------------

    pub fn insert_job(&self, kind: JobKind, title: &str, release_id: Option<&str>) -> Result<Job> {
        let created = now();
        let id = self.with(|c| {
            c.execute(
                "INSERT INTO jobs(kind,title,status,progress,step,release_id,created_at) VALUES(?1,?2,'queued',0,'Queued',?3,?4)",
                params![kind.as_str(), title, release_id, created],
            )?;
            Ok(c.last_insert_rowid())
        })?;
        self.get_job(id)?.ok_or_else(|| anyhow::anyhow!("job vanished"))
    }

    pub fn update_job(&self, job: &Job) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE jobs SET title=?2,status=?3,progress=?4,step=?5,release_id=?6,started_at=?7,finished_at=?8,error=?9 WHERE id=?1",
                params![
                    job.id,
                    job.title,
                    job.status.as_str(),
                    job.progress as f64,
                    job.step,
                    job.release_id,
                    job.started_at,
                    job.finished_at,
                    job.error
                ],
            )
        })?;
        Ok(())
    }

    pub fn get_job(&self, id: i64) -> Result<Option<Job>> {
        self.with(|c| {
            c.query_row(&format!("SELECT {JOB_COLS} FROM jobs WHERE id=?1"), params![id], job_from_row)
                .optional()
        })
    }

    pub fn list_jobs(&self, limit: i64) -> Result<Vec<Job>> {
        self.with(|c| {
            let mut st = c.prepare(&format!("SELECT {JOB_COLS} FROM jobs ORDER BY id DESC LIMIT ?1"))?;
            let rows = st.query_map(params![limit], job_from_row)?;
            rows.collect()
        })
    }

    pub fn clear_finished_jobs(&self) -> Result<usize> {
        self.with(|c| {
            c.execute("DELETE FROM job_logs WHERE job_id IN (SELECT id FROM jobs WHERE status NOT IN ('queued','running'))", [])?;
            c.execute("DELETE FROM jobs WHERE status NOT IN ('queued','running')", [])
        })
    }

    pub fn insert_log(&self, log: &JobLog) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO job_logs(job_id,ts,level,message) VALUES(?1,?2,?3,?4)",
                params![log.job_id, log.ts, log.level, log.message],
            )
        })?;
        Ok(())
    }

    pub fn job_logs(&self, job_id: i64) -> Result<Vec<JobLog>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT job_id,ts,level,message FROM job_logs WHERE job_id=?1 ORDER BY id ASC LIMIT 20000",
            )?;
            let rows = st.query_map(params![job_id], |r| {
                Ok(JobLog { job_id: r.get(0)?, ts: r.get(1)?, level: r.get(2)?, message: r.get(3)? })
            })?;
            rows.collect()
        })
    }

    pub fn job_counts(&self) -> Result<(i64, i64)> {
        self.with(|c| {
            let total = c.query_row("SELECT COUNT(*) FROM jobs", [], |r| r.get(0))?;
            let failed = c.query_row(
                "SELECT COUNT(*) FROM jobs WHERE status IN ('failed','interrupted')",
                [],
                |r| r.get(0),
            )?;
            Ok((total, failed))
        })
    }

    // -- uploads -----------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn insert_upload(&self, rec: &UploadRecord, folder: &str) -> Result<i64> {
        let form = serde_json::to_string(&rec.form)?;
        self.with(|c| {
            c.execute(
                "INSERT INTO uploads(job_id,created_at,tracker,artist,title,version,dry_run,success,url,torrent_path,cover_url,error,form,folder) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
                params![
                    rec.job_id,
                    rec.created_at,
                    rec.tracker,
                    rec.artist,
                    rec.title,
                    rec.version,
                    rec.dry_run,
                    rec.success,
                    rec.url,
                    rec.torrent_path,
                    rec.cover_url,
                    rec.error,
                    form,
                    folder
                ],
            )?;
            Ok(c.last_insert_rowid())
        })
    }

    pub fn list_uploads(&self, limit: i64) -> Result<Vec<UploadRecord>> {
        self.with(|c| {
            let mut st =
                c.prepare(&format!("SELECT {UPLOAD_COLS} FROM uploads ORDER BY id DESC LIMIT ?1"))?;
            let rows = st.query_map(params![limit], upload_from_row)?;
            rows.collect()
        })
    }

    pub fn delete_upload(&self, id: i64) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM uploads WHERE id=?1", params![id]))?;
        Ok(())
    }

    pub fn upload_counts(&self) -> Result<(i64, i64)> {
        self.with(|c| {
            let total = c.query_row("SELECT COUNT(*) FROM uploads", [], |r| r.get(0))?;
            let live = c.query_row(
                "SELECT COUNT(*) FROM uploads WHERE dry_run=0 AND success=1",
                [],
                |r| r.get(0),
            )?;
            Ok((total, live))
        })
    }

    /// Trackers (with version) that a folder has been successfully uploaded to (non dry-run).
    pub fn uploaded_for_folder(&self, folder: &str) -> Result<Vec<String>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT DISTINCT tracker || ' ' || version FROM uploads WHERE success=1 AND dry_run=0 AND folder=?1",
            )?;
            let rows = st.query_map(params![folder], |r| r.get(0))?;
            rows.collect()
        })
    }
}
