//! End to end: where `init` puts a ledger, and which ledger a later verb finds.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Scratch {
        let p = std::env::temp_dir().join(format!("regesta-ws-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        fs::create_dir(&p).unwrap();
        Command::new("git").args(["init", "-q"]).current_dir(&p).output().unwrap();
        Scratch(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn regesta(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_regesta")).args(args).env_remove("REGESTA_PLAN").current_dir(cwd).output().unwrap()
}
fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

/// Seen 2026-10-28: `init <ws>/plan.md --dir <ws>` put the ledger in `<ws>/plan/`,
/// so every later verb needed `--dir <ws>/plan`, and the rules and gate.json in `<ws>` were not found.
#[test]
fn a_plan_inside_its_own_dir_has_its_ledger_beside_it() {
    let s = Scratch::new();
    let ws = ".superpowers/sdd/2026-10-28-inventory";
    fs::create_dir_all(s.0.join(ws)).unwrap();
    fs::write(s.0.join(ws).join("plan.md"), "# Inventory\n").unwrap();
    let o = regesta(&s.0, &["init", &format!("{ws}/plan.md"), "--dir", ws]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(s.0.join(ws).join("progress.jsonl").is_file() && !s.0.join(ws).join("plan").exists());
    assert_eq!(err(&o), "", "no parent warning");
    // a later verb finds it by --dir alone, by --plan with --dir, and by REGESTA_PLAN with --dir
    for args in [vec!["--dir", ws], vec!["--dir", ws, "--plan", &format!("{ws}/plan.md")]] {
        let o = regesta(&s.0, &[&["rule", "R", "--why", "w", "--cost", "c"][..], &args].concat());
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", err(&o));
    }
    let o = Command::new(env!("CARGO_BIN_EXE_regesta"))
        .args(["rulings", "--dir", ws])
        .env("REGESTA_PLAN", format!("{ws}/plan.md"))
        .current_dir(&s.0)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 2, "{}", err(&o));
}

/// A ledger 0.18.0 nested under the plan's name stays the one that `--plan` finds.
#[test]
fn a_ledger_nested_before_is_still_found() {
    let s = Scratch::new();
    let ws = s.0.join("ws");
    fs::create_dir_all(ws.join("plan")).unwrap();
    fs::write(ws.join("plan.md"), "# P\n").unwrap();
    fs::write(ws.join("plan/progress.jsonl"), "{\"ts\":\"2026-10-28T12:47:33Z\",\"kind\":\"init\",\"plan\":\"ws/plan.md\"}\n").unwrap();
    let o = regesta(&s.0, &["defer", "D", "--plan", "ws/plan.md", "--dir", "ws"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(fs::read_to_string(ws.join("plan/progress.jsonl")).unwrap().contains("\"D\""));
}

/// Seen 2026-11-02: with three workspaces under `.superpowers/sdd`, every call
/// refused, and the controller put `export REGESTA_PLAN=…` before 14 commands.
#[test]
fn with_several_ledgers_the_last_init_is_the_default() {
    let s = Scratch::new();
    for p in ["a.md", "b.md"] {
        fs::write(s.0.join(p), "# P\n").unwrap();
        assert_eq!(regesta(&s.0, &["init", p]).status.code(), Some(0));
    }
    assert_eq!(fs::read_to_string(s.0.join(".superpowers/sdd/current")).unwrap(), "b\n");
    let o = regesta(&s.0, &["rule", "R1", "--why", "w", "--cost", "c"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(fs::read_to_string(s.0.join(".superpowers/sdd/b/progress.jsonl")).unwrap().contains("\"R1\""));
    assert!(err(&o).contains("the ledger the last init started (") && err(&o).contains(".superpowers/sdd/current)"), "{}", err(&o));
    // a pointer that names no ledger under the dir is the old refusal
    fs::write(s.0.join(".superpowers/sdd/current"), "gone\n").unwrap();
    let o = regesta(&s.0, &["status"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(err(&o).contains("specify --plan <plan-file> or set REGESTA_PLAN"), "{}", err(&o));
}
