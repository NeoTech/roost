//! Runs the real program against an own tmux server with stand-in agents. The names
//! `lesson_N` are the lessons of DESIGN.md.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod lab;

use std::fs;
use std::process::Stdio;
use std::time::Duration;

use lab::{text, wait, Lab};

/// The normal laboratory: `boss` comes back always, `one` and `two` do not.
fn three(name: &str, more: &str) -> Lab {
    let lab = Lab::new(name);
    let boss = lab.session("boss", "window = \"lead\"\nalways = true\nload_check = false");
    let one = lab.session("one", "window = \"team\"\nposition = 1");
    let two = lab.session("two", "window = \"team\"\nposition = 2");
    lab.settings(&format!("{more}\n{two}{one}{boss}"));
    lab
}

fn runs(lab: &Lab, names: &[&str]) {
    for n in names {
        assert!(lab.pid(n).is_some(), "{n} does not run:\n{}", lab.ok(&["status"]));
    }
}

#[test]
fn empty_machine_and_lessons_1_and_6() {
    let lab = three("empty", "order = [\"boss\"]\nnotify = \"coor send -- \\\"$ROOST_TEXT\\\"\"");
    let out = lab.tick();
    runs(&lab, &["boss", "one", "two"]);
    let panes = lab.tmux(&["list-panes", "-a", "-F", "#{session_name} #{window_index} #{window_name} #{pane_id}"]);
    let place = |w: &str, n: &str| format!("lab {w} {}", lab.pane(n));
    let index = |n: &str| panes.lines().position(|l| l.starts_with("lab ") && l.ends_with(&lab.pane(n))).unwrap_or(99);
    assert_eq!(panes.lines().count(), 3, "{panes} {}", place("", "one"));
    assert_eq!((index("boss"), index("one"), index("two")), (0, 1, 2), "{panes}");
    assert!(panes.contains(" lead ") && panes.contains(" team "), "{panes}");
    // Started in the order of the settings, through coor, with a new conversation each.
    assert!(
        lab.file("coor.log").lines().next().unwrap().contains("/.coor-boss --tool claude -- claude -n boss"),
        "{}",
        lab.file("coor.log")
    );
    assert!(!lab.file("claude.log").contains("--continue") && out.contains("a new conversation"), "{out}");
    wait("the wake texts", || ["boss", "one", "two"].iter().all(|n| lab.file("got").contains(&format!("{n}: WAKE {n}"))));
    assert_eq!(lab.file("sent").lines().count(), 3, "{}", lab.file("sent"));

    // Lesson 6: the server has its own scope.
    assert!(lab.file("systemd-run.log").contains("--user --scope --collect --quiet tmux"), "{}", lab.file("systemd-run.log"));
    // Lesson 1: the server lives, and the lock is free.
    let server = lab.tmux(&["display-message", "-p", "#{pid}"]);
    let fds = fs::read_dir(format!("/proc/{server}/fd")).unwrap().flatten();
    let kept: Vec<_> = fds.filter_map(|e| fs::read_link(e.path()).ok()).filter(|p| p.starts_with(lab.home.join(".local"))).collect();
    assert!(kept.is_empty(), "{kept:?}");
    assert_eq!(lab.tick(), "");
    assert_eq!(lab.pane_count(), 3);
}

#[test]
fn a_crash_brings_the_same_conversation_back_in_the_same_pane() {
    let lab = three("crash", "");
    lab.tick();
    let (pane, id) = (lab.pane("one"), lab.status("one")["conversation"].as_str().unwrap().to_string());
    lab.crash("one");
    // The owner had begun to type there.
    lab.tmux(&["send-keys", "-t", &pane, "echo '"]);
    let out = lab.tick();
    runs(&lab, &["one"]);
    assert_eq!(lab.pane("one"), pane);
    assert!(id.starts_with("conv-one-") && out.contains(&format!("conversation {id}")), "{out}");
    assert!(lab.file("claude.log").contains(&format!("--resume {id}")));
    assert_eq!(lab.pane_count(), 3);
}

#[test]
fn a_pane_in_copy_mode_gets_the_keys_too() {
    let lab = three("copy-mode", "");
    lab.tick();
    lab.crash("one");
    lab.tmux(&["copy-mode", "-t", &lab.pane("one")]);
    lab.tick();
    runs(&lab, &["one"]);
}

