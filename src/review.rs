//! `review-prompt` and `rereview-prompt`: the superpowers reviewer prompts, filled from the
//! plan's workspace. Nothing here writes to the ledger; every file is built in memory,
//! checked for leftover placeholders, and only then written.

use crate::{Arity, Parsed, Spec, die, load, parse, repo_root, resolve};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use Arity::Value as Val;

/// What only the final review reports: the controller acts on each line before the merge.
const FINAL_SECTIONS: &str = "
## Two more sections in your report

Put these after Issues, before the Assessment.

### Rulings as the code holds them

One line per ruling in the constraints file, and per (Q<n>) or (B<n>) ruling the plan names:
its number, then `held`, `not held` or `partly`, with file:line.

### Open deferrals

One line for each open deferral that you judged, in exactly this form, because `regesta deferred --verdicts` reads it:

`D<n>: closed|gone|may stay|open — <why in one sentence> (<file:line>)`

- `closed`: the code now does what the deferral asked.
- `gone`: the code that the deferral names no longer exists.
- `may stay`: it is still open, and it may stay open; it goes to the board.
- `open`: it must be fixed before the merge.

Write no line for a deferral that you did not judge.
";

/// Added to every reviewer prompt: a heading ends a findings section, a plain label does not (2026-11-11).
const CHECKS_LINE: &str = "
Put any list of checks you ran under its own `#### Checks` heading after the findings, never as bullets inside a Critical, Important or Minor section.
";

const FALLBACK_START: &str = "If the diff file is missing, fetch the diff yourself:";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Review,
    Rereview,
}

// ---- small helpers ----

pub(crate) fn abs(p: &str) -> String {
    std::path::absolute(p)
        .map(|x| x.to_string_lossy().to_string())
        .unwrap_or_else(|_| p.to_string())
}

/// Resolves `.` and `..` lexically, so `--repo ..` is named by the directory it is.
fn normalize(p: &str) -> String {
    let mut out = PathBuf::new();
    for c in Path::new(p).components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out.to_string_lossy().to_string()
}

fn base_name(p: &str) -> String {
    Path::new(p.trim_end_matches('/'))
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| p.to_string())
}

pub(crate) fn all(p: &Parsed, flag: &str) -> Vec<String> {
    p.vals
        .iter()
        .filter(|(f, _)| f == flag)
        .map(|(_, v)| v.clone())
        .collect()
}

/// The last value given, empty included (an empty `--base` means the empty tree).
fn raw(p: &Parsed, flag: &str) -> Option<String> {
    p.vals.iter().rev().find(|(f, _)| f == flag).map(|(_, v)| v.clone())
}

pub(crate) fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

pub(crate) fn kind_of(v: &Value) -> &str {
    v.get("kind").and_then(Value::as_str).unwrap_or("")
}

/// True when `text` holds `needle` at least once with a non-digit (or nothing) after it.
fn has_unnumbered(text: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(i) = text[from..].find(needle) {
        let end = from + i + needle.len();
        if !text[end..].starts_with(|c: char| c.is_ascii_digit()) {
            return true;
        }
        from = end;
    }
    false
}

fn starts_unnumbered(text: &str, prefix: &str) -> bool {
    text.starts_with(prefix) && !text[prefix.len()..].starts_with(|c: char| c.is_ascii_digit())
}

pub(crate) fn trim_blank_edges(mut lines: Vec<String>) -> Vec<String> {
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let lead = lines.iter().take_while(|l| l.trim().is_empty()).count();
    lines.drain(..lead);
    lines
}

// ---- git ----

