//! Profiles, folders, secrets and model servers, with the real program in the laboratory.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod lab;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use lab::{text, wait, Lab};

const SECRET: &str = "hunter2-very-secret";

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn secret_file(lab: &Lab, text: &str, mode: u32) {
    let path = lab.home.join("secret.env");
    fs::write(&path, text).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
}

/// The variables with which a session was started.
fn environment(lab: &Lab, name: &str) -> Vec<String> {
    let pid = lab.pid(name).unwrap_or_else(|| panic!("{name} does not run"));
    let raw = fs::read(format!("/proc/{pid}/environ")).unwrap();
    raw.split(|b| *b == 0).map(|v| String::from_utf8_lossy(v).into_owned()).collect()
}

fn events(lab: &Lab) -> String {
    fs::read_to_string(lab.home.join(".local/state/roost/events.log")).unwrap_or_default()
}

/// A model server: the text is its list of models; None: it says 503.
struct Server {
    port: u16,
    model: Arc<Mutex<Option<String>>>,
    asked: Arc<Mutex<String>>,
}

fn server(port: u16) -> Server {
    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (model, asked) = (Arc::new(Mutex::new(None::<String>)), Arc::new(Mutex::new(String::new())));
    let (m, a) = (model.clone(), asked.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut all = Vec::new();
            let mut part = [0; 1024];
            while !all.ends_with(b"\r\n\r\n") {
                match stream.read(&mut part) {
                    Ok(n @ 1..) => all.extend_from_slice(&part[..n]),
                    _ => break,
                }
            }
            *a.lock().unwrap() = String::from_utf8_lossy(&all).into_owned();
            let answer = match m.lock().unwrap().as_ref() {
                Some(id) => format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{{\"data\":[{{\"id\":\"{id}\"}}]}}"),
                None => "HTTP/1.1 503 Busy\r\n\r\n".into(),
            };
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    Server { port, model, asked }
}

#[test]
fn a_profile_serves_many_folders_and_hides_its_secrets() {
    let lab = Lab::new("kinds-profile");
    for d in ["p-1", "p-2"] {
        fs::create_dir_all(lab.home.join(d)).unwrap();
    }
    secret_file(&lab, &format!("# the key\nMY_KEY={SECRET}\nSHARED=file\n"), 0o600);
    lab.settings(
        "temp = \"~/tmp/{name}\"\n[profile.local]\ndir = \"~/p-{n}\"\nmodel = \"m1\"\ncommand = \"claude --model {model} -n {name}\"\nenv_file = \"~/secret.env\"\n\
         [profile.local.env]\nMODEL = \"{model}\"\nSHARED = \"profile\"\nPLACE = \"{dir}\"\n\
         [[session]]\nname = \"w-1\"\nprofile = \"local\"\n[[session]]\nname = \"w-2\"\nprofile = \"local\"\nenv = { MODEL = \"own\" }\n",
    );
    let mut said = lab.ok(&["run", "w-1", "--dry-run"]);
    assert!(said.contains("command  claude --model m1 -n w-1") && said.contains("MY_KEY (from the env_file)"), "{said}");
    assert!(!lab.home.join("tmp").exists() && !lab.home.join(".local").exists(), "a dry run makes nothing");
    said += &lab.tick();
    let env = environment(&lab, "w-1");
    let temp = lab.home.join("tmp/w-1");
    let has = |v: &str| assert!(env.iter().any(|e| e == v), "{v} is missing");
    has(&format!("MY_KEY={SECRET}"));
    has("MODEL=m1");
    has("SHARED=profile");
    has(&format!("PLACE={}", lab.home.join("p-1").display()));
    for n in ["TMPDIR", "TMP", "TEMP", "CLAUDE_CODE_TMPDIR"] {
        has(&format!("{n}={}", temp.display()));
    }
    assert_eq!(mode(&temp), 0o700);
    assert!(environment(&lab, "w-2").contains(&"MODEL=own".to_string()));
    // Nowhere where others can read it.
    said += &text(&lab.roost(&["status"]));
    said += &text(&lab.roost(&["status", "--json"]));
    said += &text(&lab.roost(&["doctor"]));
    said += &events(&lab);
    said += &lab.tmux(&["capture-pane", "-p", "-S", "-", "-t", &lab.pane("w-1")]);
    said += &lab.tmux(&["show-environment", "-g"]);
    for p in lab.processes() {
        said += &String::from_utf8_lossy(&fs::read(format!("/proc/{p}/cmdline")).unwrap_or_default());
    }
    assert!(said.contains("w-1") && !said.contains(SECRET), "{said}");
}

#[test]
fn an_env_file_that_others_can_read_is_refused() {
    let lab = Lab::new("kinds-mode");
    lab.settings(&lab.session("one", "env_file = \"~/secret.env\""));
    let refused = |what: &str| {
        for args in [&["doctor"][..], &["up", "one"], &["run", "one"]] {
            let o = lab.roost(args);
            assert!(!o.status.success() && text(&o).contains(what) && !text(&o).contains(SECRET), "{args:?}: {}", text(&o));
        }
        assert!(lab.pid("one").is_none());
    };
    refused("does not exist");
    for m in [0o644, 0o640, 0o604, 0o620] {
        secret_file(&lab, &format!("MY_KEY={SECRET}\n"), m);
        refused("chmod 600");
    }
    secret_file(&lab, &format!("MY_KEY=1\n{SECRET}\n"), 0o600);
    refused("line 2 is not NAME=value");
    secret_file(&lab, &format!("MY_KEY={SECRET}\n"), 0o600);
    lab.ok(&["up", "one"]);
    assert!(lab.pid("one").is_some());
}

#[test]
fn a_session_waits_for_its_model_server() {
    let lab = Lab::new("kinds-server");
    // A port where nobody listens now.
    let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    secret_file(&lab, &format!("ANTHROPIC_BASE_URL=http://127.0.0.1:{port}/\nANTHROPIC_AUTH_TOKEN={SECRET}\n"), 0o600);
    lab.settings(&lab.session("one", "env_file = \"~/secret.env\"\nmodel = \"m1\"\nserver = {}"));
    let out = lab.tick();
    assert!(out.contains("session one waits for its model server: it does not answer"), "{out}");
    for _ in 0..4 {
        assert_eq!(lab.tick(), "", "it says so only once");
    }
    let s = lab.ok(&["status"]);
    assert!(s.contains("waits for its model server since") && !s.contains("starts in the last hour"), "{s}");
    assert!(!lab.tmux(&["list-panes", "-a"]).contains("%"), "it makes no pane");
    let by_hand = lab.roost(&["run", "one"]);
    assert!(!by_hand.status.success() && text(&by_hand).contains("it does not answer"), "{}", text(&by_hand));

    // It is there, but the model is not.
    let server = server(port);
    assert_eq!(server.port, port);
    assert_eq!(lab.tick(), "");
    *server.model.lock().unwrap() = Some("other".into());
    assert_eq!(lab.tick(), "");
    let s = lab.ok(&["status"]);
    assert!(s.contains("it does not have the model m1"), "{s}");
    assert!(server.asked.lock().unwrap().contains(&format!("Authorization: Bearer {SECRET}")));

    *server.model.lock().unwrap() = Some("m1".into());
    let out = lab.tick();
    assert!(out.contains("Started in pane") && lab.pid("one").is_some(), "{out}");
    assert_eq!(lab.status("one")["starts_last_hour"], 1);
    assert_eq!(events(&lab).matches("waits for").count(), 1, "{}", events(&lab));
    assert!(lab.status("one")["waits_since"].is_null());

    // A restart does not end it while the server is away.
    *server.model.lock().unwrap() = None;
    let old = lab.pid("one");
    lab.ok(&["restart", "one"]);
    let out = lab.tick();
    assert!(out.contains("the restart of one waits: its model server: it answers with the status 503"), "{out}");
    assert_eq!(lab.pid("one"), old);
    assert!(!events(&lab).contains(&port.to_string()), "the address is in the env_file, so no message names it");
}

#[test]
fn the_key_goes_only_to_its_own_server() {
    let lab = Lab::new("kinds-key");
    let server = server(0);
    *server.model.lock().unwrap() = Some("m1".into());
    secret_file(&lab, &format!("ANTHROPIC_BASE_URL=http://127.0.0.1:1\nANTHROPIC_AUTH_TOKEN={SECRET}\n"), 0o600);
    lab.settings(&lab.session("one", &format!("env_file = \"~/secret.env\"\nserver = {{ url = \"http://127.0.0.1:{}\" }}", server.port)));
    lab.ok(&["run", "one", "--dry-run"]);
    let asked = server.asked.lock().unwrap().clone();
    assert!(asked.starts_with("GET /v1/models HTTP/1.0\r\n") && !asked.contains(SECRET), "{asked}");
}

#[test]
fn needs_decides_and_sees_the_variables() {
    let lab = Lab::new("kinds-needs");
    secret_file(&lab, &format!("MY_KEY={SECRET}\n"), 0o600);
    let needs = format!("echo $MY_KEY >&2; test \\\"$MY_KEY\\\" = {SECRET} && test -e go");
    lab.settings(&lab.session("one", &format!("env_file = \"~/secret.env\"\nneeds = \"{needs}\"")));
    let out = lab.tick();
    assert!(out.contains("waits for its `needs` command: it says no (exit code 1)") && !out.contains(SECRET), "{out}");
    assert_eq!(lab.tick(), "");
    fs::write(lab.home.join("one/go"), "").unwrap();
    lab.tick();
    assert!(lab.pid("one").is_some());
}

#[test]
fn remote_control_only_with_a_login() {
    let lab = Lab::new("kinds-remote");
    let more = "remote_control = true\n";
    let one = lab.session("one", more);
    let two = lab.session("two", &format!("{more}env = {{ ANTHROPIC_API_KEY = \"{SECRET}\" }}"));
    let three = lab.session("three", more).replace("claude -n three", "claude -n three --remote-control mine");
    lab.settings(&format!("{one}{two}{three}"));
    let command = |n: &str| lab.ok(&["run", n, "--dry-run"]).lines().find(|l| l.starts_with("command")).unwrap().to_string();
    assert!(command("one").ends_with("claude -n one --remote-control one"), "{}", command("one"));
    assert!(!command("two").contains("--remote-control"));
    assert!(command("three").ends_with("--remote-control mine"));
    assert!(!lab.ok(&["run", "two", "--dry-run"]).contains(SECRET));
    let out = lab.ok(&["doctor"]);
    assert_eq!(out.matches("no remote control for two: it needs a login").count(), 1, "{out}");
    assert_eq!(out.matches("no remote control").count(), 1, "{out}");
}

#[test]
fn run_by_hand_is_the_same_as_a_round() {
    let lab = Lab::new("kinds-hand");
    lab.settings(&format!("temp = \"~/tmp/{{name}}\"\n{}", lab.session("one", "load_check = false\nenv = { A = \"{dir_name}\" }")));
    let shown = |lab: &Lab| {
        let mut all: Vec<String> =
            environment(lab, "one").into_iter().filter(|v| !v.starts_with("TMUX_PANE=") && !v.starts_with("SHLVL=")).collect();
        all.sort();
        (all, lab.file("coor.log").lines().last().unwrap().replace(" --continue", ""), lab.file("config-at-start"))
    };
    lab.tick();
    let round = shown(&lab);
    assert!(round.2.contains("preflight = false"));
    let pane = lab.pane("one");
    lab.crash("one");
    fs::remove_file(lab.home.join(".local/state/roost/sessions/one/conversation")).unwrap();
    let run = format!(" {} run one", env!("CARGO_BIN_EXE_roost"));
    lab.tmux(&["send-keys", "-t", &pane, &run, "Enter"]);
    wait("the start by hand", || lab.pid("one").is_some() && lab.file("coor.log").lines().count() == 2);
    assert_eq!(shown(&lab), round);
    lab.tick();
    let after = fs::read_to_string(lab.home.join(".coor-one/config.toml")).unwrap();
    assert!(!after.contains("preflight"), "the next round turns the load check on again");
}

/// A bare repository with one commit on `main` and one more on `dev`.
fn repository(lab: &Lab) -> String {
    lab.link("git");
    let git = |dir: &str, args: &[&str]| {
        let mut c = lab.command("git");
        c.current_dir(lab.home.join(dir)).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "init.defaultBranch=main"]);
        let o = c.args(args).output().unwrap();
        assert!(o.status.success(), "{args:?}: {}", text(&o));
    };
    git("", &["init", "-q", "work"]);
    fs::write(lab.home.join("work/file"), "main").unwrap();
    git("work", &["add", "file"]);
    git("work", &["commit", "-q", "-m", "a"]);
    git("work", &["checkout", "-q", "-b", "dev"]);
    fs::write(lab.home.join("work/file"), "dev").unwrap();
    git("work", &["commit", "-q", "-a", "-m", "b"]);
    git("work", &["checkout", "-q", "main"]);
    git("", &["clone", "-q", "--bare", "work", "base.git"]);
    lab.home.join("base.git").to_string_lossy().into_owned()
}

