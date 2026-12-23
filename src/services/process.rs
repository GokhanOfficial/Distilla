//! Shared runner for external tools (LibreOffice, FFmpeg, ffprobe, Chromium).
//!
//! Every tool parses untrusted uploads, so none of them inherits the server's
//! environment (it holds the API keys), and none may run or block without a limit.

use crate::error::KeyedError;
use anyhow::{anyhow, Context, Result};
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::future::Future;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

/// The only variables passed on to child processes.
const ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "TMPDIR",
    "TMP",
    "TEMP",
    "LD_LIBRARY_PATH",
    "FONTCONFIG_FILE",
    "FONTCONFIG_PATH",
    "XDG_RUNTIME_DIR",
    "SYSTEMROOT",
];

/// stdout beyond this is read (so the child never blocks) but discarded.
const STDOUT_LIMIT: usize = 4 * 1024 * 1024;
const STDERR_TAIL_LINES: usize = 20;
const STDERR_LINE_LIMIT: usize = 4096;
/// How long to wait for pipes that a stray descendant still holds after the leader exits.
const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub struct Finished {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    /// Last non-empty stderr lines, oldest first (`key=value` progress lines excluded).
    pub stderr_tail: Vec<String>,
}

/// A command with a clean environment, no stdin, and its own process group.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .envs(
            ENV_ALLOWLIST
                .iter()
                .filter_map(|key| std::env::var_os(key).map(|value| (key, value))),
        )
        .stdin(Stdio::null())
        .kill_on_drop(true);

    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd
}

/// Runs `cmd` (built with [`command`]) to completion, draining stdout and stderr while
/// it runs. On timeout, cancellation or drop the whole process group is killed.
/// A non-zero exit is not an error here; callers inspect `Finished::status`.
pub async fn run<F, Fut>(
    name: &str,
    mut cmd: Command,
    timeout: Duration,
    cancel_token: &CancellationToken,
    mut on_stderr_line: F,
) -> Result<Finished>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = ()>,
{
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Failed to spawn {}", name))?;
    let mut group = KillGroupGuard::new(child.id());
    let stdout_pipe = child.stdout.take().context("stdout not captured")?;
    let stderr_pipe = child.stderr.take().context("stderr not captured")?;

    let mut stdout = Vec::new();
    let mut stderr_tail = VecDeque::with_capacity(STDERR_TAIL_LINES);

    let outcome = {
        let work = async {
            let pipes = async {
                tokio::join!(
                    read_capped(stdout_pipe, &mut stdout),
                    read_lines(stderr_pipe, &mut stderr_tail, &mut on_stderr_line)
                )
            };
            tokio::pin!(pipes);
            let mut drained = false;
            let status = loop {
                tokio::select! {
                    status = child.wait() => break status,
                    _ = &mut pipes, if !drained => drained = true,
                }
            };
            group.kill_now();
            if !drained {
                let _ = tokio::time::timeout(PIPE_DRAIN_TIMEOUT, &mut pipes).await;
            }
            status
        };
        tokio::select! {
            _ = cancel_token.cancelled() => Err(anyhow!("Cancelled")),
            res = tokio::time::timeout(timeout, work) => match res {
                Ok(status) => Ok(status.with_context(|| format!("Failed waiting for {}", name))?),
                Err(_) => Err(KeyedError::new(
                    "errors.processTimeout",
                    format!("{} timed out after {} s", name, timeout.as_secs()),
                )
                .into()),
            },
        }
    };

    match outcome {
        Ok(status) => Ok(Finished {
            status,
            stdout,
            stderr_tail: stderr_tail.into(),
        }),
        Err(err) => {
            kill_child_group(&mut child).await;
            group.disarm();
            Err(err)
        }
    }
}

async fn read_capped(mut pipe: impl AsyncRead + Unpin, out: &mut Vec<u8>) {
    let mut buf = [0u8; 8192];
    while let Ok(n) = pipe.read(&mut buf).await {
        if n == 0 {
            break;
        }
        let keep = n.min(STDOUT_LIMIT.saturating_sub(out.len()));
        out.extend_from_slice(&buf[..keep]);
    }
}

/// Splits on `\n`/`\r` without requiring valid UTF-8 and without unbounded lines.
async fn read_lines<F, Fut>(
    mut pipe: impl AsyncRead + Unpin,
    tail: &mut VecDeque<String>,
    on_line: &mut F,
) where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = ()>,
{
    let mut buf = [0u8; 4096];
    let mut line: Vec<u8> = Vec::new();
    loop {
        let n = pipe.read(&mut buf).await.unwrap_or(0);
        let eof = n == 0;
        for &byte in buf[..n].iter().chain(eof.then_some(&b'\n')) {
            if byte != b'\n' && byte != b'\r' {
                if line.len() < STDERR_LINE_LIMIT {
                    line.push(byte);
                }
                continue;
            }
            let text = String::from_utf8_lossy(&line).trim().to_string();
            line.clear();
            if text.is_empty() {
                continue;
            }
            if !is_progress_line(&text) {
                if tail.len() >= STDERR_TAIL_LINES {
                    tail.pop_front();
                }
                tail.push_back(text.clone());
            }
            on_line(text).await;
        }
        if eof {
            break;
        }
    }
}

