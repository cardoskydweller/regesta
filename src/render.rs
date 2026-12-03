//! Everything `regesta` prints, derived from the records. Each function here
//! reproduces one of 0.2.0's jq programs; the comments name which.

use crate::jq::{self, get, plus, s, truthy};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::process::{Command, Stdio};

fn kind(e: &Value) -> &str {
    get(e, "kind").as_str().unwrap_or("")
}

/// True for a record a later `retract` names.
pub fn retracted(e: &Value) -> bool {
    get(e, "retracted") == &json!(true)
}

/// Marks each record a `retract` record names (same `ts` and `kind`) with `"retracted": true`.
/// The file is never rewritten: this happens to the records in memory, on every read.
pub fn apply_retractions(events: &mut [Value]) {
    let targets: Vec<(Value, Value)> = events
        .iter()
        .filter(|e| kind(e) == "retract")
        .map(|e| (get(e, "target_ts").clone(), get(e, "target_kind").clone()))
        .collect();
    for e in events.iter_mut() {
        if kind(e) != "retract" && targets.iter().any(|(ts, k)| get(e, "ts") == ts && get(e, "kind") == k) {
            e["retracted"] = json!(true);
        }
    }
}

// ---- status (STATUS_JQ) ----

pub struct TaskRow {
    pub task: Value,
    pub state: Value,
    pub commit: Value,
    pub review: String,
    pub fix_rounds: u64,
}

fn fmt_review(r: &Option<Map<String, Value>>) -> String {
    match r {
        None => "—".into(),
        Some(r) => {
            let g = |k: &str| r.get(k).cloned().unwrap_or(Value::Null);
            if g("verdict") == json!("clean") {
                "clean".into()
            } else {
                format!("needs-work({}C,{}I)", s(&g("critical")), s(&g("important")))
            }
        }
    }
}

/// A batched `dispatch --tasks a,b` is one record; it counts as one dispatch per task.
fn explode(events: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for e in events {
        if kind(e) == "dispatch" && !get(e, "tasks").is_null() {
            for t in get(e, "tasks").as_array().cloned().unwrap_or_default() {
                let mut o = e.as_object().cloned().unwrap_or_default();
                o.insert("task".into(), t);
                o.shift_remove("tasks");
                out.push(Value::Object(o));
            }
        } else {
            out.push(e.clone());
        }
    }
    out
}

pub fn task_rows(events: &[Value]) -> Vec<TaskRow> {
    let events = explode(events);
    // Only `dispatch` creates a row; `rule --task`/`defer --task` tag one.
    let mut tasks: Vec<Value> = Vec::new();
    for e in events.iter().filter(|e| kind(e) == "dispatch" && !retracted(e)) {
        let t = get(e, "task").clone();
        if !tasks.contains(&t) {
            tasks.push(t);
        }
    }
    tasks
        .into_iter()
        .map(|task| {
            let mut state = json!("unknown");
            let mut commit = json!("—");
            let mut review: Option<Map<String, Value>> = None;
            let mut fix_rounds = 0;
            let mut rounds: Vec<Value> = Vec::new();
            for e in events.iter().filter(|e| get(e, "task") == &task && !retracted(e)) {
                match kind(e) {
                    "dispatch" => state = json!("dispatched"),
                    "done" => {
                        commit = jq::alt(get(e, "commit"), &commit).clone();
                        let st = jq::alt(get(e, "status"), &json!("done")).clone();
                        state = if st == json!("done") { json!("in-review") } else { get(e, "status").clone() };
                    }
                    // a whole-plan review recorded against a task already complete does not reopen its row
                    "review" if state == json!("complete") => {}
                    "review" => {
                        let mut m = Map::new();
                        for k in ["verdict", "critical", "important", "minor"] {
                            m.insert(k.into(), get(e, k).clone());
                        }
                        review = Some(m);
                    }
                    "fix" => {
                        // the same round recorded twice ("pending", then with commits) is one round
                        let round = get(e, "round").clone();
                        if !rounds.contains(&round) {
                            rounds.push(round);
                            fix_rounds += 1;
                        }
                        state = json!("in-review");
                    }
                    "complete" => {
                        state = json!("complete");
                        if get(e, "commits") == &json!("—") {
                            commit = json!("—");
                        }
                    }
                    _ => {}
                }
            }
            TaskRow { task, state, commit, review: fmt_review(&review), fix_rounds }
        })
        .collect()
}

