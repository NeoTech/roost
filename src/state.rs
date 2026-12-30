//! What roost remembers between two rounds: small files in `~/.local/state/roost`.
//!
//! One fact is one file, so `off`, `on` and `restart` never wait for a round that runs.
//! In a dry run nothing is written: the facts are kept in memory, and the round goes on
//! as if they were written.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::util::{complain, now, say, stamp, write_private, write_whole};

/// A fact about one session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mark {
    /// Leave it alone. The text is the reason; `auto: ` when roost set it.
    Off,
    /// Somebody asked for a restart.
    Want,
    /// The times of its starts, one in each line.
    Starts,
    /// The time when a round saw first that it is gone.
    Down,
    /// `<pid of the tmux server> <pane>`
    Pane,
    /// The id of its last conversation.
    Conversation,
    /// `<pid> <start time of the process>` of the last start.
    Pid,
    /// It should run, also when its screen shows a normal end: roost itself ended it, or `on`.
    Expect,
    /// `<time> <for what>: <why>`: it cannot start yet, for example without its model server.
    Waits,
    /// The time when a round asked for all that the session needs, just before it starts it.
    Asked,
}

impl Mark {
    fn file(self) -> &'static str {
        match self {
            Mark::Off => "off",
            Mark::Want => "want",
            Mark::Starts => "starts",
            Mark::Down => "down",
            Mark::Pane => "pane",
            Mark::Conversation => "conversation",
            Mark::Pid => "pid",
            Mark::Expect => "expect",
            Mark::Waits => "waits",
            Mark::Asked => "asked",
        }
    }
}

pub struct State {
    pub dir: PathBuf,
    pub dry: bool,
    memory: RefCell<HashMap<PathBuf, Option<String>>>,
}

