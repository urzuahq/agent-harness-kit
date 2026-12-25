//! `--shadow <file>`: the kit's answer beside urzua's own for the same edit,
//! one line in a file, and nothing on stdout, so urzua's installed hook stays
//! the one that decides.
//!
//! Both answers are taken without a trace. urzua's hook claims a call by its
//! `tool_use_id`, and a claim of the shadow's would make the real hook wait for
//! it; it stores or uses up an in-session approval by `session_id`. Both ids are
//! taken out of the payload first. An override is written to the override log
//! and a configured path judge is someone else's command, so an edit with either
//! is not compared. What is left is urzua's scope index in the git directory, a
//! cache keyed by content that both of urzua's commands keep by themselves.

use std::path::Path;
use std::time::Instant;

use serde_json::{json, Value};

use super::claude_code::{anonymous, decision};
use super::log;
use super::urzua::{Fail, Urzua};
use super::{overridden, Hook};

pub fn compare(file: &Path, payload: &[u8]) {
    let payload = anonymous(payload);
    let hook = Hook::new(&payload);
    if hook.writes_nothing() {
        return;
    }
    let skipped = if overridden() {
        Some("an override is set")
    } else if hook.path_judge() {
        Some("a protected-paths judge is configured")
    } else {
        None
    };
    let mut line = json!({"tool": hook.tool(), "path": hook.path().map(log::path_hash)});
    if let Some(why) = skipped {
        line["skipped"] = json!(why);
        return log::append(file, "not compared", line);
    }
    let started = Instant::now();
    let kit = hook.answer(&payload);
    line["record"] = json!(kit.record);
    line["kit"] = json!({
        "route": kit.route, "decision": decision(&kit.stdout), "verdict": kit.verdict,
        "ms": millis(started),
    });
    let started = Instant::now();
    let own = super::urzua::on_path().map(|path| {
        Urzua {
            path,
            deadline: hook.deadline(),
        }
        .own_hook(&payload)
    });
    let ms = millis(started);
    let Some(Ok(own)) = own.filter(|o| o.as_ref().is_ok_and(|o| o.code == 0)) else {
        line["skipped"] = json!("urzua's own hook did not answer");
        return log::append(file, "not compared", line);
    };
    let (ours, theirs) = (decision(&kit.stdout), decision(&own.stdout));
    let same_output = kit.stdout == own.stdout;
    line["urzua"] = json!({"decision": theirs, "ms": ms});
    line["same_output"] = json!(same_output);
    line["equal"] = json!(ours == theirs && (same_output || ours == "refuse"));
    log::append(file, "compared", line);
}

fn millis(since: Instant) -> Value {
    json!((since.elapsed().as_secs_f64() * 10_000.0).round() / 10.0)
}

impl std::fmt::Debug for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("urzua gave no answer")
    }
}
