//! `rounds`: writes a Workflow script that runs a task's fix rounds (fix → gate → re-review → …) without
//! waking the controller between them. The routing between rounds is fixed by the records: a re-review's
//! file is the next round's findings, a fix's commit is the next re-review's head. Design rule
//! (2026-11-06): regesta writes the script and the controller runs it; regesta itself starts no model.
//! A Workflow agent is always new, so every round is a fresh agent given the round's own files.
//! `rounds final` (0.29.0) writes the same loop for the final fix wave, from `fix-prompt final`, `gate final` and
//! `rereview-prompt final`. Seen 2026-12-03 (lumen 7d51ecd2): five final-wave rounds were driven by hand.

use crate::review::{abs, git_text, kind_of, s, stored_rereviews};
use crate::dispatch::names_task;
use crate::{Arity, Parsed, Spec, die, load, parse, resolve};
use serde_json::{Value, json};
use std::path::Path;

use Arity::Value as Val;

const USAGE: &str = "usage: regesta rounds <task> [--max N] [--findings <file>] [--round R] [--implementer-model <m>] [--reviewer-model <m>] [--note <text>]... [--out <dir>]\n       regesta rounds final [--max N] [--findings <file>] [--round R] [--base <sha>] [--report <file>] [--implementer-model <m>] [--reviewer-model <m>] [--note <text>]... [--out <dir>]";

/// The schemas of the fixer's and the re-reviewer's results, the same for a task's rounds and the final wave's.
const SCHEMAS: &str = "const FIX = {
  type: 'object',
  properties: {
    status: { type: 'string', enum: ['DONE', 'BLOCKED', 'NEEDS_CONTEXT', 'NEEDS_OWNER'] },
    commit: { type: 'string', description: 'the full sha of your last commit, or empty' },
    gate_line: { type: 'string', description: 'the verdict line regesta gate printed, verbatim, or empty' },
    note: { type: 'string', description: 'one or two sentences: what you fixed, or why you stopped' },
  },
  required: ['status', 'commit', 'gate_line', 'note'],
}
const REREVIEW = {
  type: 'object',
  properties: {
    read_line: { type: 'string', description: 'the read: line regesta review printed, verbatim' },
    recorded_line: { type: 'string', description: 'the recorded: fix line it printed, verbatim' },
    needs_owner: { type: 'string', description: 'empty, or what the owner must decide or check by hand' },
    summary: { type: 'string', description: 'one or two sentences on the round' },
  },
  required: ['read_line', 'recorded_line', 'needs_owner', 'summary'],
}";

/// The JavaScript literal of a string.
fn js(v: &str) -> String {
    json!(v).to_string()
}

/// A shell word in single quotes.
pub(crate) fn sh(v: &str) -> String {
    format!("'{}'", v.replace('\'', r"'\''"))
}

