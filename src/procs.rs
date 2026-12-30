//! The processes of the machine. All that is special for Linux (`/proc`) is in this file;
//! another system needs only another `Table::read`, `Table::cwd` and `Table::open_files`.

use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    /// The short name that the kernel keeps.
    pub name: String,
    pub args: Vec<String>,
    /// Ticks since boot. Together with the pid it names one process for ever.
    pub started: u64,
    pub group: u32,
    /// The process group in front of its terminal; -1 without a terminal.
    pub front: i32,
}

impl Proc {
    /// The program and its arguments; for a script the script, not the shell that runs it.
    pub fn program(&self) -> (&str, &[String]) {
        let base = |t: &String| -> usize { t.rfind('/').map_or(0, |i| i + 1) };
        let name = |t: &'_ String| -> String { t.get(base(t)..).unwrap_or(t).to_string() };
        let interpreters = ["bash", "sh", "dash", "zsh", "node", "python", "python3"];
        let mut args = self.args.as_slice();
        if let [first, second, ..] = args {
            if interpreters.contains(&name(first).trim_start_matches('-')) && !second.starts_with('-') {
                args = args.get(1..).unwrap_or_default();
            }
        }
        match args {
            [first, rest @ ..] => (first.get(base(first)..).unwrap_or(first), rest),
            [] => (&self.name, &[]),
        }
    }
}

#[derive(Debug, Default)]
pub struct Table {
    pub all: HashMap<u32, Proc>,
    /// Seconds since boot.
    uptime: f64,
}

/// The kernel counts process times in 1/100 s for every program (USER_HZ).
const TICKS: f64 = 100.0;

impl Table {
    pub fn read() -> Table {
        let mut all = HashMap::new();
        for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else { continue };
            if let Some(p) = read_one(pid) {
                all.insert(pid, p);
            }
        }
        let uptime = std::fs::read_to_string("/proc/uptime").ok();
        let uptime = uptime.and_then(|t| t.split(' ').next()?.parse().ok()).unwrap_or(0.0);
        Table { all, uptime }
    }

    pub fn get(&self, pid: u32) -> Option<&Proc> {
        self.all.get(&pid)
    }

    /// The process itself, its parent, and so on.
    pub fn line_up(&self, pid: u32) -> Vec<u32> {
        let mut line = Vec::new();
        let mut next = pid;
        while let Some(p) = self.get(next) {
            if line.contains(&next) {
                break;
            }
            line.push(next);
            next = p.parent;
        }
        line
    }

    /// The process itself and all below it, the nearest first.
    pub fn below(&self, pid: u32) -> Vec<&Proc> {
        let mut children: HashMap<u32, Vec<&Proc>> = HashMap::new();
        for p in self.all.values() {
            children.entry(p.parent).or_default().push(p);
        }
        let mut found: Vec<&Proc> = self.get(pid).into_iter().collect();
        let mut i = 0;
        while let Some(p) = found.get(i).copied() {
            let mut next = children.remove(&p.pid).unwrap_or_default();
            next.sort_by_key(|p| p.started);
            found.extend(next);
            i += 1;
        }
        found
    }

    pub fn age(&self, p: &Proc) -> u64 {
        (self.uptime - p.started as f64 / TICKS).max(0.0) as u64
    }

    pub fn cwd(pid: u32) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }

    pub fn open_files(pid: u32) -> Vec<PathBuf> {
        let dir = std::fs::read_dir(format!("/proc/{pid}/fd"));
        dir.into_iter().flatten().flatten().filter_map(|e| std::fs::read_link(e.path()).ok()).collect()
    }
}

/// None: there is no such process, or it has ended and only its entry is left.
pub fn read_one(pid: u32) -> Option<Proc> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name stands in brackets and can hold spaces and brackets itself.
    let (head, tail) = stat.rsplit_once(')')?;
    let name = head.split_once('(')?.1.to_string();
    let f: Vec<&str> = tail.split_whitespace().collect();
    if matches!(*f.first()?, "Z" | "X") {
        return None;
    }
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let mut args: Vec<String> = raw.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    args.pop();
    Some(Proc {
        pid,
        parent: f.get(1)?.parse().ok()?,
        name,
        args,
        group: f.get(2)?.parse().ok()?,
        front: f.get(5)?.parse().ok()?,
        started: f.get(19)?.parse().ok()?,
    })
}

/// Does this very process still run?
pub fn alive(pid: u32, started: u64) -> bool {
    read_one(pid).is_some_and(|p| p.started == started)
}