/// The lock of a round. Rust opens files so that no child gets them: a tmux server that
/// a round starts does not keep the lock.
pub struct Lock(#[allow(dead_code)] File);

const LOG_LIMIT: u64 = 1_000_000;

impl State {
    pub fn new(dir: PathBuf, dry: bool) -> State {
        State { dir, dry, memory: RefCell::default() }
    }

    fn at(&self, session: &str, mark: Mark) -> PathBuf {
        self.dir.join("sessions").join(session).join(mark.file())
    }

    pub fn get(&self, session: &str, mark: Mark) -> Option<String> {
        self.read(&self.at(session, mark))
    }

    pub fn has(&self, session: &str, mark: Mark) -> bool {
        self.get(session, mark).is_some()
    }

    pub fn set(&self, session: &str, mark: Mark, text: &str) {
        self.write(&self.at(session, mark), text);
    }

    pub fn clear(&self, session: &str, mark: Mark) {
        self.remove(&self.at(session, mark));
    }

    /// Facts that belong to no session: `last`, `all-off`, `layout.toml`, `warn-…`.
    pub fn get_common(&self, name: &str) -> Option<String> {
        self.read(&self.dir.join(name))
    }

    pub fn set_common(&self, name: &str, text: &str) {
        self.write(&self.dir.join(name), text);
    }

    /// A common fact in a file that only its owner may read, also when it was there before.
    pub fn set_private(&self, name: &str, text: &str) {
        let path = self.dir.join(name);
        if self.dry {
            return self.write(&path, text);
        }
        let made = std::fs::create_dir_all(&self.dir).map_err(|e| format!("cannot make {}: {e}", self.dir.display()));
        match made.and_then(|()| write_private(&path, &format!("{text}\n"))) {
            Ok(()) => {
                self.memory.borrow_mut().remove(&path);
            }
            Err(e) => complain(&e),
        }
    }

    pub fn clear_common(&self, name: &str) {
        self.remove(&self.dir.join(name));
    }

    fn read(&self, path: &Path) -> Option<String> {
        if let Some(kept) = self.memory.borrow().get(path) {
            return kept.clone();
        }
        std::fs::read_to_string(path).ok().map(|t| t.trim_end().to_string())
    }

    fn write(&self, path: &Path, text: &str) {
        if self.dry {
            self.memory.borrow_mut().insert(path.to_path_buf(), Some(text.to_string()));
            return;
        }
        if self.read(path).as_deref() == Some(text) {
            return;
        }
        let made = path.parent().map_or(Ok(()), std::fs::create_dir_all);
        let done = made
            .map_err(|e| format!("cannot make the folder of {}: {e}", path.display()))
            .and_then(|()| write_whole(path, &format!("{text}\n")));
        match done {
            Ok(()) => {
                self.memory.borrow_mut().remove(path);
            }
            Err(e) => {
                // Keep it for this round at least; without it a round could start a session again and again.
                complain(&e);
                self.memory.borrow_mut().insert(path.to_path_buf(), Some(text.to_string()));
            }
        }
    }

    fn remove(&self, path: &Path) {
        if self.dry {
            self.memory.borrow_mut().insert(path.to_path_buf(), None);
            return;
        }
        self.memory.borrow_mut().remove(path);
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => complain(&format!("cannot remove {}: {e}", path.display())),
            _ => {}
        }
    }

    /// The number with which a mark begins, for example the time of `Down`.
    pub fn time(&self, session: &str, mark: Mark) -> Option<u64> {
        self.get(session, mark)?.split_whitespace().next()?.parse().ok()
    }

    /// The starts of the last hour, oldest first.
    pub fn starts(&self, session: &str) -> Vec<u64> {
        let from = now().saturating_sub(3600);
        let text = self.get(session, Mark::Starts).unwrap_or_default();
        text.lines().filter_map(|l| l.trim().parse().ok()).filter(|t| *t > from).collect()
    }

    pub fn add_start(&self, session: &str) {
        let mut all = self.starts(session);
        all.push(now());
        self.set(session, Mark::Starts, &all.iter().map(u64::to_string).collect::<Vec<_>>().join("\n"));
    }

    /// Waits at most `wait` for the lock of the round. None: somebody else has it.
    pub fn lock(&self, wait: Duration) -> Result<Option<Lock>, String> {
        self.lock_file("lock", wait)
    }

    pub fn lock_file(&self, name: &str, wait: Duration) -> Result<Option<Lock>, String> {
        let path = self.dir.join(name);
        let bad = |e: std::io::Error| format!("cannot use the lock {}: {e}", path.display());
        std::fs::create_dir_all(&self.dir).map_err(bad)?;
        let file = File::options().create(true).truncate(false).write(true).open(&path).map_err(bad)?;
        let end = Instant::now() + wait;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(Lock(file))),
                Err(TryLockError::WouldBlock) if Instant::now() >= end => return Ok(None),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
                Err(TryLockError::Error(e)) => return Err(bad(e)),
            }
        }
    }

    /// Writes one line into the event log and on the screen.
    pub fn log(&self, text: &str) {
        let line = format!("{} {}{text}", stamp(now()), if self.dry { "[dry] " } else { "" });
        say(&line);
        if self.dry {
            return;
        }
        let path = self.dir.join("events.log");
        if path.metadata().is_ok_and(|m| m.len() > LOG_LIMIT) {
            let _ = std::fs::rename(&path, self.dir.join("events.log.1"));
        }
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&self.dir)?;
            File::options().create(true).append(true).open(&path)?.write_all(format!("{line}\n").as_bytes())
        };
        if let Err(e) = write() {
            complain(&format!("cannot write {}: {e}", path.display()));
        }
    }

    pub fn last_events(&self, n: usize) -> Vec<String> {
        let text = std::fs::read_to_string(self.dir.join("events.log")).unwrap_or_default();
        let lines: Vec<_> = text.lines().map(String::from).collect();
        lines.iter().skip(lines.len().saturating_sub(n)).cloned().collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_dry_run_writes_nothing_but_remembers() {
        let dir = std::env::temp_dir().join("roost-no-such-folder");
        let s = State::new(dir.clone(), true);
        assert!(!s.has("a", Mark::Down));
        s.set("a", Mark::Down, "5");
        s.add_start("a");
        assert_eq!((s.time("a", Mark::Down), s.starts("a").len()), (Some(5), 1));
        s.clear("a", Mark::Down);
        assert!(!s.has("a", Mark::Down));
        assert!(!dir.exists());
    }
}