pub fn cmd_rounds(args: &[String]) {
    let spec = Spec {
        verb: "rounds",
        flags: &[
            ("--max", Val, "N"),
            ("--findings", Val, "<file>"),
            ("--round", Val, "R"),
            ("--implementer-model", Val, "<m>"),
            ("--reviewer-model", Val, "<m>"),
            ("--note", Val, "<text>"),
            ("--out", Val, "<dir>"),
            ("--base", Val, "<sha>"),
            ("--report", Val, "<file>"),
        ],
    };
    let p = parse(&spec, args);
    if p.pos.len() != 1 || p.pos[0].is_empty() {
        die(&format!("rounds takes one task, or final\n{USAGE}"), 2)
    }
    if p.pos[0] == "final" || p.pos[0] == "final-fix" {
        return final_wave(&p);
    }
    if let Some(f) = ["--base", "--report"].into_iter().find(|f| p.get(f).is_some()) {
        die(&format!("{f} is for the final fix wave (rounds final); a task's rounds start from its records\n{USAGE}"), 2)
    }
    let task = p.pos[0].clone();
    let t = resolve(&p);
    let evs = load(&t);
    let workspace = abs(t.jsonl.trim_end_matches("/progress.jsonl"));
    let out_dir = p.get("--out").map(|d| abs(&d)).unwrap_or_else(|| workspace.clone());
    let tk = task.as_str();
    let mine = |k: &'static str| evs.iter().filter(move |e: &&Value| !crate::render::retracted(e) && kind_of(e) == k && names_task(e, tk));

    let Some(dispatch) = mine("dispatch").next_back() else { die(&format!("no dispatch record for task {task}"), 1) };
    // the head the next fix starts from: the task's last passing gate, which is also the gate's own default base
    let Some(base) = mine("gate").rfind(|g| s(g, "result") == "pass").map(|g| s(g, "head")) else {
        die(&format!("no passing gate for task {task}: run `regesta gate {task}` on its first hand-back before its rounds"), 1)
    };
    let stored = stored_rereviews(&workspace, &task);
    let fixes = mine("fix").count() as u64;
    let round = num(&p, "--round", fixes.max(stored) + 1);
    let max = num(&p, "--max", 3);
    let findings = match p.get("--findings") {
        Some(f) => abs(&f),
        None if stored > 0 => format!("{workspace}/task-{task}-rereview-{stored}.md"),
        None => format!("{workspace}/task-{task}-review.md"),
    };
    if !Path::new(&findings).is_file() {
        die(&format!("no findings file {findings}; pass --findings <file>"), 2)
    }
    let implementer = p.get("--implementer-model").unwrap_or_else(|| s(dispatch, "model"));
    let reviewer = p.get("--reviewer-model").unwrap_or_else(|| "opus".into());
    let notes = notes(&p);
    let last = round + max - 1;

    let script = format!(
        r#"export const meta = {{
  name: {name},
  description: {description},
  phases: [{{ title: 'Fix' }}, {{ title: 'Re-review' }}],
}}

// Written by `regesta rounds {task}` ({version}). The controller wakes once: at a clean re-review, at a
// hand-back that needs the owner or more context, at a failed gate, or after round {last}.
const TASK = {task_js}
const DIR = {dir_js}
const IMPLEMENTER = {implementer_js}
const REVIEWER = {reviewer_js}
const LAST = {last}
const NOTES = {notes_js}
let round = {round}
let findings = {findings_js}
let base = {base_js}

{SCHEMAS}

