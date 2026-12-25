# roost

Keep your agent sessions alive in their tmux panes.

You run several coding agents (Claude Code, Codex or others) in tmux, each in its
own pane and folder. Then one of them crashes at night, or the machine restarts.
In the morning you look for the right pane, the right folder and the right
conversation, for each of them.

roost does that. Once in a minute it looks which sessions run. It starts a
session that is gone, in the same pane, with the same conversation, and it can type
a line that tells the agent to go on with its work. After a reboot it makes the
tmux windows and panes again as they were.

It is one small program with one settings file. It needs no root and no server. It
runs on **Linux only**.

## Install

You need Linux, tmux and Rust 1.89 or later.

    cargo install --git https://github.com/NeoTech/roost

## Quick start

Start your agents in tmux as always. Then:

    roost init                 writes the settings from what runs now
    roost doctor               shows what is there and what is missing
    roost tick --dry-run       shows what roost would do now; it changes nothing
    roost install              from now on: one round each minute

Read the file that `roost init` writes (`~/.config/roost/config.toml`) before
`roost install`. Look above all at the `command` of each session.

`roost install` makes a systemd timer for your user. If it should also run after a
reboot before you log in: `loginctl enable-linger`. Without systemd, let
`roost watch` run in a terminal, or call `roost tick` each minute with cron.

## What happens

**A session crashes.** The next round sees that it is gone and writes that down. A
later round, after `grace` (45 s), starts it again: same pane, same conversation.
The first wait is there because you may be starting it by hand right now. Then
roost waits for the prompt and types the `wake` text, if there is one.

**A session crashes again and again.** After three starts in one hour, roost stops
and says so. `roost on NAME` begins again. A session with `always = true` gets one
more try each 30 minutes, for ever.

**You close a session** in the normal way, for example with `/exit`. roost leaves
it alone until it runs again or until `roost on NAME`. A session with
`always = true` comes back; use `roost off NAME` for it. roost knows a normal end by
the text that the agent leaves on the screen. If you close the pane too before the
next round, roost cannot see it, and the session comes back.

**The machine restarts, or tmux ends.** roost starts tmux, makes the windows with
their names, order and layout, and starts each session with its last conversation.
If a layout does not fit any more, the panes stand in a grid. Work that the agent
did in the background is gone; the `wake` text can remind it.

**An agent asks something when it starts.** roost answers only the questions that
it knows from the settings. For claude it knows one itself: how to resume a long
conversation (it takes the first answer, a summary). It reports every other
question and does not touch it.

**You want a restart**, for example after an update of the agent: `roost restart
NAME`. A round does it when the session is not busy. A session is busy while a
build runs below it or in its folder, or when its `busy` command says so. An agent
can ask for its own restart in this way.

roost never ends a process, except its own helper commands when they give no
answer. For a restart it types the exit command of the agent, and if the agent does
not end, roost reports that and leaves it. It types a start command only into a pane
where a shell waits.

## Commands

| Command | What it does |
|---|---|
| `roost init [--print]` | writes the settings from the sessions that run in tmux now; never over a file that exists. `--print` only shows them |
| `roost up [NAME...]` | starts the sessions that do not run, now, without the limits. Without a name: all that are not off |
| `roost status [--json]` | what runs, in which pane, what is off, what waits, the last events |
| `roost restart NAME...` | asks for a restart with the same conversation; one of the next rounds does it |
| `roost off NAME...` or `all` | leaves it alone; it does not end the session |
| `roost on NAME...` or `all` | looks after it again, and forgets the counted starts |
| `roost save` | writes down conversations, panes and windows; each round does it too |
| `roost tick [--dry-run]` | one round |
| `roost watch [--every 60s] [--dry-run]` | one round after the other, until Ctrl-C |
| `roost install [--dry-run]` | the systemd user timer: one round each minute |
| `roost uninstall [--dry-run]` | removes the timer; the sessions run on |
| `roost doctor` | what is there and what is missing; exit code 1 if a session could not start |

`--dry-run` also works with `up`. It changes nothing: no file, no key, no message. It
does run your `busy` and `pause_while` commands, so these must only look.
`--config FILE` and `--state FOLDER` name other places than
`~/.config/roost/config.toml` and `~/.local/state/roost`.

The events are in `~/.local/state/roost/events.log`.

## Settings

[examples/config.toml](examples/config.toml) is a full example. roost reads the
file in each round. A fault stops the round, and the message names the line.

    [[session]]
    name = "builder"
    dir = "~/src/project"
    command = "claude -n builder"
    wake = "You were started again. Read PLAN.md and go on."

### Each `[[session]]`

