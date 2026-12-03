//! A reviewer's inputs, frozen at prompt time (0.21.0): every file the prompt names, and the prompt, copied into
//! `<prompt stem>-inputs/` with `SHA256SUMS` and `inputs.json`. Seen 2026-11-10
//! in a real plan: a task's report file gained a "## Fix round 1" section after the review was written, so what the
//! reviewer read could not be proven.

use crate::die;
use serde_json::{Value, json};
use std::path::Path;

/// Freezes `prompt` and `inputs` (each once, in that order) and returns the line to print: `froze: <dir> (<n> files)`,
/// or `kept <dir>` when a folder for this prompt already holds the same SHA256SUMS. A folder that differs is never
/// written over: the next free `<stem>-inputs-<k>/` is.
pub(crate) fn freeze(prompt: &str, inputs: &[String], verb: &str, task: &str, round: Option<u64>, repos: Value) -> String {
    let mut names: Vec<String> = vec!["SHA256SUMS".into(), "inputs.json".into()];
    let mut files: Vec<(String, String, Vec<u8>, String)> = Vec::new();
    for path in std::iter::once(prompt).chain(inputs.iter().map(String::as_str)) {
        if files.iter().any(|f| f.0 == path) {
            continue;
        }
        let bytes = std::fs::read(path).unwrap_or_else(|e| die(&format!("freeze: cannot read {path}: {e}"), 1));
        let base = Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        // two inputs with one base name: the later one is `2-<name>`, `3-<name>`, …
        let name = (1..).map(|k| if k == 1 { base.clone() } else { format!("{k}-{base}") }).find(|n| !names.contains(n)).unwrap_or_default();
        names.push(name.clone());
        let sum = toolcrates_sha256::hex(&bytes);
        files.push((path.to_string(), name, bytes, sum));
    }
    let sums: String = files.iter().map(|(_, name, _, sum)| format!("{sum}  {name}\n")).collect();
    let stem = prompt.strip_suffix(".md").unwrap_or(prompt);
    let mut k = 0;
    loop {
        k += 1;
        let dir = if k == 1 { format!("{stem}-inputs") } else { format!("{stem}-inputs-{k}") };
        if std::fs::read_to_string(format!("{dir}/SHA256SUMS")).is_ok_and(|old| old == sums) {
            return format!("kept {dir}");
        }
        if Path::new(&dir).exists() {
            continue;
        }
        let meta = json!({
            "verb": verb,
            "task": task,
            "round": round,
            "ledger": crate::VERSION,
            "time": crate::events::now_ts(),
            "repos": repos,
            "prompt": files[0].1,
            "files": files.iter().map(|(path, name, _, sum)| json!({"path": path, "name": name, "sha256": sum})).collect::<Vec<_>>(),
        });
        let write = |name: &str, bytes: &[u8]| {
            std::fs::write(format!("{dir}/{name}"), bytes).unwrap_or_else(|e| die(&format!("freeze: cannot write {dir}/{name}: {e}"), 1))
        };
        std::fs::create_dir(&dir).unwrap_or_else(|e| die(&format!("freeze: cannot create {dir}: {e}"), 1));
        for (_, name, bytes, _) in &files {
            write(name, bytes);
        }
        write("SHA256SUMS", sums.as_bytes());
        write("inputs.json", (serde_json::to_string_pretty(&meta).unwrap_or_default() + "\n").as_bytes());
        return format!("froze: {dir} ({} files)", files.len());
    }
}
