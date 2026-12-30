//! roost: keeps agent sessions alive in their tmux panes. See README.md and DESIGN.md.

#[cfg(target_os = "linux")]
mod agent;
#[cfg(target_os = "linux")]
mod config;
#[cfg(target_os = "linux")]
mod coor;
#[cfg(target_os = "linux")]
mod env;
#[cfg(target_os = "linux")]
mod folder;
#[cfg(target_os = "linux")]
mod layout;
#[cfg(target_os = "linux")]
mod panes;
#[cfg(target_os = "linux")]
mod procs;
#[cfg(target_os = "linux")]
mod round;
#[cfg(target_os = "linux")]
mod run;
#[cfg(target_os = "linux")]
mod server;
#[cfg(target_os = "linux")]
mod setup;
#[cfg(target_os = "linux")]
mod state;
#[cfg(target_os = "linux")]
mod status;
#[cfg(target_os = "linux")]
mod tmux;
#[cfg(target_os = "linux")]
mod update;
#[cfg(target_os = "linux")]
mod util;

#[cfg(not(target_os = "linux"))]
fn main() {
    use std::io::Write;
    let _ = std::io::stderr().write_all(b"roost: this program works on Linux only\n");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
fn main() {
    let code = match cli::start(std::env::args().skip(1).collect()) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            util::complain(&e);
            1
        }
    };
    std::process::exit(code);
}

#[cfg(target_os = "linux")]
mod cli {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use crate::config::{Config, Session};
    use crate::round::Round;
    use crate::state::{Mark, State};
    use crate::tmux::Tmux;
    use crate::util::{complain, now, quote, say, stamp};
    use crate::{folder, run, setup, status, update};

    const HELP: &str = "\
Keeps agent sessions alive in their tmux panes.

  roost init [--print]          write settings from the sessions that run now
  roost up [NAME...]            start the sessions that do not run
  roost run NAME                start one session here, in this terminal
  roost setup NAME... | all     make the working folders that are not there
  roost status [--json]         what runs, what is off, the last events
  roost restart NAME...         restart when it is not busy, same conversation
  roost off NAME... | all       leave it alone
  roost on NAME... | all        look after it again
  roost save                    write down conversations, panes and windows
  roost tick [--dry-run]        one round
  roost watch [--every 60s] [--dry-run]
                                one round after the other, until Ctrl-C
  roost install [--dry-run]     one round each minute, with a systemd user timer
  roost uninstall [--dry-run]   remove that timer
  roost doctor                  what is there, and what is missing
  roost self-update [--check]   install the newest release; --check only looks for one

  --config FILE   other settings than ~/.config/roost/config.toml
  --state FOLDER  another place than ~/.local/state/roost
  --version, --help

`--dry-run` also works with `up`, `run` and `setup`. It changes nothing.
";

    #[derive(Default)]
    struct Options {
        words: Vec<String>,
        dry: bool,
        json: bool,
        print: bool,
        check: bool,
        every: Option<Duration>,
        config: Option<PathBuf>,
        state: Option<PathBuf>,
        help: bool,
        version: bool,
    }

    fn read(args: Vec<String>) -> Result<Options, String> {
        let mut o = Options::default();
        let mut args = args.into_iter();
        while let Some(a) = args.next() {
            let mut value = || args.next().ok_or(format!("{a} needs a value"));
            let path = |v: String| std::path::absolute(v).map_err(|e| e.to_string());
            match a.as_str() {
                "--dry-run" | "--dry" => o.dry = true,
                "--json" => o.json = true,
                "--print" => o.print = true,
                "--check" => o.check = true,
                "--all" => o.words.push("all".into()),
                "--every" => o.every = Some(crate::config::Span::try_from(value()?)?.0.max(Duration::from_secs(1))),
                "--config" => o.config = Some(path(value()?)?),
                "--state" => o.state = Some(path(value()?)?),
                "--help" | "-h" => o.help = true,
                "--version" | "-V" => o.version = true,
                a if a.starts_with('-') => return Err(format!("unknown option {a}; `roost --help` shows all")),
                _ => o.words.push(a),
            }
        }
        Ok(o)
    }

    struct Place {
        home: PathBuf,
        config: PathBuf,
        state: PathBuf,
        /// This program, with the options that name other files.
        myself: Vec<String>,
    }

