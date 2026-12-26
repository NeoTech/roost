//! `roost run <name>`: what roost types into a pane. It checks the session, writes down its
//! process, and then becomes the program of the session.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::agent::{resume, START_LINE};
use crate::config::Session;
use crate::coor;
use crate::env::{self, Env};
use crate::procs::read_one;
use crate::round::{check, held, Round};
use crate::state::Mark;
use crate::util::{clock, now, quote, say};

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
    // A round has asked just before; by hand nobody has.
    let asked = round.state.time(&s.name, Mark::Asked).is_some_and(|t| now().saturating_sub(t) < 120);
    round.state.clear(&s.name, Mark::Asked);
    if let Some(h) = (!asked).then(|| held(s)).flatten() {
        return format!("{}: {}", h.what, h.why);
    }
    let plan = match Plan::new(round, s) {
        Ok(p) => p,
        Err(e) => return e,
    };
    // Programs stop with an error when their folder for temporary files is not there.
    if let Some(e) = s.temp.as_deref().and_then(|t| env::make_temp(t).err()) {
        return e;
    }
    if let Some(t) = s.env.get("TMPDIR") {
        if let Err(e) = std::fs::create_dir_all(t) {
            return format!("cannot make {t}: {e}");
        }
    }
    // By hand, too, the load check is off for the start. The next round turns it on again, so
    // there has to be one. (Before a start by a round it is off already.)
    let rounds = round.state.get_common("last").and_then(|t| t.parse::<u64>().ok()).is_some_and(|t| now().saturating_sub(t) < 600);
    let load_check = s.home.as_ref().filter(|_| !s.load_check);
    if let Some(home) = load_check.filter(|_| rounds) {
        if let Err(e) = coor::load_check_off(home) {
            return e;
        }
    }
    let Some(me) = read_one(std::process::id()) else { return "cannot read /proc".into() };
    // The number and the start time stay the same when this process becomes the program.
    round.state.set(&s.name, Mark::Pid, &format!("{} {}", me.pid, me.started));
    let how = plan.how;
    say(&format!("{START_LINE}{}, {}{}{how}", s.name, clock(now()), if how.is_empty() { "" } else { ", " }));
    let Some((program, args)) = plan.words.split_first() else { return "the command is empty".into() };
    let mut c = Command::new(program);
    c.args(args).envs(&plan.env.all);
    let e = c.exec();
    round.state.clear(&s.name, Mark::Pid);
    if let Some(home) = load_check {
        let _ = coor::load_check_back(home);
    }
    drop(lock);
    format!("{}: {e}", Path::new(program).display())
}

/// All that a start needs, also for `--dry-run`.
struct Plan {
    words: Vec<String>,
    env: Env,
    /// How the conversation goes on, in words.
    how: String,
}

impl Plan {
    fn new(round: &Round, s: &Session) -> Result<Plan, String> {
        let env = Env::of(s)?;
        let mut words = s.home.as_ref().filter(|_| s.wrap).map(|h| coor::wrap(s, h)).unwrap_or_default();
        words.extend(s.command.iter().cloned());
        let given = s.command.iter().any(|w| w == "--remote-control" || w.starts_with("--remote-control="));
        if s.remote_control && !given && env::no_remote_control(s, &env).is_none() {
            words.extend(["--remote-control".to_string(), s.name.clone()]);
        }
        let (more, how) = resume(s, round.state, round.home);
        words.extend(more);
        Ok(Plan { words, env, how })
    }
}

/// `roost run NAME --dry-run`: what a start would do, without the values of the `env_file`.
pub fn show(round: &Round, s: &Session) -> Result<(), String> {
    let plan = Plan::new(round, s)?;
    let words: Vec<String> = plan.words.iter().map(|w| quote(w)).collect();
    say(&format!("folder   {}", s.dir.display()));
    say(&format!("command  {}", words.join(" ")));
    for l in plan.env.lines() {
        say(&format!("env      {l}"));
    }
    check(s)?;
    held(s).map_or(Ok(()), |h| Err(format!("{}: {}", h.what, h.why)))
}
