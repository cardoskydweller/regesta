//! End to end: `regesta close` against a synthetic git history where the tasks' commits reached `main` by
//! cherry-pick, so no task's sha is an ancestor of `main`.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

struct World {
    root: PathBuf,
    ws: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

impl World {
    /// A repository on `main` with one base commit, `side` not yet made, and a ledger for a plan.
    fn new() -> World {
        let root = std::env::temp_dir().join(format!("regesta-close-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("plan.md"), "# Plan\n\nBody.\n").unwrap();
        let w = World { ws: root.join("sdd/plan"), root };
        for a in [vec!["init", "-q", "-b", "main"], vec!["config", "user.name", "t"], vec!["config", "user.email", "t@example.test"]] {
            w.git(&a);
        }
        w.commit("base.txt", "base\n", "base");
        let o = w.run(&["init", "plan.md", "--dir", w.root.join("sdd").to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(0), "{}", text(&o));
        w
    }

    fn git(&self, args: &[&str]) -> String {
        let o = Command::new("git").args(args).current_dir(&self.root).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", text(&o));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    /// Commits a file on the current branch; the short sha.
    fn commit(&self, file: &str, body: &str, subject: &str) -> String {
        fs::write(self.root.join(file), body).unwrap();
        self.git(&["add", file]);
        self.git(&["commit", "-q", "-m", subject]);
        self.git(&["rev-parse", "--short", "HEAD"])
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_regesta"))
            .args(args)
            .env_remove("REGESTA_PLAN")
            .env("GIT_CEILING_DIRECTORIES", self.root.parent().unwrap())
            .current_dir(&self.root)
            .output()
            .unwrap()
    }

    /// A verb of the ledger.
    fn rg(&self, args: &[&str]) -> Output {
        let mut a = args.to_vec();
        a.extend(["--dir", self.ws.to_str().unwrap()]);
        self.run(&a)
    }

    fn dispatch_done(&self, task: &str, base: &str, done: &str) {
        let o = self.rg(&["dispatch", task, "--model", "m", "--worktree", self.root.to_str().unwrap(), "--base", base]);
        assert_eq!(o.status.code(), Some(0), "{}", text(&o));
        let o = self.rg(&["done", task, "--commit", done]);
        assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    }

    fn status(&self) -> String {
        text(&self.rg(&["status"]))
    }

    fn records(&self) -> String {
        fs::read_to_string(self.ws.join("progress.jsonl")).unwrap()
    }
}

/// The tasks' commits are on `main` as cherry-picks (new shas): the task closes with its dispatch base and its
/// done commit, and nothing is recorded until `--apply`.
#[test]
fn a_cherry_picked_task_closes_with_its_dispatch_base_and_the_done_commit() {
    let w = World::new();
    let base = w.git(&["rev-parse", "--short", "HEAD"]);
    w.git(&["switch", "-q", "-c", "side"]);
    let s1 = w.commit("alpha.txt", "alpha\n", "add alpha");
    let s2 = w.commit("beta.txt", "beta\n", "add beta");
    w.git(&["switch", "-q", "main"]);
    w.commit("main.txt", "m\n", "an unrelated change");
    w.git(&["cherry-pick", &s1]);
    w.git(&["cherry-pick", &s2]);
    assert!(!Command::new("git").args(["merge-base", "--is-ancestor", &s2, "main"]).current_dir(&w.root).status().unwrap().success());
    w.dispatch_done("1", &base, &s2);
    assert!(w.status().contains("in-review"), "{}", w.status());

    let o = w.rg(&["close", "--against", "main"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let out = text(&o);
    assert!(out.contains(&format!("regesta complete 1 --commits {base}..{s2}")), "{out}");
    assert!(out.contains("2 commits, 0 reachable, 2 patch-equal, 0 by subject"), "{out}");
    assert!(out.contains("1 to close (run again with --apply)"), "{out}");
    assert!(w.status().contains("in-review"), "nothing is recorded without --apply: {}", w.status());

    let o = w.rg(&["close", "--against", "main", "--apply"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(w.status().lines().any(|l| l.starts_with("1 ") && l.contains("complete")), "{}", w.status());
    assert!(w.records().contains(&format!(r#""kind":"complete","task":"1","commits":"{base}..{s2}""#)), "{}", w.records());
}

/// A commit that reached `main` with another patch but the same subject counts, and is named; a commit that is not
/// on `main` leaves its task open, names the commit and fails, while the other tasks still close.
#[test]
fn a_subject_match_counts_and_a_missing_commit_leaves_its_task_open() {
    let w = World::new();
    let base = w.git(&["rev-parse", "--short", "HEAD"]);
    w.git(&["switch", "-q", "-c", "side"]);
    let s2 = w.commit("gamma.txt", "gamma\n", "add gamma");
    let s3 = w.commit("delta.txt", "delta\n", "add delta");
    w.git(&["switch", "-q", "main"]);
    w.commit("gamma.txt", "gamma, changed on the way\n", "add gamma");
    w.dispatch_done("2", &base, &s2);
    w.dispatch_done("3", &s2, &s3);

    let o = w.rg(&["close", "--against", "main", "--apply"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    let out = text(&o);
    assert!(out.contains("1 commit, 0 reachable, 0 patch-equal, 1 by subject"), "{out}");
    assert!(out.contains(&format!("by subject: {s2} add gamma")), "{out}");
    assert!(out.contains(&format!("# 3: left open: 1 of 1 commits of {s2}..{s3} are not on main: {s3} add delta")), "{out}");
    assert!(out.contains("2 task(s) not complete, 1 closed, 1 left open: 3"), "{out}");
    let status = w.status();
    assert!(status.lines().any(|l| l.starts_with("2 ") && l.contains("complete")), "{status}");
    assert!(status.lines().any(|l| l.starts_with("3 ") && l.contains("in-review")), "{status}");
}

fn frozen(w: &World, task: &str, round: u32, base: &str, head: &str) {
    let name = format!("task-{task}-rereview-{round}-prompt.md");
    let dir = w.ws.join(format!("task-{task}-rereview-{round}-prompt-inputs"));
    fs::create_dir(&dir).unwrap();
    fs::write(w.ws.join(&name), "the prompt\n").unwrap();
    fs::write(dir.join(&name), "the prompt\n").unwrap();
    let o = Command::new("shasum").args(["-a", "256", &name]).current_dir(&dir).output().unwrap();
    fs::write(dir.join("SHA256SUMS"), &o.stdout).unwrap();
    let rev = |r: &str| w.git(&["rev-parse", r]);
    let json = format!(r#"{{"verb":"rereview-prompt","task":"{task}","round":{round},"repos":[{{"name":"code","path":"/x","base":"{}","head":"{}"}}]}}"#, rev(base), rev(head));
    fs::write(dir.join("inputs.json"), json).unwrap();
}

/// Two re-reviews with no fix record: each round's range comes from its frozen prompt and its counts from its own
/// section of the file (round 2's file holds round 1 above it), and the task's head is the last round's.
#[test]
fn a_round_with_no_fix_record_is_recorded_from_its_frozen_prompt_and_its_own_section() {
    let w = World::new();
    let base = w.git(&["rev-parse", "--short", "HEAD"]);
    w.git(&["switch", "-q", "-c", "side"]);
    let t = w.commit("t.txt", "t\n", "task four");
    let f1 = w.commit("t.txt", "t1\n", "fix four");
    let f2 = w.commit("t.txt", "t2\n", "fix four again");
    w.git(&["switch", "-q", "main"]);
    for sha in [&t, &f1, &f2] {
        w.git(&["cherry-pick", sha]);
    }
    w.dispatch_done("4", &base, &t);
    let round1 = "### Finding Verdicts\n\n- **I1: x.** ADDRESSED.\n- **I2: y.** NOT ADDRESSED.\n";
    let round2 = "### Finding Verdicts\n\n- **I2: y.** ADDRESSED.\n";
    fs::write(w.ws.join("task-4-rereview-1.md"), round1).unwrap();
    fs::write(w.ws.join("task-4-rereview-2.md"), format!("## Re-review 1\n\n{round1}\n## Re-review 2\n\n{round2}")).unwrap();
    frozen(&w, "4", 1, &t, &f1);
    frozen(&w, "4", 2, &f1, &f2);
    let (f1, f2) = (w.git(&["rev-parse", "--short", &f1]), w.git(&["rev-parse", "--short", &f2]));

    let o = w.rg(&["close", "--against", "main"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let out = text(&o);
    let lines: Vec<&str> = out.lines().filter(|l| l.starts_with("regesta ")).collect();
    assert_eq!(
        lines,
        [
            format!("regesta fix 4 --round 1 --addressed 1 --open 1 --commits {t}..{f1}"),
            format!("regesta fix 4 --round 2 --addressed 1 --open 0 --commits {f1}..{f2}"),
            format!("regesta complete 4 --commits {base}..{f2}"),
        ],
        "{out}"
    );
    assert!(out.contains("(the last fix round)"), "{out}");

    let o = w.rg(&["close", "--against", "main", "--apply"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(w.status().lines().any(|l| l.starts_with("4 ") && l.contains("complete") && l.trim_end().ends_with('2')), "{}", w.status());
}

/// A round with no frozen prompt leaves the task open and says how to record it; the other tasks close.
#[test]
fn a_round_with_no_frozen_range_leaves_its_task_open() {
    let w = World::new();
    let base = w.git(&["rev-parse", "--short", "HEAD"]);
    w.git(&["switch", "-q", "-c", "side"]);
    let t = w.commit("t.txt", "t\n", "task five");
    w.git(&["switch", "-q", "main"]);
    w.git(&["cherry-pick", &t]);
    w.dispatch_done("5", &base, &t);
    fs::write(w.ws.join("task-5-rereview-1.md"), "### Finding Verdicts\n\n- **I1: x.** ADDRESSED.\n").unwrap();
    let o = w.rg(&["close", "--against", "main", "--apply"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("# 5: left open: round 1: no frozen range for it in the workspace; record it with `regesta fix 5 --round 1"), "{}", text(&o));
    assert!(w.status().lines().any(|l| l.starts_with("5 ") && l.contains("in-review")), "{}", w.status());
}

/// A reviewed task with no commit anywhere in the record made none; an unreviewed one is not done.
#[test]
fn a_reviewed_task_with_no_commit_closes_without_one_and_an_unreviewed_one_stays() {
    let w = World::new();
    let base = w.git(&["rev-parse", "--short", "HEAD"]);
    for t in ["6", "7"] {
        let o = w.rg(&["dispatch", t, "--model", "m", "--worktree", w.root.to_str().unwrap(), "--base", &base]);
        assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    }
    let o = w.rg(&["review", "6", "--verdict", "clean", "--critical", "0", "--important", "0", "--minor", "0"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let o = w.rg(&["close", "--apply"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    let out = text(&o);
    assert!(out.contains("regesta complete 6 --no-commit"), "{out}");
    assert!(out.contains("# 7: left open: dispatched, with no done, gate, fix or review record: not done"), "{out}");
    assert!(w.records().contains(r#""kind":"complete","task":"6","commits":"—""#), "{}", w.records());
}

#[test]
fn a_ref_that_is_not_a_commit_is_refused_and_a_closed_plan_has_nothing_to_do() {
    let w = World::new();
    let o = w.rg(&["close", "--against", "no-such-branch"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).contains("--against no-such-branch is not a commit here"), "{}", text(&o));
    let o = w.rg(&["close"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("0 task(s) not complete"), "{}", text(&o));
}