#[test]
fn lesson_7_normal_exit() {
    let lab = three("exit", "");
    lab.tick();
    for n in ["one", "boss"] {
        lab.types(n, "/exit");
        wait("the exit", || lab.pid(n).is_none());
    }
    let out = lab.tick();
    assert!(out.contains("session one was closed in the normal way"), "{out}");
    lab.tick();
    assert!(lab.pid("one").is_none());
    runs(&lab, &["boss", "two"]);
    // The goodbye is still on the screen, but `on` counts more.
    lab.ok(&["on", "one"]);
    lab.tick();
    runs(&lab, &["one"]);
    // Lesson 12: the old goodbye does not make this crash a normal exit.
    lab.crash("one");
    lab.tick();
    runs(&lab, &["one"]);
}

#[test]
fn lesson_11_a_restart_waits_for_a_build() {
    let lab = three("busy", "");
    lab.tick();
    let (old, pane) = (lab.pid("one").unwrap(), lab.pane("one"));
    let id = lab.status("one")["conversation"].clone();
    let mut build = lab.command("cargo").current_dir(lab.home.join("one")).spawn().unwrap();
    lab.ok(&["restart", "one"]);
    let out = lab.tick();
    assert!(out.contains("waits: cargo"), "{out}");
    assert_eq!(lab.tick(), "", "it says so only once");
    assert_eq!(lab.pid("one"), Some(old));
    assert!(build.try_wait().unwrap().is_none(), "the build must go on");
    build.kill().unwrap();
    build.wait().unwrap();
    let out = lab.tick();
    assert!(out.contains("session one was restarted"), "{out}");
    assert_ne!(lab.pid("one").unwrap(), old);
    assert_eq!((lab.pane("one"), &lab.status("one")["conversation"]), (pane, &id));
    assert_eq!(lab.status("one")["restart_waits"], false);
}

#[test]
fn the_busy_command_decides() {
    let lab = Lab::new("busy-command");
    lab.settings(&lab.session("one", "busy = \"test -e busy\""));
    lab.tick();
    let old = lab.pid("one");
    fs::write(lab.home.join("one/busy"), "").unwrap();
    lab.ok(&["restart", "one"]);
    lab.tick();
    assert_eq!(lab.pid("one"), old);
    fs::remove_file(lab.home.join("one/busy")).unwrap();
    lab.tick();
    assert!(lab.pid("one").is_some() && lab.pid("one") != old);
    // A command that does not work is no permission.
    let old = lab.pid("one");
    lab.settings(&lab.session("one", "busy = \"no-such-program\""));
    lab.ok(&["restart", "one"]);
    let out = lab.tick();
    assert!(out.contains("does not work") && lab.pid("one") == old, "{out}");
}

#[test]
fn questions_while_it_ends_and_a_session_that_stays() {
    let lab = three("leave", "");
    lab.tick();
    lab.touch("ask-leave");
    let old = lab.pid("one");
    lab.ok(&["restart", "one"]);
    lab.tick();
    assert!(lab.pid("one").is_some() && lab.pid("one") != old);
    lab.touch("stay");
    let config = lab.home.join(".config/roost/config.toml");
    fs::write(&config, fs::read_to_string(&config).unwrap().replace("start_wait = \"20s\"", "start_wait = \"1s\"")).unwrap();
    let old = lab.pid("one");
    lab.ok(&["restart", "one"]);
    let out = lab.tick();
    assert!(out.contains("did not end"), "{out}");
    assert_eq!((lab.pid("one"), lab.tick().as_str()), (old, ""));
}

#[test]
fn a_restart_that_cannot_start_leaves_the_session_alone() {
    let lab = three("restart-check", "");
    lab.tick();
    let old = lab.pid("one");
    fs::remove_file(lab.home.join(".coor-one/credentials")).unwrap();
    lab.ok(&["restart", "one"]);
    let out = lab.tick();
    assert!(out.contains("no login") && lab.pid("one") == old, "{out}");
}