    impl Place {
        fn new(o: &Options) -> Result<Place, String> {
            let home = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute()).ok_or("the variable HOME is not set")?;
            let me = std::env::current_exe().map_err(|e| format!("cannot find my own program file: {e}"))?;
            // After an update of the file, Linux adds this to the name of the old one.
            let me = me.to_string_lossy().trim_end_matches(" (deleted)").to_string();
            let mut myself = vec![me];
            for (name, value) in [("--config", &o.config), ("--state", &o.state)] {
                if let Some(v) = value {
                    myself.extend([name.to_string(), v.to_string_lossy().into_owned()]);
                }
            }
            Ok(Place {
                config: o.config.clone().unwrap_or_else(|| home.join(".config/roost/config.toml")),
                state: o.state.clone().unwrap_or_else(|| home.join(".local/state/roost")),
                home,
                myself,
            })
        }

        fn round<'a>(&'a self, config: &'a Config, state: &'a State) -> Round<'a> {
            let runner = self.myself.iter().map(|w| quote(w)).chain(["run".to_string()]).collect::<Vec<_>>().join(" ");
            Round { config, state, tmux: Tmux::new(config), home: &self.home, runner }
        }
    }

    /// The sessions that the user named; an unknown name is an error before anything happens.
    fn named<'a>(config: &'a Config, names: &[String]) -> Result<Vec<&'a Session>, String> {
        if names.is_empty() {
            return Err(format!("name a session: {}", setup::names(&config.sessions)));
        }
        names.iter().map(|n| config.session(n)).collect()
    }

    /// Err: the message for the user. Ok(false): it ran, but something is not right.
    pub fn start(args: Vec<String>) -> Result<bool, String> {
        let o = read(args)?;
        if o.version {
            say(concat!("roost ", env!("CARGO_PKG_VERSION")));
            return Ok(true);
        }
        let Some((command, names)) = o.words.split_first().filter(|_| !o.help) else {
            say(HELP.trim_end());
            return Ok(o.help);
        };
        let takes_names = matches!(command.as_str(), "up" | "restart" | "off" | "on" | "run" | "setup");
        if let Some(n) = names.first().filter(|_| !takes_names) {
            return Err(format!("`roost {command}` takes no name, but there is `{n}`"));
        }
        if o.dry && !matches!(command.as_str(), "up" | "run" | "setup" | "tick" | "watch" | "install" | "uninstall") {
            return Err(format!("`roost {command}` has no --dry-run"));
        }
        if o.check && command != "self-update" {
            return Err(format!("`roost {command}` has no --check"));
        }
        if command == "self-update" {
            say(&update::update(o.check)?);
            return Ok(true);
        }
        let place = Place::new(&o)?;
        let state = State::new(place.state.clone(), o.dry);
        match command.as_str() {
            "uninstall" => return setup::uninstall(&place.home, o.dry).map(|()| true),
            "init" => return init(&place, &state, o.print).map(|()| true),
            "watch" => return watch(&place, &state, o.every.unwrap_or(Duration::from_secs(60))),
            _ => {}
        }
        let config = Config::load(&place.config, &place.home)?;
        let round = place.round(&config, &state);
        match command.as_str() {
            "status" => {
                status::show(&round, o.json);
                Ok(true)
            }
            "doctor" => {
                say(&format!("ok   settings: {}", place.config.display()));
                Ok(setup::doctor(&round))
            }
            "tick" => tick(&round),
            "run" => {
                let [name] = names else { return Err("run needs one name".into()) };
                let s = config.session(name)?;
                if o.dry {
                    return run::show(&round, s).map(|()| true).map_err(|e| format!("cannot start: {e}"));
                }
                Err(format!("cannot start: {}", run::become_session(&round, s)))
            }
            "setup" => {
                let all = names.iter().any(|n| n == "all");
                // `all` means those that have a repository.
                let sessions = if all { config.sessions.iter().filter(|s| s.repo.is_some()).collect() } else { named(&config, names)? };
                if sessions.is_empty() {
                    return Err("no session has a `repo`".into());
                }
                let mut good = true;
                for s in sessions {
                    if let Err(e) = folder::setup(s, &state, &place.home) {
                        complain(&format!("{}: {e}", s.name));
                        good = false;
                    }
                }
                Ok(good)
            }
            "up" => {
                let sessions = if names.is_empty() {
                    let off = |s: &&Session| state.has(&s.name, Mark::Off) || state.get_common("all-off").is_some();
                    config.sessions.iter().filter(|s| !off(s)).collect()
                } else {
                    named(&config, names)?
                };
                let _lock = wait_for_lock(&state)?;
                Ok(round.up(&sessions))
            }
            "save" => {
                let _lock = wait_for_lock(&state)?;
                round.save(&round.look());
                Ok(true)
            }
            "restart" => {
                let sessions = named(&config, names)?;
                let f = round.look();
                let mut good = true;
                for s in sessions {
                    if f.pid(s).is_none() {
                        complain(&format!("{} does not run; `roost up {}` starts it", s.name, s.name));
                        good = false;
                        continue;
                    }
                    state.set(&s.name, Mark::Want, &now().to_string());
                    say(&format!("{}: restarts in one of the next rounds, when it is not busy", s.name));
                }
                rounds_run(&state);
                Ok(good)
            }
            "off" => {
                if names.iter().any(|n| n == "all") {
                    state.set_common("all-off", &stamp(now()));
                    say("all sessions: left alone");
                    return Ok(true);
                }
                for s in named(&config, names)? {
                    state.set(&s.name, Mark::Off, &format!("by hand, {}", stamp(now())));
                    state.clear(&s.name, Mark::Want);
                    state.clear(&s.name, Mark::Waits);
                    say(&format!("{}: left alone", s.name));
                }
                Ok(true)
            }
            "on" => {
                if names.iter().any(|n| n == "all") {
                    state.clear_common("all-off");
                    say("all sessions: looked after, except those that are off by their name");
                    rounds_run(&state);
                    return Ok(true);
                }
                let sessions = named(&config, names)?;
                let f = round.look();
                for s in sessions {
                    for m in [Mark::Off, Mark::Starts, Mark::Down] {
                        state.clear(&s.name, m);
                    }
                    if f.pid(s).is_none() {
                        // Its goodbye may still be on the screen; it does not count any more.
                        state.set(&s.name, Mark::Expect, "on");
                    }
                    say(&format!("{}: looked after", s.name));
                }
                if state.get_common("all-off").is_some() {
                    say("but all sessions are off now: `roost on all`");
                }
                rounds_run(&state);
                Ok(true)
            }
            "install" => {
                let mut words = place.myself.clone();
                words.push("tick".into());
                setup::install(&place.home, &words, o.dry).map(|()| true)
            }
            other => Err(format!("unknown command `{other}`; `roost --help` shows all")),
        }
    }

    /// A mark helps only when a round comes and reads it.
    fn rounds_run(state: &State) {
        let last: u64 = state.get_common("last").and_then(|t| t.parse().ok()).unwrap_or(0);
        if now().saturating_sub(last) > 600 {
            complain("no round has run in the last 10 minutes: `roost install`, or `roost tick` for one round");
        }
    }

    fn wait_for_lock(state: &State) -> Result<Option<crate::state::Lock>, String> {
        if state.dry {
            return Ok(None);
        }
        if let Some(l) = state.lock(Duration::ZERO)? {
            return Ok(Some(l));
        }
        say("a round is at work, I wait for its end");
        state.lock(Duration::from_secs(600))?.map(Some).ok_or("the round did not end in 10 minutes".into())
    }

    fn tick(round: &Round) -> Result<bool, String> {
        let _lock = if round.state.dry {
            None
        } else {
            let Some(lock) = round.state.lock(Duration::ZERO)? else {
                say("another round is at work; nothing done");
                return Ok(true);
            };
            Some(lock)
        };
        round.tick();
        Ok(true)
    }

    fn watch(place: &Place, state: &State, every: Duration) -> Result<bool, String> {
        // A fault now ends the command; a fault that comes later only skips rounds.
        Config::load(&place.config, &place.home)?;
        say(&format!("one round each {} s; Ctrl-C ends it", every.as_secs()));
        let mut told = String::new();
        loop {
            let done = Config::load(&place.config, &place.home).and_then(|c| tick(&place.round(&c, state)));
            let fault = done.err().unwrap_or_default();
            if !fault.is_empty() && fault != told {
                complain(&fault);
            }
            told = fault;
            std::thread::sleep(every);
        }
    }

    fn init(place: &Place, state: &State, print: bool) -> Result<(), String> {
        if !print && place.config.exists() {
            return Err(format!("{} exists; I do not change it. `roost init --print` only shows the new text", place.config.display()));
        }
        let nothing = Config::parse("", &place.home)?;
        let look = place.round(&nothing, state).look();
        let text = setup::write_settings(&look.table, &look.panes, &place.home)?;
        if print {
            say(text.trim_end());
            return Ok(());
        }
        let dir = place.config.parent().unwrap_or(Path::new("/"));
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
        crate::util::write_whole(&place.config, &text)?;
        say(&format!("wrote {}. Read it, then try: roost doctor; roost tick --dry-run", place.config.display()));
        Ok(())
    }
}