const rounds = []
const stop = (why, extra) => ({{ stop: why, task: TASK, round, base, findings, rounds, ...extra }})
while (round <= LAST) {{
  phase('Fix')
  const fix = await agent(
    `You run fix round ${{round}} of Task ${{TASK}} inside a workflow: nobody reads your messages until it ends, so do not ask.\n` +
    `1. Run \`regesta fix-prompt ${{TASK}} --fresh --round ${{round}} --findings ${{findings}} --dir ${{DIR}}${{NOTES}}\`. Read the file it names on its \`wrote\` line, and follow it.\n` +
    `2. When your fix is committed, run \`regesta done ${{TASK}} --commit <your last sha> --dir ${{DIR}}\`, then \`regesta gate ${{TASK}} --dir ${{DIR}} --max-fails 3\`. ` +
    `If the gate fails on something your fix can repair, repair it, commit, and run both again. The gate refuses after 3 failures (REFUSED): then stop and return BLOCKED.\n` +
    `3. Return DONE with the commit and the gate's verdict line, verbatim. Return BLOCKED or NEEDS_CONTEXT when you cannot finish, ` +
    `and NEEDS_OWNER when the work needs the owner (a decision, a check by hand in a browser or on a device). Say why in note.`,
    {{ label: `fix round ${{round}}`, phase: 'Fix', model: IMPLEMENTER || undefined, schema: FIX }},
  )
  if (!fix) return stop('the fixer died or was skipped')
  rounds.push({{ round, fix }})
  if (fix.status !== 'DONE') return stop(`the fixer returned ${{fix.status}}`, {{ note: fix.note }})
  if (!/^gate \S+ PASS/.test(fix.gate_line)) return stop('the gate did not pass', {{ gate_line: fix.gate_line }})
  const head = fix.commit

  phase('Re-review')
  const file = `${{DIR}}/task-${{TASK}}-rereview-${{round}}.md`
  const rr = await agent(
    `You re-review fix round ${{round}} of Task ${{TASK}} inside a workflow: nobody reads your messages until it ends, so do not ask.\n` +
    `1. Run \`regesta rereview-prompt ${{TASK}} --fix-base ${{base}} --head ${{head}} --round ${{round}} --findings ${{findings}} --dir ${{DIR}}${{NOTES}}\`. ` +
    `Read the prompt file it names on its first \`wrote\` line, and follow it. Change no file in the worktree. ` +
    `Ignore its \`dispatch\` and \`then:\` lines: they are the controller's, and the script records no agent.\n` +
    `2. Write your whole re-review to ${{file}}: one top-level item per finding of the round's findings, each with its verdict ` +
    `(ADDRESSED, NOT ADDRESSED or PARTIALLY ADDRESSED), then a "New Breakage" heading whose items start with Critical, Important or Minor.\n` +
    `3. Run \`regesta review ${{TASK}} --handback ${{file}} --round ${{round}} --commits ${{base}}..${{head}} --dir ${{DIR}}\`. ` +
    `If it refuses, fix the file's shape and run it again.\n` +
    `4. Return its \`read:\` and \`recorded:\` lines verbatim. needs_owner is empty unless your review says the owner must decide or check something by hand.`,
    {{ label: `re-review round ${{round}}`, phase: 'Re-review', model: REVIEWER || undefined, schema: REREVIEW }},
  )
  if (!rr) return stop('the re-reviewer died or was skipped', {{ head }})
  rounds[rounds.length - 1].rereview = rr
  const m = /read: (\d+) addressed, (\d+) not addressed; new: (\d+) Critical\/Important, (\d+) Minor/.exec(rr.read_line)
  if (!m) return stop('the re-review could not be read', {{ head, read_line: rr.read_line }})
  const [open, blocking, minors] = [Number(m[2]), Number(m[3]), Number(m[4])]
  base = head
  findings = file
  if (rr.needs_owner) return stop('the re-review needs the owner', {{ needs_owner: rr.needs_owner }})
  if (open + blocking === 0) return stop('clean', {{ new_minors: minors }})
  log(`round ${{round}}: ${{open}} not addressed, ${{blocking}} new Critical/Important; next round`)
  round++
}}
return stop(`${{LAST}} rounds run and the task is not clean`)
"#,
        name = js(&format!("regesta-rounds-task-{task}")),
        description = js(&format!("Task {task}: fix, gate and re-review rounds {round} to {last}, until a re-review is clean")),
        version = concat!("regesta ", env!("CARGO_PKG_VERSION")),
        task_js = js(&task),
        dir_js = js(&workspace),
        implementer_js = js(&implementer),
        reviewer_js = js(&reviewer),
        notes_js = js(&notes),
        findings_js = js(&findings),
        base_js = js(&base),
    );

    let file = format!("{out_dir}/task-{task}-rounds-{round}.js");
    write_script(&out_dir, &file, &script);
    let who = if implementer.is_empty() { "(the session's model)" } else { implementer.as_str() };
    println!("wrote {file}");
    println!("rounds {round}-{last} from {base}, findings {findings}; implementer {who}, reviewer {reviewer}");
    println!("run: Workflow {{\"scriptPath\": {}}}", js(&file));
    println!("then: on its result, `regesta status` and the last re-review file it names");
}

fn num(p: &Parsed, flag: &str, default: u64) -> u64 {
    match p.get(flag) {
        None => default,
        Some(v) => v.parse::<u64>().ok().filter(|n| *n >= 1).unwrap_or_else(|| die(&format!("{flag} must be a positive integer, got '{v}'"), 2)),
    }
}

