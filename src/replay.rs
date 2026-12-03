//! `regesta replay`: reads every stored task review and re-review with a regesta build, beside the record it pairs
//! with. Read-only: each file is read by a scratch workspace in a temp directory, which a guard removes.

use crate::review::kind_of;
use crate::{Arity, Spec, at_most, default_dir, die, events, glob, parse, version_line};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use Arity::{Switch, Value as Val};

const USAGE: &str = "usage: regesta replay [--workspaces <glob>]... [--against <regesta binary>] [--json]   (default: <repo root>/.superpowers/sdd/*)";

/// The counts a build read: critical/important/minor for a review, addressed/open for a re-review.
type Reading = Result<Vec<u64>, String>;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Review,
    Rereview,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Review => "review",
            Kind::Rereview => "re-review",
        }
    }
}

/// The task, the kind and the number of a review file: `task-<T>-review.md` is review 0 of T, `task-<T>-review-<K>.md`
/// review K-1, `task-<T>-rereview-<R>.md` the re-review of round R. Every other `task-*` file
/// (`-reviewer-prompt.md`, `-rereview-1-prompt.md`, `-security-review.md`, …) is not a review.
fn shape(name: &str) -> Option<(String, Kind, usize)> {
    let num = |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<usize>().ok()).flatten();
    let rest = name.strip_prefix("task-")?.strip_suffix(".md")?;
    let (task, kind) = rest.split_once('-')?;
    let (kind, n) = match kind.split_once('-') {
        None if kind == "review" => (Kind::Review, 0),
        Some(("review", k)) => (Kind::Review, num(k)?.checked_sub(1)?),
        Some(("rereview", r)) => (Kind::Rereview, num(r)?),
        _ => return None,
    };
    Some((task.to_string(), kind, n))
}

/// The words of a record's note, so a note can name the file it was read from
/// ("findings in task-14-review.md (reviewer wrote it)").
fn note_words(r: &Value) -> Vec<&str> {
    let note = r.get("note").and_then(Value::as_str).unwrap_or("");
    note.split(|c: char| c.is_whitespace() || "()[]`'\",;".contains(c)).map(|w| w.trim_end_matches(['.', ':'])).collect()
}

/// The record a file pairs with, how, and its counts. A re-review pairs with the `fix` record of its round (`final`'s
/// rounds are recorded as `final` or `final-fix`; the latest record of a round wins). A task review pairs with the
/// `review` record whose note names the file, else by position among the task's `review` records, leaving out
/// those whose note names a review or re-review file. The caller removes retracted records first.
fn pair(records: &[Value], task: &str, kind: Kind, n: usize, file: &str) -> (&'static str, Option<Vec<u64>>) {
    let of_task = |r: &Value, k: &str| {
        let t = r.get("task").and_then(Value::as_str).unwrap_or("");
        kind_of(r) == k && (t == task || (task == "final" && t == "final-fix"))
    };
    let counts = |r: &Value, keys: &[&str]| keys.iter().map(|k| r.get(*k).and_then(Value::as_u64).unwrap_or(0)).collect();
    if kind == Kind::Rereview {
        let fix = records.iter().rev().find(|r| of_task(r, "fix") && r.get("round").and_then(Value::as_u64) == Some(n as u64));
        return ("by round", fix.map(|r| counts(r, &["addressed", "open"])));
    }
    let reviews: Vec<&Value> = records.iter().filter(|r| of_task(r, "review")).collect();
    let keys = ["critical", "important", "minor"];
    if let Some(r) = reviews.iter().find(|r| note_words(r).contains(&file)) {
        return ("by note", Some(counts(r, &keys)));
    }
    let names_a_file = |r: &&&Value| note_words(r).iter().any(|w| shape(w).is_some());
    ("by position", reviews.iter().filter(|r| !names_a_file(r)).nth(n).map(|r| counts(r, &keys)))
}

/// The temp directory that holds every scratch workspace of one run; removed on every exit that unwinds.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scratch() -> Scratch {
    let tmp = std::env::temp_dir();
    for n in 0.. {
        let d = tmp.join(format!("regesta-replay-{}-{n}", std::process::id()));
        match fs::create_dir(&d) {
            Ok(()) => return Scratch(d),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => die(&format!("cannot make a scratch directory in {}: {e}", tmp.display()), 1),
        }
    }
    unreachable!()
}

