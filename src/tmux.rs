//! tmux, by its command line.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::config::{Config, Screen};
use crate::util::{run, which, Done};

const LIMIT: Duration = Duration::from_secs(20);

/// The variable of a pane that roost has made while it brought panes back: which one it is. It
/// is set by the command that makes the pane, so there is no pane without it, also when roost is
/// stopped right after. tmux keeps nothing of it after the pane.
pub const MARK: &str = "ROOST_PANE";

pub struct Tmux {
    socket: Vec<String>,
    /// The name of the tmux session in which roost makes windows.
    pub session: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub id: String,
    pub pid: u32,
    pub session: String,
    pub window: String,
    pub window_index: u32,
    pub window_name: String,
    pub index: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub id: String,
    pub index: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub layout: String,
}

/// Variables of the agent that started roost. A new tmux server gives its variables to all
/// panes; there they would name the wrong session.
fn foreign(name: &str) -> bool {
    name.starts_with("CLAUDE")
        || name.starts_with("COOR_")
        || name.starts_with("CODEX_")
        || name == "TMUX"
        || name == "TMUX_PANE"
        || name == MARK
}

impl Tmux {
    pub fn new(config: &Config) -> Tmux {
        let socket = match &config.tmux_socket {
            Some(s) if s.contains('/') => vec!["-S".into(), s.clone()],
            Some(s) => vec!["-L".into(), s.clone()],
            None => Vec::new(),
        };
        Tmux { socket, session: config.tmux_session.clone() }
    }

    fn call(&self, args: &[&str]) -> Result<Done, String> {
        let mut c = Command::new("tmux");
        // Not the server of the pane in which roost runs, but the one of the settings.
        c.args(&self.socket).args(args).env_remove("TMUX").env_remove("TMUX_PANE");
        run(&mut c, LIMIT)
    }

    /// The output of a command, or why it failed.
    pub fn ask(&self, args: &[&str]) -> Result<String, String> {
        let d = self.call(args)?;
        if d.ok() {
            Ok(d.out.trim_end_matches('\n').to_string())
        } else {
            Err(format!("tmux {}: {}", args.first().unwrap_or(&""), d.why()))
        }
    }

    /// The process of the server. A pane number counts only for this server.
    pub fn server(&self) -> Option<u32> {
        self.ask(&["list-sessions", "-F", "#{pid}"]).ok()?.lines().next()?.parse().ok()
    }

    /// Which server this is, also after a restart of the computer: its process and when it
    /// started. None: there is no server.
    pub fn identity(&self) -> Option<String> {
        self.ask(&["list-sessions", "-F", "#{pid}:#{start_time}"]).ok()?.lines().next().map(String::from)
    }

    pub fn window_of(&self, pane: &str) -> Result<String, String> {
        self.ask(&["display-message", "-p", "-t", pane, "#{window_id}"])
    }

    /// A note on a pane, kept by tmux as long as the pane lives.
    pub fn note(&self, pane: &str, name: &str) -> Option<String> {
        self.ask(&["show-options", "-p", "-q", "-v", "-t", pane, name]).ok().filter(|v| !v.is_empty())
    }

    pub fn set_note(&self, pane: &str, name: &str, value: &str) -> Result<(), String> {
        self.ask(&["set-option", "-p", "-t", pane, name, value]).map(drop)
    }

    pub fn has_session(&self) -> bool {
        self.ask(&["has-session", "-t", &format!("={}", self.session)]).is_ok()
    }

    pub fn panes(&self) -> Vec<Pane> {
        let format = "#{pane_id}\t#{pane_pid}\t#{session_name}\t#{window_id}\t#{window_index}\t#{pane_index}\t#{window_name}";
        let text = self.ask(&["list-panes", "-a", "-F", format]).unwrap_or_default();
        let one = |l: &str| {
            let mut f = l.splitn(7, '\t');
            Some(Pane {
                id: f.next()?.into(),
                pid: f.next()?.parse().ok()?,
                session: f.next()?.into(),
                window: f.next()?.into(),
                window_index: f.next()?.parse().ok()?,
                index: f.next()?.parse().ok()?,
                window_name: f.next()?.into(),
            })
        };
        text.lines().filter_map(one).collect()
    }

    /// The windows of the session of roost, in their order.
    pub fn windows(&self) -> Vec<Window> {
        let format = "#{window_id}\t#{window_index}\t#{window_width}\t#{window_height}\t#{window_layout}\t#{window_name}";
        let text = self.ask(&["list-windows", "-t", &format!("={}", self.session), "-F", format]).unwrap_or_default();
        let one = |l: &str| {
            let mut f = l.splitn(6, '\t');
            Some(Window {
                id: f.next()?.into(),
                index: f.next()?.parse().ok()?,
                width: f.next()?.parse().ok()?,
                height: f.next()?.parse().ok()?,
                layout: f.next()?.into(),
                name: f.next()?.into(),
            })
        };
        text.lines().filter_map(one).collect()
    }

