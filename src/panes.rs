//! The panes that are no sessions, with `[panes] keep`: what each one holds, and how all come
//! back after the tmux server is gone. They are a part of the picture in `layout.toml`.
//!
//! A picture names the tmux server that it shows. While it names the server that runs now,
//! nothing is brought back: what the user closes stays closed. When it names another one, its
//! panes are made once, and then it takes the name of the new server.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::agent::Finder;
use crate::config::{Config, Screen};
use crate::layout::{self, Place, Saved, FILE};
use crate::procs::{self, Table};
use crate::state::{Mark, State};
use crate::tmux::{Tmux, MARK};
use crate::util::quote;

/// The picture that was not brought back, for the user.
pub const ASIDE: &str = "layout.before.toml";

/// What one pane holds. All empty: a shell that waits, or the pane of a session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// A command line of `restart`: it is started again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub run: Vec<String>,
    /// Another program: only its name. A command line can hold a password.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ran: String,
}

/// The name that the kernel keeps, safe to show and to type inside quotes.
fn name_of(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.+: ".contains(c) { c } else { '?' }).collect()
}

/// What runs in a pane. An entry of `allowed` matches when the file name of the program (for a
/// script that an interpreter runs: of the script) is its first word, and the arguments are
/// exactly its other words.
pub fn look(allowed: &[Vec<String>], table: &Table, pane_pid: u32) -> Kept {
    let dir = |pid| Table::cwd(pid).map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    let Some(front) = procs::in_front(table, pane_pid) else { return Kept { dir: dir(pane_pid), ..Kept::default() } };
    if procs::shell_waits(table, pane_pid).is_ok() {
        return Kept { dir: dir(front.pid), ..Kept::default() };
    }
    let (name, args) = front.program();
    let is = |e: &&Vec<String>| e.split_first().is_some_and(|(first, rest)| first == name && rest == args);
    let run = allowed.iter().find(is).cloned().unwrap_or_default();
    // The folder of the shell in which it was typed, if there is one.
    let shell = table.get(front.parent).filter(|p| front.pid != pane_pid && procs::is_shell(p));
    let ran = if run.is_empty() { name_of(&front.name) } else { String::new() };
    Kept { dir: dir(shell.map_or(front.pid, |s| s.pid)), run, ran }
}

/// One pane in a few words.
fn words(k: &Kept) -> String {
    match (k.run.is_empty(), k.ran.as_str()) {
        (false, _) => format!("`{}`", k.run.join(" ")),
        (true, "") => "shell".into(),
        (true, ran) => format!("shell (`{ran}` ran there)"),
    }
}

/// The kept windows, one line for each: what is in their panes.
pub fn lines(saved: &Saved) -> Vec<(String, String)> {
    let one = |w: &Place| {
        let slot = |(i, name): (usize, &String)| match name.as_str() {
            "" => w.kept.get(i).map_or_else(|| "shell".into(), words),
            name => format!("session {name}"),
        };
        (w.name.clone(), w.panes.iter().enumerate().map(slot).collect::<Vec<_>>().join(", "))
    };
    saved.window.iter().map(one).collect()
}

pub enum Due {
    /// The picture to bring back now.
    Back(Saved),
    /// The tmux session was made by somebody else: nothing is added to it.
    Aside,
}

/// Is there a picture of panes to bring back? None: no, roost only looks and writes down.
pub fn due(config: &Config, f: &Finder, tmux: &Tmux) -> Option<Due> {
    if !config.panes.keep {
        return None;
    }
    let saved = Saved::load(f.state);
    if saved.server.is_empty() || tmux.identity().as_ref() == Some(&saved.server) {
        return None;
    }
    if !tmux.has_session() {
        return Some(Due::Back(saved));
    }
    // There is a tmux session already. It is ours when roost has begun to fill it. It is only
    // just made when, beside sessions, at most one shell is there and nothing happens in it:
    // the user has typed `tmux` before the first round. Then the windows come beside it.
    let here: Vec<_> = f.panes.iter().filter(|p| p.session == tmux.session).collect();
    let begun = format!("{}/", saved.server);
    let ours = here.iter().any(|p| procs::variable(p.pid, MARK).is_some_and(|m| m.starts_with(&begun)));
    let running: Vec<_> = config.sessions.iter().filter_map(|s| f.pane_of(f.pid(s)?)).map(|p| &p.id).collect();
    let idle = |pid| procs::shell_waits(&f.table, pid).is_ok() && f.table.below(pid).len() == 1;
    let mut others = here.iter().filter(|p| !running.contains(&&p.id));
    let new = match (others.next(), others.next()) {
        (None, _) => true,
        (Some(p), None) => idle(p.pid),
        _ => false,
    };
    if ours || new {
        Some(Due::Back(saved))
    } else {
        Some(Due::Aside)
    }
}

