//! Native local PTY session manager for macOS & Linux Desktop (`T3a`).
//! Spawns the user's real local interactive login shell (e.g. `zsh` with `~/.zshrc` and Starship)
//! directly via POSIX `openpty` + `setsid`/`TIOCSCTTY` using existing `libc` — zero extra crates.

use std::path::Path;

/// One discovered local interactive shell profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalShellProfile {
  pub name: String,
  pub path: String,
  pub args: Vec<String>,
}

/// Parameters for launching one local PTY session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPtySpawnRequest {
  pub shell_path: Option<String>,
  pub cwd: Option<String>,
  pub cols: u16,
  pub rows: u16,
}

/// Asynchronous event streamed from a running local PTY process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalPtyEvent {
  Output(String),
  Exited(Option<i32>),
}

/// Whether this build target supports in-process local PTY spawning (macOS / Linux Desktop).
pub const fn is_local_pty_supported() -> bool {
  cfg!(all(
    feature = "desktop",
    unix,
    not(target_os = "ios"),
    not(target_os = "android")
  ))
}

/// Resolve the default starting directory for new local terminal tabs (`$HOME` fallback to cwd / `/`).
pub fn default_local_cwd() -> String {
  if let Some(home) = std::env::var_os("HOME") {
    let s = home.to_string_lossy().trim().to_string();
    if !s.is_empty() && Path::new(&s).is_dir() {
      return s;
    }
  }
  if let Ok(cur) = std::env::current_dir() {
    return cur.to_string_lossy().to_string();
  }
  "/".to_string()
}

/// Build interactive login arguments for a Unix shell executable so `~/.zprofile`, `~/.zshrc`,
/// Homebrew PATH, and Starship initialize identically to native macOS/Linux terminals.
pub fn shell_args_for_path(path: &str) -> Vec<String> {
  let name = Path::new(path)
    .file_name()
    .and_then(|n| n.to_str())
    .unwrap_or("sh")
    .to_ascii_lowercase();
  match name.as_str() {
    "zsh" | "bash" | "fish" => vec!["-l".to_string(), "-i".to_string()],
    _ => vec!["-i".to_string()],
  }
}

/// Incrementally decode UTF-8 bytes from a PTY stream, preserving incomplete trailing
/// multi-byte sequences in `pending` across `read()` boundaries without data loss.
pub fn decode_utf8_stream_chunk(pending: &mut Vec<u8>, chunk: &[u8]) -> String {
  pending.extend_from_slice(chunk);
  let mut out = String::new();
  loop {
    match std::str::from_utf8(pending) {
      Ok(valid) => {
        out.push_str(valid);
        pending.clear();
        break;
      }
      Err(err) => {
        let valid_len = err.valid_up_to();
        if valid_len > 0
          && let Ok(prefix) = std::str::from_utf8(&pending[..valid_len])
        {
          out.push_str(prefix);
        }
        match err.error_len() {
          Some(bad_len) => {
            out.push('\u{FFFD}');
            let drop_len = (valid_len + bad_len).min(pending.len());
            pending.drain(..drop_len);
          }
          None => {
            if valid_len > 0 {
              pending.drain(..valid_len);
            }
            break;
          }
        }
      }
    }
  }
  out
}

#[cfg(all(
  feature = "desktop",
  unix,
  not(target_os = "ios"),
  not(target_os = "android")
))]
mod unix_pty {
  use std::fs::File;
  use std::io::{self, Read, Write};
  use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
  use std::os::unix::fs::PermissionsExt;
  use std::os::unix::process::CommandExt;
  use std::path::Path;
  use std::process::{Command, Stdio};
  use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
  use std::sync::{Arc, Mutex};

  use tokio::sync::mpsc;

  use super::{
    LocalPtyEvent, LocalPtySpawnRequest, LocalShellProfile, decode_utf8_stream_chunk,
    default_local_cwd, shell_args_for_path,
  };

  fn is_executable_file(path: &str) -> bool {
    let p = Path::new(path);
    if !p.is_file() {
      return false;
    }
    std::fs::metadata(p)
      .map(|m| (m.permissions().mode() & 0o111) != 0)
      .unwrap_or(false)
  }

