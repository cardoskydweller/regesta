//! End to end: the built `regesta gate` against throwaway git repos.

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

/// A scratch directory removed on drop.
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Scratch {
        let p = std::env::temp_dir().join(format!(
            "regesta-gate-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&p).unwrap();
        Scratch(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// A repo with one base commit; returns the scratch guard and the base sha.
fn repo() -> (Scratch, String) {
    let s = Scratch::new();
    git(&s.0, &["init", "-q", "-b", "main"]);
    git(&s.0, &["config", "user.name", "t"]);
    git(&s.0, &["config", "user.email", "t@example.com"]);
    fs::write(s.0.join("a.txt"), "a").unwrap();
    git(&s.0, &["add", "a.txt"]);
    git(&s.0, &["commit", "-q", "-m", "base"]);
    let base = git(&s.0, &["rev-parse", "HEAD"]);
    (s, base)
}

fn commit(dir: &Path, msg: &str) {
    git(dir, &["commit", "-q", "--allow-empty", "-m", msg]);
}

const TRAILER: &str = "\n\nCo-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>";

fn gate(repo: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_regesta"))
        .arg("gate")
        .arg("t1")
        .arg("--repo")
        .arg(repo)
        .args(extra)
        .env_remove("REGESTA_PLAN")
        .current_dir(repo)
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}
fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

#[test]
fn a_clean_tree_with_trailered_commits_and_passing_checks_passes() {
    let (s, base) = repo();
    commit(&s.0, &format!("one{TRAILER}"));
    commit(&s.0, &format!("two{TRAILER}"));
    let o = gate(
        &s.0,
        &[
            "--base",
            &base,
            "--trailer",
            "--check",
            "ok=true",
            "--check",
            "pk=echo noise; echo the-package-path",
        ],
    );
    let text = out(&o);
    assert_eq!(o.status.code(), Some(0), "{text}{}", err(&o));
    let first = text.lines().next().unwrap();
    assert!(first.starts_with("gate t1 PASS · tree clean · 2 commits "), "{first}");
    assert!(
        first.contains(" · trailer Claude Sonnet 5.5 · ok ok · pk ok"),
        "{first}"
    );
    assert_eq!(text.lines().count(), 1, "a pass is one line: {text}");
}

#[test]
fn failures_are_named_and_only_failing_tails_are_shown() {
    let (s, base) = repo();
    commit(&s.0, &format!("with{TRAILER}"));
    commit(&s.0, "without");
    fs::write(s.0.join("dirty.txt"), "x").unwrap();
    let o = gate(
        &s.0,
        &[
            "--base",
            &base,
            "--trailer",
            "--check",
            "fine=echo quiet",
            "--check",
            "bad=echo oops-line; exit 3",
        ],
    );
    let text = out(&o);
    assert_eq!(o.status.code(), Some(1), "{text}");
    let first = text.lines().next().unwrap();
    assert!(first.starts_with("gate t1 FAIL"), "{first}");
    assert!(first.contains("tree dirty (1 entries)"), "{first}");
    assert!(first.contains("trailer missing on "), "{first}");
    assert!(first.contains("bad FAIL (exit 3)"), "{first}");
    assert!(text.contains("    oops-line"), "{text}");
    assert!(
        !text.contains("quiet"),
        "a passing check's output must not show: {text}"
    );
}

#[test]
fn no_commits_since_base_fails() {
    let (s, base) = repo();
    let o = gate(&s.0, &["--base", &base]);
    assert_eq!(o.status.code(), Some(1));
    assert!(out(&o).contains("no commits since base"), "{}", out(&o));
}

#[test]
fn a_listening_port_fails_and_a_free_one_passes() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = l.local_addr().unwrap().port().to_string();
    let o = gate(&s.0, &["--base", &base, "--port", &busy]);
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    assert!(out(&o).contains(&format!("port {busy} IN USE")), "{}", out(&o));
    drop(l);
    let o = gate(&s.0, &["--base", &base, "--port", &busy]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(out(&o).contains(&format!("port {busy} free")), "{}", out(&o));
}

#[test]
fn a_config_file_substitutes_placeholders_and_shows_the_last_line() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let cfg = s.0.join("gate-cfg.json");
    fs::write(
        &cfg,
        r#"{"checks":[{"name":"package","dir":".","cmd":"echo first; echo got-{base}-{task}","show":"last-line"}]}"#,
    )
    .unwrap();
    // The config file itself would dirty the tree; keep it out of the repo's status.
    fs::write(s.0.join(".git/info/exclude"), "gate-cfg.json\n").unwrap();
    let o = gate(&s.0, &["--base", &base, "--config", cfg.to_str().unwrap()]);
    let text = out(&o);
    assert_eq!(o.status.code(), Some(0), "{text}{}", err(&o));
    let short = git(&s.0, &["rev-parse", "--short", &base]);
    assert!(text.contains(&format!("package got-{short}-t1")), "{text}");
}

#[test]
fn a_cargo_test_check_sums_every_test_result_line() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
    let cfg = s.0.join("gate-cfg.json");
    fs::write(
        &cfg,
        format!(
            r#"{{"checks":[{{"name":"test","cmd":"cat {fixtures}/cargo-test-pass.txt","show":"cargo-test"}},
                           {{"name":"piped","cmd":"cat {fixtures}/cargo-test-fail.txt | head -24","show":"cargo-test"}},
                           {{"name":"failed","cmd":"cat {fixtures}/cargo-test-fail.txt; exit 101","show":"cargo-test"}},
                           {{"name":"none","cmd":"echo compiled nothing","show":"cargo-test"}}]}}"#
        ),
    )
    .unwrap();
    fs::write(s.0.join(".git/info/exclude"), "gate-cfg.json\n").unwrap();
    let o = gate(&s.0, &["--base", &base, "--config", cfg.to_str().unwrap()]);
    let text = out(&o);
    assert_eq!(o.status.code(), Some(1), "{text}{}", err(&o));
    let first = text.lines().next().unwrap();
    assert!(first.contains(" · test 3 passed, 0 failed, 1 ignored (3 suites) · "), "{first}");
    // a pipe exits 0 with the failing suite in its output: the sum still fails it
    assert!(first.contains(" · piped FAIL (exit 0; 1 passed, 1 failed, 1 ignored (1 suites)) · "), "{first}");
    assert!(first.contains(" · failed FAIL (exit 101; 2 passed, 1 failed, 1 ignored (2 suites)) · "), "{first}");
    assert!(first.ends_with(" · none FAIL (exit 0; no `test result` line)"), "{first}");
}