/// A pane that was brought back and may need a command line.
pub struct Back {
    pub pane: String,
    pub kept: Kept,
}

/// Makes all windows and panes of the picture that are not there. It can be stopped at any
/// point and called again: each pane that it makes says which one it is.
pub fn bring_back(config: &Config, f: &Finder, tmux: &Tmux, home: &std::path::Path, saved: &mut Saved) -> Result<Vec<Back>, String> {
    let begun = format!("{}/", saved.server);
    let mut marked: HashMap<String, String> = HashMap::new();
    for p in f.panes.iter().filter(|p| p.session == tmux.session) {
        if let Some(mark) = procs::variable(p.pid, MARK).filter(|m| m.starts_with(&begun)) {
            marked.entry(mark).or_insert_with(|| p.id.clone());
        }
    }
    let running: HashMap<&str, String> =
        config.sessions.iter().filter_map(|s| Some((s.name.as_str(), f.pane_of(f.pid(s)?)?.id.clone()))).collect();
    // Pane numbers of the lost server mean nothing, also when the new one has its process number.
    if marked.is_empty() {
        for s in &config.sessions {
            f.state.clear(&s.name, Mark::Pane);
        }
    }
    let mut used: Vec<String> = Vec::new();
    let mut back = Vec::new();
    for (w, place) in saved.window.iter_mut().enumerate() {
        let session = |i: usize| place.panes.get(i).and_then(|n| config.sessions.iter().find(|s| s.name == *n));
        let count = place.panes.len();
        // A window with only sessions that are off is not made; the others start no session.
        let off = |i| session(i).is_some_and(|s| f.state.has(&s.name, Mark::Off) && !running.contains_key(s.name.as_str()));
        if (0..count).all(off) {
            continue;
        }
        let mut have: Vec<Option<String>> = (0..count)
            .map(|i| {
                let by_mark = marked.get(&format!("{begun}{w}/{i}")).cloned();
                by_mark.or_else(|| session(i).and_then(|s| running.get(s.name.as_str()).cloned().or_else(|| f.old_pane(&s.name))))
            })
            .collect();
        let mut window = None;
        let mut elsewhere = vec![false; count];
        for (i, pane) in have.iter_mut().enumerate() {
            let Some(p) = pane else { continue };
            let at = tmux.window_of(p)?;
            if window.is_none() && !used.contains(&at) {
                window = Some(at);
            } else if window.as_ref() != Some(&at) {
                // It is there, in another window. No second one.
                if let Some(e) = elsewhere.get_mut(i) {
                    *e = true;
                }
                *pane = None;
            }
        }
        for i in 0..count {
            if have.get(i).is_none_or(Option::is_some) || elsewhere.get(i) == Some(&true) {
                continue;
            }
            let kept = place.kept.get(i);
            let dir = match session(i) {
                Some(s) => s.dir.clone(),
                None => kept.map(|k| PathBuf::from(&k.dir)).unwrap_or_default(),
            };
            let dir = if dir.is_absolute() && dir.is_dir() { dir } else { home.to_path_buf() };
            let mark = format!("{begun}{w}/{i}");
            let before = have.iter().take(i).rev().flatten().next();
            let after = have.iter().skip(i + 1).flatten().next();
            let pane = match (&window, before, after) {
                (None, ..) if !tmux.has_session() => {
                    let screen = if place.width > 0 { Screen(place.width, place.height) } else { config.screen };
                    let (pane, warning) = tmux.new_session(&place.name, screen, &dir, Some(&mark))?;
                    if let Some(w) = warning {
                        f.state.log(&w);
                    }
                    pane
                }
                (None, ..) => tmux.new_window(&place.name, &dir, Some(&mark))?,
                (Some(_), Some(p), _) => tmux.split(p, false, &dir, Some(&mark))?,
                (Some(_), None, Some(p)) => tmux.split(p, true, &dir, Some(&mark))?,
                (Some(w), None, None) => tmux.split(w, false, &dir, Some(&mark))?,
            };
            if window.is_none() {
                window = Some(tmux.window_of(&pane)?);
            }
            if let Some(slot) = have.get_mut(i) {
                *slot = Some(pane);
            }
        }
        for (i, pane) in have.iter().enumerate() {
            let Some(pane) = pane else { continue };
            match session(i) {
                Some(s) => layout::note(f, tmux, &s.name, pane),
                None => back.push(Back { pane: pane.clone(), kept: place.kept.get(i).cloned().unwrap_or_default() }),
            }
        }
        let Some(window) = window else { continue };
        let now = tmux.panes().iter().filter(|p| p.window == window && p.session == tmux.session).count();
        let fits = now == count && tmux.set_layout(&window, &place.layout).is_ok();
        if !fits && now > 1 {
            tmux.tile(&window)?;
        }
        used.push(window.clone());
        place.id = window;
    }
    Ok(back)
}

