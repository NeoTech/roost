//! One round: look which sessions run, start those that are gone, restart those that
//! somebody asked for, and report problems of the machine.
//!
//! roost never ends a process. It types only into a pane where a shell waits, into a session
//! that this round has started, and the exit command into a session that has to restart.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::agent::{asks_to_leave, conversation, look, resume, said_goodbye, Finder, Look};
use crate::config::{Config, Kind, Session};
use crate::procs::{self, Table};
use crate::state::{Mark, State};
use crate::tmux::Tmux;
use crate::util::{ago, clock, complain, now, quote, run, shell, which};
use crate::{coor, env, layout, panes, server};

/// The time limit for the commands of the settings.
const COMMAND: Duration = Duration::from_secs(20);

/// How often a round tries to bring the panes back before it gives up.
const TRIES: u32 = 3;
/// The note on a pane that has its command line.
const TYPED: &str = "@roost-typed";

pub struct Round<'a> {
    pub config: &'a Config,
    pub state: &'a State,
    pub tmux: Tmux,
    pub home: &'a Path,
    /// What a pane has to run, without the name of the session: `/path/roost … run`.
    pub runner: String,
}

/// A session that this round has started and that is not at its prompt yet.
struct Begun<'a> {
    session: &'a Session,
    pane: String,
    /// For the wake text: when it had stopped.
    since: String,
    /// The begin of the message about it.
    story: String,
    at: Instant,
    pressed: Option<Instant>,
    asked: Option<(String, Instant)>,
}

/// First arguments with which a build program only looks: `buildq top` builds nothing.
const LOOKS: [&str; 7] = ["top", "status", "--status", "--help", "-h", "--version", "-V"];

/// Is this process a build? Only the first argument says that it is none: `cargo run -- --help`
/// is a build.
fn builds(programs: &[String], p: &procs::Proc) -> bool {
    programs.contains(&p.name) && !p.program().1.first().is_some_and(|a| LOOKS.contains(&a.as_str()))
}

/// Is something at work that a restart would end?
pub fn busy(s: &Session, config: &Config, table: &Table, pid: u32) -> Option<String> {
    let programs = &config.limits.build_programs;
    let below: Vec<u32> = table.below(pid).iter().skip(1).map(|p| p.pid).collect();
    let build = table.all.values().find(|p| {
        p.pid != pid && builds(programs, p) && (below.contains(&p.pid) || Table::cwd(p.pid).is_some_and(|d| d.starts_with(&s.dir)))
    });
    if let Some(p) = build {
        return Some(format!("{} (process {}) runs", p.name, p.pid));
    }
    let command = s.busy.as_ref()?;
    match shell(command, s.dir.is_dir().then_some(s.dir.as_path()), &[("ROOST_SESSION", &s.name)], COMMAND) {
        Ok(d) if d.ok() => Some("its busy command says so".into()),
        Ok(d) if matches!(d.code, None | Some(126 | 127)) => Some(format!("its busy command does not work: {}", d.why())),
        Ok(_) => None,
        // Not sure is busy: a wrong restart costs more than a late one.
        Err(e) => Some(format!("its busy command does not work: {e}")),
    }
}

/// Why a session has to wait. That is no failed start: nothing is wrong with the session itself.
pub struct Hold {
    /// `its model server`
    pub what: &'static str,
    pub why: String,
}

/// Asks for the things that a session needs and that come and go.
pub fn held(s: &Session) -> Option<Hold> {
    let hold = |what, why| Some(Hold { what, why });
    if s.repo.is_some() && !s.dir.is_dir() {
        return hold("its folder", format!("{} is not there. `roost setup {}` makes it", s.dir.display(), s.name));
    }
    if s.needs.is_none() && s.server.is_none() {
        return None;
    }
    // A fault in the settings is no reason to wait; the start reports it.
    let env = env::Env::of(s).ok()?;
    if let Some(command) = &s.needs {
        let all: Vec<(&str, &str)> = env.all.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        // Not what it wrote: that can hold an address or a key.
        let why = match shell(command, s.dir.is_dir().then_some(s.dir.as_path()), &all, COMMAND) {
            Ok(d) if d.ok() => None,
            Ok(d) => Some(d.code.map_or("it was ended by a signal".into(), |c| format!("it says no (exit code {c})"))),
            Err(_) => Some(format!("it did not run, or gave no answer in {} s", COMMAND.as_secs())),
        };
        if let Some(why) = why {
            return hold("its `needs` command", why);
        }
    }
    let question = server::question(s, &env).ok()??;
    server::ask(&question).err().and_then(|why| hold("its model server", why))
}

