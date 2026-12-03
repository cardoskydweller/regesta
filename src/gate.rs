//! `regesta gate`: the checks a controller repeats after every hand-back, as one verdict line.
//!
//! This module holds the pure parts (config, substitution, the trailer parser,
//! the verdict line); `main.rs` runs git and the checks and records the result.

use serde::Deserialize;

/// What a passing check puts in the verdict line: `ok`, its last output line, or the sum of
/// every `test result` line of `cargo test` (0.14.0: `last-line` over cargo's output showed the
/// doc-tests' `0 passed` line, the last suite, as the verdict).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Show {
    Ok,
    LastLine,
    CargoTest,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub name: String,
    pub dir: Option<String>,
    pub cmd: String,
    pub show: Show,
}

#[derive(Debug, Default, PartialEq)]
pub struct Config {
    pub trailer: bool,
    pub ports: Vec<u16>,
    pub checks: Vec<Check>,
    /// `{scratch}` in a check (0.19.0): the plan's scratch directory, set once, `{task}` filled later.
    pub scratch: Option<String>,
}

pub fn parse_config(text: &str) -> Result<Config, String> {
    let raw: RawConfig = serde_json::from_str(text).map_err(|e| format!("bad gate config: {e}"))?;
    let mut checks = Vec::new();
    for c in raw.checks {
        let show = match c.show.as_deref() {
            None => Show::Ok,
            Some("last-line") => Show::LastLine,
            Some("cargo-test") => Show::CargoTest,
            Some(other) => {
                return Err(format!(
                    "check {}: `show` must be \"last-line\" or \"cargo-test\", got \"{other}\"",
                    c.name
                ));
            }
        };
        checks.push(Check {
            name: c.name,
            dir: c.dir,
            cmd: c.cmd,
            show,
        });
    }
    Ok(Config {
        trailer: raw.trailer,
        ports: raw.ports,
        checks,
        scratch: raw.scratch,
    })
}

/// The words of a command that name a path (a `/` in them; no URL, flag, variable or glob), for the warning
/// when the directory that one names is not there (0.19.0).
pub fn path_words(cmd: &str) -> Vec<&str> {
    let inside = container_paths(cmd);
    // `:/ops:ro` (a mount's container side, cut out of its `-v` word) and `/ops/deploy` name the container's files
    let in_container = |w: &str| {
        let p = w.trim_start_matches(':').split(':').next().unwrap_or("");
        inside.iter().any(|t| p == t || p.starts_with(&format!("{t}/")))
    };
    cmd.split(|c: char| c.is_whitespace() || ";|&()<>'\"=`".contains(c))
        .filter(|w| w.contains('/') && !w.contains("://") && !w.starts_with('-'))
        .filter(|w| !w.contains(['$', '*', '?', '[', '{', '~']))
        .filter(|w| !in_container(w))
        .collect()
}

/// The paths that exist only inside a container the command runs (0.26.0): the container side of each `-v`/`--volume`
/// (`<host>:<container>[:<opts>]`) and `--mount …,target=<p>`, and `-w`/`--workdir`. Seen 2026-11-15:
/// a shellcheck check run in `docker run -v "$PWD/ops":/ops:ro …` warned that /ops does not exist.
fn container_paths(cmd: &str) -> Vec<String> {
    if !cmd.contains("docker") && !cmd.contains("podman") {
        return Vec::new();
    }
    let words: Vec<String> = cmd.split_whitespace().map(|w| w.replace(['"', '\''], "")).collect();
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let (flag, joined) = match w.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (w.as_str(), None),
        };
        let value = || joined.clone().or_else(|| words.get(i + 1).cloned());
        let target = match flag {
            "-v" | "--volume" => value().and_then(|v| v.split(':').nth(1).map(str::to_string)),
            "--mount" => value().and_then(|v| {
                v.split(',').find_map(|kv| kv.split_once('=').filter(|(k, _)| matches!(*k, "target" | "dst" | "destination")).map(|(_, p)| p.to_string()))
            }),
            "-w" | "--workdir" => value(),
            _ => None,
        };
        out.extend(target.filter(|p| p.starts_with('/') && p.len() > 1).map(|p| p.trim_end_matches('/').to_string()));
    }
    out
}