/// The full sha of a commit of `repo`. The script puts a base and a head into command lines that its agents run,
/// so a flag or a ledger text that is not a commit is refused here. The `^{commit}` suffix also stops a value
/// that starts with `-` from being read as an option (checked: git refuses `--output=x^{commit}`).
fn commit_of(repo: &str, rev: &str, what: &str) -> String {
    git_text(repo, &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")])
        .ok()
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| die(&format!("{what} {rev:?} is not a commit of {repo}"), 1))
}

/// The `--note` flags, as shell words, that the script passes to each prompt verb.
fn notes(p: &Parsed) -> String {
    crate::review::all(p, "--note").iter().filter(|n| !n.trim().is_empty()).map(|n| format!(" --note {}", sh(n))).collect()
}

/// A script already written for this round is never replaced by a different one.
fn write_script(out_dir: &str, file: &str, script: &str) {
    if std::fs::read_to_string(file).is_ok_and(|old| old != script) {
        die(&format!("{file} exists and differs; not overwritten"), 1)
    }
    if let Err(e) = std::fs::create_dir_all(out_dir) {
        die(&format!("cannot create {out_dir}: {e}"), 1)
    }
    std::fs::write(file, script).unwrap_or_else(|e| die(&format!("cannot write {file}: {e}"), 1));
}

