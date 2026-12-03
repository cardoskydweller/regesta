//! `dispatch-prompt`: the superpowers implementer prompt, filled from the plan's workspace and
//! the task's dispatch record. It writes nothing to the ledger, and writes no file at all when
//! it cannot name a brief: a dispatch without a brief is the failure it exists to stop.

use crate::review::{
    abs, check_and_fill, cut_brief, extract_prompt, find_plan, find_root, find_templates, git_text,
    heading_section, kind_of, locate_plan, plan_repos, s, worktree_of, PlanRepo,
};
use crate::{Arity, Spec, die, load, parse, resolve};
use serde_json::Value;
use std::path::Path;

use Arity::Value as Val;

const USAGE: &str =
    "usage: regesta dispatch-prompt <task> [--brief <file>] [--note <text>]... [--out <dir>] [--templates <dir>] [--agent-text]";

/// The template's scene-setting placeholder, filled with the context this verb assembles.
const SCENE: &str = "Scene-setting: where this fits, dependencies, architectural context";

pub(crate) fn names_task(e: &Value, task: &str) -> bool {
    s(e, "task") == task
        || e.get("tasks")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(task)))
}

/// The heading's text after `Task <N>:`, else the first line without its `#`s.
fn task_name(brief: &str, task: &str) -> String {
    let first = brief.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let line = first.trim_start_matches('#').trim();
    match line.strip_prefix(&format!("Task {task}")) {
        Some(rest) if !rest.starts_with(|c: char| c.is_ascii_alphanumeric()) => {
            rest.trim_start_matches([':', ' ', '—', '-']).trim().to_string()
        }
        _ => line.to_string(),
    }
}

/// The latest `done` of another task, as its range and subjects in the worktree. The range ends at
/// the head of its latest `fix` round when it had one, since a fix round's commits come after `done`.
fn previous(evs: &[Value], task: &str, repo: &str) -> Option<String> {
    let done = evs.iter().rev().find(|e| kind_of(e) == "done" && !names_task(e, task))?;
    let t = s(done, "task");
    let fixed = evs
        .iter()
        .rev()
        .find(|e| kind_of(e) == "fix" && s(e, "task") == t)
        .and_then(|f| s(f, "commits").split_once("..").map(|(_, head)| head.to_string()));
    let commit = fixed.unwrap_or_else(|| s(done, "commit"));
    let base = evs
        .iter()
        .rev()
        .find(|e| kind_of(e) == "dispatch" && names_task(e, &t))
        .map(|d| s(d, "base"))
        .unwrap_or_default();
    let subjects = git_text(repo, &["log", "--oneline", "--no-decorate", &format!("{base}..{commit}")]).ok();
    Some(match subjects {
        Some(log) if !base.is_empty() && !log.is_empty() => {
            format!("What changed since: Task {t} landed {base}..{commit}:\n\n{log}")
        }
        _ => format!("What changed since: Task {t} landed {commit}."),
    })
}

/// `gate.json`'s checks as the implementer can run them, with `{scratch}`, `{plan}` and `{task}` filled; a
/// check that needs the controller's range (`{base}`, `{head}`) is the controller's alone.
fn gate_text(workspace: &str, task: &str, plan: Option<&Path>) -> Option<String> {
    let text = std::fs::read_to_string(format!("{workspace}/gate.json")).ok()?;
    let g: Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| die(&format!("{workspace}/gate.json: {e}"), 1));
    let mut lines: Vec<String> = Vec::new();
    for c in g.get("checks").and_then(Value::as_array).into_iter().flatten() {
        let cmd = s(c, "cmd");
        if cmd.contains("{base}") || cmd.contains("{head}") {
            continue;
        }
        let dir = c.get("dir").and_then(Value::as_str).unwrap_or(".");
        let mut cmd = cmd.replace("{scratch}", &s(&g, "scratch"));
        if let Some(plan) = plan {
            cmd = cmd.replace("{plan}", &plan.to_string_lossy());
        }
        lines.push(format!("- {} (in `{dir}`): `{}`", s(c, "name"), cmd.replace("{task}", task)));
    }
    if g.get("trailer").and_then(Value::as_bool) == Some(true) {
        lines.push("- every commit carries a `Co-Authored-By:` trailer".into());
    }
    let ports: Vec<String> = g
        .get("ports")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|p| p.to_string())
        .collect();
    if !ports.is_empty() {
        lines.push(format!("- port(s) {} free when you report", ports.join(", ")));
    }
    (!lines.is_empty()).then(|| {
        format!(
            "The controller's gate (`regesta gate {task}`) runs after you report, on a clean tree; \
             run these yourself before you report:\n\n{}",
            lines.join("\n")
        )
    })
}

