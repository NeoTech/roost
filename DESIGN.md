# How roost works, and why

## Rules

- One program, one settings file, small state files. No root, no server: `roost tick` is
  one round, and a timer calls it.
- Nothing about one project, folder or machine is in the code.
- Every partner program is optional and looked for at run time.
- Never end a process of the user. Never type where it is not clear who reads.
- When something is not sure, do less, and say so.
- Few dependencies: `serde`, `serde_json` (the session files of claude, `status --json`), `sha2` (the checksum in `self-update`) and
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
   - Something that it needs is away (folder, `needs`, model server): say it once, and wait.
   - Too many starts: give up, or for `always` wait.
   - Else start it.
6. Wait for the prompts of all started sessions together, answer known questions, type the
   wake texts.
7. Look at memory, disk and old builds.

A start is a line that roost types into the pane: `roost run NAME`. That command checks
the session, writes its process number down, and then becomes the agent (`exec`). So there
is no extra process, and the number stays right.

## Environment and secrets

`roost run` builds the environment and gives it to the program with `exec`: `temp`, then `env_file`,
then `env`, the later one wins. What is typed into the pane is only `roost run NAME`. So no value
stands on a command line, in the history of a shell or in the environment of tmux. The environment of a
process can be read only by its user and by root (`/proc/PID/environ`, `ps e`). The type that holds
the values has no `Debug`, and messages about an `env_file` name the line and never its text. The output of a
`needs` command is not shown, because it can hold an address or a key.

`env_file` is refused when its mode is wider than 0600 or when it belongs to somebody else. The mode is read
from the open file, so it cannot be changed in between.

## Waiting is no failure

A model server that is away says nothing about the session. So a round asks before it counts a
start. It writes one event, keeps the time in the mark `waits`, and asks again in each round. A restart
waits too: a session that runs is better than one that cannot start again. The built-in question is
plain HTTP with the standard library; a crate for TLS would be a large dependency for one question. For https there is
`needs`. The key goes along only when the address is that of the agent itself.

## Models

There is no setting that sets the model variables of claude by itself. Their list changes with the
versions of claude, and a list in the code would be wrong one day without a word. With `{model}` the
list stands in the settings, where the user sees it, and a different model is still one line.

## Folders

Only `roost setup` makes a folder, never a round: behind a disk that is not mounted the folder is missing
too, and a big clone does not fit into a round. The clone gets a temporary name, then the `setup` command
runs in it, then it gets its name. So a folder with the right name is complete. What exists is
never changed. The default is a full clone: two agents then share no index, no branch and no lock.

## Which process is a session?

In this order: the process that the last start wrote down (number and start time, so a new
process with the same number does not count); the `coor wrap` with its `home`; its program,
with its folder as the working folder, in a pane of the tmux server.

## State

`~/.local/state/roost`, one file for one fact: `sessions/NAME/` with `off`, `want`, `starts`,
`down`, `pane`, `conversation`, `pid`, `expect`, `waits` and `asked`; and `layout.toml`, `last`, `all-off`,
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

## Kept panes

With `[panes] keep`, the picture of the layout holds all windows of the tmux session and, for each
pane that is no session, its folder and what ran there. One table with a switch and one list, like
`[limits]`: named `[[pane]]` entries would make the user write down folders and places that roost
sees itself, and a second time when a pane moves.

**Which programs.** Only a command line that is exactly in `restart`: the file name of the program
and all its arguments. roost types the entry of the settings, not what it read from the process. Of
every other program only the name that the kernel keeps (at most 15 characters) is written down,
because a command line can hold a password. Variables are not read at all. `layout.toml` has mode
0600.

**Once.** The picture names its tmux server: the process number and the time when it started
(`#{pid}:#{start_time}`, the second by the clock), so a server after a restart of the computer has
another name. While it names the
server that runs, a round only writes down. When it names another one, and the tmux session is not
there, its panes are made, and then the picture takes the name of the new server. Until then nothing
writes over it. A tmux session that is there already is only just made when, beside running sessions,
it has at most one pane, a shell that waits with no process below it. People type `tmux` after a
restart before the first round; then the panes are made in new windows, and that shell is not touched.
A session with more was made by somebody else: the picture goes into `layout.before.toml`, and
nothing is added.

**Shutdown.** Programs end one after the other while tmux still runs. So the picture is not written
when `systemctl is-system-running` says `stopping`. It is asked after the look at tmux, so that no
stop can begin in between. The system manager is asked, not that of the user: it is the first to know.

**No pane twice.** The command that makes a pane also sets `ROOST_PANE` in it: the old server, the
window and the place. So there is no pane without its mark, also when roost is stopped right after,
and the next round makes only what is missing. A pane of a session that runs counts too. A note on
the pane (`@roost-typed`) says that its line is typed. After three rounds that failed, roost says
so, puts the picture aside and goes on. The lock of the round keeps two rounds apart.

**Sessions and panes in one window.** The panes of the sessions are made with the others, as empty
shells in their folders, and written down as theirs; the round then starts each session in its pane.
So the layout is set once, for all of them. In normal running, a window that is made again for a
session gets no empty panes.

## Tests

`tests/lab` makes a laboratory: an own home folder, an own tmux server in an own socket
folder, and stand-ins for claude, coor, cargo and systemd. The search path holds nothing else, so
a test cannot reach the real ones. At the end, also after a failure, it ends every process
that carries its mark.

## Another system

Everything that is special for Linux is in `src/procs.rs`, except the systemd parts in
`src/setup.rs` and the scope in `src/tmux.rs`.
