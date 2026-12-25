//! coor: the broker and wrapper that a session can use. roost puts `coor wrap` before the
//! command, and can turn the load check of coor off for one start.
//!
//! That check can hold a start for minutes on a busy machine. It is a setting in the file
//! `config.toml` of the session, so roost adds a marked line there and takes exactly that
//! line out again. If roost is ended in between, the next round takes it out.

use std::path::{Path, PathBuf};

use crate::config::Session;
use crate::util::write_whole;

const MARK: &str = "# roost: only during a start";

/// The words before the command of a session.
pub fn wrap(s: &Session, home: &Path) -> Vec<String> {
    let mut words = vec!["coor".to_string(), "wrap".into(), "--home".into(), home.to_string_lossy().into_owned()];
    if !s.tool_name.is_empty() {
        words.extend(["--tool".into(), s.tool_name.clone()]);
    }
    words.push("--".into());
    words
}

/// Is there a login? roost looks only at the size of the file, never into it.
pub fn has_login(home: &Path) -> bool {
    home.join("credentials").metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn without_check(text: &str) -> Option<String> {
    let has = |t: &str| t.parse::<toml::Table>().ok().map(|t| t.get("wrap").and_then(|w| w.get("preflight")).is_some());
    if has(text)? {
        return None; // the owner has decided this already
    }
    let line = format!("preflight = false {MARK}\n");
    let mut new = String::new();
    let mut put = false;
    for l in text.split_inclusive('\n') {
        new.push_str(l);
        if !put && l.trim_start().starts_with("[wrap]") {
            if !l.ends_with('\n') {
                new.push('\n');
            }
            new.push_str(&line);
            put = true;
        }
    }
    if !put {
        if !new.is_empty() && !new.ends_with('\n') {
            new.push('\n');
        }
        new.push_str(&format!("[wrap] {MARK}\n{line}"));
    }
    (has(&new)?).then_some(new)
}

fn with_check(text: &str) -> Option<String> {
    text.contains(MARK).then(|| text.split_inclusive('\n').filter(|l| !l.trim_end().ends_with(MARK)).collect())
}

fn change(home: &Path, by: fn(&str) -> Option<String>) -> Result<(), String> {
    // The real file, if it is a link.
    let Ok(path) = home.join("config.toml").canonicalize() else { return Ok(()) };
    let path: PathBuf = path;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    by(&text).map_or(Ok(()), |new| write_whole(&path, &new))
}

pub fn load_check_off(home: &Path) -> Result<(), String> {
    change(home, without_check)
}

/// Does nothing when the check is not off by roost.
pub fn load_check_back(home: &Path) -> Result<(), String> {
    change(home, with_check)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_the_same_after() {
        for text in ["", "a = 1\n", "a = 1\n[wrap]\nnudge = true\n[x]\nb = 2\n", "[wrap.deny]\nx = 1\n", "# [wrap]\n"] {
            let off = without_check(text).unwrap();
            assert!(off.parse::<toml::Table>().is_ok(), "{off}");
            assert_eq!(with_check(&off).unwrap(), text);
        }
        assert_eq!(with_check(&without_check("a = 1").unwrap()).unwrap(), "a = 1\n");
    }

    #[test]
    fn a_setting_of_the_owner_stays() {
        assert_eq!(without_check("[wrap]\npreflight = true\n"), None);
        assert_eq!(without_check("not toml ["), None);
        assert_eq!(with_check("[wrap]\npreflight = false\n"), None);
    }
}
