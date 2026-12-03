//! `rounds`: writes a Workflow script that runs a task's fix rounds (fix → gate → re-review → …) without
//! waking the controller between them. The routing between rounds is fixed by the records: a re-review's
//! file is the next round's findings, a fix's commit is the next re-review's head. Design rule
//! (2026-11-06): regesta writes the script and the controller runs it; regesta itself starts no model.
//! A Workflow agent is always new, so every round is a fresh agent given the round's own files.

use crate::review::{abs, kind_of, s, stored_rereviews};
use crate::dispatch::names_task;
use crate::{Arity, Spec, die, load, parse, resolve};
use serde_json::{Value, json};
use std::path::Path;

use Arity::Value as Val;

const USAGE: &str = "usage: regesta rounds <task> [--max N] [--findings <file>] [--round R] [--implementer-model <m>] [--reviewer-model <m>] [--note <text>]... [--out <dir>]";

/// The JavaScript literal of a string.
fn js(v: &str) -> String {
    json!(v).to_string()
}

/// A shell word in single quotes.
fn sh(v: &str) -> String {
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
        ],
    };
    let p = parse(&spec, args);
    if p.pos.len() != 1 || p.pos[0].is_empty() || p.pos[0] == "final" || p.pos[0] == "final-fix" {
        die(&format!("rounds takes one task (not final: its fix wave has its own prompts)\n{USAGE}"), 2)
    }
    let task = p.pos[0].clone();
    let num = |flag: &str, default: u64| match p.get(flag) {
        None => default,
        Some(v) => v.parse::<u64>().ok().filter(|n| *n >= 1).unwrap_or_else(|| die(&format!("{flag} must be a positive integer, got '{v}'"), 2)),
    };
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
    let round = num("--round", fixes.max(stored) + 1);
    let max = num("--max", 3);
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
    let notes: String = crate::review::all(&p, "--note").iter().filter(|n| !n.trim().is_empty()).map(|n| format!(" --note {}", sh(n))).collect();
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

const FIX = {{
  type: 'object',
  properties: {{
    status: {{ type: 'string', enum: ['DONE', 'BLOCKED', 'NEEDS_CONTEXT', 'NEEDS_OWNER'] }},
    commit: {{ type: 'string', description: 'the full sha of your last commit, or empty' }},
    gate_line: {{ type: 'string', description: 'the verdict line regesta gate printed, verbatim, or empty' }},
    note: {{ type: 'string', description: 'one or two sentences: what you fixed, or why you stopped' }},
  }},
  required: ['status', 'commit', 'gate_line', 'note'],
}}
const REREVIEW = {{
  type: 'object',
  properties: {{
    read_line: {{ type: 'string', description: 'the read: line regesta review printed, verbatim' }},
    recorded_line: {{ type: 'string', description: 'the recorded: fix line it printed, verbatim' }},
    needs_owner: {{ type: 'string', description: 'empty, or what the owner must decide or check by hand' }},
    summary: {{ type: 'string', description: 'one or two sentences on the round' }},
  }},
  required: ['read_line', 'recorded_line', 'needs_owner', 'summary'],
}}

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
    if std::fs::read_to_string(&file).is_ok_and(|old| old != script) {
        die(&format!("{file} exists and differs; not overwritten"), 1)
    }
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        die(&format!("cannot create {out_dir}: {e}"), 1)
    }
    std::fs::write(&file, &script).unwrap_or_else(|e| die(&format!("cannot write {file}: {e}"), 1));
    let who = if implementer.is_empty() { "(the session's model)" } else { implementer.as_str() };
    println!("wrote {file}");
    println!("rounds {round}-{last} from {base}, findings {findings}; implementer {who}, reviewer {reviewer}");
    println!("run: Workflow {{\"scriptPath\": {}}}", js(&file));
    println!("then: on its result, `regesta status` and the last re-review file it names");
}
