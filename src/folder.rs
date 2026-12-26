//! The working folder of a session: `roost setup` makes it from its `repo`. Only this command
//! does it, never a round: a disk that is not mounted must not lead to a new clone. A folder that
//! exists is never changed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::config::{Checkout, Repo, Session};
use crate::coor;
use crate::state::State;
use crate::util::{quote, run, say};

/// For questions to git that need no network.
const SHORT: Duration = Duration::from_secs(20);

fn git() -> Command {
    let mut c = Command::new("git");
    // From a hook of git, these would name a different repository.
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_PREFIX"] {
        c.env_remove(name);
    }
    c
}

/// Something is there, also a link that leads nowhere.
fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// Runs a program in the terminal of the user: git may ask for a login, and shows what it does.
fn visible(c: &mut Command, what: &str) -> Result<(), String> {
    match c.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{what} failed ({s})")),
        Err(e) => Err(format!("{what} failed: {e}")),
    }
}

/// Makes the working folder if it is not there.
pub fn setup(s: &Session, state: &State, home: &Path) -> Result<(), String> {
    let place = s.dir.display();
    if exists(&s.dir) {
        if !s.dir.is_dir() {
            return Err(format!("{place} is there, but it is not a folder. I did not change it"));
        }
        say(&format!("{}: {place} is there already; nothing changed", s.name));
        login_hint(s);
        return Ok(());
    }
    let Some(repo) = &s.repo else {
        return Err(format!("it has no `repo`; make the folder {place} by hand"));
    };
    let mut new = s.dir.as_os_str().to_owned();
    new.push(".roost-new");
    let new = PathBuf::from(new);
    if state.dry {
        let how = if repo.checkout == Checkout::Worktree { "a worktree" } else { "a clone" };
        let then = repo.setup.as_ref().map(|c| format!(", then run: {c}")).unwrap_or_default();
        say(&format!("{}: would make {place} as {how} of {}{then}", s.name, repo.from));
        return Ok(());
    }
    // Two of them at the same time: the second one waits, and then sees the folder.
    let Some(_lock) = state.lock_file("setup.lock", Duration::from_secs(5))? else {
        return Err("a different `roost setup` is at work".into());
    };
    if exists(&new) {
        return Err(format!("{} is there, from a setup that was broken off. Look into it, remove it, and try again", new.display()));
    }
    let parent = s.dir.parent().unwrap_or(Path::new("/"));
    if !parent.is_dir() {
        // Outside of the home folder this can be a disk that is not mounted.
        if !parent.starts_with(home) {
            return Err(format!("there is no folder {}. Is its disk mounted? If yes, make the folder by hand", parent.display()));
        }
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot make {}: {e}", parent.display()))?;
    }
    let done = make(s, repo, &new).and_then(|()| {
        if exists(&s.dir) {
            return Err(format!("{place} came from somewhere else in the meantime; I did not change it"));
        }
        if repo.checkout == Checkout::Worktree {
            let mut c = git();
            c.arg("-C").arg(&repo.from).args(["worktree", "move"]).args([&new, &s.dir]);
            return visible(&mut c, "git worktree move");
        }
        std::fs::rename(&new, &s.dir).map_err(|e| format!("cannot rename {}: {e}", new.display()))
    });
    if let Err(e) = done {
        remove(repo, &new);
        return Err(e);
    }
    state.log(&format!("made the folder of {}: {place}, from {}", s.name, repo.from));
    login_hint(s);
    Ok(())
}

