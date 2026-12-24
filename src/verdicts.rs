//! `deferred --verdicts <review>...`: reads the lines `D<n>: closed|gone|may stay|open — <why> (<file:line>)`
//! that a final review writes (the final review prompt asks for them) and turns each into the command that
//! settles deferral n. `closed` and `gone` resolve it; `may stay` resolves it as moved to the board and feeds
//! `board add --stdin`; `open` leaves it. Two reviews that disagree on one deferral settle nothing.

use crate::jq::plus;
use crate::render;
use crate::{Parsed, die, load, resolve};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Word {
    Closed,
    Gone,
    MayStay,
    Open,
}

impl Word {
    fn name(self) -> &'static str {
        match self {
            Word::Closed => "closed",
            Word::Gone => "gone",
            Word::MayStay => "may stay",
            Word::Open => "open",
        }
    }
    /// closed and gone settle a deferral the same way.
    fn class(self) -> u8 {
        match self {
            Word::Closed | Word::Gone => 0,
            Word::MayStay => 1,
            Word::Open => 2,
        }
    }
}

pub struct Verdict {
    pub n: usize,
    pub word: Word,
    pub why: String,
    pub source: String,
}

/// The verdict on one line, None when the line is not one (it does not start with `D<n>:`), Err when it
/// starts like one and says no known verdict or no reason.
fn line_verdict(line: &str) -> Option<Result<(usize, Word, String), String>> {
    let l = line.trim_start_matches(|c: char| c.is_whitespace() || "-*>`".contains(c));
    let rest = l.strip_prefix('D')?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = rest[digits.len()..].strip_prefix(':')?;
    if digits.is_empty() {
        return None;
    }
    let n: usize = digits.parse().ok()?;
    let after = after.trim_start_matches(|c: char| c.is_whitespace() || "*`".contains(c));
    let lower = after.to_lowercase();
    let known = [("may stay", Word::MayStay), ("fix before merge", Word::Open), ("closed", Word::Closed), ("gone", Word::Gone), ("open", Word::Open)];
    let Some((name, word)) = known.iter().find(|(w, _)| lower.starts_with(w)) else {
        return Some(Err("no verdict: closed, gone, may stay or open".into()));
    };
    let tail = after[name.len()..].trim_start_matches(|c: char| c.is_whitespace() || "*`".contains(c));
    let why = ["—", "–", "--", "-", ":"].iter().find_map(|s| tail.strip_prefix(s)).unwrap_or("").trim();
    if why.is_empty() {
        return Some(Err("no reason after the verdict (— <why> (<file:line>))".into()));
    }
    Some(Ok((n, *word, why.to_string())))
}

/// Every verdict of a review's text, and a message for each line that starts like one and is not one.
pub fn parse(text: &str, source: &str) -> (Vec<Verdict>, Vec<String>) {
    let (mut found, mut bad) = (Vec::new(), Vec::new());
    for (i, l) in text.lines().enumerate() {
        match line_verdict(l) {
            Some(Ok((n, word, why))) => found.push(Verdict { n, word, why, source: source.to_string() }),
            Some(Err(e)) => bad.push(format!("{source}:{}: {e}: {}", i + 1, l.trim())),
            None => {}
        }
    }
    (found, bad)
}

pub fn run(p: &Parsed, files: &[String]) {
    let (apply, board) = (p.on("--apply"), p.on("--board"));
    if apply && board {
        die("pass --apply or --board, not both: --board prints the board feed, --apply records the resolves", 2)
    }
    let t = resolve(p);
    let list = render::deferrals(&load(&t));
    let (mut all, mut problems): (Vec<Verdict>, Vec<String>) = (Vec::new(), Vec::new());
    for f in files {
        let text = std::fs::read_to_string(f).unwrap_or_else(|e| die(&format!("--verdicts {f}: {e}"), 2));
        let name = Path::new(f).file_name().map_or(f.clone(), |n| n.to_string_lossy().to_string());
        let (v, bad) = parse(&text, &name);
        all.extend(v);
        problems.extend(bad);
    }
    let mut by_n: BTreeMap<usize, Vec<&Verdict>> = BTreeMap::new();
    for v in &all {
        by_n.entry(v.n).or_default().push(v);
    }
    let sh = crate::rounds::sh;
    let carry: Vec<String> = ["--plan", "--dir"].iter().filter_map(|f| p.get(f).map(|v| vec![f.to_string(), v])).flatten().collect();
    let (mut lines, mut feed, mut stays) = (Vec::new(), Vec::new(), Vec::new());
    for (n, vs) in &by_n {
        let Some(d) = n.checked_sub(1).and_then(|i| list.get(i)) else {
            problems.push(format!("D{n} ({}): this ledger has {} deferrals", vs[0].source, list.len()));
            continue;
        };
        if d.resolved.is_some() || d.retracted {
            eprintln!("regesta: D{n} is already {}: skipped", if d.retracted { "retracted" } else { "resolved" });
            continue;
        }
        if vs.iter().any(|v| v.word.class() != vs[0].word.class()) {
            let said: Vec<String> = vs.iter().map(|v| format!("{} says {}", v.source, v.word.name())).collect();
            problems.push(format!("D{n}: the reviews disagree ({}); nothing settled", said.join(", ")));
            continue;
        }
        let because: Vec<String> = vs.iter().map(|v| format!("{} [{}]", v.why, v.source)).collect();
        let why = because.join("; ");
        match vs[0].word {
            Word::Closed | Word::Gone => lines.push((*n, format!("{}: {why}", vs[0].word.name()))),
            Word::MayStay => {
                lines.push((*n, format!("may stay, moved to the board at the plan close: {why}")));
                feed.push(format!("{n}. {} — plan-end verdict, may stay: {why}", plus(&d.text)));
            }
            Word::Open => stays.push(format!("D{n} stays open: {why}")),
        }
    }
    let unjudged: Vec<String> = list
        .iter()
        .filter(|d| d.resolved.is_none() && !d.retracted && !by_n.contains_key(&d.n))
        .map(|d| d.n.to_string())
        .collect();
    if board {
        feed.iter().for_each(|l| println!("{l}"));
    } else {
        for (n, how) in &lines {
            if apply {
                let mut args = vec![n.to_string(), how.clone()];
                args.extend(carry.clone());
                crate::cmd_resolve(&args);
            } else {
                println!("regesta resolve {n} {}", sh(how));
            }
        }
    }
    stays.iter().for_each(|l| eprintln!("regesta: {l}"));
    if !unjudged.is_empty() {
        eprintln!("regesta: no verdict yet for {} open deferral(s): {}", unjudged.len(), unjudged.join(", "));
    }
    problems.iter().for_each(|l| eprintln!("regesta: {l}"));
    if !problems.is_empty() {
        std::process::exit(1)
    }
}