/// Writes the picture as that of the server of now: it is not brought back again.
pub fn done(state: &State, tmux: &Tmux, mut saved: Saved) {
    saved.server = tmux.identity().unwrap_or_default();
    if let Ok(text) = toml::to_string(&saved) {
        state.set_private(FILE, &text);
    }
}

/// Gives up: the picture goes into its own file, and roost writes down what is there now.
pub fn set_aside(state: &State, tmux: &Tmux) {
    if let Some(text) = state.get_common(FILE) {
        state.set_private(ASIDE, &text);
    }
    done(state, tmux, Saved::load(state));
}

/// The line for a pane: the command of the list, or a word about what ran there.
pub fn line(allowed: &[Vec<String>], k: &Kept) -> Option<String> {
    if allowed.contains(&k.run) && !k.run.is_empty() {
        return Some(format!(" clear; {}", k.run.iter().map(|w| quote(w)).collect::<Vec<_>>().join(" ")));
    }
    // It was in the list when it was written down, and is not now: only its name.
    let ran = k.run.first().map_or_else(|| name_of(&k.ran), |p| name_of(p));
    (!ran.is_empty()).then(|| format!(" clear; echo 'roost: `{ran}` ran here; it is not started again'"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::procs::Proc;

    /// A shell (1) and, in front of it, a program (2).
    fn table(args: &[&str]) -> Table {
        let p = |pid, parent, args: &[&str]| Proc {
            pid,
            parent,
            group: pid,
            front: 2,
            name: args[0].rsplit('/').next().unwrap().into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            ..Proc::default()
        };
        let mut t = Table::default();
        t.all.insert(1, p(1, 0, &["-bash"]));
        t.all.insert(2, p(2, 1, args));
        t
    }

    fn allowed() -> Vec<Vec<String>> {
        [&["buildq", "top"][..], &["dash-view"]].iter().map(|e| e.iter().map(|w| w.to_string()).collect()).collect()
    }

    #[test]
    fn program_and_arguments_match_exactly() {
        for (args, run) in [
            (&["buildq", "top"][..], "buildq top"),
            (&["/usr/local/bin/buildq", "top"], "buildq top"),
            (&["/usr/bin/python3", "/x/bin/dash-view"], "dash-view"),
            (&["buildq", "top", "--once"], ""),
            (&["buildq"], ""),
            (&["buildq", "cargo", "build"], ""),
            (&["dash-view", "--token=hunter2"], ""),
            (&["dash-view2"], ""),
            (&["sudo", "dash-view"], ""),
        ] {
            let k = look(&allowed(), &table(args), 1);
            assert_eq!(k.run.join(" "), run, "{args:?}");
            assert_eq!(k.ran.is_empty(), !run.is_empty(), "{args:?}");
            assert!(!format!("{k:?}").contains("hunter2"));
        }
        assert_eq!(look(&allowed(), &table(&["bash"]), 1), Kept::default());
    }

    #[test]
    fn only_what_the_list_allows_now_is_typed() {
        let k = |run: &str, ran: &str| Kept { run: run.split_whitespace().map(String::from).collect(), ran: ran.into(), dir: "/".into() };
        assert_eq!(line(&allowed(), &k("buildq top", "")).unwrap(), " clear; buildq top");
        assert_eq!(line(&allowed(), &k("", "")), None);
        assert!(line(&allowed(), &k("", "vim")).unwrap().contains("echo 'roost: `vim` ran here"));
        let gone = line(&allowed(), &k("htop --x", "")).unwrap();
        assert!(gone.contains("`htop` ran here") && !gone.contains("--x"), "{gone}");
        assert!(!line(&allowed(), &k("", "a';rm x;'")).unwrap().contains("';"));
    }
}