#[test]
fn a_restart_whose_start_fails_is_no_normal_exit() {
    let lab = three("restart-fails", "");
    lab.tick();
    // The login is gone after the end, so its goodbye stays on the screen.
    lab.touch("lose-login");
    lab.ok(&["restart", "one"]);
    let out = lab.tick();
    assert!(out.contains("it ended, but did not start") && lab.pid("one").is_none(), "{out}");
    fs::write(lab.home.join(".coor-one/credentials"), "x").unwrap();
    lab.tick();
    runs(&lab, &["one"]);
}

#[test]
fn a_crash_loop_ends_after_three_starts() {
    let lab = three("loop", "retry = \"2s\"");
    lab.tick();
    for _ in 0..2 {
        lab.crash("one");
        lab.crash("boss");
        lab.tick();
        runs(&lab, &["one", "boss"]);
    }
    lab.crash("one");
    lab.crash("boss");
    std::thread::sleep(Duration::from_secs(2));
    let out = lab.tick();
    assert!(out.contains("session one stopped 3 times in an hour"), "{out}");
    assert!(lab.pid("one").is_none());
    runs(&lab, &["boss"]);
    // The next try for `boss` is not at once.
    lab.settings(&fs::read_to_string(lab.home.join(".config/roost/config.toml")).unwrap().replace(lab::HEAD, "").replace("2s", "1h"));
    lab.crash("boss");
    lab.tick();
    assert!(lab.pid("boss").is_none());
    lab.ok(&["on", "one"]);
    lab.tick();
    runs(&lab, &["one"]);
}

#[test]
fn lesson_3_failed_starts_make_no_more_panes() {
    let lab = three("half", "");
    lab.touch("crash");
    for _ in 0..3 {
        let out = lab.tick();
        assert!(out.contains("did not start") || out.contains("ended again at once"), "{out}");
        assert_eq!(lab.pane_count(), 3);
    }
    lab.remove("crash");
    lab.ok(&["on", "one", "two"]);
    lab.tick();
    runs(&lab, &["one", "two"]);
    assert_eq!(lab.pane_count(), 3);
}

#[test]
fn a_pane_closed_by_hand_comes_back_at_its_place() {
    let lab = three("closed-pane", "");
    lab.tick();
    lab.tmux(&["kill-pane", "-t", &lab.pane("one")]);
    wait("the end", || lab.pid("one").is_none());
    lab.tick();
    runs(&lab, &["one", "two"]);
    let team = lab.tmux(&["list-panes", "-t", "lab:team", "-F", "#{pane_id}"]);
    assert_eq!(team, format!("{}\n{}", lab.pane("one"), lab.pane("two")));
}

#[test]
fn lesson_5_nothing_is_typed_into_another_program() {
    let lab = three("other-program", "");
    lab.tick();
    lab.crash("one");
    let pane = lab.pane("one");
    lab.tmux(&["send-keys", "-t", &pane, "clear; cat >~/typed", "Enter"]);
    wait("cat", || lab.tmux(&["display-message", "-p", "-t", &pane, "#{pane_current_command}"]) == "cat");
    let out = lab.tick();
    assert!(out.contains("`cat` runs there") && out.contains("typed nothing"), "{out}");
    assert_eq!(fs::read_to_string(lab.home.join("typed")).unwrap(), "");
    assert_eq!(lab.pane_count(), 3);
    lab.tmux(&["send-keys", "-t", &pane, "C-c"]);
    lab.tick();
    runs(&lab, &["one"]);
}

#[test]
fn lesson_4_a_pane_number_counts_only_for_its_server() {
    let lab = three("server", "");
    lab.tick();
    let old = lab.pane("boss");
    lab.tmux(&["kill-server"]);
    wait("the end of the server", || lab.pid("one").is_none() && lab.pid("boss").is_none());
    // A new server of the owner: the same number is a different pane now.
    lab.tmux(&["-f", "/dev/null", "new-session", "-d", "-s", "mine", "bash --norc"]);
    lab.tmux(&["split-window", "-t", "mine", "bash --norc"]);
    lab.tmux(&["split-window", "-t", "mine", "bash --norc"]);
    let mine = lab.tmux(&["list-panes", "-t", "mine", "-F", "#{pane_id}"]);
    assert!(mine.lines().any(|p| p == old), "{mine} {old}");
    lab.tick();
    runs(&lab, &["boss", "one", "two"]);
    for p in mine.lines() {
        assert!(!lab.tmux(&["capture-pane", "-p", "-t", p]).contains("roost"), "typed into {p}");
    }
    assert_eq!(lab.pane_count(), 6);
}

