//! One Drift at a time, as `main.cpp` keeps it with a QLocalServer: a second
//! launch hands the running one its `drift://play/<id>` link (or an empty
//! line) and quits, and the running one shows its window and plays the link.
//! A Unix socket in the user's runtime folder, or a named pipe on Windows.

use std::io::{BufRead, BufReader, Write};

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{ListenerOptions, Name, Stream};

/// The Qt app's name: on Windows the same pipe, so a Drift of either kind finds the other.
fn base_name() -> String {
    let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
    format!("drift-{user}")
}

#[cfg(windows)]
fn name() -> std::io::Result<Name<'static>> {
    use interprocess::local_socket::{GenericNamespaced, ToNsName};
    base_name().to_ns_name::<GenericNamespaced>()
}

/// In the runtime folder, which only the user can enter, or the temporary one.
#[cfg(unix)]
fn path() -> std::path::PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, std::path::PathBuf::from);
    dir.join(format!("{}.sock", base_name()))
}

#[cfg(unix)]
fn name() -> std::io::Result<Name<'static>> {
    use interprocess::local_socket::{GenericFilePath, ToFsName};
    path().to_fs_name::<GenericFilePath>()
}

/// What claiming the name found.
pub enum Claim {
    /// This is the only Drift; the listener takes the next launches.
    First(interprocess::local_socket::Listener),
    /// Another Drift runs and has the link now.
    Handed,
}

/// Hands `link` to a running Drift, or becomes the one that runs.
pub fn claim(link: &str) -> std::io::Result<Claim> {
    if let Ok(mut running) = Stream::connect(name()?) {
        running.write_all(format!("{link}\n").as_bytes())?;
        return Ok(Claim::Handed);
    }
    // Left behind if Drift crashed.
    #[cfg(unix)]
    let _ = std::fs::remove_file(path());
    let listener = ListenerOptions::new().name(name()?).create_sync()?;
    Ok(Claim::First(listener))
}

/// Takes the next launches' lines on a thread of its own, calling `launched` with each.
pub fn serve(listener: interprocess::local_socket::Listener, launched: impl Fn(String) + Send + 'static) {
    let _ = std::thread::Builder::new().name("instance".into()).spawn(move || {
        for stream in listener.incoming().filter_map(Result::ok) {
            let mut line = String::new();
            let _ = BufReader::new(stream).take_line(&mut line);
            launched(line);
        }
    });
}

trait TakeLine {
    fn take_line(self, line: &mut String) -> std::io::Result<usize>;
}

impl<R: BufRead> TakeLine for R {
    /// One line, at most a few kilobytes: a link, from whoever connects.
    fn take_line(self, line: &mut String) -> std::io::Result<usize> {
        self.take(4096).read_line(line)
    }
}

/// Removes the socket file at exit.
pub fn release() {
    #[cfg(unix)]
    let _ = std::fs::remove_file(path());
}
