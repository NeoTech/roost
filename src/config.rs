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
    /// These five stand for every session that does not say something else.
    temp: Option<Spanned<String>>,
    repo: Option<Spanned<String>>,
    branch: Option<Spanned<String>>,
    checkout: Option<Checkout>,
    setup: Option<String>,
    limits: Limits,
    panes: RawPanes,
    tool: BTreeMap<String, RawTool>,
    profile: BTreeMap<String, RawProfile>,
    session: Vec<Spanned<RawSession>>,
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
            temp: None,
            repo: None,
            branch: None,
            checkout: None,
            setup: None,
            limits: Limits::default(),
            panes: RawPanes::default(),
            tool: BTreeMap::new(),
            profile: BTreeMap::new(),
            session: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RawPanes {
    keep: bool,
    restart: Vec<Spanned<String>>,
}

/// The panes of the tmux session that are no sessions.
#[derive(Debug, Clone, Default)]
pub struct Panes {
    /// Remember them, and bring them back after the tmux server is gone.
    pub keep: bool,
    /// The only command lines that are started again: each is a program and its arguments.
    pub restart: Vec<Vec<String>>,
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

/// How `roost setup` makes a working folder.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Checkout {
    #[default]
    Clone,
    Worktree,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawServer {
    url: Option<Spanned<String>>,
    model: Option<String>,
}

/// The fields that a session and a profile have in common, written once.
macro_rules! sessions_and_profiles {
    ($($field:ident: $type:ty,)*) => {
        #[derive(Debug, Clone, Default, Deserialize)]
        #[serde(deny_unknown_fields, default)]
        struct RawProfile {
            extends: Option<Spanned<String>>,
            env: BTreeMap<String, String>,
            $($field: Option<$type>,)*
        }

        #[derive(Debug, Clone, Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RawSession {
            name: Spanned<String>,
            position: Option<u32>,
            profile: Option<Spanned<String>>,
            #[serde(default)]
            env: BTreeMap<String, String>,
            $($field: Option<$type>,)*
        }

        impl RawProfile {
            /// Takes what it does not say itself from the profile below it.
            fn fill(&mut self, below: &RawProfile) {
                $(if self.$field.is_none() { self.$field = below.$field.clone(); })*
                fill_env(&mut self.env, &below.env);
            }
        }

        impl RawSession {
            fn fill(&mut self, below: &RawProfile) {
                $(if self.$field.is_none() { self.$field = below.$field.clone(); })*
                fill_env(&mut self.env, &below.env);
            }
        }
    };
}

sessions_and_profiles! {
    kind: Kind,
    tool: Spanned<String>,
    dir: Spanned<String>,
    command: Spanned<Line>,
    model: String,
    resume: Line,
    resume_last: Line,
    window: TmuxName,
    home: Spanned<String>,
    wrap: bool,
    always: bool,
    load_check: bool,
    wake: Typed,
    busy: String,
    needs: String,
    server: RawServer,
    temp: Spanned<String>,
    env_file: Spanned<String>,
    remote_control: bool,
    repo: Spanned<String>,
    branch: Spanned<String>,
    checkout: Checkout,
    setup: String,
}

fn fill_env(env: &mut BTreeMap<String, String>, below: &BTreeMap<String, String>) {
    for (name, value) in below {
        env.entry(name.clone()).or_insert_with(|| value.clone());
    }
}

/// A message with its place in the file.
type Fault = (std::ops::Range<usize>, String);

