//! System clipboard access: OSC 52 through the host terminal, plus the
//! wl-clipboard / xclip / xsel helpers when they are installed.

use std::io::Write;
use std::process::{Command, Stdio};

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
    // Reap in the background: some helpers linger to serve the selection.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    true
}

/// Put `text` on the clipboard (and the primary selection).
pub fn copy(text: &str) {
    // OSC 52 works over SSH and without any helper, when the host allows it.
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = out.flush();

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
