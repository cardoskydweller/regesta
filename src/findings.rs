//! `findings`: the findings file for `fix-prompt`, cut from a reviewer's file. It writes one new
//! file in the workspace and nothing to the ledger. The cut is deterministic: the reviewer's
//! words are copied, never reworded.

use crate::review::{kind_of, s};
use crate::{Arity, Spec, die, load, parse, resolve};
use std::io::Read;

use Arity::{Switch, Value as Val};

const USAGE: &str =
    "usage: regesta findings <task> --review <review.md> [--review <review.md>]... [--round <R>] [--minor [<review>:]<n,...>]... [--rulings <file|->] [--dir <workspace>]\n       regesta findings <task> --review <review.md> --list";

pub(crate) struct Heading {
    pub line: usize,
    pub level: usize,
    pub text: String,
}

/// The `#` headings outside code fences.
pub(crate) fn headings(lines: &[&str]) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut fenced = false;
    for (i, l) in lines.iter().enumerate() {
        if l.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        let level = l.chars().take_while(|c| *c == '#').count();
        if !fenced && level > 0 && l[level..].starts_with(' ') {
            out.push(Heading { line: i, level, text: l[level..].trim().to_string() });
        }
    }
    out
}

pub(crate) fn trim_blank(lines: &[&str]) -> String {
    let start = lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(lines.len());
    let end = lines.iter().rposition(|l| !l.trim().is_empty()).map_or(start, |e| e + 1);
    lines[start..end].join("\n")
}

/// A section of the structured review: its heading line, and its body lines.
pub(crate) struct Section<'a> {
    pub name: &'static str,
    pub head: &'a str,
    pub body: Vec<&'a str>,
}

pub(crate) fn sections<'a>(lines: &[&'a str]) -> Vec<Section<'a>> {
    let hs = headings(lines);
    let mut out = Vec::new();
    let severity = |text: &str| ["critical", "important", "minor"].into_iter().find(|n| text.to_lowercase().starts_with(n));
    for (k, h) in hs.iter().enumerate() {
        let Some(name) = severity(&h.text) else {
            continue;
        };
        if h.level != 3 && h.level != 4 {
            continue;
        }
        // a `####` heading straight under the section's heading is a finding's own heading: the section goes on,
        // to the next severity heading or the next heading of checks, strengths, notes or the assessment
        let finding = |t: &str| severity(t).is_none() && !["checks", "named-risk checks", "strengths", "notes", "assessment"].iter().any(|w| t.to_lowercase().starts_with(w));
        let led = hs[k + 1..]
            .iter()
            .find(|n| n.level <= 4)
            .is_some_and(|f| f.level == 4 && finding(&f.text) && lines[h.line + 1..f.line].iter().all(|l| l.trim().is_empty()));
        let end = hs[k + 1..].iter().find(|n| n.level <= 3 || (n.level == 4 && !(led && finding(&n.text))));
        let end = end.map_or(lines.len(), |n| n.line);
        out.push(Section { name, head: lines[h.line], body: lines[h.line + 1..end].to_vec() });
    }
    out
}

/// A body that only says there is nothing ("None.", "No issues.").
pub(crate) fn says_none(body: &[&str]) -> bool {
    let text = trim_blank(body);
    if text.is_empty() {
        return true;
    }
    let first = text.lines().next().unwrap_or("").to_lowercase();
    // "- None identified." and "- No issues found." are none; a bullet "- No test covers X." is a finding
    let bullet = first.strip_prefix("- ").or_else(|| first.strip_prefix("* "));
    let trim = |s: &str| s.trim_matches(|c: char| matches!(c, '*' | '_' | '.' | ' ' | '`')).to_string();
    let t = trim(bullet.unwrap_or(&first));
    // a parenthesised line is none only when its whole inside is a bare none-word: `(none)`. `(none of the callers check X)`
    // is a finding, and so is `Nonexistent …` (a word boundary follows `none`)
    let paren = t.starts_with('(');
    let none = if paren {
        t.strip_prefix('(').and_then(|r| r.strip_suffix(')')).map(trim).is_some_and(|i| i == "none" || i == "n/a")
    } else {
        t.strip_prefix("none").is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric()))
    };
    if text.contains('\n') {
        // "None that block this task." with a paragraph after it, and no finding listed
        return none && !body.iter().any(|l| marker_len(l).is_some() || l.starts_with("**"));
    }
    let no_issues = t.strip_prefix("no ").and_then(|r| r.split(|c: char| !c.is_alphanumeric()).next()).is_some_and(|w| ["issues", "findings", "problems", "concerns"].contains(&w));
    none || t == "n/a" || if bullet.is_some() { no_issues } else { t.starts_with("no ") }
}

pub(crate) struct Item {
    pub text: String,
    label: Option<usize>,
}

pub(crate) fn marker_len(l: &str) -> Option<usize> {
    if l.starts_with("- ") || l.starts_with("* ") {
        return Some(2);
    }
    let digits = l.chars().take_while(char::is_ascii_digit).count();
    (digits > 0 && l[digits..].starts_with(". ")).then_some(digits + 2)
}