#[test]
fn lesson_2_a_slow_shell() {
    let lab = three("slow-shell", "");
    // The shell of a new pane needs a moment, and a program reads the keys in this time.
    let profile = lab.home.join(".bash_profile");
    fs::write(
        &profile,
        format!("{}bash -c 'while read -r -t 0.7 x; do echo \"$x\" >>~/eaten; done'\n", fs::read_to_string(&profile).unwrap()),
    )
    .unwrap();
    lab.tick();
    assert!(!lab.home.join("eaten").exists());
    runs(&lab, &["boss", "one", "two"]);
}

#[test]
fn lesson_8_the_load_check_is_off_only_during_the_start() {
    let lab = three("load-check", "");
    let file = lab.home.join(".coor-boss/config.toml");
    let before = fs::read_to_string(&file).unwrap();
    lab.ok(&["up", "one"]);
    assert_eq!(lab.file("config-at-start"), before, "`one` keeps its check");
    lab.ok(&["up", "boss"]);
    assert!(lab.file("config-at-start").contains("preflight = false"), "{}", lab.file("config-at-start"));
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
    // A round that was ended in the middle: the next one puts it right.
    fs::write(&file, lab.file("config-at-start")).unwrap();
    lab.tick();
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
}

#[test]
fn lesson_9_two_rounds_and_no_round_beside_a_start_by_hand() {
    let lab = three("grace", "pause_while = \"test -e ~/pause\"");
    let config = lab.home.join(".config/roost/config.toml");
    fs::write(&config, fs::read_to_string(&config).unwrap().replace("grace = \"0s\"", "grace = \"2s\"")).unwrap();
    let out = lab.tick();
    assert!(out.contains("one is gone") && !out.contains("Started"), "{out}");
    assert_eq!(lab.tick(), "");
    std::thread::sleep(Duration::from_secs(3));
    lab.touch("pause");
    assert_eq!(lab.tick(), "");
    lab.remove("pause");
    // A different round has the lock.
    let lock = fs::File::options().write(true).open(lab.home.join(".local/state/roost/lock")).unwrap();
    lock.lock().unwrap();
    assert!(lab.tick().contains("another round"));
    assert!(lab.pid("one").is_none());
    drop(lock);
    lab.tick();
    runs(&lab, &["boss", "one", "two"]);
}

#[test]
fn lesson_10_questions_at_the_start() {
    let lab = Lab::new("questions");
    let one = lab.session("one", "");
    lab.settings(&format!("[[tool.claude.answer]]\ntext = \"Trust this folder\"\nkeys = [\"2\", \"Enter\"]\n{one}"));
    // Built in.
    fs::write(lab.home.join("ask"), "1. Resume from summary\n2. Resume all\nEnter to confirm\n").unwrap();
    lab.tick();
    wait("the answer", || lab.file("got").contains("one: answer []"));
    // From the settings.
    lab.crash("one");
    fs::write(lab.home.join("ask"), "Trust this folder?\nEnter to confirm\n").unwrap();
    lab.tick();
    wait("the answer", || lab.file("got").contains("one: answer [2]"));
    // Not known: reported, not answered.
    lab.crash("one");
    let before = lab.file("got");
    fs::write(lab.home.join("ask"), "Delete all files?\nEnter to confirm\n").unwrap();
    let out = lab.tick();
    assert!(out.contains("\"Delete all files?\""), "{out}");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(lab.file("got"), before);
    runs(&lab, &["one"]);
}