/// One file read by `bin` in a new scratch workspace at `dir`, as a controller records it: `init plan.md --dir l`, then
/// `review <task> --handback <file> --dir l/plan` (with `--round <R>` for a re-review). The counts come from lines
/// that 0.21.1 prints too: `recorded: review … (critical C, important I, minor M)`, and for a re-review
/// `next: regesta fix … --addressed A --open O …` (`next: ledger fix …` before 0.28.0) or `recorded: fix … (addressed A, open O, …)`.
fn read_with(bin: &str, dir: &Path, task: &str, kind: Kind, n: usize, file: &Path) -> Reading {
    let first = |o: &std::process::Output| String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("").to_string();
    let run = |args: &[&str]| {
        Command::new(bin).args(args).env_remove("REGESTA_PLAN").env_remove("LEDGER_PLAN").current_dir(dir).stdin(Stdio::null()).output().map_err(|e| format!("{bin}: {e}"))
    };
    fs::create_dir(dir).and_then(|_| fs::write(dir.join("plan.md"), "# scratch\n")).map_err(|e| format!("{}: {e}", dir.display()))?;
    let init = run(&["init", "plan.md", "--dir", "l"])?;
    if !init.status.success() {
        return Err(format!("init: {}", first(&init)));
    }
    let (file, round) = (file.to_string_lossy(), n.to_string());
    let (o, prefixes, words): (_, &[&str], &[&str]) = match kind {
        Kind::Review => (run(&["review", task, "--handback", &file, "--dir", "l/plan"])?, &["recorded: review "], &["critical", "important", "minor"]),
        Kind::Rereview => (
            run(&["review", task, "--round", &round, "--handback", &file, "--dir", "l/plan"])?,
            &["next: regesta fix ", "next: ledger fix ", "recorded: fix "],
            &["addressed", "open"],
        ),
    };
    let out = String::from_utf8_lossy(&o.stdout);
    let counts = out.lines().filter(|l| prefixes.iter().any(|p| l.starts_with(p))).find_map(|l| {
        let t: Vec<&str> = l.split([' ', ',', '(', ')']).filter(|w| !w.is_empty()).collect();
        words.iter().map(|w| t.windows(2).find(|p| p[0].trim_start_matches('-') == *w).and_then(|p| p[1].parse().ok())).collect()
    });
    // a re-review that gives only its line-1 counts is read with no addressed count (0.26.0): its `read:` line says so
    counts.ok_or_else(|| match first(&o) {
        e if e.is_empty() => out.lines().find(|l| l.starts_with("read: ")).map_or_else(|| format!("no `{}` line", prefixes.join("` or `").trim()), str::to_string),
        e => e,
    })
}

struct Row {
    ws: String,
    file: String,
    task: String,
    kind: Kind,
    pairing: &'static str,
    recorded: Option<Vec<u64>>,
    this: Reading,
    other: Option<Reading>,
}

fn counts(c: &[u64]) -> String {
    c.iter().map(u64::to_string).collect::<Vec<_>>().join("/")
}

fn shown(r: &Reading) -> String {
    match r {
        Ok(c) => counts(c),
        Err(e) => format!("unread ({e})"),
    }
}

fn matched(r: &Reading, rec: &Option<Vec<u64>>) -> Option<bool> {
    Some(r.as_ref().ok()? == rec.as_ref()?)
}

/// `review: <m> of <n> match (<k> no record, <u> unread); re-review: …`, and the same as JSON.
fn summary(rows: &[Row], pick: impl Fn(&Row) -> &Reading) -> (String, Value) {
    let mut line = Vec::new();
    let mut js = json!({});
    for kind in [Kind::Review, Kind::Rereview] {
        let rows: Vec<&Row> = rows.iter().filter(|r| r.kind == kind).collect();
        let n = rows.len();
        let m = rows.iter().filter(|r| matched(pick(r), &r.recorded) == Some(true)).count();
        let k = rows.iter().filter(|r| r.recorded.is_none()).count();
        let u = rows.iter().filter(|r| pick(r).is_err()).count();
        line.push(format!("{}: {m} of {n} match ({k} no record, {u} unread)", kind.name()));
        js[kind.name()] = json!({"files": n, "match": m, "no_record": k, "unread": u});
    }
    (line.join("; "), js)
}

fn reading_json(r: &Reading, rec: &Option<Vec<u64>>) -> Value {
    json!({"read": r.as_ref().ok(), "unread": r.as_ref().err(), "match": matched(r, rec)})
}

