//! The settings file: `~/.config/roost/config.toml`. All of it is checked when it
//! is read, and each fault is reported with its line.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use toml::Spanned;

use crate::util::split_words;

/// A length of time: `45s`, `30m`, `3h`, `0.5s`.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(try_from = "String")]
pub struct Span(pub Duration);

impl Span {
    const fn secs(n: u64) -> Span {
        Span(Duration::from_secs(n))
    }
}

impl TryFrom<String> for Span {
    type Error = String;
    fn try_from(text: String) -> Result<Span, String> {
        let bad = || format!("`{text}` is not a time; write it like 45s, 30m or 3h");
        let (number, unit) = text.split_at(text.len().saturating_sub(1));
        let scale = match unit {
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            _ => return Err(bad()),
        };
        let n: f64 = number.trim().parse().map_err(|_| bad())?;
        let secs = n * scale;
        if !(0.0..=31_536_000.0).contains(&secs) {
            return Err(bad());
        }
        Ok(Span(Duration::from_secs_f64(secs)))
    }
}

/// An amount of memory or disk: `2G`, `500M`. Kept in MiB.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(try_from = "String")]
pub struct Size(pub u64);

impl TryFrom<String> for Size {
    type Error = String;
    fn try_from(text: String) -> Result<Size, String> {
        let bad = || format!("`{text}` is not a size; write it like 2G or 500M");
        let (number, unit) = text.split_at(text.len().saturating_sub(1));
        let scale = match unit {
            "M" => 1,
            "G" => 1024,
            "T" => 1024 * 1024,
            _ => return Err(bad()),
        };
        let n: u32 = number.trim().parse().map_err(|_| bad())?;
        Ok(Size(u64::from(n) * scale))
    }
}

/// `238x87`: the size of a new tmux session.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(try_from = "String")]
pub struct Screen(pub u32, pub u32);

impl TryFrom<String> for Screen {
    type Error = String;
    fn try_from(text: String) -> Result<Screen, String> {
        let part = |t: &str| t.parse().ok().filter(|n| (20..=2000).contains(n));
        text.split_once('x')
            .and_then(|(w, h)| Some(Screen(part(w)?, part(h)?)))
            .ok_or(format!("`{text}` is not a screen size; write it like 200x50"))
    }
}

/// A command line without shell features, already split into words.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(try_from = "String")]
pub struct Line(pub Vec<String>);

impl TryFrom<String> for Line {
    type Error = String;
    fn try_from(text: String) -> Result<Line, String> {
        split_words(&text).map(Line)
    }
}

/// Text that is typed into a session: one line, no control characters.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "String")]
pub struct Typed(pub String);

impl TryFrom<String> for Typed {
    type Error = String;
    fn try_from(text: String) -> Result<Typed, String> {
        if text.trim().is_empty() || text.chars().any(char::is_control) {
            return Err("this text is typed into a session: it must be one line and not empty".into());
        }
        Ok(Typed(text))
    }
}

/// A name of tmux: `:` and `.` have a meaning there.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "String")]
pub struct TmuxName(pub String);

