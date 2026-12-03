//! End to end: `regesta replay` over a synthetic workspace, its pairing (a note, a position, a round), its rows by
//! kind, the `--against` filter with a stub binary, and the proof that it writes nothing (the workspace and the temp
//! directory).

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

struct World {
    root: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A review text with the three sections and c, i and m findings.
fn review(c: usize, i: usize, m: usize) -> String {
    let section = |name: &str, n: usize| {
        let body = if n == 0 { "None.\n".to_string() } else { (1..=n).map(|k| format!("- {name} finding {k}.\n")).collect() };
        format!("#### {name}\n\n{body}\n")
    };
    format!("### Review\n\n{}{}{}", section("Critical", c), section("Important", i), section("Minor", m))
}

fn record(task: &str, c: u64, i: u64, m: u64, note: &str) -> String {
    format!(
        "{{\"ts\":\"2026-01-01T00:00:00Z\",\"kind\":\"review\",\"task\":\"{task}\",\"verdict\":\"fix\",\"critical\":{c},\"important\":{i},\"minor\":{m},\"note\":\"{note}\"}}\n"
    )
}

fn fix(task: &str, round: u64, addressed: u64, open: u64) -> String {
    format!(
        "{{\"ts\":\"2026-01-01T00:00:00Z\",\"kind\":\"fix\",\"task\":\"{task}\",\"round\":{round},\"addressed\":{addressed},\"open\":{open},\"commits\":\"a..b\"}}\n"
    )
}

impl World {
    fn new() -> World {
        let root = std::env::temp_dir().join(format!("regesta-replay-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("tmp")).unwrap();
        let ws = root.join("sdd/2026-01-01-toy");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(root.join("sdd/2026-01-01-plans")).unwrap(); // no progress.jsonl: not a workspace
        let records = [
            record("1", 0, 1, 2, ""),
            // names a re-review file: not a position slot for task 1's reviews
            record("1", 9, 9, 9, "re-review round 1 clean (task-1-rereview-1.md)"),
            record("7a", 0, 2, 0, ""),
            record("1", 0, 0, 1, ""),
            record("3", 0, 0, 0, ""),
            record("5", 0, 0, 9, ""),
            record("5", 0, 0, 4, "findings in task-5-review.md (reviewer wrote it)"),
            // re-reviews pair by the round the record states, the latest record of a round winning
            fix("1", 2, 0, 5),
            fix("1", 1, 1, 0),
            fix("1", 2, 2, 2),
            fix("final-fix", 1, 1, 0),
        ];
        fs::write(ws.join("progress.jsonl"), records.concat()).unwrap();
        for (name, text) in [
            ("task-1-review.md", review(0, 1, 2)),
            ("task-1-review-2.md", review(0, 0, 1)),
            ("task-1-rereview-1.md", "### Re-review\n\n1. The bounds check. ADDRESSED.\n".to_string()),
            (
                "task-1-rereview-2.md",
                "### Re-review\n\n1. A. ADDRESSED.\n2. B. ADDRESSED.\n3. C. NOT ADDRESSED.\n\n### New Breakage\n\n- Important: D breaks.\n".to_string(),
            ),
            ("task-final-rereview-1.md", "### Re-review\n\n1. X. ADDRESSED.\n".to_string()),
            ("task-7a-review.md", review(0, 2, 0)),
            ("task-2-review.md", review(0, 0, 1)),
            ("task-3-review.md", "Looks fine to me.\n".to_string()),
            ("task-5-review.md", review(0, 0, 4)),
            // not reviews, though each holds a readable review text
            ("task-1-reviewer-prompt.md", review(0, 0, 0)),
            ("task-1-rereview-1-prompt.md", review(0, 0, 0)),
            ("task-1-security-review.md", review(0, 0, 0)),
            ("task-1-review-probes", review(0, 0, 0)),
            ("task-14-final-review.md", review(0, 0, 0)),
            ("task-1-findings-r1.md", review(0, 0, 0)),
        ] {
            fs::write(ws.join(name), text).unwrap();
        }
        World { root }
    }

    fn ws(&self) -> String {
        self.root.join("sdd/2026-01-01-toy").to_string_lossy().into_owned()
    }

    fn pat(&self) -> String {
        format!("{}/sdd/*", self.root.display())
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_regesta"));
        c.args(args).env_remove("REGESTA_PLAN").env("TMPDIR", self.root.join("tmp")).env("GIT_CEILING_DIRECTORIES", &self.root).current_dir(&self.root);
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn script(&self, name: &str, body: &str) -> String {
        let path = self.root.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// A binary that reads like this build except for `task-7a-review.md`, and names itself `regesta stub`.
    fn stub(&self) -> String {
        self.script(
            "stub",
            &format!(
                "case \"$1\" in\n--version) echo 'regesta stub'; exit 0;;\nreview) case \"$4\" in *task-7a-review.md) echo 'recorded: review 7a fix (critical 0, important 9, minor 0)'; exit 0;; esac;;\nesac\nexec '{}' \"$@\"\n",
                env!("CARGO_BIN_EXE_regesta")
            ),
        )
    }

    /// Every file under `sdd/`, with its bytes.
    fn state(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(d: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for e in fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() { walk(&p, out) } else { out.insert(p.clone(), fs::read(&p).unwrap()); }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.root.join("sdd"), &mut out);
        out
    }

    fn tmp_left(&self) -> Vec<String> {
        fs::read_dir(self.root.join("tmp")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()
    }
}

fn stdout(o: &Output) -> String {
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

const SUMMARY: &str = "review: 4 of 6 match (1 no record, 1 unread); re-review: 3 of 3 match (0 no record, 0 unread)";

#[test]
fn each_file_pairs_with_its_record_by_note_position_or_round_and_other_task_files_are_skipped() {
    let w = World::new();
    let ws = w.ws();
    let out = stdout(&w.run(&["replay", "--workspaces", &w.pat()]));
    let unread = "unread (regesta: cannot read the hand-back's critical, important, minor heading(s); nothing stored or recorded: pass --critical N (and the other counts) by hand)";
    let want = [
        format!("{ws}\ttask-1-rereview-1.md\tre-review\tby round\t1/0\t1/0\tyes"),
        format!("{ws}\ttask-1-rereview-2.md\tre-review\tby round\t2/2\t2/2\tyes"),
        format!("{ws}\ttask-1-review-2.md\treview\tby position\t0/0/1\t0/0/1\tyes"),
        format!("{ws}\ttask-1-review.md\treview\tby position\t0/1/2\t0/1/2\tyes"),
        format!("{ws}\ttask-2-review.md\treview\tby position\t0/0/1\tnone\t-"),
        format!("{ws}\ttask-3-review.md\treview\tby position\t{unread}\t0/0/0\t-"),
        format!("{ws}\ttask-5-review.md\treview\tby note\t0/0/4\t0/0/4\tyes"),
        format!("{ws}\ttask-7a-review.md\treview\tby position\t0/2/0\t0/2/0\tyes"),
        format!("{ws}\ttask-final-rereview-1.md\tre-review\tby round\t1/0\t1/0\tyes"),
        SUMMARY.to_string(),
    ];
    assert_eq!(out.lines().collect::<Vec<_>>(), want, "{out}");
}

/// 0.26.0: a re-review that gives only its line-1 counts is stored and read with no addressed count. Its row says so
/// with the build's `read:` line, not "no `next: regesta fix` line": that line is there, with `<n>`.
#[test]
fn a_line_1_re_review_is_unread_with_its_read_line() {
    let w = World::new();
    fs::write(Path::new(&w.ws()).join("task-1-rereview-3.md"), "Critical 0, Important 0, Minor 0. Verdict: clean.\n").unwrap();
    let out = stdout(&w.run(&["replay", "--workspaces", &w.pat()]));
    let row = format!("{}\ttask-1-rereview-3.md\tre-review\tby round\tunread (read: Critical 0, Important 0, Minor 0, and no finding verdicts, so the addressed count is not stated)\tnone\t-", w.ws());
    assert!(out.lines().any(|l| l == row), "{out}");
}

#[test]
fn a_quoted_tilde_glob_names_the_home_directory() {
    let w = World::new();
    let o = w.cmd(&["replay", "--workspaces", "~/sdd/*"]).env("HOME", &w.root).output().unwrap();
    assert!(stdout(&o).ends_with(&format!("{SUMMARY}\n")), "{}", stdout(&o));
}

#[test]
fn deferred_plans_takes_a_quoted_tilde_glob() {
    let w = World::new();
    fs::create_dir(w.root.join("plans")).unwrap();
    fs::write(w.root.join("plans/toy.md"), "# Toy plan\n").unwrap();
    stdout(&w.run(&["init", "plans/toy.md", "--dir", "ledgers"]));
    let o = w.cmd(&["deferred", "--plans", "~/plans/*.md", "--dir", "ledgers"]).env("HOME", &w.root).output().unwrap();
    assert_eq!(stdout(&o), format!("## Toy plan ({}/plans/toy.md)\n\n(no deferrals)\n", w.root.display()));
}

#[test]
fn against_lists_only_the_rows_whose_two_readings_differ() {
    let w = World::new();
    let out = stdout(&w.run(&["replay", "--workspaces", &w.pat(), "--against", &w.stub()]));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], format!("{}\ttask-7a-review.md\treview\t0/9/0 -> 0/2/0\trecorded 0/2/0", w.ws()), "{out}");
    assert_eq!(lines[1], "regesta stub: review: 3 of 6 match (1 no record, 1 unread); re-review: 3 of 3 match (0 no record, 0 unread)", "{out}");
    assert!(lines[2].starts_with("regesta ") && lines[2].ends_with(&format!(": {SUMMARY}")), "{out}");
    assert_eq!(lines[3], "1 of 9 rows changed (regesta stub -> this build)", "{out}");
    assert_eq!(lines.len(), 4, "{out}");
    let json: serde_json::Value = serde_json::from_str(&stdout(&w.run(&["replay", "--workspaces", &w.pat(), "--against", &w.stub(), "--json"]))).unwrap();
    assert_eq!(json["rows"].as_array().unwrap().len(), 9);
    assert_eq!(json["rows"][0]["kind"], "re-review");
    assert_eq!(json["rows"][0]["pairing"], "by round");
    assert_eq!(json["changed"], 1);
    assert_eq!(json["against"]["review"]["match"], 3);
    assert_eq!(json["this"]["re-review"]["match"], 3);
}

/// A build from before 0.28.0 names itself `ledger` and prints `next: ledger fix …`; it is still a build to read against.
#[test]
fn a_build_from_before_the_rename_is_read_against_and_agrees() {
    let w = World::new();
    let old = w.script(
        "old",
        &format!(
            "case \"$1\" in\n--version) echo 'ledger 0.27.0 (stub)'; exit 0;;\nesac\nexec '{}' \"$@\" | sed 's/^next: regesta fix /next: ledger fix /'\n",
            env!("CARGO_BIN_EXE_regesta")
        ),
    );
    let out = stdout(&w.run(&["replay", "--workspaces", &w.pat(), "--against", &old]));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert!(lines[0].starts_with("ledger 0.27.0 (stub): review: 4 of 6 match"), "{out}");
    assert_eq!(lines[2], "0 of 9 rows changed (ledger 0.27.0 (stub) -> this build)", "{out}");
}

#[test]
fn a_relative_against_path_reads_from_where_it_was_given() {
    let w = World::new();
    w.stub();
    let out = stdout(&w.run(&["replay", "--workspaces", &w.pat(), "--against", "./stub"]));
    assert!(out.ends_with("1 of 9 rows changed (regesta stub -> this build)\n"), "{out}");
}

#[test]
fn an_against_program_that_is_not_a_regesta_build_is_refused() {
    let w = World::new();
    for bin in ["/usr/bin/false".to_string(), w.script("garbage", "echo garbage\nexit 3\n"), w.script("other", "echo other 1.0\n"), w.script("broken", "echo 'regesta 9.9.9'\nexit 3\n")] {
        let o = w.run(&["replay", "--workspaces", &w.pat(), "--against", &bin]);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{bin}: {err}");
        assert!(err.contains("is not a regesta build"), "{bin}: {err}");
        assert!(o.stdout.is_empty(), "{bin}");
    }
}

#[test]
fn an_empty_workspaces_value_is_refused() {
    let w = World::new();
    let o = w.run(&["replay", "--workspaces", "", "--dir", &format!("{}/sdd", w.root.display())]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{err}");
    assert!(err.contains("--workspaces is empty"), "{err}");
    assert!(o.stdout.is_empty());
}

#[test]
fn replay_writes_nothing_and_leaves_no_scratch_behind() {
    let w = World::new();
    let before = w.state();
    stdout(&w.run(&["replay", "--workspaces", &w.pat()]));
    stdout(&w.run(&["replay", "--workspaces", &w.pat(), "--against", &w.stub()]));
    assert_eq!(w.state(), before, "the workspace changed");
    assert_eq!(w.tmp_left(), Vec::<String>::new(), "a scratch workspace was left in TMPDIR");
    // a reader that closed its end of the pipe: the run stops quietly and still removes its scratch
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let o = w.cmd(&["replay", "--workspaces", &w.pat()]).stdout(writer).output().unwrap();
    assert!(o.stderr.is_empty(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(w.tmp_left(), Vec::<String>::new(), "a scratch workspace was left after a closed pipe");
    assert_eq!(w.state(), before);
}

/// `replay` over one more workspace, `<root>/other/ws`, with these records and files; its rows without the workspace.
fn other_ws(w: &World, records: &[String], files: &[(&str, String)]) -> Vec<String> {
    let ws = w.root.join("other/ws");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("progress.jsonl"), records.concat()).unwrap();
    for (name, text) in files {
        fs::write(ws.join(name), text).unwrap();
    }
    let out = stdout(&w.run(&["replay", "--workspaces", &format!("{}/other/*", w.root.display())]));
    out.lines().map(|l| l.split_once('\t').map_or(l, |(_, rest)| rest).to_string()).collect()
}

fn retract(ts: &str, kind: &str) -> String {
    format!("{{\"ts\":\"2026-01-02T00:00:00Z\",\"kind\":\"retract\",\"target_ts\":\"{ts}\",\"target_kind\":\"{kind}\",\"reason\":\"wrong\"}}\n")
}

#[test]
fn a_retracted_record_is_absent_as_for_every_other_reader() {
    let w = World::new();
    let first = record("1", 0, 7, 7, "").replace("00:00:00Z", "00:00:01Z");
    let wrong_fix = fix("1", 1, 9, 9).replace("00:00:00Z", "00:00:04Z");
    let rows = other_ws(
        &w,
        &[first, retract("2026-01-01T00:00:01Z", "review"), record("1", 0, 1, 0, ""), fix("1", 1, 1, 0), wrong_fix, retract("2026-01-01T00:00:04Z", "fix")],
        &[("task-1-review.md", review(0, 1, 0)), ("task-1-rereview-1.md", "### Re-review\n\n1. A. ADDRESSED.\n".to_string())],
    );
    assert_eq!(rows[0], "task-1-rereview-1.md\tre-review\tby round\t1/0\t1/0\tyes", "{rows:?}");
    assert_eq!(rows[1], "task-1-review.md\treview\tby position\t0/1/0\t0/1/0\tyes", "{rows:?}");
}

#[test]
fn a_record_that_a_note_gives_to_one_file_is_not_a_position_for_another() {
    let w = World::new();
    let rows = other_ws(
        &w,
        &[record("8", 0, 0, 3, "findings in task-8-review-2.md"), record("8", 0, 0, 1, "")],
        &[("task-8-review.md", review(0, 0, 1)), ("task-8-review-2.md", review(0, 0, 3))],
    );
    assert_eq!(rows[0], "task-8-review-2.md\treview\tby note\t0/0/3\t0/0/3\tyes", "{rows:?}");
    assert_eq!(rows[1], "task-8-review.md\treview\tby position\t0/0/1\t0/0/1\tyes", "{rows:?}");
}
