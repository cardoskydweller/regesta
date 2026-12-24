//! End to end: the built `regesta findings` against synthetic review files (tests/fixtures/reviews) written in the
//! shapes that real reviewers use, and the findings files that a controller would cut from them by hand. The review
//! text of the tool's file must be the hand-made file's review text. The same checks on files from real plans are in
//! tests/private.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/reviews");


struct World {
    root: PathBuf,
    ws: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl World {
    fn new() -> World {
        let root = std::env::temp_dir().join(format!("regesta-findings-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("plan.md"), "# Plan\n\n### Task 3: Third\n\nBody.\n").unwrap();
        let w = World { ws: root.join("sdd/plan"), root };
        let o = w.run(&["init", "plan.md", "--dir", w.root.join("sdd").to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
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

    fn findings(&self, task: &str, review: &str, extra: &[&str]) -> Output {
        let path = format!("{FIXTURES}/{review}");
        let mut a = vec!["findings", task, "--review", path.as_str(), "--dir", self.ws.to_str().unwrap()];
        a.extend_from_slice(extra);
        self.run(&a)
    }

    fn written(&self, task: &str, round: u32) -> String {
        fs::read_to_string(self.ws.join(format!("task-{task}-findings-r{round}.md"))).unwrap()
    }
}


fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

/// Every line the tool took from the review is a line of the controller's hand-made file.
fn same_review_text(task: &str, review: &str, hand: &str, minors: &str) {
    let w = World::new();
    let o = if minors.is_empty() { w.findings(task, review, &[]) } else { w.findings(task, review, &["--minor", minors]) };
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let hand = fs::read_to_string(format!("{FIXTURES}/{hand}")).unwrap();
    let hand_lines: Vec<&str> = hand.lines().collect();
    let made = w.written(task, 1);
    let mut checked = 0;
    for l in made.lines().skip(1).filter(|l| !l.trim().is_empty() && !l.starts_with("#### Minors ruled")) {
        assert!(hand_lines.contains(&l), "{review}: not in the hand-made file: {l}");
        checked += 1;
    }
    assert!(checked > 4, "{review}: only {checked} lines compared");
    assert!(made.starts_with(&format!("# Task {task}, fix round 1 — findings (from `{review}`)\n\n#### Important")), "{made}");
}

#[test]
fn a_numbered_review_with_no_minor_chosen_matches_the_hand_made_file() {
    same_review_text("2", "review-numbered.md", "review-numbered-findings.md", "");
}

#[test]
fn a_numbered_review_with_all_five_minors_chosen_matches() {
    same_review_text("3", "review-numbered.md", "review-numbered-all-minors-findings.md", "1,2,3,4,5");
}

#[test]
fn minors_that_start_with_code_are_chosen_by_position() {
    same_review_text("4", "review-bullets.md", "review-bullets-findings.md", "1,3,4");
}

#[test]
fn labelled_minors_are_chosen_by_position() {
    same_review_text("5", "review-labelled.md", "review-labelled-findings.md", "1,2,4");
}

#[test]
fn paragraph_findings_and_plain_bullets_after_labelled_minors_are_counted_and_cut() {
    same_review_text("6", "review-paragraphs.md", "review-paragraphs-findings.md", "1,3,5,6,7");
}

#[test]
fn a_minor_is_chosen_by_position_and_by_its_label_once() {
    let w = World::new();
    // The Minors are "- **M1. ...", "M2" ... in order: position 4 and label M4 are one item.
    assert_eq!(w.findings("5", "review-labelled.md", &["--minor", "4,4"]).status.code(), Some(0));
    let made = w.written("5", 1);
    assert_eq!(made.matches("**M4. A stop request can lose").count(), 1, "{made}");
    assert!(!made.contains("**M3. "), "{made}");
}

#[test]
fn the_rulings_follow_the_findings_verbatim_and_the_next_command_is_printed() {
    let w = World::new();
    let path = format!("{FIXTURES}/review-numbered.md");
    let mut c = Command::new(env!("CARGO_BIN_EXE_regesta"))
        .args(["findings", "2", "--review", &path, "--rulings", "-", "--dir", w.ws.to_str().unwrap()])
        .current_dir(&w.root)
        .env("GIT_CEILING_DIRECTORIES", &w.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(b"Take option A.\n\n  Indented stays.\n").unwrap();
    let o = c.wait_with_output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    let file = w.ws.join("task-2-findings-r1.md");
    assert!(out.contains(&format!("next: regesta rounds 2 --findings {} --round 1", file.display())), "{out}");
    assert!(w.written("2", 1).ends_with("#### The controller's rulings\n\nTake option A.\n\n  Indented stays.\n"));
}

/// Seen 2026-12-02: four fix rounds were driven by hand while `rounds` existed, because
/// this line named `fix-prompt`. The `rounds` line comes first, with the same findings file and round, and the
/// by-hand path stays as the line after it.
#[test]
fn the_next_line_names_rounds_first_and_fix_prompt_by_hand_second() {
    let w = World::new();
    let o = w.findings("2", "review-numbered.md", &["--round", "4"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let file = w.ws.join("task-2-findings-r4.md");
    let out = text(&o);
    let lines: Vec<&str> = out.lines().collect();
    let at = lines.iter().position(|l| l.starts_with("next:")).unwrap_or_else(|| panic!("no next line: {out}"));
    let d = w.ws.display();
    assert_eq!(lines[at], format!("next: regesta rounds 2 --findings {} --round 4 --dir {d}", file.display()), "{out}");
    assert_eq!(lines[at + 1], format!("or by hand: regesta fix-prompt 2 --findings {} --round 4 --dir {d}", file.display()), "{out}");
    assert_eq!(lines.len(), at + 2, "{out}");
}

/// `rounds final` (0.29.0) runs the final fix wave too, so its line comes first, as for a task.
#[test]
fn the_final_fix_wave_names_rounds_final_first() {
    let w = World::new();
    let o = w.findings("final", "review-numbered.md", &[]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let out = text(&o);
    let file = w.ws.join("task-final-findings-r1.md");
    assert!(out.contains(&format!("next: regesta rounds final --findings {} --round 1", file.display())), "{out}");
    assert!(out.contains(&format!("or by hand: regesta fix-prompt final --findings {} --round 1", file.display())), "{out}");
}

#[test]
fn the_round_follows_the_tasks_last_fix_record() {
    let w = World::new();
    for a in [
        vec!["dispatch", "3", "--model", "m", "--worktree", "/nowhere", "--base", "root"],
        vec!["done", "3", "--commit", "abc"],
        vec!["fix", "3", "--round", "1", "--addressed", "1", "--open", "0", "--commits", "a..b"],
    ] {
        let mut a = a;
        a.extend(["--dir", w.ws.to_str().unwrap()]);
        assert_eq!(w.run(&a).status.code(), Some(0));
    }
    assert_eq!(w.findings("3", "rereview-new-breakage.md", &[]).status.code(), Some(0));
    assert!(w.ws.join("task-3-findings-r2.md").exists());
}

#[test]
fn refusals() {
    let w = World::new();
    let o = w.findings("5", "review-labelled.md", &["--minor", "9"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(text(&o).contains("lists 6 Minor item(s)"), "{}", text(&o));
    assert!(!w.ws.join("task-5-findings-r1.md").exists());

    assert_eq!(w.findings("5", "review-labelled.md", &[]).status.code(), Some(0));
    let o = w.findings("5", "review-labelled.md", &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("task-5-findings-r1.md exists"), "{}", text(&o));

    for clean in ["rereview-clean-numbered.md", "rereview-clean-minors.md", "rereview-clean-sections.md", "rereview-clean-bold.md"] {
        let o = w.findings("9", clean, &[]);
        assert_eq!(o.status.code(), Some(1), "{clean}: {}", text(&o));
        assert!(text(&o).contains("nothing to fix"), "{clean}: {}", text(&o));
    }
    assert!(!w.ws.join("task-9-findings-r1.md").exists());

    let o = w.findings("9", "rereview-new-breakage.md", &["--minor", "1"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
}

#[test]
fn a_re_review_yields_its_open_and_new_findings() {
    let w = World::new();
    let take = |task: &str, file: &str| {
        let o = w.findings(task, file, &[]);
        assert_eq!(o.status.code(), Some(0), "{file}: {}", text(&o));
        w.written(task, 1)
    };
    let t = take("41", "rereview-open.md");
    assert!(t.contains("Important 1: a read has no deadline** — NOT ADDRESSED"), "{t}");
    assert!(t.contains("New Important: on a 32-bit host"), "{t}");
    assert!(!t.contains("ADDRESSED.\n"), "{t}");
    assert!(take("42", "rereview-minor.md").contains("No test pins the refusal text"));
    let t = take("43", "rereview-new-breakage.md");
    assert!(t.contains("drops a row's unit column"), "{t}");
    let t = take("44", "rereview-reopened.md");
    assert!(t.contains("**Important, `queue.rs:204-209`") && t.contains("fn on_done(j: &Job) { caption(j.is_active()) }"), "{t}");
    assert!(!t.contains("The implementer is right here"), "{t}");
    let t = take("45", "rereview-labelled.md");
    assert!(t.contains("N1"), "{t}");
}

#[test]
fn list_numbers_the_minors_as_minor_does_and_writes_nothing() {
    let w = World::new();
    let o = w.findings("5", "review-labelled.md", &["--list"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let out = text(&o);
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].starts_with("Critical ") && lines[0].ends_with("Minor 6"), "{out}");
    assert_eq!(lines.len(), 7, "{out}");
    assert!(lines[1].starts_with("1. ") && lines[6].starts_with("6. ") && lines.iter().all(|l| l.chars().count() <= 163), "{out}");
    assert!(!w.ws.exists() || fs::read_dir(&w.ws).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with("task-5-findings")));
}

#[test]
fn list_refuses_the_flags_that_write_and_says_so_for_a_re_review() {
    let w = World::new();
    for f in [["--minor", "1"], ["--rulings", "x"], ["--round", "1"]] {
        let o = w.findings("5", "review-labelled.md", &["--list", f[0], f[1]]);
        assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    }
    let o = w.findings("3", "rereview-new-breakage.md", &["--list"]);
    assert_eq!((o.status.code(), text(&o).trim()), (Some(0), "no Minor section"));
}

// ---- 0.18.0: several reviews, security reviews, review --handback, agent (2026-11-04) ----

#[test]
fn a_final_review_and_a_security_review_make_one_file_labelled_by_source() {
    let w = World::new();
    let (a, b) = (format!("{FIXTURES}/review-final.md"), format!("{FIXTURES}/review-security.md"));
    let o = w.run(&["findings", "final", "--review", &a, "--review", &b, "--minor", "review-final.md:1,2", "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("review-security.md: security findings L1, L2, L3, L4"), "{}", text(&o));
    let f = w.written("final", 1);
    let at = |needle: &str| f.find(needle).unwrap_or_else(|| panic!("{needle} missing:\n{f}"));
    assert!(at("## From review-final.md") < at("**I1. A refusal's marker") && at("**I1.") < at("- **M1.") && at("- **M2.") < at("## From review-security.md"));
    assert!(at("## From review-security.md") < at("**L1. A newline") && at("**L3.") < at("**L4."));
    assert!(!f.contains("- **M3.") && !f.contains("**Info.") && !f.contains("Checked and clean"), "{f}");
    assert!(f.ends_with("asks for one\".\n"), "L4 ends at the next bold lead:\n{f}");
}

#[test]
fn a_minor_with_several_reviews_names_its_review() {
    let w = World::new();
    let (a, b) = (format!("{FIXTURES}/review-final.md"), format!("{FIXTURES}/review-security.md"));
    let o = w.run(&["findings", "final", "--review", &a, "--review", &b, "--minor", "1", "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(text(&o).contains("--minor <review>:1"), "{}", text(&o));
    let o = w.run(&["findings", "final", "--review", &a, "--review", &b, "--minor", "other.md:1", "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(!w.ws.join("task-final-findings-r1.md").exists());
}

#[test]
fn a_security_review_by_headings_yields_each_labelled_finding_and_no_info() {
    let w = World::new();
    assert_eq!(w.findings("sec", "review-security-headings.md", &[]).status.code(), Some(0));
    let f = w.written("sec", 1);
    let heads: Vec<&str> = f.lines().filter(|l| l.starts_with("## ")).map(|l| &l[3..5]).collect();
    assert_eq!(heads, ["H1", "M1", "M2", "L1", "L2", "L3"]);
    assert!(!f.contains("## I1") && !f.contains("Checked and sound"), "{f}");
}


fn jsonl(w: &World) -> Vec<String> {
    fs::read_to_string(w.ws.join("progress.jsonl")).unwrap().lines().map(String::from).collect()
}

fn piped(w: &World, args: &[&str], stdin: &str) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_regesta"))
        .args(args)
        .args(["--dir", w.ws.to_str().unwrap()])
        .env_remove("REGESTA_PLAN")
        .env("GIT_CEILING_DIRECTORIES", &w.root)
        .current_dir(&w.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A command that exits before it reads its stdin closes the pipe; its output is still the verdict.
    if let Err(e) = c.stdin.take().unwrap().write_all(stdin.as_bytes()) {
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
    }
    c.wait_with_output().unwrap()
}


#[test]
fn a_review_hand_back_is_stored_counted_and_recorded() {
    let w = World::new();
    let review = fs::read_to_string(format!("{FIXTURES}/review-numbered.md")).unwrap();
    let o = piped(&w, &["review", "10", "--handback", "-"], &review);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert_eq!(fs::read_to_string(w.ws.join("task-10-review.md")).unwrap(), review);
    let last = jsonl(&w).pop().unwrap();
    assert!(last.contains(r#""kind":"review","task":"10","verdict":"fix","critical":0,"important":2,"minor":5"#), "{last}");
    // a different hand-back (the reviewer's summary) is not stored: the file is the review, and its counts are recorded
    let o = piped(&w, &["review", "10", "--handback", "-"], "Critical 5, Important 5, Minor 5. See the file.");
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("a different hand-back is not stored"), "{}", text(&o));
    assert_eq!(fs::read_to_string(w.ws.join("task-10-review.md")).unwrap(), review);
    let last = jsonl(&w).pop().unwrap();
    assert!(last.contains(r#""critical":0,"important":2,"minor":5"#), "{last}");
}

#[test]
fn a_prose_hand_back_with_no_file_is_counted_from_its_line() {
    let w = World::new();
    let o = piped(&w, &["review", "10", "--handback", "-"], "**Needs fixes.** Critical 1, Important 1, Minor 8.\n\nThe file has it all.");
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let last = jsonl(&w).pop().unwrap();
    assert!(last.contains(r#""verdict":"fix","critical":1,"important":1,"minor":8"#), "{last}");
    // prose that names only some of the three is still refused
    let o = piped(&w, &["review", "11", "--handback", "-"], "Critical 1 and two minors.");
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
}

#[test]
fn a_re_review_with_commits_records_its_rounds_fix() {
    let w = World::new();
    let rr = "### Finding Verdicts\n\n- **I1: x.** ADDRESSED.\n- **I2: y.** NOT ADDRESSED.\n\n### New Breakage in the Fix Diff\n\n- **Important: z.**\n- Minor: w.\n";
    let args = ["review", "10", "--handback", "-", "--round", "2", "--commits", "aaaaaaa..bbbbbbb1234"];
    let gate = |result: &str| {
        let mut f = fs::OpenOptions::new().append(true).open(w.ws.join("progress.jsonl")).unwrap();
        writeln!(f, r#"{{"ts":"2026-11-06T00:00:00Z","kind":"gate","task":"10","base":"aaaaaaa","head":"bbbbbbb","result":"{result}","commits":1}}"#).unwrap();
    };
    // no gate passed at the head: the fixer's word is not enough, nothing is recorded
    let n = jsonl(&w).len();
    let o = piped(&w, &args, rr);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("no passing gate of task 10 at bbbbbbb1234"), "{}", text(&o));
    gate("fail");
    assert_eq!(piped(&w, &args, rr).status.code(), Some(1));
    assert_eq!(jsonl(&w).len(), n + 1);
    gate("pass");
    let o = piped(&w, &args, rr);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("recorded: fix 10 round 2 (addressed 1, open 2, aaaaaaa..bbbbbbb1234)"), "{}", text(&o));
    let last = jsonl(&w).pop().unwrap();
    assert!(last.contains(r#""kind":"fix","task":"10","round":2,"addressed":1,"open":2,"commits":"aaaaaaa..bbbbbbb1234""#), "{last}");
    assert_eq!(piped(&w, &["review", "10", "--handback", "-", "--commits", "a..b"], rr).status.code(), Some(2));
}

#[test]
fn gate_max_fails_refuses_once_the_failures_since_the_last_pass_reach_it() {
    let w = World::new();
    let rec = |result: &str| {
        let mut f = fs::OpenOptions::new().append(true).open(w.ws.join("progress.jsonl")).unwrap();
        writeln!(f, r#"{{"ts":"2026-11-06T00:00:00Z","kind":"gate","task":"10","base":"a","head":"b","result":"{result}","commits":1}}"#).unwrap();
    };
    // two failures before a pass do not count; two after it reach --max-fails 2
    rec("fail");
    rec("fail");
    rec("pass");
    rec("fail");
    rec("fail");
    let n = jsonl(&w).len();
    let o = piped(&w, &["gate", "10", "--max-fails", "2"], "");
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("gate 10 REFUSED · 2 failing gate(s) since the last pass, the limit is 2"), "{}", text(&o));
    assert_eq!(jsonl(&w).len(), n, "a refusal records nothing");
    assert_eq!(piped(&w, &["gate", "10", "--max-fails", "0"], "").status.code(), Some(2));
}

#[test]
fn a_clean_hand_back_is_clean_and_a_minor_ruled_in_overrides_it() {
    let w = World::new();
    let clean = "### Issues\n\n#### Critical\n\nNone.\n\n#### Important\n\nNone.\n\n#### Minor\n\n- a\n- b\n";
    assert_eq!(piped(&w, &["review", "1", "--handback", "-"], clean).status.code(), Some(0));
    assert!(jsonl(&w).pop().unwrap().contains(r#""verdict":"clean","critical":0,"important":0,"minor":2"#));
    assert_eq!(piped(&w, &["review", "2", "--handback", "-", "--verdict", "fix", "--note", "minor 1 ruled in"], clean).status.code(), Some(0));
    assert!(jsonl(&w).pop().unwrap().contains(r#""verdict":"fix""#));
}

#[test]
fn a_hand_back_without_its_headings_is_refused_unless_the_counts_are_given() {
    let w = World::new();
    let o = piped(&w, &["review", "3", "--handback", "-"], "## Issues\n\nLooks fine to me.\n");
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("critical, important, minor"), "{}", text(&o));
    assert!(!w.ws.join("task-3-review.md").exists());
    let o = piped(&w, &["review", "3", "--handback", "-", "--critical", "0", "--important", "0", "--minor", "0"], "## Issues\n\nLooks fine.\n");
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(jsonl(&w).pop().unwrap().contains(r#""verdict":"clean""#));
}

#[test]
fn a_re_review_hand_back_is_stored_and_counted_and_records_nothing() {
    let w = World::new();
    let rr = fs::read_to_string(format!("{FIXTURES}/rereview-counts.md")).unwrap();
    let n = jsonl(&w).len();
    let o = piped(&w, &["review", "11", "--handback", "-", "--round", "1"], &rr);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let out = text(&o);
    assert!(out.contains("read: 3 addressed, 1 not addressed; new: 0 Critical/Important, 1 Minor"), "{out}");
    assert!(out.contains("next: regesta fix 11 --round 1 --addressed 3 --open 1 --commits <a>..<b>"), "{out}");
    assert!(w.ws.join("task-11-rereview-1.md").exists());
    assert_eq!(jsonl(&w).len(), n);
    let o = piped(&w, &["review", "11", "--handback", "-", "--round", "2"], "Looks good.\n");
    assert_eq!(o.status.code(), Some(1));
    assert!(!w.ws.join("task-11-rereview-2.md").exists());
}

#[test]
fn agents_are_recorded_after_their_launch_and_listed_by_status() {
    let w = World::new();
    let d = w.ws.to_str().unwrap();
    assert_eq!(w.run(&["dispatch", "3", "--model", "sonnet", "--worktree", "/tmp/x", "--base", "abc", "--dir", d]).status.code(), Some(0));
    assert_eq!(w.run(&["agent", "3", "implementer", "a1b2c3d4", "--dir", d]).status.code(), Some(0));
    assert_eq!(w.run(&["agent", "3", "reviewer", "e5f6a7b8", "--model", "opus", "--dir", d]).status.code(), Some(0));
    assert_eq!(w.run(&["agent", "3", "reviewer", "--dir", d]).status.code(), Some(2));
    let st = text(&w.run(&["status", "--dir", d]));
    assert!(st.contains("AGENTS\n3     implementer   a1b2c3d4 (sonnet)\n3     reviewer      e5f6a7b8 (opus)\n"), "{st}");
    let md = fs::read_to_string(w.ws.join("progress.md")).unwrap();
    assert!(md.contains("agent task=3 role=reviewer id=e5f6a7b8 model=\"opus\""), "{md}");
}

// ---- 0.21.0: the round's fix record without hand-typing ----

fn passing_gate(w: &World, task: &str, base: &str, head: &str) {
    let mut f = fs::OpenOptions::new().append(true).open(w.ws.join("progress.jsonl")).unwrap();
    writeln!(f, r#"{{"ts":"2026-11-10T00:00:00Z","kind":"gate","task":"{task}","base":"{base}","head":"{head}","result":"pass","commits":1}}"#).unwrap();
}

const RR: &str = "### Finding Verdicts\n\n- **I1: x.** ADDRESSED.\n- **I2: y.** NOT ADDRESSED.\n";

/// A full 40-character sha of one letter, as `inputs.json` names it.
fn full(c: char) -> String {
    c.to_string().repeat(40)
}

/// What `rereview-prompt` froze for this round: one `(base, head)` per repository, the prompt in the workspace, and the
/// folder's `SHA256SUMS` line for it.
fn frozen(w: &World, task: &str, round: u32, repos: &[(&str, &str)]) {
    frozen_in(w, task, round, "", repos, "the prompt\n");
}

/// The same into `<stem>-inputs<suffix>`, with `prompt` as the prompt's text there and now in the workspace.
fn frozen_in(w: &World, task: &str, round: u32, suffix: &str, repos: &[(&str, &str)], prompt: &str) {
    let name = format!("task-{task}-rereview-{round}-prompt.md");
    let dir = w.ws.join(format!("task-{task}-rereview-{round}-prompt-inputs{suffix}"));
    let _ = fs::create_dir(&dir);
    fs::write(w.ws.join(&name), prompt).unwrap();
    fs::write(dir.join(&name), prompt).unwrap();
    let o = Command::new("shasum").args(["-a", "256", &name]).current_dir(&dir).output().unwrap();
    fs::write(dir.join("SHA256SUMS"), &o.stdout).unwrap();
    let list: Vec<String> = repos.iter().map(|(b, h)| format!(r#"{{"name":"code","path":"/x","base":"{b}","head":"{h}"}}"#)).collect();
    let json = format!(r#"{{"verb":"rereview-prompt","task":"{task}","round":{round},"repos":[{}]}}"#, list.join(","));
    fs::write(dir.join("inputs.json"), json).unwrap();
}

/// The re-review of round 2 (S1): a prompt deleted and written again froze a second folder. The folder read is the one
/// whose `SHA256SUMS` holds the prompt now in the workspace; with none, nothing is recorded.
#[test]
fn the_folder_that_froze_the_prompt_now_in_the_workspace_gives_the_range() {
    let w = World::new();
    let (fb, fc, fd) = (full('b'), full('c'), full('d'));
    passing_gate(&w, "12", "aaaaaaa", "bbbbbbb");
    passing_gate(&w, "12", "bbbbbbb", "ccccccc");
    passing_gate(&w, "12", "ccccccc", "ddddddd");
    // the first run froze b..d; a rerun with other inputs froze b..c in `-2`; the first prompt is back in the workspace
    frozen_in(&w, "12", 1, "", &[(&fb, &fd)], "the first prompt\n");
    frozen_in(&w, "12", 1, "-2", &[(&fb, &fc)], "the second prompt\n");
    fs::write(w.ws.join("task-12-rereview-1-prompt.md"), "the first prompt\n").unwrap();
    let o = piped(&w, &["review", "12", "--handback", "-", "--round", "1"], RR);
    assert!(text(&o).contains(&format!("recorded: fix 12 round 1 (addressed 1, open 1, {fb}..{fd})")), "{}", text(&o));
    let w = World::new();
    passing_gate(&w, "12", "aaaaaaa", "bbbbbbb");
    passing_gate(&w, "12", "bbbbbbb", "ccccccc");
    frozen(&w, "12", 1, &[(&fb, &fc)]);
    fs::write(w.ws.join("task-12-rereview-1-prompt.md"), "a prompt no folder froze\n").unwrap();
    let n = jsonl(&w).len();
    let o = piped(&w, &["review", "12", "--handback", "-", "--round", "1"], RR);
    assert!(text(&o).contains("next: regesta fix 12 --round 1 --addressed 1 --open 1 --commits <a>..<b>"), "{}", text(&o));
    assert_eq!(jsonl(&w).len(), n);
}

/// The re-review of round 2 (S4): with no frozen range the `next:` line names no range. 0.20.1's guess by count was
/// one round late for `final` (it printed round 2's gate for round 1), and the controller types the line back.
#[test]
fn with_no_frozen_range_the_fix_line_names_no_range() {
    let w = World::new();
    passing_gate(&w, "final", "aaaaaaa", "bbbbbbb");
    passing_gate(&w, "final", "bbbbbbb", "ccccccc");
    let o = piped(&w, &["review", "final", "--handback", "-", "--round", "1"], RR);
    assert!(text(&o).contains("next: regesta fix final --round 1 --addressed 1 --open 1 --commits <a>..<b>"), "{}", text(&o));
}

/// Seen 2026-11-10: the `next: regesta fix …` line was typed back by hand five times. The
/// range the re-reviewer read holds only in its frozen prompt, so the record takes that range.
#[test]
fn a_re_review_over_its_frozen_prompt_records_the_fix_itself() {
    let w = World::new();
    let (fb, fc, fd) = (full('b'), full('c'), full('d'));
    passing_gate(&w, "12", "aaaaaaa", "bbbbbbb");
    passing_gate(&w, "12", "bbbbbbb", "ccccccc");
    frozen(&w, "12", 1, &[(&fb, &fc)]);
    let o = piped(&w, &["review", "12", "--handback", "-", "--round", "1"], RR);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains(&format!("recorded: fix 12 round 1 (addressed 1, open 1, {fb}..{fc})")), "{}", text(&o));
    assert!(!text(&o).contains("next:"), "{}", text(&o));
    let last = jsonl(&w).pop().unwrap();
    assert!(last.contains(&format!(r#""kind":"fix","task":"12","round":1,"addressed":1,"open":1,"commits":"{fb}..{fc}""#)), "{last}");
    // the same re-review again records nothing more
    let n = jsonl(&w).len();
    let o = piped(&w, &["review", "12", "--handback", "-", "--round", "1"], RR);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("already recorded"), "{}", text(&o));
    assert_eq!(jsonl(&w).len(), n);
    passing_gate(&w, "12", "ccccccc", "ddddddd");
    frozen(&w, "12", 2, &[(&fc, &fd)]);
    let o = piped(&w, &["review", "12", "--handback", "-", "--round", "2"], RR);
    assert!(text(&o).contains(&format!("recorded: fix 12 round 2 (addressed 1, open 1, {fc}..{fd})")), "{}", text(&o));
}

/// The re-review of round 2 (reviewer N1): the fixer gated twice, at b..c and c..d, and the re-reviewer was given
/// b..d. The fix record holds b..d, not the last gate's range.
#[test]
fn a_fixer_that_gated_twice_records_the_range_the_re_reviewer_read() {
    let w = World::new();
    passing_gate(&w, "12", "aaaaaaa", "bbbbbbb");
    passing_gate(&w, "12", "bbbbbbb", "ccccccc");
    passing_gate(&w, "12", "ccccccc", "ddddddd");
    frozen(&w, "12", 1, &[(&full('b'), &full('d'))]);
    let o = piped(&w, &["review", "12", "--handback", "-", "--round", "1"], RR);
    assert!(text(&o).contains(&format!("recorded: fix 12 round 1 (addressed 1, open 1, {}..{})", full('b'), full('d'))), "{}", text(&o));
}

/// No frozen prompt (every re-review before 0.21.0), a frozen head that no gate passed, or a prompt across two
/// repositories (reviewer N2): the range is not one fact the ledger holds, so nothing is recorded.
#[test]
fn only_one_frozen_repository_with_a_passing_gate_at_its_head_is_recorded() {
    let w = World::new();
    passing_gate(&w, "final", "aaaaaaa", "bbbbbbb");
    passing_gate(&w, "final", "xxxxxxx", "yyyyyyy");
    let n = jsonl(&w).len();
    let o = piped(&w, &["review", "final", "--handback", "-", "--round", "1"], RR);
    assert!(text(&o).contains("next: regesta fix final --round 1"), "no frozen prompt: {}", text(&o));
    frozen(&w, "final", 1, &[(&full('a'), &full('e'))]);
    let o = piped(&w, &["review", "final", "--handback", "-", "--round", "1"], RR);
    assert!(text(&o).contains("next: regesta fix final --round 1"), "no gate at the head: {}", text(&o));
    frozen(&w, "final", 1, &[(&full('a'), &full('b')), (&full('x'), &full('y'))]);
    let o = piped(&w, &["review", "final", "--handback", "-", "--round", "1"], RR);
    assert!(text(&o).contains("next: regesta fix final --round 1"), "two repositories: {}", text(&o));
    assert_eq!(jsonl(&w).len(), n);
}

#[test]
fn a_new_minor_or_no_gate_for_the_round_prints_the_fix_line_and_records_nothing() {
    let w = World::new();
    passing_gate(&w, "12", "aaaaaaa", "bbbbbbb");
    let n = jsonl(&w).len();
    let o = piped(&w, &["review", "12", "--handback", "-", "--round", "1"], RR);
    assert!(text(&o).contains("next: regesta fix 12 --round 1 --addressed 1 --open 1 --commits <a>..<b>"), "{}", text(&o));
    assert_eq!(jsonl(&w).len(), n);
    passing_gate(&w, "13", "aaaaaaa", "bbbbbbb");
    passing_gate(&w, "13", "bbbbbbb", "ccccccc");
    frozen(&w, "13", 1, &[(&full('b'), &full('c'))]);
    let n = jsonl(&w).len();
    let minor = format!("{RR}\n### New Breakage\n\n- Minor: a name.\n");
    let o = piped(&w, &["review", "13", "--handback", "-", "--round", "1"], &minor);
    assert!(text(&o).contains(&format!("next: regesta fix 13 --round 1 --addressed 1 --open 1 --commits {}..{}", full('b'), full('c'))), "{}", text(&o));
    assert_eq!(jsonl(&w).len(), n);
}

/// `final`'s fix wave is gated as `final` or `final-fix` (four workspaces gated `final-fix`): both pass the frozen
/// head, and a `final-fix` fix record is `final`'s round. A `final` gate before the review is
/// not the round's.
#[test]
fn a_final_round_records_over_a_final_fix_gate_and_a_final_fix_record_counts() {
    let w = World::new();
    passing_gate(&w, "final", "aaaaaaa", "79fbe57");
    passing_gate(&w, "final-fix", "79fbe57", "1e2825e");
    frozen(&w, "final", 1, &[("79fbe57aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "1e2825eaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")]);
    let o = piped(&w, &["review", "final", "--handback", "-", "--round", "1"], RR);
    assert!(text(&o).contains("recorded: fix final round 1 (addressed 1, open 1, 79fbe57aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa..1e2825eaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)"), "{}", text(&o));
    passing_gate(&w, "final", "1e2825e", "38acee4");
    // a round the final fix wave recorded as `final-fix` is the same round
    let mut f = fs::OpenOptions::new().append(true).open(w.ws.join("progress.jsonl")).unwrap();
    writeln!(f, r#"{{"ts":"2026-11-10T00:00:00Z","kind":"fix","task":"final-fix","round":2,"addressed":1,"open":0,"commits":"1e2825e..38acee4"}}"#).unwrap();
    let n = jsonl(&w).len();
    let o = piped(&w, &["review", "final", "--handback", "-", "--round", "2"], RR);
    assert!(text(&o).contains("already recorded"), "{}", text(&o));
    assert_eq!(jsonl(&w).len(), n);
}

/// A finding left NOT ADDRESSED on purpose (2026-11-10) waits for the
/// controller, as a new Minor does (a real round 1: the hand recorded open 0, the count is 2). The
/// match ignores case: "On purpose" recorded in the round-1 build (re-review of round 2).
#[test]
fn a_finding_left_on_purpose_prints_the_fix_line_and_records_nothing() {
    let w = World::new();
    passing_gate(&w, "12", "aaaaaaa", "bbbbbbb");
    passing_gate(&w, "12", "bbbbbbb", "ccccccc");
    frozen(&w, "12", 1, &[(&full('b'), &full('c'))]);
    let n = jsonl(&w).len();
    let left = [
        "### Finding Verdicts\n\n- **I1: x.** ADDRESSED.\n- **Minor 3: y.** NOT ADDRESSED (left on purpose, Minor).\n- **Minor 4: z.**\n  NOT ADDRESSED: left on purpose.\n\n### New Breakage in the Fix Diff\n\nNone.\n",
        "### Finding Verdicts\n\n- **I1: x.** ADDRESSED.\n- **Minor 3: NOT ADDRESSED.** On purpose: the controller ruled it out.\n- **Minor 4: z.** NOT ADDRESSED.\n\n### New Breakage in the Fix Diff\n\nNone.\n",
    ];
    for rr in left {
        let o = piped(&w, &["review", "12", "--handback", "-", "--round", "1"], rr);
        assert!(text(&o).contains(&format!("next: regesta fix 12 --round 1 --addressed 1 --open 2 --commits {}..{}", full('b'), full('c'))), "{}", text(&o));
        let _ = fs::remove_file(w.ws.join("task-12-rereview-1.md"));
    }
    assert_eq!(jsonl(&w).len(), n);
}

/// The review's probe 4: `review final-fix --round R` stored `task-final-fix-rereview-R.md`, which `complete` never
/// read. It is `final`'s re-review, as `rereview-prompt final-fix` is.
#[test]
fn a_final_fix_re_review_is_finals_and_complete_sees_it() {
    let w = World::new();
    let d = w.ws.to_str().unwrap();
    let o = piped(&w, &["review", "final-fix", "--handback", "-", "--round", "1"], RR);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(w.ws.join("task-final-rereview-1.md").is_file() && !w.ws.join("task-final-fix-rereview-1.md").exists());
    let o = w.run(&["complete", "final-fix", "--commits", "aaaaaaa..ccccccc", "--dir", d]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("task-final-rereview-1.md"), "{}", text(&o));
}

/// Seen 2026-11-10: `complete` ran before the round's `fix`, and the late `fix` record
/// showed the task `in-review` until a second `complete`.
#[test]
fn complete_refuses_while_a_stored_re_review_has_no_fix_record() {
    let w = World::new();
    let d = w.ws.to_str().unwrap();
    fs::write(w.ws.join("task-12-rereview-1.md"), RR).unwrap();
    let n = jsonl(&w).len();
    let o = w.run(&["complete", "12", "--commits", "aaaaaaa..ccccccc", "--dir", d]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("task-12-rereview-1.md") && text(&o).contains("regesta review 12 --handback"), "{}", text(&o));
    assert_eq!(jsonl(&w).len(), n, "nothing recorded");
    assert_eq!(w.run(&["fix", "12", "--round", "1", "--addressed", "1", "--open", "1", "--commits", "bbbbbbb..ccccccc", "--dir", d]).status.code(), Some(0));
    let o = w.run(&["complete", "12", "--commits", "aaaaaaa..ccccccc", "--dir", d]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
}

// ---- 0.23.0: a review seat's model is always on record ----

#[test]
fn a_review_seat_agent_without_a_model_is_refused_with_the_fix() {
    let w = World::new();
    let d = w.ws.to_str().unwrap();
    for role in ["reviewer", "rereviewer", "security"] {
        let o = w.run(&["agent", "3", role, "e5f6a7b8", "--dir", d]);
        assert_eq!(o.status.code(), Some(2), "{role}: {}", text(&o));
        let msg = text(&o);
        assert!(msg.contains(&format!("role {role} needs --model")) && msg.contains("regesta agent <task> <role> <id> --model <m>"), "{role}: {msg}");
    }
}

#[test]
fn a_refused_review_seat_agent_writes_nothing() {
    let w = World::new();
    let d = w.ws.to_str().unwrap();
    let (n, md) = (jsonl(&w).len(), fs::read(w.ws.join("progress.md")).unwrap());
    assert_eq!(w.run(&["agent", "3", "reviewer", "e5f6a7b8", "--dir", d]).status.code(), Some(2));
    assert_eq!(jsonl(&w).len(), n);
    assert_eq!(fs::read(w.ws.join("progress.md")).unwrap(), md, "progress.md is regenerated by a write only");
}

/// A model that is empty or only white space is no model: the seat is refused and nothing is written. `--model ""`
/// was refused already (an empty value counts as absent); `--model " "` recorded a blank model (0.23.0).
#[test]
fn a_blank_model_is_refused_for_a_review_seat_and_writes_nothing() {
    let w = World::new();
    let d = w.ws.to_str().unwrap();
    let (n, md) = (jsonl(&w).len(), fs::read(w.ws.join("progress.md")).unwrap());
    for model in ["", " ", "\t"] {
        let o = w.run(&["agent", "3", "reviewer", "e5f6a7b8", "--model", model, "--dir", d]);
        assert_eq!(o.status.code(), Some(2), "model {model:?}: {}", text(&o));
        assert_eq!(jsonl(&w).len(), n, "model {model:?}");
        assert_eq!(fs::read(w.ws.join("progress.md")).unwrap(), md, "model {model:?}");
    }
    let o = w.run(&["dispatch", "3", "--model", " ", "--worktree", "/tmp/x", "--base", "abc", "--dir", d]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert_eq!(jsonl(&w).len(), n);
}

#[test]
fn an_agent_that_is_not_a_review_seat_still_records_without_a_model() {
    let w = World::new();
    let d = w.ws.to_str().unwrap();
    for role in ["implementer", "fixer", "loop"] {
        let o = w.run(&["agent", "3", role, "a1b2c3d4", "--dir", d]);
        assert_eq!(o.status.code(), Some(0), "{role}: {}", text(&o));
    }
}

// ---- 0.24.0 ----

/// Seen 2026-11-11: a reviewer wrote `(none)` under Critical. The hand-back recorded
/// `critical 1`, and `findings` copied the section into the fixer's file.
#[test]
fn a_section_that_says_none_in_parentheses_counts_0_and_is_left_out_of_the_findings_file() {
    let w = World::new();
    let review = "### Issues\n\n#### Critical (Must Fix)\n\n(none)\n\n#### Important (Should Fix)\n\n1. `a.rs:1` a race.\n\n#### Minor (Nice to Have)\n\n_(None.)_\n\n### Assessment\n\nFix.\n";
    let o = piped(&w, &["review", "5", "--handback", "-"], review);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let last = jsonl(&w).pop().unwrap();
    assert!(last.contains(r#""verdict":"fix","critical":0,"important":1,"minor":0"#), "{last}");
    let o = w.run(&["findings", "5", "--review", w.ws.join("task-5-review.md").to_str().unwrap(), "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let made = w.written("5", 1);
    assert!(made.contains("a race") && !made.contains("none") && !made.contains("None") && !made.contains("Critical"), "{made}");
}

/// Review of 0.24.0, I1 and M1: a finding that starts with a parenthesis, or with a word that starts with `none`, is a
/// finding. It counts, and it stays in the fixer's file.
#[test]
fn a_finding_that_looks_like_none_is_counted_and_kept_in_the_findings_file() {
    let w = World::new();
    let review = "### Issues\n\n#### Critical (Must Fix)\n\n(no test covers the retry path at a.rs:4)\n\n#### Important (Should Fix)\n\n(none of the callers check the error from save() at a.rs:9)\n\n#### Minor (Nice to Have)\n\nNonexistent config path at a.rs:3 panics on start.\n\n### Assessment\n\nFix.\n";
    let o = piped(&w, &["review", "5", "--handback", "-"], review);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let last = jsonl(&w).pop().unwrap();
    assert!(last.contains(r#""critical":1,"important":1,"minor":1"#), "{last}");
    let o = w.run(&["findings", "5", "--review", w.ws.join("task-5-review.md").to_str().unwrap(), "--dir", w.ws.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let made = w.written("5", 1);
    for line in ["(no test covers the retry path at a.rs:4)", "(none of the callers check the error from save() at a.rs:9)"] {
        assert!(made.contains(line), "{line} left out: {made}");
    }
}

/// A re-review whose only counts are its line 1, shaped as six real re-reviews were:
/// "Critical N, Important N, Minor N" and the ruled items said "done". Minor 0, as five of the six: no new Minor holds
/// the record back, so only the missing addressed count does.
const LINE1: &str = "Critical 0, Important 2, Minor 0. Verdict: two items are still open.\n\n### Each ruled item\n1. **The 30 s bound** (ops/deploy:44-50): done.\n2. **put_back's order** (ops/deploy:90-94): not done.\n";

/// Seen 2026-11-15: six re-reviews written to a brief that asked for line 1 only gave their
/// counts there and no ADDRESSED verdict, and `review --round` stored none of them. Line 1 states what is still open
/// and no addressed count, so the round is stored and the fix line leaves that one number to the controller, also over
/// a frozen prompt and a passing gate.
#[test]
fn a_re_review_that_gives_only_its_line_1_counts_is_stored_and_names_the_fix_line() {
    let w = World::new();
    let (fb, fc) = (full('b'), full('c'));
    passing_gate(&w, "12", "bbbbbbb", "ccccccc");
    frozen(&w, "12", 1, &[(&fb, &fc)]);
    let n = jsonl(&w).len();
    let o = piped(&w, &["review", "12", "--handback", "-", "--round", "1"], LINE1);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("read: Critical 0, Important 2, Minor 0, and no finding verdicts, so the addressed count is not stated"), "{}", text(&o));
    assert!(text(&o).contains(&format!("next: regesta fix 12 --round 1 --addressed <n> --open 2 --commits {fb}..{fc}")), "{}", text(&o));
    assert_eq!(fs::read_to_string(w.ws.join("task-12-rereview-1.md")).unwrap(), LINE1);
    assert_eq!(jsonl(&w).len(), n, "a round with no addressed count is not recorded");
}