pub fn status_json(events: &[Value]) -> String {
    let rows: Vec<Value> = task_rows(events)
        .into_iter()
        .map(|r| {
            let mut m = Map::new();
            m.insert("task".into(), r.task);
            m.insert("state".into(), r.state);
            m.insert("commit".into(), r.commit);
            m.insert("review".into(), Value::String(r.review));
            m.insert("fix_rounds".into(), json!(r.fix_rounds));
            Value::Object(m)
        })
        .collect();
    jq::pretty(&Value::Array(rows)) + "\n"
}

pub fn status_table(events: &[Value]) -> String {
    let mut out = String::new();
    let line = |c: [&str; 5]| {
        format!(
            "{} {} {} {} {}\n",
            jq::pad_bytes(c[0], 5),
            jq::pad_bytes(c[1], 13),
            jq::pad_bytes(c[2], 9),
            jq::pad_bytes(c[3], 20),
            c[4]
        )
    };
    out.push_str(&line(["TASK", "STATE", "COMMIT", "REVIEW", "FIX ROUNDS"]));
    for r in task_rows(events) {
        let f = r.fix_rounds.to_string();
        out.push_str(&line([&jq::tsv(&r.task), &jq::tsv(&r.state), &jq::tsv(&r.commit), &jq::tsv(&json!(r.review)), &f]));
    }
    out + &agents(events)
}

/// The model of the task's latest dispatch (a batch counts for each of its tasks).
pub fn dispatch_model(events: &[Value], task: &str) -> Option<String> {
    explode(events)
        .iter()
        .rev()
        .find(|e| kind(e) == "dispatch" && s(get(e, "task")) == task)
        .map(|e| s(get(e, "model")))
        .filter(|m| !m.is_empty())
}

/// The agents `regesta agent` recorded, one line each in record order; empty when there are none, so
/// a ledger without them prints what 0.17.0 printed.
pub fn agents(events: &[Value]) -> String {
    let rows: Vec<&Value> = events.iter().filter(|e| kind(e) == "agent" && !retracted(e)).collect();
    if rows.is_empty() {
        return String::new();
    }
    let mut out = String::from("\nAGENTS\n");
    for e in rows {
        let model = if truthy(get(e, "model")) { format!(" ({})", s(get(e, "model"))) } else { String::new() };
        out += &format!("{} {} {}{model}\n", jq::pad_bytes(&s(get(e, "task")), 5), jq::pad_bytes(&s(get(e, "role")), 13), s(get(e, "id")));
    }
    out
}

// ---- rulings, deferred ----

pub fn rulings(events: &[Value]) -> String {
    events
        .iter()
        .filter(|e| kind(e) == "rule")
        .enumerate()
        .map(|(i, e)| {
            format!(
                "{}. {} — why: {} — cost if wrong: {}{}\n",
                i + 1,
                s(get(e, "text")),
                s(get(e, "why")),
                s(get(e, "cost")),
                if retracted(e) { " [retracted]" } else { "" }
            )
        })
        .collect()
}

pub struct Deferral {
    pub n: usize,
    pub text: Value,
    pub resolved: Option<String>,
    pub retracted: bool,
}

/// Deferrals numbered in record order (1-based, stable: the store is
/// append-only), each with the latest `resolve` record that names it.
pub fn deferrals(events: &[Value]) -> Vec<Deferral> {
    let mut out: Vec<Deferral> = Vec::new();
    for e in events {
        match kind(e) {
            "defer" => out.push(Deferral {
                n: out.len() + 1,
                text: get(e, "text").clone(),
                resolved: None,
                retracted: retracted(e),
            }),
            "resolve" => {
                if let Some(n) = get(e, "n").as_u64()
                    && n >= 1 && (n as usize) <= out.len() {
                        out[n as usize - 1].resolved = Some(s(get(e, "how")));
                    }
            }
            _ => {}
        }
    }
    out
}

pub fn deferral_line(d: &Deferral) -> String {
    let mark = if d.retracted { " [retracted]" } else { "" };
    match &d.resolved {
        Some(how) => format!("{}. {} [resolved: {how}]{mark}\n", d.n, plus(&d.text)),
        None => format!("{}. {}{mark}\n", d.n, plus(&d.text)),
    }
}

/// One numbered line per deferral, `[resolved: how]` on the resolved ones;
/// `open_only` leaves those out and keeps everyone else's number.
pub fn deferred(events: &[Value], open_only: bool) -> String {
    deferrals(events)
        .iter()
        .filter(|d| !(open_only && (d.resolved.is_some() || d.retracted)))
        .map(deferral_line)
        .collect()
}