/// The suites a gate check runs with the `check` tool (0.26.0): the list of its `--only`, else every `suite` line of the
/// `checkfile` beside it. None when the command starts no `check` run (a `check` word where a command starts, not
/// `check run`, `check diff` or `check --list`).
pub fn suites_run(cmd: &str, checkfile: Option<&str>) -> Option<Vec<String>> {
    let words: Vec<&str> = cmd.split_whitespace().collect();
    let separator = |w: &str| matches!(w, "&&" | "||" | ";" | "|" | "(" | "then" | "do");
    let at = (0..words.len()).find(|&i| {
        (words[i] == "check" || words[i].ends_with("/check"))
            && (i == 0 || separator(words[i - 1]))
            && !matches!(words.get(i + 1), Some(&("run" | "diff" | "--list")))
    })?;
    let end = (at + 1..words.len()).find(|&i| separator(words[i])).unwrap_or(words.len());
    match only_sets(&words[at..end].join(" ").replacen(words[at], "check", 1)).pop() {
        Some(list) => Some(list),
        None => {
            let mut all: Vec<String> = checkfile?.lines().filter_map(|l| l.strip_prefix("suite ")?.split_whitespace().next().map(String::from)).collect();
            all.sort();
            (!all.is_empty()).then_some(all)
        }
    }
}

/// The lists of the Global Constraints bullets whose gate the brief names (0.26.0): a bullet that starts with
/// `<name> gate` ("Script gate (Tasks 6-13): …") and a brief that says `<name> gate`. None when it names none.
/// Seen 2026-11-15: every script task's brief said "The script gate", whose bullet runs no `check`
/// suite, and the suites check asked eight of them for the server or web suite.
fn named_gate_lists(brief: &str, constraints: &str) -> Option<Vec<Vec<String>>> {
    let brief = brief.to_lowercase();
    let mut bullets: Vec<String> = Vec::new();
    let mut open = false;
    for l in constraints.lines() {
        if let Some(b) = l.strip_prefix("- ") {
            bullets.push(b.to_string());
            open = true;
        } else if open && l.starts_with([' ', '\t']) {
            bullets.last_mut().into_iter().for_each(|b| b.push_str(&format!("\n{l}")));
        } else {
            open = false;
        }
    }
    let named: Vec<&String> = bullets
        .iter()
        .filter(|b| {
            let lead = b.split([':', ',', '(']).next().unwrap_or("").trim().to_lowercase();
            lead.ends_with(" gate") && brief.contains(&lead)
        })
        .collect();
    if named.is_empty() {
        return None;
    }
    let mut lists: Vec<Vec<String>> = Vec::new();
    for l in named.iter().flat_map(|b| only_sets(b)) {
        if !lists.contains(&l) {
            lists.push(l);
        }
    }
    Some(lists)
}

impl Config {
    /// Flags append to the file's lists; `--trailer` can only switch the check on.
    pub fn merge(&mut self, trailer: bool, ports: &[u16], checks: Vec<Check>) {
        self.trailer |= trailer;
        self.ports.extend_from_slice(ports);
        self.checks.extend(checks);
    }
}

/// `--check NAME=CMD`: split at the first `=`.
pub fn parse_check_flag(s: &str) -> Result<Check, String> {
    match s.split_once('=') {
        Some((n, c)) if !n.trim().is_empty() && !c.trim().is_empty() => Ok(Check {
            name: n.trim().into(),
            dir: None,
            cmd: c.into(),
            show: Show::Ok,
        }),
        _ => Err(format!("--check needs NAME=CMD, got '{s}'")),
    }
}

/// The sum of every `test result:` line in `cargo test` output: (suites, passed, failed, ignored),
/// or None when there is no such line.
pub fn cargo_test_sum(output: &str) -> Option<(usize, u64, u64, u64)> {
    let mut sum = (0, 0, 0, 0);
    for line in output.lines().filter_map(|l| l.split_once("test result:").map(|(_, r)| r)) {
        sum.0 += 1;
        // ` ok. 2 passed; 0 failed; 1 ignored; 0 measured; …`
        let counts = line.split_once('.').map_or(line, |(_, r)| r);
        for part in counts.split(';') {
            let mut words = part.split_whitespace();
            let (Some(n), Some(what)) = (words.next().and_then(|n| n.parse::<u64>().ok()), words.next()) else {
                continue;
            };
            match what {
                "passed" => sum.1 += n,
                "failed" => sum.2 += n,
                "ignored" => sum.3 += n,
                _ => {}
            }
        }
    }
    (sum.0 > 0).then_some(sum)
}

