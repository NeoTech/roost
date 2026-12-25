//! What roost knows about agent programs: which process is a session, which conversation it
//! has, and what its screen says.

use std::path::{Path, PathBuf};

use crate::config::{Config, Kind, Session, Tool};
use crate::procs::{alive, Proc, Table};
use crate::state::{Mark, State};
use crate::tmux::Pane;

/// `roost run` writes this line before it starts a session.
pub const START_LINE: &str = "roost: start of ";

/// Finds the process of each session.
pub struct Finder<'a> {
    pub config: &'a Config,
    pub state: &'a State,
    pub table: Table,
    pub panes: Vec<Pane>,
    /// The server that the panes belong to.
    pub server: Option<u32>,
}

/// The value of `--home` of a `coor wrap`.
pub fn wrap_home(p: &Proc) -> Option<PathBuf> {
    let (name, args) = p.program();
    if name != "coor" || args.first().map(String::as_str) != Some("wrap") {
        return None;
    }
    let mut args = args.iter().take_while(|a| *a != "--");
    while let Some(a) = args.next() {
        let value = match a.strip_prefix("--home") {
            Some("") => args.next().map(String::as_str),
            Some(rest) => rest.strip_prefix('='),
            None => None,
        };
        if let Some(v) = value {
            return Some(Path::new(v).components().collect());
        }
    }
    None
}

impl Finder<'_> {
    /// The process that a start of roost wrote down, if it still runs.
    fn noted(&self, name: &str) -> Option<u32> {
        let text = self.state.get(name, Mark::Pid)?;
        let (pid, started) = text.split_once(' ')?;
        let (pid, started) = (pid.parse().ok()?, started.trim().parse().ok()?);
        alive(pid, started).then_some(pid)
    }

    pub fn pid(&self, s: &Session) -> Option<u32> {
        if let Some(pid) = self.noted(&s.name) {
            return Some(pid);
        }
        let mut all: Vec<&Proc> = self.table.all.values().collect();
        all.sort_by_key(|p| p.started);
        if let Some(home) = &s.home {
            return all.iter().find(|p| wrap_home(p).as_ref() == Some(home)).map(|p| p.pid);
        }
        // Started by hand, without coor: its program in its folder, in a pane of tmux.
        let program = |command: &[String]| {
            let first = command.first().map(Path::new).and_then(Path::file_name);
            first.map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        };
        let own = program(&s.command);
        let is_it = |p: &&&Proc| {
            let name = p.program().0;
            name == own || (!s.tool_name.is_empty() && name == s.tool_name)
        };
        let twin = |o: &&Session| {
            o.name != s.name
                && o.home.is_none()
                && o.dir == s.dir
                && (program(&o.command) == own || (o.kind == Kind::Agent && o.tool_name == s.tool_name))
        };
        let twins = self.config.sessions.iter().any(|o| twin(&o));
        let old = self.old_pane(&s.name);
        all.iter()
            .filter(is_it)
            .find(|p| {
                let Some(pane) = self.pane_of(p.pid) else { return false };
                // With two such sessions in one folder, only the pane tells which one it is.
                Table::cwd(p.pid).as_deref() == Some(&s.dir)
                    && (!twins || old.as_deref() == Some(&pane.id))
                    && !self.belongs_to_another(p.pid, s)
            })
            .map(|p| p.pid)
    }

    /// Is this process part of a session under coor, or of a different session that roost started?
    fn belongs_to_another(&self, pid: u32, s: &Session) -> bool {
        let line = self.table.line_up(pid);
        let others: Vec<u32> = self.config.sessions.iter().filter(|o| o.name != s.name).filter_map(|o| self.noted(&o.name)).collect();
        line.iter().any(|p| others.contains(p) || self.table.get(*p).is_some_and(|p| wrap_home(p).is_some()))
    }

    /// The pane in which a process runs.
    pub fn pane_of(&self, pid: u32) -> Option<&Pane> {
        let line = self.table.line_up(pid);
        line.iter().find_map(|p| self.panes.iter().find(|q| q.pid == *p))
    }

    /// The pane that a session had, if it is still there: same server, same number.
    pub fn old_pane(&self, name: &str) -> Option<String> {
        let text = self.state.get(name, Mark::Pane)?;
        let (server, pane) = text.split_once(' ')?;
        let same = server.parse().ok() == Some(self.server?);
        (same && self.panes.iter().any(|p| p.id == pane)).then(|| pane.to_string())
    }
}

