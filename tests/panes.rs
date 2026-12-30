//! `[panes] keep`: the panes that are no sessions, against an own tmux server.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod lab;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use lab::{text, wait, Lab};

/// A program that stays, and says that it was started.
const STAYS: &str = "#!/bin/bash\necho \"${0##*/} $*\" >>\"$LAB/started\"\nread -r x <>\"$LAB/fifo\"\n";

const PANES: &str = "[panes]\nkeep = true\nrestart = [\"buildq top\", \"dash-view\", \"log-view\"]\n";

/// One session, `one`, in the window `team`; the panes of the test come beside it.
fn lab(name: &str) -> Lab {
    let lab = Lab::new(name);
    for program in ["buildq", "dash-view", "log-view", "editor"] {
        lab.program(program, STAYS);
    }
    for dir in ["a", "b"] {
        fs::create_dir_all(lab.home.join(dir)).unwrap();
    }
    let one = lab.session("one", "window = \"team\"");
    lab.settings(&format!("{PANES}{one}"));
    lab
}

/// The command line of what is in front in a pane, without paths: empty for a shell.
fn front(pane_pid: &str) -> String {
    let stat = fs::read_to_string(format!("/proc/{pane_pid}/stat")).unwrap_or_default();
    let group = stat.rsplit_once(')').and_then(|(_, t)| t.split_whitespace().nth(5)).unwrap_or_default();
    if group == pane_pid {
        return String::new();
    }
    let raw = fs::read(format!("/proc/{group}/cmdline")).unwrap_or_default();
    let words: Vec<String> = raw.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).filter(|a| !a.is_empty()).collect();
    let words = words.iter().skip_while(|w| w.ends_with("/bash")).map(|w| w.rsplit('/').next().unwrap());
    words.collect::<Vec<_>>().join(" ")
}

/// All panes, in order: window, place, size, folder and what runs.
fn picture(lab: &Lab) -> Vec<String> {
    let format = "#{window_name}|#{pane_index}|#{pane_left},#{pane_top} #{pane_width}x#{pane_height}|#{pane_current_path}|#{pane_pid}";
    let all = lab.tmux(&["list-panes", "-s", "-t", "lab", "-F", format]);
    all.lines()
        .map(|l| {
            let (place, pid) = l.rsplit_once('|').unwrap();
            let program = front(pid);
            let program = if program.starts_with("claude") || program.starts_with("coor") { "agent".into() } else { program };
            format!("{}|{program}", place.replace(lab.home.to_str().unwrap(), "~"))
        })
        .collect()
}

fn split(lab: &Lab, target: &str, dir: &str, line: &str) -> String {
    let dir = lab.home.join(dir);
    let pane = lab.tmux(&["split-window", "-d", "-P", "-F", "#{pane_id}", "-t", target, "-c", dir.to_str().unwrap()]);
    run_in(lab, &pane, line);
    lab.tmux(&["select-layout", "-t", target, "tiled"]);
    pane
}

fn run_in(lab: &Lab, pane: &str, line: &str) {
    if line.is_empty() {
        return;
    }
    let pid = lab.tmux(&["display-message", "-p", "-t", pane, "#{pane_pid}"]);
    wait("the shell", || lab.tmux(&["capture-pane", "-p", "-t", pane]).contains('$'));
    lab.tmux(&["send-keys", "-t", pane, line, "Enter"]);
    wait(line, || !front(&pid).is_empty());
}

/// Two windows with the same name beside the window of the session, and in it panes on both
/// sides of the session.
fn arrange(lab: &Lab) -> Vec<String> {
    lab.tick();
    let one = lab.pane("one");
    let before = lab.tmux(&["split-window", "-d", "-b", "-h", "-P", "-F", "#{pane_id}", "-t", &one, "-c", lab.home.to_str().unwrap()]);
    run_in(lab, &before, "dash-view");
    let after = split(lab, &one, "a", "buildq top");
    split(lab, &after, "b", "");
    split(lab, &after, "a", "editor --token=hunter2 notes");
    split(lab, &after, "b", "log-view");
    lab.tmux(&["select-layout", "-t", "lab:team", "main-vertical"]);
    lab.tmux(&["resize-pane", "-t", &one, "-x", "57"]);
    let cwd = lab.home.join("b");
    for _ in 0..2 {
        let first = lab.tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "lab:", "-n", "bash", "-c", cwd.to_str().unwrap()]);
        lab.tmux(&["split-window", "-d", "-h", "-t", &first, "-c", lab.home.join("a").to_str().unwrap()]);
    }
    lab.tick();
    picture(lab)
}

fn lose_server(lab: &Lab) {
    lab.tmux(&["kill-server"]);
    wait("the end of the server", || {
        lab.processes().iter().all(|p| !fs::read_to_string(format!("/proc/{p}/comm")).is_ok_and(|c| c.starts_with("tmux")))
            && lab.pid("one").is_none()
    });
}

