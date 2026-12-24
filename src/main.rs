//! regesta — the progress record for a multi-task, subagent-driven plan.
//! See README.md for the verbs and the workspace files.

mod agent_text;
mod close;
mod events;
mod freeze;
mod gate;
mod glob;
mod jq;
mod render;
mod dispatch;
mod findings;
mod replay;
mod review;
mod rounds;
mod security;
mod verdicts;

use serde_json::{Value, json};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio, exit};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn version_line() -> String {
    match (option_env!("REGESTA_BUILD_SHA"), option_env!("REGESTA_BUILD_DATE")) {
        (Some(sha), Some(date)) if !sha.is_empty() => format!("regesta {VERSION} ({sha}, {date})"),
        _ => format!("regesta {VERSION} (unknown sha)"),
    }
}

fn die(msg: &str, code: i32) -> ! {
    eprintln!("regesta: {msg}");
    exit(code)
}

const COMMANDS: &str =
    "init dispatch agent done review fix rule defer resolve complete close retract status rulings deferred protocol gate dispatch-prompt findings fix-prompt review-prompt rereview-prompt security-prompt rounds replay version";

// ---- flags ----

#[derive(Clone, Copy, PartialEq)]
enum Arity {
    Value,
    Switch,
}

/// One verb's accepted flags, with the placeholder its usage shows.
struct Spec {
    verb: &'static str,
    flags: &'static [(&'static str, Arity, &'static str)],
}

const PLAN_DIR: [(&str, Arity, &str); 2] = [("--plan", Arity::Value, "<plan-file>"), ("--dir", Arity::Value, "<path>")];

#[derive(Default)]
struct Parsed {
    pos: Vec<String>,
    vals: Vec<(String, String)>,
    switches: Vec<String>,
}

impl Parsed {
    /// The last value given for a flag, empty counting as absent (as in 0.2.0).
    fn get(&self, flag: &str) -> Option<String> {
        self.vals.iter().rev().find(|(f, _)| f == flag).map(|(_, v)| v.clone()).filter(|v| !v.is_empty())
    }
    fn on(&self, flag: &str) -> bool {
        self.switches.iter().any(|s| s == flag)
    }
}

fn accepted(spec: &Spec) -> String {
    spec.flags
        .iter()
        .chain(PLAN_DIR.iter().filter(|(f, _, _)| !spec.flags.iter().any(|(g, _, _)| g == f)))
        .map(|(f, a, ph)| if *a == Arity::Value { format!("{f} {ph}") } else { f.to_string() })
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse(spec: &Spec, args: &[String]) -> Parsed {
    let mut p = Parsed::default();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            p.pos.extend(args[i + 1..].iter().cloned());
            break;
        }
        if a.starts_with("--") && a.len() > 2 {
            let found = spec.flags.iter().chain(PLAN_DIR.iter()).find(|(f, _, _)| f == a);
            match found {
                Some((f, Arity::Value, ph)) => {
                    let Some(v) = args.get(i + 1) else {
                        die(&format!("{f} needs a value: {f} {ph}"), 2)
                    };
                    // a model is evidence for model comparisons: `--model " "` would record a blank one (an empty value counts as absent)
                    if f.ends_with("model") && !v.is_empty() && v.trim().is_empty() {
                        die(&format!("{}: {f} needs a model name, got only white space: {f} {ph}", spec.verb), 2)
                    }
                    p.vals.push((f.to_string(), v.clone()));
                    i += 2;
                }
                Some((f, Arity::Switch, _)) => {
                    p.switches.push(f.to_string());
                    i += 1;
                }
                None => die(&format!("{}: unknown flag {a}; accepted: {}", spec.verb, accepted(spec)), 2),
            }
        } else if a.starts_with('-') && a.len() > 1 {
            die(&format!("{}: unknown flag {a}; accepted: {}", spec.verb, accepted(spec)), 2)
        } else {
            p.pos.push(a.clone());
            i += 1;
        }
    }
    p
}

/// Rejects positional arguments beyond the ones a verb takes: an unquoted
/// sentence would otherwise be recorded as its first word.
fn at_most(p: &Parsed, n: usize, usage: &str) {
    if p.pos.len() > n {
        let extra: Vec<&str> = p.pos[n..].iter().map(String::as_str).collect();
        die(&format!("unexpected argument(s): {} (quote text that has spaces)\n{usage}", extra.join(" ")), 2)
    }
}

fn count(p: &Parsed, flag: &str) -> Option<Result<u64, String>> {
    p.get(flag).map(|v| {
        if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
            v.parse::<u64>().map_err(|_| format!("{flag} is too large: {v}"))
        } else {
            Err(format!("{flag} must be a non-negative integer, got '{v}'"))
        }
    })
}

/// Required flags all named at once, with what each needs.
fn require(p: &Parsed, verb: &str, needs: &[(&str, &str)], usage: &str) {
    let missing: Vec<&str> = needs.iter().filter(|(f, _)| p.get(f).is_none()).map(|(f, _)| *f).collect();
    if !missing.is_empty() {
        let all: Vec<String> = needs.iter().map(|(f, ph)| format!("{f} {ph}")).collect();
        die(&format!("{verb} needs {}; missing: {}\n{usage}", all.join(" "), missing.join(", ")), 2)
    }
}

fn int_flag(p: &Parsed, flag: &str) -> u64 {
    match count(p, flag) {
        Some(Ok(n)) => n,
        Some(Err(e)) => die(&e, 2),
        None => die(&format!("{flag} is required"), 2),
    }
}

fn one_of(p: &Parsed, flag: &str, allowed: &[&str], default: Option<&str>, note: &str) -> String {
    let v = p.get(flag).or(default.map(String::from)).unwrap_or_default();
    if allowed.contains(&v.as_str()) {
        return v;
    }
    let got = if v.is_empty() { "nothing".to_string() } else { format!("'{v}'") };
    die(&format!("{flag} must be {}{note}, got {got}", allowed.join("|")), 2)
}

// ---- which ledger ----

struct Target {
    jsonl: String,
    md: String,
}

fn repo_root() -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

fn default_dir() -> String {
    match repo_root() {
        Some(r) => format!("{r}/.superpowers/sdd"),
        None => "./.superpowers/sdd".into(),
    }
}

/// `${b%.*}` of the basename: the plan file's name without its last extension.
fn plan_basename(plan: &str) -> String {
    let b = plan.trim_end_matches('/').rsplit('/').next().unwrap_or(plan);
    match b.rfind('.') {
        Some(i) => b[..i].to_string(),
        None => b.to_string(),
    }
}

/// `<dir>/<plan-basename>`, unless `<dir>` already is the plan's directory:
/// `init plans/m1-server.md --dir .superpowers/sdd/m1-server` nested
/// `m1-server/m1-server/` on 2026-10-07 (0.2.0 always appended the name).
fn ledger_dir(dir: &str, base: &str) -> String {
    let trimmed = dir.trim_end_matches('/');
    if !base.is_empty() && Path::new(trimmed).file_name().is_some_and(|n| n.to_string_lossy() == base) {
        return trimmed.to_string();
    }
    format!("{dir}/{base}")
}

/// The ledger of `plan` under `dir`: `ledger_dir`, unless no ledger is there and the plan file sits in
/// `dir` itself, whose own ledger is then the plan's (0.19.0: `init` puts it beside the plan).
fn plan_ledger(dir: &str, plan: &str) -> String {
    let nested = ledger_dir(dir, &plan_basename(plan));
    let own = dir.trim_end_matches('/');
    if !events::exists(&format!("{nested}/progress.jsonl")) && beside(own, plan) && events::exists(&format!("{own}/progress.jsonl")) {
        return own.to_string();
    }
    nested
}

/// The plan file sits directly in `dir`. Seen 2026-10-28: a one-task plan
/// written as `<ws>/plan.md` got its ledger in `<ws>/plan/`, away from the rules and gate.json in `<ws>`.
fn beside(dir: &str, plan: &str) -> bool {
    if !Path::new(plan).is_file() {
        return false;
    }
    let parent = Path::new(plan).parent().map(|p| if p.as_os_str().is_empty() { Path::new(".") } else { p });
    match (parent.and_then(|p| std::fs::canonicalize(p).ok()), std::fs::canonicalize(dir).ok()) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// The ledger directory that `<dir>/current` names, when it is one of `ledgers` (0.19.0: `init` writes it).
fn current(dir: &str, ledgers: &[String]) -> Option<String> {
    let name = std::fs::read_to_string(format!("{dir}/current")).ok()?;
    let d = ledgers.iter().find(|d| Path::new(d).file_name().is_some_and(|n| n.to_string_lossy() == name.trim()))?;
    eprintln!("regesta: using {d}: the ledger the last init started ({}/current)", dir.trim_end_matches('/'));
    Some(d.clone())
}

fn target_in(dir: &str) -> Target {
    Target { jsonl: format!("{dir}/progress.jsonl"), md: format!("{dir}/progress.md") }
}

/// --plan, else REGESTA_PLAN, else the single ledger under --dir.
fn resolve(p: &Parsed) -> Target {
    let dir = p.get("--dir").unwrap_or_else(default_dir);
    let plan = p.get("--plan").or_else(|| std::env::var("REGESTA_PLAN").ok().filter(|s| !s.is_empty()));
    let t = match plan {
        Some(plan) => target_in(&plan_ledger(&dir, &plan)),
        // --dir naming one ledger's own directory.
        None if events::exists(&format!("{dir}/progress.jsonl")) => target_in(dir.trim_end_matches('/')),
        None => {
            let mut matches: Vec<String> = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        let cand = format!("{dir}/{}/progress.jsonl", e.file_name().to_string_lossy());
                        if Path::new(&cand).exists() {
                            matches.push(cand);
                        }
                    }
                }
            }
            matches.sort();
            let dirs: Vec<String> = matches.iter().map(|m| m.trim_end_matches("/progress.jsonl").to_string()).collect();
            match matches.len() {
                0 => die(
                    &format!("no ledger found under {dir}; run 'regesta init <plan-file>' first, or pass --plan/REGESTA_PLAN"),
                    2,
                ),
                1 => {
                    let d = matches[0].trim_end_matches("/progress.jsonl").to_string();
                    target_in(&d)
                }
                _ if marked(&matches).len() == 1 => {
                    let d = marked(&matches).remove(0);
                    eprintln!("regesta: using {d}: the one ledger under {dir} whose plan-path names a plan");
                    target_in(&d)
                }
                _ => match current(&dir, &dirs) {
                    Some(d) => target_in(&d),
                    None => {
                        eprintln!("regesta: ambiguous: multiple ledgers under {dir}:");
                        for m in &matches {
                            eprintln!("regesta:   {m}");
                        }
                        die("specify --plan <plan-file> or set REGESTA_PLAN", 2)
                    }
                },
            }
        }
    };
    if !events::exists(&t.jsonl) {
        die(&format!("no ledger at {}; run 'regesta init' first", t.jsonl), 2)
    }
    t
}

