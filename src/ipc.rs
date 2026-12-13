//! Control socket: one line in, one line out.
//!   set <path>       print a new wallpaper, in the current mode (the current one: nothing)
//!   toggle | ascii | normal
//!   accent #rrggbb   color of the nozzle
//!   redraw           print the current one again
//!   status

use anyhow::{bail, Context, Result};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

pub fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    dir.join(format!("glyphcast-{display}.sock"))
}

/// Sends one command to the running daemon and returns its answer.
pub fn send(cmd: &str) -> Result<String> {
    let path = socket_path();
    let mut s = UnixStream::connect(&path).with_context(|| format!("glyphcast is not running ({})", path.display()))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    writeln!(s, "{cmd}")?;
    let mut answer = String::new();
    BufReader::new(s).read_line(&mut answer)?;
    let answer = answer.trim_end().to_string();
    if let Some(e) = answer.strip_prefix("error: ") {
        bail!("{e}");
    }
    Ok(answer)
}

/// Binds the socket; fails if another daemon answers on it.
pub fn listen() -> Result<UnixListener> {
    let path = socket_path();
    if UnixStream::connect(&path).is_ok() {
        bail!("glyphcast is already running ({})", path.display());
    }
    let _ = std::fs::remove_file(&path);
    UnixListener::bind(&path).with_context(|| format!("cannot bind {}", path.display()))
}

/// Serves each connection on its own thread: `handle` gets the command line and returns
/// the answer.
pub fn serve(listener: UnixListener, handle: impl Fn(String) -> String + Send + Sync + 'static) {
    let handle = std::sync::Arc::new(handle);
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let handle = handle.clone();
            std::thread::spawn(move || {
                let mut line = String::new();
                let mut r = BufReader::new(&conn);
                if r.read_line(&mut line).is_ok() {
                    let answer = handle(line.trim().to_string());
                    let _ = writeln!(&conn, "{answer}");
                }
            });
        }
    });
}