/// An explicit `m3` / `M3` label at the start of an item, after the marker and any `**`.
fn label_of(rest: &str) -> Option<usize> {
    let r = rest.trim_start_matches(['*', '_', '`', ' ']);
    let r = r.strip_prefix(['m', 'M'])?;
    let digits: String = r.chars().take_while(char::is_ascii_digit).collect();
    let after = &r[digits.len()..];
    (!digits.is_empty() && !after.starts_with(|c: char| c.is_alphanumeric())).then(|| digits.parse().ok())?
}

/// The `- ` bullets and `N.` entries at column 0, each with its continuation lines.
pub(crate) fn items(body: &[&str]) -> Vec<Item> {
    // in a section led by finding headings (`#### …`), each heading is one item
    let headed: Vec<usize> = (0..body.len()).filter(|&i| body[i].starts_with("#### ")).collect();
    // else, as section_count reads it, each bold lead (`**M1. …**`) is one item and the bullets beneath it are its text
    let bold: Vec<usize> = (0..body.len()).filter(|&i| body[i].starts_with("**")).collect();
    let mut starts: Vec<usize> = match (headed.is_empty(), bold.is_empty()) {
        (false, _) => headed.clone(),
        (true, false) => bold,
        (true, true) => (0..body.len()).filter(|&i| marker_len(body[i]).is_some()).collect(),
    };
    // after the first finding, a plain line at column 0 that follows a blank line and ends with `:` ("Checks run:") ends the findings
    let plain = |l: &str| l.trim_end().ends_with(':') && !l.starts_with([' ', '\t', '|', '>', '#', '*']) && marker_len(l).is_none();
    let stop = starts.first().filter(|_| headed.is_empty()).and_then(|&a| (a + 1..body.len()).find(|&i| body[i - 1].trim().is_empty() && plain(body[i])));
    let stop = stop.unwrap_or(body.len());
    starts.retain(|&i| i < stop);
    starts
        .iter()
        .enumerate()
        .map(|(k, &a)| {
            let end = starts.get(k + 1).copied().unwrap_or(stop);
            let label = label_of(&body[a][marker_len(body[a]).unwrap_or(0)..]);
            Item { text: trim_blank(&body[a..end]), label }
        })
        .collect()
}

pub(crate) fn lead(text: &str) -> String {
    text.trim_start_matches(|c: char| matches!(c, '-' | '*' | '_' | '`' | '.' | ' ' | '\t' | '(') || c.is_ascii_digit())
        .to_lowercase()
}

/// "new Critical" or "new Important" that is not "no new Critical ...".
pub(crate) fn new_breakage_named(text: &str) -> bool {
    let low = text.to_lowercase();
    ["new critical", "new important"].iter().any(|key| {
        low.match_indices(key).any(|(at, _)| !low[..at].ends_with("no "))
    })
}

/// The re-review's findings: blocks (paragraphs, top-level bullets) with NOT ADDRESSED or a named
/// new Critical/Important, and, under a "New Breakage" heading, each finding that starts with
/// Critical or Important together with the blocks that follow it up to the next finding.
pub(crate) fn rereview_findings(lines: &[&str]) -> Vec<String> {
    let hs = headings(lines);
    let mut fenced = false;
    // (start, end) of each block, and whether its heading is a New Breakage one.
    let mut blocks: Vec<(usize, usize, bool)> = Vec::new();
    let mut open: Option<usize> = None;
    let mut breakage = false;
    let close = |open: &mut Option<usize>, end: usize, breakage: bool, blocks: &mut Vec<(usize, usize, bool)>| {
        if let Some(a) = open.take() {
            blocks.push((a, end, breakage));
        }
    };
    for (i, l) in lines.iter().enumerate() {
        if l.trim_start().starts_with("```") {
            fenced = !fenced;
            if open.is_none() {
                open = Some(i);
            }
            continue;
        }
        if fenced {
            continue;
        }
        if let Some(h) = hs.iter().find(|h| h.line == i) {
            close(&mut open, i, breakage, &mut blocks);
            breakage = h.text.to_lowercase().starts_with("new breakage");
        } else if l.trim().is_empty() {
            close(&mut open, i, breakage, &mut blocks);
        } else if marker_len(l).is_some() {
            close(&mut open, i, breakage, &mut blocks);
            open = Some(i);
        } else if open.is_none() {
            open = Some(i);
        }
    }
    close(&mut open, lines.len(), breakage, &mut blocks);

    let mut taken = vec![false; blocks.len()];
    let mut in_finding = false;
    for (k, &(a, e, br)) in blocks.iter().enumerate() {
        let text = lines[a..e].join("\n");
        if text.contains("NOT ADDRESSED") || new_breakage_named(&text) {
            taken[k] = true;
        }
        if br {
            let l = lead(&text);
            let first = text.lines().next().unwrap_or("").to_lowercase();
            let tagged = |w: &str| l.starts_with(w) || first.contains(&format!("({w}"));
            if tagged("critical") || tagged("important") {
                in_finding = true;
            } else if tagged("minor") || l.starts_with("none") {
                in_finding = false;
            }
            taken[k] |= in_finding;
        } else {
            in_finding = false;
        }
    }
    blocks
        .iter()
        .zip(&taken)
        .filter(|(_, t)| **t)
        .map(|(&(a, e, _), _)| lines[a..e].join("\n"))
        .collect()
}

