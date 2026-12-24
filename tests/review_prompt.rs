//! End to end: the built `regesta review-prompt` and `rereview-prompt` against throwaway git
//! repos and a throwaway ledger. The templates and the superpowers scripts they replace are
//! fixture copies under tests/fixtures/sdd; no test reads ~/.claude or any real workspace.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/sdd");

/// A scratch directory removed on drop.
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Scratch {
        let p = std::env::temp_dir().join(format!(
            "regesta-review-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir(&p).unwrap();
        Scratch(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, root: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CEILING_DIRECTORIES", root)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

const PLAN: &str = "# Demo plan

Intro text.

## Global Constraints

- Constraint alpha: commit as the tool owner.
- Constraint beta: no network in tests.
  A second line of beta.

## Review Focus

1. **First focus.** Owned by Task 1 only
   and a second line that must survive.
2. **Second focus.** Task 2's `needs_both` test, and
   the continuation line with `detail`.
3. **Third focus.** Task 20's test only.
4. **Fourth focus.** Nobody owns this one.

---

### Task 1: First

Body of task one.

### Task 2: Second

Body of task two.

```
### Task 2 inside a fence is not a heading
```

Last line of task two.

### Task 20: Twenty

Body of task twenty.
";

struct World {
    s: Scratch,
    /// A code repo with a base commit and two further commits.
    repo: PathBuf,
    ws: PathBuf,
    base: String,
    head: String,
}

fn regesta(w: &Path, root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_regesta"))
        .args(args)
        .env_remove("REGESTA_PLAN")
        .env("GIT_CEILING_DIRECTORIES", root)
        .current_dir(w)
        .output()
        .unwrap()
}

impl World {
    fn new() -> World {
        let s = Scratch::new();
        let root = s.0.clone();
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/plan.md"), PLAN).unwrap();
        let repo = root.join("code");
        fs::create_dir(&repo).unwrap();
        git(&repo, &root, &["init", "-q", "-b", "main"]);
        git(&repo, &root, &["config", "user.name", "t"]);
        git(&repo, &root, &["config", "user.email", "t@example.com"]);
        fs::write(repo.join("a.txt"), "a\n").unwrap();
        git(&repo, &root, &["add", "a.txt"]);
        git(&repo, &root, &["commit", "-q", "-m", "base"]);
        let base = git(&repo, &root, &["rev-parse", "HEAD"]);
        fs::write(repo.join("b.txt"), "b\n").unwrap();
        git(&repo, &root, &["add", "b.txt"]);
        git(&repo, &root, &["commit", "-q", "-m", "second"]);
        fs::write(repo.join("c.txt"), "c\n").unwrap();
        git(&repo, &root, &["add", "c.txt"]);
        git(&repo, &root, &["commit", "-q", "-m", "third"]);
        let head = git(&repo, &root, &["rev-parse", "HEAD"]);
        let sdd = root.join(".superpowers/sdd");
        fs::create_dir_all(&sdd).unwrap();
        let ws = sdd.join("plan");
        let w = World {
            s,
            repo,
            ws,
            base,
            head,
        };
        w.led(&["init", "docs/plan.md", "--dir", sdd.to_str().unwrap()]);
        w.led(&[
            "dispatch",
            "2",
            "--model",
            "sonnet",
            "--worktree",
            w.repo.to_str().unwrap(),
            "--base",
            &w.base,
        ]);
        w
    }

    fn root(&self) -> &Path {
        &self.s.0
    }

    /// A ledger command against this world's ledger.
    fn led(&self, args: &[&str]) -> Output {
        let mut a: Vec<&str> = args.to_vec();
        let ws = self.ws.to_str().unwrap().to_string();
        let sdd = self.root().join(".superpowers/sdd").to_str().unwrap().to_string();
        if args[0] == "init" {
            let o = regesta(self.root(), self.root(), &a);
            assert_eq!(o.status.code(), Some(0), "{}", err(&o));
            return o;
        }
        let _ = sdd;
        a.push("--dir");
        a.push(&ws);
        let o = regesta(self.root(), self.root(), &a);
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", err(&o));
        o
    }

    fn rule(&self, text: &str, task: Option<&str>) {
        let mut a = vec!["rule", text, "--why", "because", "--cost", "none"];
        if let Some(t) = task {
            a.extend(["--task", t]);
        }
        self.led(&a);
    }

    fn report(&self, task: &str) {
        fs::write(self.ws.join(format!("task-{task}-report.md")), "I built it.\n").unwrap();
    }

    fn run(&self, verb: &str, task: &str, extra: &[&str]) -> Output {
        let mut a = vec![verb, task, "--dir", self.ws.to_str().unwrap(), "--templates", FIXTURES];
        a.extend_from_slice(extra);
        regesta(self.root(), self.root(), &a)
    }

    fn files(&self, dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}
fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

/// Every `[NAME]` placeholder-shaped word left in `text`.
fn bracket_words(text: &str) -> Vec<String> {
    let mut v = Vec::new();
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'[' && i + 2 < b.len() && b[i + 1].is_ascii_uppercase() {
            let mut j = i + 2;
            while j < b.len() && (b[j].is_ascii_uppercase() || b[j].is_ascii_digit() || b[j] == b'_') {
                j += 1;
            }
            if j < b.len() && b[j] == b']' {
                v.push(text[i..=j].to_string());
            }
        }
        i += 1;
    }
    v
}

fn rulings_world() -> World {
    let w = World::new();
    w.rule("Unrelated ruling about nothing", None);
    w.rule("A ruling carried by its task field", Some("2"));
    w.rule("T2: prefixed ruling", None);
    w.rule("Plan says Task 2's thing must hold", None);
    w.rule("T20: belongs to task twenty", None);
    w.rule("Mentions Task 20 only", None);
    w.report("2");
    w
}

#[test]
fn the_happy_path_writes_three_files_and_prints_the_dispatch_line() {
    let w = rulings_world();
    let o = w.run("review-prompt", "2", &["--note", "A hand note"]);
    let text = out(&o);
    assert_eq!(o.status.code(), Some(0), "{text}{}", err(&o));
    let ws = w.ws.to_str().unwrap();
    let (b7, h7) = (&w.base[..7], &w.head[..7]);
    let prompt = fs::read_to_string(w.ws.join("task-2-reviewer-prompt.md")).unwrap();
    assert!(!prompt.contains("Subagent ("), "{prompt}");
    assert!(!prompt.contains("prompt: |"));
    assert!(!prompt.contains("description:") && !prompt.contains("model:"));
    assert!(bracket_words(&prompt).is_empty(), "{:?}", bracket_words(&prompt));
    assert!(
        prompt.starts_with("You are reviewing one task's implementation"),
        "{prompt}"
    );
    // the template's own reviewer-facing brackets stay
    assert!(prompt.contains("[Approved | Needs fixes]"));
    assert!(
        prompt.contains(&format!("Read the task brief: {ws}/task-2-brief.md")),
        "{prompt}"
    );
    assert!(prompt.contains(&format!("Read the binding constraints in {ws}/task-2-constraints.md")));
    assert!(prompt.contains(&format!("Read the implementer's report: {ws}/task-2-report.md")));
    assert!(
        prompt.contains(&format!("**Base:** {b7}")) && prompt.contains(&format!("**Head:** {h7}")),
        "{prompt}"
    );
    assert!(prompt.contains(&format!("**Diff file:** {ws}/review-{b7}..{h7}.diff")));
    assert!(
        prompt.contains(&format!("`git diff --stat {b7}..{h7}`")),
        "the template's own fallback still runs"
    );

    let c = fs::read_to_string(w.ws.join("task-2-constraints.md")).unwrap();
    assert!(c.starts_with("## Global Constraints\n\n- Constraint alpha"), "{c}");
    assert!(c.contains("- Constraint beta: no network in tests.\n  A second line of beta.\n"));
    assert!(!c.contains("Intro text") && !c.contains("---"));
    // the focus item Task 2 owns, whole; Task 20's and Task 1's and nobody's are left out
    assert!(
        c.contains("2. **Second focus.** Task 2's `needs_both` test, and\n   the continuation line with `detail`.\n"),
        "{c}"
    );
    assert!(
        !c.contains("First focus") && !c.contains("Third focus") && !c.contains("Fourth focus"),
        "{c}"
    );
    // rulings: the task field, the T2: prefix, a Task 2's mention; not T20, Task 20, or the unrelated one
    assert!(
        c.contains("## Controller rulings for this task (regesta rulings 2, 3, 4)"),
        "{c}"
    );
    assert!(c.contains("2. A ruling carried by its task field — why: because — cost if wrong: none\n"));
    assert!(c.contains("3. T2: prefixed ruling — why: because") && c.contains("4. Plan says Task 2's thing must hold"));
    assert!(
        !c.contains("Unrelated ruling") && !c.contains("T20:") && !c.contains("Mentions Task 20"),
        "{c}"
    );
    assert!(c.ends_with("## Controller notes\n\n- A hand note\n"), "{c}");

    // the brief came out of the plan and the package out of git
    let brief = fs::read_to_string(w.ws.join("task-2-brief.md")).unwrap();
    assert!(
        brief.starts_with("### Task 2: Second\n") && brief.contains("Last line of task two."),
        "{brief}"
    );
    assert!(!brief.contains("Body of task twenty"));
    let diff = fs::read_to_string(w.ws.join(format!("review-{b7}..{h7}.diff"))).unwrap();
    assert!(diff.contains("## Commits\n") && diff.contains("third") && diff.contains("+++ b/c.txt"));

    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 7, "{text}");
    assert_eq!(lines[6], "then: regesta agent 2 reviewer <id> --model <m>", "{text}");
    assert!(
        lines[1].starts_with(&format!("wrote {ws}/task-2-brief.md (extracted from the plan)")),
        "{text}"
    );
    assert!(
        lines[0].starts_with(&format!("wrote {ws}/task-2-reviewer-prompt.md (template ")),
        "{text}"
    );
    assert!(
        lines[2].starts_with(&format!(
            "wrote {ws}/task-2-constraints.md: global constraints, review focus 2, rulings 2,3,4, 1 note"
        )),
        "{text}"
    );
    assert!(
        lines[3].starts_with(&format!("wrote {ws}/review-{b7}..{h7}.diff: 2 commit(s), ")),
        "{text}"
    );
    assert_eq!(lines[4], format!("froze: {ws}/task-2-reviewer-prompt-inputs (5 files)"), "{text}");
    assert!(
        lines[5].starts_with("dispatch \"Review Task 2 (spec + quality)\": Read ")
            && lines[5].contains(&format!("The code is in {} ({b7}..{h7}).", w.repo.display())),
        "{text}"
    );
}

#[test]
fn the_package_is_byte_for_byte_what_the_superpowers_script_writes() {
    let w = rulings_world();
    let o = w.run("review-prompt", "2", &[]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let ours = fs::read(w.ws.join(format!("review-{}..{}.diff", &w.base[..7], &w.head[..7]))).unwrap();
    let theirs = w.root().join("script-package.diff");
    let s = Command::new("bash")
        .arg(format!("{FIXTURES}/scripts/review-package"))
        .arg(w.root().join("docs/plan.md"))
        .arg(&w.base)
        .arg(&w.head)
        .arg(&theirs)
        .current_dir(&w.repo)
        .env("GIT_CEILING_DIRECTORIES", w.root())
        .output()
        .unwrap();
    assert!(s.status.success(), "{}", err(&s));
    assert_eq!(
        String::from_utf8_lossy(&ours),
        String::from_utf8_lossy(&fs::read(theirs).unwrap())
    );
}

#[test]
fn the_brief_is_extracted_as_the_superpowers_script_extracts_it() {
    let w = rulings_world();
    let o = w.run("review-prompt", "2", &[]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let theirs = w.root().join("script-brief.md");
    let s = Command::new("bash")
        .arg(format!("{FIXTURES}/scripts/task-brief"))
        .arg(w.root().join("docs/plan.md"))
        .arg("2")
        .arg(&theirs)
        .output()
        .unwrap();
    assert!(s.status.success(), "{}", err(&s));
    assert_eq!(
        fs::read(w.ws.join("task-2-brief.md")).unwrap(),
        fs::read(theirs).unwrap()
    );
}

/// A repo whose only history starts at a root commit.
fn root_repo(w: &World, name: &str) -> PathBuf {
    let r = w.root().join(name);
    fs::create_dir(&r).unwrap();
    git(&r, w.root(), &["init", "-q", "-b", "main"]);
    git(&r, w.root(), &["config", "user.name", "t"]);
    git(&r, w.root(), &["config", "user.email", "t@example.com"]);
    fs::write(r.join(format!("{name}.txt")), format!("{name}\n")).unwrap();
    git(&r, w.root(), &["add", "."]);
    git(&r, w.root(), &["commit", "-q", "-m", &format!("first of {name}")]);
    r
}

#[test]
fn two_root_commit_repos_share_one_package_and_the_fallback_sentence_is_replaced() {
    let w = rulings_world();
    let (a, b) = (root_repo(&w, "alpha"), root_repo(&w, "beta"));
    let o = w.run(
        "review-prompt",
        "2",
        &[
            "--repo",
            &format!("{}@root", a.display()),
            "--repo",
            &format!("{}@root", b.display()),
        ],
    );
    let text = out(&o);
    assert_eq!(o.status.code(), Some(0), "{text}{}", err(&o));
    let (ha, hb) = (
        git(&a, w.root(), &["rev-parse", "--short", "HEAD"]),
        git(&b, w.root(), &["rev-parse", "--short", "HEAD"]),
    );
    let diff = fs::read_to_string(w.ws.join(format!("review-task-2-{ha}+{hb}.diff"))).unwrap();
    assert!(diff.starts_with("# Review package: task 2, 2 repositories\n"), "{diff}");
    assert!(
        diff.contains(&format!("# Repository: alpha ({}) root..{ha}", a.display())),
        "{diff}"
    );
    assert!(diff.contains(&format!("# Repository: beta ({}) root..{hb}", b.display())));
    assert!(
        diff.contains("first of alpha") && diff.contains("+++ b/beta.txt") && diff.contains(" alpha.txt "),
        "{diff}"
    );
    let prompt = fs::read_to_string(w.ws.join("task-2-reviewer-prompt.md")).unwrap();
    assert!(!prompt.contains("If the diff file is missing"), "{prompt}");
    assert!(
        prompt.contains(&format!(
            "The diff file covers 2 repositories: alpha ({}), beta ({}).",
            a.display(),
            b.display()
        )),
        "{prompt}"
    );
    assert!(prompt.contains(&format!("**Head:** alpha {ha}, beta {hb}")), "{prompt}");
    assert!(bracket_words(&prompt).is_empty());
    let c = fs::read_to_string(w.ws.join("task-2-constraints.md")).unwrap();
    assert!(
        c.contains("- alpha starts at a root commit: its base is git's empty tree."),
        "{c}"
    );
    assert!(c.contains("- beta starts at a root commit: its base is git's empty tree."));
}

#[test]
fn out_names_where_every_file_goes_and_creates_it() {
    let w = rulings_world();
    let before = w.files(&w.ws);
    let dest = w.root().join("elsewhere/deeper");
    let o = w.run("review-prompt", "2", &["--out", dest.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let names = w.files(&dest);
    assert_eq!(names.len(), 5, "brief, constraints, diff, prompt, the frozen inputs: {names:?}");
    assert!(names.contains(&"task-2-reviewer-prompt-inputs".to_string()), "{names:?}");
    assert!(names.contains(&"task-2-reviewer-prompt.md".to_string()));
    assert_eq!(w.files(&w.ws), before, "the workspace gained nothing");
    let prompt = fs::read_to_string(dest.join("task-2-reviewer-prompt.md")).unwrap();
    assert!(
        prompt.contains(&format!("Read the task brief: {}/task-2-brief.md", dest.display())),
        "{prompt}"
    );
    assert!(prompt.contains(&format!(
        "Read the implementer's report: {}/task-2-report.md",
        w.ws.display()
    )));
}

#[test]
fn neither_verb_touches_the_progress_files() {
    let w = rulings_world();
    w.led(&[
        "review",
        "2",
        "--verdict",
        "fix",
        "--critical",
        "1",
        "--important",
        "0",
        "--minor",
        "0",
        "--note",
        "N1",
    ]);
    let snap = || {
        (
            fs::read(w.ws.join("progress.jsonl")).unwrap(),
            fs::read(w.ws.join("progress.md")).unwrap(),
        )
    };
    let before = snap();
    assert_eq!(w.run("review-prompt", "2", &[]).status.code(), Some(0));
    assert_eq!(
        w.run("rereview-prompt", "2", &["--fix-base", &w.base]).status.code(),
        Some(0)
    );
    assert!(before == snap(), "progress.jsonl or progress.md changed");
}

/// A refusal: the exit code, a word in stderr, and nothing written anywhere it could write.
fn refuses(w: &World, verb: &str, extra: &[&str], code: i32, word: &str) {
    let dest = w.root().join("refused-out");
    let ws_before = w.files(&w.ws);
    let mut a = extra.to_vec();
    a.extend(["--out", dest.to_str().unwrap()]);
    let o = w.run(verb, "2", &a);
    assert_eq!(o.status.code(), Some(code), "{extra:?}: {}{}", out(&o), err(&o));
    assert!(err(&o).contains(word), "{extra:?}: stderr lacks '{word}': {}", err(&o));
    assert!(out(&o).is_empty(), "a refusal prints no wrote-lines: {}", out(&o));
    assert!(!dest.exists(), "{extra:?}: --out was created: {:?}", w.files(&dest));
    assert_eq!(w.files(&w.ws), ws_before, "{extra:?}: the workspace changed");
}

#[test]
fn a_missing_implementer_report_exits_1_and_writes_nothing() {
    let w = rulings_world();
    fs::remove_file(w.ws.join("task-2-report.md")).unwrap();
    refuses(&w, "review-prompt", &[], 1, "no implementer report at");
    fs::write(w.ws.join("task-2-report.md"), "").unwrap();
    refuses(&w, "review-prompt", &[], 1, "no implementer report at");
}

#[test]
fn an_empty_range_exits_1_and_writes_nothing() {
    let w = rulings_world();
    refuses(&w, "review-prompt", &["--base", &w.head], 1, "empty commit range");
}

#[test]
fn a_base_that_is_not_an_ancestor_exits_1_and_writes_nothing() {
    let w = rulings_world();
    git(&w.repo, w.root(), &["switch", "-q", "-c", "side", &w.base]);
    fs::write(w.repo.join("side.txt"), "s").unwrap();
    git(&w.repo, w.root(), &["add", "side.txt"]);
    git(&w.repo, w.root(), &["commit", "-q", "-m", "side"]);
    let side = git(&w.repo, w.root(), &["rev-parse", "HEAD"]);
    refuses(
        &w,
        "review-prompt",
        &["--base", &side, "--head", &w.head],
        1,
        "not an ancestor",
    );
}

#[test]
fn a_dispatch_worktree_that_was_reaped_exits_2_and_asks_for_repo() {
    let w = rulings_world();
    w.led(&[
        "dispatch",
        "7",
        "--model",
        "sonnet",
        "--worktree",
        "/nonexistent/reaped/wt",
        "--base",
        &w.base,
    ]);
    w.report("7");
    let o = w.run("review-prompt", "7", &[]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(
        err(&o).contains("does not exist") && err(&o).contains("pass --repo <dir>"),
        "{}",
        err(&o)
    );
    // and naming the repo makes it work
    let o = w.run(
        "review-prompt",
        "7",
        &[
            "--repo",
            w.repo.to_str().unwrap(),
            "--brief",
            w.root().join("docs/plan.md").to_str().unwrap(),
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
}

#[test]
fn a_focus_item_that_does_not_exist_exits_2_and_writes_nothing() {
    let w = rulings_world();
    refuses(&w, "review-prompt", &["--focus", "9"], 2, "--focus 9");
    refuses(&w, "review-prompt", &["--rule", "99"], 2, "--rule 99");
}

fn templates_with(w: &World, name: &str, edit: impl Fn(&str) -> String) -> PathBuf {
    let d = w.root().join(format!("templates-{name}"));
    fs::create_dir(&d).unwrap();
    for f in ["task-reviewer-prompt.md", "re-review-prompt.md"] {
        let t = fs::read_to_string(format!("{FIXTURES}/{f}")).unwrap();
        fs::write(d.join(f), edit(&t)).unwrap();
    }
    d
}

#[test]
fn a_template_with_a_new_placeholder_is_refused_and_nothing_is_written() {
    let w = rulings_world();
    let d = templates_with(&w, "extra", |t| {
        t.replace("Read the task brief:", "Extra [EXTRA_THING] here. Read the task brief:")
    });
    refuses(
        &w,
        "review-prompt",
        &["--templates", d.to_str().unwrap()],
        1,
        "[EXTRA_THING]",
    );
}

#[test]
fn a_template_without_a_prompt_block_is_refused() {
    let w = rulings_world();
    let d = templates_with(&w, "noprompt", |t| t.replace("prompt: |", "text: |"));
    refuses(
        &w,
        "review-prompt",
        &["--templates", d.to_str().unwrap()],
        1,
        "no \"prompt: |\" block in a code fence",
    );
}

#[test]
fn a_template_that_lost_its_fallback_sentence_is_refused_for_several_repos() {
    let w = rulings_world();
    let (a, b) = (root_repo(&w, "alpha"), root_repo(&w, "beta"));
    let d = templates_with(&w, "nofallback", |t| {
        t.replace("If the diff file is missing, fetch the diff yourself:", "Fetch it:")
    });
    let (ra, rb) = (format!("{}@root", a.display()), format!("{}@root", b.display()));
    refuses(
        &w,
        "review-prompt",
        &["--templates", d.to_str().unwrap(), "--repo", &ra, "--repo", &rb],
        1,
        "template changed",
    );
}

#[test]
fn an_unknown_flag_exits_2_listing_the_accepted_ones() {
    let w = rulings_world();
    let o = w.run("review-prompt", "2", &["--bogus", "x"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        err(&o).contains("unknown flag --bogus")
            && err(&o).contains("--focus <n>")
            && err(&o).contains("--templates <dir>"),
        "{}",
        err(&o)
    );
}

// ---- rereview-prompt ----

fn review(w: &World, note: Option<&str>) {
    let mut a = vec![
        "review",
        "2",
        "--verdict",
        "fix",
        "--critical",
        "1",
        "--important",
        "2",
        "--minor",
        "3",
    ];
    if let Some(n) = note {
        a.extend(["--note", n]);
    }
    w.led(&a);
}

fn fix(w: &World, round: &str) {
    w.led(&[
        "fix",
        "2",
        "--round",
        round,
        "--addressed",
        "1",
        "--open",
        "0",
        "--commits",
        "a..b",
    ]);
}

#[test]
fn rereview_round_one_takes_the_review_note_and_rulings_recorded_after_it() {
    let w = World::new();
    w.report("2");
    w.rule("T2: ruling before the review", None);
    review(&w, Some("C1 the thing is broken (file.rs:9)"));
    w.rule("T2: ruling after the review", None);
    w.rule("Unrelated ruling after the review", None);
    let o = w.run(
        "rereview-prompt",
        "2",
        &["--fix-base", &w.base, "--note", "Please also check X"],
    );
    let text = out(&o);
    assert_eq!(o.status.code(), Some(0), "{text}{}", err(&o));
    let p = fs::read_to_string(w.ws.join("task-2-rereview-1-prompt.md")).unwrap();
    assert!(p.starts_with("You are re-reviewing one task's fix round."), "{p}");
    assert!(
        !p.contains("Subagent (") && bracket_words(&p).is_empty(),
        "{:?}",
        bracket_words(&p)
    );
    assert!(p.contains("- C1 the thing is broken (file.rs:9) (review of "), "{p}");
    assert!(p.contains(": 1 Critical, 2 Important, 3 Minor)"), "{p}");
    assert!(
        p.contains("- Controller's ruling 2: T2: ruling after the review — why: because"),
        "{p}"
    );
    assert!(
        !p.contains("ruling before the review") && !p.contains("Unrelated ruling"),
        "{p}"
    );
    assert!(p.contains("- Please also check X"), "{p}");
    assert!(
        p.contains(&format!("**Fix base:** {}", &w.base[..7])) && p.contains(&format!("**Head:** {}", &w.head[..7])),
        "{p}"
    );
    assert!(p.contains(&format!("{}/task-2-report.md", w.ws.display())));
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].starts_with("wrote ") && lines[0].contains("task-2-rereview-1-prompt.md (template "),
        "{text}"
    );
    assert!(
        lines[2].starts_with("findings: review of ") && lines[2].contains("rulings 2") && lines[2].contains("1 note"),
        "{text}"
    );
    assert!(
        text.contains("dispatch \"Re-review Task 2 fix round 1\": Read "),
        "{text}"
    );
    assert!(
        w.ws.join(format!("review-{}..{}.diff", &w.base[..7], &w.head[..7]))
            .is_file()
    );
}

#[test]
fn rereview_round_two_is_anchored_on_fix_round_one() {
    let w = World::new();
    w.report("2");
    review(&w, Some("FIRST-ROUND finding"));
    w.rule("T2: ruling in round one", None);
    fix(&w, "1");
    review(&w, Some("SECOND-ROUND finding"));
    w.rule("T2: ruling in round two", None);
    // no --round: the highest recorded fix round, 1, is the default
    let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let p1 = fs::read_to_string(w.ws.join("task-2-rereview-1-prompt.md")).unwrap();
    assert!(p1.contains("FIRST-ROUND") && p1.contains("ruling in round one"), "{p1}");
    assert!(
        !p1.contains("SECOND-ROUND") && !p1.contains("ruling in round two"),
        "round 1 stops at its fix record: {p1}"
    );
    let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base, "--round", "2"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let p = fs::read_to_string(w.ws.join("task-2-rereview-2-prompt.md")).unwrap();
    assert!(p.contains("SECOND-ROUND") && p.contains("ruling in round two"), "{p}");
    assert!(!p.contains("FIRST-ROUND") && !p.contains("ruling in round one"), "{p}");
}

#[test]
fn rereview_takes_findings_from_a_file_verbatim() {
    let w = World::new();
    w.report("2");
    let f = w.root().join("findings.md");
    let body = "- **C1** [TODO] quoted verbatim\n  - second line, kept as written\n";
    fs::write(&f, body).unwrap();
    let o = w.run(
        "rereview-prompt",
        "2",
        &["--fix-base", &w.base, "--findings", f.to_str().unwrap()],
    );
    assert_eq!(o.status.code(), Some(0), "no regesta findings needed: {}", err(&o));
    let p = fs::read_to_string(w.ws.join("task-2-rereview-1-prompt.md")).unwrap();
    assert!(p.contains(body.trim_end()), "{p}");
    let o = w.run(
        "rereview-prompt",
        "2",
        &["--fix-base", &w.base, "--findings", "/nonexistent/f.md"],
    );
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn rereview_with_no_findings_exits_1_and_writes_nothing() {
    let w = World::new();
    w.report("2");
    refuses(
        &w,
        "rereview-prompt",
        &["--fix-base", &w.base],
        1,
        "no findings for task 2 round 1 in the ledger; pass --findings <file|->",
    );
}

#[test]
fn rereview_needs_a_fix_base() {
    let w = World::new();
    w.report("2");
    let o = w.run("rereview-prompt", "2", &[]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("--fix-base"), "{}", err(&o));
}

#[test]
fn rule_and_focus_flags_add_what_the_selection_rules_leave_out() {
    let w = rulings_world();
    let o = w.run("review-prompt", "2", &["--rule", "1", "--focus", "4"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let c = fs::read_to_string(w.ws.join("task-2-constraints.md")).unwrap();
    assert!(c.contains("1. Unrelated ruling about nothing"), "{c}");
    assert!(c.contains("(regesta rulings 1, 2, 3, 4)"), "ledger order: {c}");
    assert!(
        c.contains("4. **Fourth focus.**") && c.contains("2. **Second focus.**"),
        "{c}"
    );
    assert!(out(&o).contains("review focus 2,4, rulings 1,2,3,4"), "{}", out(&o));
}

#[test]
fn a_template_missing_a_supplied_placeholder_is_refused_and_nothing_is_written() {
    let w = rulings_world();
    let d = templates_with(&w, "noconstraints", |t| {
        t.replace("[GLOBAL_CONSTRAINTS]", "(see elsewhere)")
    });
    refuses(
        &w,
        "review-prompt",
        &["--templates", d.to_str().unwrap()],
        1,
        "has no [GLOBAL_CONSTRAINTS]",
    );
}

#[test]
fn a_root_base_gives_a_fallback_command_that_runs() {
    let w = rulings_world();
    let a = root_repo(&w, "alpha");
    let o = w.run("review-prompt", "2", &["--repo", &format!("{}@root", a.display())]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let prompt = fs::read_to_string(w.ws.join("task-2-reviewer-prompt.md")).unwrap();
    let i = prompt.find("`git diff --stat ").unwrap() + 1;
    let stat = &prompt[i..i + prompt[i..].find('`').unwrap()];
    let j = prompt.find("and `git diff ").unwrap() + 5;
    let diff = &prompt[j..j + prompt[j..].find('`').unwrap()];
    for cmd in [stat, diff] {
        let mut full = vec!["-C", a.to_str().unwrap()];
        full.extend(cmd.split(' ').skip(1));
        let r = Command::new("git")
            .args(&full)
            .env("GIT_CEILING_DIRECTORIES", w.root())
            .output()
            .unwrap();
        assert_eq!(r.status.code(), Some(0), "{cmd}: {}", err(&r));
    }
}

#[test]
fn a_plan_without_review_focus_and_odd_repo_names_still_work() {
    let w = rulings_world();
    let plan = w.root().join("docs/plan.md");
    let text = fs::read_to_string(&plan).unwrap();
    let cut = text.find("## Review Focus").unwrap();
    let end = text.find("---").unwrap();
    fs::write(&plan, format!("{}{}", &text[..cut], &text[end..])).unwrap();
    let o = w.run(
        "review-prompt",
        "2",
        &["--repo", &format!("{}/../code", w.repo.display())],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let c = fs::read_to_string(w.ws.join("task-2-constraints.md")).unwrap();
    assert!(!c.contains("Review Focus"), "{c}");
    assert!(
        out(&o).contains(&format!("The code is in {} (", w.repo.display())),
        "{}",
        out(&o)
    );
    let at = root_repo(&w, "we@ird");
    let o = w.run(
        "review-prompt",
        "2",
        &["--repo", at.to_str().unwrap(), "--base", "root"],
    );
    assert_eq!(o.status.code(), Some(0), "dir with @ in its name: {}", err(&o));
}

/// `ledger <args> --dir <ws>` with `input` on stdin.
fn with_stdin(w: &World, args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_regesta"))
        .args(args)
        .args(["--dir", w.ws.to_str().unwrap()])
        .env_remove("REGESTA_PLAN")
        .env("GIT_CEILING_DIRECTORIES", w.root())
        .current_dir(w.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A command that exits before it reads its stdin closes the pipe; its output is still the verdict.
    if let Err(e) = child.stdin.take().unwrap().write_all(input.as_bytes()) {
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
    }
    child.wait_with_output().unwrap()
}

fn done_args<'a>(w: &'a World, handback: &'a str) -> Vec<&'a str> {
    vec!["done", "2", "--commit", &w.head, "--handback", handback]
}

#[test]
fn done_stores_the_hand_back_as_the_report_when_there_is_none() {
    let w = World::new();
    let o = with_stdin(&w, &done_args(&w, "-"), "DONE\nthe hand-back text\n");
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let report = w.ws.join("task-2-report.md");
    assert_eq!(fs::read_to_string(&report).unwrap(), "DONE\nthe hand-back text\n");
    assert_eq!(
        out(&o),
        format!("wrote {} (24 bytes, the hand-back)\n", report.display())
    );
    assert!(fs::read_to_string(w.ws.join("progress.jsonl")).unwrap().contains("\"kind\":\"done\""));
    let o = w.run("review-prompt", "2", &[]);
    assert_eq!(o.status.code(), Some(0), "review-prompt reads the stored report: {}", err(&o));
}

#[test]
fn done_keeps_the_implementers_report_and_still_records() {
    let w = World::new();
    w.report("2");
    let o = with_stdin(&w, &done_args(&w, "-"), "DONE\nthe hand-back text\n");
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(fs::read_to_string(w.ws.join("task-2-report.md")).unwrap(), "I built it.\n");
    assert!(
        out(&o).contains("(12 bytes, the implementer's own report); the hand-back was not stored"),
        "{}",
        out(&o)
    );
    assert!(fs::read_to_string(w.ws.join("progress.jsonl")).unwrap().contains("\"kind\":\"done\""));
}

#[test]
fn done_reads_the_hand_back_from_a_file() {
    let w = World::new();
    let f = w.root().join("handback.md");
    fs::write(&f, "from a file\n").unwrap();
    let o = with_stdin(&w, &done_args(&w, f.to_str().unwrap()), "");
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(fs::read_to_string(w.ws.join("task-2-report.md")).unwrap(), "from a file\n");
}

#[test]
fn done_with_an_empty_hand_back_exits_2_and_records_nothing() {
    let w = World::new();
    let before = fs::read_to_string(w.ws.join("progress.jsonl")).unwrap();
    let o = with_stdin(&w, &done_args(&w, "-"), " \n\n");
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    let f = w.root().join("empty.md");
    fs::write(&f, "\n").unwrap();
    let o = with_stdin(&w, &done_args(&w, f.to_str().unwrap()), "");
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(err(&o).contains("the hand-back is empty"), "{}", err(&o));
    assert_eq!(fs::read_to_string(w.ws.join("progress.jsonl")).unwrap(), before);
    assert!(!w.ws.join("task-2-report.md").exists());
}

#[test]
fn rereview_takes_findings_from_stdin_verbatim() {
    let w = World::new();
    w.report("2");
    let body = "- **C1** [TODO] from a pipe\n  - second line\n";
    let o = with_stdin(&w, &["rereview-prompt", "2", "--fix-base", &w.base, "--templates", FIXTURES, "--findings", "-"], body);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(out(&o).contains("findings: verbatim from stdin"), "{}", out(&o));
    let p = fs::read_to_string(w.ws.join("task-2-rereview-1-prompt.md")).unwrap();
    assert!(p.contains(body.trim_end()), "{p}");
}

#[test]
fn rereview_with_empty_stdin_findings_exits_2_and_writes_nothing() {
    let w = World::new();
    w.report("2");
    let before = w.files(&w.ws);
    let o = with_stdin(&w, &["rereview-prompt", "2", "--fix-base", &w.base, "--templates", FIXTURES, "--findings", "-"], "\n");
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(err(&o).contains("stdin is empty"), "{}", err(&o));
    assert_eq!(w.files(&w.ws), before);
}

#[test]
fn done_overwrites_a_zero_byte_report_with_the_hand_back() {
    let w = World::new();
    let report = w.ws.join("task-2-report.md");
    fs::write(&report, "").unwrap();
    let o = with_stdin(&w, &done_args(&w, "-"), "DONE\nreal text\n");
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(fs::read_to_string(&report).unwrap(), "DONE\nreal text\n");
    assert!(out(&o).contains("(15 bytes, the hand-back)"), "{}", out(&o));
}

fn corrections_world() -> World {
    let w = World::new();
    w.report("2");
    fs::write(
        w.ws.join("dispatch-notes.md"),
        "# Notes\n\n## Task 2 (web)\n\nCut wireConsentOp.\n\n## Task 20\n\nTwenty's note.\n",
    )
    .unwrap();
    fs::write(
        w.ws.join("standing-rules.md"),
        "# Rules\n\n## Where\n\nElsewhere.\n\n## Don't over-engineer (owner)\n\nBuild the least.\n\n## Git\n\nNo amend.\n",
    )
    .unwrap();
    fs::write(w.ws.join("gate.json"), r#"{"review_include":["standing-rules.md#Don't over-engineer"]}"#).unwrap();
    w
}

#[test]
fn constraints_carry_the_workspace_corrections() {
    let w = corrections_world();
    let o = w.run("review-prompt", "2", &[]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let c = fs::read_to_string(w.ws.join("task-2-constraints.md")).unwrap();
    assert!(c.contains("Cut wireConsentOp."), "{c}");
    assert!(c.contains("Build the least."), "{c}");
    assert!(!c.contains("Twenty's note") && !c.contains("Elsewhere.") && !c.contains("No amend."), "{c}");
}

#[test]
fn an_include_naming_a_missing_section_stops_the_verb() {
    let w = corrections_world();
    fs::write(w.ws.join("gate.json"), r#"{"review_include":["standing-rules.md#Nope"]}"#).unwrap();
    let o = w.run("review-prompt", "2", &[]);
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    assert!(err(&o).contains("Nope"), "{}", err(&o));
}

#[test]
fn rereview_findings_end_with_the_workspace_corrections() {
    let w = corrections_world();
    let f = w.root().join("findings.md");
    fs::write(&f, "- C1 broken\n").unwrap();
    let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base, "--findings", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let p = fs::read_to_string(w.ws.join("task-2-rereview-1-prompt.md")).unwrap();
    assert!(p.contains("- C1 broken\n") && p.contains("Cut wireConsentOp.") && p.contains("Build the least."), "{p}");
    assert!(!p.contains("Twenty's note"), "{p}");
}

#[test]
fn review_prompt_final_reviews_the_whole_branch() {
    let w = corrections_world();
    w.rule("A ruling for nobody in particular", None);
    w.led(&["defer", "open thing", "--task", "2"]);
    w.led(&["defer", "closed thing", "--task", "2"]);
    w.led(&["resolve", "2", "fixed"]);
    fs::write(w.ws.join("progress.md"), "# progress\n").unwrap();
    let o = w.run("review-prompt", "final", &[]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let c = fs::read_to_string(w.ws.join("task-final-constraints.md")).unwrap();
    assert!(c.contains("A ruling for nobody in particular"), "{c}");
    assert!(c.contains("open thing") && !c.contains("closed thing"), "{c}");
    assert!(c.contains("Cut wireConsentOp.") && c.contains("Twenty's note"), "{c}");
    let (b7, h7) = (&w.base[..7], &w.head[..7]);
    assert!(w.ws.join(format!("review-{b7}..{h7}.diff")).exists());
    let p = fs::read_to_string(w.ws.join("task-final-reviewer-prompt.md")).unwrap();
    assert!(p.contains("docs/plan.md"), "the plan is the brief: {p}");
}

#[test]
fn review_prompt_final_uses_the_whole_branch_template_with_the_spec_and_two_report_sections() {
    let w = corrections_world();
    let plan = w.root().join("docs/plan.md");
    let text = fs::read_to_string(&plan).unwrap().replacen("Intro text.", "**Spec:** `docs/spec.md` (§2\nonly)", 1);
    fs::write(&plan, text).unwrap();
    fs::write(w.ws.join("progress.md"), "# progress\n").unwrap();
    let o = w.run("review-prompt", "final", &[]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let p = fs::read_to_string(w.ws.join("task-final-reviewer-prompt.md")).unwrap();
    assert!(p.contains("Senior Code Reviewer") && !p.contains("task-scoped gate"), "{p}");
    assert!(p.contains("The spec (the plan's **Spec:** line): `docs/spec.md` (§2 only)"), "{p}");
    assert!(p.contains("task-final-constraints.md") && p.contains(&format!("git diff {}..{}", &w.base[..7], &w.head[..7])), "{p}");
    assert!(p.contains("### Rulings as the code holds them") && p.contains("`D<n>: closed|gone|may stay|open — <why in one sentence> (<file:line>)`"), "{p}");
    assert!(p.contains("/tmp/review-[SHA] [SHA]"), "the template's own example stays: {p}");
    assert!(out(&o).contains("dispatch \"Final review (whole branch)\""), "{}", out(&o));
}

#[test]
fn every_reviewer_prompt_asks_for_the_checks_under_their_own_heading() {
    // a `#### Checks` heading ends the findings, so a check is never counted as one
    let line = "under its own `#### Checks` heading after the findings, never as bullets inside a Critical, Important or Minor section";
    let w = rulings_world();
    assert_eq!(w.run("review-prompt", "2", &[]).status.code(), Some(0));
    let p = fs::read_to_string(w.ws.join("task-2-reviewer-prompt.md")).unwrap();
    assert!(p.contains(line), "task: {p}");
    let w = World::new();
    w.report("2");
    review(&w, None);
    assert_eq!(w.run("rereview-prompt", "2", &["--fix-base", &w.base]).status.code(), Some(0));
    let p = fs::read_to_string(w.ws.join("task-2-rereview-1-prompt.md")).unwrap();
    assert!(p.contains(line), "re-review: {p}");
    let w = corrections_world();
    fs::write(w.ws.join("progress.md"), "# progress\n").unwrap();
    assert_eq!(w.run("review-prompt", "final", &[]).status.code(), Some(0));
    let p = fs::read_to_string(w.ws.join("task-final-reviewer-prompt.md")).unwrap();
    assert!(p.contains(line), "final: {p}");
}

#[test]
fn rereview_prompt_final_defaults_to_the_final_fix_files() {
    let w = corrections_world();
    fs::write(w.ws.join("final-fix-brief.md"), "fix brief\n").unwrap();
    fs::write(w.ws.join("final-fix-report.md"), "fix report\n").unwrap();
    let f = w.root().join("findings.md");
    fs::write(&f, "- C1 broken\n").unwrap();
    let o = w.run("rereview-prompt", "final", &["--fix-base", &w.base, "--findings", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let p = fs::read_to_string(w.ws.join("task-final-rereview-1-prompt.md")).unwrap();
    let ws = w.ws.to_str().unwrap();
    assert!(p.contains(&format!("{ws}/final-fix-brief.md")) && p.contains(&format!("{ws}/final-fix-report.md")), "{p}");
}

#[test]
fn rereview_prompt_final_reads_the_report_done_final_fix_wrote() {
    let w = corrections_world();
    fs::write(w.ws.join("final-fix-brief.md"), "fix brief\n").unwrap();
    let o = with_stdin(&w, &["done", "final-fix", "--commit", &w.head, "--handback", "-"], "fixed it\n");
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let f = w.root().join("findings.md");
    fs::write(&f, "- C1 broken\n").unwrap();
    for task in ["final", "final-fix"] {
        let o = w.run("rereview-prompt", task, &["--fix-base", &w.base, "--findings", f.to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(0), "{task}: {}{}", out(&o), err(&o));
        let p = fs::read_to_string(w.ws.join("task-final-rereview-1-prompt.md")).unwrap();
        assert!(p.contains(&format!("{}/task-final-fix-report.md", w.ws.display())), "{p}");
    }
}

/// `regesta rereview-prompt …` with `REGESTA_GOPOLA` set to `gopola`.
fn with_gopola(w: &World, gopola: &Path, extra: &[&str]) -> Output {
    let mut a = vec!["rereview-prompt", "final", "--dir", w.ws.to_str().unwrap(), "--templates", FIXTURES];
    a.extend_from_slice(extra);
    Command::new(env!("CARGO_BIN_EXE_regesta"))
        .args(&a)
        .env_remove("REGESTA_PLAN")
        .env("REGESTA_GOPOLA", gopola)
        .env("GIT_CEILING_DIRECTORIES", w.root())
        .current_dir(w.root())
        .output()
        .unwrap()
}

#[test]
fn rereview_prompt_with_no_fix_report_reads_the_fixers_hand_backs_since_the_last_verdict() {
    let w = corrections_world();
    fs::write(w.ws.join("final-fix-brief.md"), "fix brief\n").unwrap();
    w.led(&["review", "final", "--verdict", "fix", "--critical", "0", "--important", "1", "--minor", "0"]);
    w.led(&["agent", "final", "fixer", "afixer0001"]);
    let ev = fs::read_to_string(w.ws.join("progress.jsonl")).unwrap();
    let since = ev.lines().rev().find(|l| l.contains("\"kind\":\"review\"")).and_then(|l| l.split("\"ts\":\"").nth(1)).unwrap()[..20].to_string();
    // a fake gopola that prints its arguments as the hand-back
    let gopola = w.root().join("fake-gopola");
    fs::write(&gopola, "#!/bin/sh\necho \"--- hand-back $*\"\n").unwrap();
    Command::new("chmod").arg("+x").arg(&gopola).status().unwrap();
    let f = w.root().join("findings.md");
    fs::write(&f, "- I1 broken\n").unwrap();
    let o = with_gopola(&w, &gopola, &["--fix-base", &w.base, "--findings", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let report = w.ws.join("task-final-fix-handbacks.md");
    assert_eq!(fs::read_to_string(&report).unwrap(), format!("--- hand-back handback afixer0001 --since {since}\n"));
    let p = fs::read_to_string(w.ws.join("task-final-rereview-1-prompt.md")).unwrap();
    assert!(p.contains(report.to_str().unwrap()), "{p}");

    // a report file written since the verdict wins over the hand-backs
    fs::write(w.ws.join("task-final-fix-report.md"), "fixed it\n").unwrap();
    let o = with_gopola(&w, &gopola, &["--fix-base", &w.base, "--findings", f.to_str().unwrap(), "--round", "2"]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let p = fs::read_to_string(w.ws.join("task-final-rereview-2-prompt.md")).unwrap();
    assert!(p.contains(&format!("{}/task-final-fix-report.md", w.ws.display())), "{p}");

    // no report and no hand-back: the refusal says what it tried
    fs::remove_file(w.ws.join("task-final-fix-report.md")).unwrap();
    let none = w.root().join("none-gopola");
    fs::write(&none, "#!/bin/sh\necho 'gopola: no hand-back' >&2\nexit 1\n").unwrap();
    Command::new("chmod").arg("+x").arg(&none).status().unwrap();
    let o = with_gopola(&w, &none, &["--fix-base", &w.base, "--findings", f.to_str().unwrap(), "--round", "3"]);
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    assert!(err(&o).contains("handback afixer0001 --since") && err(&o).contains("found none: gopola: no hand-back"), "{}", err(&o));
}

#[test]
fn rereview_prompt_never_hands_on_a_report_from_before_the_round() {
    let w = corrections_world();
    fs::write(w.ws.join("final-fix-brief.md"), "fix brief\n").unwrap();
    let f = w.root().join("findings.md");
    fs::write(&f, "- I1 broken\n").unwrap();
    let script = |name: &str, body: &str| {
        let p = w.root().join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        Command::new("chmod").arg("+x").arg(&p).status().unwrap();
        p
    };
    // the last round's report, older than this round's verdict
    let old = w.ws.join("task-final-fix-report.md");
    fs::write(&old, "last round\n").unwrap();
    Command::new("touch").args(["-t", "202601010000"]).arg(&old).status().unwrap();
    // `final`'s wave recorded as `final-fix`, and the implementer when no fixer is recorded
    w.led(&["review", "final-fix", "--verdict", "fix", "--critical", "0", "--important", "1", "--minor", "0"]);
    w.led(&["agent", "final-fix", "implementer", "aimpl00001"]);
    let args = ["--fix-base", w.base.as_str(), "--findings", f.to_str().unwrap()];
    let cases = [
        (script("fails", "echo 'gopola: no hand-back' >&2; exit 1"), "found none: gopola: no hand-back"),
        (script("old", "echo 'the last hand-back only'"), "printed no `--- hand-back` line"),
        (w.root().join("missing-gopola"), "could not run"),
    ];
    for (gopola, why) in &cases {
        let o = with_gopola(&w, gopola, &args);
        assert_eq!(o.status.code(), Some(1), "{why}: {}", out(&o));
        assert!(err(&o).contains("handback aimpl00001 --since") && err(&o).contains(why) && err(&o).contains("--report"), "{}", err(&o));
    }
    let o = with_gopola(&w, &script("ok", "echo \"--- hand-back $*\""), &args);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(fs::read_to_string(w.ws.join("task-final-fix-handbacks.md")).unwrap().contains("handback aimpl00001 --since"));
}

// ---- 0.15.0: a plan across several repos; re-review files named by round ----

fn commit_file(w: &World, repo: &Path, file: &str) -> String {
    fs::write(repo.join(file), "x\n").unwrap();
    git(repo, w.root(), &["add", file]);
    git(repo, w.root(), &["commit", "-q", "-m", file]);
    git(repo, w.root(), &["rev-parse", "--short", "HEAD"])
}

#[test]
fn review_prompt_final_packages_each_dispatched_repo_from_its_first_base_to_its_last_passing_gate() {
    let w = corrections_world();
    w.led(&["gate", "2"]);
    commit_file(&w, &w.repo, "late-code.txt");
    let other = root_repo(&w, "other");
    let ob = git(&other, w.root(), &["rev-parse", "--short", "HEAD"]);
    // Task 3 was dispatched twice: the latest record's base counts
    let o_path = other.to_str().unwrap();
    w.led(&["dispatch", "3", "--model", "m", "--worktree", o_path, "--base", "root"]);
    w.led(&["dispatch", "3", "--model", "m", "--worktree", o_path, "--base", &ob]);
    let oh = commit_file(&w, &other, "task-three.txt");
    w.led(&["gate", "3"]);
    commit_file(&w, &other, "late-other.txt");
    let o = w.run("review-prompt", "final", &[]);
    let text = out(&o);
    assert_eq!(o.status.code(), Some(0), "{text}{}", err(&o));
    let (cb, ch) = (&w.base[..7], &w.head[..7]);
    let diff = fs::read_to_string(w.ws.join(format!("review-task-final-{ch}+{oh}.diff"))).unwrap();
    assert!(diff.starts_with("# Review package: task final, 2 repositories\n"), "{diff}");
    assert!(diff.contains(&format!("# Repository: code ({}) {cb}..{ch}", w.repo.display())), "{diff}");
    assert!(diff.contains(&format!("# Repository: other ({o_path}) {ob}..{oh}")), "{diff}");
    assert!(diff.contains("+++ b/task-three.txt"), "{diff}");
    assert!(!diff.contains("late-code.txt") && !diff.contains("late-other.txt"), "after the last gate: {diff}");
    let p = fs::read_to_string(w.ws.join("task-final-reviewer-prompt.md")).unwrap();
    assert!(p.contains(&format!("**Base:** code {cb}, other {ob}")), "{p}");
    assert!(p.contains(&format!("**Head:** code {ch}, other {oh}")), "{p}");
    assert!(
        p.contains(&format!("2 repositories: code ({}) {cb}..{ch}, other ({o_path}) {ob}..{oh}", w.repo.display())),
        "{p}"
    );
    assert!(
        text.contains(&format!("The code is in {} ({cb}..{ch}) and {o_path} ({ob}..{oh}).", w.repo.display())),
        "{text}"
    );
}

/// Seen 2026-11-04: `review-prompt final --base 0ba48ad` packaged one repository only, and
/// the other's package was written and named by hand. A base names a commit, so it names its repository.
#[test]
fn review_prompt_final_with_a_base_takes_the_other_repos_from_their_records() {
    let w = corrections_world();
    w.led(&["gate", "2"]);
    let other = root_repo(&w, "other");
    let ob = git(&other, w.root(), &["rev-parse", "--short", "HEAD"]);
    let o_path = other.to_str().unwrap();
    w.led(&["dispatch", "3", "--model", "m", "--worktree", o_path, "--base", &ob]);
    let oh = commit_file(&w, &other, "task-three.txt");
    w.led(&["gate", "3"]);
    let first = git(&w.repo, w.root(), &["rev-list", "--max-parents=0", "HEAD"]);
    let o = w.run("review-prompt", "final", &["--base", &first]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let (fb, ch) = (&first[..7], &w.head[..7]);
    let diff = fs::read_to_string(w.ws.join(format!("review-task-final-{ch}+{oh}.diff"))).unwrap();
    assert!(diff.contains(&format!("# Repository: code ({}) {fb}..{ch}", w.repo.display())), "{diff}");
    assert!(diff.contains(&format!("# Repository: other ({o_path}) {ob}..{oh}")), "{diff}");
    assert!(err(&o).contains(&format!("regesta: review-prompt: --base {first} is in {}; the other repositories from their records", w.repo.display())), "{}", err(&o));
}

#[test]
fn review_prompt_final_keeps_two_worktrees_of_one_repo_as_one_repo() {
    let w = corrections_world();
    let wt = w.root().join("code-wt");
    git(&w.repo, w.root(), &["worktree", "add", "-q", "-b", "side", wt.to_str().unwrap()]);
    w.led(&["dispatch", "3", "--model", "m", "--worktree", wt.to_str().unwrap(), "--base", &w.head]);
    let wh = commit_file(&w, &wt, "task-three.txt");
    w.led(&["gate", "3"]);
    let o = w.run("review-prompt", "final", &[]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    assert!(w.ws.join(format!("review-{}..{wh}.diff", &w.base[..7])).is_file(), "{:?}", w.files(&w.ws));
}

#[test]
fn rereview_names_the_round_from_the_fix_base() {
    let w = World::new();
    w.report("2");
    let second = git(&w.repo, w.root(), &["rev-parse", "HEAD~1"]);
    review(&w, Some("FIRST-ROUND finding"));
    w.led(&["fix", "2", "--round", "1", "--addressed", "1", "--open", "0", "--commits", &format!("{}..{}", &w.base[..8], &second[..8])]);
    review(&w, Some("SECOND-ROUND finding"));
    // round 2's fix record comes after its re-review: the fix base is where round 1 ended
    let o = w.run("rereview-prompt", "2", &["--fix-base", &second]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    assert!(out(&o).contains("dispatch \"Re-review Task 2 fix round 2\""), "{}", out(&o));
    let p = fs::read_to_string(w.ws.join("task-2-rereview-2-prompt.md")).unwrap();
    assert!(p.contains("SECOND-ROUND") && !p.contains("FIRST-ROUND"), "{p}");
    // with both rounds recorded, each fix base names its own round
    w.led(&["fix", "2", "--round", "2", "--addressed", "1", "--open", "0", "--commits", &format!("{}..{}", &second[..8], &w.head[..8])]);
    let _ = fs::remove_file(w.ws.join("task-2-rereview-1-prompt.md"));
    let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base, "--head", &second]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    assert!(out(&o).contains("dispatch \"Re-review Task 2 fix round 1\""), "{}", out(&o));
    let p = fs::read_to_string(w.ws.join("task-2-rereview-1-prompt.md")).unwrap();
    assert!(p.contains("FIRST-ROUND") && !p.contains("SECOND-ROUND"), "{p}");
}

// ---- 0.18.0: security-prompt ----

#[test]
fn the_security_brief_quotes_the_threats_and_packages_the_branch() {
    let w = World::new();
    fs::write(w.root().join("docs/plan.md"), format!("{PLAN}\nSpec: `docs/superpowers/specs/demo-design.md`.\n")).unwrap();
    let threats = w.root().join("threats.md");
    fs::write(&threats, "- The SDK key is public.\n- A remote service may never answer.\n").unwrap();
    let o = w.led(&["security-prompt", "--threats", threats.to_str().unwrap(), "--note", "Open item: the preview frame."]);
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    let brief = fs::read_to_string(w.ws.join("security-review-brief.md")).unwrap();
    let b7 = &w.base[..7];
    assert!(brief.starts_with("# Security review: Demo plan, the branch's own diff\n"), "{brief}");
    assert!(brief.contains("- The SDK key is public.\n- A remote service may never answer."), "{brief}");
    assert!(brief.contains(&format!("`git diff {b7}..")) && brief.contains("2 commit(s), 2 file(s)"), "{brief}");
    assert!(brief.contains("`docs/superpowers/specs/demo-design.md`") && brief.contains("- Open item: the preview frame."), "{brief}");
    assert!(brief.contains("(`C1`, `H1`, `M1`, `L1`)") && brief.contains(&format!("{}/security-review.md", w.ws.display())), "{brief}");
    let diff = fs::read_to_string(w.ws.join("security-review.diff")).unwrap();
    assert!(diff.contains("third") && diff.contains("+c") && !diff.contains("+a\n"), "{diff}");
    assert!(out.contains("dispatch \"Security review\""), "{out}");
    // the next step names the agent record that 0.23.0 requires a model for
    assert!(
        out.contains(&format!("then: regesta agent security security <id> --model <m>; on its hand-back: regesta findings final --review <final review> --review {}/security-review.md\n", w.ws.display())),
        "{out}"
    );
    // a second call is round 2, in its own files; the first round's are not written over
    let o = regesta(w.root(), w.root(), &["security-prompt", "--threats", threats.to_str().unwrap(), "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let out2 = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(out2.contains("dispatch \"Security review, round 2\""), "{out2}");
    assert_eq!(fs::read_to_string(w.ws.join("security-review-brief.md")).unwrap(), brief);
    let b2 = fs::read_to_string(w.ws.join("security-review-r2-brief.md")).unwrap();
    assert!(b2.contains(&format!("{}/security-review-r2.md", w.ws.display())) && w.ws.join("security-review-r2.diff").is_file(), "{b2}");
}

#[test]
fn a_task_security_brief_takes_the_tasks_own_range() {
    let w = World::new();
    let threats = w.root().join("threats.md");
    fs::write(&threats, "- The SDK key is public.\n").unwrap();
    // task 3 came after task 2: dispatched at task 2's head, its own commit gated
    fs::write(w.repo.join("d.txt"), "d\n").unwrap();
    git(&w.repo, w.root(), &["add", "d.txt"]);
    git(&w.repo, w.root(), &["commit", "-q", "-m", "fourth"]);
    let h3 = git(&w.repo, w.root(), &["rev-parse", "HEAD"]);
    w.led(&["dispatch", "3", "--model", "sonnet", "--worktree", w.repo.to_str().unwrap(), "--base", &w.head]);
    w.led(&["gate", "3"]);
    let o = w.led(&["security-prompt", "--threats", threats.to_str().unwrap(), "--task", "3"]);
    let brief = fs::read_to_string(w.ws.join("security-review-task3-brief.md")).unwrap();
    assert!(brief.contains(&format!("`git diff {}..{}`, 1 commit(s), 1 file(s)", &w.head[..7], &h3[..7])), "{brief}");
    assert!(brief.contains(&format!("{}/security-review-task3.md", w.ws.display())), "{brief}");
    assert!(out(&o).contains("dispatch \"Security review of Task 3\""), "{}", out(&o));
    // 0.24.0: the agent record names the task (0.23.0 printed the literal `security`)
    // 0.25.2: and its findings step is the task's own, not the branch's `findings final`
    let then = format!("then: regesta agent 3 security <id> --model <m>; on its hand-back: regesta findings 3 --review <task 3 review> --review {}/security-review-task3.md\n", w.ws.display());
    assert!(out(&o).contains(&then), "{}", out(&o));
    let diff = fs::read_to_string(w.ws.join("security-review-task3.diff")).unwrap();
    assert!(diff.contains("+d") && !diff.contains("+c"), "{diff}");
    assert!(!w.ws.join("security-review-brief.md").exists() && !w.ws.join("security-review.diff").exists());
}

// ---- 0.20.0: re-review rounds with no fix record, fresh fix prompts, rounds ----

#[test]
fn with_no_fix_record_the_round_follows_the_last_stored_re_review_and_a_prompt_is_never_replaced() {
    let w = World::new();
    w.report("2");
    fs::write(w.ws.join("task-2-rereview-1.md"), "- **I1.** ADDRESSED.\n").unwrap();
    let findings = w.root().join("f.md");
    fs::write(&findings, "- **M1: a minor.**\n").unwrap();
    let f = findings.to_str().unwrap();
    let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base, "--findings", f]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    assert!(out(&o).contains("dispatch \"Re-review Task 2 fix round 2\""), "{}", out(&o));
    fs::write(&findings, "- **M1: another minor.**\n").unwrap();
    let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base, "--findings", f, "--round", "2"]);
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    assert!(err(&o).contains("exists and differs"), "{}", err(&o));
    assert!(fs::read_to_string(w.ws.join("task-2-rereview-2-prompt.md")).unwrap().contains("a minor."));
}

#[test]
fn a_fresh_fix_prompt_names_the_worktree_the_brief_and_the_tasks_commits() {
    let w = World::new();
    w.report("2");
    w.led(&["done", "2", "--commit", &w.head[..8]]);
    let findings = w.root().join("f.md");
    fs::write(&findings, "- **I1: fix it.**\n").unwrap();
    let o = w.led(&["fix-prompt", "2", "--fresh", "--findings", findings.to_str().unwrap()]);
    assert!(out(&o).contains("dispatch \"Fix round 1 for Task 2\""), "{}", out(&o));
    let p = fs::read_to_string(w.ws.join("task-2-fix-1.md")).unwrap();
    assert!(p.contains("You are a fresh implementer") && p.contains(&format!("The worktree is {} (branch `main`)", w.repo.display())), "{p}");
    assert!(p.contains(&format!("`git log --oneline {}..{}`", w.base, &w.head[..8])) && p.contains("task-2-report.md"), "{p}");
    assert!(!p.contains("Same worktree as before"), "{p}");
    // no brief file: the plan's own path names the brief, so a fresh agent can find it
    assert!(p.contains(&format!("its brief (the Task 2 section of {})", w.root().join("docs/plan.md").display())), "{p}");
    // the same round with another findings file is not written over
    let other = w.root().join("g.md");
    fs::write(&other, "- **I2: other.**\n").unwrap();
    let o = regesta(w.root(), w.root(), &["fix-prompt", "2", "--fresh", "--round", "1", "--findings", other.to_str().unwrap(), "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
}

#[test]
fn rounds_writes_a_workflow_from_the_tasks_records() {
    let w = World::new();
    w.report("2");
    fs::write(w.ws.join("task-2-review.md"), "#### Critical\nNone.\n#### Important\n- **I1.**\n#### Minor\nNone.\n").unwrap();
    let o = regesta(w.root(), w.root(), &["rounds", "2", "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "no gate yet: {}", err(&o));
    assert!(err(&o).contains("no passing gate for task 2"), "{}", err(&o));
    w.led(&["gate", "2"]);
    let o = w.led(&["rounds", "2", "--max", "2", "--note", "Leave the server on :8090 running."]);
    let file = w.ws.join("task-2-rounds-1.js");
    assert!(out(&o).contains(&format!("run: Workflow {{\"scriptPath\": \"{}\"}}", file.display())), "{}", out(&o));
    let js = fs::read_to_string(&file).unwrap();
    assert!(js.starts_with("export const meta = {\n  name: \"regesta-rounds-task-2\",\n"), "{js}");
    assert!(js.contains("const LAST = 2\n") && js.contains("let round = 1\n") && js.contains(&format!("let base = \"{}\"\n", &w.head[..7])), "{js}");
    assert!(js.contains(&format!("let findings = \"{}/task-2-review.md\"\n", w.ws.display())), "{js}");
    assert!(js.contains("const IMPLEMENTER = \"sonnet\"\n") && js.contains("const REVIEWER = \"opus\"\n"), "{js}");
    assert!(js.contains(r#"const NOTES = " --note 'Leave the server on :8090 running.'""#), "{js}");
    // 0.25.2: the seat reads rereview-prompt's output, whose `then:` line is the controller's step
    // 0.25.3: and whose `dispatch` line has no colon after the word
    assert!(js.contains(r"Ignore its \`dispatch\` and \`then:\` lines: they are the controller's"), "{js}");
    // after a stored re-review, the next script starts at the next round from that file
    fs::write(w.ws.join("task-2-rereview-1.md"), "- **I1.** NOT ADDRESSED.\n").unwrap();
    w.led(&["rounds", "2"]);
    let js = fs::read_to_string(w.ws.join("task-2-rounds-2.js")).unwrap();
    assert!(js.contains("let round = 2\n") && js.contains("const LAST = 4\n") && js.contains("task-2-rereview-1.md\"\n"), "{js}");
    // --base and --report are the final wave's
    let o = regesta(w.root(), w.root(), &["rounds", "2", "--report", findings_of(&w).to_str().unwrap(), "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(err(&o).contains("--report is for the final fix wave"), "{}", err(&o));
}

fn findings_of(w: &World) -> PathBuf {
    let f = w.ws.join("task-final-findings-r1.md");
    fs::write(&f, "#### Important\n- **I1: fix it.**\n").unwrap();
    f
}

/// A commit in the world's repo; its full sha.
fn commit(w: &World, name: &str) -> String {
    fs::write(w.repo.join(name), "x\n").unwrap();
    git(&w.repo, w.root(), &["add", name]);
    git(&w.repo, w.root(), &["commit", "-q", "-m", name]);
    git(&w.repo, w.root(), &["rev-parse", "HEAD"])
}

/// Seen 2026-12-03 (a product plan's final wave): `rounds final` refused, and five rounds ran by hand, each with
/// fix-prompt final, gate final --base --head --repo, rereview-prompt final and fix final.
#[test]
fn rounds_final_writes_the_final_waves_workflow_from_the_records() {
    let w = World::new();
    findings_of(&w);
    let o = regesta(w.root(), w.root(), &["rounds", "final", "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "no gate yet: {}", err(&o));
    assert!(err(&o).contains(&format!("no passing gate of the plan's tasks in {}", w.repo.display())), "{}", err(&o));
    w.led(&["gate", "2"]);
    let o = w.led(&["rounds", "final", "--max", "2", "--note", "Keep the server's port."]);
    let file = w.ws.join("task-final-rounds-1.js");
    assert!(out(&o).contains(&format!("run: Workflow {{\"scriptPath\": \"{}\"}}", file.display())), "{}", out(&o));
    assert!(!out(&o).contains("leaves out") && !fs::read_to_string(&file).unwrap().contains("leaves out"), "one repository leaves none out");
    let js = fs::read_to_string(&file).unwrap();
    assert!(js.starts_with("export const meta = {\n  name: \"regesta-rounds-final\",\n"), "{js}");
    // round 1 starts where the final review saw the branch: the tasks' last passing gate
    // the base is the full sha: the script puts it into command lines that its agents run
    assert!(js.contains("let round = 1\n") && js.contains("const LAST = 2\n") && js.contains(&format!("let base = \"{}\"\n", w.head)), "{js}");
    assert!(js.contains(&format!("const REPO = \"{}\"\n", w.repo.display())) && js.contains("let head = \"\"\n") && js.contains("let report = \"\"\n"), "{js}");
    assert!(js.contains(&format!("let findings = \"{}/task-final-findings-r1.md\"\n", w.ws.display())), "{js}");
    assert!(js.contains("const IMPLEMENTER = \"sonnet\"\n") && js.contains("const REVIEWER = \"opus\"\n"), "{js}");
    assert!(js.contains(r#"const NOTES = " --note 'Keep the server'\\''s port.'""#), "{js}");
    // the three verbs the hand rounds ran, and the record of the round
    assert!(js.contains(r"regesta fix-prompt final --round ${round} --base ${base} --findings ${sh(findings)} --dir ${sh(DIR)}${NOTES}"), "{js}");
    assert!(js.contains(r"regesta gate final --base ${base} --head <your last sha> --repo ${sh(REPO)} --dir ${sh(DIR)} --max-fails 3"), "{js}");
    assert!(js.contains(r"regesta rereview-prompt final --fix-base ${base} --head ${head} --round ${round} --findings ${sh(findings)}${extra} --dir ${sh(DIR)}${NOTES}"), "{js}");
    assert!(js.contains(r"regesta review final --handback ${sh(file)} --round ${round} --commits ${base}..${head} --dir ${sh(DIR)}"), "{js}");
    // a gate that fails on a file that no finding names is the fixer's to repair
    assert!(js.contains("also in a file that no finding names"), "{js}");
    // a fixer that needs a ruling stops the wave, and the rerun's ruling reaches the round's fixer and its re-reviewer
    assert!(js.contains("return stop('the fixer needs a ruling'") && js.contains("args && typeof args.ruling === 'string'"), "{js}");
    assert!(js.contains("The controller ruled on the last stop of this round, and the ruling is binding: ${ruling}"), "{js}");
    assert!(js.contains("--note ${sh('The controller ruled during this round, and the fixer had the ruling: ' + ruling)}"), "{js}");
    // a recorded round moves the next script to its head, with its re-review as the findings
    let x = commit(&w, "x.txt");
    fs::write(w.ws.join("task-final-rereview-1.md"), "- **I1.** NOT ADDRESSED.\n").unwrap();
    w.led(&["fix", "final", "--round", "1", "--addressed", "0", "--open", "1", "--commits", &format!("{}..{}", &w.head[..7], &x[..8])]);
    w.led(&["rounds", "final"]);
    let js = fs::read_to_string(w.ws.join("task-final-rounds-2.js")).unwrap();
    assert!(js.contains("let round = 2\n") && js.contains(&format!("let base = \"{x}\"\n")) && js.contains("task-final-rereview-1.md\"\n"), "{js}");
    // a stored re-review whose round has no fix record stops it: the base would be a round behind
    fs::write(w.ws.join("task-final-rereview-2.md"), "- **I1.** ADDRESSED.\n").unwrap();
    let o = regesta(w.root(), w.root(), &["rounds", "final", "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("round 3 needs round 2's fix record"), "{}", err(&o));
    assert!(!w.ws.join("task-final-rounds-3.js").exists());
}

/// Seen 2026-12-03: round 3 of a final wave was made by the controller, which gated it and passed its own report.
#[test]
fn rounds_final_with_a_report_starts_at_the_controllers_re_review_and_keeps_the_report_in_the_ledger() {
    let w = World::new();
    findings_of(&w);
    w.led(&["gate", "2"]);
    let made = w.root().join("target-report.md");
    fs::write(&made, "The controller fixed I1.\n").unwrap();
    let args = ["rounds", "final", "--report", made.to_str().unwrap(), "--dir", w.ws.to_str().unwrap()];
    // a passing final gate at the round's own base is not the controller's round
    w.led(&["gate", "final", "--base", &w.base, "--repo", w.repo.to_str().unwrap()]);
    let x = commit(&w, "x.txt");
    let o = regesta(w.root(), w.root(), &args);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("is not past the round's base") && err(&o).contains("gate the controller's round first"), "{}", err(&o));
    assert!(!w.ws.join("task-final-rounds-1.js").exists());
    w.led(&["gate", "final", "--base", &w.head, "--repo", w.repo.to_str().unwrap()]);
    let o = regesta(w.root(), w.root(), &args);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let kept = w.ws.join("task-final-fix-1-report.md");
    assert_eq!(fs::read_to_string(&kept).unwrap(), "The controller fixed I1.\n");
    assert!(out(&o).contains("the script starts at its re-review"), "{}", out(&o));
    let js = fs::read_to_string(w.ws.join("task-final-rounds-1.js")).unwrap();
    assert!(js.contains(&format!("let head = \"{x}\"\n")) && js.contains(&format!("let report = \"{}\"\n", kept.display())), "{js}");
    // a different report for the same round is not written over the kept one
    fs::write(&made, "Another text.\n").unwrap();
    let o = regesta(w.root(), w.root(), &args);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert_eq!(fs::read_to_string(&kept).unwrap(), "The controller fixed I1.\n");
}

/// Review of 0.29.0, I1 and r1 N1: the script passes `--repo` and `--base`, so it fixes and gates one repository,
/// the last dispatch's. A plan with a task in another repository (a lumen plan's fake server, seen 2026-12-03)
/// still runs, and the repository that the wave leaves out is named on stdout and in the script's description.
#[test]
fn rounds_final_over_two_repositories_runs_in_the_last_dispatchs_and_names_the_other() {
    let w = World::new();
    findings_of(&w);
    let other = root_repo(&w, "other");
    let ob = git(&other, w.root(), &["rev-parse", "--short", "HEAD"]);
    w.led(&["dispatch", "3", "--model", "m", "--worktree", other.to_str().unwrap(), "--base", &ob]);
    commit_file(&w, &other, "task-three.txt");
    w.led(&["gate", "3"]);
    // the last dispatch is in the code repository again
    w.led(&["dispatch", "2", "--model", "m", "--worktree", w.repo.to_str().unwrap(), "--base", &w.base]);
    w.led(&["gate", "2"]);
    let o = regesta(w.root(), w.root(), &["rounds", "final", "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let left = format!("leaves out the plan's other repositories: {:?}", other.to_str().unwrap());
    assert!(out(&o).contains(&left), "{}", out(&o));
    let js = fs::read_to_string(w.ws.join("task-final-rounds-1.js")).unwrap();
    assert!(js.contains(&format!("const REPO = \"{}\"\n", w.repo.display())) && js.contains(&format!("let base = \"{}\"\n", w.head)), "{js}");
    let desc = format!("It leaves out the plan's other repositories: \\\"{}\\\"", other.display());
    assert!(js.contains(&desc), "{desc} in {js}");
}

/// Review of 0.29.0, I2: a base reaches command lines that the script's agents run, so each source of it is
/// resolved to a commit of the wave's repository, and a text that is not one is refused.
#[test]
fn rounds_final_refuses_a_base_that_is_not_a_commit_from_the_flag_and_from_the_record() {
    let w = World::new();
    findings_of(&w);
    w.led(&["gate", "2"]);
    let script = w.ws.join("task-final-rounds-1.js");
    for bad in ["HEAD;touch${IFS}/tmp/x", "--output=/tmp/x", "no-such-branch"] {
        let o = regesta(w.root(), w.root(), &["rounds", "final", "--base", bad, "--dir", w.ws.to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(1), "{bad}: {}", err(&o));
        assert!(err(&o).contains("is not a commit of") && err(&o).contains(&format!("{bad:?}")), "{bad}: {}", err(&o));
        assert!(!script.exists(), "{bad}");
    }
    // a good base is written as the full sha
    w.led(&["rounds", "final", "--base", &w.base[..7]]);
    assert!(fs::read_to_string(&script).unwrap().contains(&format!("let base = \"{}\"\n", w.base)));
    // the next round's base is the head of the recorded fix: ledger text is no more trusted than a flag
    w.led(&["fix", "final", "--round", "1", "--addressed", "0", "--open", "1", "--commits", &format!("{}..{};true", &w.base[..7], &w.head[..7])]);
    let o = regesta(w.root(), w.root(), &["rounds", "final", "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains(&format!("final fix round 1's head \"{};true\" is not a commit", &w.head[..7])), "{}", err(&o));
    assert!(!w.ws.join("task-final-rounds-2.js").exists());
}

#[test]
fn the_security_brief_needs_a_threat_model() {
    let w = World::new();
    let o = regesta(w.root(), w.root(), &["security-prompt", "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("--threats <file>"), "{}", err(&o));
    assert!(!w.ws.join("security-review-brief.md").exists());
}

// ---- 0.21.0: a reviewer's inputs are frozen ----

/// `shasum -a 256 -c SHA256SUMS`, run inside the frozen folder.
fn shasum_check(dir: &Path) -> Output {
    Command::new("shasum").args(["-a", "256", "-c", "SHA256SUMS"]).current_dir(dir).output().unwrap()
}

fn inputs_json(dir: &Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(dir.join("inputs.json")).unwrap()).unwrap()
}

/// Seen 2026-11-10: a task's report file gained a fix-round section
/// after its review was written, so what the reviewer read could not be proven.
#[test]
fn review_prompt_freezes_every_input_and_the_prompt() {
    let w = rulings_world();
    let o = w.run("review-prompt", "2", &[]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let dir = w.ws.join("task-2-reviewer-prompt-inputs");
    assert!(out(&o).contains(&format!("froze: {} (5 files)\n", dir.display())), "{}", out(&o));
    let diff = format!("review-{}..{}.diff", &w.base[..7], &w.head[..7]);
    let copied = [diff.as_str(), "task-2-brief.md", "task-2-constraints.md", "task-2-report.md", "task-2-reviewer-prompt.md"];
    let mut want: Vec<String> = copied.iter().map(|s| s.to_string()).collect();
    want.extend(["SHA256SUMS".to_string(), "inputs.json".to_string()]);
    want.sort();
    assert_eq!(w.files(&dir), want);
    for n in copied {
        assert_eq!(fs::read(dir.join(n)).unwrap(), fs::read(w.ws.join(n)).unwrap(), "{n}");
    }
    let c = shasum_check(&dir);
    assert!(c.status.success(), "{}{}", out(&c), err(&c));
    assert_eq!(out(&c).matches(": OK\n").count(), 5, "{}", out(&c));

    let j = inputs_json(&dir);
    assert_eq!(j["verb"], "review-prompt");
    assert_eq!(j["task"], "2");
    assert!(j["round"].is_null(), "{j}");
    assert_eq!(j["ledger"], env!("CARGO_PKG_VERSION"));
    assert!(j["time"].as_str().unwrap().ends_with('Z'), "{j}");
    assert_eq!(j["prompt"], "task-2-reviewer-prompt.md");
    let repo = &j["repos"][0];
    assert_eq!((repo["path"].as_str().unwrap(), repo["base"].as_str().unwrap(), repo["head"].as_str().unwrap()), (w.repo.to_str().unwrap(), w.base.as_str(), w.head.as_str()));
    let files = j["files"].as_array().unwrap();
    assert_eq!(files.len(), 5, "{j}");
    let sums = fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
    for f in files {
        let name = f["name"].as_str().unwrap();
        assert_eq!(f["path"].as_str().unwrap(), w.ws.join(name).to_str().unwrap());
        assert!(sums.contains(&format!("{}  {name}\n", f["sha256"].as_str().unwrap())), "{sums}");
    }
}

#[test]
fn a_second_run_keeps_the_frozen_folder_and_a_changed_input_gets_the_next_one() {
    let w = rulings_world();
    let dir = w.ws.join("task-2-reviewer-prompt-inputs");
    let dir2 = w.ws.join("task-2-reviewer-prompt-inputs-2");
    assert_eq!(w.run("review-prompt", "2", &[]).status.code(), Some(0));
    let o = w.run("review-prompt", "2", &[]);
    assert!(out(&o).contains(&format!("kept {}", dir.display())), "{}", out(&o));
    assert!(!out(&o).contains("froze:") && !dir2.exists(), "{}", out(&o));
    // the report gains a section after the review: the first folder keeps what the reviewer read
    fs::write(w.ws.join("task-2-report.md"), "I built it.\n\n## Fix round 1\n\nFixed.\n").unwrap();
    let o = w.run("review-prompt", "2", &[]);
    assert!(out(&o).contains(&format!("froze: {} (5 files)", dir2.display())), "{}", out(&o));
    assert_eq!(fs::read_to_string(dir.join("task-2-report.md")).unwrap(), "I built it.\n");
    assert!(shasum_check(&dir).status.success() && shasum_check(&dir2).status.success());
    let o = w.run("review-prompt", "2", &[]);
    assert!(out(&o).contains(&format!("kept {}", dir2.display())), "{}", out(&o));
    assert!(!w.ws.join("task-2-reviewer-prompt-inputs-3").exists());
}

#[test]
fn two_inputs_with_one_name_get_two_names_in_the_folder() {
    let w = rulings_world();
    for d in ["a", "b"] {
        fs::create_dir(w.root().join(d)).unwrap();
        fs::write(w.root().join(d).join("brief.md"), format!("### Task 2: from {d}\n")).unwrap();
    }
    let (a, b) = (w.root().join("a/brief.md"), w.root().join("b/brief.md"));
    let o = w.run("review-prompt", "2", &["--brief", a.to_str().unwrap(), "--brief", b.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let dir = w.ws.join("task-2-reviewer-prompt-inputs");
    let j = inputs_json(&dir);
    let named = |p: &Path| j["files"].as_array().unwrap().iter().find(|f| f["path"] == p.to_str().unwrap()).map(|f| f["name"].as_str().unwrap().to_string()).unwrap();
    let (na, nb) = (named(&a), named(&b));
    assert_ne!(na, nb);
    assert_eq!(fs::read_to_string(dir.join(&na)).unwrap(), "### Task 2: from a\n");
    assert_eq!(fs::read_to_string(dir.join(&nb)).unwrap(), "### Task 2: from b\n");
    assert!(shasum_check(&dir).status.success());
}

#[test]
fn rereview_prompt_freezes_its_findings_and_names_the_round() {
    let w = World::new();
    w.report("2");
    let findings = w.root().join("f.md");
    fs::write(&findings, "- **I1: fix it.**\n").unwrap();
    let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base, "--findings", findings.to_str().unwrap(), "--round", "1"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let dir = w.ws.join("task-2-rereview-1-prompt-inputs");
    assert!(out(&o).contains(&format!("froze: {} (5 files)", dir.display())), "{}", out(&o));
    let j = inputs_json(&dir);
    assert_eq!((j["verb"].as_str(), j["round"].as_u64(), j["prompt"].as_str()), (Some("rereview-prompt"), Some(1), Some("task-2-rereview-1-prompt.md")));
    assert!(j["files"].as_array().unwrap().iter().any(|f| f["path"] == findings.to_str().unwrap()), "{j}");
    assert!(shasum_check(&dir).status.success());
}

// ---- 0.21.0: the Agent prompt's standing lines ----

const LINES: &str = "# Dispatch lines\n\nNot a section.\n\n## all\n\n- Scratch: {scratch}/task-{task}.\n- The plan: {plan}.\n\n## implementer\n\n- Commit with an exact git add.\n\n## reviewer\n\n- Read-only: change no file.\n";

fn agent_world() -> World {
    let w = rulings_world();
    fs::write(w.ws.join("dispatch-lines.md"), LINES).unwrap();
    fs::write(w.ws.join("gate.json"), r#"{"scratch": "/scratch/toy", "checks": []}"#).unwrap();
    w
}

/// The block after the verb's usual output: the sentence, the `all` section, the role's section.
fn block(sentence: &str, plan: &Path, role_line: &str) -> String {
    format!(
        "--- agent prompt ---\n{sentence}\n\n- Scratch: /scratch/toy/task-2.\n- The plan: {}.\n\n{role_line}\n--- end ---\n",
        plan.display()
    )
}

/// Done when (2026-11-10): a dispatch and a review on a toy plan need no hand-typed rule line.
#[test]
fn agent_text_gives_a_dispatch_and_a_review_their_whole_agent_prompt() {
    let w = agent_world();
    let plan = w.root().join("docs/plan.md");
    let ws = w.ws.display().to_string();
    let o = w.run("dispatch-prompt", "2", &["--agent-text"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let text = out(&o);
    assert!(text.contains(&format!("dispatch \"Implement Task 2: Second\" (model sonnet): Read {ws}/task-2-dispatch.md and follow it.\n--- agent prompt ---")), "{text}");
    assert!(text.ends_with(&block(&format!("Read {ws}/task-2-dispatch.md and follow it."), &plan, "- Commit with an exact git add.")), "{text}");
    let o = w.run("review-prompt", "2", &["--agent-text"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let sentence = format!("Read {ws}/task-2-reviewer-prompt.md and follow it. The code is in {} ({}..{}).", w.repo.display(), &w.base[..7], &w.head[..7]);
    assert!(out(&o).ends_with(&block(&sentence, &plan, "- Read-only: change no file.")), "{}", out(&o));
}

#[test]
fn agent_text_works_on_every_prompt_verb_with_its_roles_section() {
    let w = agent_world();
    w.led(&["done", "2", "--commit", &w.head[..8]]);
    let findings = w.root().join("f.md");
    fs::write(&findings, "- **I1: fix it.**\n").unwrap();
    let threats = w.root().join("threats.md");
    fs::write(&threats, "Anyone can call the API.\n").unwrap();
    let (f, t, d) = (findings.to_str().unwrap(), threats.to_str().unwrap(), w.ws.to_str().unwrap());
    for (args, role) in [
        (vec!["fix-prompt", "2", "--findings", f], "- Commit with an exact git add."),
        (vec!["rereview-prompt", "2", "--fix-base", w.base.as_str(), "--findings", f, "--templates", FIXTURES], "- Read-only: change no file."),
        (vec!["security-prompt", "--threats", t, "--task", "2"], "- Read-only: change no file."),
    ] {
        let mut a = args.clone();
        a.extend(["--agent-text", "--dir", d]);
        let o = regesta(w.root(), w.root(), &a);
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", err(&o));
        let text = out(&o);
        assert!(text.contains("--- agent prompt ---\nRead ") && text.ends_with(&format!("{role}\n--- end ---\n")), "{args:?}: {text}");
        assert!(text.contains("\n\n- Scratch: /scratch/toy/task-2.\n"), "{args:?}: {text}");
    }
}

#[test]
fn agent_text_without_dispatch_lines_exits_1_naming_the_path_and_writes_nothing() {
    let w = rulings_world();
    refuses(&w, "review-prompt", &["--agent-text"], 1, &format!("{}/dispatch-lines.md", w.ws.display()));
}

#[test]
fn agent_text_refuses_an_unknown_placeholder_and_a_missing_section() {
    let w = agent_world();
    fs::write(w.ws.join("dispatch-lines.md"), LINES.replace("- Read-only", "- In {worktree}, read-only")).unwrap();
    refuses(&w, "review-prompt", &["--agent-text"], 1, "{worktree}");
    fs::write(w.ws.join("dispatch-lines.md"), LINES.replace("## reviewer", "## reviewers")).unwrap();
    refuses(&w, "review-prompt", &["--agent-text"], 1, "## reviewer");
}

// ---- 0.21.0, fix round 1 (the review's findings I2, M1, M2) ----

/// I2: a whole-branch review names the spec (the plan's `**Spec:**` line) and the plan, with `--brief` too.
#[test]
fn review_prompt_final_freezes_the_plan_and_the_spec() {
    let w = World::new();
    w.report("2");
    let plan = w.root().join("docs/plan.md");
    fs::write(&plan, PLAN.replace("Intro text.", "Intro text.\n\n**Spec:** `docs/specs/demo.md`")).unwrap();
    fs::create_dir(w.root().join("docs/specs")).unwrap();
    fs::write(w.root().join("docs/specs/demo.md"), "# Spec\n").unwrap();
    let brief = w.root().join("final-brief.md");
    fs::write(&brief, "brief\n").unwrap();
    for extra in [vec![], vec!["--brief", brief.to_str().unwrap()]] {
        let dest = w.root().join(format!("out-{}", extra.len()));
        let mut a = extra.clone();
        a.extend(["--out", dest.to_str().unwrap()]);
        let o = w.run("review-prompt", "final", &a);
        assert_eq!(o.status.code(), Some(0), "{extra:?}: {}", err(&o));
        let dir = dest.join("task-final-reviewer-prompt-inputs");
        let j = inputs_json(&dir);
        let paths: Vec<&str> = j["files"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap()).collect();
        assert!(paths.contains(&plan.to_str().unwrap()), "{extra:?}: {paths:?}");
        assert!(paths.contains(&w.root().join("docs/specs/demo.md").to_str().unwrap()), "{extra:?}: {paths:?}");
        assert!(shasum_check(&dir).status.success());
    }
}

/// The re-review of round 1 (I2 remainder): every file the `**Spec:**` paragraph names is frozen, not only a
/// `specs/` path. The shapes: a plain path, a rulings file in `docs/decisions.md`, and a specs path with
/// `docs/decisions.md` on a continuation line.
#[test]
fn review_prompt_final_freezes_every_file_the_spec_paragraph_names() {
    let w = World::new();
    w.report("2");
    fs::create_dir_all(w.root().join("docs/superpowers/specs")).unwrap();
    for f in ["docs/spec.md", "docs/decisions.md", "docs/superpowers/specs/x-design.md"] {
        fs::write(w.root().join(f), format!("{f}\n")).unwrap();
    }
    let plan = w.root().join("docs/plan.md");
    for (k, line, want) in [
        (1, "**Spec:** docs/spec.md", vec!["docs/spec.md"]),
        (4, "**Spec:** the design in docs/spec.md.", vec!["docs/spec.md"]),
        // the re-review of round 2: a line or an anchor after the path (`path:12`, `path:3-9`, `path#heading`)
        (5, "**Spec:** it rests on docs/spec.md:12 and docs/decisions.md:3-9.", vec!["docs/spec.md", "docs/decisions.md"]),
        (6, "**Spec:** `docs/superpowers/specs/x-design.md#the-seam`", vec!["docs/superpowers/specs/x-design.md"]),
        (2, "**Spec:** rulings 91-99 in `docs/decisions.md`; the mockups", vec!["docs/decisions.md"]),
        (3, "**Spec:** `docs/superpowers/specs/x-design.md` (section 3)\nand rulings 61-73 in `docs/decisions.md`.", vec!["docs/superpowers/specs/x-design.md", "docs/decisions.md"]),
    ] {
        fs::write(&plan, PLAN.replace("Intro text.", &format!("Intro text.\n\n{line}"))).unwrap();
        let dest = w.root().join(format!("spec-{k}"));
        let o = w.run("review-prompt", "final", &["--out", dest.to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
        let j = inputs_json(&dest.join("task-final-reviewer-prompt-inputs"));
        let paths: Vec<&str> = j["files"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap()).collect();
        for f in want {
            assert!(paths.contains(&w.root().join(f).to_str().unwrap()), "{k}: {f} not in {paths:?}");
        }
    }
}

/// M1: a brace token that is not exactly a supported placeholder is refused; a fenced code example is not scanned.
#[test]
fn agent_text_refuses_any_other_brace_token_outside_a_fence() {
    let w = agent_world();
    fs::write(w.ws.join("dispatch-lines.md"), LINES.replace("- Read-only", "- In {Task} and { task } and {TASK}, read-only")).unwrap();
    refuses(&w, "review-prompt", &["--agent-text"], 1, "{Task} { task } {TASK}");
    let fenced = LINES.replace("- Read-only: change no file.", "- Read-only.\n\n```sh\njq '{task: .task}' f.json\n```");
    fs::write(w.ws.join("dispatch-lines.md"), fenced).unwrap();
    let o = w.run("review-prompt", "2", &["--agent-text"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(out(&o).ends_with("- Read-only.\n\n```sh\njq '{task: .task}' f.json\n```\n--- end ---\n"), "{}", out(&o));
}

/// M2: a review from the root names its base `root`, ledger's word for git's empty tree, which `rev-parse` and
/// `git log <base>..<head>` refuse as a hash.
#[test]
fn a_review_from_the_root_freezes_its_base_as_root() {
    let w = rulings_world();
    let o = w.run("review-prompt", "2", &["--base", "root"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let j = inputs_json(&w.ws.join("task-2-reviewer-prompt-inputs"));
    assert_eq!(j["repos"][0]["base"], "root", "{j}");
    assert_eq!(j["repos"][0]["head"], w.head.as_str(), "{j}");
}

// ---- 0.24.0: the review verbs remind the controller to record the seat's agent id and model ----

/// Three review seats went unrecorded in real plans: only `security-prompt` named the step.
#[test]
fn review_prompt_and_rereview_prompt_end_their_output_with_the_agent_record_to_make() {
    let w = World::new();
    w.report("2");
    let o = w.run("review-prompt", "2", &[]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(out(&o).ends_with("then: regesta agent 2 reviewer <id> --model <m>\n"), "{}", out(&o));
    assert!(out(&o).lines().rev().nth(1).unwrap().starts_with("dispatch \"Review Task 2 (spec + quality)\""), "{}", out(&o));
    let f = w.root().join("f.md");
    fs::write(&f, "- **I1: fix it.**\n").unwrap();
    let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base, "--findings", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(out(&o).ends_with("then: regesta agent 2 rereviewer <id> --model <m>\n"), "{}", out(&o));
}

/// Review of 0.24.0, I3 (probed): round 1's prompt went to `--out`, the workspace held no trace of it, and round 2's
/// prompt (no `--round`) was filed as round 1 in the workspace, with round 2's range in round 1's frozen folder.
#[test]
fn a_re_review_prompt_written_to_out_leaves_a_pointer_that_names_the_next_round() {
    let w = World::new();
    w.report("2");
    let f = w.root().join("f.md");
    let dest = w.root().join("elsewhere");
    let second = git(&w.repo, w.root(), &["rev-parse", "HEAD~1"]);
    fs::write(&f, "- **I1: one.**\n").unwrap();
    let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base, "--head", &second, "--findings", f.to_str().unwrap(), "--out", dest.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(out(&o).contains("fix round 1"), "{}", out(&o));
    // the pointer holds the path of the prompt, then the range it covers
    assert_eq!(fs::read_to_string(w.ws.join("task-2-rereview-1-prompt.out")).unwrap(), format!("{}/task-2-rereview-1-prompt.md\n{}..{second}\n", dest.display(), w.base));
    // round 2 follows new fix commits, so its range is another one
    fs::write(&f, "- **I1: two.**\n").unwrap();
    let o = w.run("rereview-prompt", "2", &["--fix-base", &second, "--findings", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(out(&o).contains("fix round 2"), "{}", out(&o));
    let names = w.files(&w.ws);
    assert!(names.contains(&"task-2-rereview-2-prompt.md".to_string()) && names.contains(&"task-2-rereview-2-prompt-inputs".to_string()), "{names:?}");
    assert!(!names.iter().any(|n| n.starts_with("task-2-rereview-1-prompt.md") || n == "task-2-rereview-1-prompt-inputs"), "{names:?}");
    // a prompt written to the workspace itself needs no pointer
    assert!(!names.contains(&"task-2-rereview-2-prompt.out".to_string()), "{names:?}");
}

/// Fix round 2, I3a (1): the identical call run again is a rerun of its round. The pointer holds the range, and a call
/// with no `--round` whose range is the pointer's takes that round.
#[test]
fn the_same_re_review_prompt_to_out_run_twice_stays_in_its_round() {
    let w = World::new();
    w.report("2");
    let f = w.root().join("f.md");
    let dest = w.root().join("elsewhere");
    fs::write(&f, "- **I1: one.**\n").unwrap();
    for _ in 0..2 {
        let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base, "--findings", f.to_str().unwrap(), "--out", dest.to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
        assert!(out(&o).contains("fix round 1"), "{}", out(&o));
    }
    let names = w.files(&w.ws);
    assert!(!names.iter().any(|n| n.starts_with("task-2-rereview-2")), "{names:?}");
}

/// Fix round 2, I3a (2): `--out <workspace>/` is the workspace. The directories compare as paths, so no pointer is
/// written, and a rerun files the same round.
#[test]
fn out_naming_the_workspace_with_a_trailing_slash_writes_no_pointer() {
    let w = World::new();
    w.report("2");
    let f = w.root().join("f.md");
    fs::write(&f, "- **I1: one.**\n").unwrap();
    let dest = format!("{}/", w.ws.display());
    for _ in 0..2 {
        let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base, "--findings", f.to_str().unwrap(), "--out", &dest]);
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
        assert!(out(&o).contains("fix round 1"), "{}", out(&o));
    }
    let names = w.files(&w.ws);
    assert!(!names.iter().any(|n| n.ends_with(".out") || n.starts_with("task-2-rereview-2")), "{names:?}");
}

/// Fix round 2, I3a (3): with no `--out` there is no pointer, and the round of a second call is what it was in 0.23.0:
/// the same round, which refuses when the prompt differs.
#[test]
fn without_out_no_pointer_is_written_and_the_round_is_named_as_before() {
    let w = World::new();
    w.report("2");
    let f = w.root().join("f.md");
    fs::write(&f, "- **I1: one.**\n").unwrap();
    let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base, "--findings", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(!w.files(&w.ws).iter().any(|n| n.ends_with(".out")), "{:?}", w.files(&w.ws));
    fs::write(&f, "- **I1: two.**\n").unwrap();
    let o = w.run("rereview-prompt", "2", &["--fix-base", &w.base, "--findings", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    assert!(err(&o).contains("exists and differs"), "{}", err(&o));
}

// ---- 0.26.0: a fix round in its own worktree, and the round's start ----

/// A fix round cut into its own worktree from the world's head, with one commit: its path and the fix's sha.
fn fix_worktree(w: &World) -> (PathBuf, String) {
    let wt = w.root().join("fixwt");
    git(&w.repo, w.root(), &["worktree", "add", "-q", "-b", "fix-2", wt.to_str().unwrap(), &w.head]);
    fs::write(wt.join("d.txt"), "d\n").unwrap();
    git(&wt, w.root(), &["add", "d.txt"]);
    git(&wt, w.root(), &["commit", "-q", "-m", "the fix"]);
    let fix = git(&wt, w.root(), &["rev-parse", "HEAD"]);
    (wt, fix)
}

fn short(w: &World, sha: &str) -> String {
    git(&w.repo, w.root(), &["rev-parse", "--short", sha])
}

/// Seen 2026-11-15: fix rounds cut into their own worktrees beside the next task. The fix
/// prompt took the worktree in a `--note`, and `rereview-prompt` read the task's worktree (`empty commit range`). The
/// round is recorded once, and fix-prompt, gate and rereview-prompt take its worktree and base.
#[test]
fn a_fix_round_recorded_with_its_own_worktree_is_where_fix_prompt_gate_and_rereview_prompt_work() {
    let w = World::new();
    w.report("2");
    w.led(&["done", "2", "--commit", &w.head]);
    review(&w, Some("one Important"));
    let (wt, fix) = fix_worktree(&w);
    let (wts, ws) = (wt.to_str().unwrap(), w.ws.to_str().unwrap());
    w.led(&["dispatch", "2", "--round", "1", "--model", "sonnet", "--worktree", wts, "--base", &w.head]);
    let f = w.root().join("f.md");
    fs::write(&f, "1. Important: fix it.\n").unwrap();
    let o = regesta(w.root(), w.root(), &["fix-prompt", "2", "--findings", f.to_str().unwrap(), "--dir", ws]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let brief = fs::read_to_string(w.ws.join("task-2-fix-1.md")).unwrap();
    let want = format!("The worktree is {wts} (branch `fix-2`). Work and commit only there. This round starts from {}.", w.head);
    assert!(brief.contains(&want), "{brief}");
    let o = regesta(w.root(), w.root(), &["gate", "2", "--dir", ws]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let want = format!("gate 2 PASS · tree clean · 1 commit {}..{}", short(&w, &w.head), short(&w, &fix));
    assert!(out(&o).starts_with(&want), "{}", out(&o));
    let o = w.run("rereview-prompt", "2", &["--fix-base", &w.head, "--findings", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let want = format!("The code is in {wts} ({}..{})", short(&w, &w.head), short(&w, &fix));
    assert!(out(&o).contains(&want), "{}", out(&o));
}

/// A dispatch of the task after its round record takes the task back: gate runs in the dispatched worktree again.
#[test]
fn a_dispatch_after_the_round_record_takes_the_task_back_to_its_worktree() {
    let w = World::new();
    let (wt, _) = fix_worktree(&w);
    w.led(&["dispatch", "2", "--round", "1", "--model", "sonnet", "--worktree", wt.to_str().unwrap(), "--base", &w.head]);
    w.led(&["dispatch", "2", "--model", "sonnet", "--worktree", w.repo.to_str().unwrap(), "--base", &w.base]);
    let o = regesta(w.root(), w.root(), &["gate", "2", "--dir", w.ws.to_str().unwrap()]);
    assert!(out(&o).contains(&format!(" · 2 commits {}..{}", short(&w, &w.base), short(&w, &w.head))), "{}{}", out(&o), err(&o));
    assert!(!err(&o).contains("fix round"), "{}", err(&o));
}

/// A round record is one task's fix round: `--tasks`, the final wave and a round that is not a positive number are
/// refused, and nothing is recorded.
#[test]
fn dispatch_round_is_one_tasks_round_and_refuses_the_rest_recording_nothing() {
    let w = World::new();
    let ws = w.ws.to_str().unwrap();
    let before = fs::read_to_string(w.ws.join("progress.jsonl")).unwrap();
    let common = ["--model", "m", "--worktree", "/x", "--base", "b", "--dir", ws];
    for (head, word) in [
        (vec!["--tasks", "2,3", "--round", "1"], "not --tasks"),
        (vec!["final", "--round", "1"], "final wave"),
        (vec!["2", "--round", "0"], "positive integer"),
    ] {
        let mut a = vec!["dispatch"];
        a.extend(head);
        a.extend(common);
        let o = regesta(w.root(), w.root(), &a);
        assert_eq!(o.status.code(), Some(2), "{a:?}: {}", err(&o));
        assert!(err(&o).contains(word), "{a:?}: {}", err(&o));
    }
    assert_eq!(fs::read_to_string(w.ws.join("progress.jsonl")).unwrap(), before);
}

/// Seen 2026-11-15: `fix 7 --round 1` was recorded a second before `rereview-prompt 7`, and
/// the prompt refused "no report written since the round began" though the fixer had appended its section to the report
/// in the round. The round begins at the verdict before its own `fix` record.
#[test]
fn a_rounds_fix_record_written_before_its_prompt_leaves_the_report_written_in_the_round() {
    let w = World::new();
    w.report("2");
    let mut j = fs::OpenOptions::new().append(true).open(w.ws.join("progress.jsonl")).unwrap();
    writeln!(j, r#"{{"ts":"2000-01-01T00:00:00Z","kind":"review","task":"2","verdict":"fix","critical":0,"important":1,"minor":0}}"#).unwrap();
    writeln!(j, r#"{{"ts":"2000-01-01T00:00:00Z","kind":"agent","task":"2","role":"fixer","id":"afixer"}}"#).unwrap();
    writeln!(j, r#"{{"ts":"2999-01-01T00:00:00Z","kind":"fix","task":"2","round":1,"addressed":1,"open":0,"commits":"{}..{}"}}"#, w.base, w.head).unwrap();
    let f = w.root().join("f.md");
    fs::write(&f, "- **I1: one.**\n").unwrap();
    let none = w.root().join("none-gopola");
    fs::write(&none, "#!/bin/sh\necho 'gopola: no hand-back' >&2\nexit 1\n").unwrap();
    Command::new("chmod").arg("+x").arg(&none).status().unwrap();
    let mut a = vec!["rereview-prompt", "2", "--dir", w.ws.to_str().unwrap(), "--templates", FIXTURES];
    a.extend(["--fix-base", &w.base, "--findings", f.to_str().unwrap()]);
    let o = Command::new(env!("CARGO_BIN_EXE_regesta"))
        .args(&a)
        .env_remove("REGESTA_PLAN")
        .env("REGESTA_GOPOLA", &none)
        .env("GIT_CEILING_DIRECTORIES", w.root())
        .current_dir(w.root())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let prompt = fs::read_to_string(w.ws.join("task-2-rereview-1-prompt.md")).unwrap();
    assert!(prompt.contains(&w.ws.join("task-2-report.md").display().to_string()), "{prompt}");
}