/// The ledger directories (of `<dir>/progress.jsonl` paths) whose superpowers `plan-path` marker
/// names a plan file that exists: right after `init`, the plan being worked on.
fn marked(matches: &[String]) -> Vec<String> {
    let root = repo_root().unwrap_or_default();
    matches
        .iter()
        .map(|m| m.trim_end_matches("/progress.jsonl").to_string())
        .filter(|d| {
            let named = std::fs::read_to_string(format!("{d}/plan-path")).unwrap_or_default();
            let named = named.trim();
            !named.is_empty() && (Path::new(named).is_file() || Path::new(&root).join(named).is_file())
        })
        .collect()
}

fn load(t: &Target) -> Vec<Value> {
    match events::read(&t.jsonl) {
        Ok(mut l) => {
            render::apply_retractions(&mut l.events);
            l.events
        }
        Err(e) => die(&format!("cannot read {}: {e}", t.jsonl), 1),
    }
}

fn render_md(t: &Target) {
    let evs = load(t);
    let md = render::markdown(&evs, &mut render::Staleness::new());
    if let Err(e) = std::fs::write(&t.md, md) {
        die(&format!("cannot write {}: {e}", t.md), 1)
    }
}

fn write(t: &Target, kind: &str, fields: Vec<(&str, Value)>) {
    let rec = events::record(kind, fields);
    if let Err(e) = events::append(&t.jsonl, &rec) {
        die(&format!("cannot append to {}: {e}", t.jsonl), 1)
    }
    render_md(t);
}

fn opt(v: Option<String>) -> Option<Value> {
    v.map(Value::String)
}

fn with(mut fields: Vec<(&'static str, Value)>, extra: &[(&'static str, Option<Value>)]) -> Vec<(&'static str, Value)> {
    for (k, v) in extra {
        if let Some(v) = v {
            fields.push((k, v.clone()));
        }
    }
    fields
}

// ---- verbs ----

use Arity::{Switch, Value as Val};

fn cmd_init(args: &[String]) {
    const U: &str = "usage: regesta init <plan-file> [--dir <path>]   (or --plan <plan-file>)";
    let p = parse(&Spec { verb: "init", flags: &[("--dir", Val, "<path>")] }, args);
    at_most(&p, 1, U);
    // `init --plan <plan-file>` is how every other verb names a plan; take it here too.
    let positional = p.pos.first().cloned().filter(|s| !s.is_empty());
    let plan = match (positional, p.get("--plan")) {
        (Some(a), Some(b)) if a != b => die(&format!("two plan files given: {a} and --plan {b}\n{U}"), 2),
        (Some(a), _) => a,
        (None, Some(b)) => b,
        (None, None) => die(U, 2),
    };
    let dir = p.get("--dir").unwrap_or_else(default_dir);
    let nested = ledger_dir(&dir, &plan_basename(&plan));
    let ldir = match p.get("--dir") {
        Some(d) if beside(&d, &plan) && !events::exists(&format!("{nested}/progress.jsonl")) => d.trim_end_matches('/').to_string(),
        _ => nested,
    };
    let t = target_in(&ldir);
    if events::exists(&t.jsonl) {
        die(&format!("ledger already exists at {}", t.jsonl), 1)
    }
    if let Err(e) = std::fs::create_dir_all(&ldir) {
        die(&format!("cannot create {ldir}: {e}"), 1)
    }
    write(&t, "init", vec![("plan", json!(plan))]);
    // the default for later verbs when several ledgers sit beside this one (0.19.0)
    let abs_ldir = std::path::absolute(&ldir).unwrap_or_default();
    if let (Some(parent), Some(name)) = (abs_ldir.parent(), abs_ldir.file_name())
        && let Err(e) = std::fs::write(parent.join("current"), format!("{}\n", name.to_string_lossy()))
    {
        eprintln!("regesta: cannot write {}/current: {e}", parent.display());
    }
    // Seen 2026-10-07 and 2026-10-20: `--dir <sdd>/<a name that is not the
    // plan's>` nested the ledger one level down, and the next verb looked for it elsewhere.
    if let Some(d) = p.get("--dir").filter(|d| d.trim_end_matches('/') != ldir) {
        eprintln!("regesta: --dir {d} is a parent: the ledger is {ldir} (later verbs: --dir {ldir}, or --plan {plan} --dir {d})");
    }
    println!("{}", t.jsonl);
}

fn cmd_dispatch(args: &[String]) {
    const U: &str = "usage: regesta dispatch <task> --model <name> --worktree <path> --base <sha> [--note \"...\"]\n   or: regesta dispatch --tasks <a,b,...> --model <name> --worktree <path> --base <sha> [--note \"...\"]\n   or: regesta dispatch <task> --round R --model <name> --worktree <path> --base <sha> [--note \"...\"]   (fix round R in its own worktree or from its own base: fix-prompt, gate and rereview-prompt read it)";
    let spec = Spec {
        verb: "dispatch",
        flags: &[
            ("--tasks", Val, "<a,b,...>"),
            ("--round", Val, "R"),
            ("--model", Val, "<name>"),
            ("--worktree", Val, "<path>"),
            ("--base", Val, "<sha>"),
            ("--note", Val, "\"...\""),
        ],
    };
    let p = parse(&spec, args);
    at_most(&p, 1, U);
    let task = p.pos.first().cloned().filter(|s| !s.is_empty());
    let tasks = p.get("--tasks");
    match (&task, &tasks) {
        (Some(_), Some(_)) => die(&format!("{U} (don't pass both a task and --tasks)"), 2),
        (None, None) => die(U, 2),
        _ => {}
    }
    require(&p, "dispatch", &[("--model", "<name>"), ("--worktree", "<path>"), ("--base", "<sha>")], U);
    // A fix round cut into its own worktree beside the next task (2026-11-15): its own record, so the
    // task's dispatch keeps its worktree and base for every verb that reads the task as a whole.
    if let Some(r) = p.get("--round") {
        let Some(task) = task else { die(&format!("--round names one task's fix round, not --tasks\n{U}"), 2) };
        if task == "final" || task == "final-fix" {
            die(&format!("--round is for a task's fix round; the final wave names its worktree with fix-prompt final --base and gate --repo\n{U}"), 2)
        }
        let Some(n) = r.parse::<u64>().ok().filter(|n| *n >= 1) else { die(&format!("--round must be a positive integer, got '{r}'\n{U}"), 2) };
        let t = resolve(&p);
        let fields = vec![
            ("task", json!(task)),
            ("round", json!(n)),
            ("model", json!(p.get("--model"))),
            ("worktree", json!(p.get("--worktree"))),
            ("base", json!(p.get("--base"))),
        ];
        return write(&t, "round", with(fields, &[("note", opt(p.get("--note")))]));
    }
    let t = resolve(&p);
    let who = match tasks {
        Some(ts) => {
            // "2,3," is ["2","3"], "2,,3" is ["2","","3"]: what 0.2.0's tr | jq -R produced.
            let mut parts: Vec<&str> = ts.split(',').collect();
            if ts.ends_with(',') {
                parts.pop();
            }
            ("tasks", json!(parts))
        }
        None => ("task", json!(task)),
    };
    let fields = vec![
        who,
        ("model", json!(p.get("--model"))),
        ("worktree", json!(p.get("--worktree"))),
        ("base", json!(p.get("--base"))),
    ];
    write(&t, "dispatch", with(fields, &[("note", opt(p.get("--note")))]));
}

/// `agent <task> <role> <id>`: the agent a launch returned, recorded after the launch. `dispatch` comes
/// first because `dispatch-prompt` needs its record, so no agent id exists at dispatch time.
fn cmd_agent(args: &[String]) {
    const U: &str = "usage: regesta agent <task> <role> <id> [--model <name>]   (role: implementer, reviewer, rereviewer, fixer, security, ...; --model is required for reviewer, rereviewer and security)";
    let p = parse(&Spec { verb: "agent", flags: &[("--model", Val, "<name>")] }, args);
    at_most(&p, 3, U);
    let [task, role, id] = [0, 1, 2].map(|i| p.pos.get(i).cloned().filter(|s| !s.is_empty()).unwrap_or_else(|| die(U, 2)));
    // a review seat's model is the evidence for model comparisons
    if matches!(role.as_str(), "reviewer" | "rereviewer" | "security") && p.get("--model").is_none() {
        die(&format!("role {role} needs --model: regesta agent <task> <role> <id> --model <m> (the review seat's model is the evidence for model comparisons)"), 2);
    }
    let t = resolve(&p);
    // an implementer runs on the model its task was dispatched with
    let model = p.get("--model").or_else(|| {
        (role == "implementer").then(|| {
            render::dispatch_model(&load(&t), &task)
        })?
    });
    write(&t, "agent", with(vec![("task", json!(task)), ("role", json!(role)), ("id", json!(id))], &[("model", opt(model))]));
}

/// All of stdin, for a `-` argument.
fn read_stdin() -> String {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s).unwrap_or_else(|e| die(&format!("cannot read stdin: {e}"), 2));
    s
}