fn started(lab: &Lab) -> Vec<String> {
    let mut all: Vec<String> = lab.file("started").lines().map(|l| l.trim().to_string()).collect();
    all.sort();
    all
}

fn state(lab: &Lab, name: &str) -> String {
    fs::read_to_string(lab.home.join(".local/state/roost").join(name)).unwrap_or_default()
}

/// What the picture has to be after the restore: all but the program that is not in the list.
fn wanted(before: &[String]) -> Vec<String> {
    before.iter().map(|l| l.replace("|editor --token=hunter2 notes", "|")).collect()
}

fn comes_back(lab: &Lab, before: &[String]) {
    wait("the programs", || picture(lab) == wanted(before));
    assert_eq!(picture(lab), wanted(before));
}

#[test]
fn all_panes_come_back_where_they_were() {
    let lab = lab("panes-back");
    let before = arrange(&lab);
    assert_eq!(before.len(), 10, "{before:#?}");
    let layout = lab.home.join(".local/state/roost/layout.toml");
    assert_eq!(fs::metadata(&layout).unwrap().permissions().mode() & 0o777, 0o600);
    let text = state(&lab, "layout.toml");
    assert!(text.contains("ran = \"editor\"") && !text.contains("hunter2") && !text.contains("notes"), "{text}");
    lose_server(&lab);
    // Nothing of the good picture is lost before the panes are back.
    lab.ok(&["save"]);
    assert_eq!(state(&lab, "layout.toml"), text);
    let status = lab.ok(&["status"]);
    assert!(status.contains("to be brought back") && status.contains("`buildq top`") && status.contains("session one"), "{status}");
    let out = lab.ok(&["tick", "--dry-run"]);
    assert!(out.contains("would bring back the window `team`") && out.contains("`dash-view`"), "{out}");
    assert_eq!(state(&lab, "layout.toml"), text);
    assert!(lab.tmux(&["list-sessions"]).contains("no server") || lab.tmux(&["list-sessions"]).contains("error connecting"));

    fs::write(lab.dir.join("started"), "").unwrap();
    let out = lab.tick();
    assert!(out.contains("brought back the windows"), "{out}");
    comes_back(&lab, &before);
    assert!(lab.pid("one").is_some(), "{out}");
    assert_eq!(started(&lab), ["buildq top", "dash-view", "log-view"]);
    let screens: String = lab
        .tmux(&["list-panes", "-s", "-t", "lab", "-F", "#{pane_id}"])
        .lines()
        .map(|p| lab.tmux(&["capture-pane", "-p", "-J", "-t", p]))
        .collect();
    assert!(screens.contains("roost: `editor` ran here; it is not started again"), "{screens}");
    // Once only.
    lab.tick();
    assert_eq!(picture(&lab), wanted(&before));
    assert_eq!(started(&lab).len(), 3);
    // And once more after the next loss.
    lose_server(&lab);
    lab.tick();
    comes_back(&lab, &wanted(&before));
}

#[test]
fn what_the_user_closes_or_ends_stays_so() {
    let lab = lab("panes-closed");
    let before = arrange(&lab);
    lose_server(&lab);
    lab.tick();
    comes_back(&lab, &before);
    fs::write(lab.dir.join("started"), "").unwrap();
    let pane_of = |program: &str| {
        let all = lab.tmux(&["list-panes", "-s", "-t", "lab", "-F", "#{pane_id} #{pane_pid}"]);
        all.lines().filter_map(|l| l.split_once(' ')).find(|(_, pid)| front(pid) == program).unwrap().0.to_string()
    };
    lab.tmux(&["kill-pane", "-t", &pane_of("dash-view")]);
    lab.tmux(&["send-keys", "-t", &pane_of("log-view"), "C-c"]);
    lab.tmux(&["kill-window", "-t", "lab:2"]);
    wait("the end of the program", || !picture(&lab).iter().any(|l| l.ends_with("log-view")));
    let now = picture(&lab);
    for _ in 0..2 {
        lab.tick();
    }
    assert_eq!(picture(&lab), now);
    assert!(started(&lab).is_empty(), "{:?}", started(&lab));
    // Also when the session loses its pane, the closed panes do not come back with it.
    lab.tmux(&["kill-window", "-t", "lab:team"]);
    wait("the end", || lab.pid("one").is_none());
    lab.tick();
    assert!(lab.pid("one").is_some());
    assert_eq!(picture(&lab).len(), 3, "{:#?}", picture(&lab));
    assert!(started(&lab).is_empty());
}