/// FFmpeg `-progress` output: `key=value` with a bare identifier as key.
fn is_progress_line(line: &str) -> bool {
    line.split_once('=').is_some_and(|(key, _)| {
        !key.is_empty()
            && key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    })
}

/// Kills the whole process group when dropped (e.g. the request future is cancelled),
/// since `kill_on_drop` only kills the group leader.
pub struct KillGroupGuard {
    pid: Option<u32>,
}

impl KillGroupGuard {
    pub fn new(pid: Option<u32>) -> Self {
        Self { pid }
    }

    /// SIGKILLs leftover group members and disarms the guard. Call right after the
    /// leader is reaped: delaying it widens the window in which the pgid could be
    /// reused by an unrelated process group.
    pub fn kill_now(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid.take() {
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
        #[cfg(not(unix))]
        {
            self.pid = None;
        }
    }

    pub fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for KillGroupGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

/// SIGTERMs the group, gives the leader 3 s, then SIGKILLs whatever is left.
pub async fn kill_child_group(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        let group = -(pid as libc::pid_t);
        unsafe {
            libc::kill(group, libc::SIGTERM);
        }
        let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
        unsafe {
            libc::kill(group, libc::SIGKILL);
        }
    }
    let _ = child.kill().await;
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Instant;

    fn sh(script: &str) -> Command {
        let mut cmd = command("sh");
        cmd.args(["-c", script]);
        cmd
    }

    async fn run_sh(script: &str, timeout: Duration) -> Result<Finished> {
        run(
            "sh",
            sh(script),
            timeout,
            &CancellationToken::new(),
            |_| async {},
        )
        .await
    }

    fn alive(pid: i32) -> bool {
        // Zombies still answer kill(0); treat them as dead.
        std::fs::read_to_string(format!("/proc/{}/stat", pid)).is_ok_and(|s| !s.contains(") Z "))
    }

    #[tokio::test]
    async fn child_does_not_inherit_secrets() {
        std::env::set_var("DISTILLA_TEST_API_KEY", "sk-secret");
        let out = run_sh("env", Duration::from_secs(10)).await.unwrap();
        let env = String::from_utf8(out.stdout).unwrap();
        assert!(!env.contains("sk-secret"), "{}", env);
        assert!(env.contains("PATH="));
    }

    #[tokio::test]
    async fn drains_large_output_on_both_pipes() {
        // Well above the 64 KiB pipe buffer: deadlocks if either pipe is not read.
        let out = run_sh(
            "head -c 6000000 /dev/zero; head -c 1000000 /dev/zero | tr '\\0' 'e' >&2; exit 3",
            Duration::from_secs(20),
        )
        .await
        .unwrap();
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(out.stdout.len(), STDOUT_LIMIT);
        assert_eq!(out.stderr_tail[0].len(), STDERR_LINE_LIMIT);
    }

    #[tokio::test]
    async fn timeout_kills_the_whole_group() {
        let pid_file = std::env::temp_dir().join(format!("distilla-pid-{}", uuid::Uuid::new_v4()));
        let started = Instant::now();
        let err = run_sh(
            &format!("sleep 60 & echo $! > {}; wait", pid_file.display()),
            Duration::from_millis(500),
        )
        .await
        .unwrap_err();
        assert_eq!(crate::error::error_key(&err), Some("errors.processTimeout"));
        assert!(started.elapsed() < Duration::from_secs(10));
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let _ = std::fs::remove_file(&pid_file);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!alive(pid.trim().parse().unwrap()));
    }

    #[tokio::test]
    async fn cancellation_stops_the_child() {
        let token = CancellationToken::new();
        let trigger = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            trigger.cancel();
        });
        let started = Instant::now();
        let err = run(
            "sh",
            sh("sleep 60"),
            Duration::from_secs(60),
            &token,
            |_| async {},
        )
        .await
        .unwrap_err();
        assert_eq!(err.to_string(), "Cancelled");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    async fn background_descendant_does_not_block_completion() {
        let started = Instant::now();
        let out = run_sh("sleep 60 & echo ok", Duration::from_secs(30))
            .await
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"ok\n");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn separates_progress_from_messages() {
        assert!(is_progress_line("out_time_us=123"));
        assert!(!is_progress_line("Error: a=b"));
        assert!(!is_progress_line("Invalid data found"));
    }
}
