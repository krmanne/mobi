use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::FromRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::cli::LaunchConfig;
use crate::error::{MobiError, Result};

/// Pipe writer used by the detached GUI process to signal startup readiness or failure
/// back to the short-lived terminal launcher process.
pub struct StartupNotifier {
    file: Option<File>,
}

impl StartupNotifier {
    /// Wrap an inherited file descriptor (`>= 3`). Passing `None` or `< 3` is a no-op.
    /// Sets `FD_CLOEXEC` immediately so child processes spawned by WebKitGTK never inherit it.
    pub fn from_raw_fd_opt(fd: Option<i32>) -> Self {
        let file = fd.filter(|&raw| raw >= 3).map(|raw| unsafe {
            libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC);
            File::from_raw_fd(raw)
        });
        Self { file }
    }

    pub fn signal_ready(&mut self) {
        if let Some(mut f) = self.file.take() {
            let _ = f.write_all(b"OK\n");
            let _ = f.flush();
        }
    }

    pub fn signal_error(&mut self, msg: &str) {
        if let Some(mut f) = self.file.take() {
            let clean = msg.replace('\n', " ");
            let _ = f.write_all(format!("ERR:{clean}\n").as_bytes());
            let _ = f.flush();
        }
    }
}

impl Drop for StartupNotifier {
    fn drop(&mut self) {
        if let Some(mut f) = self.file.take() {
            let _ = f.write_all(b"ERR:application terminated during startup\n");
            let _ = f.flush();
        }
    }
}

/// Spawn `mobi` in a detached session (`setsid`), with stdin/stdout/stderr detached
/// from the terminal, wait only for startup readiness/error over an anonymous pipe,
/// and return immediately so the launching terminal prompt is freed.
pub fn spawn_detached_and_wait(launch: &LaunchConfig) -> Result<()> {
    let exe = std::env::current_exe().map_err(|source| MobiError::Io {
        path: launch.pdf_path.clone(),
        source,
    })?;
    spawn_executable_detached(&exe, launch)
}

pub fn spawn_executable_detached(exe: &Path, launch: &LaunchConfig) -> Result<()> {
    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(MobiError::Startup(format!(
            "failed to create startup pipe: {}",
            std::io::Error::last_os_error()
        )));
    }
    let read_fd = fds[0];
    let write_fd = fds[1];

    // Keep read_fd private to the launcher and pass write_fd across exec.
    unsafe {
        libc::fcntl(read_fd, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(write_fd, libc::F_SETFD, 0);
    }

    let mut reader = BufReader::new(unsafe { File::from_raw_fd(read_fd) });

    let mut cmd = Command::new(exe);
    cmd.arg("--detached")
        .arg("--startup-fd")
        .arg(write_fd.to_string());
    if let Some(page) = launch.initial_page {
        cmd.arg("--page").arg((page + 1).to_string());
    }
    cmd.arg(&launch.pdf_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    // Create a new session in the child before exec so it has no controlling terminal
    // and survives SIGHUP when the launching shell/terminal exits.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let spawn_res = cmd.spawn();
    // Always close parent's write end immediately so EOF triggers if child exits.
    drop(unsafe { File::from_raw_fd(write_fd) });

    let mut child = match spawn_res {
        Ok(c) => c,
        Err(err) => {
            return Err(MobiError::Startup(format!(
                "failed to launch detached mobi process: {err}"
            )));
        }
    };

    let mut status_buf = String::new();
    let _ = reader.read_line(&mut status_buf);

    if status_buf.starts_with("OK") {
        // Intentionally do not wait on `child`: launcher exits immediately and PID 1 /
        // systemd user manager adopts and reaps the detached desktop application.
        return Ok(());
    }

    let _ = child.wait();
    if let Some(err_msg) = status_buf.strip_prefix("ERR:") {
        let trimmed = err_msg.trim();
        if !trimmed.is_empty() {
            return Err(MobiError::Startup(trimmed.to_string()));
        }
    }

    Err(MobiError::Startup(
        "desktop application exited unexpectedly during startup".into(),
    ))
}