pub const SHELLS: [&str; 7] = ["bash", "zsh", "fish", "sh", "dash", "ksh", "ash"];

/// Waits a shell in the terminal of this process? Only then may roost type a command.
/// A shell that runs a script or a command does not count.
pub fn shell_waits(table: &Table, pane_pid: u32) -> Result<(), String> {
    let first = table.get(pane_pid).ok_or("its process is gone")?;
    let front = u32::try_from(first.front).ok().and_then(|f| table.get(f));
    let Some(front) = front else { return Err("nothing runs in front".into()) };
    let program = front.args.first().map_or(front.name.as_str(), String::as_str);
    let program = program.rsplit('/').next().unwrap_or(program).trim_start_matches('-');
    if !SHELLS.contains(&program) {
        return Err(format!("`{}` runs there", front.name));
    }
    let mut args = front.args.iter().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--rcfile" | "--init-file" => {
                args.next();
            }
            "-c" => return Err("a shell runs a command there".into()),
            a if !a.starts_with(['-', '+']) => return Err(format!("the script `{a}` runs there")),
            _ => {}
        }
    }
    Ok(())
}

/// Runs something in the process group of the shell itself? Its start files do that. It can be
/// a program that stays in the background, so this is only a reason to wait a little.
pub fn shell_starts(table: &Table, pane_pid: u32) -> bool {
    table.all.values().any(|p| p.group == pane_pid && p.pid != pane_pid)
}

/// The process in front of the terminal of a pane: the leader of that group, or its oldest one.
pub fn in_front(table: &Table, pane_pid: u32) -> Option<&Proc> {
    let group = u32::try_from(table.get(pane_pid)?.front).ok()?;
    table.get(group).or_else(|| table.all.values().filter(|p| p.group == group).min_by_key(|p| p.started))
}

/// Is this process a shell?
pub fn is_shell(p: &Proc) -> bool {
    let program = p.args.first().map_or(p.name.as_str(), String::as_str);
    SHELLS.contains(&program.rsplit('/').next().unwrap_or(program).trim_start_matches('-'))
}

/// One variable of the environment with which a process started.
pub fn variable(pid: u32, name: &str) -> Option<String> {
    let all = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    let value = all.split(|b| *b == 0).find_map(|v| v.strip_prefix(name.as_bytes())?.strip_prefix(b"="))?;
    Some(String::from_utf8_lossy(value).into_owned())
}

/// MiB of memory that programs can still get.
pub fn memory_free() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    line.trim().trim_end_matches("kB").trim().parse::<u64>().ok().map(|k| k / 1024)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn table(args: &[&str]) -> Table {
        let mut t = Table::default();
        let p = |pid, args: &[&str]| Proc { pid, front: 2, args: args.iter().map(|a| a.to_string()).collect(), ..Proc::default() };
        t.all.insert(1, p(1, &["-bash"]));
        t.all.insert(2, p(2, args));
        t
    }

    #[test]
    fn a_shell_waits_only_when_it_runs_nothing() {
        for good in [&["-bash"][..], &["/usr/bin/zsh", "-i"], &["bash", "--rcfile", "x", "-i"], &["fish"]] {
            assert!(shell_waits(&table(good), 1).is_ok(), "{good:?}");
        }
        for bad in [&["vim"][..], &["bash", "build.sh"], &["sh", "-c", "sleep 9"], &["tmux", "new"], &["bash", "-e", "x.sh"]] {
            assert!(shell_waits(&table(bad), 1).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_name_of_a_script() {
        let p = |a: &[&str]| Proc { args: a.iter().map(|a| a.to_string()).collect(), ..Proc::default() };
        assert_eq!(p(&["/bin/bash", "/x/coor", "wrap"]).program().0, "coor");
        assert_eq!(p(&["/x/claude", "-n", "a"]).program().0, "claude");
        assert_eq!(p(&["bash", "-c", "claude"]).program().0, "bash");
        assert_eq!(p(&["node", "/x/codex", "resume"]).program().1, ["resume"]);
    }

    #[test]
    fn this_process() {
        let t = Table::read();
        let me = t.get(std::process::id()).unwrap();
        assert!(alive(me.pid, me.started) && !alive(me.pid, me.started + 1));
        assert!(t.line_up(me.pid).contains(&me.parent));
        assert!(t.below(me.parent).iter().any(|p| p.pid == me.pid));
        assert!(memory_free().is_some());
    }
}