pub fn substitute(cmd: &str, base: &str, head: &str, task: &str) -> String {
    cmd.replace("{base}", base)
        .replace("{head}", head)
        .replace("{task}", task)
}

/// Distinct names from the values of `Co-Authored-By:` trailers: `Name <email>` -> `Name`.
pub fn trailer_name(value: &str) -> String {
    value.split('<').next().unwrap_or(value).trim().to_string()
}

/// Output of `git log --format=%H%x1f%(trailers:key=Co-authored-by,valueonly,separator=%x1e)%x1d`:
/// one `(sha, names)` per commit, names empty when the commit has no such trailer.
pub fn parse_trailers(out: &str) -> Vec<(String, Vec<String>)> {
    out.split('\x1d')
        .filter_map(|rec| {
            let (sha, vals) = rec.trim().split_once('\x1f')?;
            let names = vals.split('\x1e').map(trailer_name).filter(|n| !n.is_empty()).collect();
            Some((sha.to_string(), names))
        })
        .collect()
}

/// One line of the verdict: what it says, whether it passed, and the facts for the record.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub name: String,
    pub ok: bool,
    pub text: String,
    pub exit: Option<i32>,
    pub shown: Option<String>,
    pub tail: Vec<String>,
}

pub fn last_lines(output: &str, n: usize) -> Vec<String> {
    let lines: Vec<&str> = output.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|l| l.to_string())
        .collect()
}

pub fn verdict_line(task: &str, items: &[Item]) -> String {
    let word = if items.iter().all(|i| i.ok) { "PASS" } else { "FAIL" };
    let mut parts = vec![format!("gate {task} {word}")];
    parts.extend(items.iter().map(|i| i.text.clone()));
    parts.join(" · ")
}

/// Below the line: for each failing item only, its last output lines, indented.
pub fn failure_tails(items: &[Item]) -> String {
    let mut out = String::new();
    for i in items.iter().filter(|i| !i.ok && !i.tail.is_empty()) {
        out.push_str(&format!("  {}:\n", i.name));
        for l in &i.tail {
            out.push_str(&format!("    {l}\n"));
        }
    }
    out
}

#[derive(Deserialize)]
struct RawCheck {
    name: String,
    dir: Option<String>,
    cmd: String,
    show: Option<String>,
}

#[derive(Deserialize)]
struct RawConfig {
    #[serde(default)]
    trailer: bool,
    #[serde(default)]
    ports: Vec<u16>,
    #[serde(default)]
    checks: Vec<RawCheck>,
    scratch: Option<String>,
}

/// The suite lists of every `check --only a,b` in a text, in order, each sorted, without repeats. A
/// placeholder (`check --only …`) is not a list.
pub fn only_sets(text: &str) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    for (at, _) in text.match_indices("check --only ") {
        let word: String = text[at + 13..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, ',' | '-' | '_')).collect();
        let mut set: Vec<String> = word.split(',').filter(|w| !w.is_empty()).map(String::from).collect();
        set.sort();
        set.dedup();
        if !set.is_empty() && !out.contains(&set) {
            out.push(set);
        }
    }
    out
}

/// What each of the report's `all green` lines stands for: the list named on the line, else the last
/// one named before it (a gate heading, then check's board), else only its count (`all green: 3
/// suite(s)`). A count that differs from the named list's length stands for nothing: another list ran.
fn green_lines(report: &str) -> Vec<(Option<Vec<String>>, Option<usize>)> {
    let mut last: Vec<Vec<String>> = Vec::new();
    let mut out = Vec::new();
    for l in report.lines() {
        let named = only_sets(l);
        if let Some(at) = l.find("all green") {
            let after = l[at + 9..].trim_start_matches([':', ' ', ',']);
            let n: Option<usize> = after.split(' ').next().filter(|_| after.contains("suite")).and_then(|w| w.parse().ok());
            let sets = if named.is_empty() { last.clone() } else { named.clone() };
            if sets.is_empty() {
                out.push((None, n));
            }
            out.extend(sets.into_iter().filter(|s| n.is_none_or(|n| n == s.len())).map(|s| (Some(s), n)));
        }
        if !named.is_empty() {
            last = named;
        }
    }
    out
}

