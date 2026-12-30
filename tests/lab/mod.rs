//! The laboratory of the tests: an own home folder, an own tmux server and stand-in
//! programs. The search path holds only the stand-ins and a few links, so a test cannot
//! reach a real coor, claude or systemd.
#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const CLAUDE: &str = r#"#!/bin/bash
# A stand-in for an agent. Files in $HOME steer it.
echo "$ROOST_SESSION: $*" >>"$LAB/claude.log"
[ -e "$HOME/crash" ] && exit 1
id=
while [ $# -gt 0 ]; do [ "$1" = --resume ] && id=$2; shift; done
project="$HOME/.claude/projects/${PWD//[^A-Za-z0-9]/-}"
mkdir -p "$project" "$HOME/.claude/sessions"
id=${id:-conv-$ROOST_SESSION-$$}
: >"$project/$id.jsonl"
read -r stat </proc/$$/stat
set -- ${stat##*)}
echo "{\"pid\":$$,\"sessionId\":\"$id\",\"procStart\":\"${20}\"}" >"$HOME/.claude/sessions/$$.json"
if [ -e "$HOME/ask" ]; then cat "$HOME/ask"; read -r a; echo "$ROOST_SESSION: answer [$a]" >>"$LAB/got"; fi
echo "bypass permissions on"
while read -r l; do
    case $l in
    /exit)
        [ -e "$HOME/lose-login" ] && : >"$HOME/.coor-$ROOST_SESSION/credentials"
        [ -e "$HOME/ask-leave" ] && { echo "Exit anyway?"; read -r a; }
        [ -e "$HOME/stay" ] || { echo "Resume this session with:"; exit 0; } ;;
    *) echo "$ROOST_SESSION: $l" >>"$LAB/got" ;;
    esac
done
"#;

const COOR: &str = r#"#!/bin/bash
[ "$1" = wrap ] || { echo "$*" >>"$LAB/sent"; exit 0; }
echo "$*" >>"$LAB/coor.log"
cat "$3/config.toml" >"$LAB/config-at-start"
while [ "$1" != -- ]; do shift; done
shift
"$@"
"#;

const SYSTEMD_RUN: &str = r#"#!/bin/bash
echo "$*" >>"$LAB/systemd-run.log"
while [[ $1 == -* ]]; do shift; done
exec "$@"
"#;

const SYSTEMCTL: &str = r#"#!/bin/bash
# Asked before each picture of the windows; the log is for what changes something.
[ "$1" = is-system-running ] && { echo running; exit 0; }
echo "$*" >>"$LAB/systemctl.log"
"#;

const LOGINCTL: &str = "#!/bin/bash\necho no\n";

/// A build that waits. The kernel takes its name from the file.
const CARGO: &str = "#!/bin/bash\nread -r x <>\"$LAB/fifo\"\n";

pub const HEAD: &str = r#"
grace = "0s"
restart_delay = "0s"
start_wait = "20s"
type_pause = "0.1s"
tmux_session = "lab"
tmux_socket = "roosttest"
"#;

pub struct Lab {
    pub dir: PathBuf,
    pub home: PathBuf,
}

impl Lab {
    pub fn new(name: &str) -> Lab {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let lab = Lab { home: dir.join("home"), dir };
        // The address of a socket has room for 107 bytes. tmux only says so in a pane that nobody sees.
        let socket = lab.dir.join("t/tmux-4294967295/roosttest").as_os_str().len();
        assert!(
            socket <= 112,
            "{name}: {socket} bytes, the path of the tmux socket gets too long: a shorter name, or another target folder"
        );
        lab.end_all(); // what a killed test run may have left
        let _ = fs::remove_dir_all(&lab.dir);
        for d in ["home/.config/roost", "bin", "t"] {
            fs::create_dir_all(lab.dir.join(d)).unwrap();
        }
        for tool in ["bash", "sh", "tmux", "clear", "df", "sleep", "cat", "mkdir", "mkfifo", "true", "false", "test"] {
            lab.link(tool);
        }
        for (name, text) in [
            ("claude", CLAUDE),
            ("coor", COOR),
            ("systemd-run", SYSTEMD_RUN),
            ("systemctl", SYSTEMCTL),
            ("loginctl", LOGINCTL),
            ("cargo", CARGO),
        ] {
            lab.program(name, text);
        }
        // A login shell gets its search path from the system; put ours back.
        let profile = format!("export PATH='{}' PS1='$ '\nunset PROMPT_COMMAND\n", lab.dir.join("bin").display());
        fs::write(lab.home.join(".bash_profile"), profile).unwrap();
        lab.command("mkfifo").arg(lab.dir.join("fifo")).status().unwrap();
        lab
    }

    pub fn program(&self, name: &str, text: &str) {
        let path = self.dir.join("bin").join(name);
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// One more real program, for the tests that need it.
    pub fn link(&self, tool: &str) {
        let real = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(tool)).find(|p| p.exists());
        symlink(real.unwrap_or_else(|| panic!("the tests need {tool}")), self.dir.join("bin").join(tool)).unwrap();
    }

