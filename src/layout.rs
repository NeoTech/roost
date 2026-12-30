//! Windows and panes: which session has which place, and how it looked before.
//!
//! `save` writes the windows of the sessions into `layout.toml`. After a loss of the tmux
//! server the same windows are made again: same names, same order, same layout. With
//! `[panes] keep`, the picture also holds the other windows and panes; `panes.rs` brings them back.

use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::agent::Finder;
use crate::config::{Config, Screen, Session};
use crate::panes::{self, Kept};
use crate::state::{Mark, State};
use crate::tmux::Tmux;
use crate::util::run;

pub const FILE: &str = "layout.toml";

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Saved {
    /// With `[panes] keep`: the tmux server of this picture. Empty in all other pictures.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server: String,
    #[serde(default)]
    pub window: Vec<Place>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub name: String,
    /// Of tmux; it counts only for `Saved::server`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub layout: String,
    /// The session in each pane; empty for a pane that is no session.
    pub panes: Vec<String>,
    /// With `[panes] keep`: what each of these panes holds, in the same order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<Kept>,
}

impl Saved {
    pub fn load(state: &State) -> Saved {
        state.get_common(FILE).and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    fn of(&self, session: &str) -> Option<&Place> {
        self.window.iter().find(|w| w.panes.iter().any(|p| p == session))
    }
}

/// Writes down the windows in which sessions are, with `[panes] keep` all windows.
pub fn save(config: &Config, f: &Finder, tmux: &Tmux) {
    let state = f.state;
    let old = Saved::load(state);
    let keep = config.panes.keep;
    let server = if keep { tmux.identity().unwrap_or_default() } else { String::new() };
    // The panes of another server are not brought back yet: what is there now is not the
    // picture to keep. `panes::due` decides what happens with it.
    if keep && !old.server.is_empty() && old.server != server {
        return;
    }
    let windows = tmux.windows();
    let has_session = !windows.is_empty() || tmux.has_session();
    // tmux did not say what is there.
    if keep && windows.is_empty() && has_session {
        return;
    }
    let mut now: Vec<Place> = Vec::new();
    for w in windows {
        let mut panes: Vec<_> = f.panes.iter().filter(|p| p.window == w.id && p.session == tmux.session).collect();
        panes.sort_by_key(|p| p.index);
        let who = |pane: &str| config.sessions.iter().find(|s| f.old_pane(&s.name).as_deref() == Some(pane));
        let names: Vec<String> = panes.iter().map(|p| who(&p.id).map(|s| s.name.clone()).unwrap_or_default()).collect();
        if keep || names.iter().any(|n| !n.is_empty()) {
            let look = |(p, n): (&&crate::tmux::Pane, &String)| match n.as_str() {
                "" => panes::look(&config.panes.restart, &f.table, p.pid),
                _ => Kept::default(),
            };
            let kept = if keep { panes.iter().zip(&names).map(look).collect() } else { Vec::new() };
            let id = if keep { w.id } else { String::new() };
            now.push(Place { name: w.name, id, width: w.width, height: w.height, layout: w.layout, panes: names, kept });
        }
    }
    // A window that has lost the pane of a session which roost will bring back is not the
    // picture to keep. Take the old one until the pane is there again.
    let lost = |s: &Session| f.old_pane(&s.name).is_none() && !state.has(&s.name, Mark::Off);
    let same = !server.is_empty() && old.server == server;
    let now = merge(config, &old.window, now, same, lost);
    // With `keep`, no window at all is a picture too: the user has closed the tmux session.
    if now.is_empty() && !(same && !has_session) {
        return;
    }
    // Asked after the look at tmux: if the computer does not stop now, it did not then either.
    if !state.dry && stopping() {
        return;
    }
    if let Ok(text) = toml::to_string(&Saved { server, window: now }) {
        state.set_private(FILE, &text);
    }
}

/// Is the computer shutting down? Then the programs end one after the other, and empty shells
/// are not the picture to keep. Without systemd nobody can say.
fn stopping() -> bool {
    let answer = run(Command::new("systemctl").arg("is-system-running"), Duration::from_secs(5));
    answer.is_ok_and(|d| d.out.trim() == "stopping")
}

/// The picture of now, with those old windows that still count. `same`: the old picture is of
/// the same tmux server, so its window numbers count.
fn merge(config: &Config, old: &[Place], mut now: Vec<Place>, same: bool, lost: impl Fn(&Session) -> bool) -> Vec<Place> {
    let mut keep: Vec<Place> = Vec::new();
    for w in old {
        let mut w = w.clone();
        let broken = config.sessions.iter().any(|s| w.panes.contains(&s.name) && lost(s));
        if broken {
            // Other windows can have the same name; by its number only this one goes.
            now.retain(|n| if same && !w.id.is_empty() { n.id != w.id } else { n.name != w.name });
        } else if now.iter().any(|n| n.name == w.name) {
            continue;
        }
        for p in &mut w.panes {
            if now.iter().any(|n| n.panes.contains(p)) || !config.sessions.iter().any(|s| s.name == *p) {
                p.clear();
            }
        }
        // Of a window that is gone only the places of sessions count: what else was there, the
        // user has closed.
        if !broken && !w.kept.is_empty() {
            w.panes.retain(|p| !p.is_empty());
            w.kept = vec![Kept::default(); w.panes.len()];
        }
        if w.panes.iter().any(|p| !p.is_empty()) {
            keep.push(w);
        }
    }
    // The old order for windows that are not there now, else the order of tmux.
    for k in keep {
        let at = old.iter().position(|w| w.name == k.name && w.id == k.id).unwrap_or(now.len());
        now.insert(at.min(now.len()), k);
    }
    now
}

/// The window that a session belongs to.
fn window_of(saved: &Saved, s: &Session) -> String {
    saved.of(&s.name).map_or_else(|| s.window.clone(), |w| w.name.clone())
}

/// The sessions of a window in their order; empty names are panes without a session.
fn slots(config: &Config, saved: &Saved, window: &str) -> Vec<String> {
    let known = |n: &String| n.is_empty() || config.sessions.iter().any(|s| s.name == *n);
    let old = saved.window.iter().find(|w| w.name == window);
    let mut slots: Vec<String> = old.map(|w| w.panes.iter().filter(|p| known(p)).cloned().collect()).unwrap_or_default();
    let mut new: Vec<&Session> = config.sessions.iter().filter(|s| window_of(saved, s) == window && !slots.contains(&s.name)).collect();
    new.sort_by_key(|s| s.position.unwrap_or(u32::MAX));
    slots.extend(new.iter().map(|s| s.name.clone()));
    slots
}

pub fn note(f: &Finder, tmux: &Tmux, session: &str, pane: &str) {
    if let Some(server) = f.server.or_else(|| tmux.server()) {
        // At once: if the start fails, the next round uses this pane and does not make one more.
        f.state.set(session, Mark::Pane, &format!("{server} {pane}"));
    }
}

/// Where a session would start, in words. For a dry run.
pub fn plan(f: &Finder, s: &Session) -> String {
    match f.old_pane(&s.name) {
        Some(p) => format!("in its pane {p}"),
        None => format!("in a new pane of the window `{}`", window_of(&Saved::load(f.state), s)),
    }
}

/// The pane for a session: its old one, or a new one. Makes what is missing: the server, the
/// tmux session, the window with a pane for each of its sessions. The second value is a warning.
pub fn pane(config: &Config, f: &Finder, tmux: &Tmux, s: &Session) -> Result<(String, Option<String>), String> {
    if let Some(p) = f.old_pane(&s.name) {
        return Ok((p, None));
    }
    let saved = Saved::load(f.state);
    let mine = window_of(&saved, s);
    let mut warning = None;
    if !tmux.has_session() {
        let mut names: Vec<String> = saved.window.iter().map(|w| w.name.clone()).collect();
        for s in config.sessions.iter() {
            let w = window_of(&saved, s);
            if !names.contains(&w) {
                names.push(w);
            }
        }
        names.retain(|n| slots(config, &saved, n).iter().any(|s| !s.is_empty() && f.old_pane(s).is_none()));
        let mut first = None;
        for name in &names {
            let place = saved.window.iter().find(|w| w.name == *name);
            let pane = if first.is_none() {
                let screen = place.map_or(config.screen, |w| Screen(w.width, w.height));
                let (pane, w) = tmux.new_session(name, screen, &s.dir, None)?;
                warning = w;
                pane
            } else {
                tmux.new_window(name, &s.dir, None)?
            };
            first.get_or_insert(());
            fill(config, f, tmux, &saved, name, pane)?;
        }
    } else if let Some(w) = tmux.windows().iter().find(|w| w.name == mine) {
        beside(config, f, tmux, &saved, s, &w.id)?;
    } else {
        let pane = tmux.new_window(&mine, &s.dir, None)?;
        fill(config, f, tmux, &saved, &mine, pane)?;
    }
    let text = f.state.get(&s.name, Mark::Pane).unwrap_or_default();
    let pane = text.split_once(' ').map(|(_, p)| p.to_string()).ok_or("tmux gave no pane")?;
    Ok((pane, warning))
}

/// Makes all panes of a new window. Its first pane is there already.
fn fill(config: &Config, f: &Finder, tmux: &Tmux, saved: &Saved, window: &str, first: String) -> Result<(), String> {
    let mut slots = slots(config, saved, window);
    slots.retain(|s| s.is_empty() || f.old_pane(s).is_none());
    // Kept panes come back only after the tmux server is gone, by `panes.rs`. Without this, a
    // closed window of a session would bring back empty shells that the user closed.
    if config.panes.keep && !saved.server.is_empty() {
        slots.retain(|s| !s.is_empty());
    }
    let mut last = first;
    for (i, name) in slots.iter().enumerate() {
        let session = config.sessions.iter().find(|s| s.name == *name);
        if i > 0 {
            let dir = session.map_or_else(|| std::env::var_os("HOME").map(Into::into).unwrap_or_default(), |s| s.dir.clone());
            last = tmux.split(&last, false, &dir, None)?;
        }
        if session.is_some() {
            note(f, tmux, name, &last);
        }
    }
    let old = saved.window.iter().find(|w| w.name == window && w.panes.len() == slots.len());
    let same = old.is_some_and(|w| tmux.set_layout(&last, &w.layout).is_ok());
    if !same && slots.len() > 1 {
        tmux.tile(&last)?;
    }
    Ok(())
}

/// One more pane in a window that exists: next to the sessions that are its neighbours.
fn beside(config: &Config, f: &Finder, tmux: &Tmux, saved: &Saved, s: &Session, window: &str) -> Result<(), String> {
    let slots = slots(config, saved, &window_of(saved, s));
    let at = slots.iter().position(|n| *n == s.name).unwrap_or(slots.len());
    let here = |n: &String| f.old_pane(n).filter(|p| f.panes.iter().any(|q| q.id == *p && q.window == window));
    let before = slots.iter().take(at).rev().find_map(here);
    let after = slots.iter().skip(at + 1).find_map(here);
    let last = || f.panes.iter().filter(|p| p.window == window).max_by_key(|p| p.index).map(|p| p.id.clone());
    let pane = match (before, after) {
        (Some(p), _) => tmux.split(&p, false, &s.dir, None)?,
        (None, Some(p)) => tmux.split(&p, true, &s.dir, None)?,
        (None, None) => tmux.split(&last().ok_or("the window has no pane")?, false, &s.dir, None)?,
    };
    note(f, tmux, &s.name, &pane);
    // With all panes there again, the window can look as before.
    let count = f.panes.iter().filter(|p| p.window == window).count() + 1;
    if let Some(w) = saved.of(&s.name).filter(|w| w.panes.len() == count) {
        let _ = tmux.set_layout(&pane, &w.layout);
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn config() -> Config {
        let s = |n: &str| format!("[[session]]\nname='{n}'\ndir='/x'\ncommand='claude'\n");
        Config::parse(&format!("{}{}", s("a"), s("b")), std::path::Path::new("/h")).unwrap()
    }

    fn place(name: &str, id: &str, panes: &[&str]) -> Place {
        let kept = panes.iter().map(|p| Kept { dir: if p.is_empty() { format!("/{name}") } else { String::new() }, ..Kept::default() });
        Place {
            name: name.into(),
            id: id.into(),
            width: 200,
            height: 50,
            layout: "l".into(),
            panes: panes.iter().map(|p| p.to_string()).collect(),
            kept: kept.collect(),
        }
    }

    #[test]
    fn a_window_that_the_user_closed_is_forgotten() {
        let old = [place("x", "@1", &["", ""]), place("y", "@2", &[""])];
        let now = merge(&config(), &old, vec![place("y", "@2", &[""])], true, |_| false);
        assert_eq!(now, [place("y", "@2", &[""])]);
    }

    #[test]
    fn a_lost_session_keeps_its_window_but_not_a_second_one_of_the_same_name() {
        let old = [place("bash", "@1", &["a", ""]), place("bash", "@2", &[""])];
        let now = vec![place("bash", "@1", &[""]), place("bash", "@2", &[""])];
        let all = merge(&config(), &old, now, true, |s| s.name == "a");
        assert_eq!(all, old);
    }

    #[test]
    fn a_gone_window_of_a_session_that_is_off_keeps_only_its_place() {
        let old = [place("x", "@1", &["a", ""])];
        let all = merge(&config(), &old, Vec::new(), true, |_| false);
        assert_eq!(all[0].panes, ["a"]);
        assert_eq!(all[0].kept, [Kept::default()]);
    }

    #[test]
    fn a_picture_of_an_older_version_is_read() {
        let old = "[[window]]\nname = \"team\"\nwidth = 200\nheight = 50\nlayout = \"l\"\npanes = [\"a\", \"\"]\n";
        let saved: Saved = toml::from_str(old).unwrap();
        assert!(saved.server.is_empty() && saved.window[0].id.is_empty() && saved.window[0].kept.is_empty());
        assert_eq!(saved.window[0].panes, ["a", ""]);
        // And it is written as it was.
        assert_eq!(toml::to_string(&saved).unwrap(), old);
    }

    #[test]
    fn a_picture_with_panes_comes_back_as_it_was_written() {
        let mut w = place("x", "@1", &["a", ""]);
        w.kept[1].run = vec!["buildq".into(), "top".into()];
        let saved = Saved { server: "7:9".into(), window: vec![w.clone()] };
        let again: Saved = toml::from_str(&toml::to_string(&saved).unwrap()).unwrap();
        assert_eq!((again.server.as_str(), again.window), ("7:9", vec![w]));
    }
}