/// What is missing for a start of this session.
pub fn check(s: &Session) -> Result<(), String> {
    if !s.dir.is_dir() {
        let help = if s.repo.is_some() { format!("; `roost setup {}` makes it", s.name) } else { String::new() };
        return Err(format!("there is no folder {}{help}", s.dir.display()));
    }
    let env = env::Env::of(s)?;
    server::question(s, &env)?;
    s.temp.as_deref().map_or(Ok(()), env::temp_can_be)?;
    let first = s.command.first().map_or("", String::as_str);
    if which(first, &s.dir).is_none() {
        return Err(format!("there is no program `{first}`"));
    }
    if let Some(home) = s.home.as_ref() {
        // Not without coor: the owner wants its rules and its messages for this session.
        if which("coor", Path::new("/")).is_none() {
            return Err("it has a `home`, but coor is not installed".into());
        }
        if !coor::has_login(home) {
            return Err(format!("there is no login of coor in {}", home.display()));
        }
    }
    Ok(())
}

impl<'a> Round<'a> {
    pub fn look(&self) -> Finder<'a> {
        Finder { config: self.config, state: self.state, table: Table::read(), panes: self.tmux.panes(), server: self.tmux.server() }
    }

    fn dry(&self) -> bool {
        self.state.dry
    }

    /// Writes an event down and sends it with the command of the owner.
    pub fn tell(&self, text: &str) {
        self.state.log(text);
        let Some(command) = self.config.notify.as_ref().filter(|_| !self.dry()) else { return };
        let mut why = String::new();
        for i in 0..3 {
            if i > 0 {
                std::thread::sleep(self.config.type_pause);
            }
            match shell(command, None, &[("ROOST_TEXT", text)], COMMAND) {
                Ok(d) if d.ok() => return,
                Ok(d) => why = d.why(),
                Err(e) => why = e,
            }
        }
        self.state.log(&format!("this message was not sent: {why}"));
    }

    /// The same problem of the machine at most once in an hour.
    fn warn(&self, what: &str, text: &str) {
        let mark = format!("warn-{what}");
        let last: u64 = self.state.get_common(&mark).and_then(|t| t.parse().ok()).unwrap_or(0);
        if now().saturating_sub(last) >= 3600 {
            self.state.set_common(&mark, &now().to_string());
            self.tell(text);
        }
    }

    /// Writes down the conversation and the pane of each session that runs, and the windows.
    pub fn save(&self, f: &Finder) {
        for s in &self.config.sessions {
            let Some(pid) = f.pid(s) else { continue };
            if let Some(id) = conversation(s, self.home, &f.table, pid) {
                self.state.set(&s.name, Mark::Conversation, &id);
            }
            if let (Some(p), Some(server)) = (f.pane_of(pid), f.server) {
                self.state.set(&s.name, Mark::Pane, &format!("{server} {}", p.id));
            }
        }
        layout::save(self.config, f, &self.tmux);
    }

    /// After the tmux server is gone: makes the kept panes again, once.
    fn bring_back(&self) {
        let (config, state) = (self.config, self.state);
        let f = self.look();
        let mut saved = match panes::due(config, &f, &self.tmux) {
            None => return,
            Some(panes::Due::Aside) => {
                panes::set_aside(state, &self.tmux);
                return self.tell(&format!(
                    "a tmux session `{}` was there before roost could bring back the kept panes. I leave it as it is; the old picture is in {}",
                    self.tmux.session,
                    panes::ASIDE
                ));
            }
            Some(panes::Due::Back(saved)) => saved,
        };
        if self.dry() {
            for (window, what) in panes::lines(&saved) {
                state.log(&format!("would bring back the window `{window}`: {what}"));
            }
            return;
        }
        let done = panes::bring_back(config, &f, &self.tmux, self.home, &mut saved).and_then(|all| {
            let typed: Vec<_> = all.iter().filter_map(|b| self.type_back(b).err()).collect();
            typed.first().map_or(Ok(all.len()), |e| Err(e.clone()))
        });
        match done {
            Ok(n) => {
                if !saved.window.is_empty() {
                    state.log(&format!("brought back the windows, with {n} panes that are no sessions"));
                }
                panes::done(state, &self.tmux, saved);
                state.clear_common("restore-tries");
            }
            Err(e) => {
                let before = state.get_common("restore-tries").unwrap_or_default();
                let before = before.split_once(' ').filter(|(server, _)| *server == saved.server);
                let tries = before.and_then(|(_, n)| n.parse::<u32>().ok()).unwrap_or(0) + 1;
                if tries < TRIES {
                    state.set_common("restore-tries", &format!("{} {tries}", saved.server));
                    state.log(&format!("not all kept panes are back, I try again: {e}"));
                } else {
                    panes::set_aside(state, &self.tmux);
                    state.clear_common("restore-tries");
                    self.tell(&format!("I could not bring back all kept panes: {e}. The old picture is in {}", panes::ASIDE));
                }
            }
        }
    }

    /// Types the command line of a pane that was brought back.
    fn type_back(&self, b: &panes::Back) -> Result<(), String> {
        let allowed = &self.config.panes.restart;
        let Some(line) = panes::line(allowed, &b.kept) else { return Ok(()) };
        if self.tmux.note(&b.pane, TYPED).is_some() {
            return Ok(());
        }
        // Does its program run there? A round that was stopped here may have typed it.
        let runs = || {
            let pid = self.tmux.panes().iter().find(|p| p.id == b.pane).map(|p| p.pid);
            !b.kept.run.is_empty() && pid.is_some_and(|pid| panes::look(allowed, &Table::read(), pid).run == b.kept.run)
        };
        if !runs() {
            self.wait_for_shell(&b.pane)?;
            self.tmux.press(&b.pane, &["C-e", "C-u"])?;
            self.tmux.write(&b.pane, &line)?;
            self.tmux.press(&b.pane, &["Enter"])?;
        }
        self.tmux.set_note(&b.pane, TYPED, "1")?;
        // The next save has to see the program, not the shell before it.
        let end = Instant::now() + Duration::from_secs(3);
        while allowed.contains(&b.kept.run) && !runs() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    /// Turns load checks on again that a round before had no time to turn on.
    fn repair(&self) {
        if self.dry() {
            return;
        }
        for home in self.config.sessions.iter().filter(|s| !s.load_check).filter_map(|s| s.home.as_ref()) {
            if let Err(e) = coor::load_check_back(home) {
                self.state.log(&e);
            }
        }
    }

    pub fn tick(&self) {
        self.state.set_common("last", &now().to_string());
        self.repair();
        if let Some(command) = &self.config.pause_while {
            if shell(command, None, &[], COMMAND).is_ok_and(|d| d.ok()) {
                return;
            }
        }
        // `off all` means: start nothing. The picture stays until then.
        if self.state.get_common("all-off").is_none() {
            self.bring_back();
        }
        let f = self.look();
        self.save(&f);
        let mut begun = Vec::new();
        for s in &self.config.sessions {
            begun.extend(self.step(s));
        }
        self.settle(begun);
        self.machine();
    }

    /// Starts these sessions now: no waiting time, no limit, also after a normal end.
    pub fn up(&self, sessions: &[&'a Session]) -> bool {
        self.repair();
        // Before a session makes its pane in a new tmux session.
        self.bring_back();
        let f = self.look();
        self.save(&f);
        let mut begun = Vec::new();
        let mut good = true;
        for s in sessions {
            if let Some(pid) = self.look().pid(s) {
                self.state.log(&format!("{} runs already (process {pid})", s.name));
                continue;
            }
            if let Some(h) = self.waits(s) {
                complain(&format!("{} did not start: {}: {}", s.name, h.what, h.why));
                good = false;
                continue;
            }
            let since = self.state.time(&s.name, Mark::Down).unwrap_or_else(now);
            let b = self.start(s, since, format!("session {}", s.name));
            good &= b.is_some() || self.dry();
            begun.extend(b);
        }
        self.settle(begun) && good
    }

    /// Does it have to wait? The first round that sees it says so, the others only look again.
    fn waits(&self, s: &Session) -> Option<Hold> {
        let (state, name) = (self.state, s.name.as_str());
        let Some(h) = held(s) else {
            state.clear(name, Mark::Waits);
            return None;
        };
        let since = state.time(name, Mark::Waits);
        if since.is_none() {
            self.tell(&format!("session {name} waits for {}: {}. It starts by itself after that", h.what, h.why));
        }
        state.set(name, Mark::Waits, &format!("{} {}: {}", since.unwrap_or_else(now), h.what, h.why));
        Some(h)
    }

    fn step(&self, s: &'a Session) -> Option<Begun<'a>> {
        let (state, name) = (self.state, s.name.as_str());
        // A new look for each session: a start before took time and made panes.
        let f = self.look();
        if let Some(pid) = f.pid(s) {
            state.clear(name, Mark::Down);
            state.clear(name, Mark::Expect);
            state.clear(name, Mark::Waits);
            if state.get(name, Mark::Off).is_some_and(|t| t.starts_with("auto")) {
                state.clear(name, Mark::Off);
                state.log(&format!("{name} runs again, roost looks after it"));
            }
            let asked = state.time(name, Mark::Want)?;
            if now().saturating_sub(asked) < self.config.restart_delay.as_secs() {
                return None;
            }
            return self.restart(s, &f, pid);
        }
        if state.has(name, Mark::Off) || state.get_common("all-off").is_some() {
            return None;
        }
        let always = s.always || s.kind == Kind::Program;
        if !always && !state.has(name, Mark::Expect) {
            let screen = f.old_pane(name).map(|p| self.tmux.screen(&p)).unwrap_or_default();
            if said_goodbye(&s.tool, &screen) {
                state.set(name, Mark::Off, "auto: it was closed in the normal way");
                state.clear(name, Mark::Want);
                state.clear(name, Mark::Down);
                self.tell(&format!("session {name} was closed in the normal way. I leave it alone; `roost on {name}` starts it again"));
                return None;
            }
        }
        // Gone in two rounds: somebody may be starting it by hand right now.
        let grace = self.config.grace.as_secs();
        let since = state.time(name, Mark::Down).unwrap_or_else(|| {
            state.set(name, Mark::Down, &now().to_string());
            if grace > 0 {
                state.log(&format!("{name} is gone"));
            }
            now()
        });
        if now().saturating_sub(since) < grace {
            return None;
        }
        // Before the starts are counted: waiting is no failed start.
        if self.waits(s).is_some() {
            return None;
        }
        let starts = state.starts(name);
        if starts.len() >= self.config.starts_per_hour {
            if always {
                // Perhaps nobody is there to start it by hand: try again, but seldom.
                let last = starts.last().copied().unwrap_or(0);
                if now().saturating_sub(last) < self.config.retry.as_secs() {
                    return None;
                }
            } else {
                state.set(name, Mark::Off, &format!("auto: {} starts in an hour", starts.len()));
                self.tell(&format!(
                    "session {name} stopped {} times in an hour. I do not start it again; look at its pane, then `roost on {name}`",
                    starts.len()
                ));
                return None;
            }
        }
        self.start(s, since, format!("session {name} was gone since {}", clock(since)))
    }

    fn start(&self, s: &'a Session, since: u64, story: String) -> Option<Begun<'a>> {
        let state = self.state;
        state.add_start(&s.name);
        state.clear(&s.name, Mark::Want);
        let (_, how) = resume(s, state, self.home);
        let how = if how.is_empty() { how } else { format!(" with {how}") };
        if self.dry() {
            let place = layout::plan(&self.look(), s);
            let missing = check(s).err().map(|e| format!("; that would fail: {e}")).unwrap_or_default();
            state.log(&format!("would start {} {place}{how}{missing}", s.name));
            return None;
        }
        match self.open(s) {
            Ok(pane) => Some(Begun {
                session: s,
                story: format!("{story}. Started in pane {pane}{how}"),
                pane,
                since: clock(since),
                at: Instant::now(),
                pressed: None,
                asked: None,
            }),
            Err(e) => {
                self.load_check_back(s);
                self.tell(&format!("{story}. It did not start: {e}"));
                None
            }
        }
    }

    fn load_check_back(&self, s: &Session) {
        if let Some(home) = s.home.as_ref().filter(|_| !s.load_check) {
            if let Err(e) = coor::load_check_back(home) {
                self.state.log(&e);
            }
        }
    }

    /// Waits until a shell waits in the pane. A new pane shows `tmux` as its program for a
    /// moment, and then a shell that still reads its start files: what is typed then can go to a
    /// program of these files. So it has to wait for a while, with something on the screen.
    fn wait_for_shell(&self, pane: &str) -> Result<(), String> {
        let end = Instant::now() + Duration::from_secs(5);
        let mut waits: Option<Instant> = None;
        loop {
            let pid = self.tmux.panes().iter().find(|p| p.id == pane).map(|p| p.pid);
            let pid = pid.ok_or_else(|| format!("pane {pane} is gone"))?;
            let late = Instant::now() > end;
            let table = Table::read();
            match procs::shell_waits(&table, pid) {
                Ok(()) if late => return Ok(()),
                Ok(()) if procs::shell_starts(&table, pid) => waits = None,
                Ok(()) => {
                    let since = *waits.get_or_insert_with(Instant::now);
                    if since.elapsed() > Duration::from_millis(300) && !self.tmux.screen(pane).trim().is_empty() {
                        return Ok(());
                    }
                }
                Err(e) if late => return Err(format!("pane {pane} is in use, {e}. I typed nothing")),
                Err(_) => waits = None,
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Finds or makes the pane, types the start command, and waits for the process.
    fn open(&self, s: &Session) -> Result<String, String> {
        check(s)?;
        let (pane, warning) = layout::pane(self.config, &self.look(), &self.tmux, s)?;
        if let Some(w) = warning {
            self.state.log(&w);
        }
        self.wait_for_shell(&pane)?;
        if let Some(home) = s.home.as_ref().filter(|_| !s.load_check) {
            coor::load_check_off(home)?;
        }
        self.state.clear(&s.name, Mark::Pid);
        if s.needs.is_some() || s.server.is_some() {
            self.state.set(&s.name, Mark::Asked, &now().to_string());
        }
        // The owner may have left half a command there.
        self.tmux.press(&pane, &["C-e", "C-u"])?;
        self.tmux.write(&pane, &format!(" clear; {} {}", self.runner, quote(&s.name)))?;
        self.tmux.press(&pane, &["Enter"])?;
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(100));
            if self.look().pid(s).is_some() {
                return Ok(pane);
            }
            // `roost run` says itself why it cannot start.
            let noted = self.state.get(&s.name, Mark::Pid);
            match noted.as_ref().map(|t| t.strip_prefix(crate::run::REFUSED)) {
                Some(Some(why)) => return Err(why.to_string()),
                // It was there, and it is gone already.
                Some(None) if self.look().pid(s).is_none() => return Err(format!("it ended again at once; look at pane {pane}")),
                _ => {}
            }
        }
        Err(format!("no process came; look at pane {pane}"))
    }

    /// Waits until the started sessions are at their prompts, answers the questions that the
    /// settings know, and wakes them. True: all are there.
    fn settle(&self, mut begun: Vec<Begun>) -> bool {
        let mut good = true;
        while !begun.is_empty() {
            let mut wait = Vec::new();
            for mut b in begun {
                match self.progress(&mut b) {
                    None => wait.push(b),
                    Some(end) => {
                        self.load_check_back(b.session);
                        good &= end.is_ok();
                        let ready = end.is_ok();
                        let more = end.err().map(|e| format!(". {e}")).unwrap_or_default();
                        self.tell(&format!("{}{more}", b.story));
                        if ready {
                            self.wake(&b);
                        }
                    }
                }
            }
            begun = wait;
            if !begun.is_empty() {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        // The conversations and panes of the new sessions.
        self.save(&self.look());
        good
    }

    /// None: not yet. Err: it needs the owner.
    fn progress(&self, b: &mut Begun) -> Option<Result<(), String>> {
        let s = b.session;
        let f = self.look();
        if f.pid(s).is_none() {
            return Some(Err(format!("It ended again at once; look at pane {}", b.pane)));
        }
        if s.kind == Kind::Program || s.tool.ready.is_empty() {
            return (b.at.elapsed() >= self.config.type_pause).then_some(Ok(()));
        }
        match look(&s.tool, &self.tmux.screen(&b.pane)) {
            Look::Ready => return Some(Ok(())),
            Look::Known(_, keys) => {
                b.asked = None;
                if b.pressed.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
                    b.pressed = Some(Instant::now());
                    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
                    if let Err(e) = self.tmux.press(&b.pane, &keys) {
                        return Some(Err(e));
                    }
                }
            }
            Look::Unknown(text) => match &b.asked {
                Some((old, at)) if *old == text => {
                    if at.elapsed() > Duration::from_secs(3) {
                        return Some(Err(format!(
                            "It asks something that the settings do not answer: \"{text}\". Answer it in pane {}",
                            b.pane
                        )));
                    }
                }
                _ => b.asked = Some((text, Instant::now())),
            },
            Look::Nothing => b.asked = None,
        }
        (b.at.elapsed() > self.config.start_wait).then(|| Err(format!("Its prompt does not show; look at pane {}", b.pane)))
    }

    fn wake(&self, b: &Begun) {
        let Some(text) = &b.session.wake else { return };
        let text = text.replace("{since}", &b.since).replace("{name}", &b.session.name);
        std::thread::sleep(self.config.type_pause * 2);
        let typed = self.tmux.write(&b.pane, &text).and_then(|()| {
            std::thread::sleep(self.config.type_pause);
            self.tmux.press(&b.pane, &["Enter"])
        });
        if let Err(e) = typed {
            self.tell(&format!("the wake text of {} was not typed: {e}", b.session.name));
        }
    }

    fn restart(&self, s: &'a Session, f: &Finder, pid: u32) -> Option<Begun<'a>> {
        let (state, name) = (self.state, s.name.as_str());
        let give_up = |why: String| {
            state.clear(name, Mark::Want);
            self.tell(&format!("restart of {name}: {why}"));
            None
        };
        // It would end now and could not start again.
        let away = || held(s).map(|h| format!("{}: {}", h.what, h.why));
        if let Some(why) = busy(s, self.config, &f.table, pid).or_else(away) {
            let want = state.get(name, Mark::Want).unwrap_or_default();
            if !want.ends_with("waits") {
                state.set(name, Mark::Want, &format!("{want} waits"));
                state.log(&format!("the restart of {name} waits: {why}"));
            }
            return None;
        }
        let Some(pane) = f.pane_of(pid).map(|p| p.id.clone()) else {
            return give_up(format!("process {pid} runs in no pane of tmux; I did nothing"));
        };
        // A start that cannot work must not end a session that does.
        if let Err(e) = check(s) {
            return give_up(format!("it could not start again: {e}. I did nothing"));
        }
        if self.dry() {
            state.clear(name, Mark::Want);
            state.log(&format!("would restart {name} in pane {pane}"));
            return None;
        }
        let started = f.table.get(pid).map_or(0, |p| p.started);
        state.set(name, Mark::Expect, "restart");
        if let Err(e) = self.end(s, &pane, pid, started) {
            state.clear(name, Mark::Expect);
            return give_up(e);
        }
        state.clear(name, Mark::Want);
        let (_, how) = resume(s, state, self.home);
        match self.open(s) {
            Ok(pane) => Some(Begun {
                session: s,
                story: format!("session {name} was restarted in pane {pane}{}{how}", if how.is_empty() { "" } else { " with " }),
                pane,
                since: clock(now()),
                at: Instant::now(),
                pressed: None,
                asked: None,
            }),
            Err(e) => {
                self.load_check_back(s);
                // The next rounds try again: it is `Expect`ed to run.
                give_up(format!("it ended, but did not start: {e}"))
            }
        }
    }

    /// Asks a session to end, and waits for it.
    fn end(&self, s: &Session, pane: &str, pid: u32, started: u64) -> Result<(), String> {
        let half = self.config.type_pause / 2;
        match &s.tool.exit {
            Some(text) => {
                self.tmux.press(pane, &["Escape"])?;
                std::thread::sleep(half);
                self.tmux.press(pane, &["C-u"])?;
                self.tmux.write(pane, text)?;
                std::thread::sleep(half);
                self.tmux.press(pane, &["Enter"])?;
            }
            None => self.tmux.press(pane, &["C-c"])?,
        }
        let begin = Instant::now();
        let mut pressed: Option<Instant> = None;
        while procs::alive(pid, started) {
            if begin.elapsed() > self.config.start_wait {
                return Err(format!("it did not end; look at pane {pane}. I did nothing more"));
            }
            if pressed.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) && asks_to_leave(&s.tool, &self.tmux.screen(pane)) {
                pressed = Some(Instant::now());
                self.tmux.press(pane, &["Enter"])?;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// Problems of the machine. roost only reports them.
    fn machine(&self) {
        let l = &self.config.limits;
        let gib = |m: u64| format!("{:.1} GB", m as f64 / 1024.0);
        if let (Some(least), Some(free)) = (l.min_memory, procs::memory_free()) {
            if free < least.0 {
                self.warn("memory", &format!("only {} of memory are available", gib(free)));
            }
        }
        if let Some(least) = l.min_disk {
            match disk_free(self.home) {
                Ok(free) if free < least.0 => self.warn("disk", &format!("only {} of disk are free", gib(free))),
                Ok(_) => {}
                Err(e) => self.warn("disk", &e),
            }
        }
        if let Some(most) = l.old_build {
            let table = Table::read();
            let old = |p: &&procs::Proc| builds(&l.build_programs, p) && table.age(p) > most.0.as_secs();
            let mut old: Vec<_> = table.all.values().filter(old).collect();
            // The oldest one says enough; the others are often its children.
            old.sort_by_key(|p| p.started);
            if let Some(p) = old.first() {
                let place = Table::cwd(p.pid).unwrap_or_else(|| PathBuf::from("?"));
                self.warn(
                    "build",
                    &format!(
                        "a build runs for {}: {} (process {}) in {}. I did not stop it",
                        ago(table.age(p)),
                        p.name,
                        p.pid,
                        place.display()
                    ),
                );
            }
        }
    }
}

/// MiB of free disk where the home folder is.
fn disk_free(home: &Path) -> Result<u64, String> {
    let d = run(std::process::Command::new("df").args(["-P", "-k", "--"]).arg(home), COMMAND)?;
    let free = d.out.lines().nth(1).and_then(|l| l.split_whitespace().nth(3)?.parse::<u64>().ok());
    free.map(|k| k / 1024).ok_or_else(|| format!("cannot read the free disk: {}", d.why()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_viewer_is_no_build() {
        let programs = ["cargo".to_string(), "buildq".to_string()];
        let is = |line: &str| {
            let args: Vec<String> = line.split(' ').map(String::from).collect();
            let name = args.first().cloned().unwrap_or_default();
            builds(&programs, &procs::Proc { name, args, ..procs::Proc::default() })
        };
        for build in ["cargo", "cargo build", "buildq cargo test", "buildq -- top", "cargo run -- --help", "cargo -v build"] {
            assert!(is(build), "{build}");
        }
        for other in ["buildq top", "buildq top --once", "buildq --status", "cargo --version", "cargo -V", "cargo --help", "top"] {
            assert!(!is(other), "{other}");
        }
    }
}