#[test]
fn from_the_main_checkout_gate_says_where_the_workspace_is() {
    let (s, base) = repo();
    let wt = s.0.join("wt");
    git(&s.0, &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "task"]);
    fs::write(s.0.join(".git/info/exclude"), "wt/\n").unwrap();
    let led = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_regesta"))
            .args(args)
            .env_remove("REGESTA_PLAN")
            .current_dir(&wt)
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", err(&o));
    };
    led(&["init", "docs/p.md"]);
    led(&["dispatch", "t1", "--model", "m", "--worktree", wt.to_str().unwrap(), "--base", &base]);
    // from the main checkout, with no --repo and no --base
    let o = Command::new(env!("CARGO_BIN_EXE_regesta"))
        .args(["gate", "t1"])
        .env_remove("REGESTA_PLAN")
        .current_dir(&s.0)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    let ws = git(&wt, &["rev-parse", "--show-toplevel"]) + "/.superpowers/sdd/p";
    assert!(
        err(&o).contains(&format!("task t1's workspace is {ws}: run gate in that worktree, or pass --dir {ws}")),
        "{}",
        err(&o)
    );
}

#[test]
fn usage_errors_exit_2() {
    let (s, _) = repo();
    assert_eq!(gate(&s.0, &[]).status.code(), Some(2));
    assert_eq!(
        gate(&s.0, &["--base", "HEAD", "--check", "nonequals"]).status.code(),
        Some(2)
    );
    assert_eq!(gate(&s.0, &["--base", "HEAD", "--port", "abc"]).status.code(), Some(2));
    assert_eq!(
        gate(&s.0, &["--base", "HEAD", "--config", "/nonexistent/gate.json"])
            .status
            .code(),
        Some(2)
    );
}

/// The rule that matters: gate never creates a ledger, so it never regenerates a
/// hand-written progress.md that sits where a ledger would.
#[test]
fn gate_leaves_a_hand_written_progress_md_byte_identical_when_there_is_no_jsonl() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let ws = s.0.join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let md = ws.join("progress.md");
    let hand = "# hand-written\n\nnot generated by ledger, do not touch\n";
    fs::write(&md, hand).unwrap();
    fs::write(s.0.join(".git/info/exclude"), "workspace/\n").unwrap();

    for extra in [
        vec!["--dir", ws.to_str().unwrap()],
        vec!["--dir", s.0.to_str().unwrap(), "--plan", "docs/workspace.md"],
    ] {
        let mut args = vec!["--base", base.as_str()];
        args.extend(extra.iter().copied());
        let o = gate(&s.0, &args);
        assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
        assert!(err(&o).contains("not recorded: no progress.jsonl in "), "{}", err(&o));
        assert_eq!(fs::read(&md).unwrap(), hand.as_bytes());
        assert!(!ws.join("progress.jsonl").exists());
        assert_eq!(
            fs::read_dir(&ws).unwrap().count(),
            1,
            "nothing else may appear in the directory"
        );
    }
}

#[test]
fn gate_records_when_a_ledger_exists() {
    let (s, base) = repo();
    commit(&s.0, &format!("c{TRAILER}"));
    let sdd = s.0.join("sdd");
    let init = Command::new(env!("CARGO_BIN_EXE_regesta"))
        .args(["init", "plans/p.md", "--dir"])
        .arg(&sdd)
        .current_dir(&s.0)
        .output()
        .unwrap();
    assert!(init.status.success(), "{}", err(&init));
    fs::write(s.0.join(".git/info/exclude"), "sdd/\n").unwrap();
    let o = gate(
        &s.0,
        &[
            "--base",
            &base,
            "--trailer",
            "--check",
            "bad=exit 4",
            "--dir",
            sdd.to_str().unwrap(),
            "--plan",
            "p.md",
        ],
    );
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    assert!(!err(&o).contains("not recorded"), "{}", err(&o));
    let log = fs::read_to_string(sdd.join("p/progress.jsonl")).unwrap();
    let rec: serde_json::Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(rec["kind"], "gate");
    assert_eq!(rec["task"], "t1");
    assert_eq!(rec["result"], "fail");
    assert_eq!(rec["commits"], 1);
    assert_eq!(rec["trailers"][0], "Claude Sonnet 5.5");
    let bad = rec["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "bad")
        .unwrap();
    assert_eq!(bad["ok"], false);
    assert_eq!(bad["exit"], 4);
    let md = fs::read_to_string(sdd.join("p/progress.md")).unwrap();
    assert!(md.contains("gate task=t1 result=fail"), "{md}");
}

#[test]
fn json_output_is_structured() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let o = gate(&s.0, &["--base", &base, "--json", "--check", "ok=true"]);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["result"], "pass");
    assert_eq!(v["commits"], 1);
    assert!(
        v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "ok" && c["ok"] == true)
    );
}

