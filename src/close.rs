//! `close`: finishes the tasks of a plan whose commits landed on a branch by another road than the
//! tasks' own branches (cherry-picks of a rehearsal branch, a squash). For each task that is not
//! `complete` it finds its commits on the target by patch id (then by subject), takes the dispatch
//! base from the record and each missing fix round's range from the frozen re-review prompt, and
//! prints the `fix` and `complete` lines that `--apply` runs.

use crate::findings::{prose_counts, rereview_counts};
use crate::jq::s as text_of;
use crate::render::task_rows;
use crate::review::{kind_of, s};
use crate::{Arity, Parsed, Spec, at_most, die, git_in, latest, load, parse, resolve};
use serde_json::Value;
use std::path::Path;

use Arity::{Switch, Value as Val};

const U: &str = "usage: regesta close [--against <ref>] [--apply]   (default --against HEAD)";

/// How a commit of a task is on the target.
#[derive(Clone, Copy, PartialEq)]
enum On {
    Ancestor,
    Patch,
    Subject,
}

struct Found {
    sha: String,
    subject: String,
    on: Option<On>,
}

/// The commits of `base..head` and where each is on `against`: reachable from it, patch-equal to one
/// of its commits (`git cherry`), or with the same subject as one.
fn landed(against: &str, base: &str, head: &str) -> Result<Vec<Found>, String> {
    let log = git_in(".", &["log", "--reverse", "--no-merges", "--format=%H%x09%s", &format!("{base}..{head}")])?;
    let mut found: Vec<Found> = log
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(sha, subject)| Found { sha: sha.into(), subject: subject.into(), on: Some(On::Ancestor) })
        .collect();
    let cherry = git_in(".", &["cherry", against, head, base])?;
    let mut unmatched = false;
    for l in cherry.lines() {
        let Some((mark, sha)) = l.split_once(' ') else { continue };
        if let Some(f) = found.iter_mut().find(|f| f.sha == sha) {
            f.on = if mark == "-" { Some(On::Patch) } else { None };
            unmatched |= mark != "-";
        }
    }
    if unmatched {
        let subjects = git_in(".", &["log", "--format=%s", against, &format!("^{base}")])?;
        let on_target: Vec<&str> = subjects.lines().collect();
        for f in found.iter_mut().filter(|f| f.on.is_none() && on_target.contains(&f.subject.as_str())) {
            f.on = Some(On::Subject);
        }
    }
    Ok(found)
}

/// A shell word: plain when it needs no quote.
fn word(v: &str) -> String {
    if !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.,/:=@".contains(&b)) {
        v.to_string()
    } else {
        crate::rounds::sh(v)
    }
}

fn short(sha: &str) -> String {
    git_in(".", &["rev-parse", "--short", &format!("{sha}^{{commit}}")]).map(|o| o.trim().to_string()).unwrap_or_else(|_| sha.to_string())
}

/// The re-review rounds of a task that have a stored file and no fix record, as `complete` finds them.
fn unrecorded_rounds(ws: &Path, evs: &[Value], task: &str) -> Vec<u64> {
    let stem = if task == "final-fix" { "final" } else { task };
    let fixed = |r: u64| {
        evs.iter().any(|e| {
            kind_of(e) == "fix"
                && (s(e, "task") == task || (stem == "final" && matches!(s(e, "task").as_str(), "final" | "final-fix")))
                && e.get("round").and_then(Value::as_u64) == Some(r)
        })
    };
    let prefix = format!("task-{stem}-rereview-");
    let mut rounds: Vec<u64> = std::fs::read_dir(ws)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().to_str()?.strip_prefix(&prefix)?.strip_suffix(".md")?.parse().ok())
        .filter(|r| !fixed(*r))
        .collect();
    rounds.sort();
    rounds
}

/// One task's answer: the commands to run, with the evidence line above them.
struct Plan {
    note: String,
    commands: Vec<Vec<String>>,
}