#[test]
fn without_coor_systemd_and_buildq() {
    let lab = Lab::new("bare");
    lab.without(&["coor", "systemd-run", "systemctl", "loginctl"]);
    let one = lab.session("one", "").replace("home = \"~/.coor-one\"\n", "");
    lab.settings(&one);
    lab.tick();
    runs(&lab, &["one"]);
    assert!(lab.file("claude.log").starts_with("one: -n one"), "{}", lab.file("claude.log"));
    lab.crash("one");
    lab.tick();
    runs(&lab, &["one"]);
    let out = lab.ok(&["doctor"]);
    assert!(out.contains("coor is not installed") && out.contains("no systemd") && out.contains("buildq is not"), "{out}");
    let o = lab.roost(&["install"]);
    assert!(!o.status.success() && text(&o).contains("roost watch"), "{}", text(&o));
    // A session that needs coor does not start without it.
    lab.settings(&format!("{one}{}", lab.session("two", "")));
    let out = lab.tick();
    assert!(out.contains("coor is not installed") && lab.pid("two").is_none(), "{out}");
    assert!(!lab.roost(&["doctor"]).status.success());
}

/// A layout without the numbers of its panes.
fn shape(layout: &str) -> String {
    let body = layout.split_once(',').unwrap().1;
    let mut out = String::new();
    let parts = body.split_inclusive([',', '{', '}', '[', ']']);
    // A pane is `WxH,x,y,number`; the fourth number is the pane.
    let mut place = 0;
    for p in parts {
        place = if p.contains('x') { 0 } else { place + 1 };
        if place == 3 {
            out.extend(p.chars().filter(|c| !c.is_ascii_digit()));
        } else {
            out += p;
        }
    }
    out
}

fn windows(lab: &Lab) -> Vec<String> {
    let all = lab.tmux(&["list-windows", "-t", "lab", "-F", "#{window_name} #{window_layout}"]);
    all.lines().map(|l| l.split_once(' ').map(|(n, l)| format!("{n} {}", shape(l))).unwrap()).collect()
}

#[test]
fn the_layout_comes_back_after_a_loss_of_the_server() {
    let lab =
        three("layout", "[[session]]\nname = \"monitor\"\nkind = \"program\"\ndir = \"~\"\ncommand = \"sleep 1000\"\nwindow = \"lead\"");
    lab.tick();
    runs(&lab, &["monitor"]);
    // The owner arranges the windows: one more pane, other sizes, another order.
    lab.tmux(&["swap-window", "-s", "lab:lead", "-t", "lab:team"]);
    lab.tmux(&["split-window", "-h", "-t", "lab:team"]);
    lab.tmux(&["select-layout", "-t", "lab:team", "main-vertical"]);
    lab.tmux(&["swap-pane", "-d", "-s", &lab.pane("one"), "-t", &lab.pane("two")]);
    lab.tmux(&["resize-pane", "-t", &lab.pane("two"), "-x", "61"]);
    lab.ok(&["save"]);
    let before = windows(&lab);
    let place =
        |n: &str| lab.tmux(&["display-message", "-p", "-t", &lab.pane(n), "#{window_name}.#{pane_index} #{pane_width}x#{pane_height}"]);
    let places = ["boss", "one", "two", "monitor"].map(place);
    lab.tmux(&["kill-server"]);
    wait("the end of the server", || lab.pid("two").is_none() && lab.pid("boss").is_none());
    lab.tick();
    runs(&lab, &["boss", "one", "two", "monitor"]);
    assert_eq!(windows(&lab), before);
    assert_eq!(["boss", "one", "two", "monitor"].map(place), places);
    // A program has no conversation and no wake text, and it comes back.
    lab.crash("monitor");
    lab.tick();
    runs(&lab, &["monitor"]);
}

#[test]
fn a_layout_that_does_not_fit_becomes_a_grid() {
    let lab = three("grid", "");
    lab.tick();
    let layout = lab.home.join(".local/state/roost/layout.toml");
    let text = fs::read_to_string(&layout).unwrap();
    let bad: Vec<String> = text.lines().map(|l| if l.starts_with("layout") { "layout = \"nonsense\"".into() } else { l.into() }).collect();
    lab.tmux(&["kill-server"]);
    wait("the end of the server", || lab.pid("two").is_none());
    fs::write(&layout, bad.join("\n")).unwrap();
    lab.tick();
    runs(&lab, &["boss", "one", "two"]);
    assert_eq!(lab.pane_count(), 3);
}

