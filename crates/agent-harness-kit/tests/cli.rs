//! The command line in the shape of the agent CLI contract, version 1.3.

mod common;

use serde_json::{json, Value};

fn run(args: &[&str]) -> (i32, String) {
    let out = common::kit().args(args).output().unwrap();
    assert!(out.stderr.is_empty(), "{out:?}");
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
    )
}

#[test]
fn the_version_is_one_line() {
    let wanted = format!("agent-harness-kit {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(run(&["--version"]), (0, wanted));
}

#[test]
fn describe_declares_the_hook_and_its_inputs() {
    let (code, out) = run(&["describe"]);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        (code, &v["contract_version"], &v["system"]),
        (0, &json!("1.3"), &json!(0))
    );
    for key in ["args", "env", "config", "commands"] {
        assert!(v[key].is_array(), "{key}: {v}");
    }
    let hook = &v["commands"][0];
    for (key, wanted) in [
        ("name", "hook"),
        ("profile", "exempt"),
        ("protocol", "harness-hook"),
        ("cannot_run", "report"),
    ] {
        assert_eq!(hook[key], wanted, "{hook}");
    }
    let names: Vec<&str> = hook["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["adapter", "event", "--shadow"]);
}

#[test]
fn a_command_line_it_cannot_read_is_a_not_run_report() {
    for args in [
        &[][..],
        &["judge"],
        &["hook"],
        &["hook", "claude-code", "post-command"],
        &["hook", "other", "edit"],
        &["hook", "claude-code", "edit", "--shadow"],
    ] {
        let (code, out) = run(args);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(code, 2, "{args:?}");
        assert_eq!(v["status"], "not-run", "{args:?}: {v}");
        assert_eq!(v["error_kinds"], json!(["usage"]), "{args:?}: {v}");
        assert!(v["error"].is_string(), "{args:?}: {v}");
        assert_eq!(v["next_action_inputs"], json!([]), "{args:?}: {v}");
        for key in ["next_action", "next_action_argv", "next_action_reason"] {
            assert_eq!(v.get(key), Some(&Value::Null), "{args:?}: {key}");
        }
    }
}