fn read(lab: &Lab, name: &str) -> String {
    fs::read_to_string(lab.home.join(name)).unwrap_or_default()
}

#[test]
fn setup_makes_folders_and_never_changes_one() {
    let lab = Lab::new("kinds-setup");
    let base = repository(&lab);
    let session = |n: &str, more: &str| format!("[[session]]\nname = \"{n}\"\nprofile = \"p\"\n{more}\n");
    lab.settings(&format!(
        "repo = \"{base}\"\nsetup = \"echo $ROOST_SESSION $ROOST_DIR >made\"\n[profile.p]\ndir = \"~/src/p-{{n}}\"\ncommand = \"claude\"\n{}{}{}{}[[session]]\nname = \"m\"\nkind = \"program\"\ndir = \"~/nowhere\"\ncommand = \"cat\"\n",
        session("w-1", ""),
        session("w-2", "branch = \"dev\""),
        session("w-3", &format!("repo = \"{}\"\ncheckout = \"worktree\"\nsetup = \"\"", lab.home.join("work").display())),
        session("w-4", "dir = \"~/mine\"\nrepo = \"\""),
    ));
    fs::create_dir(lab.home.join("mine")).unwrap();
    lab.ok(&["off", "m"]);
    // A round only says it, once for each, and makes nothing.
    let out = lab.tick();
    assert!(out.contains("session w-1 waits for its folder") && out.contains("`roost setup w-1` makes it"), "{out}");
    assert!(!lab.tick().contains("waits") && !lab.home.join("src").exists());
    assert_eq!(lab.status("w-1")["starts_last_hour"], 0);
    let out = lab.ok(&["setup", "all", "--dry-run"]);
    assert!(out.contains("w-1: would make") && !lab.home.join("src").exists(), "{out}");

    lab.ok(&["setup", "--all"]);
    assert_eq!(
        (read(&lab, "src/p-1/file"), read(&lab, "src/p-2/file"), read(&lab, "src/p-3/file")),
        ("main".into(), "dev".into(), "main".into())
    );
    assert_eq!(read(&lab, "src/p-1/made").trim(), format!("w-1 {}", lab.home.join("src/p-1").display()));
    assert!(lab.home.join("src/p-1/.git").is_dir() && lab.home.join("src/p-3/.git").is_file());
    let branch = lab.command("git").arg("-C").arg(lab.home.join("src/p-3")).args(["branch", "--show-current"]).output().unwrap();
    assert_eq!(text(&branch).trim(), "w-3");
    assert!(!lab.home.join("nowhere").exists() && !lab.home.join("src/p-3/made").exists());
    assert_eq!(fs::read_dir(lab.home.join("src")).unwrap().count(), 3, "nothing half is left");

    // Work in a folder stays as it is.
    fs::write(lab.home.join("src/p-1/file"), "changed").unwrap();
    let before = lab.picture();
    let out = lab.ok(&["setup", "w-1", "w-2", "w-3", "w-4"]);
    assert_eq!(out.matches("nothing changed").count(), 4, "{out}");
    assert_eq!(lab.picture(), before);
    lab.tick();
    assert!(lab.pid("w-1").is_some() && lab.pid("w-3").is_some());
    let out = text(&lab.roost(&["doctor"]));
    assert!(!out.contains("does not come from"), "{out}");
    assert!(out.contains("w-3: its repo is") && !out.contains("w-1: its repo is"), "{out}");
}