/// Why the worktree `wt` would show the implementer an older plan than the one in the main checkout that holds
/// the workspace, if it would: its copy differs, and the plan's last commit there is not in `wt` or the plan has
/// uncommitted changes. None when `wt` is that checkout or another repository, the plan is not tracked, or `wt`
/// has no copy (a plan's rules can name the main checkout's plan). Seen 2026-11-04 in a real plan: a plan
/// revised on main, a worktree merged from main before it.
fn plan_behind(root: &str, plan: &Path, wt: &str) -> Option<String> {
    let canon = |p: &str| std::fs::canonicalize(p).ok();
    let top = git_text(root, &["rev-parse", "--show-toplevel"]).ok()?;
    let common = |d: &str| git_text(d, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok().and_then(|c| canon(&c));
    if canon(&top) == canon(wt) || common(&top)? != common(wt)? {
        return None;
    }
    let rel = std::fs::canonicalize(plan).ok()?.strip_prefix(canon(&top)?).ok()?.to_string_lossy().to_string();
    git_text(&top, &["ls-files", "--error-unmatch", "--", &rel]).ok()?;
    if std::fs::read(Path::new(wt).join(&rel)).ok()? == std::fs::read(plan).ok()? {
        return None;
    }
    let branch = git_text(&top, &["branch", "--show-current"]).ok().filter(|b| !b.is_empty());
    let branch = branch.unwrap_or_else(|| git_text(&top, &["rev-parse", "--short", "HEAD"]).unwrap_or_default());
    let merge = format!("git -C {wt} merge {branch}");
    if git_text(&top, &["diff", "--quiet", "HEAD", "--", &rel]).is_err() {
        return Some(format!(
            "dispatch-prompt: {rel} has uncommitted changes in {top}, and the worktree {wt} cannot see them: commit it, then {merge}; nothing written"
        ));
    }
    let last = git_text(&top, &["log", "-1", "--format=%h", "HEAD", "--", &rel]).ok()?;
    git_text(wt, &["merge-base", "--is-ancestor", &last, "HEAD"]).is_err().then(|| {
        format!("dispatch-prompt: {wt} lacks {top}'s last change to {rel} ({last} on {branch}), and the implementer reads the plan there; merge first: {merge}; nothing written")
    })
}

/// The first paragraph of `dispatch-notes.md` and its `## Task <N>` section.
fn notes_text(workspace: &str, task: &str) -> Option<String> {
    let text = std::fs::read_to_string(format!("{workspace}/dispatch-notes.md")).ok()?;
    let general = text
        .lines()
        .take_while(|l| !l.starts_with("## "))
        .filter(|l| !l.starts_with("# "))
        .collect::<Vec<_>>()
        .join("\n");
    let mut notes = vec![general.trim().to_string()];
    notes.extend(heading_section(&text, &format!("Task {task}")));
    Some(format!(
        "The controller's corrections to the plan ({workspace}/dispatch-notes.md); they win over the brief:\n\n{}",
        notes.join("\n\n")
    ))
}

const FIX_USAGE: &str =
    "usage: regesta fix-prompt <task> --findings <file> [--round <R>] [--fresh] [--note <text>]... [--out <dir>] [--agent-text]\n       regesta fix-prompt final --findings <file> [--round <R>] [--base <sha>] [--note <text>]... [--out <dir>] [--agent-text]";

/// `fix-prompt`: the implementer's resume for a fix round. Writes `task-<N>-fix-<R>.md`; records nothing.
pub fn cmd_fix_prompt(args: &[String]) {
    let spec = Spec {
        verb: "fix-prompt",
        flags: &[
            ("--findings", Val, "<file>"),
            ("--round", Val, "<R>"),
            ("--base", Val, "<sha>"),
            ("--note", Val, "<text>"),
            ("--out", Val, "<dir>"),
            ("--fresh", crate::Arity::Switch, ""),
            ("--agent-text", crate::Arity::Switch, ""),
        ],
    };
    let p = parse(&spec, args);
    if p.pos.len() > 1 {
        die(&format!("unexpected argument(s): {} (quote text that has spaces)\n{FIX_USAGE}", p.pos[1..].join(" ")), 2)
    }
    let fresh = p.on("--fresh");
    let Some(task) = p.pos.first().cloned().filter(|x| !x.is_empty()) else { die(FIX_USAGE, 2) };
    let Some(findings) = p.get("--findings") else { die(FIX_USAGE, 2) };
    if !Path::new(&findings).is_file() {
        die(&format!("--findings {findings}: no such file"), 2)
    }
    let findings = abs(&findings);

    let t = resolve(&p);
    let evs = load(&t);
    let workspace = abs(t.jsonl.trim_end_matches("/progress.jsonl"));
    let out_dir = p.get("--out").map(|d| abs(&d)).unwrap_or_else(|| workspace.clone());

    let is_final = task == "final" || task == "final-fix";
    if p.get("--base").is_some() && !is_final {
        die(&format!("--base is for the final fix wave only; a task's fix round in its own worktree or from its own base is recorded once with `regesta dispatch {task} --round <R> --model <m> --worktree <path> --base <sha>`, and fix-prompt, gate and rereview-prompt read it\n{FIX_USAGE}"), 2)
    }
    let (task, fixes_of) = if is_final { ("final".to_string(), "final-fix") } else { (task.clone(), task.as_str()) };
    let fixes: Vec<&Value> = evs
        .iter()
        .filter(|e| kind_of(e) == "fix" && (s(e, "task") == fixes_of || s(e, "task") == task))
        .collect();
    if fresh && is_final {
        die(&format!("--fresh is for a task's fix round; the final wave's round 1 is already a fresh fixer\n{FIX_USAGE}"), 2)
    }
    // a round's findings are the previous round's stored re-review, so it counts too (2026-11-05: no fix records)
    let round = p
        .get("--round")
        .unwrap_or_else(|| (fixes.len().max(crate::review::stored_rereviews(&workspace, &task) as usize) + 1).to_string());
    let last_fix_head = fixes
        .last()
        .and_then(|f| s(f, "commits").split_once("..").map(|(_, head)| head.to_string()));

    // A plan across repositories (0.15.0): each repository and where it starts, from the plan's records.
    let repos = if is_final && p.get("--base").is_none() { plan_repos(&evs, &find_root(&workspace)) } else { Vec::new() };
    let mut lines;
    if repos.len() > 1 {
        let start = |r: &PlanRepo, at: Option<String>| {
            at.unwrap_or_else(|| git_text(&r.path, &["rev-parse", "--short", "HEAD"]).unwrap_or_else(|e| die(&format!("{}: {e}", r.path), 2)))
        };
        let mut each: Vec<String> = Vec::new();
        for r in &repos {
            if round == "1" {
                let branch = git_text(&r.path, &["branch", "--show-current"]).unwrap_or_default();
                let on = if branch.is_empty() { "detached HEAD".to_string() } else { format!("branch `{branch}`") };
                each.push(format!("- {} ({on}): the final review saw it at {}; start from there.", r.path, start(r, r.head.clone())));
            } else {
                each.push(format!("- {} at {}", r.path, start(r, r.final_head.clone().or(r.head.clone()))));
            }
        }
        lines = if round == "1" {
            vec![
                format!("Final fix wave, round 1. You are a fresh fixer for the whole branch, in {} repositories:\n\n{}", repos.len(), each.join("\n")),
                format!(
                    "Read {findings} first: those are the requirements, each item with the controller's ruling, which is binding. Fix what it lists, as written."
                ),
            ]
        } else {
            vec![
                format!("Final fix wave, round {round}."),
                format!("Read {findings} first: those are the requirements. Fix what it lists, as written."),
                format!("Same worktrees as before. This round starts from:\n\n{}", each.join("\n")),
            ]
        };
    } else if is_final {
        let Some(dispatch) = evs.iter().rev().find(|e| kind_of(e) == "dispatch") else {
            die("no dispatch record; record it first: regesta dispatch <task> --model <m> --worktree <path> --base <sha>", 1)
        };
        let repo = worktree_of(dispatch, &find_root(&workspace));
        if !Path::new(&repo).is_dir() {
            die(&format!("the dispatch record's worktree {repo} does not exist (reaped?)"), 2)
        }
        if round == "1" {
            let head = git_text(&repo, &["rev-parse", "HEAD"]).unwrap_or_else(|e| die(&format!("{repo}: {e}"), 2));
            let base = p.get("--base").unwrap_or(head);
            let branch = git_text(&repo, &["branch", "--show-current"]).unwrap_or_default();
            let on = if branch.is_empty() { "detached HEAD".to_string() } else { format!("branch `{branch}`") };
            lines = vec![
                format!("Final fix wave, round 1. You are a fresh fixer for the whole branch: {repo} ({on})."),
                format!(
                    "Read {findings} first: those are the requirements, each item with the controller's ruling, which is binding. Fix what it lists, as written."
                ),
                format!("The final review saw the branch at {base}; start from there."),
            ];
        } else {
            // an explicit --base wins: work can land after the last recorded fix (2026-11-04)
            let Some(base) = p.get("--base").or(last_fix_head) else {
                die(&format!("no earlier final fix round recorded; round {round} needs --base <sha>"), 1)
            };
            lines = vec![
                format!("Final fix wave, round {round}."),
                format!("Read {findings} first: those are the requirements. Fix what it lists, as written."),
                format!("Same worktree as before. This round starts from {base}."),
            ];
        }
    } else {
        let Some(done) = evs.iter().rev().find(|e| kind_of(e) == "done" && names_task(e, &task)) else {
            die(&format!("no done record for task {task}; a fix round resumes a task that reported"), 1)
        };
        // the later of the last fix record and the last done record: a round reported with `done` and never
        // recorded with `fix` still moves the base (2026-11-05)
        let at = |k: &str| evs.iter().rposition(|e| kind_of(e) == k && names_task(e, &task));
        // a fix round dispatched to its own worktree (0.26.0): its worktree, and its base for the round it names
        let round_rec = crate::review::round_record(&evs, &task).map(|i| &evs[i]);
        let base = match (round_rec.filter(|r| r.get("round").and_then(Value::as_u64).map(|n| n.to_string()) == Some(round.clone())), at("fix"), last_fix_head) {
            (Some(r), _, _) => s(r, "base"),
            (None, Some(f), Some(h)) if at("done").is_none_or(|d| f > d) => h,
            _ => s(done, "commit"),
        };
        let on = |wt: &str| {
            let branch = git_text(wt, &["branch", "--show-current"]).unwrap_or_default();
            if branch.is_empty() { "detached HEAD".to_string() } else { format!("branch `{branch}`") }
        };
        let round_wt = round_rec.map(|r| worktree_of(r, &find_root(&workspace)));
        if let Some(wt) = round_wt.as_ref().filter(|wt| !Path::new(wt).is_dir()) {
            die(&format!("the fix round's worktree {wt} does not exist (reaped?)"), 2)
        }
        if fresh {
            let Some(dispatch) = evs.iter().rev().find(|e| kind_of(e) == "dispatch" && names_task(e, &task)) else {
                die(&format!("no dispatch record for task {task}"), 1)
            };
            let first = evs.iter().find(|e| kind_of(e) == "dispatch" && names_task(e, &task)).unwrap_or(dispatch);
            let wt = round_wt.clone().unwrap_or_else(|| worktree_of(dispatch, &find_root(&workspace)));
            if !Path::new(&wt).is_dir() {
                die(&format!("the dispatch record's worktree {wt} does not exist (reaped?)"), 2)
            }
            let on = on(&wt);
            let brief = ["dispatch", "brief"]
                .iter()
                .map(|k| format!("{workspace}/task-{task}-{k}.md"))
                .find(|f| Path::new(f).is_file())
                .unwrap_or_else(|| match locate_plan(&p, &evs, &find_root(&workspace)) {
                    Ok(plan) => format!("the Task {task} section of {}", plan.display()),
                    Err(_) => format!("the Task {task} section of the plan"),
                });
            lines = vec![
                format!("Fix round {round} for Task {task}. You are a fresh implementer: earlier rounds were other agents', and you have no memory of them."),
                format!("The worktree is {wt} ({on}). Work and commit only there."),
                format!("Read {findings} first: those are the requirements. Fix what it lists, as written."),
                format!(
                    "Before you change code, read the task: its brief ({brief}), its report ({workspace}/task-{task}-report.md), and its commits so far (`git log --oneline {}..{base}` in the worktree).",
                    s(first, "base")
                ),
                format!("This round starts from {base}."),
            ];
        } else {
            let where_ = match &round_wt {
                Some(wt) => format!("The worktree is {wt} ({}). Work and commit only there. This round starts from {base}.", on(wt)),
                None => format!("Same worktree as before. This round starts from {base}."),
            };
            lines = vec![
                format!("Fix round {round} for Task {task}."),
                format!("Read {findings} first: those are the requirements. Fix what it lists, as written."),
                where_,
            ];
        }
    }
    lines.extend(all_notes(&p));
    let rules = format!("{workspace}/standing-rules.md");
    if Path::new(&rules).is_file() {
        lines.push(format!("Standing rules, still binding: {rules}"));
    }
    if is_final {
        let notes = std::fs::read_to_string(format!("{workspace}/dispatch-notes.md")).ok();
        lines.extend(notes.map(|n| format!("The controller's corrections to the plan ({workspace}/dispatch-notes.md); they win over the brief:\n\n{}", n.trim_end())));
    } else {
        lines.extend(notes_text(&workspace, &task));
    }
    lines.extend(gate_text(&workspace, &task, locate_plan(&p, &evs, &find_root(&workspace)).ok().as_deref()));
    lines.push(
        "To prove a RED with redrun, commit first: redrun refuses a file that differs from HEAD.".into(),
    );
    let report = if is_final {
        format!("{workspace}/task-final-fix-report.md")
    } else {
        format!("{workspace}/task-{task}-report.md")
    };
    if is_final && round == "1" {
        lines.push("Make one commit per finding (or per natural pair).".into());
        lines.push(format!("Write your fix report to {report}."));
    } else {
        // 2026-10-22: an implementer reported an append that Edit had refused.
        lines.push(format!(
            "Append your fix report section to {report} with Read then Edit, and check it is there."
        ));
    }
    lines.push(
        "Hand back in one message: the verdict, the commit sha, the gate line, and what the controller does next."
            .into(),
    );

    let file = match (is_final, round == "1") {
        (true, true) => format!("{out_dir}/task-final-fix-brief.md"),
        (true, false) => format!("{out_dir}/task-final-fix-{round}.md"),
        _ => format!("{out_dir}/task-{task}-fix-{round}.md"),
    };
    let text = lines.join("\n\n") + "\n";
    if std::fs::read_to_string(&file).is_ok_and(|old| old != text) {
        die(&format!("{file} exists and differs; not overwritten (another round: --round <R>)"), 1)
    }
    let sentence = format!("Read {file} and follow it.");
    let agent = p.on("--agent-text").then(|| {
        crate::agent_text::block(&workspace, "implementer", &task, locate_plan(&p, &evs, &find_root(&workspace)).ok().as_deref(), &sentence)
    });
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        die(&format!("cannot create {out_dir}: {e}"), 1)
    }
    if let Err(e) = std::fs::write(&file, text) {
        die(&format!("cannot write {file}: {e}"), 1)
    }
    println!("wrote {file}");
    if fresh {
        println!("dispatch \"Fix round {round} for Task {task}\": {sentence}");
    } else if !is_final {
        println!("send \"Fix round {round} for Task {task}\": {sentence}");
    } else if round == "1" {
        println!("dispatch \"Final fix wave\": {sentence}");
    } else {
        println!("send \"Final fix wave, round {round}\": {sentence}");
    }
    if let Some(a) = agent {
        println!("{a}");
    }
}