fn cmd_done(args: &[String]) {
    const U: &str =
        "usage: regesta done <task> --commit <sha> [--tests \"...\"] [--status done|concerns|blocked] [--handback <file|->]";
    let spec = Spec {
        verb: "done",
        flags: &[
            ("--commit", Val, "<sha>"),
            ("--tests", Val, "\"...\""),
            ("--status", Val, "done|concerns|blocked"),
            ("--handback", Val, "<file|->"),
        ],
    };
    let p = parse(&spec, args);
    at_most(&p, 1, U);
    let Some(task) = p.pos.first().cloned().filter(|s| !s.is_empty()) else { die(U, 2) };
    require(&p, "done", &[("--commit", "<sha>")], U);
    let status = one_of(&p, "--status", &["done", "concerns", "blocked"], Some("done"), "");
    let t = resolve(&p);
    // The hand-back becomes the report `review-prompt` reads, unless the implementer wrote one.
    let handback = p.get("--handback").map(|h| {
        let text = if h == "-" {
            read_stdin()
        } else {
            std::fs::read_to_string(&h).unwrap_or_else(|e| die(&format!("--handback {h}: {e}"), 2))
        };
        if text.trim().is_empty() {
            die("the hand-back is empty; nothing recorded", 2)
        }
        text
    });
    let report = Path::new(&t.jsonl).with_file_name(format!("task-{task}-report.md"));
    let stored = handback.map(|text| match std::fs::metadata(&report).map(|m| m.len()) {
        Ok(n) if n > 0 => format!(
            "kept {} ({n} bytes, the implementer's own report); the hand-back was not stored",
            report.display()
        ),
        _ => {
            std::fs::write(&report, &text).unwrap_or_else(|e| die(&format!("{}: {e}", report.display()), 1));
            format!("wrote {} ({} bytes, the hand-back)", report.display(), text.len())
        }
    });
    let fields = vec![("task", json!(task)), ("commit", json!(p.get("--commit"))), ("status", json!(status))];
    write(&t, "done", with(fields, &[("tests", opt(p.get("--tests")))]));
    if let Some(line) = stored {
        println!("{line}");
    }
}

fn cmd_review(args: &[String]) {
    const U: &str = "usage: regesta review <task> --verdict clean|fix --critical N --important N --minor N [--note \"...\"]\n   or: regesta review <task> --handback <file|-> [--verdict clean|fix] [--critical N --important N --minor N] [--note \"...\"]\n   or: regesta review <task> --handback <file|-> --round R [--commits <a>..<b>]   (a re-review: stored and counted; with --commits, its round's fix is recorded)";
    let spec = Spec {
        verb: "review",
        flags: &[
            ("--verdict", Val, "clean|fix"),
            ("--critical", Val, "N"),
            ("--important", Val, "N"),
            ("--minor", Val, "N"),
            ("--note", Val, "\"...\""),
            ("--handback", Val, "<file|->"),
            ("--round", Val, "R"),
            ("--commits", Val, "<a>..<b>"),
        ],
    };
    let p = parse(&spec, args);
    at_most(&p, 1, U);
    if p.get("--commits").is_some() && p.get("--round").is_none() {
        die(&format!("--commits goes with --round: it records the round's fix\n{U}"), 2)
    }
    let Some(task) = p.pos.first().cloned().filter(|s| !s.is_empty()) else { die(U, 2) };
    let handback = p.get("--handback").map(|h| {
        let text = if h == "-" {
            read_stdin()
        } else {
            std::fs::read_to_string(&h).unwrap_or_else(|e| die(&format!("--handback {h}: {e}"), 2))
        };
        if text.trim().is_empty() {
            die("the hand-back is empty; nothing recorded", 2)
        }
        text
    });
    if let Some(r) = p.get("--round") {
        let Some(text) = handback else { die(&format!("--round goes with --handback: it stores a re-review\n{U}"), 2) };
        return rereview(&p, &task, &r, text, U);
    }
    // the reviewer's own file, when it wrote one, is the review; a different hand-back is its summary
    let handback = handback.map(|text| {
        let t = resolve(&p);
        let (path, text, own) = review_text(&t, &format!("task-{task}-review.md"), text);
        (t, path, text, own)
    });
    let read = handback.as_ref().map(|(_, _, text, _)| findings::review_counts(text).or_else(|e| findings::prose_counts(text).ok_or(e)));
    let flag_or_read = |flag: &str, k: usize| match (count(&p, flag), &read) {
        (Some(Ok(n)), _) => n,
        (Some(Err(e)), _) => die(&e, 2),
        (None, Some(Ok(c))) => [c.0, c.1, c.2][k] as u64,
        (None, Some(Err(missing))) => die(
            &format!("cannot read the hand-back's {missing} heading(s); nothing stored or recorded: pass {flag} N (and the other counts) by hand"),
            1,
        ),
        (None, None) => die(&format!("{flag} is required\n{U}"), 2),
    };
    if handback.is_none() {
        require(&p, "review", &[("--verdict", "clean|fix"), ("--critical", "N"), ("--important", "N"), ("--minor", "N")], U);
    }
    let (c, i, m) = (flag_or_read("--critical", 0), flag_or_read("--important", 1), flag_or_read("--minor", 2));
    // The status table prints a `fix` verdict as needs-work(..), so that is the
    // word people reach for (2026-10-07). It is the same verdict: stored as `fix`.
    // From a hand-back without --verdict: fix when anything blocks (2026-11-05).
    let verdict = match p.get("--verdict").as_deref() {
        Some("needs-work") => "fix".to_string(),
        None if handback.is_some() => if c + i > 0 { "fix" } else { "clean" }.to_string(),
        _ => one_of(&p, "--verdict", events::VERDICTS, None, " (needs-work is accepted as fix)"),
    };
    let (t, stored) = match handback {
        Some((t, path, text, own)) => {
            let line = store_review(&path, &text, own);
            (t, Some(line))
        }
        None => (resolve(&p), None),
    };
    let fields = vec![
        ("task", json!(task)),
        ("verdict", json!(verdict)),
        ("critical", json!(c)),
        ("important", json!(i)),
        ("minor", json!(m)),
    ];
    write(&t, "review", with(fields, &[("note", opt(p.get("--note")))]));
    if let Some(line) = stored {
        println!("{line}");
        println!("recorded: review {task} {verdict} (critical {c}, important {i}, minor {m})");
    }
}

/// The text a review is read from: the file in the workspace when one is there (the reviewer wrote its
/// own report, and a different hand-back is only its summary), else the hand-back. `true` = the file.
/// Seen 2026-11-05: `recall handback` (now `gopola handback`) gave the reviewer's prose summary, and
/// 0.19.0 refused it because task-14-review.md, the reviewer's own report, differed.
fn review_text(t: &Target, name: &str, handback: String) -> (std::path::PathBuf, String, bool) {
    let path = Path::new(&t.jsonl).with_file_name(name);
    match std::fs::read_to_string(&path) {
        Ok(old) if !old.trim().is_empty() => (path, old, true),
        _ => (path, handback, false),
    }
}

/// Writes the hand-back unless the text came from the file already there.
fn store_review(path: &Path, text: &str, own: bool) -> String {
    if own {
        return format!("read {} (the file in the workspace; a different hand-back is not stored)", path.display());
    }
    std::fs::write(path, text).unwrap_or_else(|e| die(&format!("{}: {e}", path.display()), 1));
    format!("wrote {} ({} bytes, the hand-back)", path.display(), text.len())
}

/// `review <task> --handback … --round R`: a re-review is stored and counted. `fix` records its
/// round's addressed and open counts, so nothing else is written.
fn rereview(p: &Parsed, task: &str, round: &str, handback: String, usage: &str) {
    if round.is_empty() || !round.bytes().all(|b| b.is_ascii_digit()) {
        die(&format!("--round must be a number, got '{round}'\n{usage}"), 2)
    }
    if let Some(f) = ["--verdict", "--critical", "--important", "--minor", "--note"].into_iter().find(|f| p.get(f).is_some()) {
        die(&format!("{f} cannot go with --round: a re-review's counts go on `regesta fix`\n{usage}"), 2)
    }
    // the final fix wave's re-review is `final`'s, as `rereview-prompt final-fix` names it and `complete` reads it
    let task = if task == "final-fix" { "final" } else { task };
    let is_final = task == "final";
    let t = resolve(p);
    let (path, text, own) = review_text(&t, &format!("task-{task}-rereview-{round}.md"), handback);
    // A hand-back that gives only its counts ("Critical 0, Important 0, Minor 1. Verdict: …") states what is still open
    // and no finding's verdict, so the addressed count is the controller's (2026-11-15: six re-reviews
    // written to a brief that asked for line 1 only were refused, and recorded as reviews of the task by hand).
    let (r, line1) = match findings::rereview_counts(&text) {
        Some(r) => (r, None),
        None => match findings::prose_counts(&text) {
            Some((c, i, m)) => (findings::Rereview { addressed: 0, open: c + i, new_blocking: 0, new_minor: m, on_purpose: 0 }, Some((c, i, m))),
            None => die(&format!("cannot read this re-review ({}): no ADDRESSED verdict, no New Breakage heading and no line that says Critical N, Important N and Minor N; nothing stored", if own { path.display().to_string() } else { "the hand-back".into() }), 1),
        },
    };
    println!("{}", store_review(&path, &text, own));
    match line1 {
        Some((c, i, m)) => println!("read: Critical {c}, Important {i}, Minor {m}, and no finding verdicts, so the addressed count is not stated"),
        None => println!(
            "read: {} addressed, {} not addressed; new: {} Critical/Important, {} Minor",
            r.addressed, r.open, r.new_blocking, r.new_minor
        ),
    }
    let addressed = if line1.is_some() { "<n>".to_string() } else { r.addressed.to_string() };
    // a new Minor is open only when the controller rules it in, so it is named, not counted
    let open = r.open + r.new_blocking;
    let mut evs = load(&t);
    render::apply_retractions(&mut evs);
    // `final`'s fix wave is gated and recorded as `final` or `final-fix`: one task here
    let of_task = |e: &Value| !render::retracted(e) && (review::s(e, "task") == task || (is_final && review::s(e, "task") == "final-fix"));
    let passing = |e: &&Value| of_task(e) && review::kind_of(e) == "gate" && review::s(e, "result") == "pass";
    let gates: Vec<&Value> = evs.iter().filter(passing).collect();
    let n: u64 = round.parse().unwrap_or(0);
    let record = |commits: &str| {
        let fields = vec![
            ("task", json!(task)),
            ("round", json!(n)),
            ("addressed", json!(r.addressed)),
            ("open", json!(open)),
            ("commits", json!(commits)),
        ];
        write(&t, "fix", fields);
        println!("recorded: fix {task} round {round} (addressed {}, open {open}, {commits})", r.addressed);
    };
    if let Some(commits) = p.get("--commits").filter(|_| line1.is_none()) {
        let Some((_, head)) = commits.split_once("..").filter(|(a, b)| !a.is_empty() && b.len() >= 7) else {
            die(&format!("--commits must be <a>..<b> (b at least 7 characters), got '{commits}'"), 2)
        };
        // a round is recorded only over a head the gate passed: the fixer's word that it passed is not enough
        let same = |g: &str| !g.is_empty() && (g.starts_with(head) || head.starts_with(g));
        if !gates.iter().any(|g| same(&review::s(g, "head"))) {
            die(&format!("no passing gate of task {task} at {head}; the round's fix is not recorded (run `regesta gate {task}` first)"), 1)
        }
        return record(&commits);
    }
    // Without --commits (0.21.0) the fix is recorded only from the frozen re-review prompt: a fix record holds the range
    // the re-reviewer read, and only that prompt holds it. It needs one repository and a passing gate at its head, and
    // no new Minor or finding left on purpose that waits for the controller. Seen 2026-11-10:
    // the `next:` line was typed back by hand five times. Guessing the range from the gates (the
    // first build and the review's fix round) recorded wrong ranges in six shapes the two reviews found.
    let same = |a: &str, b: &str| a.len() >= 7 && b.len() >= 7 && (a.starts_with(b) || b.starts_with(a));
    let commits = frozen_range(&t, task, round).filter(|(_, h)| gates.iter().any(|g| same(h, &review::s(g, "head"))));
    let fixed = evs.iter().find(|e| of_task(e) && review::kind_of(e) == "fix" && e.get("round").and_then(Value::as_u64) == Some(n));
    match (commits, fixed) {
        (_, Some(f)) => println!("fix {task} round {round} is already recorded ({}); nothing recorded", review::s(f, "commits")),
        (Some((b, h)), None) if line1.is_none() && r.new_minor == 0 && r.on_purpose == 0 => record(&format!("{b}..{h}")),
        // with no frozen range the line names none: a guess from the gates was wrong for `final` (the re-review of
        // round 2, S4), and the controller types this line back
        (c, None) => println!(
            "next: regesta fix {task} --round {round} --addressed {addressed} --open {open} --commits {}",
            p.get("--commits").or(c.map(|(b, h)| format!("{b}..{h}"))).unwrap_or_else(|| "<a>..<b>".to_string())
        ),
    }
}