/// A profile together with all that it builds on.
fn whole_profile(all: &BTreeMap<String, RawProfile>, name: &Spanned<String>) -> Result<RawProfile, Fault> {
    let find = |name: &Spanned<String>| {
        all.get(name.get_ref()).ok_or_else(|| {
            let known: Vec<_> = all.keys().map(String::as_str).collect();
            let known = if known.is_empty() { "there is none".into() } else { format!("there are: {}", known.join(", ")) };
            (name.span(), format!("there is no profile `{0}`; write it as [profile.{0}] ({known})", name.get_ref()))
        })
    };
    let mut profile = find(name)?.clone();
    let mut seen = vec![name.get_ref().clone()];
    let mut next = profile.extends.clone();
    while let Some(base) = next {
        if seen.contains(base.get_ref()) {
            return Err((base.span(), format!("the profiles build on each other in a ring: {}, {}", seen.join(", "), base.get_ref())));
        }
        let below = find(&base)?;
        profile.fill(below);
        seen.push(base.get_ref().clone());
        next = below.extends.clone();
    }
    Ok(profile)
}

/// The words in braces that a setting can use.
struct Words {
    list: Vec<(&'static str, Option<String>)>,
    /// A word without a value is a fault. Without a profile it stays as it is, as always.
    strict: bool,
}

impl Words {
    fn fill(&self, text: &str) -> Result<String, String> {
        let mut text = text.to_string();
        for (word, value) in &self.list {
            match value {
                Some(v) => text = text.replace(word, v),
                None if self.strict && text.contains(word) => {
                    return Err(match *word {
                        "{n}" => "`{n}` is the number at the end of the name, but this name has none".into(),
                        "{model}" => "`{model}` is used, but there is no `model`".into(),
                        _ => format!("`{word}` cannot be used here"),
                    })
                }
                None => {}
            }
        }
        Ok(text)
    }
}

/// Is this something that git can clone, and no option? Never puts the text into a message
/// when it can hold a password.
fn repo_of(text: &str, home: &Path) -> Result<String, String> {
    if let Some((scheme, rest)) = text.split_once("://") {
        let user = rest.split('/').next().and_then(|h| h.rsplit_once('@')).map(|(u, _)| u);
        if user.is_some_and(|u| u.contains(':') || scheme.starts_with("http")) {
            return Err("the `repo` holds a user or a password. Take it out; git asks its own helper for the login".into());
        }
        if !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Ok(text.into());
        }
    }
    let path = expand(text, home);
    let ssh = text.split_once(':').is_some_and(|(host, _)| !host.is_empty() && !host.contains('/') && !host.starts_with('-'));
    if path.is_absolute() || ssh {
        return Ok(path.to_string_lossy().into_owned());
    }
    Err(format!("`{text}` is no repository: write a URL, or a full path (start with `/` or `~/`)"))
}

/// Where the model server of a session is, and what it has to have.
#[derive(Debug, Clone, PartialEq)]
pub struct Server {
    /// None: `ANTHROPIC_BASE_URL` of the session.
    pub url: Option<String>,
    pub model: Option<String>,
}

/// From where a working folder comes.
#[derive(Debug, Clone, PartialEq)]
pub struct Repo {
    pub from: String,
    pub branch: Option<String>,
    pub checkout: Checkout,
    pub setup: Option<String>,
    /// The one of the top of the file.
    pub base: bool,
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
    /// A shell command; the session starts only when its exit code is 0.
    pub needs: Option<String>,
    pub server: Option<Server>,
    pub env: BTreeMap<String, String>,
    /// More variables. roost reads this file only at a start and in a check.
    pub env_file: Option<PathBuf>,
    /// Its own folder for temporary files.
    pub temp: Option<PathBuf>,
    pub remote_control: bool,
    pub repo: Option<Repo>,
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
    pub panes: Panes,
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
        let message = |at: std::ops::Range<usize>, what: String| format!("line {}: {what}", line_of(text, at.start));
        let fault = |at, what| Err(message(at, what));