#[test]
fn a_small_window_gets_many_panes() {
    let lab = Lab::new("many");
    let all: String = (0..8).map(|i| lab.session(&format!("s{i}"), "").replace("wake", "#wake")).collect();
    lab.settings(&format!("screen = \"80x24\"\n{all}"));
    lab.tick();
    assert_eq!(lab.pane_count(), 8);
    runs(&lab, &["s0", "s7"]);
}

#[test]
fn a_dry_run_changes_nothing() {
    let lab = three("dry", "");
    let before = lab.picture();
    let out = lab.ok(&["tick", "--dry-run"]);
    assert_eq!(out.matches("would start").count(), 3, "{out}");
    lab.ok(&["up", "--dry-run"]);
    lab.ok(&["install", "--dry-run"]);
    lab.ok(&["status"]);
    assert_eq!(lab.picture(), before);
    assert!(lab.tmux(&["list-sessions"]).contains("no server") || lab.tmux(&["list-sessions"]).contains("error connecting"));

    lab.tick();
    lab.crash("one");
    lab.ok(&["restart", "two"]);
    let (before, two, got) = (lab.picture(), lab.pid("two"), lab.file("got"));
    let out = lab.ok(&["tick", "--dry-run"]);
    assert!(out.contains("would restart two") && out.contains("would start one in its pane"), "{out}");
    assert_eq!((lab.picture(), lab.pid("two"), lab.file("got"), lab.pid("one")), (before, two, got, None));
    assert!(lab.file("systemctl.log").is_empty());
}

#[test]
fn watch_in_dry_mode_keeps_its_own_count() {
    let lab = three("watch", "");
    let before = lab.picture();
    let mut c = lab.command(env!("CARGO_BIN_EXE_roost"));
    let mut child = c
        .args(["watch", "--dry-run", "--every", "1s"])
        .stdout(fs::File::create(lab.dir.join("out")).unwrap())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Three starts in an hour, then it would give up.
    wait("the limit", || lab.file("out").contains("one stopped 3 times"));
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(lab.file("out").matches("would start one").count(), 3, "{}", lab.file("out"));
    assert_eq!(lab.picture(), before);
}

#[test]
fn off_on_up_and_status() {
    let lab = three("off", "");
    lab.ok(&["off", "all"]);
    assert_eq!(lab.tick(), "");
    lab.ok(&["on", "all"]);
    lab.ok(&["off", "two"]);
    lab.tick();
    runs(&lab, &["one", "boss"]);
    assert!(lab.pid("two").is_none());
    let out = lab.ok(&["status"]);
    assert!(out.contains("off (by hand") && out.contains("DOWN"), "{out}");
    lab.ok(&["up", "two"]);
    runs(&lab, &["two"]);
    assert!(lab.ok(&["up"]).contains("one runs already"));
    // Never a second one on the same login.
    let o = lab.roost(&["run", "two"]);
    assert!(!o.status.success() && text(&o).contains("runs already"), "{}", text(&o));
    runs(&lab, &["two"]);
    for bad in [&["off", "three"][..], &["restart"], &["tick", "one"], &["dance"], &["tick", "--fast"], &["status", "--dry-run"]] {
        assert!(!lab.roost(bad).status.success(), "{bad:?}");
    }
}

#[test]
fn a_session_started_by_hand_is_found() {
    let lab = three("by-hand", "");
    lab.tmux(&["new-session", "-d", "-s", "lab", "-c", lab.home.join("one").to_str().unwrap()]);
    let home = lab.home.join(".coor-one");
    lab.tmux(&["send-keys", "-t", "lab", &format!("coor wrap --home {} --tool claude -- claude", home.display()), "Enter"]);
    wait("the start", || lab.pid("one").is_some());
    let pid = lab.pid("one");
    lab.ok(&["off", "two", "boss"]);
    assert_eq!(lab.tick(), "");
    assert_eq!((lab.pid("one"), lab.pane_count()), (pid, 1));
}