/// The range that `rereview-prompt` gave this round's re-reviewer, when it names one repository: from the folder whose
/// `SHA256SUMS` holds the prompt now in the workspace (a prompt deleted and written again froze `-2`, `-3`; the
/// re-review of round 2, S1).
fn frozen_range(t: &Target, task: &str, round: &str) -> Option<(String, String)> {
    let ws = Path::new(&t.jsonl).parent()?;
    let name = format!("task-{task}-rereview-{round}-prompt.md");
    let line = format!("{}  {name}", toolcrates_sha256::hex(&std::fs::read(ws.join(&name)).ok()?));
    let stem = format!("task-{task}-rereview-{round}-prompt-inputs");
    let dir = (1..)
        .map(|k| if k == 1 { ws.join(&stem) } else { ws.join(format!("{stem}-{k}")) })
        .take_while(|d| d.is_dir())
        .find(|d| std::fs::read_to_string(d.join("SHA256SUMS")).is_ok_and(|s| s.lines().any(|l| l == line)))?;
    let j: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("inputs.json")).ok()?).ok()?;
    match j.get("repos")?.as_array()?.as_slice() {
        [r] => Some((review::s(r, "base"), review::s(r, "head"))),
        _ => None,
    }
}

fn cmd_fix(args: &[String]) {
    const U: &str = "usage: regesta fix <task> --round R --addressed N --open N --commits <a>..<b>\n  --round: which fix round this is (1, 2, ...); --addressed: findings fixed in it; --open: findings still open after it";
    let spec = Spec {
        verb: "fix",
        flags: &[("--round", Val, "R"), ("--addressed", Val, "N"), ("--open", Val, "N"), ("--commits", Val, "<a>..<b>")],
    };
    let p = parse(&spec, args);
    at_most(&p, 1, U);
    let Some(task) = p.pos.first().cloned().filter(|s| !s.is_empty()) else { die(U, 2) };
    require(&p, "fix", &[("--round", "R"), ("--addressed", "N"), ("--open", "N"), ("--commits", "<a>..<b>")], U);
    let (r, a, o) = (int_flag(&p, "--round"), int_flag(&p, "--addressed"), int_flag(&p, "--open"));
    let t = resolve(&p);
    write(
        &t,
        "fix",
        vec![
            ("task", json!(task)),
            ("round", json!(r)),
            ("addressed", json!(a)),
            ("open", json!(o)),
            ("commits", json!(p.get("--commits"))),
        ],
    );
}

fn cmd_rule(args: &[String]) {
    const U: &str = "usage: regesta rule \"<decision>\" --why \"<why>\" --cost \"<what it costs if wrong>\" [--task <task>]";
    let spec = Spec {
        verb: "rule",
        flags: &[("--why", Val, "\"<why>\""), ("--cost", Val, "\"<what it costs if wrong>\""), ("--task", Val, "<task>")],
    };
    let p = parse(&spec, args);
    at_most(&p, 1, U);
    let Some(text) = p.pos.first().cloned().filter(|s| !s.is_empty()) else { die(U, 2) };
    require(&p, "rule", &[("--why", "\"<why>\""), ("--cost", "\"<what it costs if wrong>\"")], U);
    let t = resolve(&p);
    let fields = vec![("text", json!(text)), ("why", json!(p.get("--why"))), ("cost", json!(p.get("--cost")))];
    write(&t, "rule", with(fields, &[("task", opt(p.get("--task")))]));
}

fn cmd_defer(args: &[String]) {
    const U: &str = "usage: regesta defer \"<finding>\" [--task <task>]";
    let p = parse(&Spec { verb: "defer", flags: &[("--task", Val, "<task>")] }, args);
    at_most(&p, 1, U);
    let Some(text) = p.pos.first().cloned().filter(|s| !s.is_empty()) else { die(U, 2) };
    let t = resolve(&p);
    write(&t, "defer", with(vec![("text", json!(text))], &[("task", opt(p.get("--task")))]));
}

fn cmd_complete(args: &[String]) {
    const U: &str = "usage: regesta complete <task> [--commits <a>..<b>]   (default: the dispatch base..the last passing gate's head)\n   or: regesta complete <task> --no-commit   (a task that made no commit)";
    let spec = Spec { verb: "complete", flags: &[("--commits", Val, "<a>..<b>"), ("--no-commit", Switch, "")] };
    let p = parse(&spec, args);
    at_most(&p, 1, U);
    let Some(task) = p.pos.first().cloned().filter(|s| !s.is_empty()) else { die(U, 2) };
    let commits = match (p.get("--commits"), p.on("--no-commit")) {
        (Some(_), true) => die(&format!("pass --commits or --no-commit, not both\n{U}"), 2),
        (Some(c), false) => Some(c),
        // the status table's COMMIT column shows this as it is
        (None, true) => Some("—".to_string()),
        (None, false) => None,
    };
    // Seen 2026-09-22: a task marked complete while its cherry-pick was stopped on a conflict.
    for head in ["CHERRY_PICK_HEAD", "MERGE_HEAD"] {
        let stopped = Command::new("git")
            .args(["rev-parse", "-q", "--verify", head])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if stopped {
            die(&format!("{head} exists: finish or abort the {} first; nothing recorded", if head == "MERGE_HEAD" { "merge" } else { "cherry-pick" }), 1)
        }
    }
    let t = resolve(&p);
    // A stored re-review's round is recorded before the task completes (0.21.0). Seen 2026-11-10:
    // `complete` ran before the round's `fix`, and the late `fix` showed the task `in-review` again.
    {
        let mut evs = load(&t);
        render::apply_retractions(&mut evs);
        let stem = if task == "final-fix" { "final" } else { task.as_str() };
        let fix_of = |e: &Value| match review::s(e, "task").as_str() {
            "final" | "final-fix" => stem == "final",
            other => other == task,
        };
        let fixed = |r: u64| evs.iter().any(|e| !render::retracted(e) && review::kind_of(e) == "fix" && fix_of(e) && e.get("round").and_then(Value::as_u64) == Some(r));
        let ws = Path::new(&t.jsonl).parent().map(Path::to_path_buf).unwrap_or_default();
        let prefix = format!("task-{stem}-rereview-");
        let mut rounds: Vec<u64> = std::fs::read_dir(&ws)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok()?.file_name().to_str()?.strip_prefix(&prefix)?.strip_suffix(".md")?.parse().ok())
            .collect();
        rounds.sort();
        if let Some(r) = rounds.into_iter().find(|r| !fixed(*r)) {
            let file = ws.join(format!("{prefix}{r}.md"));
            die(
                &format!(
                    "complete: {} has no fix record for round {r}; record it first: `regesta review {task} --handback {} --round {r}` (it records the fix from the round's frozen prompt, else prints the line), or `regesta fix {task} --round {r} --addressed A --open O --commits <a>..<b>`; nothing recorded",
                    file.display(),
                    file.display()
                ),
                1,
            )
        }
    }
    // Without --commits (0.14.0): the dispatch record's base to the last passing gate's head, as gate finds them.
    let commits = commits.unwrap_or_else(|| {
        let mut evs = load(&t);
        // `final` has no dispatch record (0.16.1): the whole branch, from the plan's first dispatch base to the
        // last passing final gate's head, as `gate final` finds its repositories. Seen twice (2026-11-02, 11-03).
        if (task == "final" || task == "final-fix") && latest(&evs, "dispatch", &task, "base").is_none() {
            render::apply_retractions(&mut evs);
            let workspace = std::path::absolute(t.jsonl.trim_end_matches("/progress.jsonl")).unwrap_or_default();
            let repos = review::plan_repos(&evs, &review::find_root(&workspace.to_string_lossy()));
            return match repos.as_slice() {
                [r] => match &r.final_head {
                    Some(h) => {
                        eprintln!("regesta: complete: commits {}..{h}, from the plan's first dispatch base and the last passing {task} gate", r.base);
                        format!("{}..{h}", r.base)
                    }
                    None => die(&format!("complete: no --commits, and task {task} has no passing {task} gate record in {}; pass --commits <a>..<b>\n{U}", r.path), 2),
                },
                [] => die(&format!("complete: no --commits, and the plan has no dispatch record with an existing worktree to start from; pass --commits <a>..<b>\n{U}"), 2),
                _ => die(&format!("complete: no --commits, and the plan was dispatched to {} repositories; pass --commits <a>..<b>\n{U}", repos.len()), 2),
            };
        }
        match (latest(&evs, "dispatch", &task, "base"), latest(&evs, "gate", &task, "head")) {
            (Some(b), Some(h)) => {
                eprintln!("regesta: complete: commits {b}..{h}, from the dispatch record and the last passing gate");
                format!("{b}..{h}")
            }
            (b, _) => die(
                &format!(
                    "complete: no --commits, and task {task} has no {} to take them from; pass --commits <a>..<b> or --no-commit\n{U}",
                    if b.is_none() { "dispatch record" } else { "passing gate record" }
                ),
                2,
            ),
        }
    });
    write(&t, "complete", vec![("task", json!(task)), ("commits", json!(commits))]);
}

