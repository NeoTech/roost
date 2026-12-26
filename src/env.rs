//! What a session gets in its environment: its folder for temporary files, the variables of its
//! `env_file` and those of `env`. The values of an `env_file` are secret: they go straight into the
//! new process, and never into a message, a log or a command line.

use std::collections::BTreeMap;
use std::fs::{DirBuilder, File};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::Path;

use crate::config::Session;

/// What makes a login at claude.ai impossible: a different server, or a key.
const NO_LOGIN: [&str; 7] = [
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

/// The variables of one session. No `Debug`: nobody should print it by mistake.
#[derive(Default)]
pub struct Env {
    pub all: BTreeMap<String, String>,
    /// The names that come from the `env_file`.
    secret: Vec<String>,
}

impl Env {
    /// `env` wins over `env_file`, and both win over `temp`.
    pub fn of(s: &Session) -> Result<Env, String> {
        let mut env = Env::default();
        if let Some(t) = &s.temp {
            let own = (s.tool_name == "claude").then_some("CLAUDE_CODE_TMPDIR");
            for name in ["TMPDIR", "TMP", "TEMP"].into_iter().chain(own) {
                env.all.insert(name.into(), t.to_string_lossy().into_owned());
            }
        }
        if let Some(path) = &s.env_file {
            let file = read_file(path).map_err(|e| format!("its env_file {}: {e}", path.display()))?;
            env.secret = file.keys().filter(|k| !s.env.contains_key(*k)).cloned().collect();
            env.all.extend(file);
        }
        env.all.extend(s.env.clone());
        env.all.insert("ROOST_SESSION".into(), s.name.clone());
        if let (Some(home), false) = (&s.home, s.wrap) {
            // Its own start script calls coor; this tells it the login.
            env.all.insert("COOR_HOME".into(), home.to_string_lossy().into_owned());
        }
        Ok(env)
    }

    /// A value that is there and not empty.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.all.get(name).map(String::as_str).filter(|v| !v.is_empty())
    }

    /// For the eyes of the user: one line for each variable, without secrets.
    pub fn lines(&self) -> Vec<String> {
        let odd = |name: &str| ["KEY", "TOKEN", "SECRET", "PASS"].iter().any(|w| name.to_uppercase().contains(w));
        // `…_TOKENS` is a number of them, not a secret.
        let hidden = |name: &str| odd(name) && !name.ends_with("_TOKENS");
        let line = |(name, value): (&String, &String)| {
            if self.secret.contains(name) {
                format!("{name} (from the env_file)")
            } else if hidden(name) {
                format!("{name} (not shown)")
            } else {
                format!("{name}={value}")
            }
        };
        self.all.iter().map(line).collect()
    }
}

/// The user of this process.
fn me() -> Result<u32, String> {
    std::fs::metadata("/proc/self").map(|m| m.uid()).map_err(|e| format!("cannot read /proc: {e}"))
}

fn read_file(path: &Path) -> Result<BTreeMap<String, String>, String> {
    let bad = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => "it does not exist".to_string(),
        std::io::ErrorKind::InvalidData => "it is not text".to_string(),
        _ => format!("cannot read it: {e}"),
    };
    // Before it is opened: a pipe would wait for ever.
    if !std::fs::metadata(path).map_err(bad)?.is_file() {
        return Err("it is not a file".into());
    }
    let mut file = File::open(path).map_err(bad)?;
    let about = file.metadata().map_err(bad)?;
    if about.uid() != me()? {
        return Err("it belongs to a different user; I do not read it".into());
    }
    if about.mode() & 0o077 != 0 {
        return Err(format!("others can use it; I do not read it. Type: chmod 600 {}", crate::util::quote(&path.to_string_lossy())));
    }
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(bad)?;
    parse(&text)
}

/// Lines `NAME=value`. A fault names the line, never its text.
fn parse(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut all = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let pair = line.strip_prefix("export ").unwrap_or(line).split_once('=');
        let good = |n: &str| {
            !n.is_empty() && !n.starts_with(|c: char| c.is_ascii_digit()) && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        let Some((name, value)) = pair.map(|(n, v)| (n.trim(), v.trim())).filter(|(n, v)| good(n) && !v.contains('\0')) else {
            return Err(format!("line {} is not NAME=value", i + 1));
        };
        let inner = |q: char| value.strip_prefix(q).and_then(|v| v.strip_suffix(q));
        all.insert(name.to_string(), inner('"').or_else(|| inner('\'')).unwrap_or(value).to_string());
    }
    Ok(all)
}

/// Can this be the folder for temporary files? It does not have to be there yet.
pub fn temp_can_be(path: &Path) -> Result<(), String> {
    match std::fs::metadata(path) {
        Ok(m) if !m.is_dir() => Err(format!("its temp {} is not a folder", path.display())),
        Ok(m) if m.uid() != me()? => Err(format!("its temp {} belongs to a different user", path.display())),
        _ => Ok(()),
    }
}

/// Can others look into the folder? Only for a hint: roost does not change a folder that exists.
pub fn others_see(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.mode() & 0o077 != 0)
}

pub fn make_temp(path: &Path) -> Result<(), String> {
    DirBuilder::new().recursive(true).mode(0o700).create(path).map_err(|e| format!("cannot make {}: {e}", path.display()))?;
    temp_can_be(path)
}

/// Why this session cannot have remote control. None: it can.
pub fn no_remote_control(s: &Session, env: &Env) -> Option<&'static str> {
    if s.tool_name != "claude" {
        return Some("only claude has it");
    }
    let set = |n: &&str| env.get(n).is_some() || (!env.all.contains_key(*n) && std::env::var_os(n).is_some_and(|v| !v.is_empty()));
    (s.server.is_some() || NO_LOGIN.iter().any(set)).then_some("it needs a login at claude.ai, not a key or a different server")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_an_env_file() {
        let all = parse("# note\n\nA=1\nexport B=\"x y=z\"\n C = 'q' \nD=\nE=\"half\n").unwrap();
        let all: Vec<_> = all.iter().map(|(k, v)| format!("{k}={v}")).collect();
        assert_eq!(all, ["A=1", "B=x y=z", "C=q", "D=", "E=\"half"]);
        for bad in ["A=1\nhunter2", "A=1\n9x=hunter2", "A=1\na b=hunter2"] {
            assert_eq!(parse(bad).unwrap_err(), "line 2 is not NAME=value");
        }
    }
}
