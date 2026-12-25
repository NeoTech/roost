# Contributing

Issues and pull requests are welcome.

- Before a larger change, open an issue and say what you need.
- Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test`. The tests need
  tmux. They use their own server and do not touch your sessions.
- A fix for something that went wrong comes with a test that shows it.
- No `unwrap`, `expect` or `panic` outside tests. A fault is a message that says what to do.
- `--dry-run` changes nothing. Write state only through `State`, and check `dry` before you type
  or start anything.
- Think twice before a new dependency.
- Nothing about one project or machine in code, tests or examples.
- Simple English in messages and documents.

For a fault, add the output of `roost doctor`, `roost status` and the last lines of
`~/.local/state/roost/events.log`. Look through them first: they contain your folder names.

What you send is under the licence of this project, Apache 2.0.
