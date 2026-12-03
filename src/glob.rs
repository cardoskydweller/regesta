//! Expanding a `--plans` pattern the way the shell would have: `*`, `?` and
//! `[...]` within one path component (no `**`), names starting with `.`
//! matched only by a pattern that starts with `.`, results sorted. A pattern
//! with no metacharacters is returned as-is, so a plain path still works.

use std::fs;

fn has_meta(s: &str) -> bool {
    s.contains(['*', '?', '['])
}

/// Does `name` match one component pattern?
pub fn matches(pat: &str, name: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let n: Vec<char> = name.chars().collect();
    if name.starts_with('.') && !pat.starts_with('.') {
        return false;
    }
    m(&p, &n)
}

fn m(p: &[char], n: &[char]) -> bool {
    match p.first() {
        None => n.is_empty(),
        Some('*') => (0..=n.len()).any(|i| m(&p[1..], &n[i..])),
        Some('?') => !n.is_empty() && m(&p[1..], &n[1..]),
        Some('[') => {
            let Some(close) = p.iter().skip(2).position(|c| *c == ']').map(|i| i + 2) else {
                return n.first() == Some(&'[') && m(&p[1..], &n[1..]);
            };
            let Some(&c) = n.first() else { return false };
            let mut set = &p[1..close];
            let negate = matches!(set.first(), Some('!') | Some('^'));
            if negate {
                set = &set[1..];
            }
            let mut hit = false;
            let mut i = 0;
            while i < set.len() {
                if i + 2 < set.len() && set[i + 1] == '-' {
                    hit |= set[i] <= c && c <= set[i + 2];
                    i += 3;
                } else {
                    hit |= set[i] == c;
                    i += 1;
                }
            }
            hit != negate && m(&p[close + 1..], &n[1..])
        }
        Some(&ch) => n.first() == Some(&ch) && m(&p[1..], &n[1..]),
    }
}

/// Every existing path the pattern names, sorted; a pattern without
/// metacharacters is returned unchanged (whether or not it exists).
pub fn expand(pattern: &str) -> Vec<String> {
    // A quoted `~/…` reaches the tool as typed: the shell expands `~` only when it is not quoted.
    let home = pattern.strip_prefix("~/").zip(std::env::var("HOME").ok()).map(|(rest, h)| format!("{}/{rest}", h.trim_end_matches('/')));
    let pattern = home.as_deref().unwrap_or(pattern);
    if !has_meta(pattern) {
        return vec![pattern.to_string()];
    }
    let absolute = pattern.starts_with('/');
    let mut bases: Vec<String> = vec![if absolute { "/".into() } else { String::new() }];
    let parts: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    for (i, part) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        let mut next = Vec::new();
        for b in &bases {
            let join = |name: &str| if b.is_empty() || b.ends_with('/') { format!("{b}{name}") } else { format!("{b}/{name}") };
            if !has_meta(part) {
                let cand = join(part);
                if last || std::path::Path::new(&cand).is_dir() {
                    next.push(cand);
                }
                continue;
            }
            let dir = if b.is_empty() { ".".to_string() } else { b.clone() };
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            let mut names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            for name in names.into_iter().filter(|nm| matches(part, nm)) {
                let cand = join(&name);
                if last || std::path::Path::new(&cand).is_dir() {
                    next.push(cand);
                }
            }
        }
        bases = next;
    }
    let mut out: Vec<String> = bases.into_iter().filter(|p| std::path::Path::new(p).exists()).collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_patterns() {
        assert!(matches("2026-10-07-m1-*.md", "2026-10-07-m1-server.md"));
        assert!(!matches("2026-10-07-m1-*.md", "2026-10-07-m2-server.md"));
        assert!(matches("t?.md", "ta.md"));
        assert!(matches("t[ab].md", "tb.md"));
        assert!(!matches("t[!ab].md", "tb.md"));
        assert!(matches("t[a-c].md", "tc.md"));
        assert!(!matches("*", ".hidden"));
        assert!(matches(".*", ".hidden"));
    }
}