fn cmd_status(args: &[String]) {
    let p = parse(&Spec { verb: "status", flags: &[("--json", Switch, "")] }, args);
    at_most(&p, 0, "usage: regesta status [--json]");
    let evs = load(&resolve(&p));
    if p.on("--json") {
        print!("{}", render::status_json(&evs));
    } else {
        print!("{}", render::status_table(&evs));
    }
}

fn cmd_rulings(args: &[String]) {
    let p = parse(&Spec { verb: "rulings", flags: &[("--markdown", Switch, "")] }, args);
    at_most(&p, 0, "usage: regesta rulings [--markdown]");
    print!("{}", render::rulings(&load(&resolve(&p))));
}

fn cmd_deferred(args: &[String]) {
    const U: &str = "usage: regesta deferred [--open] [--markdown]\n   or: regesta deferred --plans <plan-file|glob> [--plans ...] [--open]\n   or: regesta deferred --verdicts <review.md> [--verdicts ...] [--board | --apply]   (the `D<n>: closed|gone|may stay|open — <why> (<file:line>)` lines of final reviews)";
    let spec = Spec {
        verb: "deferred",
        flags: &[
            ("--open", Switch, ""),
            ("--markdown", Switch, ""),
            ("--plans", Val, "<plan-file|glob>"),
            ("--verdicts", Val, "<review.md>"),
            ("--board", Switch, ""),
            ("--apply", Switch, ""),
        ],
    };
    let p = parse(&spec, args);
    let open = p.on("--open");
    let reviews: Vec<String> = p.vals.iter().filter(|(f, _)| f == "--verdicts").map(|(_, v)| v.clone()).collect();
    if reviews.is_empty() && (p.on("--board") || p.on("--apply")) {
        die(&format!("--board and --apply go with --verdicts\n{U}"), 2)
    }
    if !reviews.is_empty() {
        if p.get("--plans").is_some() {
            die(&format!("pass --plans or --verdicts, not both\n{U}"), 2)
        }
        // An unquoted glob arrives already expanded by the shell: `--verdicts a.md b.md c.md`.
        let files: Vec<String> = reviews.iter().chain(p.pos.iter()).cloned().collect();
        return verdicts::run(&p, &files);
    }
    let patterns: Vec<String> = p.vals.iter().filter(|(f, _)| f == "--plans").map(|(_, v)| v.clone()).collect();
    if patterns.is_empty() {
        at_most(&p, 0, U);
        print!("{}", render::deferred(&load(&resolve(&p)), open));
        return;
    }
    if p.get("--plan").is_some() {
        die(&format!("pass --plan or --plans, not both\n{U}"), 2)
    }
    // An unquoted glob arrives already expanded by the shell: `--plans a.md b.md c.md`.
    let mut plans: Vec<String> = Vec::new();
    for pat in patterns.iter().chain(p.pos.iter()) {
        let found = glob::expand(pat);
        if found.is_empty() || !Path::new(&found[0]).is_file() {
            die(&format!("--plans {pat} names no plan file"), 2)
        }
        for f in found {
            if !plans.contains(&f) {
                plans.push(f);
            }
        }
    }
    let dir = p.get("--dir").unwrap_or_else(default_dir);
    let mut missing = false;
    let mut out = String::new();
    for (i, plan) in plans.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&format!("## {} ({plan})\n\n", plan_title(plan)));
        let t = target_in(&plan_ledger(&dir, plan));
        if !events::exists(&t.jsonl) {
            eprintln!("regesta: no ledger for {plan} at {}", t.jsonl);
            out.push_str(&format!("(no ledger at {})\n", t.jsonl));
            missing = true;
            continue;
        }
        let body = render::deferred(&load(&t), open);
        out.push_str(if !body.is_empty() {
            &body
        } else if open {
            "(no open deferrals)\n"
        } else {
            "(no deferrals)\n"
        });
    }
    print!("{out}");
    if missing {
        exit(1)
    }
}

/// A plan's first `# ` heading, or its file name when it has none.
fn plan_title(plan: &str) -> String {
    std::fs::read_to_string(plan)
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("# ").map(|h| h.trim().to_string())))
        .unwrap_or_else(|| plan_basename(plan))
}

/// Appends a resolution for deferral `n` (as `deferred` numbers it). Earlier
/// lines are never rewritten; `deferred` reads the resolution beside the
/// deferral, and `deferred --open` leaves it out.
fn cmd_resolve(args: &[String]) {
    const U: &str = "usage: regesta resolve <n> \"<how>\"   (n: the deferral's number in `regesta deferred`)";
    let p = parse(&Spec { verb: "resolve", flags: &[] }, args);
    at_most(&p, 2, U);
    let (Some(n), Some(how)) = (p.pos.first(), p.pos.get(1).filter(|s| !s.is_empty())) else { die(U, 2) };
    let t = resolve(&p);
    let evs = load(&t);
    let list = render::deferrals(&evs);
    let range = if list.is_empty() { "none".to_string() } else { format!("1-{}", list.len()) };
    let n: usize = match n.parse() {
        Ok(k) if k >= 1 && k <= list.len() => k,
        _ => die(&format!("no deferral {n} in {}; this ledger has {} ({range})", t.jsonl, list.len()), 2),
    };
    let d = &list[n - 1];
    if let Some(prev) = &d.resolved {
        die(&format!("deferral {n} is already resolved: {prev}"), 1)
    }
    write(&t, "resolve", vec![("n", json!(n)), ("how", json!(how)), ("text", d.text.clone())]);
    print!("{}", render::deferral_line(&render::Deferral { n, text: d.text.clone(), resolved: Some(how.clone()), retracted: d.retracted }));
}

/// Appends a `retract` naming one earlier record by its `ts` (and `--kind` when several share it).
/// Readers then leave that record out of the status table and mark it `[retracted]` elsewhere.
/// To amend a record, retract it and record it again.
fn cmd_retract(args: &[String]) {
    const U: &str = "usage: regesta retract <ts> [--kind <kind>]   (ts as the record and progress.md's Log show it)";
    let p = parse(&Spec { verb: "retract", flags: &[("--kind", Val, "<kind>")] }, args);
    at_most(&p, 1, U);
    let Some(ts) = p.pos.first().cloned().filter(|s| !s.is_empty()) else { die(U, 2) };
    let t = resolve(&p);
    let evs = load(&t);
    let want = p.get("--kind");
    let hits: Vec<&Value> = evs
        .iter()
        .filter(|e| e["ts"] == json!(ts) && e["kind"] != json!("retract"))
        .filter(|e| want.as_ref().is_none_or(|k| e["kind"] == json!(k)))
        .collect();
    let kinds: Vec<String> = hits.iter().map(|e| e["kind"].as_str().unwrap_or("?").to_string()).collect();
    match hits.as_slice() {
        [] => die(&format!("no record at {ts}{} in {}", want.map(|k| format!(" of kind {k}")).unwrap_or_default(), t.jsonl), 2),
        [e] if render::retracted(e) => die(&format!("the {} record at {ts} is already retracted", kinds[0]), 1),
        [_] => write(&t, "retract", vec![("target_ts", json!(ts)), ("target_kind", json!(kinds[0]))]),
        _ if kinds.iter().all(|k| *k == kinds[0]) => {
            die(&format!("{} {} records at {ts}: retract cannot tell them apart", hits.len(), kinds[0]), 2)
        }
        _ => die(&format!("{} records at {ts} ({}); name one with --kind", hits.len(), kinds.join(", ")), 2),
    }
}

fn cmd_protocol(args: &[String]) {
    const U: &str = "usage: regesta protocol <file> --step N --result pass|fail|skip|blocked --device \"...\" --build <sha> [--note \"...\"]\n   or: regesta protocol status [--json]\n   or: regesta protocol where [<file>] [--json]";
    let spec = Spec {
        verb: "protocol",
        flags: &[
            ("--step", Val, "N"),
            ("--result", Val, "pass|fail|skip|blocked"),
            ("--device", Val, "\"...\""),
            ("--build", Val, "<sha>"),
            ("--note", Val, "\"...\""),
            ("--json", Switch, ""),
        ],
    };
    let p = parse(&spec, args);
    let first = p.pos.first().cloned().unwrap_or_default();
    let record_flags = ["--step", "--result", "--device", "--build", "--note"];
    if first == "status" || first == "where" {
        if let Some((f, _)) = p.vals.iter().find(|(f, _)| record_flags.contains(&f.as_str())) {
            die(&format!("protocol {first}: {f} records a step; {first} only reads (accepted: --json --plan <plan-file> --dir <path>)"), 2)
        }
        let mut st = render::Staleness::new();
        if first == "status" {
            at_most(&p, 1, U);
            let evs = load(&resolve(&p));
            if p.on("--json") {
                print!("{}", render::protocol_status_json(&evs, &mut st));
            } else {
                print!("{}", render::protocol_status(&evs, &mut st));
            }
        } else {
            at_most(&p, 2, U);
            let t = resolve(&p);
            let f = p.pos.get(1).cloned().unwrap_or_default();
            let v = render::where_value(&load(&t), &f);
            if v.as_array().is_none_or(|a| a.is_empty()) {
                if !f.is_empty() {
                    die(&format!("no protocol rows recorded for {f}"), 1)
                }
                die(&format!("no protocol rows recorded in {}", t.jsonl), 1)
            }
            if p.on("--json") {
                println!("{}", jq::pretty(&v));
            } else {
                print!("{}", render::where_text(&v));
            }
        }
        return;
    }
    if p.on("--json") {
        die("protocol <file>: --json is for `protocol status` and `protocol where`", 2)
    }
    at_most(&p, 1, U);
    let Some(file) = p.pos.first().cloned().filter(|s| !s.is_empty()) else { die(U, 2) };
    require(
        &p,
        "protocol",
        &[("--step", "N"), ("--result", "pass|fail|skip|blocked"), ("--device", "\"...\""), ("--build", "<sha>")],
        U,
    );
    let step = int_flag(&p, "--step");
    let result = one_of(&p, "--result", events::RESULTS, None, "");
    let t = resolve(&p);
    let fields = vec![
        ("file", json!(file)),
        ("step", json!(step)),
        ("result", json!(result)),
        ("device", json!(p.get("--device"))),
        ("build", json!(p.get("--build"))),
    ];
    write(&t, "protocol", with(fields, &[("note", opt(p.get("--note")))]));
}