fn plan_task(t: &crate::Target, evs: &[Value], against: &str, task: &str) -> Result<Plan, String> {
    let ws = Path::new(&t.jsonl).parent().unwrap_or(Path::new("."));
    let stem = if task == "final-fix" { "final" } else { task };
    let mut commands: Vec<Vec<String>> = Vec::new();
    // each re-review round with no fix record: its range from the frozen prompt, its counts from the re-review
    let mut heads: Vec<(u64, String)> = evs
        .iter()
        .filter(|e| kind_of(e) == "fix" && s(e, "task") == task)
        .filter_map(|e| Some((e.get("round")?.as_u64()?, s(e, "commits").split_once("..")?.1.to_string())))
        .collect();
    for r in unrecorded_rounds(ws, evs, task) {
        let file = ws.join(format!("task-{stem}-rereview-{r}.md"));
        let body = round_section(&std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?, r);
        let Some((b, h)) = crate::frozen_range(t, stem, &r.to_string()) else {
            return Err(format!("round {r}: no frozen range for it in the workspace; record it with `regesta fix {task} --round {r} --addressed A --open O --commits <a>..<b>`"));
        };
        let (addressed, open) = match rereview_counts(&body) {
            Some(c) => (c.addressed, c.open + c.new_blocking),
            None if prose_counts(&body).is_some() => {
                return Err(format!("round {r}: {} states counts but no finding's verdict, so the addressed count is yours: `regesta review {task} --handback {} --round {r}`", file.display(), file.display()));
            }
            None => return Err(format!("round {r}: cannot read {}", file.display())),
        };
        heads.push((r, h.clone()));
        let range = format!("{}..{}", short(&b), short(&h));
        commands.push(
            ["fix", task, "--round", &r.to_string(), "--addressed", &addressed.to_string(), "--open", &open.to_string(), "--commits", &range]
                .map(String::from)
                .to_vec(),
        );
    }
    let Some(base) = latest(evs, "dispatch", task, "base") else {
        return Err("no dispatch record with a base".into());
    };
    // the head `complete` takes (the last passing gate), else the last fix round's, else the done commit
    heads.sort();
    let head_of = latest(evs, "gate", task, "head")
        .map(|h| (h, "the last passing gate"))
        .or_else(|| heads.last().map(|(_, h)| (short(h), "the last fix round")))
        .or_else(|| latest(evs, "done", task, "commit").map(|h| (h, "the done commit")));
    let Some((head, from)) = head_of else {
        // no commit anywhere in the record: a reviewed task made none (the final review), an unreviewed one is not done
        return if evs.iter().any(|e| kind_of(e) == "review" && s(e, "task") == task) {
            commands.push(["complete", task, "--no-commit"].map(String::from).to_vec());
            Ok(Plan { note: format!("{task}: no done, gate or fix record, and a review: it made no commit"), commands })
        } else {
            Err("dispatched, with no done, gate, fix or review record: not done".into())
        };
    };
    let range = format!("{base}..{head}");
    let found = landed(against, &base, &head).map_err(|e| format!("cannot read {range}: {e}"))?;
    if found.is_empty() {
        return Err(format!("{range} holds no commit"));
    }
    let missing: Vec<String> = found.iter().filter(|f| f.on.is_none()).map(|f| format!("{} {}", &f.sha[..7.min(f.sha.len())], f.subject)).collect();
    if !missing.is_empty() {
        return Err(format!("{} of {} commits of {range} are not on {against}: {}", missing.len(), found.len(), missing.join("; ")));
    }
    let n = |k: On| found.iter().filter(|f| f.on == Some(k)).count();
    let mut note = format!(
        "{task}: {range} ({from}) on {against}: {} commit{}, {} reachable, {} patch-equal, {} by subject",
        found.len(),
        if found.len() == 1 { "" } else { "s" },
        n(On::Ancestor),
        n(On::Patch),
        n(On::Subject)
    );
    for f in found.iter().filter(|f| f.on == Some(On::Subject)) {
        note.push_str(&format!("\n#   by subject: {} {}", &f.sha[..7.min(f.sha.len())], f.subject));
    }
    commands.push(["complete", task, "--commits", &range].map(String::from).to_vec());
    Ok(Plan { note, commands })
}

pub fn cmd_close(args: &[String]) {
    let spec = Spec { verb: "close", flags: &[("--against", Val, "<ref>"), ("--apply", Switch, "")] };
    let p: Parsed = parse(&spec, args);
    at_most(&p, 0, U);
    let against = p.get("--against").unwrap_or_else(|| "HEAD".into());
    if git_in(".", &["rev-parse", "--verify", "--quiet", &format!("{against}^{{commit}}")]).is_err() {
        die(&format!("--against {against} is not a commit here\n{U}"), 2)
    }
    let t = resolve(&p);
    let evs = load(&t);
    // the plan and directory flags go to each command that --apply runs
    let carry: Vec<String> = ["--plan", "--dir"].iter().filter_map(|f| p.get(f).map(|v| vec![f.to_string(), v])).flatten().collect();
    let (mut open, mut problems) = (0, Vec::new());
    for row in task_rows(&evs).iter().filter(|r| r.state != "complete") {
        let task = text_of(&row.task);
        open += 1;
        match plan_task(&t, &evs, &against, &task) {
            Ok(plan) => {
                println!("# {}", plan.note);
                for mut cmd in plan.commands {
                    println!("regesta {}", cmd.iter().map(|a| word(a)).collect::<Vec<_>>().join(" "));
                    if p.on("--apply") {
                        cmd.extend(carry.clone());
                        match cmd[0].as_str() {
                            "fix" => crate::cmd_fix(&cmd[1..]),
                            _ => crate::cmd_complete(&cmd[1..]),
                        }
                    }
                }
            }
            Err(why) => {
                println!("# {task}: left open: {why}");
                problems.push(task);
            }
        }
    }
    let done = open - problems.len();
    eprintln!(
        "regesta: close: {open} task(s) not complete, {done} {}, {} left open{}",
        if p.on("--apply") { "closed" } else { "to close (run again with --apply)" },
        problems.len(),
        if problems.is_empty() { String::new() } else { format!(": {}", problems.join(", ")) }
    );
    if !problems.is_empty() {
        std::process::exit(1)
    }
}

/// A re-review file that a later round was appended to holds one `## Re-review <n>` section per round:
/// the lines of round `round`'s section, else the whole text.
fn round_section(text: &str, round: u64) -> String {
    let heading = |l: &str| l.strip_prefix("## Re-review ").map(|r| r.split(|c: char| !c.is_ascii_digit()).next().unwrap_or("").to_string());
    let lines: Vec<&str> = text.lines().collect();
    let Some(start) = lines.iter().position(|l| heading(l).is_some_and(|n| n == round.to_string())) else {
        return text.to_string();
    };
    let end = lines[start + 1..].iter().position(|l| heading(l).is_some()).map_or(lines.len(), |i| start + 1 + i);
    lines[start..end].join("\n")
}
