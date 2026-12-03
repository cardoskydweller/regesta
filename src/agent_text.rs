//! `--agent-text` (0.21.0): the Agent call's whole prompt, so the controller pastes one block. Seen 2026-11-10
//! in a real plan: the same ~15 rule lines were retyped in 13 implementer and fixer dispatches and 17
//! reviewer dispatches.

use crate::die;
use serde_json::Value;
use std::path::Path;

/// The block: the verb's dispatch sentence, then `<workspace>/dispatch-lines.md`'s `## all` and `## <role>` sections,
/// with `{task}`, `{plan}` and `{scratch}` (gate.json's) filled. Any other `{name}` is refused. Every refusal exits 1,
/// so a verb calls this before it writes a file.
pub(crate) fn block(workspace: &str, role: &str, task: &str, plan: Option<&Path>, sentence: &str) -> String {
    let path = format!("{workspace}/dispatch-lines.md");
    let src = std::fs::read_to_string(&path).unwrap_or_else(|e| die(&format!("--agent-text: cannot read {path}: {e}; nothing written"), 1));
    let section = |name: &str| -> String {
        let heading = format!("## {name}");
        let mut lines = src.lines().skip_while(|l| l.trim_end() != heading);
        if lines.next().is_none() {
            die(&format!("--agent-text: {path} has no `{heading}` section; nothing written"), 1)
        }
        let body = lines.take_while(|l| !l.starts_with("## ")).map(String::from).collect();
        crate::review::trim_blank_edges(body).join("\n")
    };
    let text = format!("{}\n\n{}", section("all"), section(role));
    let scratch = std::fs::read_to_string(format!("{workspace}/gate.json"))
        .ok()
        .and_then(|g| serde_json::from_str::<Value>(&g).ok()?.get("scratch")?.as_str().map(String::from));

    // Outside a code fence, every `{…}` on a line must be exactly a placeholder: `{Task}` or `{ task }` would
    // otherwise reach the agent unfilled (review of 0.21.0, M1). A fenced code example is copied as written.
    let mut lines: Vec<String> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        let fence = ["```", "~~~"].iter().any(|f| line.trim_start().starts_with(f));
        if fenced || fence {
            fenced ^= fence;
            lines.push(line.to_string());
            continue;
        }
        let mut out = String::new();
        let mut rest = line;
        while let Some((before, after)) = rest.split_once('{') {
            out.push_str(before);
            let Some((name, tail)) = after.split_once('}') else {
                out.push('{');
                rest = after;
                continue;
            };
            match name {
                "task" => out.push_str(task),
                "plan" => match plan {
                    Some(p) => out.push_str(&p.to_string_lossy()),
                    None => die(&format!("--agent-text: {path} names {{plan}}, and the ledger names no plan file that exists; nothing written"), 1),
                },
                "scratch" => match &scratch {
                    Some(s) => out.push_str(s),
                    None => die(&format!("--agent-text: {path} names {{scratch}}, and {workspace}/gate.json sets no \"scratch\"; nothing written"), 1),
                },
                _ if unknown.contains(&format!("{{{name}}}")) => {}
                _ => unknown.push(format!("{{{name}}}")),
            }
            rest = tail;
        }
        out.push_str(rest);
        lines.push(out);
    }
    let out = lines.join("\n");
    if !unknown.is_empty() {
        die(&format!("--agent-text: {path} names {}; the placeholders are {{task}}, {{plan}} and {{scratch}}; nothing written", unknown.join(" ")), 1)
    }
    format!("--- agent prompt ---\n{sentence}\n\n{out}\n--- end ---")
}
