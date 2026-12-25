//! Windows and panes: which session has which place, and how it looked before.
//!
//! `save` writes the windows of the sessions into `layout.toml`. After a loss of the tmux
//! server the same windows are made again: same names, same order, same layout.

use serde::{Deserialize, Serialize};

use crate::agent::Finder;
use crate::config::{Config, Screen, Session};
use crate::state::{Mark, State};
use crate::tmux::Tmux;

const FILE: &str = "layout.toml";

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    window: Vec<Place>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Place {
    name: String,
    width: u32,
    height: u32,
    layout: String,
    /// The session in each pane; empty for a pane that is no session.
    panes: Vec<String>,
}

impl Saved {
    fn load(state: &State) -> Saved {
        state.get_common(FILE).and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    fn of(&self, session: &str) -> Option<&Place> {
        self.window.iter().find(|w| w.panes.iter().any(|p| p == session))
    }
}

/// Writes down the windows in which sessions are.
pub fn save(config: &Config, f: &Finder, tmux: &Tmux) {
    let state = f.state;
    let old = Saved::load(state);
    let mut now: Vec<Place> = Vec::new();
    for w in tmux.windows() {
        let mut panes: Vec<_> = f.panes.iter().filter(|p| p.window == w.id && p.session == tmux.session).collect();
        panes.sort_by_key(|p| p.index);
        let who = |pane: &str| config.sessions.iter().find(|s| f.old_pane(&s.name).as_deref() == Some(pane));
        let names: Vec<String> = panes.iter().map(|p| who(&p.id).map(|s| s.name.clone()).unwrap_or_default()).collect();
        if names.iter().any(|n| !n.is_empty()) {
            now.push(Place { name: w.name, width: w.width, height: w.height, layout: w.layout, panes: names });
        }
    }
    // A window that has lost the pane of a session which roost will bring back is not the
    // picture to keep. Take the old one until the pane is there again.
    let lost = |s: &Session| f.old_pane(&s.name).is_none() && !state.has(&s.name, Mark::Off);
    let mut keep: Vec<Place> = Vec::new();
    for w in &old.window {
        let mut w = w.clone();
        let broken = config.sessions.iter().any(|s| w.panes.contains(&s.name) && lost(s));
        if broken {
            now.retain(|n| n.name != w.name);
        } else if now.iter().any(|n| n.name == w.name) {
            continue;
        }
        for p in &mut w.panes {
            if now.iter().any(|n| n.panes.contains(p)) || !config.sessions.iter().any(|s| s.name == *p) {
                p.clear();
            }
        }
        if w.panes.iter().any(|p| !p.is_empty()) {
            keep.push(w);
        }
    }
    // The old order for windows that are not there now, else the order of tmux.
    for k in keep {
        let at = old.window.iter().position(|w| w.name == k.name).unwrap_or(now.len());
        now.insert(at.min(now.len()), k);
    }
    if now.is_empty() {
        return;
    }
    if let Ok(text) = toml::to_string(&Saved { window: now }) {
        state.set_common(FILE, &text);
    }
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

fn note(f: &Finder, tmux: &Tmux, session: &str, pane: &str) {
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
                let (pane, w) = tmux.new_session(name, screen, &s.dir)?;
                warning = w;
                pane
            } else {
                tmux.new_window(name, &s.dir)?
            };
            first.get_or_insert(());
            fill(config, f, tmux, &saved, name, pane)?;
        }
    } else if let Some(w) = tmux.windows().iter().find(|w| w.name == mine) {
        beside(config, f, tmux, &saved, s, &w.id)?;
    } else {
        let pane = tmux.new_window(&mine, &s.dir)?;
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
    let mut last = first;
    for (i, name) in slots.iter().enumerate() {
        let session = config.sessions.iter().find(|s| s.name == *name);
        if i > 0 {
            let dir = session.map_or_else(|| std::env::var_os("HOME").map(Into::into).unwrap_or_default(), |s| s.dir.clone());
            last = tmux.split(&last, false, &dir)?;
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
        (Some(p), _) => tmux.split(&p, false, &s.dir)?,
        (None, Some(p)) => tmux.split(&p, true, &s.dir)?,
        (None, None) => tmux.split(&last().ok_or("the window has no pane")?, false, &s.dir)?,
    };
    note(f, tmux, &s.name, &pane);
    // With all panes there again, the window can look as before.
    let count = f.panes.iter().filter(|p| p.window == window).count() + 1;
    if let Some(w) = saved.of(&s.name).filter(|w| w.panes.len() == count) {
        let _ = tmux.set_layout(&pane, &w.layout);
    }
    Ok(())
}