impl TryFrom<String> for TmuxName {
    type Error = String;
    fn try_from(text: String) -> Result<TmuxName, String> {
        if text.is_empty()
            || text.starts_with(['=', '-', '@', '$', '%'])
            || text.contains([':', '.', '#'])
            || text.chars().any(char::is_control)
        {
            return Err(format!("`{text}` cannot be a name in tmux (no `:`, `.` or `#`)"));
        }
        Ok(TmuxName(text))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Agent,
    Program,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RawFile {
    grace: Span,
    starts_per_hour: u32,
    retry: Span,
    restart_delay: Span,
    start_wait: Span,
    type_pause: Span,
    tmux_session: TmuxName,
    tmux_socket: Option<String>,
    screen: Screen,
    order: Vec<Spanned<String>>,
    notify: Option<String>,
    pause_while: Option<String>,
    limits: Limits,
    tool: BTreeMap<String, RawTool>,
    session: Vec<RawSession>,
}

impl Default for RawFile {
    fn default() -> RawFile {
        RawFile {
            grace: Span::secs(45),
            starts_per_hour: 3,
            retry: Span::secs(1800),
            restart_delay: Span::secs(30),
            start_wait: Span::secs(90),
            type_pause: Span::secs(2),
            tmux_session: TmuxName("main".into()),
            tmux_socket: None,
            screen: Screen(200, 50),
            order: Vec::new(),
            notify: None,
            pause_while: None,
            limits: Limits::default(),
            tool: BTreeMap::new(),
            session: Vec::new(),
        }
    }
}

/// Problems of the machine that roost reports. It does nothing about them.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    pub min_memory: Option<Size>,
    pub min_disk: Option<Size>,
    pub old_build: Option<Span>,
    /// Programs that are a build: for `old_build`, and a session with one is busy.
    pub build_programs: Vec<String>,
}

impl Default for Limits {
    fn default() -> Limits {
        let programs = ["cargo", "rustc", "make", "ninja", "buildq"];
        Limits { min_memory: None, min_disk: None, old_build: None, build_programs: programs.map(String::from).to_vec() }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub text: String,
    pub keys: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RawTool {
    ready: Option<Vec<String>>,
    question: Option<Vec<String>>,
    answer: Vec<Answer>,
    exit: Option<Typed>,
    leave: Option<Vec<String>>,
    goodbye: Option<Vec<String>>,
    resume: Option<Line>,
    resume_last: Option<Line>,
}

/// What roost knows about an agent program.
#[derive(Debug, Clone, Default)]
pub struct Tool {
    /// One of these texts on the screen: the prompt is there.
    pub ready: Vec<String>,
    /// One of these texts on the screen: it asks something.
    pub question: Vec<String>,
    pub answers: Vec<Answer>,
    /// Typed to end it. None: Ctrl-C.
    pub exit: Option<String>,
    /// Questions while it ends. Enter answers them.
    pub leave: Vec<String>,
    /// What it writes when it ends in the normal way.
    pub goodbye: Vec<String>,
    pub resume: Vec<String>,
    pub resume_last: Vec<String>,
}

impl Tool {
    fn built_in(name: &str) -> Tool {
        let list = |l: &[&str]| l.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        match name {
            "claude" => Tool {
                ready: list(&["bypass permissions on", "accept edits on", "plan mode on", "auto mode on", "? for shortcuts"]),
                question: list(&["Enter to confirm", "Resume from summary"]),
                answers: vec![Answer { text: "Resume from summary".into(), keys: list(&["Enter"]) }],
                exit: Some("/exit".into()),
                leave: list(&["Exit and stop", "Exit anyway"]),
                goodbye: list(&["Resume this session with"]),
                resume: list(&["--resume", "{id}"]),
                resume_last: list(&["--continue"]),
            },
            "codex" => Tool {
                ready: list(&["? for shortcuts", "context left"]),
                question: list(&["Press enter to continue", "Press enter to confirm"]),
                exit: Some("/quit".into()),
                goodbye: list(&["codex resume"]),
                resume: list(&["resume", "{id}"]),
                resume_last: list(&["resume", "--last"]),
                ..Tool::default()
            },
            _ => Tool::default(),
        }
    }

    fn with(mut self, raw: &RawTool) -> Tool {
        fn put<T: Clone>(to: &mut T, from: &Option<T>) {
            if let Some(v) = from {
                *to = v.clone();
            }
        }
        put(&mut self.ready, &raw.ready);
        put(&mut self.question, &raw.question);
        put(&mut self.leave, &raw.leave);
        put(&mut self.goodbye, &raw.goodbye);
        put(&mut self.resume, &raw.resume.as_ref().map(|l| l.0.clone()));
        put(&mut self.resume_last, &raw.resume_last.as_ref().map(|l| l.0.clone()));
        if let Some(e) = &raw.exit {
            self.exit = Some(e.0.clone());
        }
        // The answers of the settings come before the built-in ones.
        self.answers.splice(0..0, raw.answer.iter().cloned());
        self
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSession {
    name: Spanned<String>,
    #[serde(default)]
    kind: Kind,
    tool: Option<Spanned<String>>,
    dir: Spanned<String>,
    command: Spanned<Line>,
    resume: Option<Line>,
    resume_last: Option<Line>,
    window: Option<TmuxName>,
    position: Option<u32>,
    home: Option<Spanned<String>>,
    #[serde(default = "yes")]
    wrap: bool,
    #[serde(default)]
    always: bool,
    #[serde(default = "yes")]
    load_check: bool,
    wake: Option<Typed>,
    busy: Option<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct Session {
    pub name: String,
    pub kind: Kind,
    /// `claude`, `codex` or a name of the settings; empty for a program.
    pub tool_name: String,
    pub tool: Tool,
    pub dir: PathBuf,
    pub command: Vec<String>,
    pub window: String,
    pub position: Option<u32>,
    /// The settings folder of coor for this session.
    pub home: Option<PathBuf>,
    /// roost puts `coor wrap` before the command.
    pub wrap: bool,
    pub always: bool,
    pub load_check: bool,
    pub wake: Option<String>,
    pub busy: Option<String>,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub grace: Duration,
    pub starts_per_hour: usize,
    pub retry: Duration,
    pub restart_delay: Duration,
    pub start_wait: Duration,
    pub type_pause: Duration,
    pub tmux_session: String,
    pub tmux_socket: Option<String>,
    pub screen: Screen,
    pub notify: Option<String>,
    pub pause_while: Option<String>,
    pub limits: Limits,
    /// In the order of start.
    pub sessions: Vec<Session>,
}

/// `~/x` is a path in the home folder.
pub fn expand(text: &str, home: &Path) -> PathBuf {
    match text.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if text == "~" => home.to_path_buf(),
        None => PathBuf::from(text),
    }
}

fn line_of(text: &str, at: usize) -> usize {
    text.bytes().take(at).filter(|b| *b == b'\n').count() + 1
}

impl Config {
    pub fn load(path: &Path, home: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                format!(
                    "there are no settings yet: {} does not exist. `roost init` writes it from the sessions that run now",
                    path.display()
                )
            }
            _ => format!("cannot read {}: {e}", path.display()),
        })?;
        Config::parse(&text, home).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(text: &str, home: &Path) -> Result<Config, String> {
        let raw: RawFile = toml::from_str(text).map_err(|e| {
            let line = e.span().map_or(1, |s| line_of(text, s.start));
            format!("line {line}: {}", e.message().trim())
        })?;
        let fault = |at: std::ops::Range<usize>, what: String| Err(format!("line {}: {what}", line_of(text, at.start)));

        let mut names = HashSet::new();
        let mut homes = HashSet::new();
        let mut sessions = Vec::new();
        for s in &raw.session {
            let name = s.name.get_ref();
            let good = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
            if name.is_empty() || !name.starts_with(|c: char| c.is_ascii_alphanumeric()) || !name.chars().all(good) {
                return fault(s.name.span(), format!("`{name}` cannot be the name of a session (letters, digits, `-`, `_`, `.`)"));
            }
            if name == "all" {
                return fault(s.name.span(), "`all` means every session; choose another name".into());
            }
            if !names.insert(name.clone()) {
                return fault(s.name.span(), format!("two sessions have the name `{name}`"));
            }
            let dir = expand(s.dir.get_ref(), home);
            if !dir.is_absolute() {
                return fault(s.dir.span(), format!("`{}` is not a full path (start with `/` or `~/`)", dir.display()));
            }
            let Some(first) = s.command.get_ref().0.first() else {
                return fault(s.command.span(), "the command is empty".into());
            };
            let program = Path::new(first).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let tool_name = match (&s.tool, s.kind) {
                (Some(t), Kind::Program) => {
                    return fault(t.span(), "a program has no tool; leave `tool` out or use kind = \"agent\"".into())
                }
                (None, Kind::Program) => String::new(),
                (Some(t), Kind::Agent) => {
                    let known = ["claude", "codex"].contains(&t.get_ref().as_str()) || raw.tool.contains_key(t.get_ref());
                    if !known {
                        return fault(t.span(), format!("tool `{0}` is not known; describe it in [tool.{0}]", t.get_ref()));
                    }
                    t.get_ref().clone()
                }
                (None, Kind::Agent) if program == "codex" || raw.tool.contains_key(&program) => program,
                (None, Kind::Agent) => "claude".into(),
            };
            let mut tool = Tool::built_in(&tool_name);
            if let Some(raw) = raw.tool.get(&tool_name) {
                tool = tool.with(raw);
            }
            if let Some(l) = &s.resume {
                tool.resume = l.0.clone();
            }
            if let Some(l) = &s.resume_last {
                tool.resume_last = l.0.clone();
            }
            let coor = match &s.home {
                None => None,
                Some(h) => {
                    let path: PathBuf = expand(h.get_ref(), home).components().collect();
                    if !path.is_absolute() {
                        return fault(h.span(), format!("`{}` is not a full path (start with `/` or `~/`)", path.display()));
                    }
                    if !homes.insert(path.clone()) {
                        return fault(h.span(), "two sessions have the same `home`: they would fight over one login".into());
                    }
                    Some(path)
                }
            };
            let mut command = s.command.get_ref().0.clone();
            if let Some(first) = command.first_mut() {
                *first = expand(first, home).to_string_lossy().into_owned();
            }
            let window = s.window.as_ref().map_or("agents", |w| &w.0).to_string();
            sessions.push(Session {
                name: name.clone(),
                kind: s.kind,
                tool_name,
                tool,
                dir,
                command,
                window,
                position: s.position,
                home: coor,
                wrap: s.wrap,
                always: s.always,
                load_check: s.load_check,
                wake: s.wake.as_ref().map(|w| w.0.clone()),
                busy: s.busy.clone(),
                env: s.env.iter().map(|(k, v)| (k.clone(), expand(v, home).to_string_lossy().into_owned())).collect(),
            });
        }
        let mut place = std::collections::HashMap::new();
        for (i, o) in raw.order.iter().enumerate() {
            if !names.contains(o.get_ref()) {
                return fault(o.span(), format!("`order` names `{}`, but there is no such session", o.get_ref()));
            }
            place.entry(o.get_ref().clone()).or_insert(i);
        }
        sessions.sort_by_key(|s| place.get(&s.name).copied().unwrap_or(usize::MAX));
        Ok(Config {
            grace: raw.grace.0,
            starts_per_hour: raw.starts_per_hour.max(1) as usize,
            retry: raw.retry.0,
            restart_delay: raw.restart_delay.0,
            start_wait: raw.start_wait.0,
            type_pause: raw.type_pause.0,
            tmux_session: raw.tmux_session.0,
            tmux_socket: raw.tmux_socket.map(|s| if s.contains('/') { expand(&s, home).to_string_lossy().into_owned() } else { s }),
            screen: raw.screen,
            notify: raw.notify,
            pause_while: raw.pause_while,
            limits: raw.limits,
            sessions,
        })
    }

    pub fn session(&self, name: &str) -> Result<&Session, String> {
        self.sessions.iter().find(|s| s.name == name).ok_or_else(|| {
            let all: Vec<_> = self.sessions.iter().map(|s| s.name.as_str()).collect();
            format!("there is no session `{name}`; the settings have: {}", all.join(", "))
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Config, String> {
        Config::parse(text, Path::new("/u/me"))
    }

    #[test]
    fn defaults_and_order() {
        let c = parse("order = [\"b\"]\n[[session]]\nname=\"a\"\ndir=\"~/x\"\ncommand=\"claude -n 'a b'\"\n[[session]]\nname=\"b\"\ndir=\"/y\"\ncommand=\"~/run.sh\"\nhome=\"~/.coor-b/\"\n").unwrap();
        assert_eq!(c.sessions[0].name, "b");
        assert_eq!(c.sessions[0].command, ["/u/me/run.sh"]);
        assert_eq!(c.sessions[0].home.as_deref(), Some(Path::new("/u/me/.coor-b")));
        assert_eq!(c.sessions[1].dir, Path::new("/u/me/x"));
        assert_eq!(c.sessions[1].command, ["claude", "-n", "a b"]);
        assert_eq!(c.sessions[1].tool.resume, ["--resume", "{id}"]);
        assert_eq!((c.grace.as_secs(), c.starts_per_hour, c.retry.as_secs()), (45, 3, 1800));
    }

    #[test]
    fn each_fault_has_its_line() {
        let s = "[[session]]\nname = \"a\"\ndir = \"/x\"\ncommand = \"claude\"\n";
        let cases = [
            ("grace = \"soon\"\n".to_string(), "line 1:", "not a time"),
            ("\ngrase = \"1s\"\n".into(), "line 2:", "unknown field"),
            ("[limits]\nmin_disk = \"many\"\n".into(), "line 2:", "not a size"),
            (format!("{s}[[session]]\nname = \"a\"\ndir = \"/x\"\ncommand = \"claude\"\n"), "line 6:", "two sessions"),
            (format!("order = [\"a\",\n  \"zz\"]\n{s}"), "line 2:", "no such session"),
            (format!("{s}tool = \"other\"\n"), "line 5:", "not known"),
            (format!("{s}wake = \"a\\nb\"\n"), "line 5:", "one line"),
            (format!("{s}window = \"a:b\"\n"), "line 5:", "tmux"),
            (s.replace("/x", "x"), "line 3:", "full path"),
            (s.replace("claude", ""), "line 4:", "empty"),
            (s.replace("claude", "claude 'x"), "line 4:", "not closed"),
            (s.replace("\"a\"", "\"a b\""), "line 2:", "name"),
            ("[[session]]\nname = \"a\"\n".into(), "line 1:", "missing field"),
            ("x = [\n".into(), "line ", ""),
        ];
        for (text, line, what) in cases {
            let e = parse(&text).err().unwrap_or_else(|| panic!("no fault in: {text}"));
            assert!(e.starts_with(line) && e.contains(what), "{text}\n=> {e}");
        }
    }

    #[test]
    fn a_tool_of_the_settings_changes_only_what_it_names() {
        let c = parse("[tool.claude]\nready=[\"go\"]\n[[tool.claude.answer]]\ntext=\"trust\"\nkeys=[\"1\",\"Enter\"]\n[tool.my]\nexit=\"bye\"\n[[session]]\nname=\"a\"\ndir=\"/x\"\ncommand=\"./run.sh\"\n[[session]]\nname=\"b\"\ndir=\"/x\"\ncommand=\"my --fast\"\n").unwrap();
        let (a, b) = (&c.sessions[0].tool, &c.sessions[1].tool);
        assert_eq!((a.ready[0].as_str(), a.exit.as_deref(), a.answers.len()), ("go", Some("/exit"), 2));
        assert_eq!(a.answers[0].text, "trust");
        assert_eq!((c.sessions[1].tool_name.as_str(), b.exit.as_deref()), ("my", Some("bye")));
    }

    #[test]
    fn the_example_is_right() {
        let c = parse(include_str!("../examples/config.toml")).unwrap();
        assert_eq!(c.sessions.len(), 4);
        assert_eq!(c.sessions[0].name, "lead");
        assert_eq!(c.sessions[2].tool_name, "codex");
    }
}