#[test]
fn a_broken_setup_never_looks_ready() {
    let lab = Lab::new("kinds-broken");
    let base = repository(&lab);
    let s = |n: &str, more: &str| format!("[[session]]\nname = \"{n}\"\ndir = \"~/{n}\"\ncommand = \"claude\"\n{more}\n");
    let all = [
        s("no-repo", "repo = \"~/no-such.git\""),
        s("bad-setup", "setup = \"exit 7\""),
        s("bad-tree", &format!("repo = \"{}\"\ncheckout = \"worktree\"\nsetup = \"exit 7\"", lab.home.join("work").display())),
        s("disk", "dir = \"/no-such-disk/x\"").replacen("dir = \"~/disk\"\n", "", 1),
        s("plain", ""),
        s("none", "repo = \"\""),
    ];
    lab.settings(&format!("repo = \"{base}\"\n{}", all.concat()));
    fs::create_dir(lab.home.join("plain")).unwrap();
    for (n, what) in [
        ("no-repo", "git clone failed"),
        ("bad-setup", "`setup` command failed"),
        ("bad-tree", "`setup` command failed"),
        ("disk", "Is its disk mounted?"),
        ("none", "has no `repo`"),
    ] {
        let o = lab.roost(&["setup", n]);
        assert!(!o.status.success() && text(&o).contains(what), "{n}: {}", text(&o));
        assert!(!lab.home.join(n).exists() && !lab.home.join(format!("{n}.roost-new")).exists(), "{n}");
    }
    let out = text(&lab.roost(&["doctor"]));
    assert!(out.contains("plain: ") && out.contains("does not come from"), "{out}");
    // What a broken off setup left is not touched and not used.
    fs::create_dir(lab.home.join("bad-setup.roost-new")).unwrap();
    let o = lab.roost(&["setup", "bad-setup"]);
    assert!(!o.status.success() && text(&o).contains("broken off"), "{}", text(&o));
    assert!(lab.home.join("bad-setup.roost-new").is_dir());
}

#[test]
fn doctor_checks_a_file_at_any_place_and_writes_nothing() {
    let lab = Lab::new("kinds-doctor");
    let new = lab.home.join("new.toml");
    let new = new.to_str().unwrap();
    let state = lab.home.join("other-state");
    fs::create_dir_all(lab.home.join("one")).unwrap();
    fs::write(new, "[[session]]\nname = \"one\"\ndir = \"~/one\"\ncommand = \"claude\"\n").unwrap();
    let args = ["--config", new, "--state", state.to_str().unwrap(), "doctor"];
    let before = lab.picture();
    let out = lab.ok(&args);
    assert!(out.starts_with("ok   settings: ") && out.contains("one: can start"), "{out}");
    assert_eq!(lab.picture(), before);
    fs::write(new, "\nprofil = 1\n").unwrap();
    let o = lab.roost(&args);
    assert!(!o.status.success() && o.stdout.is_empty() && text(&o).contains("new.toml: line 2:"), "{}", text(&o));
}