  /// Discover installed local interactive shells with `$SHELL` prioritized first.
  pub fn detect_local_shells() -> Vec<LocalShellProfile> {
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(env_shell) = std::env::var("SHELL") {
      let trimmed = env_shell.trim();
      if !trimmed.is_empty() {
        candidates.push(trimmed.to_string());
      }
    }
    for path in [
      "/bin/zsh",
      "/opt/homebrew/bin/zsh",
      "/usr/local/bin/zsh",
      "/usr/bin/zsh",
      "/bin/bash",
      "/opt/homebrew/bin/bash",
      "/usr/bin/bash",
      "/opt/homebrew/bin/fish",
      "/usr/local/bin/fish",
      "/usr/bin/fish",
      "/bin/sh",
    ] {
      candidates.push(path.to_string());
    }

    let mut out: Vec<LocalShellProfile> = Vec::new();
    for path in candidates {
      if !is_executable_file(&path) {
        continue;
      }
      let name = Path::new(&path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("shell")
        .to_string();
      if out.iter().any(|existing| existing.path == path) {
        continue;
      }
      out.push(LocalShellProfile {
        name,
        args: shell_args_for_path(&path),
        path,
      });
    }
    out
  }

  struct LocalPtyInner {
    master: Mutex<Option<File>>,
    child_pid: AtomicI32,
    closed: AtomicBool,
    shell_name: String,
    cwd: String,
  }

  impl LocalPtyInner {
    fn terminate(&self) {
      if self.closed.swap(true, Ordering::SeqCst) {
        return;
      }
      if let Ok(mut guard) = self.master.lock() {
        let _ = guard.take();
      }
      let pid = self.child_pid.load(Ordering::SeqCst);
      if pid > 0 {
        // Signal the child's session process group cleanly (SIGHUP -> SIGTERM).
        unsafe {
          let _ = libc::kill(-pid, libc::SIGHUP);
          let _ = libc::kill(-pid, libc::SIGTERM);
        }
      }
    }
  }

  impl Drop for LocalPtyInner {
    fn drop(&mut self) {
      self.terminate();
    }
  }

  /// Cloneable handle to a live native local PTY shell session.
  #[derive(Clone)]
  pub struct LocalPtyHandle {
    inner: Arc<LocalPtyInner>,
  }

  impl LocalPtyHandle {
    pub fn shell_name(&self) -> &str {
      &self.inner.shell_name
    }

    pub fn cwd(&self) -> &str {
      &self.inner.cwd
    }

    /// Write raw keystrokes or pasted UTF-8 bytes into the local PTY master fd.
    pub fn write_bytes(&self, data: &[u8]) -> Result<(), String> {
      let mut guard = self
        .inner
        .master
        .lock()
        .map_err(|_| "Local PTY writer lock poisoned".to_string())?;
      let Some(file) = guard.as_mut() else {
        return Err("Local PTY is already closed".to_string());
      };
      file
        .write_all(data)
        .map_err(|err| format!("Local PTY write failed: {err}"))?;
      let _ = file.flush();
      Ok(())
    }

    /// Synchronize the PTY kernel window dimensions (`TIOCSWINSZ`) and deliver `SIGWINCH`.
    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
      let guard = self
        .inner
        .master
        .lock()
        .map_err(|_| "Local PTY resize lock poisoned".to_string())?;
      let Some(file) = guard.as_ref() else {
        return Ok(());
      };
      let ws = libc::winsize {
        ws_row: rows.clamp(6, 200),
        ws_col: cols.clamp(20, 400),
        ws_xpixel: 0,
        ws_ypixel: 0,
      };
      let rc = unsafe { libc::ioctl(file.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
      if rc == -1 {
        return Err(format!(
          "Local PTY resize failed: {}",
          io::Error::last_os_error()
        ));
      }
      Ok(())
    }

    /// Close the PTY master fd and send `SIGHUP`/`SIGTERM` to the shell process group.
    pub fn close(&self) {
      self.inner.terminate();
    }
  }

  /// Spawn a real local interactive PTY shell and return its handle + async event receiver.
  pub fn spawn_local_pty(
    req: LocalPtySpawnRequest,
  ) -> Result<(LocalPtyHandle, mpsc::UnboundedReceiver<LocalPtyEvent>), String> {
    let shells = detect_local_shells();
    let shell = match req.shell_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
      Some(explicit) => {
        if let Some(found) = shells.iter().find(|s| s.path == explicit) {
          found.clone()
        } else if is_executable_file(explicit) {
          let name = Path::new(explicit)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("shell")
            .to_string();
          LocalShellProfile {
            name,
            args: shell_args_for_path(explicit),
            path: explicit.to_string(),
          }
        } else {
          return Err(format!("Selected local shell is not executable: {explicit}"));
        }
      }
      None => shells
        .into_iter()
        .next()
        .ok_or_else(|| "No local interactive shell found on this system".to_string())?,
    };

    let cwd = req
      .cwd
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string)
      .unwrap_or_else(default_local_cwd);
    if !Path::new(&cwd).is_dir() {
      return Err(format!("Working directory does not exist: {cwd}"));
    }

    let ws = libc::winsize {
      ws_row: req.rows.clamp(6, 200),
      ws_col: req.cols.clamp(20, 400),
      ws_xpixel: 0,
      ws_ypixel: 0,
    };

    let mut master_raw: libc::c_int = -1;
    let mut slave_raw: libc::c_int = -1;
    let rc = unsafe {
      libc::openpty(
        &mut master_raw,
        &mut slave_raw,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        &ws as *const libc::winsize as *mut libc::winsize,
      )
    };
    if rc != 0 || master_raw < 0 || slave_raw < 0 {
      return Err(format!("openpty failed: {}", io::Error::last_os_error()));
    }

    // Wrap immediately in OwnedFd so any error below closes both descriptors cleanly.
    let master_fd = unsafe { OwnedFd::from_raw_fd(master_raw) };
    let slave_fd = unsafe { OwnedFd::from_raw_fd(slave_raw) };

    // Prevent the child shell from inheriting the PTY master descriptor.
    let _ = unsafe { libc::fcntl(master_fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };

    let slave_in = slave_fd
      .try_clone()
      .map_err(|err| format!("Failed to duplicate PTY slave stdin: {err}"))?;
    let slave_out = slave_fd
      .try_clone()
      .map_err(|err| format!("Failed to duplicate PTY slave stdout: {err}"))?;
    let slave_err = slave_fd;

    let mut cmd = Command::new(&shell.path);
    cmd
      .args(&shell.args)
      .current_dir(&cwd)
      .stdin(Stdio::from(slave_in))
      .stdout(Stdio::from(slave_out))
      .stderr(Stdio::from(slave_err))
      .env("TERM", "xterm-256color")
      .env("COLORTERM", "truecolor")
      .env("TERM_PROGRAM", "DSH Desktop");

    let has_lang = std::env::var("LANG")
      .map(|v| !v.trim().is_empty())
      .unwrap_or(false);
    if !has_lang {
      cmd.env("LANG", "en_US.UTF-8");
    }

    // Create a new session and acquire the slave PTY as controlling terminal so
    // interactive job control (Ctrl+C, Zsh ZLE, Starship, vim) works natively.
    unsafe {
      cmd.pre_exec(|| {
        if libc::setsid() == -1 {
          return Err(io::Error::last_os_error());
        }
        if libc::ioctl(0, libc::TIOCSCTTY.into(), 0) == -1 {
          return Err(io::Error::last_os_error());
        }
        Ok(())
      });
    }

    let mut child = cmd
      .spawn()
      .map_err(|err| format!("Failed to spawn local shell {}: {err}", shell.path))?;
    let pid = i32::try_from(child.id()).unwrap_or(0);

    let reader_fd = master_fd
      .try_clone()
      .map_err(|err| format!("Failed to duplicate PTY master reader: {err}"))?;
    let master_writer = File::from(master_fd);
    let mut master_reader = File::from(reader_fd);

    let inner = Arc::new(LocalPtyInner {
      master: Mutex::new(Some(master_writer)),
      child_pid: AtomicI32::new(pid),
      closed: AtomicBool::new(false),
      shell_name: shell.name,
      cwd,
    });

    let (tx, rx) = mpsc::unbounded_channel();
    let inner_reader = Arc::clone(&inner);
    let _ = std::thread::Builder::new()
      .name(format!("dsh-local-pty-{pid}"))
      .spawn(move || {
        let mut buf = [0u8; 4096];
        let mut pending_utf8: Vec<u8> = Vec::with_capacity(8);
        loop {
          match master_reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
              let text = decode_utf8_stream_chunk(&mut pending_utf8, &buf[..n]);
              if !text.is_empty() && tx.send(LocalPtyEvent::Output(text)).is_err() {
                inner_reader.terminate();
                break;
              }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
          }
        }
        if !pending_utf8.is_empty() {
          let lossy = String::from_utf8_lossy(&pending_utf8).into_owned();
          let _ = tx.send(LocalPtyEvent::Output(lossy));
        }

        // Reap child process cleanly to prevent zombies.
        let exit_code = match child.wait() {
          Ok(status) => status.code(),
          Err(_) => None,
        };
        inner_reader.child_pid.store(0, Ordering::SeqCst);
        let _ = tx.send(LocalPtyEvent::Exited(exit_code));
      });

    Ok((LocalPtyHandle { inner }, rx))
  }
}

