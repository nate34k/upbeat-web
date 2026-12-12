//! Built-in tidal-dl-ng: runs the CLI inside a pseudo-terminal and streams it
//! to the browser terminal over a WebSocket. Every command is also recorded as
//! a job (with its output) so it shows up in the job history.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use anyhow::{anyhow, bail, Result};
use common::{Event, JobKind, TermOut};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, PtySize};
use regex::Regex;
use tokio::sync::broadcast;

use crate::jobs::{JobCtx, Jobs};

const SCROLLBACK: usize = 256 * 1024;

static ANSI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b[()][A-Z0-9]|\x1b[=>78]").unwrap()
});

pub fn strip_ansi(s: &str) -> String {
    ANSI.replace_all(s, "").to_string()
}

struct Running {
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    command: String,
}

#[derive(Default)]
struct Inner {
    running: Option<Running>,
    scrollback: String,
}

#[derive(Clone)]
pub struct Tidal {
    inner: Arc<Mutex<Inner>>,
    pub tx: broadcast::Sender<TermOut>,
    data_dir: PathBuf,
    jobs: Jobs,
}

impl Tidal {
    pub fn new(data_dir: PathBuf, jobs: Jobs) -> Tidal {
        let (tx, _) = broadcast::channel(1024);
        Tidal { inner: Arc::new(Mutex::new(Inner::default())), tx, data_dir, jobs }
    }

    pub fn venv(&self) -> PathBuf {
        self.data_dir.join("venv")
    }

    pub fn home(&self) -> PathBuf {
        self.data_dir.join("home")
    }

