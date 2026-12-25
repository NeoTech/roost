# Changelog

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
