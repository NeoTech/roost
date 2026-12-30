# Changelog

## 0.4.1

The first release with what stands under 0.4.0: that one was never built, because a test had a path
for the tmux socket that was one byte too long on the release machine.

## 0.4.0

- `[panes]`: with `keep = true`, the windows and panes that are no agents come back too after the
  tmux server is gone, once, with their folders. `restart` names the command lines that are started
  again. Off by default; older settings and state files work as before. A tmux session with one
  waiting shell, made before the first round, gets the windows beside it.
- The picture of the windows is not written while systemd says that the computer is stopping.
- `layout.toml` can be read by its owner only.
- A viewer is no build any more: a build program with `top`, `status`, `--status`, `--help` or
  `--version` as its first argument is not counted, neither for "busy" nor for `old_build`.

## 0.3.0

- Programs to download for Linux (x86-64 and ARM), and `roost self-update`, which installs the newest
  one. `--check` only looks for it.

## 0.2.0

Settings of 0.1 stay valid and mean the same, with one exception: the words in braces below are now
replaced in more fields than `wake`.

- `[profile.NAME]`: a kind of agent, for many sessions; `extends` builds one on another.
- `{name}`, `{n}`, `{dir}`, `{dir_name}` and `{model}` in the settings of a session.
- `temp`: an own folder for temporary files of each session, with mode 0700.
- `env_file`: variables from a file that only you can read. They appear in no message.
- `needs` and `server`: a session waits for something, for example its model server. That is no
  failed start.
- `remote_control` for claude with a login at claude.ai.
- `repo`, `branch`, `checkout`, `setup` and the command `roost setup`: makes the working folders.
- `roost run NAME` stands in the help, has `--dry-run`, and turns the load check off as a round does.
- `roost doctor` checks all this. [examples/kinds.toml](examples/kinds.toml) shows it.

## 0.1.0

The first version, for Linux.

- Starts sessions that are gone, in their pane and with their conversation; `always`, a limit
  for starts, a wake text, answers to known questions.
- Restart on request, when the session is not busy.
- Windows, order and layout come back after the tmux server is gone.
- Commands: `init`, `up`, `status`, `restart`, `off`, `on`, `save`, `tick`, `watch`, `install`,
  `uninstall`, `doctor`.
- Works with claude, codex (not tested with the real program), coor, buildq and systemd; needs
  only tmux.