fn git_raw(repo: &str, args: &[&str]) -> Result<Output, String> {
    Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["-c", "color.ui=never", "-c", "core.pager=cat"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run git: {e}"))
}

fn git_bytes(repo: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let o = git_raw(repo, args)?;
    if o.status.success() {
        Ok(o.stdout)
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

pub(crate) fn git_text(repo: &str, args: &[&str]) -> Result<String, String> {
    git_bytes(repo, args).map(|b| String::from_utf8_lossy(&b).trim().to_string())
}

pub(crate) struct RepoSpec {
    pub dir: String,
    pub base: Option<String>,
    pub head: Option<String>,
}

fn parse_repo_spec(v: &str) -> RepoSpec {
    if !Path::new(v).is_dir()
        && let Some((dir, rest)) = v.rsplit_once('@')
    {
        let (base, head) = match rest.split_once("..") {
            Some((b, h)) => (b.to_string(), Some(h.to_string()).filter(|h| !h.is_empty())),
            None => (rest.to_string(), None),
        };
        return RepoSpec {
            dir: dir.to_string(),
            base: Some(base),
            head,
        };
    }
    RepoSpec {
        dir: v.to_string(),
        base: None,
        head: None,
    }
}

pub(crate) struct Repo {
    pub name: String,
    pub path: String,
    empty: bool,
    /// What the package header shows: the resolved commit, or the empty tree's hash.
    base_ref: String,
    head_ref: String,
    pub b7: String,
    pub h7: String,
    pub commits: usize,
}

pub(crate) fn resolve_repo(spec: &RepoSpec, base_given: Option<String>) -> Repo {
    let path = normalize(&abs(&spec.dir));
    if !Path::new(&path).is_dir() {
        die(
            &format!(
                "repo {path} does not exist (the dispatch record's worktree may have been reaped; pass --repo <dir>)"
            ),
            2,
        )
    }
    let name = base_name(&path);
    let Some(base_in) = base_given else {
        die("no base: pass --base", 2)
    };
    let empty = matches!(base_in.as_str(), "" | "root" | "none");
    let head_in = spec.head.clone().unwrap_or_else(|| "HEAD".into());
    let base_ref = if empty {
        let tree = git_text(&path, &["hash-object", "-t", "tree", "/dev/null"])
            .unwrap_or_else(|e| die(&format!("cannot compute the empty tree in {path}: {e}"), 2));
        git_text(&path, &["rev-parse", "--verify", &format!("{tree}^{{tree}}")])
            .unwrap_or_else(|e| die(&format!("cannot resolve the empty tree in {path}: {e}"), 2))
    } else {
        git_text(&path, &["rev-parse", "--verify", &format!("{base_in}^{{commit}}")])
            .unwrap_or_else(|e| die(&format!("cannot resolve base '{base_in}' in {path}: {e}"), 2))
    };
    let head_ref = git_text(&path, &["rev-parse", "--verify", &format!("{head_in}^{{commit}}")])
        .unwrap_or_else(|e| die(&format!("cannot resolve head '{head_in}' in {path}: {e}"), 2));
    let short = |x: &str| git_text(&path, &["rev-parse", "--short", x]).unwrap_or_else(|_| x.chars().take(7).collect());
    let h7 = short(&head_ref);
    let b7 = if empty { "root".to_string() } else { short(&base_ref) };
    let commits = if empty {
        let n = git_text(&path, &["rev-list", "--count", &head_ref]).unwrap_or_default();
        n.parse().unwrap_or(0)
    } else {
        let anc = git_raw(&path, &["merge-base", "--is-ancestor", &base_ref, &head_ref]).unwrap_or_else(|e| die(&e, 1));
        if !anc.status.success() {
            die(
                &format!("base {b7} is not an ancestor of head {h7} in {path}: {b7}..{h7}"),
                1,
            )
        }
        let n = git_text(&path, &["rev-list", "--count", &format!("{base_ref}..{head_ref}")]).unwrap_or_default();
        n.parse().unwrap_or(0)
    };
    if commits == 0 {
        die(&format!("empty commit range {b7}..{h7} in {path} (a fix round in another worktree: record it with `regesta dispatch <task> --round <R> --model <m> --worktree <path> --base <sha>`, or pass --repo <worktree>)"), 1)
    }
    Repo {
        name,
        path,
        empty,
        base_ref,
        head_ref,
        b7,
        h7,
        commits,
    }
}

/// One repo's three sections, as `scripts/review-package` writes them.
pub(crate) fn sections(r: &Repo) -> Vec<u8> {
    let range = format!("{}..{}", r.base_ref, r.head_ref);
    let (log, stat, diff): (Vec<&str>, Vec<&str>, Vec<&str>) = if r.empty {
        (
            vec!["log", "--oneline", &r.head_ref],
            vec!["diff", "--no-ext-diff", "--stat", &r.base_ref, &r.head_ref],
            vec!["diff", "--no-ext-diff", "-U10", &r.base_ref, &r.head_ref],
        )
    } else {
        (
            vec!["log", "--oneline", &range],
            vec!["diff", "--no-ext-diff", "--stat", &range],
            vec!["diff", "--no-ext-diff", "-U10", &range],
        )
    };
    let run = |args: &[&str]| {
        git_bytes(&r.path, args).unwrap_or_else(|e| die(&format!("git {} in {}: {e}", args.join(" "), r.path), 1))
    };
    let mut out: Vec<u8> = b"## Commits\n".to_vec();
    out.extend(run(&log));
    out.extend_from_slice(b"\n## Files changed\n");
    out.extend(run(&stat));
    out.extend_from_slice(b"\n## Diff\n");
    out.extend(run(&diff));
    out
}

fn package(task: &str, repos: &[Repo]) -> (String, Vec<u8>) {
    let mut out: Vec<u8> = Vec::new();
    if repos.len() == 1 {
        let r = &repos[0];
        out.extend(format!("# Review package: {}..{}\n\n", r.base_ref, r.head_ref).into_bytes());
        out.extend(sections(r));
        return (format!("review-{}..{}.diff", r.b7, r.h7), out);
    }
    out.extend(format!("# Review package: task {task}, {} repositories\n", repos.len()).into_bytes());
    for r in repos {
        out.extend(format!("\n# Repository: {} ({}) {}..{}\n\n", r.name, r.path, r.b7, r.h7).into_bytes());
        out.extend(sections(r));
    }
    let heads: Vec<&str> = repos.iter().map(|r| r.h7.as_str()).collect();
    (format!("review-task-{task}-{}.diff", heads.join("+")), out)
}

// ---- templates ----

pub(crate) fn find_templates(p: &Parsed) -> String {
    let mut tried: Vec<String> = Vec::new();
    if let Some(d) = p.get("--templates") {
        return d;
    }
    tried.push("--templates (not given)".into());
    if let Ok(d) = std::env::var("REGESTA_SDD_TEMPLATES")
        && !d.is_empty()
    {
        return d;
    }
    tried.push("REGESTA_SDD_TEMPLATES (not set)".into());
    let home = std::env::var("HOME").unwrap_or_default();
    let reg = format!("{home}/.claude/plugins/installed_plugins.json");
    let found = std::fs::read_to_string(&reg)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| {
            let plugins = v.get("plugins")?.as_object()?;
            let (_, arr) = plugins.iter().find(|(k, _)| k.starts_with("superpowers@"))?;
            let ip = arr.as_array()?.first()?.get("installPath")?.as_str()?.to_string();
            Some(format!("{ip}/skills/subagent-driven-development"))
        });
    match found {
        Some(d) => d,
        None => {
            tried.push(format!("{reg} (no superpowers@ plugin with an installPath)"));
            die(
                &format!(
                    "no SDD templates found; tried {}; pass --templates <dir>",
                    tried.join(", ")
                ),
                1,
            )
        }
    }
}

/// The body of the `prompt: |` block in the template's first code fence, dedented.
pub(crate) fn extract_prompt(path: &str, text: &str) -> String {
    let bad = || -> ! { die(&format!("template {path}: no \"prompt: |\" block in a code fence"), 1) };
    let lines: Vec<&str> = text.lines().collect();
    let indent_of = |l: &str| l.len() - l.trim_start().len();
    let Some(open) = lines.iter().position(|l| l.trim_start().starts_with("```")) else {
        bad()
    };
    let fence_indent = indent_of(lines[open]);
    let close = lines[open + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with("```") && indent_of(l) <= fence_indent)
        .map(|i| open + 1 + i)
        .unwrap_or(lines.len());
    let Some(pl) = lines[open + 1..close].iter().position(|l| l.trim() == "prompt: |") else {
        bad()
    };
    let body: Vec<&str> = lines[open + 1 + pl + 1..close].to_vec();
    let min = body
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| indent_of(l))
        .min()
        .unwrap_or(0);
    let dedented: Vec<String> = body
        .iter()
        .map(|l| {
            if l.len() >= min {
                l[min..].to_string()
            } else {
                l.trim_start().to_string()
            }
        })
        .collect();
    let mut dedented = dedented;
    while dedented.last().is_some_and(|l| l.trim().is_empty()) {
        dedented.pop();
    }
    dedented.join("\n") + "\n"
}

/// Replaces `[NAME]` for each given name in one pass (a value is never scanned again).
/// Names in `blank` fill with nothing: that variant is the one checked for leftovers.
fn fill(template: &str, vals: &[(&str, String)], blank: &[&str]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find('[') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let hit = after.find(']').and_then(|j| {
            let name = &after[..j];
            vals.iter().find(|(n, _)| *n == name).map(|(n, v)| (j, *n, v))
        });
        match hit {
            Some((j, n, v)) => {
                if !blank.contains(&n) {
                    out.push_str(v);
                }
                rest = &after[j + 1..];
            }
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Every `\[[A-Z][A-Z0-9_]+\]` in `text`, once each, in order.
fn leftovers(text: &str) -> Vec<String> {
    let b = text.as_bytes();
    let mut found: Vec<String> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'[' && i + 1 < b.len() && b[i + 1].is_ascii_uppercase() {
            let mut j = i + 2;
            while j < b.len() && (b[j].is_ascii_uppercase() || b[j].is_ascii_digit() || b[j] == b'_') {
                j += 1;
            }
            if j > i + 2 && j < b.len() && b[j] == b']' {
                let m = text[i..=j].to_string();
                if !found.contains(&m) {
                    found.push(m);
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    found
}

/// Several repositories: the template's fetch-it-yourself sentence names one range, so it goes.
fn replace_fallback(template: &str, path: &str, repos: &[Repo]) -> String {
    let changed = || -> ! {
        die(
            &format!(
                "template changed: the sentence from \"{FALLBACK_START}\" through the first \"`.\" is not in {path}"
            ),
            1,
        )
    };
    let Some(start) = template.find(FALLBACK_START) else {
        changed()
    };
    let Some(rel) = template[start + FALLBACK_START.len()..].find("`.") else {
        changed()
    };
    let end = start + FALLBACK_START.len() + rel + 2;
    let list: Vec<String> = repos.iter().map(|r| format!("{} ({})", r.name, r.path)).collect();
    format!(
        "{}The diff file covers {} repositories: {}.{}",
        &template[..start],
        repos.len(),
        list.join(", "),
        &template[end..]
    )
}

// ---- the plan ----

/// A dispatch record's worktree, resolved against the ledger's repo root when relative.
pub fn worktree_of(dispatch: &Value, root: &Option<String>) -> String {
    let w = s(dispatch, "worktree");
    if Path::new(&w).is_absolute() {
        return w;
    }
    match root {
        Some(r) => Path::new(r).join(&w).to_string_lossy().to_string(),
        None => w,
    }
}

/// One repository that the plan's tasks were dispatched to (0.15.0).
pub(crate) struct PlanRepo {
    pub name: String,
    /// The worktree of the latest dispatch record in this repository.
    pub path: String,
    /// The base of the first task dispatched here (each task counts by its latest dispatch record).
    pub base: String,
    /// The head of the last passing gate of a task dispatched here.
    pub head: Option<String>,
    /// The head of the last passing `final` or `final-fix` gate whose head is a commit of this repository.
    pub final_head: Option<String>,
    /// The base of the gate that gave `final_head`, else of the one that gave `head` (0.19.0).
    pub gated_from: Option<String>,
}

/// The repositories of a plan, in the order that their first task was dispatched. Worktrees of one
/// repository (one git common directory) are one repository. A worktree that does not exist is left out.
/// Seen 2026-10-26: a plan's Task 4 went to a second repository, and the final
/// package held that repository alone.
pub(crate) fn plan_repos(evs: &[Value], root: &Option<String>) -> Vec<PlanRepo> {
    let live: Vec<(usize, &Value)> = evs.iter().enumerate().filter(|(_, e)| !crate::render::retracted(e)).collect();
    let is_final = |t: &str| t == "final" || t == "final-fix";
    let tasks_of = |e: &Value| -> Vec<String> {
        let mut v: Vec<String> = e
            .get("tasks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect();
        if !s(e, "task").is_empty() {
            v.push(s(e, "task"));
        }
        v
    };
    // each task's latest dispatch record, in the order the tasks were first dispatched
    let mut latest: Vec<(String, usize)> = Vec::new();
    for (i, e) in live.iter().filter(|(_, e)| kind_of(e) == "dispatch") {
        for t in tasks_of(e).into_iter().filter(|t| !is_final(t)) {
            match latest.iter_mut().find(|(x, _)| *x == t) {
                Some(slot) => slot.1 = *i,
                None => latest.push((t, *i)),
            }
        }
    }
    let mut repos: Vec<(String, usize, PlanRepo)> = Vec::new();
    let mut task_repo: Vec<(String, usize)> = Vec::new();
    for (t, i) in &latest {
        let path = worktree_of(&evs[*i], root);
        if !Path::new(&path).is_dir() {
            continue;
        }
        let key = git_text(&path, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).unwrap_or(path.clone());
        let n = match repos.iter().position(|(k, _, _)| *k == key) {
            Some(n) => n,
            None => {
                let r = PlanRepo { name: String::new(), path: path.clone(), base: s(&evs[*i], "base"), head: None, final_head: None, gated_from: None };
                repos.push((key, *i, r));
                repos.len() - 1
            }
        };
        if *i > repos[n].1 {
            repos[n].1 = *i;
            repos[n].2.path = path;
        }
        task_repo.push((t.clone(), n));
    }
    for (_, e) in live.iter().filter(|(_, e)| kind_of(e) == "gate" && s(e, "result") == "pass") {
        let head = s(e, "head");
        if is_final(&s(e, "task")) {
            let has = |r: &PlanRepo| git_text(&r.path, &["cat-file", "-e", &format!("{head}^{{commit}}")]).is_ok();
            if let Some((_, _, r)) = repos.iter_mut().find(|(_, _, r)| has(r)) {
                r.final_head = Some(head);
                r.gated_from = Some(s(e, "base"));
            }
        } else if let Some((_, n)) = task_repo.iter().find(|(t, _)| tasks_of(e).contains(t)) {
            let r = &mut repos[*n].2;
            r.head = Some(head);
            if r.final_head.is_none() {
                r.gated_from = Some(s(e, "base"));
            }
        }
    }
    repos
        .into_iter()
        .map(|(_, _, mut r)| {
            r.name = base_name(&r.path);
            r
        })
        .collect()
}

pub fn find_root(workspace: &str) -> Option<String> {
    Path::new(workspace)
        .ancestors()
        .find(|a| a.join(".superpowers").exists())
        .map(|a| a.to_string_lossy().to_string())
}

pub(crate) fn find_plan(p: &Parsed, evs: &[Value], root: &Option<String>) -> (String, String) {
    let c = locate_plan(p, evs, root).unwrap_or_else(|e| die(&e, 1));
    let t = std::fs::read_to_string(&c).unwrap_or_else(|e| die(&format!("cannot read {}: {e}", c.display()), 1));
    (c.to_string_lossy().to_string(), t)
}

/// The plan file: `--plan`, else `REGESTA_PLAN`, else the init record's; a relative path tried against the
/// ledger's root, then the cwd.
pub(crate) fn locate_plan(p: &Parsed, evs: &[Value], root: &Option<String>) -> Result<PathBuf, String> {
    let env = std::env::var("REGESTA_PLAN").ok().filter(|x| !x.is_empty());
    let named = p.get("--plan").or(env).or_else(|| {
        evs.iter()
            .find(|e| kind_of(e) == "init")
            .map(|e| s(e, "plan"))
            .filter(|x| !x.is_empty())
    });
    let Some(named) = named else {
        return Err("the ledger has no init record naming a plan; pass --plan <plan-file>".into());
    };
    let cands: Vec<PathBuf> = if Path::new(&named).is_absolute() {
        vec![PathBuf::from(&named)]
    } else {
        let mut v = Vec::new();
        if let Some(r) = root {
            v.push(Path::new(r).join(&named));
        }
        v.push(abs(&named).into());
        v
    };
    if let Some(c) = cands.iter().find(|c| c.is_file()) {
        return Ok(c.clone());
    }
    let tried: Vec<String> = cands.iter().map(|c| c.display().to_string()).collect();
    Err(format!("plan file '{named}' not found; tried {}", tried.join(", ")))
}

/// The plan's `## <name>` section: lines after the heading up to the next `## ` heading or `---`.
pub(crate) fn plan_section(plan: &str, name: &str) -> Option<Vec<String>> {
    let mut infence = false;
    let mut cur: Option<Vec<String>> = None;
    for l in plan.lines() {
        if l.starts_with("```") {
            infence = !infence;
        }
        if cur.is_none() {
            if !infence && l.trim_end() == format!("## {name}") {
                cur = Some(Vec::new());
            }
            continue;
        }
        if !infence && (l.starts_with("## ") || l.trim_end() == "---") {
            break;
        }
        cur.as_mut().unwrap().push(l.to_string());
    }
    cur.map(trim_blank_edges)
}

fn focus_items(section: &[String]) -> Vec<String> {
    let mut items: Vec<Vec<String>> = Vec::new();
    for l in section {
        let digits = l.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && l[digits..].starts_with(". ") {
            items.push(vec![l.clone()]);
        } else if let Some(last) = items.last_mut() {
            last.push(l.clone());
        }
    }
    items.into_iter().map(|it| trim_blank_edges(it).join("\n")).collect()
}

/// The task's text, cut from the plan.
pub(crate) fn extract_brief(plan: &str, n: &str) -> String {
    cut_brief(plan, n).map(|c| c.text).unwrap_or_default()
}

/// One task cut from a plan: its text, its first and last line (1-based), and what ended it.
pub(crate) struct Cut {
    pub text: String,
    pub from: usize,
    pub to: usize,
    pub end: String,
}

/// From the task's heading to the next task heading or the next `# `/`## ` heading, either one
/// outside a code fence (0.14.0). `scripts/task-brief` stops only at a task heading, so the last
/// task took in the plan's closing sections; and a `## ` inside a fenced block is text, not a heading
/// (seen in two real plans).
pub(crate) fn cut_brief(plan: &str, n: &str) -> Option<Cut> {
    let mut fence: Option<(char, usize)> = None;
    let mut cut: Option<Cut> = None;
    for (i, l) in plan.lines().enumerate() {
        let marker = fence_marker(l);
        match (fence, marker) {
            (None, Some((ch, len, _))) => fence = Some((ch, len)),
            (Some((ch, len)), Some((c, m, rest))) if c == ch && m >= len && rest.trim().is_empty() => fence = None,
            (Some(_), _) => {}
            (None, None) => {
                let task = task_heading(l);
                let this = task.is_some_and(|r| r.starts_with(n) && !r[n.len()..].starts_with(|c: char| c.is_ascii_digit()));
                let top = l.starts_with("# ") || l.starts_with("## ");
                match cut.as_mut() {
                    None if this => {
                        cut = Some(Cut { text: String::new(), from: i + 1, to: i + 1, end: String::new() });
                    }
                    Some(c) if task.is_some() || top => {
                        c.end = format!("up to \"{}\" at line {}", l.trim_end(), i + 1);
                        return cut;
                    }
                    _ => {}
                }
            }
        }
        if let Some(c) = cut.as_mut() {
            c.text.push_str(l);
            c.text.push('\n');
            c.to = i + 1;
        }
    }
    if let Some(c) = cut.as_mut() {
        c.end = "to the end of the plan".into();
    }
    cut
}

/// A code fence line: its character, its length, and the text after it (any indent).
fn fence_marker(l: &str) -> Option<(char, usize, &str)> {
    let t = l.trim_start();
    let ch = t.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = t.chars().take_while(|c| *c == ch).count();
    (len >= 3).then(|| (ch, len, &t[len..]))
}

/// For `^#+[ \t]+Task[ \t]+[0-9]+`, the text from the number on.
fn task_heading(l: &str) -> Option<&str> {
    let r = l.trim_start_matches('#');
    if r.len() == l.len() || !r.starts_with([' ', '\t']) {
        return None;
    }
    let r = r.trim_start_matches([' ', '\t']).strip_prefix("Task")?;
    if !r.starts_with([' ', '\t']) {
        return None;
    }
    let r = r.trim_start_matches([' ', '\t']);
    r.starts_with(|c: char| c.is_ascii_digit()).then_some(r)
}

// ---- the workspace's own corrections ----

/// The `## <prefix>…` section of a file, heading included, up to the next `## ` heading.
/// A prefix that ends in a digit does not match a longer number or a lettered task (`Task 1` is not `Task 10` or `Task 1a`).
pub(crate) fn heading_section(text: &str, prefix: &str) -> Option<String> {
    let wanted = format!("## {prefix}");
    let mut out: Option<Vec<&str>> = None;
    for l in text.lines() {
        match out.as_mut() {
            None => {
                let rest = l.strip_prefix(&wanted);
                let longer_number = prefix.ends_with(|c: char| c.is_ascii_digit())
                    && rest.is_some_and(|r| r.starts_with(|c: char| c.is_ascii_alphanumeric()));
                if rest.is_some() && !longer_number {
                    out = Some(vec![l]);
                }
            }
            Some(_) if l.starts_with("## ") => break,
            Some(v) => v.push(l),
        }
    }
    out.map(|v| trim_blank_edges(v.into_iter().map(String::from).collect()).join("\n"))
}

/// `dispatch-notes.md`'s section for the task (the whole file for `final`), then each file or
/// `file#heading-prefix` that the workspace's `gate.json` names under `review_include`.
fn corrections(workspace: &str, task: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    if let Ok(text) = std::fs::read_to_string(format!("{workspace}/dispatch-notes.md")) {
        let body = if task == "final" {
            Some(text)
        } else {
            heading_section(&text, &format!("Task {task}"))
        };
        found.extend(body.map(|b| ("dispatch-notes.md".to_string(), b)));
    }
    let gate = std::fs::read_to_string(format!("{workspace}/gate.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let includes = gate
        .as_ref()
        .and_then(|g| g.get("review_include"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    for inc in includes {
        let (file, heading) = match inc.split_once('#') {
            Some((f, h)) => (f, Some(h)),
            None => (inc, None),
        };
        let text = std::fs::read_to_string(format!("{workspace}/{file}"))
            .unwrap_or_else(|e| die(&format!("review_include {inc}: cannot read {workspace}/{file}: {e}"), 1));
        let body = match heading {
            Some(h) => heading_section(&text, h)
                .unwrap_or_else(|| die(&format!("review_include {inc}: no '## {h}' section in {file}"), 1)),
            None => text,
        };
        found.push((inc.to_string(), body));
    }
    found
}

fn corrections_text(found: &[(String, String)]) -> String {
    found
        .iter()
        .map(|(src, body)| format!("### From {src}\n\n{}", body.trim_end()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

// ---- rulings ----

struct Rule {
    n: usize,
    idx: usize,
    text: String,
    why: String,
    cost: String,
    task: String,
}

fn rules(evs: &[Value]) -> Vec<Rule> {
    evs.iter()
        .enumerate()
        .filter(|(_, e)| kind_of(e) == "rule")
        .enumerate()
        // a retracted ruling keeps its number, and no reviewer gets it
        .filter(|(_, (_, e))| !crate::render::retracted(e))
        .map(|(i, (idx, e))| Rule {
            n: i + 1,
            idx,
            text: s(e, "text"),
            why: s(e, "why"),
            cost: s(e, "cost"),
            task: s(e, "task"),
        })
        .collect()
}

fn owns(r: &Rule, task: &str) -> bool {
    r.task == task
        || starts_unnumbered(&r.text, &format!("T{task}"))
        || has_unnumbered(&r.text, &format!("Task {task}"))
}

fn pick_rules<'a>(all_rules: &'a [Rule], task: &str, extra: &[usize], window: impl Fn(&Rule) -> bool) -> Vec<&'a Rule> {
    all_rules
        .iter()
        .filter(|r| extra.contains(&r.n) || (window(r) && owns(r, task)))
        .collect()
}

fn rule_numbers(p: &Parsed, all_rules: &[Rule]) -> Vec<usize> {
    all(p, "--rule")
        .iter()
        .map(|v| match v.parse::<usize>() {
            Ok(n) if n >= 1 && n <= all_rules.len() => n,
            _ => die(
                &format!("--rule {v}: no such ruling; the ledger has {}", all_rules.len()),
                2,
            ),
        })
        .collect()
}

// ---- the verbs ----

fn spec_for(kind: Kind) -> Spec {
    match kind {
        Kind::Review => Spec {
            verb: "review-prompt",
            flags: &[
                ("--base", Val, "<sha|root>"),
                ("--head", Val, "<sha>"),
                ("--repo", Val, "<dir>[@<base>[..<head>]]"),
                ("--brief", Val, "<file>"),
                ("--report", Val, "<file>"),
                ("--focus", Val, "<n>"),
                ("--rule", Val, "<n>"),
                ("--note", Val, "<text>"),
                ("--out", Val, "<dir>"),
                ("--templates", Val, "<dir>"),
                ("--agent-text", Arity::Switch, ""),
            ],
        },
        Kind::Rereview => Spec {
            verb: "rereview-prompt",
            flags: &[
                ("--fix-base", Val, "<sha>"),
                ("--head", Val, "<sha>"),
                ("--repo", Val, "<dir>[@<fix-base>[..<head>]]"),
                ("--round", Val, "<R>"),
                ("--findings", Val, "<file|->"),
                ("--rule", Val, "<n>"),
                ("--note", Val, "<text>"),
                ("--brief", Val, "<file>"),
                ("--report", Val, "<file>"),
                ("--out", Val, "<dir>"),
                ("--templates", Val, "<dir>"),
                ("--agent-text", Arity::Switch, ""),
            ],
        },
    }
}

pub fn cmd_review_prompt(args: &[String]) {
    run(Kind::Review, args)
}

pub fn cmd_rereview_prompt(args: &[String]) {
    run(Kind::Rereview, args)
}

fn run(kind: Kind, args: &[String]) {
    const U1: &str = "usage: regesta review-prompt <task> [--base <sha|root>] [--head <sha>] [--repo <dir>[@<base>[..<head>]]]... [--brief <file>]... [--report <file>] [--focus <n>]... [--rule <n>]... [--note <text>]... [--out <dir>] [--templates <dir>] [--agent-text]";
    const U2: &str = "usage: regesta rereview-prompt <task> --fix-base <sha> [--head <sha>] [--repo <dir>[@<fix-base>[..<head>]]]... [--round <R>] [--findings <file|->] [--rule <n>]... [--note <text>]... [--brief <file>]... [--report <file>] [--out <dir>] [--templates <dir>] [--agent-text]";
    let usage = if kind == Kind::Review { U1 } else { U2 };
    let p = parse(&spec_for(kind), args);
    if p.pos.len() > 1 {
        die(
            &format!(
                "unexpected argument(s): {} (quote text that has spaces)\n{usage}",
                p.pos[1..].join(" ")
            ),
            2,
        )
    }
    let Some(mut task) = p.pos.first().cloned().filter(|x| !x.is_empty()) else {
        die(usage, 2)
    };
    // The final fix wave is dispatched and recorded as `final-fix`; its re-review is the `final` one.
    if kind == Kind::Rereview && task == "final-fix" {
        task = "final".into();
    }
    if kind == Kind::Rereview && raw(&p, "--fix-base").is_none() {
        die(&format!("rereview-prompt needs --fix-base <sha>\n{usage}"), 2)
    }

    // 1-4: ledger, workspace, plan, templates
    let t = resolve(&p);
    let evs = load(&t);
    let workspace = abs(t.jsonl.trim_end_matches("/progress.jsonl"));
    let root = find_root(&workspace);
    // `--out ws/` is `ws`: the components drop the trailing slash, which `//` would put into every path of the prompt
    let out_dir = p.get("--out").map(|d| Path::new(&abs(&d)).components().collect::<PathBuf>().to_string_lossy().into_owned()).unwrap_or_else(|| workspace.clone());
    let (plan_path, plan) = find_plan(&p, &evs, &root);
    let tdir = find_templates(&p);
    let whole_branch = kind == Kind::Review && task == "final";
    let tname = if whole_branch {
        // superpowers' whole-branch template, beside the subagent-driven-development skill
        "../requesting-code-review/code-reviewer.md"
    } else if kind == Kind::Review {
        "task-reviewer-prompt.md"
    } else {
        "re-review-prompt.md"
    };
    let tpath = normalize(&format!("{}/{tname}", tdir.trim_end_matches('/')));
    let ttext =
        std::fs::read_to_string(&tpath).unwrap_or_else(|e| die(&format!("cannot read template {tpath}: {e}"), 1));
    let mut template = extract_prompt(&tpath, &ttext);

    // 5-6: dispatch record, repos
    // `final` is the whole branch: the latest dispatch's worktree, from the first dispatch's base.
    let is_final = task == "final";
    let dispatch = evs.iter().rev().find(|e| {
        kind_of(e) == "dispatch"
            && (is_final
                || s(e, "task") == task
                || e.get("tasks")
                    .and_then(Value::as_array)
                    .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(&task))))
    });
    let base_flag = if kind == Kind::Review { "--base" } else { "--fix-base" };
    let default_base = raw(&p, base_flag).or_else(|| {
        if kind != Kind::Review {
            None
        } else if is_final {
            evs.iter().find(|e| kind_of(e) == "dispatch").map(|d| s(d, "base"))
        } else {
            dispatch.map(|d| s(d, "base"))
        }
    });
    let head_flag = p.get("--head");
    let mut specs: Vec<RepoSpec> = all(&p, "--repo").iter().map(|v| parse_repo_spec(v)).collect();
    // A whole-branch review of a plan across repositories: one section per repository, from its first
    // dispatch base to its last passing gate (0.15.0). One repository keeps the 0.14.0 range.
    if whole_branch && specs.is_empty() && head_flag.is_none() {
        let found = plan_repos(&evs, &root);
        // `--base` names a commit, so it names its repository; the others keep their records' ranges (0.19.0)
        let given = raw(&p, "--base");
        let holds = |r: &PlanRepo| given.as_ref().is_some_and(|b| git_text(&r.path, &["rev-parse", "--verify", "-q", &format!("{b}^{{commit}}")]).is_ok());
        let holders: Vec<&PlanRepo> = found.iter().filter(|r| holds(r)).collect();
        if found.len() > 1 && (given.is_none() || holders.len() == 1) {
            if let (Some(b), [r]) = (&given, holders.as_slice()) {
                eprintln!("regesta: review-prompt: --base {b} is in {}; the other repositories from their records", r.path);
            }
            specs = found
                .iter()
                .map(|r| RepoSpec { dir: r.path.clone(), base: Some(if holds(r) { given.clone().unwrap_or_default() } else { r.base.clone() }), head: r.head.clone() })
                .collect();
        }
    }
    // a fix round dispatched to its own worktree is re-reviewed there (0.26.0)
    let round_at = (kind == Kind::Rereview && !is_final).then(|| round_record(&evs, &task)).flatten();
    if specs.is_empty() {
        let dir = match (round_at, dispatch) {
            (Some(i), _) => worktree_of(&evs[i], &root),
            (None, Some(d)) => worktree_of(d, &root),
            (None, None) => repo_root().unwrap_or_else(|| {
                die(
                    "no --repo, no dispatch record for the task, and the cwd is not a git repository",
                    2,
                )
            }),
        };
        specs.push(RepoSpec {
            dir,
            base: None,
            head: None,
        });
    }
    for sp in &mut specs {
        if sp.head.is_none() {
            sp.head = head_flag.clone();
        }
    }
    let repos: Vec<Repo> = specs
        .iter()
        .map(|sp| resolve_repo(sp, sp.base.clone().or_else(|| default_base.clone())))
        .collect();

    // 7: briefs
    let mut writes: Vec<(String, Vec<u8>)> = Vec::new();
    let mut extracted_brief: Option<String> = None;
    let brief_paths: Vec<String> = {
        let given = all(&p, "--brief");
        if !given.is_empty() {
            given
                .iter()
                .map(|b| {
                    if !Path::new(b).is_file() {
                        die(&format!("--brief {b}: no such file"), 2)
                    }
                    abs(b)
                })
                .collect()
        } else if is_final {
            // a whole-branch review has the plan for its brief; a final fix round has its own file
            vec![if kind == Kind::Review { plan_path.clone() } else { final_fix_file(&workspace, "brief") }]
        } else {
            let ws_brief = format!("{workspace}/task-{task}-brief.md");
            if Path::new(&ws_brief).is_file() {
                vec![ws_brief]
            } else {
                let text = extract_brief(&plan, &task);
                if text.is_empty() {
                    die(
                        &format!(
                            "task {task} not found in the plan (no heading matching 'Task {task}'); pass --brief <file>"
                        ),
                        1,
                    )
                }
                let dest = format!("{out_dir}/task-{task}-brief.md");
                writes.push((dest.clone(), text.into_bytes()));
                extracted_brief = Some(dest.clone());
                vec![dest]
            }
        }
    };

    // 8: report
    let mut report = match p.get("--report") {
        Some(r) => abs(&r),
        None if !is_final => format!("{workspace}/task-{task}-report.md"),
        None if kind == Kind::Review => format!("{workspace}/progress.md"),
        None => final_fix_file(&workspace, "report"),
    };
    // A fixer's report is its hand-back (2026-11-14: the fixer wrote no file, and the rounds after
    // it went by SendMessage): with no report file written since the round began, the round's hand-backs are the report.
    let rr_round = if kind == Kind::Rereview { round_of(&p, &evs, &task, &repos, &workspace) } else { 0 };
    if kind == Kind::Rereview && p.get("--report").is_none() && let Some((start, fixer)) = fix_round_of(&evs, &task, rr_round) {
        let written_since = std::fs::metadata(&report).ok().filter(|m| m.len() > 0).and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .is_some_and(|d| crate::events::iso(d.as_secs() as i64) >= start);
        if !written_since {
            let gopola = std::env::var("REGESTA_GOPOLA").unwrap_or_else(|_| "gopola".into());
            // gopola before 0.20.0 ignores --since and prints the last hand-back with no header line
            let got = match Command::new(&gopola).args(["handback", &fixer, "--since", &start]).output() {
                Ok(o) if o.status.success() && o.stdout.starts_with(b"--- hand-back ") => Ok(o.stdout),
                Ok(o) if o.status.success() => Err("printed no `--- hand-back` line (gopola 0.20.0 or later reads --since)".into()),
                Ok(o) => Err(format!("found none: {}", String::from_utf8_lossy(&o.stderr).trim())),
                Err(e) => Err(format!("could not run: {e}")),
            };
            match got {
                Ok(text) => {
                    report = format!("{out_dir}/task-{task}-fix-handbacks.md");
                    eprintln!("regesta: report: the hand-backs of fixer {fixer} since {start} (gopola handback --since), in {report}");
                    writes.push((report.clone(), text));
                }
                // a report from before the round is the last round's: never hand it on as this one's
                Err(why) => die(&format!(
                    "no report written since the round began ({start}) at {report}, and {gopola} handback {fixer} --since {start} {why}; pass --report <file>"
                ), 1),
            }
        }
    }
    if !writes.iter().any(|(path, _)| *path == report) && std::fs::metadata(&report).map(|m| m.len() == 0).unwrap_or(true) {
        die(&format!("no implementer report at {report}"), 1)
    }

    let found = corrections(&workspace, &task);

    // the package
    let (diff_name, diff_bytes) = package(&task, &repos);
    let diff_path = format!("{out_dir}/{diff_name}");
    let total_commits: usize = repos.iter().map(|r| r.commits).sum();

    // placeholder values
    let multi = repos.len() > 1;
    let (b_val, h_val) = if multi {
        (
            repos
                .iter()
                .map(|r| format!("{} {}", r.name, r.b7_or_tree()))
                .collect::<Vec<_>>()
                .join(", "),
            repos
                .iter()
                .map(|r| format!("{} {}", r.name, r.h7))
                .collect::<Vec<_>>()
                .join(", "),
        )
    } else {
        (repos[0].b7_or_tree(), repos[0].h7.clone())
    };
    if multi && !whole_branch {
        template = replace_fallback(&template, &tpath, &repos);
    }
    let mut stdout: Vec<String> = Vec::new();
    let prompt_file;
    let dispatch_line;
    let sentence;
    // every file the prompt names, frozen with it (0.21.0)
    let mut inputs: Vec<String> = brief_paths.clone();
    inputs.extend([report.clone(), diff_path.clone()]);
    let mut round = None;
    let range_text: String = repos
        .iter()
        .map(|r| format!("{} ({}..{})", r.path, r.b7, r.h7))
        .collect::<Vec<_>>()
        .join(" and ");
    let prompt = if whole_branch {
        let cpath = format!("{out_dir}/task-final-constraints.md");
        let c = constraints(&p, &plan, &evs, &task, &repos, &found);
        writes.push((cpath.clone(), c.content.into_bytes()));
        stdout.push(format!("wrote {cpath}: {}", c.summary));
        // the `**Spec:**` paragraph: its line and the lines that continue it up to a blank line
        let spec: Vec<&str> = plan
            .lines()
            .skip_while(|l| !l.starts_with("**Spec:**"))
            .take_while(|l| !l.trim().is_empty())
            .collect();
        let spec = spec.join(" ");
        // every file the paragraph names, against the ledger's root and then the cwd, as the plan itself is found:
        // the reviewer reads them (re-review of 0.21.0: a decisions file, a spec and its decisions file)
        let spec_files: Vec<String> = spec
            .split(|c: char| c.is_whitespace() || "`()[]<>,;\"'".contains(c))
            .map(|w| w.trim_end_matches(['.', ':']))
            // `path#anchor`, `path:12` and `path:3-9` name the file `path` (the re-review of round 2)
            .map(|w| w.split('#').next().unwrap_or(w))
            .map(|w| match w.rsplit_once(':') {
                Some((path, line)) if !line.is_empty() && line.chars().all(|c| c.is_ascii_digit() || c == '-') => path,
                _ => w,
            })
            .filter(|w| w.contains('/') || w.contains('.'))
            .filter_map(|w| root.as_ref().map(|r| Path::new(r).join(w)).filter(|p| p.is_file()).or_else(|| Some(PathBuf::from(abs(w))).filter(|p| p.is_file())))
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        let spec = match spec.strip_prefix("**Spec:**") {
            Some(x) => format!("The spec (the plan's **Spec:** line): {}\n", x.trim()),
            None => String::new(),
        };
        let spans = if multi {
            let list: Vec<String> = repos.iter().map(|r| format!("{} ({}) {}..{}", r.name, r.path, r.b7, r.h7)).collect();
            format!(
                " It spans {} repositories: {}. The `git diff` commands below name one repository's range: read \
                 the package, which has one section per repository.",
                repos.len(),
                list.join(", ")
            )
        } else {
            String::new()
        };
        let vals = vec![
            (
                "DESCRIPTION",
                format!(
                    "The whole branch of the plan: {total_commits} commit(s). The controller's record of every task, \
                     review and fix round: {report}\n\nRead the review package once: {diff_path}. It holds the \
                     commit list, a stat summary and the full diff.{spans}"
                ),
            ),
            (
                "PLAN_OR_REQUIREMENTS",
                format!(
                    "The plan: {plan_path}\n{spec}The binding constraints, the plan's Review Focus items, the \
                     controller's rulings, the open deferrals and the workspace's corrections: {cpath}"
                ),
            ),
            ("BASE_SHA", b_val.clone()),
            ("HEAD_SHA", h_val.clone()),
            // the template's own example for the reviewer, not a value to fill
            ("SHA", "[SHA]".to_string()),
        ];
        prompt_file = format!("{out_dir}/task-final-reviewer-prompt.md");
        sentence = format!("Read {prompt_file} and follow it. The code is in {range_text}.");
        dispatch_line = format!("dispatch \"Final review (whole branch)\": {sentence}");
        // the plan and the spec paragraph's files, named in the prompt with --brief too (review of 0.21.0, I2)
        inputs.extend([cpath, plan_path.clone()]);
        inputs.extend(spec_files);
        check_and_fill(&template, &tpath, &vals, &["SHA"]) + FINAL_SECTIONS
    } else if kind == Kind::Review {
        // the constraints file
        let cpath = format!("{out_dir}/task-{task}-constraints.md");
        let c = constraints(&p, &plan, &evs, &task, &repos, &found);
        writes.push((cpath.clone(), c.content.into_bytes()));
        stdout.push(format!("wrote {cpath}: {}", c.summary));
        let vals = vec![
            ("BRIEF_FILE", brief_paths.join(" and ")),
            ("GLOBAL_CONSTRAINTS", format!("Read the binding constraints in {cpath}")),
            ("REPORT_FILE", report.clone()),
            ("BASE_SHA", b_val.clone()),
            ("HEAD_SHA", h_val.clone()),
            ("DIFF_FILE", diff_path.clone()),
        ];
        prompt_file = format!("{out_dir}/task-{task}-reviewer-prompt.md");
        sentence = format!("Read {prompt_file} and follow it. The code is in {range_text}.");
        dispatch_line = format!("dispatch \"Review Task {task} (spec + quality)\": {sentence}");
        inputs.push(cpath);
        check_and_fill(&template, &tpath, &vals, &[])
    } else {
        let mut f = findings(&p, &evs, &task, rr_round);
        if !found.is_empty() {
            f.text.push_str(&format!(
                "\n\nThe controller's binding corrections for this task:\n\n{}",
                corrections_text(&found)
            ));
        }
        let vals = vec![
            ("BRIEF_FILE", brief_paths.join(" and ")),
            ("FINDINGS", f.text.clone()),
            ("REPORT_FILE", report.clone()),
            ("FIX_BASE_SHA", b_val.clone()),
            ("HEAD_SHA", h_val.clone()),
            ("DIFF_FILE", diff_path.clone()),
        ];
        prompt_file = format!("{out_dir}/task-{task}-rereview-{}-prompt.md", f.round);
        stdout.push(format!("findings: {}", f.summary));
        sentence = format!("Read {prompt_file} and follow it. The code is in {range_text}.");
        dispatch_line = format!("dispatch \"Re-review Task {task} fix round {}\": {sentence}", f.round);
        round = Some(f.round);
        inputs.extend(p.get("--findings").filter(|f| f != "-").map(|f| abs(&f)));
        check_and_fill(&template, &tpath, &vals, &["FINDINGS"])
    };
    let prompt = prompt + CHECKS_LINE;
    let agent = p.on("--agent-text").then(|| {
        crate::agent_text::block(&workspace, "reviewer", &task, locate_plan(&p, &evs, &root).ok().as_deref(), &sentence)
    });
    stdout.insert(0, format!("wrote {prompt_file} (template {tpath})"));
    if let Some(b) = &extracted_brief {
        stdout.insert(1, format!("wrote {b} (extracted from the plan)"));
    }
    stdout.push(format!(
        "wrote {diff_path}: {total_commits} commit(s), {} bytes",
        diff_bytes.len()
    ));
    stdout.push(dispatch_line);
    // a prompt already written for this round is never replaced by a different one
    if kind == Kind::Rereview && std::fs::read(&prompt_file).is_ok_and(|old| old != prompt.as_bytes()) {
        die(&format!("{prompt_file} exists and differs; not overwritten, nothing written (another round: --round <R>)"), 1)
    }
    writes.push((diff_path, diff_bytes));
    writes.push((prompt_file.clone(), prompt.into_bytes()));
    // A prompt written to --out leaves a pointer in the workspace, so the next round is named after this one (0.24.0:
    // a probe showed round 2's prompt filed as round 1 when round 1's prompt was elsewhere and nothing else recorded it).
    // The pointer's second line is the range, so the same call run again is a rerun of this round (review of the fix round, I3a).
    if let Some(r) = round.filter(|_| Path::new(&out_dir) != Path::new(&workspace)) {
        writes.push((format!("{workspace}/task-{task}-rereview-{r}-prompt.out"), format!("{prompt_file}\n{}\n", range_of(&repos)).into_bytes()));
    }

    // 9: all or nothing
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        die(&format!("cannot create {out_dir}: {e}"), 1)
    }
    for (path, bytes) in &writes {
        if let Err(e) = std::fs::write(path, bytes) {
            die(&format!("cannot write {path}: {e}"), 1)
        }
    }
    let verb = if kind == Kind::Review { "review-prompt" } else { "rereview-prompt" };
    let shas: Vec<Value> = repos
        .iter()
        // `root`, not the empty tree's hash: `rev-parse <base>^{commit}` and `git log <base>..<head>` refuse a tree
        .map(|r| serde_json::json!({"name": r.name, "path": r.path, "base": if r.empty { "root" } else { &r.base_ref }, "head": r.head_ref}))
        .collect();
    let froze = crate::freeze::freeze(&prompt_file, &inputs, verb, &task, round, Value::Array(shas));
    stdout.insert(stdout.len() - 1, froze);
    // 0.23.0 refuses a review seat's agent record without its model; this is the step that went unrecorded
    let then = format!("then: regesta agent {task} {} <id> --model <m>", if kind == Kind::Review { "reviewer" } else { "rereviewer" });
    for l in stdout.iter().chain(std::iter::once(&then)).chain(agent.iter()) {
        println!("{l}");
    }
}

/// The index of the task's current fix-round record (`dispatch <task> --round R`, 0.26.0): its latest `round` record,
/// unless a `dispatch` record of the task comes after it. The records have their retractions applied.
pub(crate) fn round_record(evs: &[Value], task: &str) -> Option<usize> {
    let live = |e: &Value| !crate::render::retracted(e);
    let at = evs.iter().rposition(|e| live(e) && kind_of(e) == "round" && s(e, "task") == task)?;
    let redispatched = evs[at..].iter().any(|e| live(e) && kind_of(e) == "dispatch" && crate::dispatch::names_task(e, task));
    (!redispatched).then_some(at)
}

/// Round `round` of a fix starts at the task's last verdict (a `review` or `fix` record) before that round's own `fix`
/// record, and its fixer is the task's last recorded `fixer` agent, else its implementer (a resumed implementer fixes its
/// own task). None if either is missing. `final`'s fix wave is recorded as `final` or `final-fix`: one task here, as for
/// `review --round`. Seen 2026-11-15: `fix 7 --round 1` went in before the re-review prompt, so the
/// round "began" one second before the prompt and the fixer's report section, written in the round, read as the last one's.
fn fix_round_of(evs: &[Value], task: &str, round: u64) -> Option<(String, String)> {
    let of_task = |e: &Value| s(e, "task") == task || (task == "final" && s(e, "task") == "final-fix");
    let live = || evs.iter().filter(|e| !crate::render::retracted(e) && of_task(e));
    let closes = |e: &Value| kind_of(e) == "fix" && e.get("round").and_then(Value::as_u64) == Some(round);
    let start = live().take_while(|e| !closes(e)).filter(|e| matches!(kind_of(e), "review" | "fix")).last().map(|e| s(e, "ts"))?;
    let agent = |role: &str| live().rev().find(|e| kind_of(e) == "agent" && s(e, "role") == role).map(|e| s(e, "id"));
    Some((start, agent("fixer").or_else(|| agent("implementer"))?))
}

/// The final fix wave's file under the name `done final-fix` writes (`task-final-fix-report.md`),
/// else the name 0.8.0 read (`final-fix-report.md`).
fn final_fix_file(workspace: &str, what: &str) -> String {
    let task_name = format!("{workspace}/task-final-fix-{what}.md");
    let old_name = format!("{workspace}/final-fix-{what}.md");
    if !Path::new(&task_name).exists() && Path::new(&old_name).exists() { old_name } else { task_name }
}

impl Repo {
    /// The base as the template's own `git diff <base>..<head>` fallback can run it: the empty tree keeps its
    /// full hash, because git cannot expand an abbreviation of an object that is not in the repo's store.
    fn b7_or_tree(&self) -> String {
        if self.empty {
            self.base_ref.clone()
        } else {
            self.b7.clone()
        }
    }
}

/// Fills the template; refuses a placeholder-shaped leftover. The findings text, which is the
/// controller's to write, is not scanned: a `[TODO]` quoted in a finding is not a placeholder.
pub(crate) fn check_and_fill(template: &str, tpath: &str, vals: &[(&str, String)], unscanned: &[&str]) -> String {
    for (name, _) in vals {
        if !template.contains(&format!("[{name}]")) {
            die(
                &format!("template changed: {tpath} has no [{name}]; nothing written"),
                1,
            )
        }
    }
    let checked = fill(template, vals, unscanned);
    let left = leftovers(&checked);
    if !left.is_empty() {
        die(
            &format!(
                "leftover placeholder(s) after filling {tpath}: {}; nothing written",
                left.join(" ")
            ),
            1,
        )
    }
    fill(template, vals, &[])
}

struct Constraints {
    content: String,
    summary: String,
}

fn constraints(p: &Parsed, plan: &str, evs: &[Value], task: &str, repos: &[Repo], found: &[(String, String)]) -> Constraints {
    let is_final = task == "final";
    let mut parts: Vec<String> = Vec::new();
    let mut summary = vec!["global constraints".to_string()];

    let gc = match plan_section(plan, "Global Constraints") {
        Some(l) => l.join("\n"),
        None => {
            eprintln!("regesta: the plan has no Global Constraints section");
            "(The plan has no Global Constraints section.)".to_string()
        }
    };
    parts.push(format!("## Global Constraints\n\n{gc}"));

    let items = plan_section(plan, "Review Focus")
        .map(|s| focus_items(&s))
        .unwrap_or_default();
    let mut picked: Vec<usize> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        if is_final || has_unnumbered(it, &format!("Task {task}")) {
            picked.push(i + 1);
        }
    }
    for v in all(p, "--focus") {
        match v.parse::<usize>() {
            Ok(n) if n >= 1 && n <= items.len() => {
                if !picked.contains(&n) {
                    picked.push(n);
                }
            }
            _ => die(
                &format!("--focus {v}: no such Review Focus item; the plan has {}", items.len()),
                2,
            ),
        }
    }
    picked.sort();
    if !picked.is_empty() {
        let body: Vec<&str> = picked.iter().map(|n| items[n - 1].as_str()).collect();
        parts.push(format!(
            "## Plan Review Focus items this task owns (verbatim from the plan)\n\n{}",
            body.join("\n")
        ));
        summary.push(format!(
            "review focus {}",
            picked.iter().map(usize::to_string).collect::<Vec<_>>().join(",")
        ));
    }

    let all_rules = rules(evs);
    let extra = rule_numbers(p, &all_rules);
    let chosen = if is_final {
        all_rules.iter().collect()
    } else {
        pick_rules(&all_rules, task, &extra, |_| true)
    };
    if !chosen.is_empty() {
        let nums: Vec<String> = chosen.iter().map(|r| r.n.to_string()).collect();
        let lines: Vec<String> = chosen
            .iter()
            .map(|r| format!("{}. {} — why: {} — cost if wrong: {}", r.n, r.text, r.why, r.cost))
            .collect();
        parts.push(format!(
            "## Controller rulings for this task (regesta rulings {})\n\n{}",
            nums.join(", "),
            lines.join("\n")
        ));
        summary.push(format!("rulings {}", nums.join(",")));
    }

    if is_final {
        let open = crate::render::deferred(evs, true);
        if !open.is_empty() {
            parts.push(format!("## Open deferrals\n\n{}", open.trim_end()));
            summary.push("open deferrals".to_string());
        }
    }
    if !found.is_empty() {
        parts.push(format!("## The workspace's own corrections (binding)\n\n{}", corrections_text(found)));
        summary.push(format!("{} correction section(s)", found.len()));
    }

    let mut notes: Vec<String> = all(p, "--note").iter().map(|n| format!("- {n}")).collect();
    for r in repos.iter().filter(|r| r.empty) {
        notes.push(format!(
            "- {} starts at a root commit: its base is git's empty tree.",
            r.name
        ));
    }
    if !notes.is_empty() {
        summary.push(format!(
            "{} note{}",
            notes.len(),
            if notes.len() == 1 { "" } else { "s" }
        ));
        parts.push(format!("## Controller notes\n\n{}", notes.join("\n")));
    }
    Constraints {
        content: parts.join("\n\n") + "\n",
        summary: summary.join(", "),
    }
}

struct Findings {
    text: String,
    round: u64,
    summary: String,
}

/// The highest round R of a stored re-review `task-<task>-rereview-<R>.md` in the workspace, or of a re-review prompt
/// that went to `--out` and left `task-<task>-rereview-<R>-prompt.out` there, else 0.
pub(crate) fn stored_rereviews(workspace: &str, task: &str) -> u64 {
    let prefix = format!("task-{task}-rereview-");
    std::fs::read_dir(workspace)
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let name = e.ok()?.file_name();
            let rest = name.to_str()?.strip_prefix(&prefix)?;
            rest.strip_suffix(".md").or_else(|| rest.strip_suffix("-prompt.out"))?.parse::<u64>().ok()
        })
        .max()
        .unwrap_or(0)
}

/// The range a re-review prompt covers: `<base>..<head>` of each repository, in full shas.
fn range_of(repos: &[Repo]) -> String {
    repos.iter().map(|r| format!("{}..{}", r.base_ref, r.head_ref)).collect::<Vec<_>>().join(" ")
}

/// The round of a pointer in the workspace whose range is `range`: a prompt that this call writes again.
fn pointer_round(workspace: &str, task: &str, range: &str) -> Option<u64> {
    let prefix = format!("task-{task}-rereview-");
    std::fs::read_dir(workspace)
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let e = e.ok()?;
            let round = e.file_name().to_str()?.strip_prefix(&prefix)?.strip_suffix("-prompt.out")?.parse::<u64>().ok()?;
            (std::fs::read_to_string(e.path()).ok()?.lines().nth(1) == Some(range)).then_some(round)
        })
        .max()
}

fn fix_round<'a>(task: &'a str) -> impl Fn(&Value) -> Option<u64> + 'a {
    move |e: &Value| (kind_of(e) == "fix" && s(e, "task") == task).then(|| e.get("round").and_then(Value::as_u64)).flatten()
}

/// The round a re-review prompt is for: `--round`, else from the fix records and the fix base, else the stored re-reviews.
fn round_of(p: &Parsed, evs: &[Value], task: &str, repos: &[Repo], workspace: &str) -> u64 {
    let fix_round = fix_round(task);
    // The round from the fix base (0.15.0): the fix record whose commits start there, else the round after
    // the one that ends there, because a round's fix record is written after its re-review. Seen 2026-10-26:
    // Task 14's round-3 re-review was named and titled round 2.
    let is_base = |sha: &str| {
        repos.iter().any(|r| {
            !r.empty
                && git_text(&r.path, &["rev-parse", "--verify", "--quiet", &format!("{sha}^{{commit}}")])
                    .is_ok_and(|full| full == r.base_ref)
        })
    };
    let from_base = || {
        evs.iter().filter(|e| !crate::render::retracted(e)).find_map(|e| {
            let r = fix_round(e)?;
            let (start, end) = s(e, "commits").split_once("..").map(|(a, b)| (a.to_string(), b.to_string()))?;
            if is_base(&start) {
                Some(r)
            } else if is_base(&end) {
                Some(r + 1)
            } else {
                None
            }
        })
    };
    match p.get("--round") {
        Some(v) => match v.parse::<u64>() {
            Ok(r) if r >= 1 => r,
            _ => die(&format!("--round must be a positive integer, got '{v}'"), 2),
        },
        // with no fix record, the round after the last stored re-review (2026-11-05:
        // no fix records, so round 2's prompt was named round 1 and wrote over it)
        None => from_base()
            .or_else(|| evs.iter().filter_map(&fix_round).max())
            .unwrap_or_else(|| pointer_round(workspace, task, &range_of(repos)).unwrap_or_else(|| stored_rereviews(workspace, task) + 1)),
    }
}

fn findings(p: &Parsed, evs: &[Value], task: &str, round: u64) -> Findings {
    let fix_round = fix_round(task);
    let all_rules = rules(evs);
    let extra = rule_numbers(p, &all_rules);
    let notes: Vec<String> = all(p, "--note").iter().map(|n| format!("- {n}")).collect();

    if let Some(f) = p.get("--findings") {
        let from_stdin = f == "-";
        let text = if from_stdin {
            let text = crate::read_stdin();
            if text.trim().is_empty() {
                die("--findings -: stdin is empty", 2)
            }
            text
        } else {
            std::fs::read_to_string(&f).unwrap_or_else(|e| die(&format!("--findings {f}: {e}"), 2))
        };
        let mut text = text.trim_end_matches('\n').to_string();
        for n in &notes {
            text.push('\n');
            text.push_str(n);
        }
        return Findings {
            text,
            round,
            summary: format!("verbatim from {}", if from_stdin { "stdin".to_string() } else { abs(&f) }),
        };
    }

    let is_fix_review = |e: &Value| kind_of(e) == "review" && s(e, "task") == task && s(e, "verdict") == "fix";
    // A fix round already recorded closes its own findings: later records belong to a later round.
    let bound = evs
        .iter()
        .rposition(|e| fix_round(e) == Some(round))
        .unwrap_or(evs.len());
    let anchor: Option<usize> = if round > 1 {
        evs.iter().rposition(|e| fix_round(e) == Some(round - 1))
    } else {
        evs[..bound].iter().rposition(is_fix_review)
    };
    let mut lines: Vec<String> = Vec::new();
    let mut stamps: Vec<String> = Vec::new();
    let mut nums: Vec<String> = Vec::new();
    if let Some(a) = anchor {
        let from = if round > 1 { a + 1 } else { a };
        for e in evs.iter().take(bound.max(from)).skip(from).filter(|e| is_fix_review(e)) {
            let note = Some(s(e, "note"))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "(the review recorded no note)".into());
            let n = |k: &str| e.get(k).and_then(Value::as_u64).unwrap_or(0);
            lines.push(format!(
                "- {note} (review of {}: {} Critical, {} Important, {} Minor)",
                s(e, "ts"),
                n("critical"),
                n("important"),
                n("minor")
            ));
            stamps.push(s(e, "ts"));
        }
        for r in pick_rules(&all_rules, task, &extra, |r| r.idx > a && r.idx < bound) {
            lines.push(format!("- Controller's ruling {}: {} — why: {}", r.n, r.text, r.why));
            nums.push(r.n.to_string());
        }
    } else {
        for r in pick_rules(&all_rules, task, &extra, |_| false) {
            lines.push(format!("- Controller's ruling {}: {} — why: {}", r.n, r.text, r.why));
            nums.push(r.n.to_string());
        }
    }
    if stamps.is_empty() && nums.is_empty() {
        die(
            &format!("no findings for task {task} round {round} in the ledger; pass --findings <file|->"),
            1,
        )
    }
    lines.extend(notes.iter().cloned());
    let mut summary = Vec::new();
    if !stamps.is_empty() {
        summary.push(format!("review of {}", stamps.join(", ")));
    }
    if !nums.is_empty() {
        summary.push(format!("rulings {}", nums.join(",")));
    }
    if !notes.is_empty() {
        summary.push(format!(
            "{} note{}",
            notes.len(),
            if notes.len() == 1 { "" } else { "s" }
        ));
    }
    Findings {
        text: lines.join("\n"),
        round,
        summary: summary.join(", "),
    }
}