/// The folder under its temporary name, complete.
fn make(s: &Session, repo: &Repo, new: &Path) -> Result<(), String> {
    say(&format!("{}: {} from {}", s.name, s.dir.display(), repo.from));
    let mut c = git();
    match repo.checkout {
        Checkout::Clone => {
            c.arg("clone");
            if let Some(b) = &repo.branch {
                c.args(["--branch", b]);
            }
            visible(c.arg("--").arg(&repo.from).arg(new), "git clone")?;
        }
        Checkout::Worktree => {
            c.arg("-C").arg(&repo.from).args(["worktree", "add"]);
            let own = format!("refs/heads/{}", s.name);
            let there = run(git().arg("-C").arg(&repo.from).args(["rev-parse", "--verify", "--quiet", &own]), SHORT)?.ok();
            // Its own branch has the name of the session. After a loss of the folder it is still there.
            if there {
                c.arg(new).arg(&s.name);
            } else {
                c.args(["-b", &s.name]).arg(new).args(&repo.branch);
            }
            visible(&mut c, "git worktree add")?;
        }
    }
    let Some(command) = &repo.setup else { return Ok(()) };
    let mut c = Command::new("sh");
    c.arg("-c").arg(command).current_dir(new).env("ROOST_SESSION", &s.name).env("ROOST_DIR", &s.dir);
    visible(&mut c, "its `setup` command")
}

/// Takes away what this very call has made.
fn remove(repo: &Repo, new: &Path) {
    if !exists(new) {
        return;
    }
    if repo.checkout == Checkout::Worktree {
        let _ = run(git().arg("-C").arg(&repo.from).args(["worktree", "remove", "--force"]).arg(new), SHORT);
    } else if let Err(e) = std::fs::remove_dir_all(new) {
        say(&format!("cannot remove {}: {e}", new.display()));
    }
}

fn login_hint(s: &Session) {
    if let Some(home) = s.home.as_ref().filter(|h| !coor::has_login(h)) {
        say(&format!("{}: it still needs a login of coor in {}; that is yours to make", s.name, quote(&home.to_string_lossy())));
    }
}

/// Host and path of a repository, so that its ssh and its https address are the same.
fn place_of(url: &str) -> String {
    let short = |t: &str| t.trim_end_matches('/').trim_end_matches(".git").trim_end_matches('/').to_lowercase();
    if let Some(p) = url.strip_prefix("file://").or(Some(url)).filter(|p| p.starts_with('/')) {
        return short(&Path::new(p).canonicalize().unwrap_or(p.into()).to_string_lossy());
    }
    let (rest, scp) = url.split_once("://").map_or((url, true), |(_, r)| (r, false));
    let (host, path) = rest.split_once(if scp { ':' } else { '/' }).unwrap_or((rest, ""));
    let host = host.rsplit('@').next().unwrap_or(host);
    short(&format!("{host}/{}", path.trim_start_matches('/')))
}

/// Does the folder come from this repository: is it one of its remotes, or is it its worktree?
pub fn comes_from(dir: &Path, repo: &Repo) -> bool {
    let ask = |dir: &Path, args: &[&str]| {
        let d = run(git().arg("-C").arg(dir).args(args), SHORT).ok().filter(|d| d.ok())?;
        Some(d.out.trim().to_string())
    };
    let wanted = place_of(&repo.from);
    let remotes = ask(dir, &["config", "--get-regexp", r"^remote\..*\.url$"]).unwrap_or_default();
    if remotes.lines().filter_map(|l| l.split_once(' ')).any(|(_, url)| place_of(url) == wanted) {
        return true;
    }
    let common = |dir: &Path| {
        let there = dir.join(ask(dir, &["rev-parse", "--git-common-dir"])?);
        there.canonicalize().ok()
    };
    repo.from.starts_with('/') && common(dir).is_some_and(|c| common(Path::new(&repo.from)) == Some(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_repository_has_many_addresses() {
        for u in ["https://git.example/a/B.git", "git@git.example:a/b", "ssh://git@git.example/a/b.git/", "https://x@git.example/a/b/"] {
            assert_eq!(place_of(u), "git.example/a/b", "{u}");
        }
        assert_eq!(place_of("file:///no/such.git"), place_of("/no/such/"));
        assert_ne!(place_of("https://git.example/a/c"), "git.example/a/b");
    }
}