/// `rounds final`: the final fix wave's rounds. The wave works in the worktree of the plan's last dispatch, as
/// `fix-prompt final --base` and `rereview-prompt final` name it. A round starts at the head of the last recorded
/// final fix round; round 1 starts where the final review saw the branch, the last passing gate of the plan's tasks
/// in that worktree's repository. With `--report`, round R is one the controller made and gated: the script starts
/// at its re-review, and the report is copied into the ledger (a report in the worktree's `target/` is lost to
/// `machina free`, seen 2026-12-03). A plan with tasks in other repositories still runs: the wave stays in the
/// last dispatch's repository, and its stdout and the script's description name the repositories it leaves out.
fn final_wave(p: &Parsed) {
    let t = resolve(p);
    let evs = load(&t);
    let workspace = abs(t.jsonl.trim_end_matches("/progress.jsonl"));
    let out_dir = p.get("--out").map(|d| abs(&d)).unwrap_or_else(|| workspace.clone());
    let root = crate::review::find_root(&workspace);
    let live = || evs.iter().filter(|e| !crate::render::retracted(e));
    let of_final = |e: &Value| matches!(s(e, "task").as_str(), "final" | "final-fix");

    // the same record fix-prompt final reads for its worktree
    let Some(dispatch) = evs.iter().rev().find(|e| kind_of(e) == "dispatch") else {
        die("no dispatch record: the final wave works in the worktree of the plan's last dispatch", 1)
    };
    let repo = crate::review::worktree_of(dispatch, &root);
    if !Path::new(&repo).is_dir() {
        die(&format!("the last dispatch record's worktree {repo} does not exist (reaped?)"), 2)
    }
    let repos = crate::review::plan_repos(&evs, &root);
    // the wave runs in one repository: the ones it leaves out are named, never dropped in silence
    let common = |d: &str| git_text(d, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).unwrap_or_else(|_| d.to_string());
    let wave_repo = common(&repo);
    let left_out: Vec<String> = repos.iter().filter(|r| common(&r.path) != wave_repo).map(|r| format!("{:?}", r.path)).collect();
    let left_out = left_out.join(", ");
    let stored = stored_rereviews(&workspace, "final");
    let fixes: Vec<&Value> = live().filter(|e| kind_of(e) == "fix" && of_final(e)).collect();
    let round = num(p, "--round", (fixes.len() as u64).max(stored) + 1);
    let max = num(p, "--max", 3);
    let last = round + max - 1;
    let last_fix = fixes.iter().max_by_key(|f| f.get("round").and_then(Value::as_u64).unwrap_or(0));
    let base = match (p.get("--base"), last_fix) {
        (Some(b), _) => commit_of(&repo, &b, "--base"),
        (None, None) if round == 1 => repos
            .into_iter()
            .find(|r| r.path == repo)
            .and_then(|r| r.head)
            .map(|h| commit_of(&repo, &h, "the last passing gate's head"))
            .unwrap_or_else(|| die(&format!("no passing gate of the plan's tasks in {repo}; pass --base <the sha the final review saw>"), 1)),
        (None, Some(f)) if f.get("round").and_then(Value::as_u64) == Some(round - 1) => match s(f, "commits").split_once("..") {
            Some((_, h)) if !h.is_empty() => commit_of(&repo, h, &format!("final fix round {}'s head", round - 1)),
            _ => die(&format!("final fix round {} has no range ({:?}); pass --base <sha>", round - 1, s(f, "commits")), 1),
        },
        (None, _) => die(
            &format!(
                "round {round} needs round {}'s fix record: record its re-review with `regesta review final --handback {workspace}/task-final-rereview-{}.md --round {} --commits <a>..<b>`, or pass --base <sha>",
                round - 1,
                round - 1,
                round - 1
            ),
            1,
        ),
    };
    let findings = match p.get("--findings") {
        Some(f) => abs(&f),
        None if stored > 0 => format!("{workspace}/task-final-rereview-{stored}.md"),
        None => format!("{workspace}/task-final-findings-r1.md"),
    };
    if !Path::new(&findings).is_file() {
        die(&format!("no findings file {findings}; pass --findings <file> (`regesta findings final` writes one)"), 2)
    }

    // a round the controller made: its head is the last passing final gate, past the round's base
    let (report, head) = match p.get("--report") {
        None => (String::new(), String::new()),
        Some(r) => {
            let text = std::fs::read(&r).unwrap_or_else(|e| die(&format!("--report {r}: {e}"), 2));
            if text.iter().all(u8::is_ascii_whitespace) {
                die(&format!("--report {r} is empty"), 2)
            }
            let Some(head) = live().rfind(|e| kind_of(e) == "gate" && of_final(e) && s(e, "result") == "pass").map(|g| s(g, "head")) else {
                die(&format!("no passing final gate: gate the controller's round first: `regesta gate final --base {base} --repo {repo}`"), 1)
            };
            let head = commit_of(&repo, &head, "the last passing final gate's head");
            if head == base || git_text(&repo, &["merge-base", "--is-ancestor", &base, &head]).is_err() {
                die(&format!("the last passing final gate ({head}) is not past the round's base {base}: gate the controller's round first: `regesta gate final --base {base} --repo {repo}`"), 1)
            }
            let dest = format!("{workspace}/task-final-fix-{round}-report.md");
            if abs(&r) != dest {
                if std::fs::read(&dest).is_ok_and(|old| old != text) {
                    die(&format!("{dest} exists and differs; not overwritten"), 1)
                }
                std::fs::write(&dest, &text).unwrap_or_else(|e| die(&format!("cannot write {dest}: {e}"), 1));
            }
            (dest, head)
        }
    };
    let implementer = p.get("--implementer-model").unwrap_or_else(|| s(dispatch, "model"));
    let reviewer = p.get("--reviewer-model").unwrap_or_else(|| "opus".into());
    let notes = notes(p);
    let outside = if left_out.is_empty() { String::new() } else { format!(". It leaves out the plan's other repositories: {left_out}") };

    let script = format!(
        r#"export const meta = {{
  name: "regesta-rounds-final",
  description: {description},
  phases: [{{ title: 'Fix' }}, {{ title: 'Re-review' }}],
}}