    /// Makes the session with its first window, and the server if there is none. From a systemd
    /// service the server gets its own scope; without it, it would end together with the round.
    /// Gives the first pane, and a warning if there is no own scope.
    pub fn new_session(&self, window: &str, screen: Screen, dir: &Path, mark: Option<&str>) -> Result<(String, Option<String>), String> {
        let (w, h) = (screen.0.to_string(), screen.1.to_string());
        let dir = dir.to_string_lossy();
        let mut args: Vec<&str> = self.socket.iter().map(String::as_str).collect();
        args.extend(["new-session", "-d", "-s", &self.session, "-n", window, "-x", &w, "-y", &h, "-c", &dir]);
        // tmux gives such a variable to all later panes of the session too. So it is taken from
        // the session again, in the same command.
        let variable = mark.map(|m| format!("{MARK}={m}"));
        let whole = format!("={}", self.session);
        if let Some(v) = &variable {
            args.extend(["-e", v, ";", "set-environment", "-t", &whole, "-u", MARK]);
        }
        let start = |c: &mut Command| {
            let names = std::env::vars_os().map(|(k, _)| k).filter(|k| foreign(&k.to_string_lossy()));
            for k in names {
                c.env_remove(k);
            }
            run(c, LIMIT).and_then(|d| if d.ok() { Ok(()) } else { Err(d.why()) })
        };
        let mut warning = None;
        if self.server().is_none() && which("systemd-run", Path::new("/")).is_some() {
            let mut c = Command::new("systemd-run");
            c.args(["--user", "--scope", "--collect", "--quiet", "tmux"]).args(&args);
            if let Err(e) = start(&mut c) {
                warning = Some(format!("tmux has no scope of its own (systemd-run: {e})"));
            }
        }
        if !self.has_session() {
            start(Command::new("tmux").args(&args)).map_err(|e| format!("cannot start tmux: {e}"))?;
        }
        let first = self.ask(&["list-panes", "-s", "-t", &format!("={}", self.session), "-F", "#{pane_id}"])?;
        let first = first.lines().next().ok_or("the new tmux session has no pane")?;
        Ok((first.to_string(), warning))
    }

    pub fn new_window(&self, name: &str, dir: &Path, mark: Option<&str>) -> Result<String, String> {
        let to = format!("={}:", self.session);
        let dir = dir.to_string_lossy();
        let variable = mark.map(|m| format!("{MARK}={m}"));
        let mut args = vec!["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", &to, "-n", name, "-c", &dir];
        if let Some(v) = &variable {
            args.extend(["-e", v]);
        }
        self.ask(&args)
    }

    /// A new pane after `pane`, or before it. A full window is put in a grid first.
    pub fn split(&self, pane: &str, before: bool, dir: &Path, mark: Option<&str>) -> Result<String, String> {
        let dir = dir.to_string_lossy();
        let mut args = vec!["split-window", "-d", "-P", "-F", "#{pane_id}", "-t", pane, "-c", &dir];
        if before {
            args.push("-b");
        }
        let variable = mark.map(|m| format!("{MARK}={m}"));
        if let Some(v) = &variable {
            args.extend(["-e", v]);
        }
        self.ask(&args).or_else(|_| {
            self.tile(pane)?;
            self.ask(&args)
        })
    }

    pub fn tile(&self, pane: &str) -> Result<(), String> {
        self.ask(&["select-layout", "-t", pane, "tiled"]).map(drop)
    }

    pub fn set_layout(&self, pane: &str, layout: &str) -> Result<(), String> {
        self.ask(&["select-layout", "-t", pane, layout]).map(drop)
    }

    /// The text that stands in the pane now. Wrapped lines are one line.
    pub fn screen(&self, pane: &str) -> String {
        self.ask(&["capture-pane", "-p", "-J", "-t", pane]).unwrap_or_default()
    }

    /// Presses keys, by their tmux names.
    pub fn press(&self, pane: &str, keys: &[&str]) -> Result<(), String> {
        // In the copy mode, keys go to tmux and not to the program.
        if self.ask(&["display-message", "-p", "-t", pane, "#{pane_in_mode}"])? != "0" {
            self.ask(&["send-keys", "-t", pane, "-X", "cancel"])?;
        }
        let mut args = vec!["send-keys", "-t", pane];
        args.extend(keys);
        self.ask(&args).map(drop)
    }

    /// Types text as it is, without Enter.
    pub fn write(&self, pane: &str, text: &str) -> Result<(), String> {
        self.press(pane, &[])?;
        self.ask(&["send-keys", "-t", pane, "-l", "--", text]).map(drop)
    }
}
