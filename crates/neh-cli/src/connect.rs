use anyhow::{Result, anyhow};
use std::io::{self, BufRead, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub fn run() -> Result<()> {
    let sock = crate::config::socket_path()?;
    let stream = connect_or_spawn(&sock)?;

    let mut read_side = stream
        .try_clone()
        .map_err(|e| anyhow!("clone socket: {e}"))?;
    let pump = thread::spawn(move || {
        let mut stdout = io::stdout();
        let _ = io::copy(&mut read_side, &mut stdout);
        let _ = io::Write::flush(&mut stdout);
    });

    let mut write_side = stream;
    let mut stdin = io::stdin();
    let _ = io::copy(&mut stdin, &mut write_side);
    let _ = write_side.shutdown(Shutdown::Write);
    let _ = pump.join();
    Ok(())
}

/// Ask the running daemon to reindex a project. `Ok(None)` means no daemon answered, so
/// the caller may open the index itself.
pub fn request_reindex(project: &str) -> Result<Option<String>> {
    let sock = crate::config::socket_path()?;
    let stream = match UnixStream::connect(&sock) {
        Ok(s) => s,
        Err(_) => return Ok(None),
    };
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    stream.set_read_timeout(Some(Duration::from_secs(1800)))?;

    let mut writer = stream.try_clone().map_err(|e| anyhow!("clone socket: {e}"))?;
    let req = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "reindex",
        "params": {"project": project}
    });
    writeln!(writer, "{req}")?;
    writer.flush()?;

    let mut line = String::new();
    std::io::BufReader::new(stream).read_line(&mut line)?;
    if line.trim().is_empty() {
        return Ok(None);
    }
    let reply: serde_json::Value = serde_json::from_str(line.trim())?;
    if let Some(err) = reply.get("error") {
        let msg = err
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("reindex failed");
        return Err(anyhow!("daemon: {msg}"));
    }
    Ok(reply
        .get("result")
        .and_then(|r| r.get("report"))
        .and_then(|r| r.as_str())
        .map(str::to_string))
}

fn connect_or_spawn(sock: &Path) -> Result<UnixStream> {
    if let Ok(s) = UnixStream::connect(sock) {
        return Ok(s);
    }
    let exe = std::env::current_exe().map_err(|e| anyhow!("current_exe: {e}"))?;
    let _ = Command::new(exe)
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();

    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(s) = UnixStream::connect(sock) {
            return Ok(s);
        }
        if Instant::now() >= deadline {
            return Err(anyhow!("neha daemon did not come up at {sock:?}"));
        }
        thread::sleep(Duration::from_millis(200));
    }
}
