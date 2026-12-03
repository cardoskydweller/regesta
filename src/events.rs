//! The JSONL store: reading every line as a typed record, and appending one.
//!
//! Each record is checked against its kind's schema (the fields the writer
//! puts there, with their types and allowed values). A line that is not a
//! JSON object is reported as `file:line` and skipped — the crash-mid-write
//! case. A JSON object that does not match its kind's schema is reported as
//! `file:line` with the field that is wrong, and is still read as data: the
//! tool answers "what was recorded", including what was recorded wrongly.
//! Kinds this version does not know are read silently (a newer ledger).

use serde_json::{Map, Value};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

#[derive(Clone, Copy)]
enum Ty {
    Str,
    Count,
    OneOf(&'static [&'static str]),
    StrList,
    List,
}

const DONE_STATUS: &[&str] = &["done", "concerns", "blocked"];
pub const VERDICTS: &[&str] = &["clean", "fix"];
pub const GATE_RESULTS: &[&str] = &["pass", "fail"];
pub const RESULTS: &[&str] = &["pass", "fail", "skip", "blocked"];

/// (field, type, required) per kind, in the order the writer emits them.
fn schema(kind: &str) -> Option<&'static [(&'static str, Ty, bool)]> {
    use Ty::*;
    Some(match kind {
        "init" => &[("ts", Str, true), ("plan", Str, true)],
        "dispatch" => &[
            ("ts", Str, true),
            ("task", Str, false),
            ("tasks", StrList, false),
            ("model", Str, true),
            ("worktree", Str, true),
            ("base", Str, true),
            ("note", Str, false),
        ],
        // a fix round dispatched to its own worktree or base (`dispatch <task> --round R`, 0.26.0)
        "round" => &[
            ("ts", Str, true),
            ("task", Str, true),
            ("round", Count, true),
            ("model", Str, true),
            ("worktree", Str, true),
            ("base", Str, true),
            ("note", Str, false),
        ],
        "done" => &[
            ("ts", Str, true),
            ("task", Str, true),
            ("commit", Str, true),
            ("status", OneOf(DONE_STATUS), false),
            ("tests", Str, false),
        ],
        "review" => &[
            ("ts", Str, true),
            ("task", Str, true),
            ("verdict", OneOf(VERDICTS), true),
            ("critical", Count, true),
            ("important", Count, true),
            ("minor", Count, true),
            ("note", Str, false),
        ],
        "fix" => &[
            ("ts", Str, true),
            ("task", Str, true),
            ("round", Count, true),
            ("addressed", Count, true),
            ("open", Count, true),
            ("commits", Str, true),
        ],
        "rule" => &[("ts", Str, true), ("text", Str, true), ("why", Str, true), ("cost", Str, true), ("task", Str, false)],
        "defer" => &[("ts", Str, true), ("text", Str, true), ("task", Str, false)],
        "complete" => &[("ts", Str, true), ("task", Str, true), ("commits", Str, true)],
        "protocol" => &[
            ("ts", Str, true),
            ("file", Str, true),
            ("step", Count, true),
            ("result", OneOf(RESULTS), true),
            ("device", Str, true),
            ("build", Str, true),
            ("note", Str, false),
        ],
        "gate" => &[
            ("ts", Str, true),
            ("task", Str, true),
            ("base", Str, true),
            ("head", Str, true),
            ("result", OneOf(GATE_RESULTS), true),
            ("commits", Count, true),
            ("trailers", StrList, true),
            ("checks", List, true),
        ],
        "resolve" => &[("ts", Str, true), ("n", Count, true), ("how", Str, true), ("text", Str, true)],
        "retract" => &[("ts", Str, true), ("target_ts", Str, true), ("target_kind", Str, true)],
        "agent" => &[("ts", Str, true), ("task", Str, true), ("role", Str, true), ("id", Str, true), ("model", Str, false)],
        _ => return None,
    })
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// Every way a record differs from its kind's schema, or empty when it fits.
pub fn check(v: &Value) -> Vec<String> {
    let mut errs = Vec::new();
    let kind = match v.get("kind") {
        Some(Value::String(k)) => k.as_str(),
        Some(other) => return vec![format!("`kind` must be a string, found {}", type_name(other))],
        None => return vec!["no `kind` field".into()],
    };
    let Some(fields) = schema(kind) else { return errs };
    for (name, ty, required) in fields {
        match v.get(*name) {
            None | Some(Value::Null) => {
                if *required {
                    errs.push(format!("missing `{name}`"));
                }
            }
            Some(val) => {
                let ok = match ty {
                    Ty::Str => val.is_string(),
                    Ty::Count => val.is_u64(),
                    Ty::OneOf(allowed) => val.as_str().is_some_and(|s| allowed.contains(&s)),
                    Ty::StrList => val.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
                    Ty::List => val.is_array(),
                };
                if !ok {
                    let want = match ty {
                        Ty::Str => "a string".to_string(),
                        Ty::Count => "a non-negative integer".to_string(),
                        Ty::OneOf(allowed) => allowed.join("|"),
                        Ty::StrList => "an array of strings".to_string(),
                        Ty::List => "an array".to_string(),
                    };
                    errs.push(format!("`{name}` must be {want}, found {val}"));
                }
            }
        }
    }
    if kind == "dispatch" {
        let has = |k| v.get(k).is_some_and(|x| !x.is_null());
        match (has("task"), has("tasks")) {
            (false, false) => errs.push("needs `task` or `tasks`".into()),
            (true, true) => errs.push("has both `task` and `tasks`".into()),
            _ => {}
        }
    }
    errs
}

pub struct Ledger {
    /// Every line that parsed as a JSON object, in file order (ill-typed ones included).
    pub events: Vec<Value>,
}

pub fn warn(msg: &str) {
    eprintln!("regesta: warning: {msg}");
}

/// Reads a ledger, reporting each malformed line on stderr as `<path>:<line>`.
pub fn read(path: &str) -> io::Result<Ledger> {
    let text = fs::read(path)?;
    let text = String::from_utf8_lossy(&text);
    let mut events = Vec::new();
    let mut defers: Vec<String> = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        let lineno = i + 1;
        if line.is_empty() {
            continue;
        }
        let v: Value = match serde_json::from_str(line) {
            Ok(v @ Value::Object(_)) => v,
            Ok(other) => {
                warn(&format!("{path}:{lineno}: {} where a record should be, skipped", type_name(&other)));
                continue;
            }
            Err(_) => {
                warn(&format!("{path}:{lineno}: not valid JSON, skipped (crash mid-write?)"));
                continue;
            }
        };
        let kind = v.get("kind").and_then(Value::as_str).unwrap_or("?").to_string();
        let errs = check(&v);
        if !errs.is_empty() {
            warn(&format!("{path}:{lineno}: {kind} record: {} (read as-is)", errs.join("; ")));
        } else if kind == "defer" {
            defers.push(v["text"].as_str().unwrap_or_default().to_string());
        } else if kind == "resolve" {
            let n = v["n"].as_u64().unwrap_or(0) as usize;
            let text = v["text"].as_str().unwrap_or_default();
            if n == 0 || n > defers.len() {
                warn(&format!("{path}:{lineno}: resolve record names deferral {n}, but only {} precede it", defers.len()));
            } else if defers[n - 1] != text {
                warn(&format!("{path}:{lineno}: resolve record for deferral {n} quotes a different text than deferral {n} has"));
            }
        }
        events.push(v);
    }
    Ok(Ledger { events })
}