// ---- log (LOG_JQ) ----

fn logline(e: &Value) -> String {
    let g = |k: &str| s(get(e, k));
    let opt = |k: &str, label: &str| if truthy(get(e, k)) { format!(" {label}=\"{}\"", g(k)) } else { String::new() };
    match kind(e) {
        "init" => format!("{} init plan={}", g("ts"), g("plan")),
        "dispatch" => {
            let which = if !get(e, "tasks").is_null() {
                let parts: Vec<String> =
                    get(e, "tasks").as_array().map(|a| a.iter().map(jq::join_part).collect()).unwrap_or_default();
                format!("tasks={}", parts.join(","))
            } else {
                format!("task={}", g("task"))
            };
            format!(
                "{} dispatch {which} model={} worktree={} base={}{}",
                g("ts"),
                g("model"),
                g("worktree"),
                g("base"),
                opt("note", "note")
            )
        }
        "round" => format!(
            "{} round task={} round={} model={} worktree={} base={}{}",
            g("ts"),
            g("task"),
            g("round"),
            g("model"),
            g("worktree"),
            g("base"),
            opt("note", "note")
        ),
        "done" => format!(
            "{} done task={} commit={} status={}{}",
            g("ts"),
            g("task"),
            g("commit"),
            s(jq::alt(get(e, "status"), &json!("done"))),
            opt("tests", "tests")
        ),
        "review" => format!(
            "{} review task={} verdict={} critical={} important={} minor={}{}",
            g("ts"),
            g("task"),
            g("verdict"),
            g("critical"),
            g("important"),
            g("minor"),
            opt("note", "note")
        ),
        "fix" => format!(
            "{} fix task={} round={} addressed={} open={} commits={}",
            g("ts"),
            g("task"),
            g("round"),
            g("addressed"),
            g("open"),
            g("commits")
        ),
        "rule" => format!(
            "{} rule text=\"{}\" why=\"{}\" cost=\"{}\"{}",
            g("ts"),
            g("text"),
            g("why"),
            g("cost"),
            if truthy(get(e, "task")) { format!(" task={}", g("task")) } else { String::new() }
        ),
        "defer" => format!(
            "{} defer text=\"{}\"{}",
            g("ts"),
            g("text"),
            if truthy(get(e, "task")) { format!(" task={}", g("task")) } else { String::new() }
        ),
        "complete" => format!("{} complete task={} commits={}", g("ts"), g("task"), g("commits")),
        "protocol" => format!(
            "{} protocol file={} step={} result={} device=\"{}\" build={}{}",
            g("ts"),
            g("file"),
            g("step"),
            g("result"),
            g("device"),
            g("build"),
            opt("note", "note")
        ),
        "gate" => format!(
            "{} gate task={} result={} base={} head={} commits={}",
            g("ts"),
            g("task"),
            g("result"),
            g("base"),
            g("head"),
            g("commits")
        ),
        "resolve" => format!("{} resolve n={} how=\"{}\"", g("ts"), g("n"), g("how")),
        "retract" => format!("{} retract ts={} kind={}", g("ts"), g("target_ts"), g("target_kind")),
        "agent" => format!("{} agent task={} role={} id={}{}", g("ts"), g("task"), g("role"), g("id"), opt("model", "model")),
        _ => format!("{} {} {}", s(jq::alt(get(e, "ts"), &json!("?"))), plus(get(e, "kind")), e),
    }
}

pub fn log(events: &[Value]) -> String {
    events.iter().map(|e| logline(e) + if retracted(e) { " [retracted]\n" } else { "\n" }).collect()
}

// ---- protocol status (PROTOCOL_JQ) and staleness ----

/// `[.[] | select(.kind == "protocol") | .file = (.file // "?")]`
fn protocol_events(events: &[Value]) -> Vec<Value> {
    events
        .iter()
        .filter(|e| kind(e) == "protocol")
        .map(|e| {
            let mut o = e.as_object().cloned().unwrap_or_default();
            if !truthy(get(e, "file")) {
                o.insert("file".into(), json!("?"));
            }
            Value::Object(o)
        })
        .collect()
}

fn file_step_device(e: &Value) -> Value {
    json!([get(e, "file"), get(e, "step"), get(e, "device")])
}

