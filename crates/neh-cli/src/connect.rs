use anyhow::{Result, anyhow};
use std::io;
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
