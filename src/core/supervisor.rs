use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

const MAX_LOG_LINES: usize = 500;
const MAX_LOG_FILE_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB rolling cap per process

#[derive(Debug, Clone, Serialize)]
pub struct ProcessInfo {
    pub id: String,
    pub running: bool,
    pub pid: Option<u32>,
    pub command: String,
    pub started_at: Option<DateTime<Utc>>,
    pub last_exit_code: Option<i32>,
    pub restart_count: u32,
}

struct ManagedProcess {
    command_display: String,
    child: Option<Child>,
    pid: Option<u32>,
    started_at: Option<DateTime<Utc>>,
    last_exit_code: Option<i32>,
    restart_count: u32,
    logs: Arc<Mutex<VecDeque<String>>>,
}

pub struct ProcessSupervisor {
    processes: Mutex<HashMap<String, ManagedProcess>>,
    log_dir: Option<PathBuf>,
}

impl ProcessSupervisor {
    #[allow(dead_code)]
    pub fn new() -> Self {
        Self {
            processes: Mutex::new(HashMap::new()),
            log_dir: None,
        }
    }

    pub fn with_log_dir(log_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&log_dir);
        Self {
            processes: Mutex::new(HashMap::new()),
            log_dir: Some(log_dir),
        }
    }

    pub async fn spawn_shell(
        &self,
        id: &str,
        shell_cmd: &str,
        envs: Vec<(String, String)>,
    ) -> Result<ProcessInfo> {
        self.stop(id).await?;

        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(shell_cmd)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(unix)]
        cmd.process_group(0);

        for (k, v) in envs {
            cmd.env(k, v);
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn process `{id}`: {shell_cmd}"))?;
        let pid = child.id();
        let logs = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_LINES)));
        let log_file = self
            .log_dir
            .as_ref()
            .map(|dir| dir.join(format!("{}.log", sanitize_log_id(id))));

        if let Some(stdout) = child.stdout.take() {
            let logs_clone = logs.clone();
            let lf = log_file.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    push_log(&logs_clone, lf.as_ref(), format!("[out] {line}")).await;
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            let logs_clone = logs.clone();
            let lf = log_file.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    push_log(&logs_clone, lf.as_ref(), format!("[err] {line}")).await;
                }
            });
        }

        let now = Utc::now();
        let info = ProcessInfo {
            id: id.to_string(),
            running: true,
            pid,
            command: shell_cmd.to_string(),
            started_at: Some(now),
            last_exit_code: None,
            restart_count: 0,
        };

        let mut map = self.processes.lock().await;
        let prev_restarts = map.get(id).map(|p| p.restart_count).unwrap_or(0);
        map.insert(
            id.to_string(),
            ManagedProcess {
                command_display: shell_cmd.to_string(),
                child: Some(child),
                pid,
                started_at: Some(now),
                last_exit_code: None,
                restart_count: prev_restarts,
                logs,
            },
        );
        Ok(info)
    }

    pub async fn stop(&self, id: &str) -> Result<()> {
        let mut map = self.processes.lock().await;
        if let Some(proc) = map.get_mut(id) {
            if let Some(mut child) = proc.child.take() {
                if let Some(pid) = proc.pid {
                    #[cfg(unix)]
                    unsafe {
                        libc::kill(-(pid as i32), libc::SIGTERM);
                    }
                    let exited =
                        tokio::time::timeout(std::time::Duration::from_millis(800), child.wait())
                            .await;
                    match exited {
                        Ok(Ok(status)) => {
                            proc.last_exit_code = status.code();
                        }
                        _ => {
                            #[cfg(unix)]
                            unsafe {
                                libc::kill(-(pid as i32), libc::SIGKILL);
                            }
                            let _ = child.kill().await;
                            if let Ok(status) = child.wait().await {
                                proc.last_exit_code = status.code();
                            }
                        }
                    }
                } else {
                    let _ = child.kill().await;
                    if let Ok(status) = child.wait().await {
                        proc.last_exit_code = status.code();
                    }
                }
            }
            proc.pid = None;
        }
        Ok(())
    }

    pub async fn status(&self, id: &str) -> ProcessInfo {
        let mut map = self.processes.lock().await;
        if let Some(proc) = map.get_mut(id) {
            refresh_state(proc);
            ProcessInfo {
                id: id.to_string(),
                running: proc.child.is_some(),
                pid: proc.pid,
                command: proc.command_display.clone(),
                started_at: proc.started_at,
                last_exit_code: proc.last_exit_code,
                restart_count: proc.restart_count,
            }
        } else {
            ProcessInfo {
                id: id.to_string(),
                running: false,
                pid: None,
                command: String::new(),
                started_at: None,
                last_exit_code: None,
                restart_count: 0,
            }
        }
    }

    pub async fn list(&self) -> Vec<ProcessInfo> {
        let mut map = self.processes.lock().await;
        let mut out = Vec::with_capacity(map.len());
        for (id, proc) in map.iter_mut() {
            refresh_state(proc);
            out.push(ProcessInfo {
                id: id.clone(),
                running: proc.child.is_some(),
                pid: proc.pid,
                command: proc.command_display.clone(),
                started_at: proc.started_at,
                last_exit_code: proc.last_exit_code,
                restart_count: proc.restart_count,
            });
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub async fn logs(&self, id: &str) -> Vec<String> {
        let logs_arc = {
            let map = self.processes.lock().await;
            map.get(id).map(|p| p.logs.clone())
        };
        if let Some(arc) = logs_arc {
            arc.lock().await.iter().cloned().collect()
        } else {
            Vec::new()
        }
    }
}

fn sanitize_log_id(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

fn refresh_state(proc: &mut ManagedProcess) {
    if let Some(child) = proc.child.as_mut() {
        if let Ok(Some(status)) = child.try_wait() {
            proc.last_exit_code = status.code();
            proc.child = None;
            proc.pid = None;
        }
    }
}

async fn push_log(logs: &Arc<Mutex<VecDeque<String>>>, log_file: Option<&PathBuf>, line: String) {
    let stamped = format!("{} {}", Utc::now().format("%H:%M:%S"), line);
    {
        let mut guard = logs.lock().await;
        if guard.len() >= MAX_LOG_LINES {
            guard.pop_front();
        }
        guard.push_back(stamped.clone());
    }
    if let Some(path) = log_file {
        if let Ok(meta) = fs::metadata(path) {
            if meta.len() > MAX_LOG_FILE_BYTES {
                let rotated = path.with_extension("log.1");
                let _ = fs::rename(path, rotated);
            }
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{stamped}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn process_group_stop_cleans_up_child_tree() {
        let sup = ProcessSupervisor::new();
        let info = sup
            .spawn_shell("test-tree", "sleep 30 & wait", vec![])
            .await
            .expect("spawn failed");
        assert!(info.running);
        assert!(info.pid.is_some());

        sup.stop("test-tree").await.expect("stop failed");
        let after = sup.status("test-tree").await;
        assert!(!after.running);
        assert!(after.pid.is_none());
    }
}