/// Latest row per (file, step, device), sorted by file, step, device.
pub fn protocol_rows(events: &[Value]) -> Vec<Value> {
    let groups = jq::group_by(protocol_events(events), file_step_device);
    let mut rows: Vec<Value> = groups
        .into_iter()
        .filter_map(|mut g| {
            jq::sort_by(&mut g, |e| get(e, "ts").clone());
            g.pop()
        })
        .collect();
    jq::sort_by(&mut rows, file_step_device);
    rows
}

/// A step is stale when its build is a strict ancestor of HEAD. Both shas are
/// resolved with `rev-parse --verify <sha>^{commit}` first, so a short build
/// sha compares correctly against the full HEAD; either failing prints `?`.
pub struct Staleness {
    head: Option<String>,
    cache: HashMap<String, &'static str>,
}

fn rev_parse(r: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "--verify", &format!("{r}^{{commit}}")])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

impl Staleness {
    pub fn new() -> Self {
        Staleness { head: None, cache: HashMap::new() }
    }

    pub fn of(&mut self, build: &str) -> &'static str {
        if let Some(v) = self.cache.get(build) {
            return v;
        }
        if self.head.is_none() {
            self.head = Some(rev_parse("HEAD").unwrap_or_default());
        }
        let head = self.head.clone().unwrap_or_default();
        let v = if head.is_empty() {
            "?"
        } else {
            match rev_parse(build) {
                None => "?",
                Some(b) if b == head => "no",
                Some(b) => {
                    let anc = Command::new("git")
                        .args(["merge-base", "--is-ancestor", &b, &head])
                        .stdin(Stdio::null())
                        .stderr(Stdio::null())
                        .stdout(Stdio::null())
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                    if anc { "stale" } else { "no" }
                }
            }
        };
        self.cache.insert(build.to_string(), v);
        v
    }
}

/// The text table, a `== <file>` heading before each file's rows. Fields are
/// split the way 0.2.0's `jq join("\u001f") | read` split them.
pub fn protocol_status(events: &[Value], st: &mut Staleness) -> String {
    let line = |c: [&str; 6]| {
        format!(
            "{} {} {} {} {} {}\n",
            jq::pad_bytes(c[0], 6),
            jq::pad_bytes(c[1], 8),
            jq::pad_bytes(c[2], 10),
            jq::pad_bytes(c[3], 24),
            jq::pad_bytes(c[4], 22),
            c[5]
        )
    };
    let mut out = line(["STEP", "RESULT", "BUILD", "DEVICE", "DATE", "STALE"]);
    let mut prev_file = String::new();
    for r in protocol_rows(events) {
        let file = jq::join_part(get(&r, "file"));
        let step = s(get(&r, "step"));
        let build = jq::join_part(get(&r, "build"));
        if file != prev_file {
            out.push_str(&format!("== {file}\n"));
            prev_file = file.clone();
        }
        let stale = st.of(&build);
        out.push_str(&line([
            &step,
            &jq::join_part(get(&r, "result")),
            &build,
            &jq::join_part(get(&r, "device")),
            &jq::join_part(get(&r, "ts")),
            stale,
        ]));
    }
    out
}

pub fn protocol_status_json(events: &[Value], st: &mut Staleness) -> String {
    let rows: Vec<Value> = protocol_rows(events)
        .into_iter()
        .map(|r| {
            let stale = st.of(&s(get(&r, "build")));
            let mut o = r.as_object().cloned().unwrap_or_default();
            o.insert("stale".into(), json!(stale));
            Value::Object(o)
        })
        .collect();
    jq::pretty(&Value::Array(rows)) + "\n"
}

// ---- protocol where (WHERE_JQ, WHERE_TEXT_JQ) ----

fn brief(e: &Value) -> Value {
    let mut m = Map::new();
    for k in ["step", "result", "device", "build", "ts"] {
        m.insert(k.into(), get(e, k).clone());
    }
    if truthy(get(e, "note")) {
        m.insert("note".into(), get(e, "note").clone());
    }
    Value::Object(m)
}

