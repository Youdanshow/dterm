//! System clipboard access: OSC 52 through the host terminal, plus the
//! wl-clipboard / xclip / xsel helpers when they are installed.

#![cfg_attr(windows, allow(dead_code, unused_imports))]

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// How long a helper may take before it is given up on.
const HELPER_TIMEOUT: Duration = Duration::from_secs(2);

/// Feed `text` to a helper and wait until it has taken the selection (these
/// helpers fork a background process to keep serving it, then exit).
/// Returns false when the helper is missing, fails or times out.
fn pipe_to(cmd: &str, args: &[&str], text: &str) -> bool {
    let child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return false };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    let deadline = Instant::now() + HELPER_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Hand `text` to the installed clipboard helper, one selection at a time.
///
/// The helpers must not overlap: on compositors without a data-control
/// protocol (GNOME), wl-copy has to grab keyboard focus for an instant, and
/// two instances started together steal it from each other so that one of
/// the selections is silently left unchanged.
fn set_selections(text: &str) {
    #[cfg(windows)]
    {
        let _ = clipboard_win::set_clipboard_string(text);
        return;
    }
    #[cfg(not(windows))]
    if wayland() {
        pipe_to("wl-copy", &[], text);
        pipe_to("wl-copy", &["--primary"], text);
    } else if std::env::var_os("DISPLAY").is_some() {
        if pipe_to("xclip", &["-selection", "clipboard", "-in"], text) {
            pipe_to("xclip", &["-selection", "primary", "-in"], text);
        } else if pipe_to("xsel", &["-ib"], text) {
            pipe_to("xsel", &["-ip"], text);
        }
    }
}

/// Put `text` on the clipboard (and the primary selection).
pub fn copy(text: &str) {
    // OSC 52 works over SSH and without any helper, when the host allows it.
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = out.flush();

    // A single worker runs the helpers, so the UI never waits on them and
    // copies made in quick succession cannot race each other either.
    static WORKER: OnceLock<Sender<String>> = OnceLock::new();
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<String>();
        thread::spawn(move || {
            while let Ok(mut text) = rx.recv() {
                // Only the newest selection matters.
                while let Ok(newer) = rx.try_recv() {
                    text = newer;
                }
                set_selections(&text);
            }
        });
        tx
    });
    let _ = tx.send(text.to_string());
}

fn read_from(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Read the clipboard, or the primary selection when `primary` is set
/// (falling back to the clipboard if the primary selection is empty).
pub fn paste(primary: bool) -> Option<String> {
    // Windows has a single clipboard and no primary selection.
    #[cfg(windows)]
    {
        let _ = primary;
        return clipboard_win::get_clipboard_string().ok().filter(|s| !s.is_empty());
    }
    #[cfg(not(windows))]
    paste_unix(primary)
}

#[cfg(not(windows))]
fn paste_unix(primary: bool) -> Option<String> {
    let get = |primary: bool| {
        if wayland() {
            if primary {
                read_from("wl-paste", &["-n", "-p"])
            } else {
                read_from("wl-paste", &["-n"])
            }
        } else {
            let sel = if primary { "primary" } else { "clipboard" };
            read_from("xclip", &["-o", "-selection", sel])
                .or_else(|| read_from("xsel", &[if primary { "-op" } else { "-ob" }]))
        }
    };
    if primary {
        get(true).or_else(|| get(false))
    } else {
        get(false)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foobar"), "Zm9vYmFy");
    }
}