        let mut names = HashSet::new();
        let mut homes = HashSet::new();
        let mut sessions = Vec::new();
        // Also the profiles that no session uses.
        for base in raw.profile.values().filter_map(|p| p.extends.as_ref()) {
            whole_profile(&raw.profile, base).map_err(|(at, what)| message(at, what))?;
        }
        for table in &raw.session {
            let mut s = table.get_ref().clone();
            if let Some(p) = &s.profile {
                match whole_profile(&raw.profile, p) {
                    Ok(p) => s.fill(&p),
                    Err((at, what)) => return fault(at, what),
                }
            }
            let kind = s.kind.unwrap_or_default();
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
            let missing = |what: &str| fault(table.span(), format!("missing field `{what}` of `{name}`: write it here or in its profile"));
            let (Some(raw_dir), Some(command)) = (&s.dir, &s.command) else {
                return missing(if s.dir.is_none() { "dir" } else { "command" });
            };
            let number = name.rsplit(|c: char| !c.is_ascii_digit()).next().filter(|n| !n.is_empty());
            let mut words = Words {
                list: vec![
                    ("{name}", Some(name.clone())),
                    ("{n}", number.map(String::from)),
                    ("{model}", s.model.clone()),
                    ("{dir}", None),
                    ("{dir_name}", None),
                ],
                strict: s.profile.is_some(),
            };
            let dir = match words.fill(raw_dir.get_ref()) {
                Ok(d) => expand(&d, home),
                Err(e) => return fault(raw_dir.span(), format!("{e} (session `{name}`)")),
            };
            if !dir.is_absolute() {
                return fault(raw_dir.span(), format!("`{}` is not a full path (start with `/` or `~/`)", dir.display()));
            }
            let dir_name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            for (word, value) in &mut words.list {
                match *word {
                    "{dir}" => *value = Some(dir.to_string_lossy().into_owned()),
                    "{dir_name}" => *value = Some(dir_name.clone()),
                    _ => {}
                }
            }
            let at_name = |e: String| format!("line {}: session `{name}`: {e}", line_of(text, s.name.span().start));
            let fill = |t: &str| words.fill(t).map_err(at_name);
            let fill_some = |t: &Option<String>| t.as_deref().map(fill).transpose();
            // A path of the settings. An empty text means: none.
            let path_of = |t: &Option<Spanned<String>>| -> Result<Option<PathBuf>, String> {
                let Some(t) = t.as_ref().filter(|t| !t.get_ref().is_empty()) else { return Ok(None) };
                let path: PathBuf = expand(&fill(t.get_ref())?, home).components().collect();
                if !path.is_absolute() {
                    return Err(message(t.span(), format!("`{}` is not a full path (start with `/` or `~/`)", path.display())));
                }
                Ok(Some(path))
            };
            let Some(first) = command.get_ref().0.first() else {
                return fault(command.span(), "the command is empty".into());
            };
            let program = Path::new(first).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let tool_name = match (&s.tool, kind) {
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
                    let path: PathBuf = expand(&fill(h.get_ref())?, home).components().collect();
                    if !path.is_absolute() {
                        return fault(h.span(), format!("`{}` is not a full path (start with `/` or `~/`)", path.display()));
                    }
                    if !homes.insert(path.clone()) {
                        return fault(h.span(), "two sessions have the same `home`: they would fight over one login".into());
                    }
                    Some(path)
                }
            };
            let mut command = command.get_ref().0.iter().map(|w| fill(w)).collect::<Result<Vec<_>, _>>()?;
            if let Some(first) = command.first_mut() {
                *first = expand(first, home).to_string_lossy().into_owned();
            }
            let window = s.window.as_ref().map_or("agents", |w| &w.0).to_string();
            let server = match &s.server {
                None => None,
                Some(r) => {
                    let url = r.url.as_ref().map(|u| fill(u.get_ref()).map(|t| (t, u.span()))).transpose()?;
                    if let Some((Err(e), at)) = url.as_ref().map(|(u, at)| (crate::server::Address::read(u), at.clone())) {
                        return fault(at, e);
                    }
                    let model = fill_some(&r.model)?.or_else(|| s.model.clone()).filter(|m| !m.is_empty());
                    Some(Server { url: url.map(|(u, _)| u), model })
                }
            };
            // The top of the file does not make a folder for a program.
            let agent = kind == Kind::Agent;
            let from = s.repo.as_ref().or(raw.repo.as_ref().filter(|_| agent)).filter(|r| !r.get_ref().is_empty());
            let checkout = s.checkout.or(raw.checkout).unwrap_or_default();
            let repo = match from {
                None => None,
                Some(r) => {
                    let from = match repo_of(&fill(r.get_ref())?, home) {
                        Ok(f) => f,
                        Err(e) => return fault(r.span(), e),
                    };
                    if checkout == Checkout::Worktree && !from.starts_with('/') {
                        return fault(r.span(), "checkout = \"worktree\" needs a clone on this machine as `repo`, not a URL".into());
                    }
                    let branch = s.branch.as_ref().or(raw.branch.as_ref()).filter(|b| !b.get_ref().is_empty());
                    if let Some(b) = branch.filter(|b| b.get_ref().starts_with('-')) {
                        return fault(b.span(), format!("`{}` cannot be a branch", b.get_ref()));
                    }
                    let base = raw.repo.as_ref().is_some_and(|b| b.get_ref() == r.get_ref());
                    Some(Repo {
                        from,
                        branch: branch.map(|b| fill(b.get_ref())).transpose()?,
                        checkout,
                        setup: fill_some(&s.setup.clone().or_else(|| raw.setup.clone()))?.filter(|t| !t.is_empty()),
                        base,
                    })
                }
            };
            let mut env = BTreeMap::new();
            for (k, v) in &s.env {
                env.insert(k.clone(), expand(&fill(v)?, home).to_string_lossy().into_owned());
            }
            let wake = match &s.wake {
                Some(w) => Some(Typed::try_from(fill(&w.0)?).map_err(at_name)?.0),
                None => None,
            };
            sessions.push(Session {
                name: name.clone(),
                kind,
                tool_name,
                tool,
                command,
                window,
                position: s.position,
                home: coor,
                wrap: s.wrap.unwrap_or(true),
                always: s.always.unwrap_or(false),
                load_check: s.load_check.unwrap_or(true),
                wake,
                busy: fill_some(&s.busy)?,
                needs: fill_some(&s.needs)?.filter(|t| !t.is_empty()),
                server,
                env,
                env_file: path_of(&s.env_file)?,
                temp: path_of(&if s.temp.is_some() { s.temp.clone() } else { raw.temp.clone() })?,
                remote_control: s.remote_control.unwrap_or(false),
                repo,
                dir,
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
        let mut restart = Vec::new();
        for entry in &raw.panes.restart {
            // Not the text in the message: a command line can hold a password.
            let words = split_words(entry.get_ref()).map_err(|e| message(entry.span(), e))?;
            let program = words.first().map_or("", String::as_str);
            if program.is_empty() || program.contains('/') || words.iter().any(|w| w.chars().any(char::is_control)) {
                return fault(entry.span(), "an entry of `restart` is the name of a program, without a path, and its arguments".into());
            }
            restart.push(words);
        }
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
            panes: Panes { keep: raw.panes.keep, restart },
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
    fn panes_are_off_and_their_list_holds_names_and_arguments() {
        let c = parse("").unwrap();
        assert!(!c.panes.keep && c.panes.restart.is_empty());
        let c = parse("[panes]\nkeep = true\nrestart = [\"buildq top\", \"watch 'a b'\"]\n").unwrap();
        assert!(c.panes.keep);
        assert_eq!(c.panes.restart, [vec!["buildq", "top"], vec!["watch", "a b"]]);
        for bad in ["''", "\"/usr/bin/top\"", "\"top 'x\"", "\"a\\nb 'c\\nd'\""] {
            let e = parse(&format!("[panes]\nrestart = [{bad}]\n")).err().unwrap_or_else(|| panic!("no fault in: {bad}"));
            assert!(e.starts_with("line 2:"), "{bad}: {e}");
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
    fn a_session_wins_over_its_profile_and_env_merges() {
        let c = parse(concat!(
            "temp = \"~/t/{name}\"\n",
            "[profile.base]\ndir='~/p-{n}'\nwake='hi {name} {since}'\nbusy='test {dir_name}'\nalways=true\nhome='~/.coor-{name}'\n",
            "[profile.base.env]\nA='base'\nB='base'\nD='~/x/{name}'\n",
            "[profile.local]\nextends='base'\nmodel='m1'\ncommand='claude --model {model} -n {name}'\nserver={}\nenv_file='~/{name}.env'\n",
            "[profile.local.env]\nB='local'\nC='{model}'\n",
            "[[session]]\nname='w-3'\nprofile='local'\n",
            "[[session]]\nname='w-4'\nprofile='local'\nmodel='m2'\nalways=false\ndir='/other place'\ntemp=''\nenv_file=''\nenv={C='own'}\n",
        ))
        .unwrap();
        let (a, b) = (&c.sessions[0], &c.sessions[1]);
        let env = |s: &Session| s.env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
        assert_eq!((a.dir.as_path(), b.dir.as_path()), (Path::new("/u/me/p-3"), Path::new("/other place")));
        assert_eq!(a.command, ["claude", "--model", "m1", "-n", "w-3"]);
        assert_eq!(b.command, ["claude", "--model", "m2", "-n", "w-4"]);
        assert_eq!(env(a), "A=base B=local C=m1 D=/u/me/x/w-3");
        assert_eq!(env(b), "A=base B=local C=own D=/u/me/x/w-4");
        assert_eq!((a.always, b.always), (true, false));
        assert_eq!((a.busy.as_deref(), b.busy.as_deref()), (Some("test p-3"), Some("test other place")));
        assert_eq!((a.wake.as_deref(), a.home.as_deref()), (Some("hi w-3 {since}"), Some(Path::new("/u/me/.coor-w-3"))));
        assert_eq!((a.temp.as_deref(), b.temp.as_deref()), (Some(Path::new("/u/me/t/w-3")), None));
        assert_eq!((a.env_file.as_deref(), b.env_file.as_deref()), (Some(Path::new("/u/me/w-3.env")), None));
        assert_eq!(b.server, Some(Server { url: None, model: Some("m2".into()) }));
    }

    #[test]
    fn faults_of_profiles() {
        let s = "[[session]]\nname='a'\ndir='/x'\n";
        let cases = [
            (format!("{s}profile='no'\n"), "line 4:", "no profile `no`"),
            (format!("[profile.p]\nalways=true\n{s}profile='p'\n"), "line 3:", "missing field `command`"),
            (format!("[profile.p]\nextends='q'\n[profile.q]\nextends='p'\n{s}command='x'\n"), "line ", "ring"),
            (format!("[profile.p]\nextends='p'\n{s}command='x'\n"), "line 2:", "ring"),
            ("[profile.p]\nname='x'\n".into(), "line 2:", "unknown field"),
            (format!("[profile.p]\ncommand='claude --model {{model}}'\n{s}profile='p'\n"), "line 4:", "no `model`"),
            (format!("[profile.p]\ncommand='claude {{n}}'\n{s}profile='p'\n"), "line 4:", "this name has none"),
            (format!("{s}command='x'\ntemp='t'\n"), "line 5:", "full path"),
            (format!("{s}command='x'\nserver={{url='https://a'}}\n"), "line 5:", "`needs`"),
            (format!("{s}command='x'\nrepo='x/y'\n"), "line 5:", "no repository"),
            (format!("{s}command='x'\nrepo='https://git.example/a'\ncheckout='worktree'\n"), "line 5:", "on this machine"),
            (format!("{s}command='x'\nrepo='/r'\nbranch='--x'\n"), "line 6:", "cannot be a branch"),
        ];
        for (text, line, what) in cases {
            let e = parse(&text).err().unwrap_or_else(|| panic!("no fault in: {text}"));
            assert!(e.starts_with(line) && e.contains(what), "{text}\n=> {e}");
        }
        for url in ["https://me:hunter2@git.example/a", "https://hunter2@git.example/a", "ssh://me:hunter2@git.example/a"] {
            let e = parse(&format!("repo='{url}'\n{s}command='x'\n")).err().unwrap();
            assert!(e.starts_with("line 1:") && !e.contains("hunter2"), "{e}");
        }
    }

    #[test]
    fn the_nearest_repo_wins() {
        let c = parse(concat!(
            "repo='https://git.example/a.git'\nbranch='main'\nsetup='make {name}'\n",
            "[profile.p]\nrepo='git@git.example:b.git'\nbranch='dev'\n",
            "[[session]]\nname='a'\ndir='/a'\ncommand='claude'\n",
            "[[session]]\nname='b'\ndir='/b'\ncommand='claude'\nprofile='p'\n",
            "[[session]]\nname='c'\ndir='/c'\ncommand='claude'\nprofile='p'\nrepo='~/c'\nbranch=''\ncheckout='worktree'\nsetup=''\n",
            "[[session]]\nname='none'\ndir='/d'\ncommand='claude'\nrepo=''\n",
            "[[session]]\nname='top'\ndir='/e'\ncommand='top'\nkind='program'\n",
            "[[session]]\nname='bot'\ndir='/f'\ncommand='bot'\nkind='program'\nrepo='/bot'\n",
        ))
        .unwrap();
        let r = |i: usize| c.sessions[i].repo.clone();
        let repo = |from: &str, branch: Option<&str>, checkout, setup: Option<&str>, base| {
            Some(Repo { from: from.into(), branch: branch.map(String::from), checkout, setup: setup.map(String::from), base })
        };
        assert_eq!(r(0), repo("https://git.example/a.git", Some("main"), Checkout::Clone, Some("make a"), true));
        assert_eq!(r(1), repo("git@git.example:b.git", Some("dev"), Checkout::Clone, Some("make b"), false));
        assert_eq!(r(2), repo("/u/me/c", None, Checkout::Worktree, None, false));
        assert_eq!((r(3), r(4)), (None, None));
        assert_eq!(r(5).map(|r| r.from), Some("/bot".into()));
    }

    /// What was written for version 0.1 means the same.
    #[test]
    fn old_settings_get_nothing_new() {
        let c =
            parse("[[session]]\nname='a'\ndir='/x'\ncommand=\"claude '{n} {model} {id}'\"\nbusy=\"awk '{print}'\"\nenv={A='{model}'}\n")
                .unwrap();
        let s = &c.sessions[0];
        assert_eq!(s.command, ["claude", "{n} {model} {id}"]);
        assert_eq!((s.busy.as_deref(), s.env["A"].as_str()), (Some("awk '{print}'"), "{model}"));
        assert!(s.temp.is_none() && s.env_file.is_none() && s.needs.is_none() && s.server.is_none() && s.repo.is_none());
        assert!(!s.remote_control && s.wrap && s.load_check && !s.always);
    }

    #[test]
    fn the_kinds_example_is_right() {
        let c = parse(include_str!("../examples/kinds.toml")).unwrap();
        let s = |n: &str| c.session(n).unwrap();
        assert_eq!(c.sessions[0].name, "coordinator");
        assert!(s("coordinator").always && !s("coordinator").load_check && s("worker-1").remote_control);
        assert!(s("worker-2").env.values().filter(|v| *v == "my-model").count() >= 5 && s("worker-2").server.is_some());
        assert_eq!((s("worker-3").dir.as_path(), s("worker-4").tool_name.as_str()), (Path::new("/u/me/src/project-3"), "codex"));
        assert!(s("monitor").repo.is_none() && s("worker-4").repo.is_some());
    }

    #[test]
    fn the_example_is_right() {
        let c = parse(include_str!("../examples/config.toml")).unwrap();
        assert_eq!(c.sessions.len(), 4);
        assert_eq!(c.sessions[0].name, "lead");
        assert_eq!(c.sessions[2].tool_name, "codex");
    }
}