/// A re-review's counts, read from its top-level lines: the findings it calls ADDRESSED, those still
/// open (NOT or PARTIALLY ADDRESSED), and the new findings under New Breakage by severity.
pub(crate) struct Rereview {
    pub addressed: usize,
    pub open: usize,
    pub new_blocking: usize,
    pub new_minor: usize,
    /// open findings whose verdict says "on purpose" (left out of the round): the controller rules on them (2026-11-10)
    pub on_purpose: usize,
}

/// None when the text holds no ADDRESSED verdict and no New Breakage heading: not a re-review.
pub(crate) fn rereview_counts(text: &str) -> Option<Rereview> {
    let mut r = Rereview { addressed: 0, open: 0, new_blocking: 0, new_minor: 0, on_purpose: 0 };
    let (mut fenced, mut section, mut breakage_seen) = (false, String::new(), false);
    // a severity lead line ("Minor (for the board; …):") over the New Breakage items after it, and how many it took
    // (2026-11-14: two Minors in a numbered list read as 0); a lead with no list is one finding
    let mut lead_sev: Option<(bool, usize)> = None;
    let count = |r: &mut Rereview, blocking: bool| if blocking { r.new_blocking += 1 } else { r.new_minor += 1 };
    let end_lead = |lead: &mut Option<(bool, usize)>, r: &mut Rereview| {
        if let Some((blocking, 0)) = lead.take() {
            count(r, blocking)
        }
    };
    // the verdict of one finding may sit on a continuation line, so each top-level item is read whole
    let mut item: Option<String> = None;
    let close = |item: &mut Option<String>, r: &mut Rereview| {
        if let Some(t) = item.take() {
            if t.contains("NOT ADDRESSED") || t.contains("PARTIALLY ADDRESSED") {
                r.open += 1;
                r.on_purpose += usize::from(t.to_lowercase().contains("on purpose"));
            } else if t.contains("ADDRESSED") {
                r.addressed += 1;
            }
        }
    };
    for l in text.lines() {
        if l.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        let level = l.chars().take_while(|c| *c == '#').count();
        if !fenced && level > 0 && l[level..].starts_with(' ') {
            close(&mut item, &mut r);
            section = l[level..].trim().to_lowercase();
            breakage_seen |= section.starts_with("new breakage");
            end_lead(&mut lead_sev, &mut r);
            continue;
        }
        let breakage = !fenced && section.starts_with("new breakage");
        // true: Critical or Important; false: Minor
        let sev = || {
            let lead = lead(&l[marker_len(l).unwrap_or(0)..]);
            let first = l.to_lowercase();
            let tagged = |w: &str| lead.starts_with(w) || first.contains(&format!("({w}"));
            if tagged("critical") || tagged("important") { Some(true) } else if tagged("minor") { Some(false) } else { None }
        };
        if breakage && marker_len(l).is_none() && !l.trim().is_empty() && !l.starts_with([' ', '\t']) {
            // a paragraph at column 0 ends a lead; a lead line is only the severity, an optional `(…)` and a colon
            end_lead(&mut lead_sev, &mut r);
            let body = l.trim().trim_matches(['*', '_']).trim().to_lowercase();
            let head = body.strip_suffix(':').map(str::trim_end).unwrap_or("");
            let word = ["critical", "important", "minor"].into_iter().find(|w| head.starts_with(w));
            if let Some(w) = word {
                let rest = head[w.len()..].trim();
                if rest.is_empty() || (rest.starts_with('(') && rest.ends_with(')')) {
                    lead_sev = Some((w != "minor", 0));
                    continue;
                }
            }
        }
        let top = !fenced && (marker_len(l).is_some() || l.starts_with("**"));
        let verdicts = !["new breakage", "out-of-scope", "checks", "verdict"].iter().any(|k| section.starts_with(k));
        if top {
            close(&mut item, &mut r);
            if verdicts {
                item = Some(l.to_string());
            } else if breakage && let Some(blocking) = sev().or(lead_sev.map(|l| l.0)) {
                count(&mut r, blocking);
                if let Some(l) = lead_sev.as_mut() {
                    l.1 += 1
                }
            }
        } else if let Some(t) = item.as_mut() {
            t.push('\n');
            t.push_str(l);
        }
    }
    close(&mut item, &mut r);
    end_lead(&mut lead_sev, &mut r);
    (r.addressed + r.open > 0 || breakage_seen).then_some(r)
}

/// The Critical, Important and Minor counts of a structured review, each section's items (0 for a
/// section that says None); Err names the sections that are not there.
fn section_count(x: &Section) -> usize {
    if says_none(&x.body) {
        return 0;
    }
    // a finding is a heading (`#### …`), else a bold lead (`**I1. …**`, its bullets beneath it), else a bullet or numbered entry
    let leads = |p: &str| x.body.iter().filter(|l| l.starts_with(p)).count();
    match (leads("#### "), leads("**")) {
        (0, 0) => items(&x.body).len().max(1),
        (0, n) | (n, _) => n,
    }
}

