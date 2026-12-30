//! Small helpers: time, words of a command line, programs with a time limit.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// One line for the user on stdout. A closed stdout is no reason to stop.
pub fn say(text: &str) {
    let _ = std::io::stdout().write_all(format!("{text}\n").as_bytes());
}

/// One line for the user on stderr.
pub fn complain(text: &str) {
    let _ = std::io::stderr().write_all(format!("roost: {text}\n").as_bytes());
}

/// Seconds since 1970.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// `2026-01-31T12:00:00Z`
pub fn stamp(secs: u64) -> String {
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days to a date: the well-known `civil_from_days`, for dates after 1970.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

/// `12:00Z`
pub fn clock(secs: u64) -> String {
    format!("{:02}:{:02}Z", secs / 3600 % 24, secs / 60 % 60)
}

/// `45 s`, `12 min`, `3 h`, `2 days`
pub fn ago(secs: u64) -> String {
    match secs {
        0..=119 => format!("{secs} s"),
        120..=7199 => format!("{} min", secs / 60),
        7200..=172_799 => format!("{} h", secs / 3600),
        _ => format!("{} days", secs / 86_400),
    }
}

/// Splits a command line into words. Quotes and `\` work as in a shell; nothing else does.
pub fn split_words(text: &str) -> Result<Vec<String>, String> {
    let (mut words, mut word, mut open) = (Vec::new(), String::new(), false);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                open = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => return Err("a ' is not closed".into()),
                    }
                }
            }
            '"' => {
                open = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\' | '$' | '`')) => word.push(c),
                            Some(c) => word.extend(['\\', c]),
                            None => return Err("a \" is not closed".into()),
                        },
                        Some(c) => word.push(c),
                        None => return Err("a \" is not closed".into()),
                    }
                }
            }
            '\\' => {
                open = true;
                word.push(chars.next().ok_or("nothing stands after the last \\")?);
            }
            c if c.is_whitespace() => {
                if open {
                    words.push(std::mem::take(&mut word));
                    open = false;
                }
            }
            c => {
                open = true;
                word.push(c);
            }
        }
    }
    if open {
        words.push(word);
    }
    Ok(words)
}

/// One word for a shell command line, with quotes only when it needs them.
pub fn quote(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// The full path of a program, as a shell finds it. A name with a `/` counts from `dir`.
pub fn which(name: &str, dir: &Path) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let runs = |p: &Path| p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if name.contains('/') {
        return Some(dir.join(name)).filter(|p| runs(p));
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| runs(p))
}

pub struct Done {
    /// None: ended by a signal.
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

impl Done {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }

    /// The most useful line for a message.
    pub fn why(&self) -> String {
        let line = |t: &str| t.lines().rev().find(|l| !l.trim().is_empty()).map(|l| l.trim().to_string());
        line(&self.err).or_else(|| line(&self.out)).unwrap_or_else(|| match self.code {
            Some(c) => format!("exit code {c}"),
            None => "ended by a signal".into(),
        })
    }
}

/// Runs a program to its end, at most for `limit`. Then roost ends it (it is its own child).
/// Err: it could not start, or it took too long.
pub fn run(command: &mut Command, limit: Duration) -> Result<Done, String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    // Threads read the output, so that a full pipe does not stop the program. They are
    // not joined: a grandchild (a tmux server) may keep the pipe open for ever.
    let out = reader(child.stdout.take());
    let err = reader(child.stderr.take());
    let end = Instant::now() + limit;
    let mut nap = Duration::from_millis(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => std::thread::sleep(nap),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{name} gave no answer in {} s", limit.as_secs()));
            }
            Err(e) => return Err(format!("cannot wait for {name}: {e}")),
        }
        nap = (nap * 2).min(Duration::from_millis(50));
    };
    let text = |r: std::sync::mpsc::Receiver<Vec<u8>>| {
        let mut all = Vec::new();
        while let Ok(part) = r.recv_timeout(Duration::from_millis(500)) {
            all.extend(part);
        }
        String::from_utf8_lossy(&all).into_owned()
    };
    Ok(Done { code: status.code(), out: text(out), err: text(err) })
}

fn reader(pipe: Option<impl Read + Send + 'static>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (send, receive) = std::sync::mpsc::channel();
    if let Some(mut pipe) = pipe {
        std::thread::spawn(move || {
            let mut part = [0; 8192];
            while let Ok(n @ 1..) = pipe.read(&mut part) {
                if send.send(part.get(..n).unwrap_or_default().to_vec()).is_err() {
                    break;
                }
            }
        });
    }
    receive
}

/// Runs a command line of the settings with `sh -c`.
pub fn shell(line: &str, dir: Option<&Path>, env: &[(&str, &str)], limit: Duration) -> Result<Done, String> {
    let mut c = Command::new("sh");
    c.arg("-c").arg(line).envs(env.iter().copied());
    if let Some(dir) = dir {
        c.current_dir(dir);
    }
    run(&mut c, limit)
}

/// Writes a file so that a reader sees the old or the new text, never a half one.
pub fn write_whole(path: &Path, text: &str) -> Result<(), String> {
    replace(path, text, None)
}

/// The same for a file that only its owner may read.
pub fn write_private(path: &Path, text: &str) -> Result<(), String> {
    replace(path, text, Some(0o600))
}

fn replace(path: &Path, text: &str, mode: Option<u32>) -> Result<(), String> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let bad = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
    let mut new = path.as_os_str().to_owned();
    new.push(format!(".new{}", std::process::id()));
    let new = Path::new(&new);
    let mut open = std::fs::File::options();
    open.write(true).create(true).truncate(true).mode(mode.unwrap_or(0o666));
    let mut file = open.open(new).map_err(bad)?;
    // Before the text is in it: a file that was left there can have another mode.
    let wanted = mode.map(std::fs::Permissions::from_mode).or_else(|| std::fs::metadata(path).ok().map(|m| m.permissions()));
    if let Some(wanted) = wanted {
        file.set_permissions(wanted).map_err(bad)?;
    }
    file.write_all(text.as_bytes()).map_err(bad)?;
    std::fs::rename(new, path).map_err(|e| {
        let _ = std::fs::remove_file(new);
        bad(e)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(stamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(stamp(951_782_399), "2000-02-28T23:59:59Z");
        assert_eq!(stamp(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(stamp(1_798_761_599), "2026-12-31T23:59:59Z");
        assert_eq!(clock(1_798_761_599), "23:59Z");
    }

    #[test]
    fn words() {
        assert_eq!(split_words(r#"a 'b c' "d \"e" f\ g ''"#).unwrap(), ["a", "b c", "d \"e", "f g", ""]);
        assert!(split_words("a 'b").is_err());
        assert_eq!(quote("a b's"), r"'a b'\''s'");
        assert_eq!(split_words(&quote("a b's")).unwrap(), ["a b's"]);
    }

    #[test]
    fn a_program_that_hangs_is_ended() {
        let e = shell("sleep 5", None, &[], Duration::from_millis(100)).err().unwrap();
        assert!(e.contains("no answer"), "{e}");
        let d = shell("echo out; echo bad >&2; exit 3", None, &[], Duration::from_secs(5)).unwrap();
        assert_eq!((d.code, d.out.as_str(), d.why().as_str()), (Some(3), "out\n", "bad"));
    }
}