    /// Locate the tidal-dl-ng executable (persistent venv first, then PATH).
    pub fn binary(&self) -> Option<PathBuf> {
        let local = self.venv().join("bin").join("tidal-dl-ng");
        if local.exists() {
            return Some(local);
        }
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path).map(|p| p.join("tidal-dl-ng")).find(|p| p.is_file())
    }

    pub fn state(&self) -> TermOut {
        let inner = self.inner.lock().unwrap();
        TermOut::State {
            running: inner.running.is_some(),
            command: inner.running.as_ref().map(|r| r.command.clone()),
            installed: self.binary().is_some(),
        }
    }

    pub fn scrollback(&self) -> String {
        self.inner.lock().unwrap().scrollback.clone()
    }

    pub fn clear(&self) {
        self.inner.lock().unwrap().scrollback.clear();
        let _ = self.tx.send(TermOut::Cleared);
    }

    fn push_output(&self, data: String) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.scrollback.push_str(&data);
            if inner.scrollback.len() > SCROLLBACK {
                let mut cut = inner.scrollback.len() - SCROLLBACK;
                while !inner.scrollback.is_char_boundary(cut) {
                    cut += 1;
                }
                inner.scrollback.drain(..cut);
            }
        }
        let _ = self.tx.send(TermOut::Output { data });
    }

    pub fn input(&self, data: &str) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let r = inner.running.as_mut().ok_or_else(|| anyhow!("no command is running"))?;
        r.writer.write_all(data.as_bytes())?;
        r.writer.flush()?;
        Ok(())
    }

    pub fn kill(&self) {
        if let Some(r) = self.inner.lock().unwrap().running.as_mut() {
            let _ = r.killer.kill();
        }
    }

    /// Start `tidal-dl-ng <args>` in a PTY.
    pub fn run(&self, args: &str, cwd: &Path) -> Result<()> {
        if self.inner.lock().unwrap().running.is_some() {
            bail!("a tidal-dl-ng command is already running");
        }
        let bin = self.binary().ok_or_else(|| {
            anyhow!("tidal-dl-ng is not installed — install it from Settings → tidal-dl-ng")
        })?;
        // Apply our fixes to whichever install is used (bundled or /data/venv),
        // so existing installs are repaired without a reinstall.
        patch_once(&bin, &self.data_dir);
        let mut argv = shell_words::split(args).map_err(|e| anyhow!("could not parse command: {e}"))?;
        if matches!(argv.first().map(|s| s.as_str()), Some("tidal-dl-ng") | Some("tdn")) {
            argv.remove(0);
        }
        let command = format!("tidal-dl-ng {}", shell_words::join(&argv));

        let pty = native_pty_system();
        let pair = pty.openpty(PtySize { rows: 40, cols: 140, pixel_width: 0, pixel_height: 0 })?;
        let mut cmd = CommandBuilder::new(&bin);
        cmd.args(&argv);
        std::fs::create_dir_all(self.home())?;
        if let Err(e) = ensure_config(&self.home(), cwd) {
            tracing::warn!("could not prepare tidal-dl-ng settings: {e:#}");
        }
        cmd.env("HOME", self.home());
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLUMNS", "140");
        cmd.env("LINES", "40");
        cmd.env("PYTHONUNBUFFERED", "1");
        if cwd.is_dir() {
            cmd.cwd(cwd);
        }
        let mut child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let killer = child.clone_killer();

        let ctx = self.jobs.start_manual(JobKind::Tidal, command.clone())?;
        ctx.info(format!("$ {command}"));
        self.inner.lock().unwrap().running = Some(Running { writer, killer, command: command.clone() });
        let _ = self.tx.send(TermOut::Started { command: command.clone(), job_id: ctx.id() });
        self.push_output(format!("\x1b[1;36m$ {command}\x1b[0m\r\n"));

        // Cancelling the job from the Jobs page kills the process.
        {
            let this = self.clone();
            let tok = ctx.cancel.clone();
            tokio::spawn(async move {
                tok.cancelled().await;
                this.kill();
            });
        }

        let this = self.clone();
        let master = pair.master;
        std::thread::spawn(move || {
            let _master = master; // keep the PTY open until the reader finishes
            let mut buf = [0u8; 8192];
            let mut carry: Vec<u8> = Vec::new();
            let mut line = String::new();
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                carry.extend_from_slice(&buf[..n]);
                let valid = match std::str::from_utf8(&carry) {
                    Ok(_) => carry.len(),
                    Err(e) => e.valid_up_to(),
                };
                let text = String::from_utf8_lossy(&carry[..valid]).to_string();
                carry.drain(..valid);
                if carry.len() > 8 {
                    carry.clear();
                }
                log_lines(&ctx, &mut line, &text);
                this.push_output(text);
            }
            let code = child.wait().map(|s| s.exit_code() as i32).unwrap_or(-1);
            if !line.trim().is_empty() {
                log_lines(&ctx, &mut line, "\n");
            }
            this.inner.lock().unwrap().running = None;
            this.push_output(format!("\r\n\x1b[2m[process exited with code {code}]\x1b[0m\r\n"));
            let _ = this.tx.send(TermOut::Exit { code });
            ctx.emit(Event::ReleasesChanged);
            ctx.finish(if code == 0 { Ok(()) } else { Err(anyhow!("exited with code {code}")) });
        });
        Ok(())
    }

    /// Install or upgrade tidal-dl-ng into a persistent virtualenv under the data dir.
    pub fn install(&self, spec: String) -> Result<common::Job> {
        let venv = self.venv();
        let data_dir = self.data_dir.clone();
        self.jobs.spawn(JobKind::TidalInstall, format!("pip install {spec}"), None, move |ctx: JobCtx| async move {
            if !venv.join("bin").join("pip").exists() {
                // tidal-dl-ng needs Python 3.12 exactly; prefer it when installed.
                let python = if which("python3.12") { "python3.12" } else { "python3" };
                ctx.progress(0.1, format!("Creating virtualenv ({python})"));
                let (ok, _, err) =
                    ctx.run(tokio::process::Command::new(python).arg("-m").arg("venv").arg(&venv), false).await?;
                if !ok {
                    bail!("python3 -m venv failed: {err}");
                }
            }
            ctx.progress(0.3, format!("pip install {spec}"));
            let args = shell_words::split(&spec)?;
            let (ok, _, _) = ctx
                .run(
                    tokio::process::Command::new(venv.join("bin").join("pip"))
                        .args(["install", "--upgrade", "--disable-pip-version-check"])
                        .args(&args),
                    false,
                )
                .await?;
            if !ok {
                bail!("pip install failed — check the package spec (tidal-dl-ng needs Python 3.12; use a git URL or wheel path)");
            }
            let (bin, dd) = (venv.join("bin").join("tidal-dl-ng"), data_dir.clone());
            match tokio::task::spawn_blocking(move || patch_install(&bin, &dd)).await? {
                Ok(lines) => {
                    for l in lines {
                        ctx.info(l);
                    }
                }
                Err(e) => ctx.warn(format!("could not apply tidal-dl-ng fixes: {e:#}")),
            }
            PATCHED.lock().unwrap().clear();
            Ok(())
        })
    }
}