// ---- gate ----

/// stdout of `git -C <repo> <args>`, or git's complaint.
fn git_in(repo: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// The ledger directory gate would record into, if one can be named without
/// failing: unlike `resolve`, a missing ledger is not an error, and nothing is created.
fn gate_dir(p: &Parsed) -> Option<String> {
    let dir = p.get("--dir").unwrap_or_else(default_dir);
    let plan = p.get("--plan").or_else(|| std::env::var("REGESTA_PLAN").ok().filter(|s| !s.is_empty()));
    if let Some(plan) = plan {
        return Some(plan_ledger(&dir, &plan));
    }
    if events::exists(&format!("{dir}/progress.jsonl")) {
        return Some(dir.trim_end_matches('/').to_string());
    }
    let mut found = ledgers_under(&dir);
    match found.len() {
        1 => found.pop(),
        _ => current(&dir, &found),
    }
}

/// Where gate's config comes from: `--config`; else the named plan's ledger directory's
/// gate.json (`gdir` when --plan/REGESTA_PLAN is set); else an explicit `--dir D`'s own
/// gate.json, with or without a plan named; else the gate.json of the one ledger `gate_dir`
/// discovered. Err is the stderr warning when no file was found. Seen 2026-10-11: tying
/// config to the recording directory silently skipped every configured check, and in
/// review a plan named through REGESTA_PLAN hid `--dir D`'s gate.json the same way.
fn gate_config_path(p: &Parsed, gdir: &Option<String>) -> Result<String, String> {
    if let Some(path) = p.get("--config") {
        return Ok(path);
    }
    let plan = p.get("--plan").or_else(|| std::env::var("REGESTA_PLAN").ok().filter(|s| !s.is_empty()));
    let dir = p.get("--dir").map(|d| d.trim_end_matches('/').to_string());
    let order = if plan.is_some() { [gdir.clone(), dir] } else { [dir, gdir.clone()] };
    let mut tried: Vec<String> = Vec::new();
    for d in order.into_iter().flatten() {
        let f = format!("{d}/gate.json");
        if Path::new(&f).is_file() {
            return Ok(f);
        }
        if !tried.contains(&d) {
            tried.push(d);
        }
    }
    let tried = if tried.is_empty() { "none".to_string() } else { tried.join(", ") };
    let mut msg = format!("regesta: gate: no gate.json found (tried: {tried}) and no --config: only built-in checks ran");
    if plan.is_none() && gdir.is_none() {
        let scan = p.get("--dir").unwrap_or_else(default_dir);
        let n = ledgers_under(&scan).len();
        if n > 1 {
            msg.push_str(&format!(" ({n} ledgers under {}; name one with --plan)", scan.trim_end_matches('/')));
        }
    }
    Err(msg)
}

/// The ledger directories directly under `dir` (each holding a progress.jsonl), sorted.
fn ledgers_under(dir: &str) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| format!("{dir}/{}", e.file_name().to_string_lossy()))
        .filter(|d| Path::new(&format!("{d}/progress.jsonl")).exists())
        .collect();
    found.sort();
    found
}

/// Runs `cmd` through `sh -c` with stderr folded into stdout; (exit code, output).
fn run_shell(cmd: &str, dir: &str) -> (Option<i32>, String) {
    match Command::new("sh")
        .arg("-c")
        .arg(format!("{{ {cmd}\n}} 2>&1"))
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
    {
        Ok(o) => (o.status.code(), String::from_utf8_lossy(&o.stdout).to_string()),
        Err(e) => (None, format!("cannot run sh in {dir}: {e}")),
    }
}

fn gate_item(name: &str, ok: bool, text: String) -> gate::Item {
    gate::Item { name: name.into(), ok, text, exit: None, shown: None, tail: Vec::new() }
}

fn short_sha(repo: &str, rev: &str, what: &str) -> String {
    match git_in(repo, &["rev-parse", "--short", &format!("{rev}^{{commit}}")]) {
        Ok(s) => s.trim().to_string(),
        Err(e) => die(&format!("gate: cannot resolve {what} '{rev}' in {repo}: {e}"), 2),
    }
}

/// A record of `kind` that names `task`, alone or in a `--tasks` batch.
fn names_task(e: &Value, kind: &str, task: &str) -> bool {
    e.get("kind").and_then(Value::as_str) == Some(kind)
        && (e.get("task").and_then(Value::as_str) == Some(task)
            || e.get("tasks").and_then(Value::as_array).is_some_and(|a| a.iter().any(|x| x.as_str() == Some(task))))
}

/// The base for a gate run without --base (0.12.0): the head of the task's latest passing
/// gate record (a fix round's base), else the base of its latest dispatch record; with its source.
fn gate_base(gdir: &Option<String>, task: &str) -> Option<(String, &'static str)> {
    let jsonl = gdir.as_ref().map(|d| format!("{d}/progress.jsonl")).filter(|j| events::exists(j))?;
    let mut l = events::read(&jsonl).ok()?;
    render::apply_retractions(&mut l.events);
    // a fix round in its own worktree starts at its own base; a gate that passed in the round moves it on (0.26.0)
    if let Some(at) = review::round_record(&l.events, task) {
        return Some(match latest(&l.events[at..], "gate", task, "head") {
            Some(h) => (h, "the last passing gate of the fix round"),
            None => (review::s(&l.events[at], "base"), "the fix round's record (dispatch --round)"),
        });
    }
    latest(&l.events, "gate", task, "head")
        .map(|b| (b, "the last passing gate"))
        .or_else(|| latest(&l.events, "dispatch", task, "base").map(|b| (b, "the dispatch record")))
}

/// `field` of the latest live record of `kind` that names `task`; a gate record counts only when it passed.
fn latest(evs: &[Value], kind: &str, task: &str, field: &str) -> Option<String> {
    evs.iter()
        .rev()
        .filter(|e| !render::retracted(e))
        .find(|e| names_task(e, kind, task) && (kind != "gate" || e.get("result").and_then(Value::as_str) == Some("pass")))
        .and_then(|e| e.get(field).and_then(Value::as_str))
        .map(str::to_string)
}

/// Where the task's workspace is when it is not here: a ledger in another worktree of this repo
/// whose dispatch record names the task (0.14.0). Seen 2026-10-22: gate run
/// from the main checkout said "no dispatch record"; the workspace was in the worktree.
fn workspace_elsewhere(p: &Parsed, task: &str) -> String {
    let plan = p.get("--plan").or_else(|| std::env::var("REGESTA_PLAN").ok().filter(|s| !s.is_empty()));
    let here = repo_root().unwrap_or_default();
    let list = git_in(".", &["worktree", "list", "--porcelain"]).unwrap_or_default();
    let mut found: Vec<String> = Vec::new();
    for wt in list.lines().filter_map(|l| l.strip_prefix("worktree ")).filter(|w| *w != here) {
        for d in ledgers_under(&format!("{wt}/.superpowers/sdd")) {
            let named = plan.as_ref().is_none_or(|pl| d.ends_with(&format!("/{}", plan_basename(pl))));
            let records = events::read(&format!("{d}/progress.jsonl")).map(|l| l.events).unwrap_or_default();
            if named && records.iter().any(|e| names_task(e, "dispatch", task)) {
                found.push(d);
            }
        }
    }
    match found.as_slice() {
        [] => String::new(),
        [d] => format!("; task {task}'s workspace is {d}: run gate in that worktree, or pass --dir {d}"),
        _ => format!("; task {task} is dispatched in {} workspaces: {}; pass --dir <one>", found.len(), found.join(", ")),
    }
}

/// The worktree of the task's latest dispatch record, for a gate run without --repo.
fn gate_worktree(p: &Parsed, gdir: &Option<String>, task: &str) -> String {
    let jsonl = gdir.as_ref().map(|d| format!("{d}/progress.jsonl")).filter(|j| events::exists(j));
    let mut evs = jsonl.as_ref().and_then(|j| events::read(j).ok()).map(|l| l.events).unwrap_or_default();
    let dispatch = evs.iter().rev().find(|e| names_task(e, "dispatch", task)).cloned();
    let none = |why: &str| -> String { die(&format!("gate: no --repo and no dispatch record for task {task}{why}; pass --repo <path>{}", workspace_elsewhere(p, task)), 2) };
    let Some(j) = jsonl else { return none("") };
    let workspace = std::path::absolute(j.trim_end_matches("/progress.jsonl")).unwrap_or_default();
    let root = review::find_root(&workspace.to_string_lossy());
    render::apply_retractions(&mut evs);
    if let Some(at) = review::round_record(&evs, task) {
        let w = review::worktree_of(&evs[at], &root);
        eprintln!("regesta: gate: worktree {w} from fix round {}'s record", evs[at].get("round").and_then(Value::as_u64).unwrap_or(0));
        return w;
    }
    if let Some(d) = dispatch {
        return review::worktree_of(&d, &root);
    }
    if task != "final" && task != "final-fix" {
        return none("");
    }
    // `final` has no dispatch record of its own (0.24.0): the one worktree that every dispatch of the plan used.
    // Seen 2026-11-11: `gate final --base <sha>` refused after five tasks went to one worktree.
    render::apply_retractions(&mut evs);
    let mut trees: Vec<String> = evs
        .iter()
        .filter(|e| review::kind_of(e) == "dispatch" && !render::retracted(e) && !names_task(e, "dispatch", "final") && !names_task(e, "dispatch", "final-fix"))
        .map(|e| review::worktree_of(e, &root))
        .collect();
    trees.sort();
    trees.dedup();
    match trees.as_slice() {
        [w] => {
            eprintln!("regesta: gate: worktree {w} from the plan's dispatch records (every dispatch used it)");
            w.clone()
        }
        [] => none(""),
        many => none(&format!(", and the plan's dispatches used {} worktrees ({})", many.len(), many.join(", "))),
    }
}

