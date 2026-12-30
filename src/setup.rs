//! `roost install`, `uninstall`, `doctor` and `init`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::agent::wrap_home;
use crate::config::{Config, Session};
use crate::env::{self, Env};
use crate::folder;
use crate::procs::Table;
use crate::round::{check, held, Round};
use crate::tmux::Pane;
use crate::util::{ago, now, quote, run, say, which};

const LIMIT: Duration = Duration::from_secs(30);
/// The first line of the files that roost writes for systemd. Files without it are not touched.
const OURS: &str = "# Written by `roost install`; `roost uninstall` removes it.\n";

fn found(name: &str) -> Option<PathBuf> {
    which(name, Path::new("/"))
}

fn units(home: &Path) -> [PathBuf; 2] {
    let dir = home.join(".config/systemd/user");
    [dir.join("roost.service"), dir.join("roost.timer")]
}

/// One value for a systemd file: `%`, `\` and `"` have a meaning there.
fn unit_word(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%"))
}

fn service(words: &[String]) -> String {
    let start: Vec<String> = words.iter().map(|w| unit_word(w).replace('$', "$$")).collect();
    let mut env = String::new();
    // The search path of now: the agent programs are often in a folder that systemd does not know.
    for name in ["PATH", "SHELL", "TMUX_TMPDIR"] {
        if let Ok(v) = std::env::var(name) {
            env += &format!("Environment={}\n", unit_word(&format!("{name}={v}")));
        }
    }
    format!(
        "{OURS}[Unit]\nDescription=roost: one look after the agent sessions\n\n[Service]\nType=oneshot\n{env}ExecStart={}\nTimeoutStartSec=30min\n# Never end what a round has started.\nKillMode=process\n",
        start.join(" ")
    )
}

fn timer() -> String {
    format!("{OURS}[Unit]\nDescription=roost: look after the agent sessions each minute\n\n[Timer]\nOnBootSec=1min\nOnUnitInactiveSec=1min\nAccuracySec=5s\n\n[Install]\nWantedBy=timers.target\n")
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    let d = run(Command::new("systemctl").arg("--user").args(args), LIMIT)?;
    if d.ok() {
        Ok(())
    } else {
        Err(format!("systemctl --user {}: {}", args.join(" "), d.why()))
    }
}

/// `words` is the command of one round.
pub fn install(home: &Path, words: &[String], dry: bool) -> Result<(), String> {
    let files = units(home).into_iter().zip([service(words), timer()]);
    if dry {
        for (path, text) in files {
            say(&format!("would write {}:\n{text}", path.display()));
        }
        say("would run: systemctl --user daemon-reload; systemctl --user enable --now roost.timer");
        return Ok(());
    }
    if found("systemctl").is_none() {
        return Err("there is no systemd here. Let `roost watch` run in a pane, or call `roost tick` each minute with cron".into());
    }
    for (path, text) in files {
        if std::fs::read_to_string(&path).is_ok_and(|t| !t.starts_with(OURS)) {
            return Err(format!("{} exists and is not from roost; I did not change it", path.display()));
        }
        let dir = path.parent().unwrap_or(home);
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
        crate::util::write_whole(&path, &text)?;
    }
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--now", "roost.timer"])?;
    say("installed: one round each minute (systemd user timer roost.timer)");
    if lingers() == Some(false) {
        say("The timer runs only while you are logged in. For a start after a reboot: loginctl enable-linger");
    }
    Ok(())
}

pub fn uninstall(home: &Path, dry: bool) -> Result<(), String> {
    let ours = |p: &PathBuf| std::fs::read_to_string(p).is_ok_and(|t| t.starts_with(OURS));
    let files: Vec<PathBuf> = units(home).into_iter().filter(ours).collect();
    if files.is_empty() {
        say("roost is not installed; nothing to do");
        return Ok(());
    }
    if dry {
        for f in files {
            say(&format!("would stop roost.timer and remove {}", f.display()));
        }
        return Ok(());
    }
    systemctl(&["disable", "--now", "roost.timer"])?;
    for f in files {
        std::fs::remove_file(&f).map_err(|e| format!("cannot remove {}: {e}", f.display()))?;
    }
    systemctl(&["daemon-reload"])?;
    say("removed the timer. The sessions run on; the settings and the state are still there");
    Ok(())
}