/// Prepare tidal-dl-ng's settings so downloads are usable without manual setup.
/// Each fix only touches a value that is unset or still tidal-dl-ng's default:
/// * `download_base_path`: its default `~/download` lives inside the data volume,
///   where the library never looks; point it at the inbox.
/// * `path_binary_ffmpeg`: tidal-dl-ng does not search PATH. With this empty it
///   silently disables FLAC extraction, so lossless downloads stay as FLAC-in-MP4
///   `.m4a` files. Fill in the ffmpeg found on PATH.
/// * `quality_audio` (new config only): the stock `HIGH` setting is lossy AAC.
fn ensure_config(home: &Path, download_dir: &Path) -> Result<()> {
    let dir = home.join(".config").join("tidal_dl_ng");
    let file = dir.join("settings.json");
    let mut cfg: serde_json::Map<String, serde_json::Value> = match std::fs::read_to_string(&file) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => return Ok(()), // not ours to repair
        },
        Err(_) => {
            let mut m = serde_json::Map::new();
            m.insert("quality_audio".into(), "HI_RES_LOSSLESS".into());
            m
        }
    };
    let before = cfg.clone();
    let get = |cfg: &serde_json::Map<String, serde_json::Value>, k: &str| cfg.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();

    let base = get(&cfg, "download_base_path");
    if !download_dir.as_os_str().is_empty() && (base.is_empty() || base == "~/download") {
        cfg.insert("download_base_path".into(), download_dir.to_string_lossy().to_string().into());
    }
    let ffmpeg = get(&cfg, "path_binary_ffmpeg");
    if ffmpeg.is_empty() || !Path::new(&ffmpeg).is_file() {
        if let Some(found) = find_on_path("ffmpeg") {
            cfg.insert("path_binary_ffmpeg".into(), found.to_string_lossy().to_string().into());
        }
    }

    if cfg != before || !file.exists() {
        std::fs::create_dir_all(&dir)?;
        std::fs::write(&file, serde_json::to_string_pretty(&cfg)?)?;
    }
    Ok(())
}

fn find_on_path(bin: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(bin)).find(|c| c.is_file()))
}

fn which(bin: &str) -> bool {
    find_on_path(bin).is_some()
}

/// Python script that fixes known bugs in the installed tidal-dl-ng fork (idempotent).
const PATCH_SCRIPT: &str = include_str!("../tidal_patch.py");

/// Venvs already patched by this process (the script is idempotent; this just
/// avoids re-running it before every command).
static PATCHED: LazyLock<Mutex<std::collections::HashSet<PathBuf>>> = LazyLock::new(Default::default);

/// Run the patch script with the python of the venv that holds `tidal_bin`.
/// Returns the script's output lines.
pub fn patch_install(tidal_bin: &Path, data_dir: &Path) -> Result<Vec<String>> {
    let real = std::fs::canonicalize(tidal_bin).unwrap_or_else(|_| tidal_bin.to_path_buf());
    let bin_dir = real.parent().ok_or_else(|| anyhow!("no parent for {}", real.display()))?;
    let python = ["python", "python3"].iter().map(|n| bin_dir.join(n)).find(|p| p.exists()).ok_or_else(|| {
        anyhow!("no python next to {} (not a virtualenv install?)", real.display())
    })?;
    let script = data_dir.join("tidal_patch.py");
    std::fs::write(&script, PATCH_SCRIPT)?;
    let out = std::process::Command::new(&python).arg("-I").arg(&script).output()?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if !out.status.success() {
        bail!("patch script failed: {}", text.trim());
    }
    Ok(text.lines().map(|l| l.to_string()).filter(|l| !l.is_empty()).collect())
}

/// Patch once per process for the venv a command is about to use.
fn patch_once(tidal_bin: &Path, data_dir: &Path) {
    let key = std::fs::canonicalize(tidal_bin).unwrap_or_else(|_| tidal_bin.to_path_buf());
    if PATCHED.lock().unwrap().contains(&key) {
        return;
    }
    match patch_install(tidal_bin, data_dir) {
        Ok(lines) => {
            for l in lines {
                tracing::info!("{l}");
            }
            PATCHED.lock().unwrap().insert(key);
        }
        Err(e) => tracing::warn!("could not patch tidal-dl-ng: {e:#}"),
    }
}

fn log_lines(ctx: &JobCtx, line: &mut String, text: &str) {
    for ch in strip_ansi(text).chars() {
        if ch == '\n' {
            let shown = line.rsplit('\r').find(|s| !s.trim().is_empty()).unwrap_or("").trim().to_string();
            if !shown.is_empty() {
                ctx.log("output", &shown);
            }
            line.clear();
        } else {
            line.push(ch);
            if line.len() > 8192 {
                line.clear();
            }
        }
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn fills_ffmpeg_but_keeps_user_choices() {
        let home = std::env::temp_dir().join(format!("upbeat-tidalcfg-{}", std::process::id()));
        let dir = home.join(".config").join("tidal_dl_ng");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        std::fs::write(
            &file,
            r#"{"download_base_path": "/music/custom", "quality_audio": "LOSSLESS", "path_binary_ffmpeg": "", "extract_flac": true}"#,
        )
        .unwrap();
        ensure_config(&home, Path::new("/music/inbox")).unwrap();
        let cfg: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(cfg["download_base_path"], "/music/custom");
        assert_eq!(cfg["quality_audio"], "LOSSLESS");
        assert_eq!(cfg["extract_flac"], true);
        let expected = find_on_path("ffmpeg").map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
        assert_eq!(cfg["path_binary_ffmpeg"], expected.as_str());
        let _ = std::fs::remove_dir_all(&home);
    }
}