fn cmd_gate(args: &[String]) {
    const U: &str = "usage: regesta gate <task> [--base <sha>] [--head <ref>] [--repo <path>] [--plan <plan-file>] [--dir <path>] [--config <gate.json>] [--check NAME=CMD]... [--port N]... [--trailer] [--json] [--max-fails N]";
    let spec = Spec {
        verb: "gate",
        flags: &[
            ("--max-fails", Val, "N"),
            ("--base", Val, "<sha>"),
            ("--head", Val, "<ref>"),
            ("--repo", Val, "<path>"),
            ("--config", Val, "<gate.json>"),
            ("--check", Val, "NAME=CMD"),
            ("--port", Val, "N"),
            ("--trailer", Switch, ""),
            ("--json", Switch, ""),
        ],
    };
    let p = parse(&spec, args);
    at_most(&p, 1, U);
    let Some(task) = p.pos.first().cloned().filter(|s| !s.is_empty()) else { die(U, 2) };
    let gdir = gate_dir(&p);
    // A cap on retries that the ledger counts, not the agent (2026-11-06: `regesta rounds` asked a fixer to
    // retry "twice at most", and only the agent's own word held it there).
    if let Some(v) = p.get("--max-fails") {
        let Some(max) = v.parse::<usize>().ok().filter(|n| *n >= 1) else { die(&format!("--max-fails must be a positive integer, got '{v}'"), 2) };
        let jsonl = gdir.as_ref().map(|d| format!("{d}/progress.jsonl")).filter(|j| events::exists(j));
        let mut evs = jsonl.as_ref().and_then(|j| events::read(j).ok()).map(|l| l.events).unwrap_or_default();
        render::apply_retractions(&mut evs);
        let gates: Vec<&serde_json::Value> = evs
            .iter()
            .filter(|e| review::kind_of(e) == "gate" && review::s(e, "task") == task && !render::retracted(e))
            .collect();
        let since = gates.iter().rposition(|g| review::s(g, "result") == "pass").map_or(0, |i| i + 1);
        let fails = gates[since..].iter().filter(|g| review::s(g, "result") == "fail").count();
        if fails >= max {
            println!("gate {task} REFUSED · {fails} failing gate(s) since the last pass, the limit is {max}: stop and hand back");
            std::process::exit(1)
        }
    }
    // `gate final` with nothing named gates each repository the plan's tasks were dispatched to (0.15.0):
    // from its last passing final gate, else its tasks' last passing gate. Seen 2026-10-26:
    // a plan's final fix wave needed `--repo` and `--base` for each of two repos.
    let mut runs: Vec<(String, String, String)> = Vec::new();
    let named = ["--repo", "--base", "--head"].iter().any(|f| p.get(f).is_some());
    if (task == "final" || task == "final-fix") && !named {
        let jsonl = gdir.as_ref().map(|d| format!("{d}/progress.jsonl")).filter(|j| events::exists(j));
        let mut evs = jsonl.as_ref().and_then(|j| events::read(j).ok()).map(|l| l.events).unwrap_or_default();
        render::apply_retractions(&mut evs);
        // a dispatch record that names the final task itself keeps the 0.14.0 path
        if latest(&evs, "dispatch", &task, "worktree").is_none() && !evs.is_empty() {
            let workspace = std::path::absolute(jsonl.unwrap_or_default().trim_end_matches("/progress.jsonl")).unwrap_or_default();
            let repos = review::plan_repos(&evs, &review::find_root(&workspace.to_string_lossy()));
            let several = repos.len() > 1;
            for r in repos {
                let mut base = r.final_head.clone().or(r.head.clone()).unwrap_or(r.base.clone());
                // A rerun with nothing new since that gate passed gates its range again (0.19.0), so one repo's
                // failure does not leave the other at `no commits since base`.
                let at = |rev: &str| git_in(&r.path, &["rev-parse", &format!("{rev}^{{commit}}")]).ok();
                if let Some(from) = r.gated_from.clone().filter(|_| at(&base).is_some() && at(&base) == at("HEAD")) {
                    eprintln!("regesta: gate: {}: nothing new since its gate passed at {base}; gating {from}..{base} again", r.path);
                    base = from;
                }
                let label = if several { format!("{task} {}", r.name) } else { task.clone() };
                runs.push((r.path, base, label));
            }
        }
    }
    if runs.is_empty() {
        let base = match p.get("--base") {
            Some(b) => b,
            None => match gate_base(&gdir, &task) {
                Some((b, source)) => {
                    eprintln!("regesta: gate: base {b} from {source}");
                    b
                }
                None => die(
                    &format!(
                        "gate: no --base, and task {task} has no passing gate record and no dispatch record to take it from; pass --base <sha>{}\n{U}",
                        workspace_elsewhere(&p, &task)
                    ),
                    2,
                ),
            },
        };
        let repo = p.get("--repo").unwrap_or_else(|| gate_worktree(&p, &gdir, &task));
        runs.push((repo, base, task.clone()));
    } else {
        for (repo, base, _) in &runs {
            eprintln!("regesta: gate: {repo} from {base}, from the plan's dispatch and gate records");
        }
    }

    // Config is resolved apart from recording (0.4.1): a named directory's gate.json is
    // read even where no progress.jsonl exists. Flags append.
    let mut cfg = match gate_config_path(&p, &gdir) {
        Ok(path) => match std::fs::read_to_string(&path) {
            Ok(t) => gate::parse_config(&t).unwrap_or_else(|e| die(&format!("{path}: {e}"), 2)),
            Err(e) => die(&format!("cannot read {path}: {e}"), 2),
        },
        Err(warning) => {
            if !p.vals.iter().any(|(f, _)| f == "--check") {
                eprintln!("{warning}");
            }
            gate::Config::default()
        }
    };
    let ports: Vec<u16> = p
        .vals
        .iter()
        .filter(|(f, _)| f == "--port")
        .map(|(_, v)| v.parse().unwrap_or_else(|_| die(&format!("--port must be a port number, got '{v}'"), 2)))
        .collect();
    let checks: Vec<gate::Check> = p
        .vals
        .iter()
        .filter(|(f, _)| f == "--check")
        .map(|(_, v)| gate::parse_check_flag(v).unwrap_or_else(|e| die(&e, 2)))
        .collect();
    cfg.merge(p.on("--trailer"), &ports, checks);
    // `{scratch}` is set once in the config, `{plan}` is the plan's absolute path (0.19.0), so a config
    // copied between plans or run in a second repo names the right files.
    if let Some(c) = cfg.checks.iter().find(|c| c.cmd.contains("{scratch}") && cfg.scratch.is_none()) {
        die(&format!("gate: check {} names {{scratch}}, and the config sets no \"scratch\"", c.name), 2)
    }
    if let Some(c) = cfg.checks.iter().find(|c| c.cmd.contains("{plan}")) {
        let jsonl = gdir.as_ref().map(|d| format!("{d}/progress.jsonl")).filter(|j| events::exists(j));
        let evs = jsonl.as_ref().and_then(|j| events::read(j).ok()).map(|l| l.events).unwrap_or_default();
        let root = gdir.as_ref().and_then(|d| review::find_root(&review::abs(d))).or_else(repo_root);
        let plan = review::locate_plan(&p, &evs, &root).unwrap_or_else(|e| die(&format!("gate: check {} names {{plan}}: {e}", c.name), 2));
        let plan = plan.to_string_lossy().to_string();
        for c in &mut cfg.checks {
            c.cmd = c.cmd.replace("{plan}", &plan);
        }
    }
    let scratch = cfg.scratch.clone().unwrap_or_default();
    for c in &mut cfg.checks {
        c.cmd = c.cmd.replace("{scratch}", &scratch);
    }

    let mut pass = true;
    let mut results: Vec<Value> = Vec::new();
    for (repo, base, label) in &runs {
        let (ok, v) = gate_one(&p, &cfg, &gdir, &task, label, repo, base);
        pass &= ok;
        results.push(v);
    }
    if p.on("--json") {
        let v = if results.len() == 1 { results.remove(0) } else { Value::Array(results) };
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    }
    exit(if pass { 0 } else { 1 })
}

