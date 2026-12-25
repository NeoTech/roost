# How roost works, and why

## Rules

- One program, one settings file, small state files. No root, no server: `roost tick` is
  one round, and a timer calls it.
- Nothing about one project, folder or machine is in the code.
- Every partner program is optional and looked for at run time.
- Never end a process of the user. Never type where it is not clear who reads.
- When something is not sure, do less, and say so.
- Few dependencies: `serde`, `serde_json` (the session files of claude, `status --json`) and
  `toml`. tmux is used by its command line. No `unsafe`.

## One round

1. Take the lock. If another round has it, end.
2. Put back what a round that was ended in the middle left (the load check of coor).
3. If the `pause_while` command says so, end.
4. Save: the conversation and the pane of each session that runs, and the windows.
5. For each session, in the order of start:
   - It runs: forget that it was gone. If a restart was asked and it is not busy, restart it.
   - It is off: nothing.
   - It ended in the normal way: turn it off, unless it is `always` or expected to run.
   - It is gone for less than `grace`: write the time down.
   - Too many starts: give up, or for `always` wait.
   - Else start it.
6. Wait for the prompts of all started sessions together, answer known questions, type the
   wake texts.
7. Look at memory, disk and old builds.

A start is a line that roost types into the pane: `roost run NAME`. That command checks
the session, writes its process number down, and then becomes the agent (`exec`). So there
is no extra process, and the number stays right.

## Which process is a session?

In this order: the process that the last start wrote down (number and start time, so a new
process with the same number does not count); the `coor wrap` with its `home`; its program,
with its folder as the working folder, in a pane of the tmux server.

## State

`~/.local/state/roost`, one file for one fact: `sessions/NAME/` with `off`, `want`, `starts`,
`down`, `pane`, `conversation`, `pid` and `expect`; and `layout.toml`, `last`, `all-off`,
`events.log`. So `off`, `on` and `restart` only write a file and never wait for a round. In a
dry run the same code runs, but the facts stay in memory. `roost watch --dry-run` can
therefore run beside another keeper to compare the two.

## Lessons

Each comes from a real failure of an earlier version, and each has a test.

1. The lock of a round must not pass to children. A tmux server that a round started kept it,
   and no later round ran.
2. A new pane shows `tmux` as its program for a moment, and then a shell that still reads its
   start files. Wait for a quiet shell before typing.
3. Write the pane of a session down when it is made. If not, each failed start makes one more.
4. A pane number counts only for the same tmux server. Compare the server's process.
5. Type only into a pane where a shell waits, or into a session that this round started. A
   shell that runs a script does not wait.
6. tmux that a systemd service starts needs a scope of its own, and the service needs
   `KillMode=process`. If not, tmux ends with the round.
7. A normal exit means that the owner closed the session. Leave it alone, except `always`.
8. A load check can hold a start for minutes. The settings say which sessions skip it, and the
   check comes back after the start, also when the round was ended in between.
9. Start a session only when two rounds saw it gone, and do nothing while somebody restarts
   by hand.
10. Agents ask questions at the start. Answer those of the settings, report the others.
11. Never end a build. A restart waits.
12. A goodbye on the screen counts only below the last start line.

Also: a session that roost ended for a restart is expected to run. Its goodbye is not that of
the owner, also when the start after it fails.

## Layout

Each round saves the windows that hold sessions: name, order, size, the layout text of tmux,
and which session is in which pane. Other panes are saved as empty places, so that the layout
fits again; roost makes a shell there. While the pane of a session is missing, the old picture
of its window is kept.

## Tests

`tests/lab` makes a laboratory: an own home folder, an own tmux server in an own socket
folder, and stand-ins for claude, coor, cargo and systemd. The search path holds nothing else, so
a test cannot reach the real ones. At the end, also after a failure, it ends every process
that carries its mark.

## Another system

Everything that is special for Linux is in `src/procs.rs`, except the systemd parts in
`src/setup.rs` and the scope in `src/tmux.rs`.