    /// The same under another name.
    pub fn link_as(&self, tool: &str, name: &str) {
        let real = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(tool)).find(|p| p.exists());
        symlink(real.unwrap_or_else(|| panic!("the tests need {tool}")), self.dir.join("bin").join(name)).unwrap();
    }

    pub fn without(&self, programs: &[&str]) {
        for p in programs {
            fs::remove_file(self.dir.join("bin").join(p)).unwrap();
        }
    }

    pub fn settings(&self, text: &str) {
        fs::write(self.home.join(".config/roost/config.toml"), format!("{HEAD}{text}")).unwrap();
    }

    /// The settings of a session, and its folders. With coor.
    pub fn session(&self, name: &str, more: &str) -> String {
        fs::create_dir_all(self.home.join(name)).unwrap();
        let coor = self.home.join(format!(".coor-{name}"));
        fs::create_dir_all(&coor).unwrap();
        fs::write(coor.join("credentials"), "x").unwrap();
        fs::write(coor.join("config.toml"), "[wrap]\nnudge = true\n").unwrap();
        format!(
            "[[session]]\nname = \"{name}\"\ndir = \"~/{name}\"\ncommand = \"claude -n {name}\"\nhome = \"~/.coor-{name}\"\nwake = \"WAKE {{name}}\"\n{more}\n"
        )
    }

    /// A command that sees only the laboratory.
    pub fn command(&self, program: &str) -> Command {
        let path = if program.contains('/') { PathBuf::from(program) } else { self.dir.join("bin").join(program) };
        let mut c = Command::new(path);
        c.env_clear()
            .env("PATH", self.dir.join("bin"))
            .env("HOME", &self.home)
            .env("LAB", &self.dir)
            .env("USER", "nobody")
            .env("SHELL", "/bin/bash")
            .env("TERM", "xterm")
            .env("LANG", "C.UTF-8")
            .env("TMUX_TMPDIR", self.dir.join("t"))
            .current_dir(&self.home)
            .stdin(Stdio::null());
        c
    }

    pub fn roost(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_roost")).args(args).output().unwrap()
    }

    /// stdout and stderr of a call that has to work.
    pub fn ok(&self, args: &[&str]) -> String {
        let o = self.roost(args);
        assert!(o.status.success(), "roost {args:?}: {}", text(&o));
        text(&o)
    }

    pub fn tick(&self) -> String {
        self.ok(&["tick"])
    }

    pub fn tmux(&self, args: &[&str]) -> String {
        let o = self.command("tmux").args(["-L", "roosttest"]).args(args).output().unwrap();
        text(&o).trim_end().to_string()
    }

    pub fn status(&self, name: &str) -> serde_json::Value {
        let o = self.roost(&["status", "--json"]);
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", text(&o)));
        v["sessions"].as_array().unwrap().iter().find(|s| s["name"] == name).unwrap().clone()
    }

    pub fn pid(&self, name: &str) -> Option<u32> {
        self.status(name)["pid"].as_u64().map(|p| p as u32)
    }

    pub fn pane(&self, name: &str) -> String {
        self.status(name)["pane"].as_str().unwrap_or_default().to_string()
    }

    pub fn pane_count(&self) -> usize {
        self.tmux(&["list-panes", "-a"]).lines().count()
    }

    /// The process dies without a word, with all below it.
    pub fn crash(&self, name: &str) {
        let pid = self.pid(name).unwrap_or_else(|| panic!("{name} does not run"));
        let mut all = vec![pid];
        let mut i = 0;
        while let Some(p) = all.get(i) {
            let children = fs::read_to_string(format!("/proc/{p}/task/{p}/children")).unwrap_or_default();
            all.extend(children.split_whitespace().map(|c| c.parse::<u32>().unwrap()));
            i += 1;
        }
        self.kill(&all);
        wait(&format!("the end of {name}"), || self.pid(name).is_none());
    }

    /// Only processes with the mark of this laboratory.
    fn kill(&self, pids: &[u32]) {
        for p in pids.iter().filter(|p| self.is_ours(**p)) {
            let _ = Command::new("/bin/kill").args(["-9", &p.to_string()]).stderr(Stdio::null()).status();
        }
    }

    fn is_ours(&self, pid: u32) -> bool {
        let mark = format!("LAB={}", self.dir.display());
        fs::read(format!("/proc/{pid}/environ")).is_ok_and(|e| e.split(|b| *b == 0).any(|v| v == mark.as_bytes()))
    }

    /// All processes that this laboratory has started.
    pub fn processes(&self) -> Vec<u32> {
        let pids = fs::read_dir("/proc").unwrap().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok());
        pids.filter(|p| self.is_ours(*p)).collect()
    }

    pub fn end_all(&self) {
        for _ in 0..50 {
            let all = self.processes();
            if all.is_empty() {
                return;
            }
            self.kill(&all);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The owner types in the pane of a session.
    pub fn types(&self, name: &str, line: &str) {
        self.tmux(&["send-keys", "-t", &self.pane(name), line, "Enter"]);
    }

    pub fn file(&self, name: &str) -> String {
        fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }

    pub fn touch(&self, name: &str) {
        fs::write(self.home.join(name), "").unwrap();
    }

    pub fn remove(&self, name: &str) {
        fs::remove_file(self.home.join(name)).unwrap();
    }

    /// All files below the home folder, with their texts.
    pub fn picture(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(dir: &Path, all: &mut Vec<(PathBuf, Vec<u8>)>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                if e.file_type().unwrap().is_dir() {
                    all.push((e.path(), Vec::new()));
                    walk(&e.path(), all);
                } else {
                    all.push((e.path(), fs::read(e.path()).unwrap()));
                }
            }
        }
        let mut all = Vec::new();
        walk(&self.home, &mut all);
        all.sort();
        all
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        self.end_all();
    }
}

pub fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

pub fn wait(what: &str, mut until: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !until() {
        assert!(Instant::now() < end, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}