#[test]
fn a_closed_tmux_session_stays_closed_while_the_server_runs() {
    let lab = lab("panes-session");
    lab.tmux(&["new-session", "-d", "-s", "other"]);
    arrange(&lab);
    lab.ok(&["off", "one"]);
    lab.tmux(&["kill-session", "-t", "=lab"]);
    wait("the end", || lab.pid("one").is_none());
    lab.tick();
    assert!(!lab.tmux(&["list-sessions"]).contains("lab:"));
    lose_server(&lab);
    lab.tick();
    assert!(lab.tmux(&["list-sessions"]).contains("no server") || lab.tmux(&["list-sessions"]).contains("error connecting"));
}

/// roost is ended right after one of its commands to tmux; the next round goes on.
#[test]
fn a_restore_that_was_stopped_makes_nothing_twice() {
    let cuts = [
        ("new-session", 1),
        ("split-window", 1),
        ("split-window", 4),
        ("new-window", 1),
        ("select-layout", 1),
        ("Enter", 1),
        (" -l ", 2),
        ("@roost-typed 1", 2),
    ];
    for (i, (word, n)) in cuts.into_iter().enumerate() {
        let lab = lab(&format!("panes-cut-{i}"));
        let before = arrange(&lab);
        lose_server(&lab);
        fs::write(lab.dir.join("started"), "").unwrap();
        fs::remove_file(lab.dir.join("bin/tmux")).unwrap();
        lab.link_as("tmux", "real-tmux");
        lab.program(
            "tmux",
            "#!/bin/bash\n\"$LAB/bin/real-tmux\" \"$@\"\ne=$?\nif [ -s \"$LAB/cut\" ]; then\n    { read -r left; IFS= read -r word; } <\"$LAB/cut\"\n    if [[ \" $* \" == *\"$word\"* ]]; then\n        left=$((left - 1))\n        if [ $left -gt 0 ]; then printf '%s\\n%s\\n' $left \"$word\" >\"$LAB/cut\"; else : >\"$LAB/cut\"; kill -9 $PPID; fi\n    fi\nfi\nexit $e\n",
        );
        fs::write(lab.dir.join("cut"), format!("{n}\n{word}\n")).unwrap();
        let o = lab.roost(&["tick"]);
        assert!(!o.status.success() && lab.file("cut").is_empty(), "{word} {n}: {}", text(&o));
        lab.tick();
        wait(&format!("the picture after a stop at {word} {n}"), || picture(&lab) == wanted(&before));
        lab.tick();
        assert_eq!(picture(&lab), wanted(&before), "{word} {n}");
        assert_eq!(started(&lab), ["buildq top", "dash-view", "log-view"], "{word} {n}");
    }
}

#[test]
fn two_rounds_at_once_make_nothing_twice() {
    let lab = lab("panes-two");
    let before = arrange(&lab);
    lose_server(&lab);
    fs::write(lab.dir.join("started"), "").unwrap();
    std::thread::scope(|s| {
        let rounds = [s.spawn(|| lab.tick()), s.spawn(|| lab.tick()), s.spawn(|| lab.ok(&["up"]))];
        for r in rounds {
            r.join().unwrap();
        }
    });
    comes_back(&lab, &before);
    assert_eq!(started(&lab), ["buildq top", "dash-view", "log-view"]);
}

#[test]
fn a_tmux_session_of_the_user_is_left_as_it_is() {
    let lab = lab("panes-aside");
    arrange(&lab);
    lose_server(&lab);
    let text = state(&lab, "layout.toml");
    lab.tmux(&["new-session", "-d", "-s", "lab", "-n", "mine"]);
    let out = lab.tick();
    assert!(out.contains("was there before roost"), "{out}");
    assert_eq!(state(&lab, "layout.before.toml").trim_end(), text.trim_end());
    // Its own pane, and one for the session.
    assert_eq!(lab.pane_count(), 2);
    assert_eq!(lab.tick(), "");
    assert_eq!(lab.pane_count(), 2);
}

#[test]
fn a_picture_without_panes_and_the_doctor() {
    let lab = lab("panes-old");
    let one = lab.session("one", "window = \"team\"");
    lab.settings(&one);
    lab.tick();
    lab.tmux(&["split-window", "-t", "lab:team"]);
    lab.tick();
    assert!(!state(&lab, "layout.toml").contains("server"));
    lose_server(&lab);
    // Switched on after the loss: the old picture holds no panes, so it is as before.
    lab.settings(&format!("[panes]\nkeep = true\nrestart = [\"no-such-view\", \"dash-view\"]\n{one}"));
    lab.tick();
    assert!(lab.pid("one").is_some());
    assert_eq!(lab.pane_count(), 2);
    assert!(state(&lab, "layout.toml").contains("server"));
    let out = lab.ok(&["doctor"]);
    assert!(out.contains("there is no program `no-such-view`") && !out.contains("no program `dash-view`"), "{out}");
}
