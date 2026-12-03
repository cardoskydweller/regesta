//! The few pieces of jq's semantics the 0.2.0 renderer relied on, reproduced so
//! the Rust build prints byte-for-byte what `jq` printed: value ordering (used
//! by `sort_by`/`group_by`/`max`), string interpolation, truthiness, `//`,
//! `join`, `@tsv`, and pretty printing.

use serde_json::Value;
use std::cmp::Ordering;

fn rank(v: &Value) -> u8 {
    match v {
        Value::Null => 0,
        Value::Bool(false) => 1,
        Value::Bool(true) => 2,
        Value::Number(_) => 3,
        Value::String(_) => 4,
        Value::Array(_) => 5,
        Value::Object(_) => 6,
    }
}

/// jq's total order over values: null < false < true < numbers < strings <
/// arrays < objects; strings by bytes, arrays element-wise, objects by their
/// sorted key lists and then by values in key order.
pub fn cmp(a: &Value, b: &Value) -> Ordering {
    let (ra, rb) = (rank(a), rank(b));
    if ra != rb {
        return ra.cmp(&rb);
    }
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap_or(0.0), y.as_f64().unwrap_or(0.0));
            x.partial_cmp(&y).unwrap_or(Ordering::Equal)
        }
        (Value::String(x), Value::String(y)) => x.as_bytes().cmp(y.as_bytes()),
        (Value::Array(x), Value::Array(y)) => {
            for (p, q) in x.iter().zip(y.iter()) {
                let o = cmp(p, q);
                if o != Ordering::Equal {
                    return o;
                }
            }
            x.len().cmp(&y.len())
        }
        (Value::Object(x), Value::Object(y)) => {
            let mut kx: Vec<&String> = x.keys().collect();
            let mut ky: Vec<&String> = y.keys().collect();
            kx.sort();
            ky.sort();
            let o = kx.cmp(&ky);
            if o != Ordering::Equal {
                return o;
            }
            for k in kx {
                let o = cmp(&x[k.as_str()], &y[k.as_str()]);
                if o != Ordering::Equal {
                    return o;
                }
            }
            Ordering::Equal
        }
        _ => Ordering::Equal,
    }
}

/// `"\(.x)"`, `tostring` and `jq -r`: a string as itself, anything else as compact JSON.
pub fn s(v: &Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        other => other.to_string(),
    }
}

/// A field of an object, `null` when absent (jq's `.x` on a missing key).
pub fn get<'a>(v: &'a Value, key: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    v.get(key).unwrap_or(&NULL)
}

/// jq truthiness: everything but `null` and `false`.
pub fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

/// `a // b`.
pub fn alt<'a>(a: &'a Value, b: &'a Value) -> &'a Value {
    if truthy(a) { a } else { b }
}

/// `"prefix" + x`: jq adds `null` as nothing; a string concatenates.
pub fn plus(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        other => s(other),
    }
}

/// One element of `join(sep)` (jq 1.7): null is empty, scalars are `tostring`.
pub fn join_part(v: &Value) -> String {
    plus(v)
}

/// One field of `@tsv`, escaped the way jq escapes it.
pub fn tsv(v: &Value) -> String {
    plus(v)
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

/// jq's default (pretty) output: two-space indent, keys in insertion order.
pub fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| "null".into())
}

/// A stable sort by a jq-ordered key (jq's `sort_by` is stable).
pub fn sort_by<T>(items: &mut [T], key: impl Fn(&T) -> Value) {
    items.sort_by(|a, b| cmp(&key(a), &key(b)));
}

/// `group_by(key)`: stable sort, then runs of equal keys.
pub fn group_by<T: Clone>(mut items: Vec<T>, key: impl Fn(&T) -> Value) -> Vec<Vec<T>> {
    sort_by(&mut items, &key);
    let mut groups: Vec<Vec<T>> = Vec::new();
    let mut last: Option<Value> = None;
    for it in items {
        let k = key(&it);
        match (&last, groups.last_mut()) {
            (Some(l), Some(g)) if cmp(l, &k) == Ordering::Equal => g.push(it),
            _ => groups.push(vec![it]),
        }
        last = Some(k);
    }
    groups
}

/// printf's `%-Ns` in bash: pads by bytes, not characters.
pub fn pad_bytes(x: &str, n: usize) -> String {
    let mut out = x.to_string();
    while out.len() < n {
        out.push(' ');
    }
    out
}

/// The `pad($n)` the 0.2.0 `where` renderer defined: by codepoints (jq's `length`).
pub fn pad_chars(x: &str, n: usize) -> String {
    let len = x.chars().count();
    if len < n { format!("{x}{}", " ".repeat(n - len)) } else { x.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn order_matches_jq() {
        let mut v = vec![json!("b"), json!(2), json!(null), json!([1]), json!("a"), json!(true), json!(false), json!(1)];
        sort_by(&mut v, |x| x.clone());
        assert_eq!(v, vec![json!(null), json!(false), json!(true), json!(1), json!(2), json!("a"), json!("b"), json!([1])]);
    }

    #[test]
    fn pads_like_bash_printf_and_jq() {
        assert_eq!(pad_bytes("—", 5), "—  ");
        assert_eq!(pad_chars("—", 5), "—    ");
    }

    #[test]
    fn group_by_is_stable() {
        let v = vec![(2, 'a'), (1, 'b'), (2, 'c'), (1, 'd')];
        let g = group_by(v, |x| json!(x.0));
        assert_eq!(g, vec![vec![(1, 'b'), (1, 'd')], vec![(2, 'a'), (2, 'c')]]);
    }

    #[test]
    fn tsv_escapes() {
        assert_eq!(tsv(&json!("a\tb\\c")), "a\\tb\\\\c");
        assert_eq!(tsv(&json!(null)), "");
    }
}
