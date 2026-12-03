//! `security-prompt`: the brief for the branch's own security review. Its frame is the
//! same for every plan (read-only rules, the diff, what binds, the report's shape); the threat model
//! is judgment, so the controller writes it in a file and the brief quotes it whole.

use crate::dispatch::names_task;
use crate::review::{abs, all, find_plan, find_root, git_text, kind_of, plan_repos, resolve_repo, s, sections, worktree_of, RepoSpec};
use crate::{Arity, Spec, die, load, parse, resolve};

use Arity::Value as Val;

const USAGE: &str = "usage: regesta security-prompt --threats <file> [--task <n> [--repo <dir>]] [--spec <file>] [--base <sha>] [--head <sha>] [--note <text>]... [--out <dir>] [--agent-text]";

/// The first path to a spec (`…/specs/….md`) the plan names, as written.
fn spec_in(plan: &str) -> Option<String> {
    plan.split(|c: char| c.is_whitespace() || matches!(c, '`' | '(' | ')' | '[' | ']' | '<' | '>' | ','))
        .find(|w| w.contains("specs/") && w.ends_with(".md"))
        .map(str::to_string)
}

pub fn cmd_security_prompt(args: &[String]) {
    let spec = Spec {
        verb: "security-prompt",
        flags: &[
            ("--threats", Val, "<file>"),
            ("--spec", Val, "<file>"),
            ("--base", Val, "<sha>"),
            ("--head", Val, "<sha>"),
            ("--note", Val, "<text>"),
            ("--out", Val, "<dir>"),
            ("--task", Val, "<n>"),
            ("--repo", Val, "<dir>"),
            ("--agent-text", Arity::Switch, ""),
        ],
    };
    let p = parse(&spec, args);
    if !p.pos.is_empty() {
        die(&format!("unexpected argument(s): {}\n{USAGE}", p.pos.join(" ")), 2)
    }
    let Some(threats_path) = p.get("--threats") else {
        die(&format!("security-prompt needs --threats <file>: the threat model is the controller's judgment (what to assume, where to look hardest, the open items to settle); the brief quotes it whole\n{USAGE}"), 2)
    };
    let threats = std::fs::read_to_string(&threats_path).unwrap_or_else(|e| die(&format!("--threats {threats_path}: {e}"), 2));
    if threats.trim().is_empty() {
        die(&format!("--threats {threats_path} is empty"), 2)
    }

    let t = resolve(&p);
    let evs = load(&t);
    let workspace = abs(t.jsonl.trim_end_matches("/progress.jsonl"));
    let root = find_root(&workspace);
    let out_dir = p.get("--out").map(|d| abs(&d)).unwrap_or_else(|| workspace.clone());
    let (plan_path, plan) = find_plan(&p, &evs, &root);

    let task = p.get("--task");
    if p.get("--repo").is_some() && task.is_none() {
        die(&format!("--repo goes with --task\n{USAGE}"), 2)
    }
    let repos: Vec<_> = if let Some(task) = &task {
        // one task's own commits: its first dispatch base to its last passing gate (2026-11-05:
        // a task added after the final review got the track's range, and its own diff was not in it)
        let mine = |k: &'static str| evs.iter().filter(move |e| !crate::render::retracted(e) && kind_of(e) == k && names_task(e, task));
        let Some(first) = mine("dispatch").next() else { die(&format!("no dispatch record for task {task}"), 1) };
        let dir = p.get("--repo").unwrap_or_else(|| worktree_of(mine("dispatch").next_back().unwrap_or(first), &root));
        if !std::path::Path::new(&dir).is_dir() {
            die(&format!("the worktree {dir} does not exist (reaped?); pass --repo <dir>"), 2)
        }
        let head = p.get("--head").or_else(|| mine("gate").rfind(|g| s(g, "result") == "pass").map(|g| s(g, "head")));
        let base = p.get("--base").unwrap_or_else(|| s(first, "base"));
        vec![resolve_repo(&RepoSpec { dir, base: Some(base.clone()), head }, Some(base))]
    } else {
        // the branch's own commits: each repository from its first dispatch base to its last passing gate
        let found = plan_repos(&evs, &root);
        if found.is_empty() {
            die("no dispatch record names a worktree that exists; nothing to review", 1)
        }
        if found.len() > 1 && (p.get("--base").is_some() || p.get("--head").is_some()) {
            die("--base and --head name one repository's range; this plan has several", 2)
        }
        found
            .into_iter()
            .map(|r| {
                let head = p.get("--head").or(r.final_head.clone()).or(r.head.clone());
                let base = p.get("--base").unwrap_or(r.base.clone());
                resolve_repo(&RepoSpec { dir: r.path, base: Some(base.clone()), head }, Some(base))
            })
            .collect()
    };
    let several = repos.len() > 1;
    // every round gets its own files: round 1 `security-review[-task<n>]`, then `…-r2`, `…-r3`; none is overwritten
    let stem0 = match &task {
        Some(t) => format!("security-review-task{t}"),
        None => "security-review".to_string(),
    };
    let taken = |stem: &str| {
        let mut names = vec![format!("{stem}-brief.md"), format!("{stem}.diff"), format!("{stem}.md")];
        names.extend(repos.iter().map(|r| format!("{stem}-{}.diff", r.name)));
        names.iter().any(|n| std::path::Path::new(&format!("{out_dir}/{n}")).exists() || std::path::Path::new(&format!("{workspace}/{n}")).exists())
    };
    let (round, stem) = (1..)
        .map(|r| (r, if r == 1 { stem0.clone() } else { format!("{stem0}-r{r}") }))
        .find(|(_, s)| !taken(s))
        .unwrap_or((1, stem0.clone()));
    let mut diff_lines: Vec<String> = Vec::new();
    let mut writes: Vec<(String, Vec<u8>)> = Vec::new();
    for r in &repos {
        let file = if several { format!("{out_dir}/{stem}-{}.diff", r.name) } else { format!("{out_dir}/{stem}.diff") };
        let range = format!("{}..{}", r.b7, r.h7);
        let files = git_text(&r.path, &["diff", "--name-only", &range]).map(|t| t.lines().count()).unwrap_or(0);
        let branch = git_text(&r.path, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_else(|_| "?".into());
        diff_lines.push(format!(
            "- **{}** (`{}`, branch `{branch}`): `git diff {range}`, {} commit(s), {files} file(s), written to `{file}`. \
             `git log --oneline {range}` lists the commits. Read the diff whole; open the code around it in that worktree.",
            r.name, r.path, r.commits
        ));
        writes.push((file, sections(r)));
    }
    let spec_line = match p.get("--spec").or_else(|| spec_in(&plan)) {
        Some(s) => format!("- The spec: `{s}`, its threat table and every rule that names input, a route, a session or an export."),
        None => "- The spec: the plan names none; the plan is the only binding text.".to_string(),
    };
    let title = plan.lines().find(|l| l.starts_with("# ")).map(|l| l[2..].trim().trim_end_matches("Implementation Plan").trim_end_matches([' ', '—', '-']).to_string()).unwrap_or_else(|| plan_path.clone());
    let notes: Vec<String> = all(&p, "--note").into_iter().filter(|n| !n.trim().is_empty()).collect();
    let report = format!("{workspace}/{stem}.md");

    let mut b = vec![
        format!("# Security review: {title}, the branch's own diff"),
        "You review one branch's own commits for security defects, before it merges. Read-only: you change no file in any \
         checkout, you start no subagents, and you never apply a patch to the real files. A probe or a mutation runs in a \
         throwaway copy outside every checkout (your scratchpad), deleted when you finish. Search only inside the \
         worktrees below, the main checkout and a dependency's own source; never from `/` or your home directory. \
         Contact no host but documentation sites. Never print a credential or a personal value. If a safety hook blocks a \
         command, stop and say what it asked."
            .to_string(),
        "## The diff".to_string(),
        diff_lines.join("\n"),
        "## What binds".to_string(),
        format!(
            "- The plan: `{plan_path}`, its Global Constraints and Review Focus.\n{spec_line}\n\
             - Rulings already made, and the open deferrals: `{workspace}/progress.md` (`regesta rulings`, `regesta deferred --open`). \
             A finding that contradicts a ruling is still a finding: say which ruling and why.\n\
             - The task reviews' findings, already fixed: `task-*-findings-r*.md` in `{workspace}`. Re-attack them; do not assume them."
        ),
        "## The threat model (binding)".to_string(),
        threats.trim_matches('\n').to_string(),
    ];
    if !notes.is_empty() {
        b.push("## Notes from the controller".to_string());
        b.push(notes.iter().map(|n| format!("- {n}")).collect::<Vec<_>>().join("\n"));
    }
    b.push("## Check against".to_string());
    b.push(
        "OWASP ASVS, the OWASP Top 10 and the cheat sheets that apply. A gap against published guidance is a finding. \
         For each finding: its label, the severity letter and a number (`C1`, `H1`, `M1`, `L1`), at the start of its \
         heading or its bold first line, so `regesta findings` can cut it; the severity (Critical, High, Medium, Low); \
         `file:line` at the head above; the input or request that does it, and who can send it; what happens and who \
         loses what; how you proved it (a test or a mutation in your copy, or a reading: say which); the smallest fix. \
         Put an informational item under `Info` with an `I` label. Then what you checked and found sound, and what you \
         could not check."
            .to_string(),
    );
    b.push("## Your report".to_string());
    b.push(format!(
        "Write the full report to `{report}`. If the harness refuses the write, the report is your final message. \
         Final message, under 12 lines: the counts by severity, each Critical and High in one line, and the report path."
    ));
    let brief = format!("{out_dir}/{stem}-brief.md");
    writes.push((brief.clone(), (b.join("\n\n") + "\n").into_bytes()));
    let sentence = format!("Read {brief} and follow it.");
    // the branch's review has no task: `findings final` takes its report, so `{task}` is `final`
    let agent = p.on("--agent-text").then(|| {
        let plan = Some(std::path::Path::new(&plan_path));
        crate::agent_text::block(&workspace, "reviewer", task.as_deref().unwrap_or("final"), plan, &sentence)
    });

    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        die(&format!("cannot create {out_dir}: {e}"), 1)
    }
    for (path, bytes) in &writes {
        std::fs::write(path, bytes).unwrap_or_else(|e| die(&format!("cannot write {path}: {e}"), 1));
    }
    for (path, bytes) in &writes {
        println!("wrote {path} ({} bytes)", bytes.len());
    }
    let what = match (&task, round) {
        (Some(t), 1) => format!("Security review of Task {t}"),
        (Some(t), r) => format!("Security review of Task {t}, round {r}"),
        (None, 1) => "Security review".to_string(),
        (None, r) => format!("Security review, round {r}"),
    };
    println!("dispatch \"{what}\": {sentence}");
    // a task's report joins that task's own findings; the branch's joins the final review's (`findings final`)
    let (agent_task, findings) = match &task {
        Some(t) => (t.as_str(), format!("regesta findings {t} --review <task {t} review>")),
        None => ("security", "regesta findings final --review <final review>".to_string()),
    };
    println!("then: regesta agent {agent_task} security <id> --model <m>; on its hand-back: {findings} --review {report}");
    if let Some(a) = agent {
        println!("{a}");
    }
}