/// Per protocol file, where the loop stopped: the last row by record time
/// (a same-second tie going to the later line), the highest step beside it,
/// and every repeated step with its superseded rows, newest first. Files
/// most recently touched first. `filter` is an exact file or a path whose
/// `#anchor`s all match.
pub fn where_value(events: &[Value], filter: &str) -> Value {
    let rows: Vec<(Value, usize)> = protocol_events(events)
        .into_iter()
        .enumerate()
        .map(|(i, e)| (e, i))
        .filter(|(e, _)| {
            let f = get(e, "file");
            filter.is_empty()
                || f.as_str() == Some(filter)
                || f.as_str().is_some_and(|x| x.starts_with(&format!("{filter}#")))
        })
        .collect();
    let mut files: Vec<Value> = jq::group_by(rows, |(e, _)| get(e, "file").clone())
        .into_iter()
        .map(|mut g| {
            jq::sort_by(&mut g, |(e, i)| json!([get(e, "ts"), i]));
            let rows: Vec<&Value> = g.iter().map(|(e, _)| e).collect();
            let highest = rows
                .iter()
                .map(|e| get(e, "step").clone())
                .max_by(jq::cmp)
                .unwrap_or(Value::Null);
            let last = rows.last().map(|e| brief(e)).unwrap_or(Value::Null);
            let repeated: Vec<Value> = jq::group_by(rows.clone(), |e| get(e, "step").clone())
                .into_iter()
                .filter(|grp| grp.len() > 1)
                .map(|grp| {
                    let latest = brief(grp[grp.len() - 1]);
                    let superseded: Vec<Value> = grp[..grp.len() - 1].iter().rev().map(|e| brief(e)).collect();
                    let mut m = Map::new();
                    m.insert("step".into(), get(grp[0], "step").clone());
                    m.insert("latest".into(), latest);
                    m.insert("superseded".into(), Value::Array(superseded));
                    Value::Object(m)
                })
                .collect();
            let mut m = Map::new();
            m.insert("file".into(), get(rows[0], "file").clone());
            m.insert("rows".into(), json!(rows.len()));
            m.insert("highest_step".into(), highest);
            m.insert("last".into(), last);
            m.insert("repeated".into(), Value::Array(repeated));
            Value::Object(m)
        })
        .collect();
    jq::sort_by(&mut files, |f| get(get(f, "last"), "ts").clone());
    files.reverse();
    Value::Array(files)
}

fn dev0(e: &Value) -> Value {
    let d = plus(jq::alt(get(e, "device"), &json!("")));
    if d.is_empty() { Value::Null } else { json!(d.split(' ').next().unwrap_or("")) }
}

pub fn where_text(v: &Value) -> String {
    let p = |x: &Value, n| jq::pad_chars(&s(x), n);
    let mut out = String::new();
    for f in v.as_array().into_iter().flatten() {
        let last = get(f, "last");
        out.push_str(&format!("{}  ({} rows, highest step {})\n", s(get(f, "file")), s(get(f, "rows")), s(get(f, "highest_step"))));
        out.push_str(&format!(
            "  last      step {} {} {} {}  {}\n",
            p(get(last, "step"), 4),
            p(get(last, "result"), 8),
            p(get(last, "build"), 9),
            s(get(last, "ts")),
            s(get(last, "device"))
        ));
        for r in get(f, "repeated").as_array().into_iter().flatten() {
            let latest = get(r, "latest");
            out.push_str(&format!(
                "  repeated  step {} {} {} {}  {}  (latest)\n",
                p(get(r, "step"), 4),
                p(get(latest, "result"), 8),
                p(get(latest, "build"), 9),
                s(get(latest, "ts")),
                s(get(latest, "device"))
            ));
            for sup in get(r, "superseded").as_array().into_iter().flatten() {
                let other = if dev0(sup) != dev0(latest) { "  (other device)" } else { "" };
                out.push_str(&format!(
                    "              superseded {} {} {}  {}{other}\n",
                    p(get(sup, "result"), 8),
                    p(get(sup, "build"), 9),
                    s(get(sup, "ts")),
                    s(get(sup, "device"))
                ));
            }
        }
        out.push('\n');
    }
    out
}

// ---- progress.md ----

pub fn markdown(events: &[Value], st: &mut Staleness) -> String {
    let plan = events
        .iter()
        .find(|e| kind(e) == "init")
        .map(|e| s(get(e, "plan")))
        .unwrap_or_else(|| "unknown".into());
    let mut md = format!("# SDD ledger — plan: {plan}\n\n");
    md += &format!("## Status\n\n{}\n", status_table(events));
    md += &format!("## Protocol\n\n{}\n", protocol_status(events, st));
    md += &format!("## Rulings\n\n{}\n", rulings(events));
    md += &format!("## Deferred\n\n{}\n", deferred(events, false));
    md += &format!("## Log\n\n{}", log(events));
    md
}