/// Does systemd keep the services of this user while the user is not logged in?
fn lingers() -> Option<bool> {
    let d =
        run(Command::new("loginctl").args(["show-user", "--property=Linger", "--value"]).arg(std::env::var("USER").ok()?), LIMIT).ok()?;
    match d.out.trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

/// What is here, and what does not work without the rest. True: roost can work.
pub fn doctor(round: &Round) -> bool {
    let mut good = true;
    let mut line = |ok: bool, needed: bool, text: String| {
        good &= ok || !needed;
        say(&format!(
            "{} {text}",
            if ok {
                "ok  "
            } else if needed {
                "BAD "
            } else {
                "-   "
            }
        ));
    };
    let tmux = run(Command::new("tmux").arg("-V"), LIMIT);
    match tmux {
        Ok(d) if d.ok() => line(true, true, d.out.trim().to_string()),
        _ => line(false, true, "tmux is not installed; roost needs it".into()),
    }
    let sessions = &round.config.sessions;
    let coor = sessions.iter().any(|s| s.home.is_some());
    line(
        found("coor").is_some(),
        coor,
        match (found("coor"), coor) {
            (Some(p), _) => format!("coor: {}", p.display()),
            (None, true) => "coor is not installed: sessions with a `home` cannot start".into(),
            (None, false) => "coor is not installed; no session needs it".into(),
        },
    );
    match found("buildq") {
        Some(p) => line(true, false, format!("buildq: {}; a waiting build counts as busy too", p.display())),
        None => line(false, false, "buildq is not installed; roost sees builds by their programs".into()),
    }
    for tool in ["claude", "codex"] {
        match found(tool) {
            Some(p) => line(true, false, format!("{tool}: {}", p.display())),
            None => line(false, false, format!("{tool} is not on the search path")),
        }
    }
    let user = systemctl(&["show", "--property=Version"]);
    line(
        user.is_ok(),
        false,
        match &user {
            Ok(()) => "systemd for this user works".into(),
            Err(e) => format!(
                "no systemd for this user ({e}): no timer, use `roost watch`; a tmux server ends together with the service that starts it"
            ),
        },
    );
    if user.is_ok() {
        let on = systemctl(&["is-active", "--quiet", "roost.timer"]).is_ok();
        line(on, false, if on { "the timer runs".into() } else { "the timer does not run: `roost install`".into() });
        if lingers() == Some(false) {
            line(false, false, "after a reboot the timer waits for your login; `loginctl enable-linger` changes that".into());
        }
    }
    match round.state.get_common("last").and_then(|t| t.parse::<u64>().ok()) {
        Some(t) => {
            let age = now().saturating_sub(t);
            line(age < 600, false, format!("last round {} ago", ago(age)));
        }
        None => line(false, false, "no round has run yet".into()),
    }
    if sessions.iter().any(|s| s.repo.is_some()) && found("git").is_none() {
        line(false, false, "git is not installed; `roost setup` needs it".into());
    }
    if sessions.is_empty() {
        line(false, true, "the settings name no session".into());
    }
    let f = round.look();
    for s in sessions {
        let place = match f.pid(s) {
            Some(p) => format!(
                "runs (process {p}{})",
                f.pane_of(p).map_or(", in no pane of this tmux server: it cannot be restarted".into(), |p| format!(", pane {}", p.id))
            ),
            None => "does not run".into(),
        };
        match check(s) {
            Ok(()) => line(true, true, format!("{}: can start, {place}", s.name)),
            Err(e) => line(false, true, format!("{}: cannot start: {e}; {place}", s.name)),
        }
        if s.dir.is_dir() {
            if let Some(h) = held(s) {
                line(false, false, format!("{}: would wait now for {}: {}", s.name, h.what, h.why));
            }
            if let Some(repo) = &s.repo {
                if found("git").is_some() && !folder::comes_from(&s.dir, repo) {
                    line(
                        false,
                        false,
                        format!("{}: {} does not come from {}; roost leaves it as it is", s.name, s.dir.display(), repo.from),
                    );
                }
            }
        }
        if let Some(repo) = s.repo.as_ref().filter(|r| !r.base) {
            line(true, false, format!("{}: its repo is {}", s.name, repo.from));
        }
        if let Some(t) = s.temp.as_ref().filter(|t| env::others_see(t)) {
            line(false, false, format!("{}: others can look into its temp {}; `chmod 700` changes that", s.name, t.display()));
        }
    }
    let kept = &round.config.panes;
    if kept.keep {
        line(true, false, format!("kept panes: on, {} command lines are started again", kept.restart.len()));
        for program in kept.restart.iter().filter_map(|e| e.first()).filter(|p| found(p).is_none()) {
            line(false, false, format!("panes: there is no program `{program}` of `restart` on the search path"));
        }
    } else if !kept.restart.is_empty() {
        line(false, false, "panes: `restart` has no effect without `keep = true`".into());
    }
    let mut without: Vec<(&str, Vec<&str>)> = Vec::new();
    for s in sessions.iter().filter(|s| s.remote_control) {
        let Some(why) = Env::of(s).ok().and_then(|e| env::no_remote_control(s, &e)) else { continue };
        match without.iter_mut().find(|(w, _)| *w == why) {
            Some((_, names)) => names.push(&s.name),
            None => without.push((why, vec![&s.name])),
        }
    }
    for (why, names) in without {
        line(false, false, format!("no remote control for {}: {why}", names.join(", ")));
    }
    good
}

/// The arguments of an agent without those that name a conversation.
fn without_resume(args: &[String]) -> Vec<String> {
    let mut new = Vec::new();
    let mut args = args.iter().peekable();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--continue" | "-c" => {}
            "--resume" | "-r" | "resume" => {
                args.next_if(|v| !v.starts_with('-') || *v == "--last");
            }
            a if a.starts_with("--resume=") => {}
            // coor adds its rules for claude at the end, again at each start.
            "--disallowedTools" => while args.next_if(|v| !v.starts_with("--")).is_some() {},
            _ => new.push(a.clone()),
        }
    }
    new
}