pub(crate) fn review_counts(text: &str) -> Result<(usize, usize, usize), String> {
    let lines: Vec<&str> = text.lines().collect();
    let secs = sections(&lines);
    let mut missing: Vec<&str> = Vec::new();
    let mut count = |name: &'static str| match secs.iter().find(|x| x.name == name) {
        Some(x) => section_count(x),
        None => {
            missing.push(name);
            0
        }
    };
    let c = (count("critical"), count("important"), count("minor"));
    if missing.is_empty() { Ok(c) } else { Err(missing.join(", ")) }
}

/// The counts of a hand-back in prose: the first line that says "Critical N", "Important N" and
/// "Minor N", all three (2026-11-05: "Critical 1, Important 1, Minor 8" in a reviewer's summary).
pub(crate) fn prose_counts(text: &str) -> Option<(usize, usize, usize)> {
    let after = |l: &str, name: &str| -> Option<usize> {
        l.match_indices(name).find_map(|(i, _)| {
            let n: String = l[i + name.len()..].strip_prefix(' ')?.chars().take_while(char::is_ascii_digit).collect();
            n.parse().ok()
        })
    };
    text.lines().find_map(|l| Some((after(l, "Critical")?, after(l, "Important")?, after(l, "Minor")?)))
}

fn minor_numbers(arg: &str) -> Vec<usize> {
    arg.split(',')
        .map(|n| match n.trim().parse::<usize>() {
            Ok(v) if v >= 1 => v,
            _ => die(&format!("--minor {arg}: each entry is a number from 1, in the order the Minor items appear"), 2),
        })
        .collect()
}

/// `--list`: the section counts, then each Minor item numbered as `--minor` numbers them.
fn list_lines(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let secs = sections(&lines);
    let count = |name: &str| secs.iter().find(|x| x.name == name).map_or(0, section_count);
    let mut out = Vec::new();
    if !secs.is_empty() {
        out.push(format!("Critical {}, Important {}, Minor {}", count("critical"), count("important"), count("minor")));
    }
    let Some(minor) = secs.iter().find(|x| x.name == "minor") else {
        out.push("no Minor section".to_string());
        return out;
    };
    for (i, it) in items(&minor.body).iter().enumerate() {
        out.push(format!("{}. {}", i + 1, it.text.lines().next().unwrap_or("").chars().take(160).collect::<String>()));
    }
    out
}

/// A security review's label at the start of a heading or a bold lead: `C`, `H`, `M` or `L` and a
/// number (`### M1 — Medium`, `## H1 (High)`, `**L1. …**`). `I1` and `Info` are not findings.
fn security_label(l: &str) -> Option<String> {
    let r = l.trim_start_matches(['#', ' ', '*', '_']);
    let first = r.chars().next().filter(|c| matches!(c, 'C' | 'H' | 'M' | 'L'))?;
    let digits: String = r[1..].chars().take_while(char::is_ascii_digit).collect();
    let after = &r[1 + digits.len()..];
    (!digits.is_empty() && !after.starts_with(|c: char| c.is_alphanumeric())).then(|| format!("{first}{digits}"))
}

/// The labelled findings of a security review, each with its text up to the next finding, or to the
/// next heading at its own level or above (any heading, for a bold-led one).
fn security_findings(lines: &[&str]) -> Vec<(String, String)> {
    let hs = headings(lines);
    let level_at = |i: usize| hs.iter().find(|h| h.line == i).map(|h| h.level);
    let mut fenced = false;
    let mut starts: Vec<(usize, Option<usize>, String)> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if l.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        let lead = level_at(i).is_some() || l.starts_with("**");
        if fenced || !lead {
            continue;
        }
        if let Some(label) = security_label(l) {
            starts.push((i, level_at(i), label));
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(k, (a, level, label))| {
            let next = starts.get(k + 1).map_or(lines.len(), |n| n.0);
            // a bold-led finding also ends at the next bold lead (`**Info.**` after the last one)
            let next = if level.is_none() { (a + 1..next).find(|&i| lines[i].starts_with("**")).unwrap_or(next) } else { next };
            let heading_end = hs
                .iter()
                .find(|h| h.line > *a && level.is_none_or(|lv| h.level <= lv))
                .map_or(lines.len(), |h| h.line);
            (label.clone(), trim_blank(&lines[*a..next.min(heading_end)]))
        })
        .collect()
}