| Name | Default | Meaning |
|---|---|---|
| `name` | needed | letters, digits, `-`, `_`, `.` |
| `dir` | needed | the working folder; `~/` is your home folder |
| `command` | needed | the start command, without the arguments for a conversation. It is no shell line: quotes work, variables and pipes do not |
| `kind` | `"agent"` | `"program"` for something without conversations, such as a monitor. It comes back always |
| `tool` | from `command`, else `"claude"` | which agent it is: `claude`, `codex`, or one that you describe |
| `resume` | from the tool | arguments for a known conversation; `{id}` is its number |
| `resume_last` | from the tool | arguments for the newest conversation of the folder. Empty text for both: the command does it itself |
| `window` | `"agents"` | the tmux window when roost makes its pane for the first time |
| `position` | order of the file | its place there. Later, the saved layout counts |
| `always` | `false` | comes back also after a normal exit, and never gives up |
| `wake` | none | one line, typed when the prompt is there. `{since}` is the time when it was seen gone, `{name}` its name |
| `busy` | none | a shell command in `dir`; exit code 0 means: no restart now. If it does not work, there is no restart |
| `env` | none | variables, for example `env = { TMPDIR = "~/tmp" }`. A missing `TMPDIR` folder is made |
| `home` | none | the settings folder of coor for this session (see below) |
| `wrap` | `true` | with `home`: roost puts `coor wrap` before the command. `false`: the command does it itself |
| `load_check` | `true` | with `home`: `false` turns the load check of coor off during a start |

Two sessions with the same `dir` and the same agent need a `home` each, or roost has
to start them. If you start them by hand, it can tell them apart only by their panes.

### For all sessions

These stand at the top of the file, before the first `[`.

| Name | Default | Meaning |
|---|---|---|
| `grace` | `"45s"` | how long a session must be gone before a start |
| `starts_per_hour` | `3` | then roost gives up |
| `retry` | `"30m"` | for `always`: the time between tries after that |
| `restart_delay` | `"30s"` | time between `roost restart` and the restart |
| `start_wait` | `"90s"` | how long it waits for the prompt, or for the end of a session |
| `type_pause` | `"2s"` | pauses while it types |
| `tmux_session` | `"main"` | the tmux session in which it makes windows |
| `tmux_socket` | none | a name (`tmux -L`) or a path (`tmux -S`) of another server |
| `screen` | `"200x50"` | size of a new tmux session |
| `order` | order of the file | names of the sessions that start first |
| `notify` | none | a shell command for each event; the text is in `$ROOST_TEXT` |
| `pause_while` | none | a shell command; while its exit code is 0, rounds do nothing |

### `[limits]`

roost only reports these, at most once in an hour.

| Name | Default | Meaning |
|---|---|---|
| `min_memory` | none | less available memory than this, for example `"2G"` |
| `min_disk` | none | less free disk for your home folder than this |
| `old_build` | none | a build that runs for longer than this |
| `build_programs` | `cargo`, `rustc`, `make`, `ninja`, `buildq` | what a build is, here and for "busy" |

### `[tool.NAME]`

Describes another agent, or changes what roost knows about `claude` or `codex`. Only
what you name changes. In the texts, upper and lower case make no difference.

    [tool.claude]
    ready = ["? for shortcuts"]            # one of these on the screen: the prompt is there

    [[tool.claude.answer]]                 # a question that you want answered
    text = "Yes, I trust this folder"
    keys = ["Down", "Enter"]               # keys with their tmux names; look what is chosen first

Also: `question` (texts that show that it asks something), `exit` (typed to end it;
without it Ctrl-C), `leave` (questions at the end that Enter answers), `goodbye`
(texts of a normal end), `resume`, `resume_last`.

A tool without `ready` counts as started when its process is there.

## Other programs

roost uses these if they are there, and works without them. `roost doctor` shows
which it finds.

- **systemd** runs the rounds, and gives a new tmux server a scope of its own.
- **coor**, a broker for messages between agents: with `home`, roost starts the
  session as `coor wrap --home HOME --tool TOOL -- COMMAND`. A session with a
  `home` does not start when coor is missing, because it would then run without the
  rules that you set there. roost looks only whether a login file exists; it
  never reads it.
- **buildq**, a queue for builds: a waiting build counts as busy too.

## What it cannot do

- Linux only. It reads `/proc`.
- It does not see an agent that hangs. A session whose process runs is fine for roost.
- It knows agents by texts on their screens. A new version of an agent can change
  these texts. Then roost says "Its prompt does not show", or it takes a
  normal exit for a crash. Put the new texts into `[tool.NAME]`.
- codex is not tested with the real program, only the rules for it are there. Its
  conversation number comes from its open files. If roost finds none, it uses
  `resume --last`.
- Other agents than claude and codex have no conversation number, only `resume_last`.
- With several sessions in one `dir`, "the newest conversation" can be that of a
  neighbour. This matters only when no number is saved yet.
- It makes windows in one tmux session. Sessions in other tmux sessions are found
  and restarted in their panes, but their layout is not saved.
- A restart types Escape first, so it interrupts what the agent does at that
  moment. Use `busy` if that matters.
- What an agent did in the background is lost when it ends.

## Tests

    cargo test

They need tmux, take about a minute, and use an own tmux server and stand-in
agents. They do not touch your sessions.

[DESIGN.md](DESIGN.md) explains why it works as it does.

## Licence

Apache 2.0, see [LICENSE](LICENSE).