// ---- 0.4.1: config is resolved apart from recording ----
// Seen 2026-10-11: `gate 19 --dir <workspace>` on a workspace holding gate.json and a
// hand-written progress.md (no progress.jsonl) printed PASS after only tree and commits.

const NO_CONFIG_WARNING: &str = "regesta: gate: no gate.json found (tried: ";

/// A workspace directory outside the repo (so it never dirties the tree) holding `gate.json`.
fn workspace_with(cfg: Option<&str>) -> Scratch {
    let ws = Scratch::new();
    if let Some(c) = cfg {
        fs::write(ws.0.join("gate.json"), c).unwrap();
    }
    ws
}

#[test]
fn dir_gate_json_is_read_without_a_ledger() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let ws = workspace_with(Some(r#"{"checks":[{"name":"boom","dir":".","cmd":"exit 3"}]}"#));
    let o = gate(&s.0, &["--base", &base, "--dir", ws.0.to_str().unwrap()]);
    let text = out(&o);
    assert_eq!(o.status.code(), Some(1), "{text}{}", err(&o));
    assert!(text.lines().next().unwrap().contains("boom FAIL (exit 3)"), "{text}");
    assert!(!err(&o).contains(NO_CONFIG_WARNING), "{}", err(&o));
}

#[test]
fn dir_gate_json_runs_and_a_hand_written_progress_md_stays_byte_identical() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let ws = workspace_with(Some(r#"{"checks":[{"name":"trivial","dir":".","cmd":"true"}]}"#));
    let md = ws.0.join("progress.md");
    let hand = "# hand-written\n\nnot generated by ledger, do not touch\n";
    fs::write(&md, hand).unwrap();
    let o = gate(&s.0, &["--base", &base, "--dir", ws.0.to_str().unwrap()]);
    let text = out(&o);
    assert_eq!(o.status.code(), Some(0), "{text}{}", err(&o));
    assert!(text.contains("trivial ok"), "the configured check must run: {text}");
    assert!(err(&o).contains("not recorded: no progress.jsonl in "), "{}", err(&o));
    assert_eq!(fs::read(&md).unwrap(), hand.as_bytes());
    assert!(!ws.0.join("progress.jsonl").exists());
    assert_eq!(fs::read_dir(&ws.0).unwrap().count(), 2, "only gate.json and progress.md");
}

#[test]
fn a_named_dir_without_config_warns() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let ws = workspace_with(None);
    let o = gate(&s.0, &["--base", &base, "--dir", ws.0.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let want = format!(
        "regesta: gate: no gate.json found (tried: {}) and no --config: only built-in checks ran",
        ws.0.to_str().unwrap()
    );
    assert!(err(&o).contains(&want), "want {want:?} in stderr: {}", err(&o));
}

// Fix round 1 (0.4.1): the warning no longer depends on anything being named.
#[test]
fn nothing_named_and_no_config_anywhere_warns() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let o = gate(&s.0, &["--base", &base]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let want = "regesta: gate: no gate.json found (tried: none) and no --config: only built-in checks ran";
    assert!(err(&o).contains(want), "want {want:?} in stderr: {}", err(&o));
}

#[test]
fn a_check_flag_and_no_config_means_no_warning() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let ws = workspace_with(None);
    let o = gate(&s.0, &["--base", &base, "--dir", ws.0.to_str().unwrap(), "--check", "ok=true"]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    assert!(!err(&o).contains(NO_CONFIG_WARNING), "{}", err(&o));
}

#[test]
fn config_flag_wins_over_the_dirs_gate_json() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let ws = workspace_with(Some(r#"{"checks":[{"name":"boom","dir":".","cmd":"exit 3"}]}"#));
    let other = workspace_with(Some(r#"{"checks":[{"name":"fromflag","dir":".","cmd":"true"}]}"#));
    let o = gate(
        &s.0,
        &[
            "--base",
            &base,
            "--dir",
            ws.0.to_str().unwrap(),
            "--config",
            other.0.join("gate.json").to_str().unwrap(),
        ],
    );
    let text = out(&o);
    assert_eq!(o.status.code(), Some(0), "{text}{}", err(&o));
    assert!(text.contains("fromflag ok") && !text.contains("boom"), "{text}");
}

#[test]
fn a_dir_without_gate_json_still_finds_the_one_ledgers_gate_json_under_it() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let sdd = workspace_with(None);
    let init = Command::new(env!("CARGO_BIN_EXE_regesta"))
        .args(["init", "plans/p.md", "--dir"])
        .arg(&sdd.0)
        .current_dir(&s.0)
        .output()
        .unwrap();
    assert!(init.status.success(), "{}", err(&init));
    fs::write(sdd.0.join("p/gate.json"), r#"{"checks":[{"name":"boom","dir":".","cmd":"exit 3"}]}"#).unwrap();
    let o = gate(&s.0, &["--base", &base, "--dir", sdd.0.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    assert!(out(&o).contains("boom FAIL (exit 3)"), "{}", out(&o));
    assert!(!err(&o).contains(NO_CONFIG_WARNING), "{}", err(&o));
}

// ---- 0.4.1 fix round 1: a named plan does not hide --dir's own gate.json ----
// Seen in review 2026-10-11: with --plan or REGESTA_PLAN set, only <D>/<plan>/gate.json was
// tried, so `--dir D` holding gate.json printed the warning and PASSed.

const FAILING: &str = r#"{"checks":[{"name":"boom","dir":".","cmd":"exit 3"}]}"#;

/// `gate` with REGESTA_PLAN exported (the plain helper removes it).
fn gate_with_plan_env(repo: &Path, plan: &str, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_regesta"))
        .arg("gate")
        .arg("t1")
        .arg("--repo")
        .arg(repo)
        .args(extra)
        .env("REGESTA_PLAN", plan)
        .current_dir(repo)
        .output()
        .unwrap()
}

fn assert_boom_fails(o: &Output) {
    assert_eq!(o.status.code(), Some(1), "{}{}", out(o), err(o));
    assert!(out(o).contains("boom FAIL (exit 3)"), "{}", out(o));
    assert!(!err(o).contains(NO_CONFIG_WARNING), "{}", err(o));
}

#[test]
fn plan_flag_and_dir_read_the_dirs_gate_json_when_the_plan_dir_has_none() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let ws = workspace_with(Some(FAILING));
    let o = gate(&s.0, &["--base", &base, "--dir", ws.0.to_str().unwrap(), "--plan", "plans/foo.md"]);
    assert_boom_fails(&o);
}

#[test]
fn regesta_plan_env_and_dir_read_the_dirs_gate_json_when_the_plan_dir_has_none() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let ws = workspace_with(Some(FAILING));
    let o = gate_with_plan_env(&s.0, "plans/foo.md", &["--base", &base, "--dir", ws.0.to_str().unwrap()]);
    assert_boom_fails(&o);
}

#[test]
fn the_plan_dirs_gate_json_beats_the_dirs() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let ws = workspace_with(Some(FAILING));
    fs::create_dir_all(ws.0.join("foo")).unwrap();
    fs::write(ws.0.join("foo/gate.json"), r#"{"checks":[{"name":"planned","dir":".","cmd":"true"}]}"#).unwrap();
    for o in [
        gate(&s.0, &["--base", &base, "--dir", ws.0.to_str().unwrap(), "--plan", "plans/foo.md"]),
        gate_with_plan_env(&s.0, "plans/foo.md", &["--base", &base, "--dir", ws.0.to_str().unwrap()]),
    ] {
        assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
        assert!(out(&o).contains("planned ok") && !out(&o).contains("boom"), "{}", out(&o));
    }
}

#[test]
fn several_ledgers_under_the_dir_and_no_config_warns_with_the_count() {
    let (s, base) = repo();
    commit(&s.0, "c");
    let sdd = workspace_with(None);
    for plan in ["plans/a.md", "plans/b.md"] {
        let init = Command::new(env!("CARGO_BIN_EXE_regesta"))
            .args(["init", plan, "--dir"])
            .arg(&sdd.0)
            .current_dir(&s.0)
            .output()
            .unwrap();
        assert!(init.status.success(), "{}", err(&init));
    }
    let d = sdd.0.to_str().unwrap();
    // 0.19.0: the ledger the last init started is the default, and gate records there
    let o = gate(&s.0, &["--base", &base, "--dir", d]);
    assert!(err(&o).contains(&format!("regesta: using {d}/b: the ledger the last init started")), "{}", err(&o));
    assert!(fs::read_to_string(sdd.0.join("b/progress.jsonl")).unwrap().contains("\"kind\":\"gate\""));
    // ledgers that an older ledger started have no pointer: the warning names the count
    fs::remove_file(sdd.0.join("current")).unwrap();
    let o = gate(&s.0, &["--base", &base, "--dir", d]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let want = format!(
        "regesta: gate: no gate.json found (tried: {d}) and no --config: only built-in checks ran (2 ledgers under {d}; name one with --plan)"
    );
    assert!(err(&o).contains(&want), "want {want:?} in stderr: {}", err(&o));
}

// ---- 0.7.0: without --repo, gate uses the worktree of the task's latest dispatch record ----

fn gate_from(cwd: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_regesta"))
        .args(["gate", "t1"])
        .args(extra)
        .env_remove("REGESTA_PLAN")
        .current_dir(cwd)
        .output()
        .unwrap()
}

#[test]
fn without_repo_gate_uses_the_dispatched_worktree() {
    let (wt, base) = repo();
    commit(&wt.0, "c");
    let other = Scratch::new();
    let sdd = other.0.join("sdd");
    let regesta = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_regesta")).args(args).current_dir(&other.0).output().unwrap();
        assert!(o.status.success(), "{}", err(&o));
    };
    regesta(&["init", "plans/p.md", "--dir", sdd.to_str().unwrap()]);
    regesta(&[
        "dispatch", "t1", "--model", "m", "--worktree", wt.0.to_str().unwrap(), "--base", &base,
        "--dir", sdd.to_str().unwrap(), "--plan", "p.md",
    ]);
    let o = gate_from(&other.0, &["--base", &base, "--dir", sdd.to_str().unwrap(), "--plan", "p.md"]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let head = git(&wt.0, &["rev-parse", "--short", "HEAD"]);
    assert!(out(&o).contains(&format!("1 commit {}..{head}", &base[..7])), "{}", out(&o));
}

#[test]
fn without_repo_gate_uses_the_worktree_of_a_batched_dispatch() {
    let (wt, base) = repo();
    commit(&wt.0, "c");
    let other = Scratch::new();
    let sdd = other.0.join("sdd");
    let regesta = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_regesta")).args(args).current_dir(&other.0).output().unwrap();
        assert!(o.status.success(), "{}", err(&o));
    };
    regesta(&["init", "plans/p.md", "--dir", sdd.to_str().unwrap()]);
    regesta(&[
        "dispatch", "--tasks", "t0,t1", "--model", "m", "--worktree", wt.0.to_str().unwrap(), "--base", &base,
        "--dir", sdd.to_str().unwrap(), "--plan", "p.md",
    ]);
    let o = gate_from(&other.0, &["--base", &base, "--dir", sdd.to_str().unwrap(), "--plan", "p.md"]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
}

#[test]
fn without_repo_or_a_dispatch_record_gate_refuses_naming_repo() {
    let (s, base) = repo();
    let o = gate_from(&s.0, &["--base", &base]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("pass --repo"), "{}", err(&o));
}

// ---- 0.12.0: without --base, gate takes it from the last passing gate or the dispatch record ----

/// A worktree with one commit past its base, and a ledger in another directory that dispatched t1 there.
fn dispatched() -> (Scratch, Scratch, String) {
    let (wt, base) = repo();
    commit(&wt.0, "c");
    let other = Scratch::new();
    let sdd = other.0.join("sdd");
    for args in [
        vec!["init", "plans/p.md", "--dir", sdd.to_str().unwrap()],
        vec![
            "dispatch", "t1", "--model", "m", "--worktree", wt.0.to_str().unwrap(), "--base", &base,
            "--dir", sdd.to_str().unwrap(), "--plan", "p.md",
        ],
    ] {
        let o = Command::new(env!("CARGO_BIN_EXE_regesta")).args(&args).current_dir(&other.0).output().unwrap();
        assert!(o.status.success(), "{}", err(&o));
    }
    (wt, other, base)
}

#[test]
fn without_base_gate_uses_the_dispatch_records_base() {
    let (wt, other, base) = dispatched();
    let sdd = other.0.join("sdd");
    let o = gate_from(&other.0, &["--dir", sdd.to_str().unwrap(), "--plan", "p.md"]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let head = git(&wt.0, &["rev-parse", "--short", "HEAD"]);
    assert!(out(&o).contains(&format!("1 commit {}..{head}", &base[..7])), "{}", out(&o));
    assert!(err(&o).contains(&format!("base {base} from the dispatch record")), "{}", err(&o));
}

#[test]
fn without_base_gate_uses_the_head_of_the_last_passing_gate() {
    let (wt, other, base) = dispatched();
    let sdd = other.0.join("sdd");
    let flags = ["--dir", sdd.to_str().unwrap(), "--plan", "p.md"];
    let first = gate_from(&other.0, &[&["--base", base.as_str()][..], &flags].concat());
    assert_eq!(first.status.code(), Some(0), "{}{}", out(&first), err(&first));
    let head1 = git(&wt.0, &["rev-parse", "--short", "HEAD"]);
    commit(&wt.0, "fix round");
    // A failing gate after it is not a fix round's base.
    let failing = gate_from(&other.0, &[&["--base", head1.as_str(), "--check", "no=false"][..], &flags].concat());
    assert_eq!(failing.status.code(), Some(1), "{}{}", out(&failing), err(&failing));
    let o = gate_from(&other.0, &flags);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let head2 = git(&wt.0, &["rev-parse", "--short", "HEAD"]);
    assert!(out(&o).contains(&format!("1 commit {head1}..{head2}")), "{}", out(&o));
    assert!(err(&o).contains(&format!("base {head1} from the last passing gate")), "{}", err(&o));
}

#[test]
fn without_base_or_a_record_to_take_it_from_gate_refuses_naming_both() {
    let (s, _) = repo();
    commit(&s.0, "c");
    let o = gate(&s.0, &[]);
    assert_eq!(o.status.code(), Some(2), "{}{}", out(&o), err(&o));
    let e = err(&o);
    assert!(e.contains("no passing gate record") && e.contains("no dispatch record") && e.contains("--base"), "{e}");
}

// ---- 0.15.0: `gate final` gates each repo the plan's tasks were dispatched to ----

#[test]
fn gate_final_gates_each_dispatched_repo_from_its_last_passing_gate() {
    let (a, abase) = repo();
    let (b, bbase) = repo();
    commit(&a.0, "task a");
    commit(&b.0, "task b");
    let other = Scratch::new();
    let sdd = other.0.join("sdd");
    let flags = ["--dir", sdd.to_str().unwrap(), "--plan", "p.md"];
    let led = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_regesta"))
            .args(args)
            .args(if args[0] == "init" { &[][..] } else { &flags[..] })
            .env_remove("REGESTA_PLAN")
            .current_dir(&other.0)
            .output()
            .unwrap()
    };
    let ok = |o: Output| assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    ok(led(&["init", "plans/p.md", "--dir", sdd.to_str().unwrap()]));
    ok(led(&["dispatch", "t1", "--model", "m", "--worktree", a.0.to_str().unwrap(), "--base", &abase]));
    ok(led(&["dispatch", "t2", "--model", "m", "--worktree", b.0.to_str().unwrap(), "--base", &bbase]));
    ok(led(&["gate", "t1"]));
    ok(led(&["gate", "t2"]));
    let short = |d: &Path| git(d, &["rev-parse", "--short", "HEAD"]);
    let name = |d: &Path| d.file_name().unwrap().to_string_lossy().to_string();
    let (a1, b1) = (short(&a.0), short(&b.0));
    commit(&a.0, "final fix a");
    commit(&b.0, "final fix b");
    let (a2, b2) = (short(&a.0), short(&b.0));
    let o = led(&["gate", "final"]);
    let text = out(&o);
    assert_eq!(o.status.code(), Some(0), "{text}{}", err(&o));
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "one line per repo: {text}");
    assert!(lines[0].starts_with(&format!("gate final {} PASS · tree clean · 1 commit {a1}..{a2}", name(&a.0))), "{text}");
    assert!(lines[1].starts_with(&format!("gate final {} PASS · tree clean · 1 commit {b1}..{b2}", name(&b.0))), "{text}");
    // a second round starts at each repo's last passing final gate
    commit(&a.0, "final fix a, round 2");
    let a3 = short(&a.0);
    let o = led(&["gate", "final"]);
    let text = out(&o);
    assert_eq!(o.status.code(), Some(0), "{text}{}", err(&o));
    assert!(text.contains(&format!("gate final {} PASS · tree clean · 1 commit {a2}..{a3}", name(&a.0))), "{text}");
    // 0.19.0: b has nothing new since its final gate passed, so that range is gated again (0.15.0: FAIL)
    assert!(text.contains(&format!("gate final {} PASS · tree clean · 1 commit {b1}..{b2}", name(&b.0))), "{text}");
}

/// A plan in `other`'s ledger whose tasks `t1` and `t2` were dispatched to each of `worktrees`, in order.
fn plan_dispatched(other: &Scratch, worktrees: &[(&Path, &str)]) -> impl Fn(&[&str]) -> Output + use<> {
    let sdd = other.0.join("sdd").to_str().unwrap().to_string();
    let cwd = other.0.clone();
    let led = move |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_regesta"))
            .args(args)
            .args(["--dir", &sdd, "--plan", "p.md"])
            .env_remove("REGESTA_PLAN")
            .current_dir(&cwd)
            .output()
            .unwrap()
    };
    let init = Command::new(env!("CARGO_BIN_EXE_regesta")).args(["init", "plans/p.md", "--dir", other.0.join("sdd").to_str().unwrap()]).current_dir(&other.0).output().unwrap();
    assert_eq!(init.status.code(), Some(0), "{}", err(&init));
    for (i, (wt, base)) in worktrees.iter().enumerate() {
        let o = led(&["dispatch", &format!("t{}", i + 1), "--model", "m", "--worktree", wt.to_str().unwrap(), "--base", base]);
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    }
    led
}

/// Seen 2026-11-11: five tasks were dispatched to one worktree, and
/// `gate final --base <sha>` refused "no --repo and no dispatch record for task final".
#[test]
fn gate_final_with_a_base_takes_the_one_worktree_that_every_dispatch_used() {
    let (wt, base) = repo();
    commit(&wt.0, "task one");
    commit(&wt.0, "task two");
    let other = Scratch::new();
    let led = plan_dispatched(&other, &[(wt.0.as_path(), &base), (wt.0.as_path(), &base)]);
    let o = led(&["gate", "final", "--base", &base]);
    let head = git(&wt.0, &["rev-parse", "--short", "HEAD"]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    assert!(out(&o).starts_with(&format!("gate final PASS · tree clean · 2 commits {}..{head}", &base[..7])), "{}", out(&o));
    assert!(err(&o).contains(&format!("gate: worktree {} from the plan's dispatch records", wt.0.display())), "{}", err(&o));
}

/// With two worktrees the tool cannot pick one: it refuses, and says which they are. Two repositories are two worktrees.
#[test]
fn gate_final_with_a_base_over_two_repositories_refuses_naming_them() {
    let (a, abase) = repo();
    let (b, bbase) = repo();
    let other = Scratch::new();
    let led = plan_dispatched(&other, &[(a.0.as_path(), &abase), (b.0.as_path(), &bbase)]);
    let o = led(&["gate", "final", "--base", &abase]);
    assert_eq!(o.status.code(), Some(2), "{}{}", out(&o), err(&o));
    let e = err(&o);
    assert!(e.contains("2 worktrees") && e.contains("pass --repo") && e.contains(a.0.to_str().unwrap()) && e.contains(b.0.to_str().unwrap()), "{e}");
}

/// Review of 0.24.0, I2: t1 went to one worktree of a repository and t2 to another worktree of it. The plan's tasks
/// are in one repository but not in one worktree, and the gate of `final` must not pick the later one.
#[test]
fn gate_final_with_a_base_over_two_worktrees_of_one_repository_refuses() {
    let (a, abase) = repo();
    let parent = Scratch::new();
    let b = parent.0.join("wtb");
    git(&a.0, &["worktree", "add", "-q", b.to_str().unwrap(), "-b", "other"]);
    let other = Scratch::new();
    let led = plan_dispatched(&other, &[(a.0.as_path(), &abase), (b.as_path(), &abase)]);
    let o = led(&["gate", "final", "--base", &abase]);
    assert_eq!(o.status.code(), Some(2), "{}{}", out(&o), err(&o));
    let e = err(&o);
    assert!(e.contains("2 worktrees") && e.contains(a.0.to_str().unwrap()) && e.contains(b.to_str().unwrap()), "{e}");
}

/// 0.18.0, seen 2026-11-04: Tasks 8 and 10 ran `check --only dashboard` for a
/// brief's `check --only dashboard,versions`, and the gate passed both.
#[test]
fn a_report_that_drops_a_brief_suite_fails_the_gate() {
    let (s, base) = repo();
    commit(&s.0, &format!("work{TRAILER}"));
    let l = Scratch::new();
    let o = Command::new(env!("CARGO_BIN_EXE_regesta")).args(["init", "p.md", "--dir"]).arg(&l.0).current_dir(&l.0).output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let ws = l.0.join("p");
    fs::write(ws.join("task-t1-brief.md"), "- [ ] **Step 6: The gate.** `check --only dashboard,versions` → PASS.\n").unwrap();
    let run = || gate(&s.0, &["--base", &base, "--dir", ws.to_str().unwrap()]);
    let o = run();
    assert_eq!(o.status.code(), Some(1));
    assert!(out(&o).contains("suites FAIL (the brief runs check --only dashboard,versions; no report to read)"), "{}", out(&o));
    fs::write(ws.join("task-t1-report.md"), "`check --only dashboard`: `all green: 1 suite(s) in 87s`.\n").unwrap();
    let o = run();
    assert_eq!(o.status.code(), Some(1));
    assert!(out(&o).contains("the report's all-green lines name: check --only dashboard)"), "{}", out(&o));
    fs::write(ws.join("task-t1-report.md"), "Gate: `check --only dashboard,versions`: `all green: 2 suite(s) in 98s`.\n").unwrap();
    let o = run();
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(out(&o).contains("suites dashboard,versions"), "{}", out(&o));
}

/// Seen 2026-11-15: the gate's own `check` said all green, and the suites check failed three
/// gates whose reports named no list. A passing `check` run in the gate proves the suites of its checkfile; a failing one
/// proves nothing.
#[test]
fn the_gates_own_passing_check_run_proves_the_briefs_list() {
    let (s, base) = repo();
    fs::write(s.0.join("checkfile"), "suite dashboard dashboard 'ok' 'true'\nsuite versions . 'ok' 'true'\n").unwrap();
    git(&s.0, &["add", "checkfile"]);
    commit(&s.0, &format!("work{TRAILER}"));
    let l = Scratch::new();
    let o = Command::new(env!("CARGO_BIN_EXE_regesta")).args(["init", "p.md", "--dir"]).arg(&l.0).current_dir(&l.0).output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let ws = l.0.join("p");
    fs::write(ws.join("task-t1-brief.md"), "- [ ] **Step 6: The gate.** `check --only dashboard,versions` → PASS.\n").unwrap();
    fs::write(ws.join("task-t1-report.md"), "Done; the gate passed.\n").unwrap();
    let bin = Scratch::new();
    let check = bin.0.join("check");
    let run = |code: &str| {
        fs::write(&check, format!("#!/bin/sh\necho 'all green: 2 suite(s)'\nexit {code}\n")).unwrap();
        Command::new("chmod").arg("+x").arg(&check).status().unwrap();
        gate(&s.0, &["--base", &base, "--dir", ws.to_str().unwrap(), "--check", &format!("check={}", check.display())])
    };
    let o = run("0");
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    assert!(out(&o).contains("suites dashboard,versions (the gate's check run)"), "{}", out(&o));
    let o = run("1");
    assert_eq!(o.status.code(), Some(1));
    assert!(out(&o).contains("suites FAIL (the brief runs check --only dashboard,versions; the report's all-green lines name: none)"), "{}", out(&o));
}

/// A brief that says only "The gate." takes the lists from the plan's Global Constraints, and the
/// report needs one of them (a real plan's Task 8: a server list and a dashboard list).
#[test]
fn a_brief_without_a_list_takes_one_of_the_plans_lists() {
    let (s, base) = repo();
    commit(&s.0, &format!("work{TRAILER}"));
    let l = Scratch::new();
    fs::write(l.0.join("p.md"), "# P\n\n## Global Constraints\n\n- **Gates:** a server task, `check --only server,nullable,versions`; a dashboard task,\n  `check --only dashboard,versions`.\n\n---\n\n### Task t1: One\n").unwrap();
    let sdd = l.0.join(".superpowers/sdd");
    fs::create_dir_all(&sdd).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_regesta")).args(["init", "p.md", "--dir"]).arg(&sdd).current_dir(&l.0).output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let ws = sdd.join("p");
    fs::write(ws.join("task-t1-brief.md"), "Render each at 390 and 1440. The gate.\n").unwrap();
    fs::write(ws.join("task-t1-report.md"), "`check --only dashboard`: `all green: 1 suite(s) in 87s`.\n").unwrap();
    let run = || gate(&s.0, &["--base", &base, "--dir", ws.to_str().unwrap()]);
    let o = run();
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    assert!(out(&o).contains("run one of check --only nullable,server,versions or check --only dashboard,versions"), "{}", out(&o));
    fs::write(ws.join("task-t1-report.md"), "- Gate: `check --only dashboard,versions`: `all green: 2 suite(s) in 98s`\n").unwrap();
    let o = run();
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(out(&o).contains("suites dashboard,versions"), "{}", out(&o));
}

/// Seen 2026-11-04: `gate final` passed one repository and failed the other;
/// the rerun after the fix said `no commits since base` for the first, whose 6 fix commits were there.
#[test]
fn a_gate_final_rerun_gates_a_passed_repo_over_the_same_range_again() {
    let (a, abase) = repo();
    let (b, bbase) = repo();
    commit(&a.0, "task a");
    commit(&b.0, "task b");
    let other = Scratch::new();
    let sdd = other.0.join("sdd");
    let flags = ["--dir", sdd.to_str().unwrap(), "--plan", "p.md"];
    let led = |args: &[&str]| {
        let rest: &[&str] = if args[0] == "init" { &[] } else { &flags };
        Command::new(env!("CARGO_BIN_EXE_regesta")).args(args).args(rest).env_remove("REGESTA_PLAN").current_dir(&other.0).output().unwrap()
    };
    let ok = |o: Output| assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    ok(led(&["init", "plans/p.md", "--dir", sdd.to_str().unwrap()]));
    ok(led(&["dispatch", "t1", "--model", "m", "--worktree", a.0.to_str().unwrap(), "--base", &abase]));
    ok(led(&["dispatch", "t2", "--model", "m", "--worktree", b.0.to_str().unwrap(), "--base", &bbase]));
    ok(led(&["gate", "t1"]));
    ok(led(&["gate", "t2"]));
    let short = |d: &Path| git(d, &["rev-parse", "--short", "HEAD"]);
    let (a1, b1) = (short(&a.0), short(&b.0));
    commit(&a.0, "final fix a");
    commit(&b.0, "final fix b");
    let (a2, b2) = (short(&a.0), short(&b.0));
    // b's check fails on the first run (a git-ignored marker), a's passes
    fs::write(sdd.join("p/gate.json"), r#"{"checks": [{"name": "marker", "cmd": "test ! -f marker"}]}"#).unwrap();
    fs::write(b.0.join(".git/info/exclude"), "marker\n").unwrap();
    fs::write(b.0.join("marker"), "").unwrap();
    let o = led(&["gate", "final"]);
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    fs::remove_file(b.0.join("marker")).unwrap();
    let o = led(&["gate", "final"]);
    let text = out(&o);
    assert_eq!(o.status.code(), Some(0), "{text}{}", err(&o));
    let name = |d: &Path| d.file_name().unwrap().to_string_lossy().to_string();
    assert!(text.contains(&format!("gate final {} PASS · tree clean · 1 commit {a1}..{a2}", name(&a.0))), "{text}");
    assert!(text.contains(&format!("gate final {} PASS · tree clean · 1 commit {b1}..{b2}", name(&b.0))), "{text}");
    assert!(err(&o).contains(&format!("regesta: gate: {}: nothing new since its gate passed at {a2}; gating {a1}..{a2} again", a.0.display())), "{}", err(&o));
}

// ---- 0.19.0: `{plan}`, `{scratch}`, and a check path whose directory is not there ----

/// A repo with one commit past its base and a scratch log at `build/<name>/red.log` (git-ignored), and a
/// ledger in another directory, under a root that holds `plans/p.md`. Returns (repo, base, root, workspace).
fn red_log_world(name: &str, cfg: &str) -> (Scratch, String, Scratch, PathBuf) {
    let (s, base) = repo();
    commit(&s.0, "c");
    fs::create_dir_all(s.0.join("build").join(name)).unwrap();
    fs::write(s.0.join("build").join(name).join("red.log"), "RED\n").unwrap();
    fs::write(s.0.join(".git/info/exclude"), "build/\n").unwrap();
    let l = Scratch::new();
    fs::create_dir_all(l.0.join("plans")).unwrap();
    fs::write(l.0.join("plans/p.md"), "# P\n").unwrap();
    let sdd = l.0.join(".superpowers/sdd");
    let o = Command::new(env!("CARGO_BIN_EXE_regesta")).args(["init", "plans/p.md", "--dir"]).arg(&sdd).current_dir(&l.0).output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    fs::write(sdd.join("p/gate.json"), cfg).unwrap();
    (s, base, l, sdd.join("p"))
}

/// Seen 2026-11-04: the `package` check named the plan relative to the plan's repo, so
/// Task 7's gate in another repo failed `no such plan file`; the controller wrote a second gate.json for it.
#[test]
fn a_check_gets_the_plans_absolute_path_and_the_scratch_directory() {
    let cfg = r#"{"scratch": "build/s-task-{task}", "checks": [
        {"name": "plan", "cmd": "test -f {plan} && echo {plan}", "show": "last-line"},
        {"name": "red", "cmd": "test -s {scratch}/red.log"}]}"#;
    let (s, base, l, ws) = red_log_world("s-task-t1", cfg);
    let o = gate(&s.0, &["--base", &base, "--dir", ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    assert!(out(&o).contains(&format!("plan {} · red ok", l.0.join("plans/p.md").display())), "{}", out(&o));
    assert!(!err(&o).contains("does not exist in"), "{}", err(&o));
}

#[test]
fn a_check_that_names_scratch_needs_gate_json_to_set_it() {
    let (s, base, _l, ws) = red_log_world("s-task-t1", r#"{"checks": [{"name": "red", "cmd": "test -s {scratch}/red.log"}]}"#);
    let o = gate(&s.0, &["--base", &base, "--dir", ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains("check red names {scratch}, and the config sets no \"scratch\""), "{}", err(&o));
}

/// Seen 2026-10-28: a gate.json copied between plans tested `m4ew-task-N` in the plan
/// whose logs were in `m4j-task-N`, and gave a false `red FAIL` on a task whose log existed.
#[test]
fn a_check_path_whose_directory_is_not_there_warns() {
    let cfg = r#"{"scratch": "build/m4ew-task-{task}", "checks": [{"name": "red", "cmd": "case '{task}' in final) exit 0;; esac; test -s {scratch}/red.log"}]}"#;
    let (s, base, _l, ws) = red_log_world("m4j-task-t1", cfg);
    let o = gate(&s.0, &["--base", &base, "--dir", ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    let want = format!("regesta: gate: check red names build/m4ew-task-t1/red.log, and build/m4ew-task-t1 does not exist in {}", s.0.display());
    assert!(err(&o).contains(&want), "want {want:?} in: {}", err(&o));
}