/// What one review gives the findings file: its parts, and a line saying what was taken.
fn cut(name: &str, text: &str, minors: Option<&[usize]>) -> (Vec<String>, String) {
    let lines: Vec<&str> = text.lines().collect();
    let secs = sections(&lines);
    let mut parts: Vec<String> = Vec::new();
    if secs.is_empty() {
        // a re-review of a security review names its labels too; its verdict words say which it is
        let rereview = text.contains("ADDRESSED")
            || headings(&lines).iter().any(|h| ["finding verdicts", "new breakage"].iter().any(|k| h.text.to_lowercase().starts_with(k)));
        let security = if rereview { Vec::new() } else { security_findings(&lines) };
        if minors.is_some() {
            die(&format!("--minor {name}: this review has no Minor section (a re-review's or a security review's findings are taken whole)"), 2)
        }
        if !security.is_empty() {
            let labels: Vec<&str> = security.iter().map(|(l, _)| l.as_str()).collect();
            let said = format!("{name}: security findings {} (Info items are left out; rule one in with --rulings)", labels.join(", "));
            return (security.into_iter().map(|(_, t)| t).collect(), said);
        }
        parts.extend(rereview_findings(&lines));
        let n = parts.len();
        return (parts, format!("{name}: {n} re-review block(s)"));
    }
    for sec in secs.iter().filter(|x| x.name != "minor" && !says_none(&x.body)) {
        parts.push(format!("{}\n\n{}", sec.head, trim_blank(&sec.body)));
    }
    let mut said = format!("{name}: {} section(s)", parts.len());
    if let Some(chosen) = minors {
        let listed = secs.iter().find(|x| x.name == "minor").map(|m| items(&m.body)).unwrap_or_default();
        let mut picked: Vec<usize> = Vec::new();
        for &n in chosen {
            let by_label: Vec<usize> = (0..listed.len()).filter(|&i| listed[i].label == Some(n)).collect();
            if n > listed.len() && by_label.is_empty() {
                die(&format!("--minor {n}: {name} lists {} Minor item(s)", listed.len()), 2)
            }
            picked.extend((n <= listed.len()).then_some(n - 1));
            picked.extend(by_label);
        }
        picked.sort_unstable();
        picked.dedup();
        said += &format!(", {} Minor(s)", picked.len());
        let texts: Vec<&str> = picked.iter().map(|&i| listed[i].text.as_str()).collect();
        parts.push(format!("#### Minors ruled into this round\n\n{}", texts.join("\n\n")));
    }
    (parts, said)
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map_or(path.to_string(), |n| n.to_string_lossy().into_owned())
}

