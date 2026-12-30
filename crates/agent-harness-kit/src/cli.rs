//! The command line, in the shape of the agent CLI contract
//! (`urzuahq/agent-cli-kit`, version 1.3): a command that cannot run prints one
//! `not-run` report on stdout and exits 2, and `describe` declares every input.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use serde_json::{json, Value};

use crate::harness::hook;

const NAME: &str = env!("CARGO_PKG_NAME");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const SHADOW: &str = "--shadow";

const HELP: &str = "\
Usage: agent-harness-kit <command>

  hook claude-code edit [--shadow <file>]  Judge the edit in the hook payload on stdin
  settings claude-code                     Print the hook's entry for the host's settings
  describe                                 Print the commands and their inputs as JSON
  --version                                Print the version
";

pub fn run(args: &[OsString]) -> ExitCode {
    let words: Vec<&str> = args.iter().map(|a| a.to_str().unwrap_or("")).collect();
    match words[..] {
        ["--version"] => print(&format!("{NAME} {VERSION}\n"), 0),
        ["--help"] | ["-h"] => print(HELP, 0),
        ["describe"] => print(&format!("{:#}\n", describe()), 0),
        ["hook", adapter, event] if hook::handles(adapter, event) => {
            ExitCode::from(u8::from(!hook::run()))
        }
        ["hook", adapter, event, SHADOW, _] if hook::handles(adapter, event) => {
            hook::shadow(Path::new(&args[4]));
            ExitCode::SUCCESS
        }
        ["hook", ..] => usage(&format!(
            "hook takes an adapter and an event, then {SHADOW} <file> if wanted; this version has `hook claude-code edit`"
        )),
        ["settings", adapter] if hook::handles(adapter, "edit") => {
            match hook::settings::text() {
                Ok(settings) => print(&settings, 0),
                Err(why) => print(&format!("{}\n", not_run("environment", why)), 2),
            }
        }
        ["settings", ..] => usage("settings takes an adapter; this version has `settings claude-code`"),
        [] => usage("no command was given; `agent-harness-kit describe` lists them"),
        [other, ..] => usage(&format!(
            "'{other}' is not a command; `agent-harness-kit describe` lists them"
        )),
    }
}

fn print(text: &str, code: u8) -> ExitCode {
    use std::io::Write;
    let mut out = std::io::stdout();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::from(code),
        Err(_) => ExitCode::from(2),
    }
}

fn usage(error: &str) -> ExitCode {
    print(&format!("{}\n", not_run("usage", error)), 2)
}

/// The contract's report of a command that could not run.
pub fn not_run(kind: &str, error: &str) -> Value {
    json!({
        "status": "not-run",
        "error": error,
        "error_kinds": [kind],
        "next_action": null,
        "next_action_argv": null,
        "next_action_reason": null,
        "next_action_inputs": [],
        "schema_version": 1,
    })
}

fn describe() -> Value {
    let positional = |name: &str, value: &str, means: &str| {
        json!({
            "name": name, "kind": "positional", "type": "string", "required": true,
            "repeatable": false, "values": [value], "means": means,
        })
    };
    json!({
        "name": NAME,
        "version": VERSION,
        "contract_version": "1.3",
        "system": 0,
        "args": [],
        "env": [
            {"name": hook::LOG_ENV, "means": "A file the hook appends one JSON line to for each edit, naming the route that answered it. Unset: no log."},
            {"name": hook::PROJECT_ENV, "means": "Set by the agent host: the project an edit is judged in."},
            {"name": hook::OVERRIDE_ENV, "means": "Read by urzua's own hook, which takes and records the override. The kit only passes such an edit to it."},
        ],
        "config": [{"path": ".urzua/config.yaml", "format": "yaml"}],
        "log": null,
        "commands": [{
            "name": "hook",
            "profile": "exempt",
            "protocol": "harness-hook",
            "cannot_run": "report",
            "safe": false,
            "scopes": [],
            "metrics": [],
            "args": [
                positional("adapter", "claude-code", "The agent host whose event is on stdin."),
                positional("event", "edit", "The event: an edit about to be made."),
                {
                    "name": SHADOW, "kind": "option", "type": "path", "required": false,
                    "repeatable": false,
                    "means": "Decide nothing: append one JSON line to this file that compares the kit's answer with the answer of `urzua harness hook` for the same edit.",
                },
            ],
            "stdin": {"format": "json", "means": "The hook event the agent host sends, in that host's format."},
        }, {
            "name": "settings",
            "profile": "exempt",
            "protocol": "host-settings",
            "safe": true,
            "scopes": [],
            "metrics": [],
            "args": [positional("adapter", "claude-code", "The agent host whose settings the entry is for.")],
        }],
    })
}