fn session_name(args: &[String], home: Option<&Path>, dir: &Path) -> String {
    let given = args.iter().position(|a| a == "-n" || a == "--name").and_then(|i| args.get(i + 1)).cloned();
    let base = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
    let of_home = || home.and_then(base).map(|n| n.trim_start_matches(".coor-").trim_start_matches('.').to_string());
    let text = given.or_else(of_home).or_else(|| base(dir)).unwrap_or_default();
    let text: String = text.chars().map(|c| if c.is_ascii_alphanumeric() || "-_".contains(c) { c } else { '-' }).collect();
    let text = text.trim_matches(['-', '_']);
    if text.is_empty() || text == "all" {
        "agent".into()
    } else {
        text.into()
    }
}

fn toml_text(text: &str) -> String {
    toml::Value::String(text.into()).to_string()
}

/// Settings for the sessions that run in tmux now.
pub fn write_settings(table: &Table, panes: &[Pane], home: &Path) -> Result<String, String> {
    let mut all: Vec<_> = table.all.values().collect();
    all.sort_by_key(|p| p.started);
    let mut found: Vec<(&Pane, String)> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut taken: Vec<u32> = Vec::new();
    // First the sessions under coor, then agents without it. What runs below one of them belongs to it.
    for with_coor in [true, false] {
        for p in &all {
            let coor = wrap_home(p);
            let line = table.line_up(p.pid);
            if line.iter().any(|p| taken.contains(p)) || coor.is_some() != with_coor {
                continue;
            }
            let (name, args) = p.program();
            let tool = ["claude", "codex"].iter().find(|t| **t == name);
            let words: Vec<String> = match (&coor, tool) {
                (Some(_), _) => args.iter().skip_while(|a| *a != "--").skip(1).cloned().collect(),
                (None, Some(t)) => std::iter::once(t.to_string()).chain(args.iter().cloned()).collect(),
                (None, None) => continue,
            };
            let pane = line.iter().find_map(|q| panes.iter().find(|x| x.pid == *q));
            let (Some(pane), Some(dir)) = (pane, Table::cwd(p.pid)) else { continue };
            let Some((first, rest)) = words.split_first() else { continue };
            taken.push(p.pid);
            let rest = without_resume(rest);
            let base = session_name(&rest, coor.as_deref(), &dir);
            let mut name = base.clone();
            let mut i = 2;
            while names.contains(&name) {
                name = format!("{base}-{i}");
                i += 1;
            }
            let command: Vec<String> = std::iter::once(first).chain(&rest).map(|w| quote(w)).collect();
            let short = |p: &Path| match p.strip_prefix(home) {
                Ok(rest) if !rest.as_os_str().is_empty() => format!("~/{}", rest.display()),
                _ => p.display().to_string(),
            };
            let mut text = format!(
                "[[session]]\nname = {}\ndir = {}\ncommand = {}\n",
                toml_text(&name),
                toml_text(&short(&dir)),
                toml_text(&command.join(" "))
            );
            let tool_arg = args.iter().take_while(|a| *a != "--").skip_while(|a| *a != "--tool").nth(1).filter(|_| coor.is_some());
            if let Some(t) = tool_arg.filter(|t| *t != "claude" && *t != first) {
                text += &format!("tool = {}\n", toml_text(t));
            }
            if let Some(h) = &coor {
                text += &format!("home = {}\n", toml_text(&short(h)));
            }
            text += &format!("window = {}\n", toml_text(&pane.window_name.replace([':', '.', '#'], "-")));
            names.push(name);
            found.push((pane, text));
        }
    }
    if found.is_empty() {
        return Err("no agent session runs in tmux now. Start one first, or write the settings by hand (see README)".into());
    }
    found.sort_by_key(|(p, _)| (p.session.clone(), p.window_index, p.index));
    let session = found.first().map(|(p, _)| p.session.clone()).unwrap_or_default();
    let mut text = format!("# Written by `roost init` from the sessions that ran then. Check it, above all `command`.\n# Every setting is in the README.\ntmux_session = {}\n", toml_text(&session));
    for (_, s) in found {
        text += "\n";
        text += &s;
    }
    Config::parse(&text, home).map_err(|e| format!("the sessions of now give no valid settings: {e}\n{text}"))?;
    Ok(text)
}

/// For messages: the names of sessions.
pub fn names(sessions: &[Session]) -> String {
    sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn arguments_without_a_conversation() {
        let f = |t: &str| without_resume(&t.split(' ').map(String::from).collect::<Vec<_>>()).join(" ");
        assert_eq!(f("-n a --resume 12-3 --model x"), "-n a --model x");
        assert_eq!(f("--continue --model x"), "--model x");
        assert_eq!(f("--yolo resume --last"), "--yolo");
        assert_eq!(f("--resume --disallowedTools a b --model x"), "--model x");
    }

    #[test]
    fn the_service_ends_nothing_and_keeps_odd_paths() {
        let t = service(&["/a b/50%/roost".into(), "tick".into()]);
        assert!(t.contains("KillMode=process") && t.contains("ExecStart=\"/a b/50%%/roost\" \"tick\""), "{t}");
        assert!(timer().contains("WantedBy=timers.target"));
    }
}