pub fn cmd_findings(args: &[String]) {
    let spec = Spec {
        verb: "findings",
        flags: &[("--review", Val, "<review.md>"), ("--round", Val, "<R>"), ("--minor", Val, "[<review>:]<n,...>"), ("--rulings", Val, "<file|->"), ("--list", Switch, "")],
    };
    let p = parse(&spec, args);
    if p.pos.len() > 1 {
        die(&format!("unexpected argument(s): {}\n{USAGE}", p.pos[1..].join(" ")), 2)
    }
    let Some(task) = p.pos.first().cloned().filter(|x| !x.is_empty()) else { die(USAGE, 2) };
    let reviews: Vec<String> = p.vals.iter().filter(|(f, v)| f == "--review" && !v.is_empty()).map(|(_, v)| v.clone()).collect();
    if reviews.is_empty() {
        die(USAGE, 2)
    }
    let read = |r: &String| std::fs::read_to_string(r).unwrap_or_else(|e| die(&format!("--review {r}: {e}"), 2));
    if p.on("--list") {
        if let Some(f) = ["--minor", "--rulings", "--round"].into_iter().find(|f| p.get(f).is_some()) {
            die(&format!("{f} cannot go with --list: --list only prints\n{USAGE}"), 2)
        }
        if reviews.len() > 1 {
            die(&format!("--list reads one review\n{USAGE}"), 2)
        }
        list_lines(&read(&reviews[0])).iter().for_each(|l| println!("{l}"));
        return;
    }
    // `--minor n,…` names the one review's Minors; with several reviews, `--minor <review>:n,…`.
    let mut minors: Vec<Option<Vec<usize>>> = vec![None; reviews.len()];
    for m in p.vals.iter().filter(|(f, v)| f == "--minor" && !v.is_empty()).map(|(_, v)| v) {
        let (at, nums) = match m.rsplit_once(':') {
            Some((r, n)) => {
                let at = reviews.iter().position(|x| x == r || file_name(x) == r).unwrap_or_else(|| {
                    die(&format!("--minor {m}: {r} is not one of the --review files ({})", reviews.iter().map(|x| file_name(x)).collect::<Vec<_>>().join(", ")), 2)
                });
                (at, n)
            }
            None if reviews.len() == 1 => (0, m.as_str()),
            None => die(&format!("--minor {m}: with several --review files, name the review: --minor <review>:{m}"), 2),
        };
        minors[at].get_or_insert_with(Vec::new).extend(minor_numbers(nums));
    }
    if let Some(r) = p.get("--round").filter(|r| r.is_empty() || !r.chars().all(|c| c.is_ascii_digit())) {
        die(&format!("--round {r}: a number\n{USAGE}"), 2)
    }

    let t = resolve(&p);
    let evs = load(&t);
    let workspace = crate::review::abs(t.jsonl.trim_end_matches("/progress.jsonl"));
    let fixes = evs.iter().filter(|e| kind_of(e) == "fix" && s(e, "task") == task).count();
    let round = p.get("--round").unwrap_or_else(|| (fixes + 1).to_string());
    let file = format!("{workspace}/task-{task}-findings-r{round}.md");
    if std::path::Path::new(&file).exists() {
        die(&format!("{file} exists; not overwritten"), 1)
    }

    let several = reviews.len() > 1;
    let mut parts: Vec<String> = Vec::new();
    let mut said: Vec<String> = Vec::new();
    for (r, chosen) in reviews.iter().zip(&minors) {
        let (got, line) = cut(&file_name(r), &read(r), chosen.as_deref());
        said.push(line);
        if several && !got.is_empty() {
            parts.push(format!("## From {}", file_name(r)));
        }
        parts.extend(got);
    }
    if parts.is_empty() {
        let names = reviews.iter().map(|x| file_name(x)).collect::<Vec<_>>().join(", ");
        die(&format!("nothing to fix in {names}: record a clean review (regesta review {task} --verdict clean ...)"), 1)
    }

    let from = reviews.iter().map(|r| format!("`{}`", file_name(r))).collect::<Vec<_>>().join(", ");
    let mut out = vec![format!("# Task {task}, fix round {round} — findings (from {from})")];
    out.extend(parts);
    if let Some(r) = p.get("--rulings") {
        let rulings = if r == "-" {
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf).unwrap_or_else(|e| die(&format!("--rulings -: {e}"), 2));
            buf
        } else {
            std::fs::read_to_string(&r).unwrap_or_else(|e| die(&format!("--rulings {r}: {e}"), 2))
        };
        if rulings.trim().is_empty() {
            die("--rulings is empty", 2)
        }
        out.push(format!("#### The controller's rulings\n\n{}", rulings.trim_matches('\n')));
    }
    if let Err(e) = std::fs::create_dir_all(&workspace).and_then(|_| std::fs::write(&file, out.join("\n\n") + "\n")) {
        die(&format!("cannot write {file}: {e}"), 1)
    }
    let through = ["--plan", "--dir"].iter().filter_map(|f| p.get(f).map(|v| format!(" {f} {v}"))).collect::<String>();
    for l in said.iter().filter(|l| several || l.contains("security findings")) {
        println!("{l}");
    }
    println!("wrote {file}");
    let args = format!("{task} --findings {file} --round {round}{through}");
    // `rounds` runs the fixer, the gate and the re-review as one Workflow, for a task and for `final` (0.29.0)
    println!("next: regesta rounds {args}");
    println!("or by hand: regesta fix-prompt {args}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ls(t: &str) -> Vec<&str> {
        t.lines().collect()
    }

    #[test]
    fn a_section_runs_to_the_next_heading_and_none_is_left_out() {
        let t = "# T\n\n### Issues\n\n#### Critical (Must Fix)\n\nNone.\n\n#### Important (Should Fix)\n\n1. **a**\n   more\n\n#### Minor (Nice to Have)\n\n- x\n\n### Assessment\n\nok\n";
        let secs = sections(&ls(t));
        assert_eq!(secs.iter().map(|x| x.name).collect::<Vec<_>>(), ["critical", "important", "minor"]);
        assert!(says_none(&secs[0].body));
        assert_eq!(trim_blank(&secs[1].body), "1. **a**\n   more");
        assert_eq!(trim_blank(&secs[2].body), "- x");
    }

    #[test]
    fn a_none_bullet_is_no_finding_but_a_bullet_that_starts_with_no_is() {
        // a Copilot review held only "- None identified." under its Critical heading
        let t = "#### Critical (Must Fix)\n\n- None identified.\n\n#### Important (Should Fix)\n\n* No test covers the refusal.\n\n#### Minor (Nice to Have)\n\n* None.\n";
        assert_eq!(review_counts(t), Ok((0, 1, 0)));
    }

    #[test]
    fn a_finding_written_as_a_heading_under_its_section_is_counted_and_kept() {
        // a real plan's Task 6: the finding was `#### <title>` straight under `#### Important`
        let t = "### Issues\n\n#### Critical (Must Fix)\n\nNone.\n\n#### Important (Should Fix)\n\n#### `unknown_seen` success path is untested (messages.rs)\nOnly the 404 refusals reach it.\n\n#### Minor (Nice to Have)\n\n- one\n- two\n\n#### Named-risk checks (what I checked)\n\n- x\n- y\n\n### Assessment\n";
        assert_eq!(review_counts(t), Ok((0, 1, 2)));
        let lines = ls(t);
        let secs = sections(&lines);
        assert_eq!(trim_blank(&secs[1].body), "#### `unknown_seen` success path is untested (messages.rs)\nOnly the 404 refusals reach it.");
    }

    #[test]
    fn a_checks_part_after_the_findings_is_not_counted() {
        let minors = |m: &str| review_counts(&format!("#### Critical\n\nNone.\n\n#### Important\n\nNone.\n\n#### Minor (Nice to Have)\n\n{m}\n### Assessment\n")).map(|c| c.2);
        // a real plan's Task 6: bullets, then a plain line and its bullets
        assert_eq!(minors("- **a.kt:1: one.** why\n- **b.kt:2: two.**\n\nChecks I ran (read-only, no tests):\n- Risk x: read y.\n- Insets parity.\n"), Ok(2));
        // a real plan's Task 4: numbered entries, then `Checks run:`
        assert_eq!(minors("1. **one.**\n2. **two.**\n\nChecks run:\n- a\n- b\n- c\n"), Ok(2));
        // an intro before the first finding, a blank line between findings and a lazy continuation stay findings
        assert_eq!(minors("Small things:\n- a\n\n- b\ncontinues here\n- c\n"), Ok(3));
    }

    /// A structured review with the given Critical, Important and Minor bodies and a closing Assessment.
    fn review(c: &str, i: &str, m: &str) -> String {
        format!("### Issues\n\n#### Critical (Must Fix)\n\n{c}\n#### Important (Should Fix)\n\n{i}\n#### Minor (Nice to Have)\n\n{m}\n### Assessment\n")
    }

    #[test]
    fn a_plain_line_that_does_not_end_with_a_colon_does_not_end_the_findings() {
        // reviewer probe b: an explanation at column 0 between numbered findings
        let t = review("None.\n", "None.\n", "1. `a.rs:3` stale comment.\n\nThe comment says the old shape; the new one adds a field.\n\n2. `b.rs:9` a name that misleads.\n3. `c.rs:1` a test that sleeps.\n");
        assert_eq!(review_counts(&t), Ok((0, 0, 3)));
        let lines = ls(&t);
        let minor = sections(&lines).pop().unwrap();
        assert_eq!(items(&minor.body).len(), 3);
    }

    #[test]
    fn a_heading_led_section_ends_at_a_heading_of_checks_and_is_listed_by_its_headings() {
        // reviewer probe a, and the template's `#### Named-risk checks` (a real plan's Task 11)
        let t = review("None.\n", "None.\n", "#### A stale comment at a.rs:3\nIt says the old thing.\n\n#### Named-risk checks (what I checked)\n\n- read x\n- read y\n");
        assert_eq!(review_counts(&t), Ok((0, 0, 1)));
        let lines = ls(&t);
        let minor = sections(&lines).pop().unwrap();
        let listed = items(&minor.body);
        assert_eq!(listed.len(), 1);
        assert!(listed[0].text.starts_with("#### A stale comment"));
    }

    #[test]
    fn a_finding_title_with_the_word_checks_or_notes_in_it_is_still_a_finding() {
        // reviewer probe e: only a title that starts with the word is a heading of checks or notes
        let t = review("None.\n", "#### The bounds checks in parse() are inverted\n`p.rs:40` accepts len+1.\n\n#### Missing notes on the retry path\n`r.rs:12` swallows the error.\n", "None.\n");
        assert_eq!(review_counts(&t), Ok((0, 2, 0)));
    }

    #[test]
    fn a_checks_heading_after_a_section_ends_it_and_the_list_leaves_it_out() {
        // the prompts ask for `#### Checks`, after the findings
        let t = review("None.\n", "None.\n", "- a\n- b\n\n#### Checks\n\n- read x\n- read y\n- ran z\n");
        assert_eq!(review_counts(&t), Ok((0, 0, 2)));
        assert_eq!(list_lines(&t), ["Critical 0, Important 0, Minor 2", "1. - a", "2. - b"]);
    }

    #[test]
    fn a_bullet_that_says_no_issues_is_none() {
        // reviewer probe d
        let t = review("- No issues found.\n", "- No Problems.\n", "* No test covers the refusal.\n");
        assert_eq!(review_counts(&t), Ok((0, 0, 1)));
    }

    #[test]
    fn the_list_prints_the_counts_that_the_handback_records() {
        // a bold-led Important: the list counted the bullets under the bold line and said 2
        let t = review("None.\n", "**I1. A race at b.rs:9.**\n- it can lose a write\n- and a read\n", "- one\n- two\n");
        assert_eq!(list_lines(&t)[0], "Critical 0, Important 1, Minor 2");
        assert_eq!(list_lines(&t)[1], "1. - one");
    }

    #[test]
    fn items_are_bullets_or_numbered_entries_with_their_continuations_and_labels() {
        let body = ls("- **m1. first**\n  more\n\n- plain\n3. numbered\n   cont\n");
        let it = items(&body);
        assert_eq!(it.len(), 3);
        assert_eq!(it[0].text, "- **m1. first**\n  more");
        assert_eq!(it[0].label, Some(1));
        assert_eq!(it[1].label, None);
        assert_eq!(it[2].text, "3. numbered\n   cont");
    }

    #[test]
    fn a_bold_lead_is_one_item_with_the_bullets_beneath_it() {
        // `--minor 1` took the first bullet under `**M1.**`, and the fix line under it was lost
        let body = ls("**M1. Over-built.** `a.cpp:51`\n- why it cannot happen\n- drop the clause\n\n**M-2. Leftover file.**\n- fix: round trip\n");
        let it = items(&body);
        assert_eq!(it.len(), 2);
        assert_eq!(it[0].text, "**M1. Over-built.** `a.cpp:51`\n- why it cannot happen\n- drop the clause");
        assert_eq!(it[0].label, Some(1));
        assert_eq!(it[1].text, "**M-2. Leftover file.**\n- fix: round trip");
    }

    #[test]
    fn a_label_needs_a_digit_run_and_no_letter_after_it() {
        assert_eq!(label_of("**M12.** x"), Some(12));
        assert_eq!(label_of("`m2`: x"), Some(2));
        assert_eq!(label_of("many things"), None);
        assert_eq!(label_of("m3x"), None);
    }

    #[test]
    fn a_negated_new_breakage_is_not_a_finding() {
        assert!(!new_breakage_named("Fix round: no new Critical/Important breakage."));
        assert!(new_breakage_named("- New Important: on API 26 it fails"));
    }

    #[test]
    fn a_re_review_yields_not_addressed_and_new_breakage_findings_only() {
        let t = "# R\n\n### Finding Verdicts\n\n- **1** ADDRESSED.\n  - detail\n- **2** NOT ADDRESSED (Minor).\n  - why\n\n### New Breakage in the Fix Diff\n\n**Important, `a.kt:1`: it breaks.**\n\n- What: x\n\n**Minor, `b.kt`: small.**\n\n### Verdict\n\nNo new Critical or Important breakage.\n";
        let f = rereview_findings(&ls(t));
        assert_eq!(f, ["- **2** NOT ADDRESSED (Minor).\n  - why", "**Important, `a.kt:1`: it breaks.**", "- What: x"]);
    }

    #[test]
    fn a_re_review_verdict_on_a_continuation_line_counts_once_for_its_finding() {
        // a real plan's Task 1 re-review: the verdict sat on the line under the finding
        let t = "### Finding Verdicts\n\n- **I1. The box.**\n  ADDRESSED.\n- **M1. Half fixed.**\n  - README half: ADDRESSED.\n  - Code half: NOT ADDRESSED.\n\n### New Breakage in the Fix Diff\n\n- **Minor: a stale comment.**\n\n### Verdict\n\nADDRESSED in part.\n";
        let r = rereview_counts(t).unwrap();
        assert_eq!((r.addressed, r.open, r.new_blocking, r.new_minor), (1, 1, 0, 1));
    }

    #[test]
    fn rereview_counts_a_list_under_a_severity_lead_line() {
        // the shape of a real final re-review, round 1, with synthetic text
        let t = "### Finding Verdicts\n\n- **1** ADDRESSED.\n\n### New Breakage in the Fix Diff\nMinor (for the board; the fix follows the brief):\n1. **Two in a row.**\n   - What happens: x.\n2. **A put-back.** y.\n\n### Out-of-Scope Observations\n- **A Connect.** z.\n";
        let r = rereview_counts(t).unwrap();
        assert_eq!((r.new_blocking, r.new_minor), (0, 2));
        // a bold lead, then a lead with no list under it: one finding
        let t = "### New Breakage\n\n**Important:**\n\n- a.kt: it breaks.\n\nMinor (cosmetic):\n\nA stale comment.\n";
        let r = rereview_counts(t).unwrap();
        assert_eq!((r.new_blocking, r.new_minor), (1, 1));
    }

    #[test]
    fn a_severity_word_in_a_sentence_or_a_title_is_no_lead_line() {
        // the review's shapes: a sentence, a finding title with a colon, and a note after a lead's list
        let r = rereview_counts("### New Breakage\n\nImportant to note: none of this blocks.\n").unwrap();
        assert_eq!((r.new_blocking, r.new_minor), (0, 0));
        let r = rereview_counts("### New Breakage\n\n**Important: the put-back races Disconnect:**\n- What happens: x\n- Fix: y\n").unwrap();
        assert_eq!((r.new_blocking, r.new_minor), (1, 0));
        let r = rereview_counts("### New Breakage\n\nMinor (for the board):\n1. a\n2. b\n\n**Note:** neither blocks.\n").unwrap();
        assert_eq!((r.new_blocking, r.new_minor), (0, 2));
    }

    #[test]
    fn a_parenthesised_line_is_none_only_as_a_bare_none_word_and_a_word_that_starts_with_none_is_a_finding() {
        let count = |line: &str| review_counts(&review(&format!("{line}\n"), "None.\n", "None.\n")).map(|c| c.0);
        for none in ["(none)", "(None.)", "_(n/a)_", "- (none)", "None.", "None of these block this task."] {
            assert_eq!(count(none), Ok(0), "{none}");
        }
        // review of 0.24.0, I1 and M1: these counted 0 and left the fixer's file
        for finding in [
            "(none of the callers check the error from save() at a.rs:9)",
            "(no test covers the retry path at a.rs:4)",
            "Nonexistent config path at a.rs:3 panics on start.",
            "Nonetheless the retry loop spins at b.rs:2.",
        ] {
            assert_eq!(count(finding), Ok(1), "{finding}");
        }
    }
}