/// `--ts` for a new record: UTC, second precision. `REGESTA_NOW` overrides it
/// (the parity harness replays a 0.2.0 run with the timestamps that run wrote).
pub fn now_ts() -> String {
    if let Ok(t) = std::env::var("REGESTA_NOW")
        && !t.is_empty() {
            return t;
        }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    iso(secs)
}

/// Seconds since the epoch as a record's `ts`: UTC, second precision.
pub fn iso(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Howard Hinnant's days-to-civil algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// A record in the writer's field order: `ts`, `kind`, then the verb's fields.
pub fn record(kind: &str, fields: Vec<(&str, Value)>) -> Value {
    let mut m = Map::new();
    m.insert("ts".into(), Value::String(now_ts()));
    m.insert("kind".into(), Value::String(kind.into()));
    for (k, v) in fields {
        m.insert(k.into(), v);
    }
    Value::Object(m)
}

/// Appends one compact line. A crash mid-write can leave the last line
/// without its newline; appending straight onto it would corrupt the new
/// record too, so the file is made to end on its own line first.
pub fn append(path: &str, rec: &Value) -> io::Result<()> {
    let mut f = OpenOptions::new().create(true).read(true).append(true).open(path)?;
    let len = f.metadata()?.len();
    let mut out = String::new();
    if len > 0 {
        let mut last = [0u8; 1];
        f.seek(SeekFrom::Start(len - 1))?;
        f.read_exact(&mut last)?;
        if last[0] != b'\n' {
            out.push('\n');
        }
    }
    out.push_str(&rec.to_string());
    out.push('\n');
    f.write_all(out.as_bytes())
}

pub fn exists(path: &str) -> bool {
    Path::new(path).is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_wrongly_typed_count_is_named() {
        let v = json!({"ts":"t","kind":"review","task":"1","verdict":"clean","critical":"zero","important":0,"minor":0});
        assert_eq!(check(&v), vec!["`critical` must be a non-negative integer, found \"zero\"".to_string()]);
    }

    #[test]
    fn every_record_of_every_kind_in_the_synthetic_fixture_fits_its_schema() {
        let text = include_str!("../tests/fixtures/records.jsonl");
        let mut kinds = std::collections::BTreeSet::new();
        for (i, line) in text.lines().enumerate() {
            let v: Value = serde_json::from_str(line).unwrap();
            assert!(check(&v).is_empty(), "line {}: {:?}", i + 1, check(&v));
            kinds.insert(v["kind"].as_str().unwrap().to_string());
        }
        let all = ["agent", "complete", "defer", "dispatch", "done", "fix", "gate", "init", "protocol", "resolve", "retract", "review", "round", "rule"];
        assert_eq!(kinds.into_iter().collect::<Vec<_>>(), all);
    }

    #[test]
    fn dispatch_needs_exactly_one_of_task_and_tasks() {
        let base = json!({"ts":"t","kind":"dispatch","model":"m","worktree":"w","base":"b"});
        assert_eq!(check(&base), vec!["needs `task` or `tasks`".to_string()]);
        let mut both = base.clone();
        both["task"] = json!("1");
        both["tasks"] = json!(["2"]);
        assert_eq!(check(&both), vec!["has both `task` and `tasks`".to_string()]);
    }

    #[test]
    fn a_gate_record_is_checked() {
        let ok = json!({"ts":"t","kind":"gate","task":"1","base":"a","head":"b","result":"pass","commits":1,"trailers":[],"checks":[]});
        assert!(check(&ok).is_empty());
        let bad = json!({"ts":"t","kind":"gate","task":"1","base":"a","head":"b","result":"maybe","commits":1,"trailers":[],"checks":{}});
        assert_eq!(check(&bad).len(), 2);
    }

    #[test]
    fn unknown_kinds_are_read_silently() {
        assert!(check(&json!({"ts":"t","kind":"board","x":1})).is_empty());
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20733), (2026, 10, 7));
    }
}