// Written by `regesta rounds final` ({version}). The controller wakes once: at a clean re-review, at a
// hand-back that needs a ruling, the owner or more context, at a failed gate, or after round {last}.
// After a stop for a ruling, run `regesta rounds final` again and run its script with args {{"ruling": "<the ruling>"}}:
// the round's next fixer and its re-reviewer get the ruling.
const DIR = {dir_js}
const REPO = {repo_js}
const IMPLEMENTER = {implementer_js}
const REVIEWER = {reviewer_js}
const LAST = {last}
const NOTES = {notes_js}
let round = {round}
let findings = {findings_js}
let base = {base_js}
// a round the controller made and gated: its head and its report in the ledger; the script starts at its re-review
let head = {head_js}
let report = {report_js}
let ruling = args && typeof args.ruling === 'string' ? args.ruling.trim() : ''
const sh = v => `'${{v.replace(/'/g, `'\\''`)}}'`

{SCHEMAS}

const rounds = []
const stop = (why, extra) => ({{ stop: why, task: 'final', round, base, findings, rounds, ...extra }})
while (round <= LAST) {{
  if (head) {{
    rounds.push({{ round, fix: {{ status: 'made by the controller', commit: head, report }} }})
  }} else {{
    phase('Fix')
    const resume = !ruling ? '' :
      `The controller ruled on the last stop of this round, and the ruling is binding: ${{ruling}}\n` +
      `Commits after ${{base}} are this round's earlier work by a fixer before you: read \`git -C ${{sh(REPO)}} log --oneline ${{base}}..HEAD\` first, and go on from them. ` +
      `If fix-prompt refuses because its file exists and differs, read the file it names and follow it.\n`
    const fix = await agent(
      `You run round ${{round}} of the final fix wave inside a workflow: nobody reads your messages until it ends, so do not ask.\n` + resume +
      `1. Run \`regesta fix-prompt final --round ${{round}} --base ${{base}} --findings ${{sh(findings)}} --dir ${{sh(DIR)}}${{NOTES}}\`. Read the file it names on its \`wrote\` line, and follow it. ` +
      `Write the fix report that it names: regesta reads that file, so it is the input of a tool. Keep each file you write for the controller in ${{DIR}}, never under the worktree's target/ (machina free deletes build output).\n` +
      `2. When your fix is committed, run \`regesta gate final --base ${{base}} --head <your last sha> --repo ${{sh(REPO)}} --dir ${{sh(DIR)}} --max-fails 3\`. ` +
      `If the gate fails, repair what failed, also in a file that no finding names (a recorded fixture or scrape that lacks what your fix added), commit, and run the gate again. ` +
      `The gate refuses after 3 failures (REFUSED): then stop and return BLOCKED.\n` +
      `3. Return DONE with the commit and the gate's verdict line, verbatim. Return NEEDS_CONTEXT when you need a ruling from the controller, with the question in note. ` +
      `Return BLOCKED when you cannot finish, and NEEDS_OWNER when the work needs the owner (a decision, a check by hand in a browser or on a device). Say why in note.`,
      {{ label: `final fix round ${{round}}`, phase: 'Fix', model: IMPLEMENTER || undefined, schema: FIX }},
    )
    if (!fix) return stop('the fixer died or was skipped')
    rounds.push({{ round, fix }})
    if (fix.status === 'NEEDS_CONTEXT') {{
      return stop('the fixer needs a ruling', {{ note: fix.note, next: 'record the ruling with `regesta rule`, run `regesta rounds final` again, and run its script with args {{"ruling": "<the ruling>"}}' }})
    }}
    if (fix.status !== 'DONE') return stop(`the fixer returned ${{fix.status}}`, {{ note: fix.note }})
    if (!/^gate \S+ PASS/.test(fix.gate_line)) return stop('the gate did not pass', {{ gate_line: fix.gate_line }})
    if (!/^[0-9a-f]{{7,40}}$/.test(fix.commit)) return stop('the fixer returned no commit sha', {{ commit: fix.commit }})
    head = fix.commit
  }}

  phase('Re-review')
  const file = `${{DIR}}/task-final-rereview-${{round}}.md`
  const extra = (report ? ` --report ${{sh(report)}}` : '') + (ruling ? ` --note ${{sh('The controller ruled during this round, and the fixer had the ruling: ' + ruling)}}` : '')
  const rr = await agent(
    `You re-review round ${{round}} of the final fix wave inside a workflow: nobody reads your messages until it ends, so do not ask.\n` +
    `1. Run \`regesta rereview-prompt final --fix-base ${{base}} --head ${{head}} --round ${{round}} --findings ${{sh(findings)}}${{extra}} --dir ${{sh(DIR)}}${{NOTES}}\`. ` +
    `Read the prompt file it names on its first \`wrote\` line, and follow it. Change no file in the worktree. ` +
    `Ignore its \`dispatch\` and \`then:\` lines: they are the controller's, and the script records no agent. If it refuses, return its error line as read_line.\n` +
    `2. Write your whole re-review to ${{file}}: regesta reads it, so it is the input of a tool. One top-level item per finding of the round's findings, each with its verdict ` +
    `(ADDRESSED, NOT ADDRESSED or PARTIALLY ADDRESSED), then a "New Breakage" heading whose items start with Critical, Important or Minor.\n` +
    `3. Run \`regesta review final --handback ${{sh(file)}} --round ${{round}} --commits ${{base}}..${{head}} --dir ${{sh(DIR)}}\`. ` +
    `If it refuses, fix the file's shape and run it again.\n` +
    `4. Return its \`read:\` and \`recorded:\` lines verbatim. needs_owner is empty unless your review says the owner must decide or check something by hand.`,
    {{ label: `final re-review round ${{round}}`, phase: 'Re-review', model: REVIEWER || undefined, schema: REREVIEW }},
  )
  if (!rr) return stop('the re-reviewer died or was skipped', {{ head }})
  rounds[rounds.length - 1].rereview = rr
  const m = /read: (\d+) addressed, (\d+) not addressed; new: (\d+) Critical\/Important, (\d+) Minor/.exec(rr.read_line)
  if (!m) return stop('the re-review could not be read', {{ head, read_line: rr.read_line }})
  const [open, blocking, minors] = [Number(m[2]), Number(m[3]), Number(m[4])]
  base = head
  head = ''
  report = ''
  ruling = ''
  findings = file
  if (rr.needs_owner) return stop('the re-review needs the owner', {{ needs_owner: rr.needs_owner }})
  if (open + blocking === 0) return stop('clean', {{ new_minors: minors }})
  log(`round ${{round}}: ${{open}} not addressed, ${{blocking}} new Critical/Important; next round`)
  round++
}}
return stop(`${{LAST}} rounds run and the final wave is not clean`)
"#,
        description = js(&format!("The final fix wave in {repo}: fix, gate and re-review rounds {round} to {last}, until a re-review is clean{outside}")),
        version = concat!("regesta ", env!("CARGO_PKG_VERSION")),
        dir_js = js(&workspace),
        repo_js = js(&repo),
        implementer_js = js(&implementer),
        reviewer_js = js(&reviewer),
        notes_js = js(&notes),
        findings_js = js(&findings),
        base_js = js(&base),
        head_js = js(&head),
        report_js = js(&report),
    );

    let file = format!("{out_dir}/task-final-rounds-{round}.js");
    write_script(&out_dir, &file, &script);
    let who = if implementer.is_empty() { "(the session's model)" } else { implementer.as_str() };
    println!("wrote {file}");
    if !left_out.is_empty() {
        println!("leaves out the plan's other repositories: {left_out}; fix and gate each by hand with `regesta fix-prompt final` and `regesta gate final --repo`");
    }
    if !report.is_empty() {
        println!("round {round} is the controller's ({base}..{head}): the script starts at its re-review, with the report {report}");
    }
    println!("final rounds {round}-{last} in {repo} from {base}, findings {findings}; implementer {who}, reviewer {reviewer}");
    println!("run: Workflow {{\"scriptPath\": {}}}", js(&file));
    println!("then: on its result, `regesta status` and the last re-review file it names; after a stop for a ruling, `regesta rounds final` again and its script with args {{\"ruling\": \"<the ruling>\"}}");
}