#[test]
fn install_and_uninstall() {
    let lab = three("install", "");
    let units = lab.home.join(".config/systemd/user");
    let out = lab.ok(&["install"]);
    assert!(out.contains("enable-linger"), "{out}");
    let service = fs::read_to_string(units.join("roost.service")).unwrap();
    assert!(service.contains("KillMode=process") && service.contains("\"tick\"") && service.contains("PATH="), "{service}");
    assert!(lab.file("systemctl.log").contains("--user enable --now roost.timer"));
    lab.ok(&["uninstall"]);
    assert!(!units.join("roost.service").exists() && !units.join("roost.timer").exists());
    // A file of the owner stays.
    fs::write(units.join("roost.service"), "[Unit]\n").unwrap();
    assert!(!lab.roost(&["install"]).status.success());
    assert!(lab.ok(&["uninstall"]).contains("not installed"));
}

#[test]
fn init_writes_settings_that_fit() {
    let lab = three("init", "");
    lab.tick();
    let old = fs::read_to_string(lab.home.join(".config/roost/config.toml")).unwrap();
    assert!(!lab.roost(&["init"]).status.success(), "it must not write over settings");
    // init looks at the normal server; give the laboratory's server that name.
    let text = {
        let config = lab.home.join("new.toml");
        let mut c = lab.command(env!("CARGO_BIN_EXE_roost"));
        let socket = fs::read_dir(lab.dir.join("t")).unwrap().flatten().next().unwrap().path();
        std::os::unix::fs::symlink(socket.join("roosttest"), socket.join("default")).unwrap();
        let o = c.args(["init", "--config", config.to_str().unwrap()]).output().unwrap();
        assert!(o.status.success(), "{}", lab::text(&o));
        fs::read_to_string(config).unwrap()
    };
    for part in [
        "tmux_session = \"lab\"",
        "name = \"one\"",
        "dir = \"~/two\"",
        "command = \"claude -n boss\"",
        "home = \"~/.coor-one\"",
        "window = \"team\"",
    ] {
        assert!(text.contains(part), "{part} is missing in\n{text}");
    }
    assert!(!text.contains("--resume"), "{text}");
    assert_eq!(old, fs::read_to_string(lab.home.join(".config/roost/config.toml")).unwrap());
}

#[test]
fn a_fault_in_the_settings_stops_everything() {
    let lab = three("fault", "");
    lab.settings("grace = \"1s\"\n");
    let o = lab.roost(&["tick"]);
    assert!(!o.status.success() && text(&o).contains("line "), "{}", text(&o));
    fs::remove_file(lab.home.join(".config/roost/config.toml")).unwrap();
    assert!(text(&lab.roost(&["tick"])).contains("roost init"));
}

#[test]
fn problems_of_the_machine_are_told_once() {
    let lab = Lab::new("machine");
    lab.settings("[limits]\nmin_memory = \"4000T\"\nmin_disk = \"4000T\"\nold_build = \"1s\"\nbuild_programs = [\"cargo\"]\n");
    let mut build = lab.command("cargo").spawn().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let out = lab.tick();
    assert!(out.contains("of memory") && out.contains("of disk") && out.contains("I did not stop it"), "{out}");
    assert_eq!(lab.tick(), "");
    assert!(build.try_wait().unwrap().is_none());
    build.kill().unwrap();
    build.wait().unwrap();
}

/// Also after a test that failed.
#[test]
fn a_laboratory_leaves_nothing_behind() {
    let lab = three("clean", "");
    lab.tick();
    let dir = lab.dir.clone();
    assert!(!lab.processes().is_empty());
    let failed = std::thread::spawn(move || {
        let _lab = lab;
        std::panic::resume_unwind(Box::new("a test failed"));
    });
    assert!(failed.join().is_err());
    let after = Lab { home: dir.join("home"), dir };
    assert!(after.processes().is_empty());
}

#[test]
fn a_viewer_is_no_build() {
    let lab = Lab::new("viewer");
    lab.settings(&format!("[limits]\nold_build = \"1s\"\n{}", lab.session("one", "")));
    lab.tick();
    let old = lab.pid("one");
    let mut viewer = lab.command("cargo").arg("top").current_dir(lab.home.join("one")).spawn().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    lab.ok(&["restart", "one"]);
    let out = lab.tick();
    assert!(!out.contains("a build runs") && lab.pid("one").is_some() && lab.pid("one") != old, "{out}");
    assert!(viewer.try_wait().unwrap().is_none());
    viewer.kill().unwrap();
    viewer.wait().unwrap();
}
