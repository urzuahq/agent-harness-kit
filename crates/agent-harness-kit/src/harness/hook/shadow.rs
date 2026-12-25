//! `--shadow <file>`: the kit's answer beside urzua's own for the same edit,
//! one line in a file, and nothing on stdout, so urzua's installed hook stays
//! the one that decides.
//!
//! The kit's side is this program's real hook, started as a process, so a kit
//! that crashes or hangs is seen and logged as a failure of the kit. Each side
//! has the hook's whole time to itself.
//!
//! Both answers are taken without a trace. urzua's hook claims a call by its
//! `tool_use_id`, and a claim of the shadow's would make the real hook wait for
//! it; it stores or uses up an in-session approval by `session_id`. Both ids are
//! taken out of the payload first. An override is written to the override log
//! and a configured path judge is someone else's command, so an edit with either
//! is not compared. What is left is urzua's scope index in the git directory, a
//! cache keyed by content that both of urzua's commands keep by themselves.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::claude_code::{anonymous, decision};
use super::urzua::{self, Fail, Urzua};
use super::{answers, guarded, log, overridden, Hook, LOG_ENV};

/// What the kit's process may take beyond the hook's time to start, print its
/// refusal and end.
const GRACE: Duration = Duration::from_secs(5);

pub fn compare(file: &Path, payload: &[u8]) {
    let payload = anonymous(payload);
    let hook = guarded(|| Hook::new(&payload));
    if hook.as_ref().is_some_and(Hook::writes_nothing) {
        return;
    }
    let skipped = if overridden() {
        Some("an override is set")
    } else if hook.as_ref().is_some_and(Hook::path_judge) {
        Some("a protected-paths judge is configured")
    } else if urzua::on_path("urzua").is_none() {
        Some("urzua is not on PATH")
    } else {
        None
    };
    let mut line = json!({
        "tool": hook.as_ref().and_then(Hook::tool),
        "path": hook.as_ref().and_then(Hook::path).map(log::path_hash),
    });
    if let Some(why) = skipped {
        line["skipped"] = json!(why);
        return log::append(file, "not compared", line);
    }
    let budget = hook.map_or(Duration::from_secs(super::TIMEOUT), |h| h.budget);
    let started = Instant::now();
    let kit = kit(file, &payload, started + budget + GRACE);
    line["kit"] = match &kit {
        Ok(k) => json!({
            "route": k.log["route"], "decision": decision(&k.stdout),
            "verdict": k.log["verdict"], "ms": millis(started),
        }),
        Err(why) => json!({"failed": why, "ms": millis(started)}),
    };
    line["record"] = kit
        .as_ref()
        .map_or(Value::Null, |k| k.log["record"].clone());
    let started = Instant::now();
    let own = own(&payload, started + budget);
    line["urzua"] = match &own {
        Some(out) => json!({"decision": decision(out), "ms": millis(started)}),
        None => json!({"failed": "urzua's own hook gave no answer", "ms": millis(started)}),
    };
    let message = match (&kit, &own) {
        (Ok(kit), Some(own)) => {
            let (ours, theirs) = (decision(&kit.stdout), decision(own));
            let same_output = kit.stdout == *own;
            line["same_output"] = json!(same_output);
            line["equal"] = json!(ours == theirs && (same_output || ours == "refuse"));
            "compared"
        }
        (Err(_), _) => {
            line["equal"] = json!(false);
            "the kit failed"
        }
        (Ok(_), None) => {
            line["equal"] = Value::Null;
            "not compared"
        }
    };
    log::append(file, message, line);
}

/// One run of the kit's real hook, and the line it logged.
struct Kit {
    stdout: Vec<u8>,
    log: Value,
}

/// The kit's hook on `payload`, or how it failed. Its log goes to a file beside
/// the shadow's, which is removed again.
fn kit(file: &Path, payload: &[u8], deadline: Instant) -> Result<Kit, String> {
    let mut beside: OsString = file.as_os_str().to_owned();
    beside.push(format!(".{}", std::process::id()));
    let beside = PathBuf::from(beside);
    let exe = std::env::current_exe().map_err(|_| "the kit could not be started")?;
    let ran = urzua::run(
        Command::new(exe)
            .args(["hook", super::claude_code::NAME, "edit"])
            .env(LOG_ENV, &beside),
        payload,
        deadline,
    );
    let log = super::file::read(&beside).unwrap_or_default();
    let _ = std::fs::remove_file(&beside);
    let out = ran.map_err(|fail| match fail {
        Fail::TimedOut => "the kit did not end in time",
        Fail::Killed => "the kit was killed",
        Fail::DidNotStart(_) => "the kit could not be started",
    })?;
    let log: Value = serde_json::from_str(&log).unwrap_or_default();
    if log["failed"] == true {
        return Err(log["why"].as_str().unwrap_or("the kit failed").to_string());
    }
    if out.code != 0 || !answers(&out.stdout) || log["route"].is_null() {
        return Err("the kit gave no answer".to_string());
    }
    Ok(Kit {
        stdout: out.stdout,
        log,
    })
}

fn own(payload: &[u8], deadline: Instant) -> Option<Vec<u8>> {
    let urzua = Urzua {
        path: urzua::on_path("urzua")?,
        deadline,
    };
    let out = urzua.own_hook(payload).ok()?;
    (out.code == 0 && answers(&out.stdout)).then_some(out.stdout)
}

fn millis(since: Instant) -> Value {
    json!((since.elapsed().as_secs_f64() * 10_000.0).round() / 10.0)
}
