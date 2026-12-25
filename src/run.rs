//! `roost run <name>`: what roost types into a pane. It checks the session, writes down its
//! process, and then becomes the program of the session.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::agent::{resume, START_LINE};
use crate::config::Session;
use crate::coor;
use crate::procs::read_one;
use crate::round::{check, Round};
use crate::state::Mark;
use crate::util::{clock, now, say};

/// In the place of the process: why there is none. The round that waits for the start reads it.
pub const REFUSED: &str = "refused: ";

/// Comes back only when the start failed, and says why.
pub fn become_session(round: &Round, s: &Session) -> String {
    let e = attempt(round, s);
    if round.look().pid(s).is_none() {
        round.state.set(&s.name, Mark::Pid, &format!("{REFUSED}{e}"));
    }
    e
}

fn attempt(round: &Round, s: &Session) -> String {
    // Two starts at the same time: the second one waits here and then sees the first one.
    let lock = match round.state.lock_file(&format!("start-{}.lock", s.name), Duration::from_secs(5)) {
        Ok(Some(lock)) => lock,
        Ok(None) => return "a different start of it is at work".into(),
        Err(e) => return e,
    };
    if let Some(pid) = round.look().pid(s) {
        return format!("{} runs already (process {pid})", s.name);
    }
    if let Err(e) = check(s).and_then(|()| std::env::set_current_dir(&s.dir).map_err(|e| format!("cannot go to {}: {e}", s.dir.display())))
    {
        return e;
    }
    // Programs stop with an error when their folder for temporary files is not there.
    if let Some(t) = s.env.get("TMPDIR") {
        if let Err(e) = std::fs::create_dir_all(t) {
            return format!("cannot make {t}: {e}");
        }
    }
    let mut words = s.home.as_ref().filter(|_| s.wrap).map(|h| coor::wrap(s, h)).unwrap_or_default();
    words.extend(s.command.iter().cloned());
    let (more, how) = resume(s, round.state, round.home);
    words.extend(more);
    let Some(me) = read_one(std::process::id()) else { return "cannot read /proc".into() };
    // The number and the start time stay the same when this process becomes the program.
    round.state.set(&s.name, Mark::Pid, &format!("{} {}", me.pid, me.started));
    say(&format!("{START_LINE}{}, {}{}{how}", s.name, clock(now()), if how.is_empty() { "" } else { ", " }));
    let Some((program, args)) = words.split_first() else { return "the command is empty".into() };
    let mut c = Command::new(program);
    c.args(args).envs(&s.env).env("ROOST_SESSION", &s.name);
    if let (Some(home), false) = (&s.home, s.wrap) {
        // Its own start script calls coor; this tells it the login.
        c.env("COOR_HOME", home);
    }
    let e = c.exec();
    round.state.clear(&s.name, Mark::Pid);
    drop(lock);
    format!("{}: {e}", Path::new(program).display())
}