#[cfg(not(all(
  feature = "desktop",
  unix,
  not(target_os = "ios"),
  not(target_os = "android")
)))]
mod unix_pty {
  use tokio::sync::mpsc;

  use super::{LocalPtyEvent, LocalPtySpawnRequest, LocalShellProfile};

  pub fn detect_local_shells() -> Vec<LocalShellProfile> {
    Vec::new()
  }

  #[derive(Clone)]
  pub struct LocalPtyHandle;

  impl LocalPtyHandle {
    pub fn shell_name(&self) -> &str {
      ""
    }

    pub fn cwd(&self) -> &str {
      ""
    }

    pub fn write_bytes(&self, _data: &[u8]) -> Result<(), String> {
      Err("Local PTY is only supported on Desktop targets".to_string())
    }

    pub fn resize(&self, _cols: u16, _rows: u16) -> Result<(), String> {
      Ok(())
    }

    pub fn close(&self) {}
  }

  pub fn spawn_local_pty(
    _req: LocalPtySpawnRequest,
  ) -> Result<(LocalPtyHandle, mpsc::UnboundedReceiver<LocalPtyEvent>), String> {
    Err("Local PTY is only supported on Desktop targets".to_string())
  }
}

pub use unix_pty::{LocalPtyHandle, detect_local_shells, spawn_local_pty};

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn decodes_utf8_across_arbitrary_byte_boundaries() {
    let sample = "🦀 Starship 中文 ❯ ";
    let bytes = sample.as_bytes();
    let mut pending = Vec::new();
    let mut reconstructed = String::new();
    for chunk in bytes.chunks(2) {
      reconstructed.push_str(&decode_utf8_stream_chunk(&mut pending, chunk));
    }
    assert!(pending.is_empty());
    assert_eq!(reconstructed, sample);
  }

  #[test]
  fn resolves_login_interactive_shell_args() {
    assert_eq!(shell_args_for_path("/bin/zsh"), vec!["-l", "-i"]);
    assert_eq!(shell_args_for_path("/opt/homebrew/bin/fish"), vec!["-l", "-i"]);
    assert_eq!(shell_args_for_path("/bin/sh"), vec!["-i"]);
  }

  #[cfg(all(
    feature = "desktop",
    unix,
    not(target_os = "ios"),
    not(target_os = "android")
  ))]
  #[tokio::test]
  async fn spawns_real_local_pty_echos_resizes_and_exits_cleanly() {
    use std::time::Duration;

    let shells = detect_local_shells();
    assert!(!shells.is_empty(), "expected at least one local shell");

    let (handle, mut rx) = spawn_local_pty(LocalPtySpawnRequest {
      shell_path: Some("/bin/sh".to_string()),
      cwd: Some("/tmp".to_string()),
      cols: 80,
      rows: 24,
    })
    .expect("spawn /bin/sh local PTY");

    handle.resize(120, 36).expect("resize local PTY");
    handle
      .write_bytes(b"echo DSH_LOCAL_PTY_OK; exit 0\r")
      .expect("write command to local PTY");

    let mut collected = String::new();
    let mut exited = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
      match tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
        Ok(Some(LocalPtyEvent::Output(chunk))) => collected.push_str(&chunk),
        Ok(Some(LocalPtyEvent::Exited(code))) => {
          exited = Some(code);
          break;
        }
        Ok(None) => break,
        Err(_) => {}
      }
    }

    assert!(
      collected.contains("DSH_LOCAL_PTY_OK"),
      "expected echo marker in PTY output, got: {collected:?}"
    );
    assert_eq!(exited, Some(Some(0)));
  }
}