/// `suites`: each `check --only` list the brief names needs a report line that names a list holding
/// it and says `all green`. None when the brief names no list. Seen 2026-11-04:
/// Tasks 8 and 10 ran `check --only dashboard` for a brief's `check --only dashboard,versions`.
/// `ran`: the suite lists that this gate's own passing `check` runs covered (0.26.0).
pub fn suites_check(brief: &str, report: Option<&str>, ran: &[Vec<String>]) -> Option<(bool, String)> {
    lists_check(&only_sets(brief), false, "the brief runs", report, ran)
}

/// The plan's lists (its Global Constraints) when the brief names none: a task runs one of them. When the brief names a
/// gate that has its own bullet there, only that bullet's lists count, and a bullet with none asks for no suite (0.26.0).
pub fn plan_suites_check(constraints: &str, brief: &str, report: Option<&str>, ran: &[Vec<String>]) -> Option<(bool, String)> {
    match named_gate_lists(brief, constraints) {
        Some(lists) => lists_check(&lists, true, "the gate the brief names runs one of", report, ran),
        None => lists_check(&only_sets(constraints), true, "the plan's Global Constraints run one of", report, ran),
    }
}

fn lists_check(wanted: &[Vec<String>], any: bool, says: &str, report: Option<&str>, ran: &[Vec<String>]) -> Option<(bool, String)> {
    if wanted.is_empty() {
        return None;
    }
    let joiner = if any { " or " } else { " and " };
    let shown = |set: &[String]| format!("check --only {}", set.join(","));
    // the gate's own run at this head proves a list without the report (2026-11-15: the gate's
    // `check` said all green, and a report that printed `all green: 3 suite(s)` unnamed failed three gates)
    let by_gate = |w: &Vec<String>| ran.iter().any(|r| w.iter().all(|s| r.contains(s)));
    let green = report.map(green_lines).unwrap_or_default();
    let covers = |w: &Vec<String>, g: &(Option<Vec<String>>, Option<usize>)| match g {
        (Some(set), _) => w.iter().all(|s| set.contains(s)),
        (None, n) => *n == Some(w.len()),
    };
    let met: Vec<&Vec<String>> = wanted.iter().filter(|w| by_gate(w) || green.iter().any(|g| covers(w, g))).collect();
    let missing: Vec<&Vec<String>> = wanted.iter().filter(|w| !met.contains(w)).collect();
    if (any && !met.is_empty()) || missing.is_empty() {
        let shown_met = if any { &met[..1] } else { &met[..] };
        let from = if shown_met.iter().all(|w| by_gate(w)) { " (the gate's check run)" } else { "" };
        return Some((true, format!("suites {}{from}", shown_met.iter().map(|w| w.join(",")).collect::<Vec<_>>().join(" + "))));
    }
    if report.is_none() {
        return Some((false, format!("suites FAIL ({says} {}; no report to read)", missing.iter().map(|w| shown(w)).collect::<Vec<_>>().join(joiner))));
    }
    let named: Vec<String> = green
        .iter()
        .map(|g| match g {
            (Some(set), _) => shown(set),
            (None, Some(n)) => format!("{n} suite(s), unnamed"),
            (None, None) => "a count-less line".into(),
        })
        .collect();
    let named = if named.is_empty() { "none".to_string() } else { named.join(", ") };
    Some((false, format!(
        "suites FAIL ({says} {}; the report's all-green lines name: {named})",
        missing.iter().map(|w| shown(w)).collect::<Vec<_>>().join(joiner)
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chk(name: &str, cmd: &str) -> Check {
        Check {
            name: name.into(),
            dir: None,
            cmd: cmd.into(),
            show: Show::Ok,
        }
    }

    #[test]
    fn cargo_test_sums_every_suite_not_the_last_line() {
        // the doc-tests' `0 passed` is the last line; the sum is 3 passed over three suites
        let pass = include_str!("../tests/fixtures/cargo-test-pass.txt");
        assert!(last_lines(pass, 1)[0].contains(" 0 passed"));
        assert_eq!(cargo_test_sum(pass), Some((3, 3, 0, 1)));
        let fail = include_str!("../tests/fixtures/cargo-test-fail.txt");
        assert_eq!(cargo_test_sum(fail), Some((2, 2, 1, 1)));
        assert_eq!(cargo_test_sum("error[E0425]: cannot find value `x`\n"), None);
        let c = parse_config(r#"{"checks":[{"name":"test","cmd":"cargo test","show":"cargo-test"}]}"#).unwrap();
        assert_eq!(c.checks[0].show, Show::CargoTest);
    }

    #[test]
    fn config_reads_the_documented_shape() {
        let c = parse_config(
            r#"{"trailer": true, "ports": [8090],
                "checks": [{"name":"fmt","dir":"server","cmd":"cargo fmt --check"},
                           {"name":"package","cmd":"bash p {base} {head}","show":"last-line"}]}"#,
        )
        .unwrap();
        assert!(c.trailer);
        assert_eq!(c.ports, vec![8090]);
        assert_eq!(
            c.checks[0],
            Check {
                name: "fmt".into(),
                dir: Some("server".into()),
                cmd: "cargo fmt --check".into(),
                show: Show::Ok
            }
        );
        assert!(c.checks[1].show == Show::LastLine && c.checks[1].dir.is_none());
    }

    #[test]
    fn config_defaults_and_errors() {
        assert_eq!(parse_config("{}").unwrap(), Config::default());
        assert!(parse_config("not json").is_err());
        let e = parse_config(r#"{"checks":[{"name":"x","cmd":"y","show":"all"}]}"#).unwrap_err();
        assert!(e.contains("show"), "{e}");
    }

    #[test]
    fn flags_append_to_the_file() {
        let mut c = parse_config(r#"{"ports":[1],"checks":[{"name":"a","cmd":"true"}]}"#).unwrap();
        c.merge(true, &[2], vec![chk("b", "false")]);
        assert!(c.trailer);
        assert_eq!(c.ports, vec![1, 2]);
        assert_eq!(
            c.checks.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        let mut d = Config {
            trailer: true,
            ..Config::default()
        };
        d.merge(false, &[], vec![]);
        assert!(d.trailer, "an absent --trailer must not switch it off");
    }

    #[test]
    fn check_flag_splits_at_the_first_equals() {
        assert_eq!(parse_check_flag("t=test a=b").unwrap(), chk("t", "test a=b"));
        assert!(parse_check_flag("noequals").is_err());
        assert!(parse_check_flag("=cmd").is_err());
        assert!(parse_check_flag("n=").is_err());
    }

    #[test]
    fn substitution_replaces_all_three_placeholders() {
        assert_eq!(
            substitute("p {base} {head} {task} {head}", "b1", "h2", "18"),
            "p b1 h2 18 h2"
        );
        assert_eq!(substitute("no placeholders", "b", "h", "t"), "no placeholders");
    }

    #[test]
    fn trailer_names_drop_the_email() {
        assert_eq!(
            trailer_name("Claude Sonnet 5.5 <noreply@anthropic.com>"),
            "Claude Sonnet 5.5"
        );
        assert_eq!(trailer_name("  Bare Name "), "Bare Name");
    }

    #[test]
    fn trailers_parse_from_real_git_output() {
        let out = include_str!("../tests/fixtures/gate-trailers.txt");
        let t = parse_trailers(out);
        assert_eq!(t.len(), 4);
        assert_eq!(t[0].0.len(), 40);
        assert!(t[0].1.is_empty(), "the newest commit has no trailer");
        assert_eq!(t[1].1, vec!["Claude Sonnet 5.5"]);
        assert_eq!(
            t[2].1,
            vec!["Claude Opus 5.5", "Other Person"],
            "lower-case key, two trailers"
        );
        assert!(t[3].1.is_empty());
    }

    fn ok(name: &str, text: &str) -> Item {
        Item {
            name: name.into(),
            ok: true,
            text: text.into(),
            exit: None,
            shown: None,
            tail: vec![],
        }
    }

    #[test]
    fn a_passing_verdict_is_one_line() {
        let items = vec![
            ok("tree", "tree clean"),
            ok("commits", "2 commits b31c6d3..0c58da1"),
            ok("fmt", "fmt ok"),
        ];
        assert_eq!(
            verdict_line("18", &items),
            "gate 18 PASS · tree clean · 2 commits b31c6d3..0c58da1 · fmt ok"
        );
        assert_eq!(failure_tails(&items), "");
    }

    #[test]
    fn a_failing_verdict_says_why_and_shows_only_failing_tails() {
        let mut bad = ok("clippy", "clippy FAIL (exit 101)");
        bad.ok = false;
        bad.tail = vec!["error: boom".into(), "  --> src/x.rs".into()];
        let mut noisy = ok("fmt", "fmt ok");
        noisy.tail = vec!["should not show".into()];
        let items = vec![noisy, bad];
        assert_eq!(
            verdict_line("3", &items),
            "gate 3 FAIL · fmt ok · clippy FAIL (exit 101)"
        );
        assert_eq!(
            failure_tails(&items),
            "  clippy:\n    error: boom\n      --> src/x.rs\n"
        );
    }

    #[test]
    fn tails_keep_the_last_non_empty_lines() {
        let out: String = (1..=20).map(|i| format!("l{i}\n\n")).collect();
        let t = last_lines(&out, 15);
        assert_eq!(t.len(), 15);
        assert_eq!(t[0], "l6");
        assert_eq!(t[14], "l20");
        assert!(last_lines("", 15).is_empty());
    }

    #[test]
    fn only_sets_reads_each_list_once_and_skips_a_placeholder() {
        let t = "Step 6: `check --only server,nullable,versions` → PASS. Again `check --only versions,server,nullable`. Your brief's `check --only …` line.";
        assert_eq!(only_sets(t), vec![vec!["nullable".to_string(), "server".into(), "versions".into()]]);
    }

    #[test]
    fn a_dropped_suite_fails_and_the_full_list_passes() {
        let brief = "- [ ] **Step 6: The gate.** `check --only dashboard,versions` → PASS.";
        let dropped = "`check --only dashboard`: `all green: 1 suite(s) in 87s`.";
        let (ok, text) = suites_check(brief, Some(dropped), &[]).unwrap();
        assert!(!ok, "{text}");
        assert!(text.contains("check --only dashboard,versions") && text.contains("name: check --only dashboard"), "{text}");
        let full = format!("{dropped}\n- Gate: `check --only dashboard,versions`: `all green: 2 suite(s) in 98s`");
        assert_eq!(suites_check(brief, Some(&full), &[]), Some((true, "suites dashboard,versions".into())));
    }

    #[test]
    fn a_green_line_stands_for_the_list_named_before_it_or_its_count() {
        let brief = "`check --only server,nullable,fixtures,flutter`";
        let heading = "## Gate (Step 7): `check --only server,nullable,fixtures,flutter`\n\n```\nall green: 4 suite(s) in 615s\n```";
        assert!(suites_check(brief, Some(heading), &[]).unwrap().0);
        assert!(suites_check(brief, Some("check: `all green: 4 suite(s) in 238s`"), &[]).unwrap().0);
        assert!(!suites_check(brief, Some("check: `all green: 3 suite(s) in 238s`"), &[]).unwrap().0);
        // a count that is not the named list's length means another list ran
        assert!(!suites_check(brief, Some("`check --only server,nullable,fixtures,flutter` (first run)\nall green: 1 suite(s)"), &[]).unwrap().0);
    }

    #[test]
    fn no_list_no_check_and_no_report_fails() {
        assert_eq!(suites_check("no gate step here", Some("all green: 2 suite(s)"), &[]), None);
        let (ok, text) = suites_check("`check --only server`", None, &[]).unwrap();
        assert!(!ok && text.contains("no report"), "{text}");
    }

    /// Commands from real gate.json files (a red check, a server test and a package check), after
    /// substitution; the review-package path is shortened.
    #[test]
    fn path_words_are_the_words_with_a_slash_and_no_url_variable_or_glob() {
        assert_eq!(path_words("case '7' in final) exit 0;; esac; test -s server/target/m4j-task-7/red.log"), vec!["server/target/m4j-task-7/red.log"]);
        assert_eq!(
            path_words("DATABASE_URL=postgres://$USER@localhost:5434/app_test cargo test > target/gate-test.log 2>&1; s=$?; rg '^test result' target/gate-test.log | tail -n 1; exit $s"),
            vec!["target/gate-test.log", "target/gate-test.log"]
        );
        assert_eq!(path_words("bash /opt/sdd/scripts/review-package docs/superpowers/plans/p.md 1a2b3c4 5d6e7f8"), vec!["/opt/sdd/scripts/review-package", "docs/superpowers/plans/p.md"]);
        assert!(path_words("ls dashboard/build/m4d-task-3/*-390.png >/dev/null").contains(&"/dev/null"));
    }

    /// A plan's script gate, as its gate.json first held it: every
    /// path but `/dev/null` is the container's. A host path in the same command is still read.
    #[test]
    fn a_path_inside_a_containers_mount_or_workdir_is_not_a_path_word() {
        let cmd = r#"docker run --rm --name t -v "$PWD/ops":/ops:ro ubuntu:26.04 bash -c "shellcheck -x /ops/server/*.sh \$(ls /ops/build /ops/deploy 2>/dev/null)" 2>&1"#;
        assert_eq!(path_words(cmd), vec!["/dev/null"]);
        let cmd = "docker run --mount type=bind,source=ops,target=/w -w /w/server img sh -c 'test -s /w/server/a.sh && test -s build/x.log'";
        assert_eq!(path_words(cmd), vec!["build/x.log"]);
        // outside a container command, `-w /w` names nothing in a container
        assert_eq!(path_words("grep -w /w/a.txt b/c.txt"), vec!["/w/a.txt", "b/c.txt"]);
    }

    #[test]
    fn a_check_run_covers_its_only_list_else_every_suite_of_its_checkfile() {
        let checkfile = "# NAME DIR PROOF COMMAND\nsuite server  server  'ok' 'cargo test'\nsuite web     web     'pass' 'bun test'\n";
        let all = vec!["server".to_string(), "web".to_string()];
        assert_eq!(suites_run("check 2>&1", Some(checkfile)), Some(all));
        assert_eq!(suites_run("cd web && check --only web 2>&1", Some(checkfile)), Some(vec!["web".to_string()]));
        assert_eq!(suites_run("check 2>&1", None), None);
        assert_eq!(suites_run("shellcheck -x a.sh", Some(checkfile)), None);
        assert_eq!(suites_run("check run --dir web", Some(checkfile)), None);
    }

    #[test]
    fn the_gates_own_check_run_proves_a_list_with_no_report_line() {
        let ran = vec![vec!["server".to_string(), "versions".to_string(), "web".to_string()]];
        assert_eq!(suites_check("`check --only server`", Some("all green: 3 suite(s)"), &ran), Some((true, "suites server (the gate's check run)".into())));
        assert_eq!(suites_check("`check --only server`", None, &ran), Some((true, "suites server (the gate's check run)".into())));
        assert!(!suites_check("`check --only dashboard`", Some("all green: 3 suite(s)"), &ran).unwrap().0);
    }

    /// A plan's Global Constraints: a server and web gate with lists, and a script
    /// gate with none. A brief that says "The script gate" asks for no suite; "The gate." still takes every list.
    #[test]
    fn a_brief_that_names_a_gate_takes_only_that_gates_lists() {
        let constraints = "- Server gate, from the task's worktree: `check --only server`; web gate: `check --only web`; a task\n  touching both runs `check`.\n- Script gate (Tasks 6-13): `shellcheck` in a throwaway container: `docker run --rm -v \"$PWD/ops\":/ops:ro …`\n  (expected: no output, exit 0).\n- Every script: `set -euo pipefail`.\n";
        assert_eq!(plan_suites_check(constraints, "- [ ] **Step 5: Gate.** The script gate (Global Constraints).", Some("nothing"), &[]), None);
        let (ok, text) = plan_suites_check(constraints, "- [ ] **Step 4: Gate.** The gate.", Some("nothing"), &[]).unwrap();
        assert!(!ok && text.contains("the plan's Global Constraints run one of check --only server or check --only web"), "{text}");
        let (ok, text) = plan_suites_check(constraints, "The server gate.", Some("`check --only web`: all green"), &[]).unwrap();
        assert!(ok && text == "suites web", "{text}");
    }
}