pub fn cmd_replay(args: &[String]) {
    let spec = Spec {
        verb: "replay",
        flags: &[("--workspaces", Val, "<glob>"), ("--against", Val, "<regesta binary>"), ("--json", Switch, "")],
    };
    let p = parse(&spec, args);
    if p.vals.iter().any(|(f, v)| f == "--workspaces" && v.is_empty()) {
        die(&format!("--workspaces is empty (an unset variable?); give a glob, or leave the flag out for the default\n{USAGE}"), 2)
    }
    let mut patterns: Vec<String> = p.vals.iter().filter(|(f, _)| f == "--workspaces").map(|(_, v)| v.clone()).collect();
    if patterns.is_empty() {
        at_most(&p, 0, USAGE);
        patterns.push(format!("{}/*", p.get("--dir").unwrap_or_else(default_dir)));
    }
    // An unquoted glob arrives already expanded by the shell: `--workspaces a b c`.
    let mut workspaces: Vec<String> = Vec::new();
    for ws in patterns.iter().chain(p.pos.iter()).flat_map(|pat| glob::expand(pat)) {
        if Path::new(&ws).join("progress.jsonl").is_file() && !workspaces.contains(&ws) {
            workspaces.push(ws);
        }
    }
    if workspaces.is_empty() {
        die(&format!("--workspaces {} names no workspace (a directory with progress.jsonl)\n{USAGE}", [patterns, p.pos].concat().join(" ")), 2)
    }
    let against = p.get("--against").map(|bin| {
        let o = Command::new(&bin).arg("--version").stdin(Stdio::null()).output().unwrap_or_else(|e| die(&format!("--against {bin}: {e}"), 2));
        let v = String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").trim().to_string();
        if !o.status.success() || !(v.starts_with("regesta ") || v.starts_with("ledger ")) {
            die(&format!("--against {bin} is not a regesta build: `{bin} --version` gave {} and '{v}', not a line that starts with 'regesta ' (or 'ledger ', the name before 0.28.0)", o.status), 2)
        }
        // each read runs in its scratch directory, so a path must not depend on the current one
        let bin = if bin.contains('/') { std::path::absolute(&bin).map(|b| b.to_string_lossy().into_owned()).unwrap_or(bin) } else { bin };
        (bin, v)
    });
    let this_bin = std::env::current_exe().unwrap_or_else(|e| die(&format!("cannot find this build: {e}"), 1));
    let this_bin = this_bin.to_string_lossy();

    let root = scratch();
    let mut rows: Vec<Row> = Vec::new();
    let mut k = 0;
    for ws in &workspaces {
        let mut records: Vec<Value> = events::read(&format!("{ws}/progress.jsonl")).map(|l| l.events).unwrap_or_default();
        // a retracted record is absent, as for `review --round` and every other reader
        crate::render::apply_retractions(&mut records);
        records.retain(|r| !crate::render::retracted(r));
        let mut names: Vec<String> = fs::read_dir(ws).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        names.sort();
        for file in names {
            let Some((task, kind, n)) = shape(&file) else { continue };
            let path = std::path::absolute(Path::new(ws).join(&file)).unwrap_or_else(|_| Path::new(ws).join(&file));
            let (pairing, recorded) = pair(&records, &task, kind, n, &file);
            let mut read = |bin: &str| {
                k += 1;
                read_with(bin, &root.0.join(k.to_string()), &task, kind, n, &path)
            };
            let this = read(&this_bin);
            let other = against.as_ref().map(|(bin, _)| read(bin));
            rows.push(Row { ws: ws.clone(), file, task, kind, pairing, recorded, this, other });
        }
    }

    let (this_line, this_json) = summary(&rows, |r| &r.this);
    let changed: Vec<&Row> = rows.iter().filter(|r| r.other.as_ref().is_some_and(|o| o.as_ref().ok() != r.this.as_ref().ok())).collect();
    if p.on("--json") {
        let mut out = json!({"this": this_json, "rows": []});
        out["this"]["version"] = json!(version_line());
        if let Some((bin, version)) = &against {
            let (_, mut a) = summary(&rows, |r| r.other.as_ref().unwrap());
            a["binary"] = json!(bin);
            a["version"] = json!(version);
            out["against"] = a;
            out["changed"] = json!(changed.len());
        }
        out["rows"] = rows
            .iter()
            .map(|r| {
                let mut v = json!({"workspace": r.ws, "file": r.file, "task": r.task, "kind": r.kind.name(), "pairing": r.pairing, "recorded": r.recorded, "this": reading_json(&r.this, &r.recorded)});
                if let Some(o) = &r.other {
                    v["against"] = reading_json(o, &r.recorded);
                    v["changed"] = json!(o.as_ref().ok() != r.this.as_ref().ok());
                }
                v
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
        return;
    }
    let recorded = |r: &Row| r.recorded.as_deref().map(counts).unwrap_or_else(|| "none".to_string());
    match &against {
        None => {
            for r in &rows {
                let m = match matched(&r.this, &r.recorded) {
                    Some(true) => "yes",
                    Some(false) => "no",
                    None => "-",
                };
                println!("{}\t{}\t{}\t{}\t{}\t{}\t{m}", r.ws, r.file, r.kind.name(), r.pairing, shown(&r.this), recorded(r));
            }
            println!("{this_line}");
        }
        Some((_, version)) => {
            for r in &changed {
                println!("{}\t{}\t{}\t{} -> {}\trecorded {}", r.ws, r.file, r.kind.name(), shown(r.other.as_ref().unwrap()), shown(&r.this), recorded(r));
            }
            println!("{version}: {}", summary(&rows, |r| r.other.as_ref().unwrap()).0);
            println!("{}: {this_line}", version_line());
            println!("{} of {} rows changed ({version} -> this build)", changed.len(), rows.len());
        }
    }
}