/// The folder in which claude keeps its files.
fn claude_dir(s: &Session, home: &Path) -> PathBuf {
    s.env.get("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), PathBuf::from)
}

/// The folder with the conversations of claude for a working folder.
fn claude_project(s: &Session, home: &Path) -> PathBuf {
    let slug: String = s.dir.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    claude_dir(s, home).join("projects").join(slug)
}

/// Letters, digits and `-`: such an id cannot be an option or a path.
fn good_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('-') && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The conversation that a running session has now.
pub fn conversation(s: &Session, home: &Path, table: &Table, pid: u32) -> Option<String> {
    let below = table.below(pid);
    let id = match s.tool_name.as_str() {
        "claude" => below.iter().find_map(|p| {
            let text = std::fs::read_to_string(claude_dir(s, home).join(format!("sessions/{}.json", p.pid))).ok()?;
            let v: serde_json::Value = serde_json::from_str(&text).ok()?;
            // A file of an older process with the same number does not count.
            let started = v.get("procStart").and_then(|t| t.as_str()?.parse::<u64>().ok());
            if started.is_some_and(|t| t != p.started) {
                return None;
            }
            v.get("sessionId")?.as_str().map(String::from)
        }),
        // codex keeps `rollout-<time>-<id>.jsonl` open while it runs.
        "codex" => below.iter().flat_map(|p| Table::open_files(p.pid)).find_map(|f| {
            let name = f.file_name()?.to_str()?.strip_prefix("rollout-")?.strip_suffix(".jsonl")?.to_string();
            name.get(name.len().checked_sub(36)?..).map(String::from)
        }),
        _ => None,
    };
    id.filter(|id| good_id(id))
}

/// How a session goes on: the arguments, and the same in words.
pub fn resume(s: &Session, state: &State, home: &Path) -> (Vec<String>, String) {
    if s.kind == Kind::Program {
        return (Vec::new(), String::new());
    }
    let saved = state.get(&s.name, Mark::Conversation).filter(|id| good_id(id));
    let project = claude_project(s, home);
    let there = |id: &String| s.tool_name != "claude" || project.join(format!("{id}.jsonl")).is_file();
    if let Some(id) = saved.filter(there).filter(|_| !s.tool.resume.is_empty()) {
        return (s.tool.resume.iter().map(|w| w.replace("{id}", &id)).collect(), format!("conversation {id}"));
    }
    if s.tool.resume_last.is_empty() {
        return (Vec::new(), "no conversation given".into());
    }
    // claude stops with an error when it has to continue and there is nothing.
    let any = s.tool_name != "claude"
        || std::fs::read_dir(&project).into_iter().flatten().flatten().any(|e| e.path().extension().is_some_and(|x| x == "jsonl"));
    if any {
        (s.tool.resume_last.clone(), "the newest conversation of its folder".into())
    } else {
        (Vec::new(), "a new conversation".into())
    }
}

/// The part of a screen that belongs to the last start.
fn last_part(screen: &str) -> Vec<&str> {
    let lines: Vec<&str> = screen.lines().filter(|l| !l.trim().is_empty()).collect();
    let from = lines.iter().rposition(|l| l.starts_with(START_LINE)).map_or(0, |i| i + 1);
    lines.into_iter().skip(from).collect()
}

/// Is this text in the line? New versions of an agent write `Enter` and `enter`, so that makes
/// no difference.
fn says(line: &str, text: &str) -> bool {
    line.to_lowercase().contains(&text.to_lowercase())
}

/// Did it end in the normal way? Only text below the last start line counts.
pub fn said_goodbye(tool: &Tool, screen: &str) -> bool {
    last_part(screen).iter().any(|l| tool.goodbye.iter().any(|g| says(l, g)))
}

#[derive(Debug, PartialEq)]
pub enum Look {
    Ready,
    /// A question that the settings answer: its text and the keys.
    Known(String, Vec<String>),
    /// A question without an answer: the line on the screen.
    Unknown(String),
    Nothing,
}

/// What stands on the screen of a session that starts.
pub fn look(tool: &Tool, screen: &str) -> Look {
    let lines = last_part(screen);
    let lines = lines.get(lines.len().saturating_sub(25)..).unwrap_or_default();
    let has = |t: &str| lines.iter().any(|l| says(l, t));
    if tool.ready.iter().any(|r| has(r)) {
        return Look::Ready;
    }
    if let Some(a) = tool.answers.iter().find(|a| has(&a.text)) {
        return Look::Known(a.text.clone(), a.keys.clone());
    }
    if tool.question.iter().any(|q| has(q)) {
        // The question itself says more than the line about the keys.
        let line = lines.iter().find(|l| l.contains('?')).or(lines.first()).map_or("", |l| l.trim());
        return Look::Unknown(line.chars().take(120).collect());
    }
    Look::Nothing
}

/// A question while a session ends that Enter answers.
pub fn asks_to_leave(tool: &Tool, screen: &str) -> bool {
    last_part(screen).iter().any(|l| tool.leave.iter().any(|t| says(l, t)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn tool() -> Tool {
        let text = "[[session]]\nname='a'\ndir='/x'\ncommand='claude'";
        Config::parse(text, Path::new("/h")).unwrap().sessions[0].tool.clone()
    }

    /// Lesson 12.
    #[test]
    fn a_goodbye_counts_only_below_the_last_start_line() {
        let bye = "Resume this session with:\nclaude --resume x\n$ \n";
        let start = format!("{START_LINE}a, 12:00Z\n");
        assert!(said_goodbye(&tool(), bye));
        assert!(said_goodbye(&tool(), &format!("{start}work\n{bye}")));
        assert!(!said_goodbye(&tool(), &format!("{bye}{start}work\nKilled\n$ ")));
        assert!(!said_goodbye(&tool(), &format!("{start}{bye}{start}Killed\n")));
    }

    /// Lesson 10.
    #[test]
    fn questions() {
        let t = tool();
        assert_eq!(
            look(&t, "Resume from summary (recommended)\nEnter to confirm"),
            Look::Known("Resume from summary".into(), vec!["Enter".into()])
        );
        assert_eq!(
            look(&t, "Accessing workspace:\nDo you trust this folder?\n1. Yes\nEnter to confirm"),
            Look::Unknown("Do you trust this folder?".into())
        );
        assert_eq!(look(&t, "Trust this folder?\n> No, exit\nenter to confirm"), Look::Unknown("Trust this folder?".into()));
        assert_eq!(look(&t, "old text: Enter to confirm\n> \nbypass permissions on"), Look::Ready);
        assert_eq!(look(&t, "loading"), Look::Nothing);
    }

    #[test]
    fn home_of_a_coor_wrap() {
        let p = |a: &str| Proc { args: a.split(' ').map(String::from).collect(), ..Proc::default() };
        let home = Some(PathBuf::from("/h/.coor-a"));
        assert_eq!(wrap_home(&p("coor wrap --home /h/.coor-a --tool claude -- claude")), home);
        assert_eq!(wrap_home(&p("coor wrap --tool claude --home=/h/.coor-a/ -- claude")), home);
        assert_eq!(wrap_home(&p("coor wrap -- x --home /h/.coor-a")), None);
        assert_eq!(wrap_home(&p("grep wrap --home /h/.coor-a")), None);
    }
}