/// One gate run in one repository: prints its verdict line (unless `--json`), records it, and
/// returns whether it passed and its `--json` object. `label` names the task in the verdict line.
fn gate_one(p: &Parsed, cfg: &gate::Config, gdir: &Option<String>, task: &str, label: &str, repo: &str, base: &str) -> (bool, Value) {
    let head = short_sha(repo, &p.get("--head").unwrap_or_else(|| "HEAD".into()), "--head");
    // A task that creates its repo starts from the empty tree (0.14.0). Its short hash resolves only
    // where the object is stored, so `{base}` gets all 40 characters; the log is every commit of HEAD.
    let (base, base_arg, log_range) = if base == "root" {
        let tree = git_in(repo, &["hash-object", "-t", "tree", "/dev/null"])
            .unwrap_or_else(|e| die(&format!("gate: cannot compute the empty tree in {repo}: {e}"), 2));
        ("root".to_string(), tree.trim().to_string(), head.clone())
    } else {
        let b = short_sha(repo, base, "--base");
        (b.clone(), b.clone(), format!("{b}..{head}"))
    };
    let range = format!("{base}..{head}");
    let mut items: Vec<gate::Item> = Vec::new();
    let mut commits = 0usize;
    let mut trailers: Vec<String> = Vec::new();

    // tree
    match git_in(repo, &["status", "--porcelain"]) {
        Ok(s) => {
            let n = s.lines().filter(|l| !l.trim().is_empty()).count();
            items.push(if n == 0 {
                gate_item("tree", true, "tree clean".into())
            } else {
                gate_item("tree", false, format!("tree dirty ({n} entries)"))
            });
        }
        Err(e) => items.push(gate_item("tree", false, format!("tree FAIL ({e})"))),
    }
    // commits
    match git_in(repo, &["log", "--format=%h", &log_range]) {
        Ok(s) => {
            commits = s.lines().filter(|l| !l.trim().is_empty()).count();
            items.push(match commits {
                0 => gate_item("commits", false, "no commits since base".into()),
                1 => gate_item("commits", true, format!("1 commit {range}")),
                n => gate_item("commits", true, format!("{n} commits {range}")),
            });
        }
        Err(e) => items.push(gate_item("commits", false, format!("commits FAIL ({e})"))),
    }
    // trailer
    if cfg.trailer {
        let fmt = "--format=%H%x1f%(trailers:key=Co-authored-by,valueonly,separator=%x1e)%x1d";
        match git_in(repo, &["log", fmt, &log_range]) {
            Ok(s) => {
                let per_commit = gate::parse_trailers(&s);
                let missing: Vec<String> =
                    per_commit.iter().filter(|(_, n)| n.is_empty()).map(|(sha, _)| sha.chars().take(7).collect()).collect();
                for (_, names) in &per_commit {
                    for n in names {
                        if !trailers.contains(n) {
                            trailers.push(n.clone());
                        }
                    }
                }
                items.push(if !missing.is_empty() {
                    gate_item("trailer", false, format!("trailer missing on {}", missing.join(", ")))
                } else if trailers.is_empty() {
                    gate_item("trailer", true, "trailer (no commits)".into())
                } else {
                    gate_item("trailer", true, format!("trailer {}", trailers.join(", ")))
                });
            }
            Err(e) => items.push(gate_item("trailer", false, format!("trailer FAIL ({e})"))),
        }
    }
    // ports: lsof exits 1 when nothing listens, which is the pass case
    for port in &cfg.ports {
        let listening = Command::new("lsof")
            .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN"])
            .stdin(Stdio::null())
            .output()
            .map(|o| (o.status.code(), !o.stdout.is_empty()));
        let name = format!("port {port}");
        items.push(match listening {
            Ok((_, true)) => gate_item(&name, false, format!("port {port} IN USE")),
            Ok((Some(0 | 1), false)) => gate_item(&name, true, format!("port {port} free")),
            Ok((code, false)) => gate_item(&name, false, format!("port {port} FAIL (lsof exit {code:?})")),
            Err(e) => gate_item(&name, false, format!("port {port} FAIL (cannot run lsof: {e})")),
        });
    }
    // configured and flagged checks; the suites that a passing `check` run among them covered (0.26.0)
    let mut ran: Vec<Vec<String>> = Vec::new();
    for c in &cfg.checks {
        let dir = match &c.dir {
            Some(d) => format!("{repo}/{d}"),
            None => repo.to_string(),
        };
        let cmd = gate::substitute(&c.cmd, &base_arg, &head, task);
        for w in gate::path_words(&cmd) {
            let named = Path::new(w).parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new(w));
            if !Path::new(&dir).join(w).exists() && !Path::new(&dir).join(named).exists() {
                eprintln!("regesta: gate: check {} names {w}, and {} does not exist in {}", c.name, named.display(), dir.trim_end_matches("/."));
            }
        }
        let (code, output) = run_shell(&cmd, &dir);
        let mut ok = code == Some(0);
        let shown = match c.show {
            gate::Show::Ok => None,
            gate::Show::LastLine => gate::last_lines(&output, 1).pop(),
            gate::Show::CargoTest => Some(match gate::cargo_test_sum(&output) {
                Some((suites, passed, failed, ignored)) => {
                    // a piped `cargo test | tail` exits 0 with failures in it
                    ok &= failed == 0;
                    format!("{passed} passed, {failed} failed, {ignored} ignored ({suites} suites)")
                }
                None => {
                    ok = false;
                    "no `test result` line".to_string()
                }
            }),
        };
        let text = match (ok, &shown, code) {
            (true, Some(s), _) => format!("{} {s}", c.name),
            (true, None, _) => format!("{} ok", c.name),
            (false, Some(s), Some(n)) if c.show == gate::Show::CargoTest => format!("{} FAIL (exit {n}; {s})", c.name),
            (false, _, Some(n)) => format!("{} FAIL (exit {n})", c.name),
            (false, _, None) => format!("{} FAIL (no exit status)", c.name),
        };
        if ok {
            ran.extend(gate::suites_run(&cmd, std::fs::read_to_string(format!("{dir}/checkfile")).ok().as_deref()));
        }
        items.push(gate::Item {
            name: c.name.clone(),
            ok,
            text,
            exit: code,
            shown,
            tail: if ok { Vec::new() } else { gate::last_lines(&output, 15) },
        });
    }

    // suites: the brief's `check --only` lists against the report's all-green lines (a task, not final)
    if let Some(d) = gdir.as_ref().filter(|_| task != "final" && task != "final-fix") {
        let brief = std::fs::read_to_string(format!("{d}/task-{task}-brief.md")).unwrap_or_default();
        let report = std::fs::read_to_string(format!("{d}/task-{task}-report.md")).ok();
        // a brief that says only "The gate." takes its lists from the plan
        let found = gate::suites_check(&brief, report.as_deref(), &ran)
            .or_else(|| (!brief.is_empty()).then(|| plan_constraints(d)).flatten().and_then(|c| gate::plan_suites_check(&c, &brief, report.as_deref(), &ran)));
        if let Some((ok, text)) = found {
            items.push(gate_item("suites", ok, text));
        }
    }
    let pass = items.iter().all(|i| i.ok);
    let result = if pass { "pass" } else { "fail" };
    let line = gate::verdict_line(label, &items);
    let check_values: Vec<Value> = items
        .iter()
        .map(|i| {
            let mut m = serde_json::Map::new();
            m.insert("name".into(), json!(i.name));
            m.insert("ok".into(), json!(i.ok));
            if let Some(n) = i.exit {
                m.insert("exit".into(), json!(n));
            }
            if let Some(s) = &i.shown {
                m.insert("shown".into(), json!(s));
            }
            Value::Object(m)
        })
        .collect();

    // Record only into a ledger that already exists. `write` regenerates
    // progress.md, which may be a hand-written file where no ledger exists.
    let mut recorded = false;
    match gdir {
        Some(d) if events::exists(&format!("{d}/progress.jsonl")) => {
            let t = target_in(d);
            write(
                &t,
                "gate",
                vec![
                    ("task", json!(task)),
                    ("base", json!(base)),
                    ("head", json!(head)),
                    ("result", json!(result)),
                    ("commits", json!(commits)),
                    ("trailers", json!(trailers)),
                    ("checks", json!(check_values)),
                ],
            );
            recorded = true;
        }
        Some(d) => eprintln!("regesta: not recorded: no progress.jsonl in {d}{}", workspace_elsewhere(p, task)),
        None => eprintln!(
            "regesta: not recorded: no progress.jsonl in {}{}",
            p.get("--dir").unwrap_or_else(default_dir),
            workspace_elsewhere(p, task)
        ),
    }

    if p.on("--json") {
        let mut checks_json = check_values.clone();
        for (v, i) in checks_json.iter_mut().zip(&items) {
            if !i.ok && !i.tail.is_empty() {
                v["tail"] = json!(i.tail);
            }
        }
        let v = json!({
            "task": task, "result": result, "base": base, "head": head, "commits": commits,
            "trailers": trailers, "checks": checks_json, "line": line, "recorded": recorded,
        });
        return (pass, v);
    }
    println!("{line}");
    print!("{}", gate::failure_tails(&items));
    (pass, Value::Null)
}

/// The plan's Global Constraints, for the plan the ledger in `dir` was started with.
fn plan_constraints(dir: &str) -> Option<String> {
    let evs = events::read(&format!("{dir}/progress.jsonl")).ok()?.events;
    let named = evs.iter().find(|e| review::kind_of(e) == "init").map(|e| review::s(e, "plan"))?;
    let root = review::find_root(&review::abs(dir));
    let path = [root.map(|r| Path::new(&r).join(&named)), Some(Path::new(&named).to_path_buf())]
        .into_iter()
        .flatten()
        .find(|c| c.is_file())?;
    review::plan_section(&std::fs::read_to_string(path).ok()?, "Global Constraints").map(|l| l.join("\n"))
}

fn main() {
    // `regesta … | head`: the first print after head quits panics. Say nothing for that one panic; it still unwinds,
    // so every cleanup runs (restoring SIGPIPE's default would end the process before them).
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !info.to_string().contains("failed printing to stdout") { default_hook(info) }
    }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("version") || args.iter().any(|a| a == "-V" || a == "--version") {
        // the notice reads the cache only (no network); `replay` labels builds with `version_line()` alone
        let notice = toolmanifest::notice("regesta", VERSION).map_or(String::new(), |n| format!(" ({n})"));
        println!("{}{notice}", version_line());
        return;
    }
    let Some(cmd) = args.first() else { die(&format!("usage: regesta <{}> [args...]", COMMANDS.replace(' ', "|")), 2) };
    let rest = &args[1..];
    match cmd.as_str() {
        "-h" | "--help" | "help" => println!("usage: regesta <{}> [args...]", COMMANDS.replace(' ', "|")),
        "init" => cmd_init(rest),
        "dispatch" => cmd_dispatch(rest),
        "agent" => cmd_agent(rest),
        "done" => cmd_done(rest),
        "review" => cmd_review(rest),
        "fix" => cmd_fix(rest),
        "rule" => cmd_rule(rest),
        "defer" => cmd_defer(rest),
        "resolve" => cmd_resolve(rest),
        "complete" => cmd_complete(rest),
        "close" => close::cmd_close(rest),
        "retract" => cmd_retract(rest),
        "status" => cmd_status(rest),
        "rulings" => cmd_rulings(rest),
        "deferred" => cmd_deferred(rest),
        "protocol" => cmd_protocol(rest),
        "gate" => cmd_gate(rest),
        "dispatch-prompt" => dispatch::cmd_dispatch_prompt(rest),
        "findings" => findings::cmd_findings(rest),
        "fix-prompt" => dispatch::cmd_fix_prompt(rest),
        "review-prompt" => review::cmd_review_prompt(rest),
        "rereview-prompt" => review::cmd_rereview_prompt(rest),
        "security-prompt" => security::cmd_security_prompt(rest),
        "rounds" => rounds::cmd_rounds(rest),
        "replay" => replay::cmd_replay(rest),
        other => die(&format!("unknown command: {other}; accepted: {COMMANDS}"), 2),
    }
}
