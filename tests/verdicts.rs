//! End to end: `regesta deferred --verdicts` reads the `D<n>: <verdict> — <why> (<file:line>)` lines of review files
//! (synthetic here) and prints, feeds to the board, or records what settles each deferral.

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

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

impl World {
    /// A ledger with five deferrals.
    fn new() -> World {
        let root = std::env::temp_dir().join(format!("regesta-verdicts-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("plan.md"), "# Plan\n\nBody.\n").unwrap();
        let w = World { ws: root.join("sdd/plan"), root };
        let o = w.run(&["init", "plan.md", "--dir", w.root.join("sdd").to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(0), "{}", text(&o));
        for d in ["the alpha test checks only types", "beta copies a tail", "gamma races a save", "delta names a gone helper", "epsilon has no test"] {
            assert_eq!(w.rg(&["defer", d]).status.code(), Some(0));
        }
        w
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

    fn rg(&self, args: &[&str]) -> Output {
        let mut a = args.to_vec();
        a.extend(["--dir", self.ws.to_str().unwrap()]);
        self.run(&a)
    }

    fn review(&self, name: &str, body: &str) -> String {
        let p = self.root.join(name);
        fs::write(&p, body).unwrap();
        p.to_str().unwrap().to_string()
    }
}

const LANE_A: &str = "### Open deferrals\n\nLane A's only.\n\n\
D1: closed — the test now checks every field (A.swift:10)\n\
- D2: may stay — it costs time, not correctness (B.swift:20)\n\
D3: open — the race is real (C.swift:30)\n\
`D4: gone` — the helper is deleted (D.swift:40)\n\
- 5: may stay. An old-shape line that is not read.\n";
const LANE_B: &str = "## Open deferrals\n\nD1: closed - also seen by lane B (A.swift:11)\nD4: may stay — still there (D.swift:41)\nD9: closed — no such deferral (X.swift:1)\n";

#[test]
fn each_verdict_becomes_a_resolve_line_and_an_open_or_disagreed_one_settles_nothing() {
    let w = World::new();
    let (a, b) = (w.review("lane-a.md", LANE_A), w.review("lane-b.md", LANE_B));
    let o = w.rg(&["deferred", "--verdicts", &a, "--verdicts", &b]);
    let lines: Vec<String> = out(&o).lines().map(String::from).collect();
    assert_eq!(
        lines,
        [
            "regesta resolve 1 'closed: the test now checks every field (A.swift:10) [lane-a.md]; also seen by lane B (A.swift:11) [lane-b.md]'",
            "regesta resolve 2 'may stay, moved to the board at the plan close: it costs time, not correctness (B.swift:20) [lane-a.md]'",
        ],
        "{}",
        text(&o)
    );
    let err = text(&o);
    assert_eq!(o.status.code(), Some(1), "a disagreement and an unknown number fail the run: {err}");
    assert!(err.contains("D3 stays open: the race is real (C.swift:30) [lane-a.md]"), "{err}");
    assert!(err.contains("D4: the reviews disagree (lane-a.md says gone, lane-b.md says may stay); nothing settled"), "{err}");
    assert!(err.contains("D9 (lane-b.md): this ledger has 5 deferrals"), "{err}");
    assert!(err.contains("no verdict yet for 1 open deferral(s): 5"), "{err}");
    assert!(out(&w.rg(&["deferred", "--open"])).starts_with("1. "), "printing records nothing");
}

#[test]
fn board_prints_the_may_stay_items_as_board_add_reads_them() {
    let w = World::new();
    let a = w.review("lane-a.md", LANE_A);
    let o = w.rg(&["deferred", "--verdicts", &a, "--board"]);
    assert_eq!(out(&o), "2. beta copies a tail — plan-end verdict, may stay: it costs time, not correctness (B.swift:20) [lane-a.md]\n");
}

#[test]
fn apply_records_the_resolves_and_leaves_the_rest_open() {
    let w = World::new();
    let (a, b) = (w.review("lane-a.md", LANE_A), w.review("lane-b.md", LANE_B));
    let o = w.rg(&["deferred", "--verdicts", &a, "--verdicts", &b, "--apply"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    let open = out(&w.rg(&["deferred", "--open"]));
    let open: Vec<&str> = open.lines().map(|l| l.split('.').next().unwrap()).collect();
    assert_eq!(open, ["3", "4", "5"], "1 and 2 resolved; 3 is open, 4 disagreed, 5 had no verdict");
    // run again: what is resolved is skipped with a word, not refused
    let o = w.rg(&["deferred", "--verdicts", &a, "--apply"]);
    assert!(text(&o).contains("D1 is already resolved: skipped"), "{}", text(&o));
}

#[test]
fn a_line_that_starts_like_a_verdict_and_is_not_one_is_named_with_its_place() {
    let w = World::new();
    let f = w.review("bad.md", "ok\nD1: maybe — unsure (A.swift:1)\nD2: closed\nD3: closed — fine (C.swift:3)\n");
    let o = w.rg(&["deferred", "--verdicts", &f]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    let err = text(&o);
    assert!(err.contains("bad.md:2: no verdict: closed, gone, may stay or open: D1: maybe — unsure (A.swift:1)"), "{err}");
    assert!(err.contains("bad.md:3: no reason after the verdict"), "{err}");
    assert!(out(&o).contains("regesta resolve 3 'closed: fine (C.swift:3) [bad.md]'"), "the good line still prints: {err}");
}

#[test]
fn the_flags_that_do_not_belong_together_are_refused() {
    let w = World::new();
    let a = w.review("lane-a.md", LANE_A);
    assert_eq!(w.rg(&["deferred", "--verdicts", &a, "--board", "--apply"]).status.code(), Some(2));
    assert_eq!(w.rg(&["deferred", "--apply"]).status.code(), Some(2));
    assert_eq!(w.rg(&["deferred", "--verdicts", &a, "--plans", "plan.md"]).status.code(), Some(2));
}