pub fn cmd_dispatch_prompt(args: &[String]) {
    let spec = Spec {
        verb: "dispatch-prompt",
        flags: &[
            ("--brief", Val, "<file>"),
            ("--note", Val, "<text>"),
            ("--out", Val, "<dir>"),
            ("--templates", Val, "<dir>"),
            ("--agent-text", crate::Arity::Switch, ""),
        ],
    };
    let p = parse(&spec, args);
    if p.pos.len() > 1 {
        die(&format!("unexpected argument(s): {} (quote text that has spaces)\n{USAGE}", p.pos[1..].join(" ")), 2)
    }
    let Some(task) = p.pos.first().cloned().filter(|x| !x.is_empty()) else { die(USAGE, 2) };

    let t = resolve(&p);
    let evs = load(&t);
    let workspace = abs(t.jsonl.trim_end_matches("/progress.jsonl"));
    let root = find_root(&workspace);
    let out_dir = p.get("--out").map(|d| abs(&d)).unwrap_or_else(|| workspace.clone());

    // the dispatch record: the worktree, the base and the model
    let Some(dispatch) = evs.iter().rev().find(|e| kind_of(e) == "dispatch" && names_task(e, &task)) else {
        die(
            &format!(
                "no dispatch record for task {task}; record it first: regesta dispatch {task} --model <m> --worktree <path> --base <sha>"
            ),
            1,
        )
    };
    let repo = worktree_of(dispatch, &root);
    // `dispatch --base root`: the task creates the repo, so the path may not exist yet and has no HEAD
    // (0.14.0; a controller made an empty root commit to get past three refusals).
    let new_repo = s(dispatch, "base") == "root";
    if !new_repo && !Path::new(&repo).is_dir() {
        die(&format!("the dispatch record's worktree {repo} does not exist (reaped?)"), 2)
    }
    let model = s(dispatch, "model");
    // without its own .git, `git -C` would answer for a repo that holds the path
    let head = if new_repo && !Path::new(&repo).join(".git").exists() {
        Err(String::new())
    } else {
        git_text(&repo, &["rev-parse", "--short=8", "HEAD"])
    };
    let on = match head {
        Err(_) if new_repo => "a new repo: the task creates it".to_string(),
        Err(e) => die(&format!("{repo}: {e}"), 2),
        Ok(head) => match git_text(&repo, &["branch", "--show-current"]).unwrap_or_default() {
            b if b.is_empty() => format!("HEAD {head}"),
            b => format!("branch `{b}`, HEAD {head}"),
        },
    };

    // the implementer reads the plan in the worktree, so it must hold the main checkout's (0.19.0)
    if let (false, Some(r), Ok(plan)) = (new_repo, &root, locate_plan(&p, &evs, &root))
        && let Some(why) = plan_behind(r, &plan, &repo)
    {
        die(&why, 1)
    }

    // the brief: --brief, else the workspace's, else cut from the plan; none is a refusal
    let mut writes: Vec<(String, String)> = Vec::new();
    let mut stdout: Vec<String> = Vec::new();
    let (brief_path, brief) = match p.get("--brief") {
        Some(b) => {
            let text = std::fs::read_to_string(&b).unwrap_or_else(|e| die(&format!("--brief {b}: {e}"), 2));
            (abs(&b), text)
        }
        None => {
            let ws_brief = format!("{workspace}/task-{task}-brief.md");
            match std::fs::read_to_string(&ws_brief) {
                Ok(text) => (ws_brief, text),
                Err(_) => {
                    let (plan_path, plan) = find_plan(&p, &evs, &root);
                    let text = match cut_brief(&plan, &task) {
                        Some(c) => {
                            eprintln!("regesta: dispatch-prompt: the brief is {plan_path} lines {}-{} ({})", c.from, c.to, c.end);
                            c.text
                        }
                        None => String::new(),
                    };
                    let dest = format!("{out_dir}/task-{task}-brief.md");
                    stdout.push(format!("wrote {dest} (extracted from the plan)"));
                    writes.push((dest.clone(), text.clone()));
                    (dest, text)
                }
            }
        }
    };
    if brief.trim().is_empty() {
        die(
            &format!("no brief for task {task} (no 'Task {task}' heading in the plan, or {brief_path} is empty); write one and pass --brief <file>; nothing written"),
            1,
        )
    }
    let name = task_name(&brief, &task);

    // the context, in the order the implementer reads it
    let mut context: Vec<String> = all_notes(&p);
    let rules = format!("{workspace}/standing-rules.md");
    if Path::new(&rules).is_file() {
        context.push(format!("Read first: {rules} — how to work here. Binding."));
    }
    context.extend(notes_text(&workspace, &task));
    context.extend(previous(&evs, &task, &repo));
    context.extend(gate_text(&workspace, &task, locate_plan(&p, &evs, &root).ok().as_deref()));

    let tpath = format!("{}/implementer-prompt.md", find_templates(&p).trim_end_matches('/'));
    let ttext = std::fs::read_to_string(&tpath).unwrap_or_else(|e| die(&format!("cannot read template {tpath}: {e}"), 1));
    let template = extract_prompt(&tpath, &ttext);
    if !template.contains("Task N:") {
        die(&format!("template changed: {tpath} has no \"Task N:\"; nothing written"), 1)
    }
    let template = template.replace("Task N:", &format!("Task {task}:"));
    let report = format!("{workspace}/task-{task}-report.md");
    let vals = vec![
        ("task name", name.clone()),
        ("BRIEF_FILE", brief_path.clone()),
        (SCENE, context.join("\n\n")),
        ("directory", format!("{repo} ({on})")),
        ("REPORT_FILE", report),
    ];
    let prompt = check_and_fill(&template, &tpath, &vals, &[SCENE]);
    let prompt_file = format!("{out_dir}/task-{task}-dispatch.md");
    let sentence = format!("Read {prompt_file} and follow it.");
    let agent = p.on("--agent-text").then(|| {
        crate::agent_text::block(&workspace, "implementer", &task, locate_plan(&p, &evs, &root).ok().as_deref(), &sentence)
    });
    stdout.insert(0, format!("wrote {prompt_file} (template {tpath})"));
    stdout.push(format!("dispatch \"Implement Task {task}: {name}\" (model {model}): {sentence}"));
    stdout.extend(agent);
    writes.push((prompt_file, prompt));

    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        die(&format!("cannot create {out_dir}: {e}"), 1)
    }
    for (path, text) in &writes {
        if let Err(e) = std::fs::write(path, text) {
            die(&format!("cannot write {path}: {e}"), 1)
        }
    }
    for l in stdout {
        println!("{l}");
    }
}

fn all_notes(p: &crate::Parsed) -> Vec<String> {
    p.vals.iter().filter(|(f, _)| f == "--note").map(|(_, v)| v.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::task_name;

    #[test]
    fn the_name_is_the_heading_after_the_task_number() {
        assert_eq!(task_name("### Task 16: SectionCard\n\nbody", "16"), "SectionCard");
        assert_eq!(task_name("# Task 15a — fixes from the look\n", "15a"), "fixes from the look");
        assert_eq!(task_name("# Fix the segments\n", "15a"), "Fix the segments");
        assert_eq!(task_name("### Task 16b: other\n", "16"), "Task 16b: other");
    }
}
