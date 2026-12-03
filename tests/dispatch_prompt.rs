//! End to end: the built `regesta dispatch-prompt` against a throwaway git repo and ledger, with
//! the fixture copy of the superpowers implementer template.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/sdd");

const PLAN: &str = "# Demo plan

### Task 1: First

Body of task one.

### Task 2: Second

Body of task two.
";

struct World {
    root: PathBuf,
    repo: PathBuf,
    ws: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git(w: &World, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(&w.repo)
        .args(args)
        .env("GIT_CEILING_DIRECTORIES", &w.root)
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn commit(w: &World, file: &str, msg: &str) -> String {
    fs::write(w.repo.join(file), "x\n").unwrap();
    git(w, &["add", file]);
    git(w, &["commit", "-q", "-m", msg]);
    git(w, &["rev-parse", "HEAD"])
}

impl World {
    /// A repo where Task 1 landed (two commits) and Task 2 is dispatched on top of it.
    fn new() -> World {
        let root = std::env::temp_dir().join(format!(
            "regesta-dispatch-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/plan.md"), PLAN).unwrap();
        let w = World { repo: root.join("code"), ws: root.join(".superpowers/sdd/plan"), root };
        fs::create_dir(&w.repo).unwrap();
        git(&w, &["init", "-q", "-b", "work"]);
        git(&w, &["config", "user.name", "t"]);
        git(&w, &["config", "user.email", "t@example.com"]);
        let base = commit(&w, "a.txt", "base");
        w.run(&["init", "docs/plan.md", "--dir", w.root.join(".superpowers/sdd").to_str().unwrap()]);
        w.led(&["dispatch", "1", "--model", "sonnet", "--worktree", w.repo.to_str().unwrap(), "--base", &base]);
        commit(&w, "b.txt", "task one: part a");
        let one = commit(&w, "c.txt", "task one: part b");
        w.led(&["done", "1", "--commit", &one]);
        let fixed = commit(&w, "d.txt", "task one: review fix");
        w.led(&["fix", "1", "--round", "1", "--addressed", "1", "--open", "0", "--commits", &format!("{one}..{fixed}")]);
        w
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_regesta"))
            .args(args)
            .env_remove("REGESTA_PLAN")
            .env("GIT_CEILING_DIRECTORIES", &self.root)
            .current_dir(&self.root)
            .output()
            .unwrap()
    }

    fn led(&self, args: &[&str]) -> Output {
        let mut a = args.to_vec();
        a.extend(["--dir", self.ws.to_str().unwrap()]);
        let o = self.run(&a);
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        o
    }

    fn prompt(&self, task: &str, extra: &[&str]) -> Output {
        let mut a = vec!["dispatch-prompt", task, "--dir", self.ws.to_str().unwrap(), "--templates", FIXTURES];
        a.extend_from_slice(extra);
        self.run(&a)
    }

    fn dispatch(&self, task: &str) {
        let head = git(self, &["rev-parse", "HEAD"]);
        self.led(&["dispatch", task, "--model", "opus", "--worktree", self.repo.to_str().unwrap(), "--base", &head]);
    }
}

fn has(dir: &Path, name: &str) -> bool {
    dir.join(name).exists()
}

#[test]
fn the_prompt_carries_the_brief_the_notes_the_previous_task_and_the_gate() {
    let w = World::new();
    w.dispatch("2");
    fs::write(w.ws.join("standing-rules.md"), "# Rules\n").unwrap();
    fs::write(
        w.ws.join("dispatch-notes.md"),
        "# Notes title\n\nThe general paragraph.\n\n## Task 2a\n- the lettered task.\n\n## Task 2\n- N1: do it this way.\n\n## Task 20\n- not this one.\n",
    )
    .unwrap();
    fs::write(
        w.ws.join("gate.json"),
        r#"{"trailer": true, "checks": [{"name":"lint","dir":"app","cmd":"lint {task}"},{"name":"package","cmd":"pkg {base} {head}"}]}"#,
    )
    .unwrap();
    let o = w.prompt("2", &["--note", "Task 1 made `Widget(label)`."]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let file = w.ws.join("task-2-dispatch.md");
    assert!(out.ends_with(&format!(
        "dispatch \"Implement Task 2: Second\" (model opus): Read {} and follow it.\n",
        file.display()
    )), "{out}");
    let p = fs::read_to_string(&file).unwrap();
    assert_eq!(fs::read_to_string(w.ws.join("task-2-brief.md")).unwrap(), "### Task 2: Second\n\nBody of task two.\n");
    for want in [
        "You are implementing Task 2: Second",
        &format!("Read your task brief first: {}", w.ws.join("task-2-brief.md").display()),
        "Task 1 made `Widget(label)`.",
        "standing-rules.md — how to work here. Binding.",
        "The general paragraph.",
        "- N1: do it this way.",
        "task one: part a",
        "task one: part b",
        "task one: review fix",
        "- lint (in `app`): `lint 2`",
        "Co-Authored-By",
        &format!("Work from: {} (branch `work`", w.repo.display()),
        &format!("Write your full report to {}", w.ws.join("task-2-report.md").display()),
    ] {
        assert!(p.contains(want), "missing {want:?} in:\n{p}");
    }
    for unwanted in ["Notes title", "the lettered task", "not this one", "pkg ", "[task name]", "[directory]", "Scene-setting"] {
        assert!(!p.contains(unwanted), "{unwanted:?} in:\n{p}");
    }
}

#[test]
fn a_task_with_no_dispatch_record_is_refused_and_nothing_is_written() {
    let w = World::new();
    let o = w.prompt("2", &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("regesta dispatch 2"));
    assert!(!has(&w.ws, "task-2-dispatch.md") && !has(&w.ws, "task-2-brief.md"));
}

#[test]
fn a_task_with_no_brief_is_refused_until_one_is_given() {
    let w = World::new();
    w.dispatch("2a");
    let o = w.prompt("2a", &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("no brief for task 2a"));
    assert!(!has(&w.ws, "task-2a-dispatch.md") && !has(&w.ws, "task-2a-brief.md"));

    let brief = w.root.join("fix.md");
    fs::write(&brief, "# Task 2a: the fixes\n\nFix it.\n").unwrap();
    let o = w.prompt("2a", &["--brief", brief.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("\"Implement Task 2a: the fixes\""));
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

#[test]
fn the_brief_stops_at_the_next_top_level_heading_outside_a_fence_and_says_its_lines() {
    let w = World::new();
    fs::write(
        w.root.join("docs/plan.md"),
        "# Demo plan\n\n### Task 1: First\n\nBody.\n\n### Task 2: Second\n\nWrite this file:\n\n```markdown\n## Not a heading\n```\n\nEnd of task two.\n\n## Produces for later tracks\n\nNot task two.\n",
    )
    .unwrap();
    w.dispatch("2");
    let o = w.prompt("2", &[]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(
        fs::read_to_string(w.ws.join("task-2-brief.md")).unwrap(),
        "### Task 2: Second\n\nWrite this file:\n\n```markdown\n## Not a heading\n```\n\nEnd of task two.\n\n"
    );
    assert!(
        stderr(&o).contains("plan.md lines 7-16 (up to \"## Produces for later tracks\" at line 17)"),
        "{}",
        stderr(&o)
    );
    // --brief still wins, and then nothing is cut
    let brief = w.root.join("own.md");
    fs::write(&brief, "# Task 2: own brief\n").unwrap();
    let o = w.prompt("2", &["--brief", brief.to_str().unwrap(), "--out", w.root.join("out").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(!stderr(&o).contains("lines"), "{}", stderr(&o));
    assert!(String::from_utf8_lossy(&o.stdout).contains("\"Implement Task 2: own brief\""));
}

/// A plan whose Task 1 creates its repo: dispatched, prompted, gated, reviewed and completed with no
/// commit made by the controller.
#[test]
fn a_task_that_creates_its_repo_runs_from_the_empty_tree() {
    let w = World::new();
    let fresh = w.root.join("fresh");
    w.led(&["dispatch", "2", "--model", "sonnet", "--worktree", fresh.to_str().unwrap(), "--base", "root"]);
    let o = w.prompt("2", &[]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let p = fs::read_to_string(w.ws.join("task-2-dispatch.md")).unwrap();
    assert!(p.contains(&format!("Work from: {} (a new repo: the task creates it)", fresh.display())), "{p}");

    // the task: git init and two commits
    fs::create_dir(&fresh).unwrap();
    let g = |args: &[&str]| {
        let o = Command::new("git").arg("-C").arg(&fresh).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", stderr(&o));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    g(&["init", "-q", "-b", "main"]);
    g(&["config", "user.name", "t"]);
    g(&["config", "user.email", "t@example.com"]);
    fs::write(fresh.join("a.txt"), "a\n").unwrap();
    g(&["add", "a.txt"]);
    g(&["commit", "-q", "-m", "first"]);
    g(&["commit", "-q", "--allow-empty", "-m", "second"]);
    let head = g(&["rev-parse", "--short", "HEAD"]);

    let o = w.run(&["gate", "2", "--dir", w.ws.to_str().unwrap(), "--check", "diff=git diff --stat {base} {head}"]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(0), "{out}{}", stderr(&o));
    assert!(out.starts_with(&format!("gate 2 PASS · tree clean · 2 commits root..{head} · diff ok")), "{out}");
    let jsonl = fs::read_to_string(w.ws.join("progress.jsonl")).unwrap();
    assert!(jsonl.contains(&format!("\"kind\":\"gate\",\"task\":\"2\",\"base\":\"root\",\"head\":\"{head}\"")), "{jsonl}");

    fs::write(w.ws.join("task-2-report.md"), "Made the repo.\n").unwrap();
    let o = w.run(&["review-prompt", "2", "--dir", w.ws.to_str().unwrap(), "--templates", FIXTURES]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(w.ws.join(format!("review-root..{head}.diff")).exists());

    let o = w.run(&["complete", "2", "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stderr(&o).contains(&format!("commits root..{head}, from the dispatch record and the last passing gate")));
    let last = fs::read_to_string(w.ws.join("progress.jsonl")).unwrap().lines().last().unwrap().to_string();
    assert!(last.contains(&format!("\"kind\":\"complete\",\"task\":\"2\",\"commits\":\"root..{head}\"")), "{last}");
}

#[test]
fn complete_without_commits_needs_a_passing_gate() {
    let w = World::new();
    let o = w.run(&["complete", "1", "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("no passing gate record"), "{}", stderr(&o));
    let o = w.run(&["complete", "9", "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("no dispatch record"), "{}", stderr(&o));
}

#[test]
fn complete_final_spans_the_branch_from_the_first_dispatch_to_the_final_gate() {
    let w = World::new();
    let dir = w.ws.to_str().unwrap();
    let o = w.run(&["complete", "final", "--dir", dir]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("no passing final gate record"), "{}", stderr(&o));

    let base = git(&w, &["rev-list", "--max-parents=0", "HEAD"]);
    let o = w.run(&["gate", "final", "--dir", dir, "--check", "ok=true"]);
    assert_eq!(o.status.code(), Some(0), "{}{}", String::from_utf8_lossy(&o.stdout), stderr(&o));
    let head = git(&w, &["rev-parse", "--short", "HEAD"]);
    let o = w.run(&["complete", "final", "--dir", dir]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stderr(&o).contains(&format!("commits {base}..{head}")), "{}", stderr(&o));
    let last = fs::read_to_string(w.ws.join("progress.jsonl")).unwrap().lines().last().unwrap().to_string();
    assert!(last.contains(&format!("\"task\":\"final\",\"commits\":\"{base}..{head}\"")), "{last}");
}

impl World {
    fn fix_prompt(&self, task: &str, extra: &[&str]) -> Output {
        let mut a = vec!["fix-prompt", task, "--dir", self.ws.to_str().unwrap()];
        a.extend_from_slice(extra);
        self.run(&a)
    }
}

#[test]
fn the_fix_prompt_names_the_round_the_base_the_findings_and_the_report() {
    let w = World::new();
    fs::write(w.ws.join("standing-rules.md"), "# Rules\n").unwrap();
    fs::write(w.ws.join("dispatch-notes.md"), "# T\n\nGeneral.\n\n## Task 1\n- N1: this way.\n").unwrap();
    fs::write(w.ws.join("gate.json"), r#"{"checks": [{"name":"lint","cmd":"lint {task}"}]}"#).unwrap();
    let findings = w.root.join("findings.md");
    fs::write(&findings, "M1: fix it\n").unwrap();
    let fixed = git(&w, &["rev-parse", "HEAD"]);
    let o = w.fix_prompt("1", &["--findings", findings.to_str().unwrap(), "--note", "Keep the servers up."]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let file = w.ws.join("task-1-fix-2.md");
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.ends_with(&format!("send \"Fix round 2 for Task 1\": Read {} and follow it.\n", file.display())), "{out}");
    let p = fs::read_to_string(&file).unwrap();
    for want in [
        "Fix round 2 for Task 1",
        &format!("Read {} first", findings.display()),
        &format!("starts from {fixed}"),
        "Keep the servers up.",
        "standing-rules.md",
        "- N1: this way.",
        "- lint (in `.`): `lint 1`",
        "commit first: redrun refuses a file that differs from HEAD",
        &format!(
            "Append your fix report section to {} with Read then Edit, and check it is there.",
            w.ws.join("task-1-report.md").display()
        ),
        "the verdict, the commit sha, the gate line",
    ] {
        assert!(p.contains(want), "missing {want:?} in:\n{p}");
    }
}

#[test]
fn the_fix_prompt_is_refused_without_a_findings_file_or_a_done_record() {
    let w = World::new();
    let o = w.fix_prompt("1", &["--findings", "/nonexistent/findings.md"]);
    assert_eq!(o.status.code(), Some(2));
    let findings = w.root.join("findings.md");
    fs::write(&findings, "M1\n").unwrap();
    let o = w.fix_prompt("2", &["--findings", findings.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("no done record for task 2"));
    assert!(!has(&w.ws, "task-2-fix-1.md"));
}

#[test]
fn the_final_fix_prompt_is_a_fresh_brief_with_the_worktree_the_whole_notes_and_the_gate() {
    let w = World::new();
    fs::write(w.ws.join("standing-rules.md"), "# Rules\n").unwrap();
    fs::write(w.ws.join("dispatch-notes.md"), "# T\n\nGeneral.\n\n## Task 1\n- N1: this way.\n").unwrap();
    fs::write(w.ws.join("gate.json"), r#"{"checks": [{"name":"lint","cmd":"lint {task}"}]}"#).unwrap();
    let findings = w.root.join("findings.md");
    fs::write(&findings, "C1: fix it\n").unwrap();
    let head = git(&w, &["rev-parse", "HEAD"]);
    for verb in ["final", "final-fix"] {
        let _ = fs::remove_file(w.ws.join("task-final-fix-brief.md"));
        let o = w.fix_prompt(verb, &["--findings", findings.to_str().unwrap(), "--note", "Keep the servers up."]);
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
        let file = w.ws.join("task-final-fix-brief.md");
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(out.ends_with(&format!("dispatch \"Final fix wave\": Read {} and follow it.\n", file.display())), "{out}");
        let p = fs::read_to_string(&file).unwrap();
        for want in [
            "fresh fixer",
            &format!("{} (branch `work`)", w.repo.display()),
            &format!("Read {} first", findings.display()),
            "which is binding",
            &format!("saw the branch at {head}"),
            "Keep the servers up.",
            "standing-rules.md",
            "# T",
            "## Task 1",
            "- N1: this way.",
            "- lint (in `.`): `lint final`",
            "commit first: redrun refuses a file that differs from HEAD",
            "one commit per finding",
            &format!("Write your fix report to {}", w.ws.join("task-final-fix-report.md").display()),
            "the verdict, the commit sha, the gate line",
        ] {
            assert!(p.contains(want), "missing {want:?} in:\n{p}");
        }
    }
}

#[test]
fn a_later_final_fix_round_resumes_from_the_last_fix_head_and_appends() {
    let w = World::new();
    let findings = w.root.join("findings.md");
    fs::write(&findings, "C1\n").unwrap();
    let before = git(&w, &["rev-parse", "HEAD"]);
    let fixed = commit(&w, "e.txt", "final fix");
    w.led(&["fix", "final", "--round", "1", "--addressed", "1", "--open", "0", "--commits", &format!("{before}..{fixed}")]);
    let o = w.fix_prompt("final", &["--findings", findings.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let file = w.ws.join("task-final-fix-2.md");
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.ends_with(&format!("send \"Final fix wave, round 2\": Read {} and follow it.\n", file.display())), "{out}");
    let p = fs::read_to_string(&file).unwrap();
    assert!(p.contains(&format!("starts from {fixed}")), "{p}");
    assert!(p.contains(&format!("Append your fix report section to {} with Read then Edit, and check it is there.", w.ws.join("task-final-fix-report.md").display())), "{p}");
    assert!(!p.contains("fresh fixer"));
}

#[test]
fn a_later_final_fix_round_starts_from_an_explicit_base_over_the_last_fix_head() {
    // 2026-11-04: work landed after the last recorded fix, and --base was ignored for it
    let w = World::new();
    let findings = w.root.join("findings.md");
    fs::write(&findings, "C1\n").unwrap();
    let before = git(&w, &["rev-parse", "HEAD"]);
    let fixed = commit(&w, "e.txt", "final fix");
    w.led(&["fix", "final", "--round", "1", "--addressed", "1", "--open", "0", "--commits", &format!("{before}..{fixed}")]);
    let later = commit(&w, "f.txt", "docs after the fix");
    let o = w.fix_prompt("final", &["--findings", findings.to_str().unwrap(), "--base", &later]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let p = fs::read_to_string(w.ws.join("task-final-fix-2.md")).unwrap();
    assert!(p.contains(&format!("starts from {later}")), "{p}");
}

#[test]
fn the_final_fix_prompt_is_refused_without_a_dispatch_record_or_a_worktree() {
    let w = World::new();
    let findings = w.root.join("findings.md");
    fs::write(&findings, "C1\n").unwrap();
    fs::remove_dir_all(&w.repo).unwrap();
    let o = w.fix_prompt("final", &["--findings", findings.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("does not exist"));
    assert!(!has(&w.ws, "task-final-fix-brief.md"));
    fs::remove_file(w.ws.join("progress.jsonl")).unwrap();
    fs::write(w.ws.join("progress.jsonl"), "").unwrap();
    let o = w.fix_prompt("final", &["--findings", findings.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    let o = w.fix_prompt("1", &["--findings", findings.to_str().unwrap(), "--base", "abc"]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn the_final_fix_prompt_names_each_dispatched_repo_and_where_it_starts() {
    let w = World::new();
    let other = w.root.join("other");
    fs::create_dir(&other).unwrap();
    let g = |args: &[&str]| {
        let o = Command::new("git").arg("-C").arg(&other).args(args).env("GIT_CEILING_DIRECTORIES", &w.root).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    g(&["init", "-q", "-b", "main"]);
    g(&["config", "user.name", "t"]);
    g(&["config", "user.email", "t@example.com"]);
    g(&["commit", "-q", "--allow-empty", "-m", "base"]);
    let ob = g(&["rev-parse", "HEAD"]);
    w.led(&["dispatch", "2", "--model", "m", "--worktree", other.to_str().unwrap(), "--base", &ob]);
    g(&["commit", "-q", "--allow-empty", "-m", "task two"]);
    w.led(&["gate", "2", "--check", "ok=true"]);
    let oh = g(&["rev-parse", "--short", "HEAD"]);
    g(&["commit", "-q", "--allow-empty", "-m", "after the gate"]);
    let ch = git(&w, &["rev-parse", "--short", "HEAD"]);
    let findings = w.root.join("findings.md");
    fs::write(&findings, "C1\n").unwrap();
    let o = w.fix_prompt("final", &["--findings", findings.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let p = fs::read_to_string(w.ws.join("task-final-fix-brief.md")).unwrap();
    for want in [
        "fresh fixer for the whole branch, in 2 repositories:",
        &format!("- {} (branch `work`): the final review saw it at {ch}; start from there.", w.repo.display()),
        &format!("- {} (branch `main`): the final review saw it at {oh}; start from there.", other.display()),
    ] {
        assert!(p.contains(want), "missing {want:?} in:\n{p}");
    }
}

/// 0.19.0: the gate's checks reach the implementer with `{scratch}` and `{plan}` filled, as gate runs them.
#[test]
fn the_gate_checks_in_the_prompt_have_the_scratch_and_the_plan_filled() {
    let w = World::new();
    w.dispatch("2");
    fs::write(
        w.ws.join("gate.json"),
        r#"{"scratch": "server/target/m4j-task-{task}", "checks": [{"name":"red","cmd":"test -s {scratch}/red.log"},{"name":"plan","cmd":"planlint {plan}"}]}"#,
    )
    .unwrap();
    let o = w.prompt("2", &[]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let p = fs::read_to_string(w.ws.join("task-2-dispatch.md")).unwrap();
    for want in ["- red (in `.`): `test -s server/target/m4j-task-2/red.log`", &format!("- plan (in `.`): `planlint {}`", w.root.join("docs/plan.md").display())] {
        assert!(p.contains(want), "missing {want:?} in:\n{p}");
    }
}

/// Seen 2026-11-04: Tasks 7-13 of a plan revised on main were about to go to a
/// worktree merged from main before the revision; the brief is cut from main's plan, while the dispatch notes
/// send the implementer to the plan in the worktree.
#[test]
fn a_worktree_without_the_main_checkouts_plan_revision_is_refused_naming_the_merge() {
    let root = std::env::temp_dir().join(format!("regesta-dispatch-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _w = World { root: root.clone(), repo: root.clone(), ws: root.clone() };
    let (m, wt) = (root.join("main"), root.join("wt"));
    fs::create_dir_all(m.join("docs")).unwrap();
    let g = |dir: &Path, args: &[&str]| {
        let o = Command::new("git").arg("-C").arg(dir).args(args).env("GIT_CEILING_DIRECTORIES", &root).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    g(&m, &["init", "-q", "-b", "main"]);
    g(&m, &["config", "user.name", "t"]);
    g(&m, &["config", "user.email", "t@example.com"]);
    fs::write(m.join(".git/info/exclude"), ".superpowers/\n").unwrap();
    fs::write(m.join("docs/plan.md"), PLAN).unwrap();
    g(&m, &["add", "docs/plan.md"]);
    g(&m, &["commit", "-q", "-m", "plan"]);
    g(&m, &["worktree", "add", "-q", "-b", "feature", wt.to_str().unwrap()]);
    fs::write(m.join("docs/plan.md"), PLAN.replace("Body of task two.", "Body of task two, revised.")).unwrap();
    g(&m, &["commit", "-q", "-am", "plan: revise task 2"]);
    let led = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_regesta")).args(args).env_remove("REGESTA_PLAN").env("GIT_CEILING_DIRECTORIES", &root).current_dir(&m).output().unwrap()
    };
    assert_eq!(led(&["init", "docs/plan.md"]).status.code(), Some(0));
    let head = g(&wt, &["rev-parse", "HEAD"]);
    assert_eq!(led(&["dispatch", "2", "--model", "m", "--worktree", wt.to_str().unwrap(), "--base", &head]).status.code(), Some(0));
    let ws = m.join(".superpowers/sdd/plan");
    let prompt = || led(&["dispatch-prompt", "2", "--templates", FIXTURES]);
    let o = prompt();
    let e = String::from_utf8_lossy(&o.stderr).to_string();
    assert_eq!(o.status.code(), Some(1), "{e}");
    let want = format!("merge first: git -C {} merge main; nothing written", wt.display());
    assert!(e.contains("lacks") && e.contains("docs/plan.md") && e.contains(&want), "want {want:?} in: {e}");
    assert!(!has(&ws, "task-2-dispatch.md") && !has(&ws, "task-2-brief.md"));
    // a plan changed and not committed cannot reach the worktree by a merge
    g(&wt, &["merge", "-q", "main"]);
    fs::write(m.join("docs/plan.md"), PLAN.replace("Body of task two.", "Body of task two, revised again.")).unwrap();
    let o = prompt();
    let e = String::from_utf8_lossy(&o.stderr).to_string();
    assert_eq!(o.status.code(), Some(1), "{e}");
    assert!(e.contains("uncommitted changes") && e.contains(&format!("git -C {} merge main", wt.display())), "{e}");
    g(&m, &["commit", "-q", "-am", "plan: revise task 2 again"]);
    g(&wt, &["merge", "-q", "main"]);
    let o = prompt();
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(fs::read_to_string(ws.join("task-2-brief.md")).unwrap().contains("revised again"));
    // a worktree that has no copy of the plan cannot show an older one (the worktree
    // branched before the plan was committed, and the standing rules name the main checkout's plan)
    fs::remove_file(ws.join("task-2-brief.md")).unwrap();
    g(&wt, &["rm", "-q", "docs/plan.md"]);
    g(&wt, &["commit", "-q", "-m", "no plan here"]);
    fs::write(m.join("docs/plan.md"), PLAN.replace("Body of task two.", "Body of task two, third time.")).unwrap();
    g(&m, &["commit", "-q", "-am", "plan: revise task 2 a third time"]);
    let o = prompt();
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
}
