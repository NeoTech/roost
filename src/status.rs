//! `roost status`

use serde_json::json;

use crate::layout::Saved;
use crate::panes;
use crate::round::Round;
use crate::state::Mark;
use crate::util::{ago, clock, now, say};

pub fn show(round: &Round, as_json: bool) {
    let state = round.state;
    let f = round.look();
    let last: Option<u64> = state.get_common("last").and_then(|t| t.parse().ok());
    let all_off = state.get_common("all-off").is_some();
    let mut rows = Vec::new();
    let mut list = Vec::new();
    for s in &round.config.sessions {
        let n = s.name.as_str();
        let pid = f.pid(s);
        let pane = pid.and_then(|p| f.pane_of(p)).map(|p| p.id.clone()).or_else(|| f.old_pane(n));
        let down = state.time(n, Mark::Down).filter(|_| pid.is_none());
        let off = state.get(n, Mark::Off);
        let want = state.get(n, Mark::Want);
        let starts = state.starts(n).len();
        let id = state.get(n, Mark::Conversation);
        let waits = state.get(n, Mark::Waits).filter(|_| pid.is_none() && off.is_none());
        let waits = waits.as_deref().and_then(|t| t.split_once(' ')).and_then(|(t, why)| Some((t.parse::<u64>().ok()?, why)));
        list.push(json!({
            "name": n, "runs": pid.is_some(), "pid": pid, "pane": pane, "down_since": down,
            "off": off, "restart_waits": want.is_some(), "starts_last_hour": starts, "conversation": id,
            "waits_since": waits.map(|w| w.0), "waits_for": waits.map(|w| w.1),
        }));
        let mut text = match (pid, down) {
            (Some(p), _) => format!("runs (process {p})"),
            (None, Some(t)) => format!("DOWN for {}", ago(now().saturating_sub(t))),
            (None, None) => "DOWN".into(),
        };
        if let Some((since, why)) = waits {
            let (what, why) = why.split_once(": ").unwrap_or((why, ""));
            text += &format!(", waits for {what} since {} ({why})", clock(since));
        }
        if let Some(p) = pane {
            text += &format!(", pane {p}");
        }
        if let Some(o) = off {
            text += &format!(", off ({o})");
        }
        if let Some(w) = want {
            text += if w.ends_with("waits") { ", its restart waits until it is not busy" } else { ", restart asked" };
        }
        if starts > 0 {
            text += &format!(", {starts} starts in the last hour");
        }
        rows.push((n, text));
    }
    let saved = round.config.panes.keep.then(|| Saved::load(state)).filter(|s| !s.server.is_empty());
    let waiting = saved.as_ref().is_some_and(|s| round.tmux.identity().as_ref() != Some(&s.server));
    let kept = saved.as_ref().map(panes::lines).unwrap_or_default();
    if as_json {
        let windows: Vec<_> = kept.iter().map(|(w, what)| json!({ "window": w, "panes": what })).collect();
        let panes = json!({ "waiting": waiting, "windows": windows });
        say(&json!({ "last_round": last, "all_off": all_off, "sessions": list, "panes": panes }).to_string());
        return;
    }
    say(&match last {
        Some(t) => format!("last round {} ago{}", ago(now().saturating_sub(t)), if all_off { ", ALL OFF" } else { "" }),
        None => "no round has run yet: `roost install` or `roost watch`".into(),
    });
    let width = rows.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
    for (n, text) in rows {
        say(&format!("{n:width$}  {text}"));
    }
    for (window, what) in kept {
        let waiting = if waiting { ", to be brought back" } else { "" };
        say(&format!("kept window `{window}`{waiting}: {what}"));
    }
    for e in state.last_events(5) {
        say(&e);
    }
}
