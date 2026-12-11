//! Form edits on the unexpanded YAML. The edited tree is re-emitted, then every
//! line the emitter only reformatted gets its original text back, with comments
//! and blank lines, so a one-field change is a one-line diff.

use serde::Deserialize;
use serde_json::{Map, Number, Value};
use yaml_rust2::parser::{Event, Parser};
use yaml_rust2::scanner::TScalarStyle;

/// One form edit. Path elements are mapping keys (string) or sequence indexes (number).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Op {
    /// set | unset | append | remove
    pub op: String,
    pub path: Vec<Value>,
    #[serde(default)]
    pub value: Value,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Style {
    Plain,
    Single,
    Double,
}

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Scalar {
        value: String,
        style: Style,
    },
    Map {
        entries: Vec<(Node, Node)>,
        flow: bool,
    },
    Seq {
        items: Vec<Node>,
        flow: bool,
    },
}

impl Node {
    fn is_null(&self) -> bool {
        matches!(self, Node::Scalar { value, style: Style::Plain } if matches!(value.as_str(), "" | "~" | "null" | "Null" | "NULL"))
    }

    fn key_str(&self) -> Option<&str> {
        match self {
            Node::Scalar { value, .. } => Some(value),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------- parsing

fn parse_doc(text: &str) -> Result<Node, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut p = Parser::new_from_str(text);
    let mut stack: Vec<Node> = Vec::new();
    let mut pending_key: Vec<Option<Node>> = Vec::new();
    let mut root: Option<Node> = None;
    let mut docs = 0;
    loop {
        let (ev, mark) = p.next_token().map_err(|e| e.to_string())?;
        let node = match ev {
            Event::StreamEnd => break,
            Event::DocumentStart => {
                docs += 1;
                if docs > 1 {
                    return Err("the config must be a single YAML document".into());
                }
                continue;
            }
            Event::Alias(_) => {
                return Err("YAML aliases are not supported in the config editor".into());
            }
            Event::Scalar(v, style, anchor, _) => {
                if anchor != 0 {
                    return Err("YAML anchors are not supported in the config editor".into());
                }
                let style = match style {
                    TScalarStyle::SingleQuoted => Style::Single,
                    TScalarStyle::DoubleQuoted => Style::Double,
                    TScalarStyle::Plain => Style::Plain,
                    // Block scalars come back as double-quoted strings.
                    _ => Style::Double,
                };
                Node::Scalar { value: v, style }
            }
            Event::MappingStart(anchor, _) | Event::SequenceStart(anchor, _) if anchor != 0 => {
                return Err("YAML anchors are not supported in the config editor".into());
            }
            Event::MappingStart(..) => {
                let flow = chars.get(mark.index()) == Some(&'{');
                stack.push(Node::Map {
                    entries: Vec::new(),
                    flow,
                });
                pending_key.push(None);
                continue;
            }
            Event::SequenceStart(..) => {
                let flow = chars.get(mark.index()) == Some(&'[');
                stack.push(Node::Seq {
                    items: Vec::new(),
                    flow,
                });
                pending_key.push(None);
                continue;
            }
            Event::MappingEnd | Event::SequenceEnd => {
                pending_key.pop();
                stack.pop().unwrap()
            }
            _ => continue,
        };
        match stack.last_mut() {
            None => root = Some(node),
            Some(Node::Seq { items, .. }) => items.push(node),
            Some(Node::Map { entries, .. }) => {
                let slot = pending_key.last_mut().unwrap();
                match slot.take() {
                    None => *slot = Some(node),
                    Some(k) => entries.push((k, node)),
                }
            }
            Some(Node::Scalar { .. }) => unreachable!(),
        }
    }
    match root {
        None => Ok(Node::Map {
            entries: Vec::new(),
            flow: false,
        }),
        Some(n) if n.is_null() => Ok(Node::Map {
            entries: Vec::new(),
            flow: false,
        }),
        Some(n @ Node::Map { .. }) => Ok(n),
        Some(_) => Err("the config must be a YAML mapping".into()),
    }
}

/// Resolves plain scalars with the YAML 1.2 core schema.
fn resolve(value: &str, style: Style) -> Value {
    if style != Style::Plain {
        return Value::String(value.into());
    }
    match value {
        "" | "~" | "null" | "Null" | "NULL" => return Value::Null,
        "true" | "True" | "TRUE" => return Value::Bool(true),
        "false" | "False" | "FALSE" => return Value::Bool(false),
        _ => {}
    }
    let clean = value.replace('_', "");
    let int = |s: &str, radix: u32| i64::from_str_radix(s, radix).ok();
    let (neg, digits) = match clean.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, clean.strip_prefix('+').unwrap_or(&clean)),
    };
    let parsed = if let Some(h) = digits.strip_prefix("0x") {
        int(h, 16)
    } else if let Some(o) = digits.strip_prefix("0o") {
        int(o, 8)
    } else if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        int(digits, 10)
    } else {
        None
    };
    if let Some(n) = parsed {
        return Value::Number(Number::from(if neg { -n } else { n }));
    }
    let is_float = {
        let b = digits.as_bytes();
        !b.is_empty()
            && b.iter().all(|c| c.is_ascii_digit() || b".eE+-".contains(c))
            && b.iter().any(|c| c.is_ascii_digit())
            && (b[0].is_ascii_digit() || b[0] == b'.')
    };
    if is_float
        && let Ok(f) = clean.parse::<f64>()
        && let Some(n) = Number::from_f64(f)
    {
        return Value::Number(n);
    }
    Value::String(value.into())
}

fn to_value(n: &Node) -> Value {
    match n {
        Node::Scalar { value, style } => resolve(value, *style),
        Node::Seq { items, .. } => Value::Array(items.iter().map(to_value).collect()),
        Node::Map { entries, .. } => {
            let mut m = Map::new();
            for (k, v) in entries {
                let key = match to_value(k) {
                    Value::String(s) => s,
                    Value::Null => "null".into(),
                    other => other.to_string(),
                };
                m.insert(key, to_value(v));
            }
            Value::Object(m)
        }
    }
}

/// The unexpanded YAML as plain values (${VAR} stays literal).
pub fn model(text: &str) -> Result<Map<String, Value>, String> {
    match to_value(&parse_doc(text)?) {
        Value::Object(m) => Ok(m),
        _ => Err("the config must be a YAML mapping".into()),
    }
}

// ---------------------------------------------------------------- ops

fn index(p: &Value) -> Option<usize> {
    let f = p.as_f64()?;
    (f >= 0.0 && f.fract() == 0.0).then_some(f as usize)
}

fn path_str(path: &[Value]) -> String {
    let parts: Vec<String> = path
        .iter()
        .map(|p| p.as_str().map_or_else(|| p.to_string(), str::to_owned))
        .collect();
    format!("[{}]", parts.join(" "))
}

/// The node under p; with create, a missing or null value becomes an empty collection.
fn child<'a>(
    n: &'a mut Node,
    p: &Value,
    create: Option<bool>,
) -> Result<Option<&'a mut Node>, String> {
    let empty = |seq: bool| {
        if seq {
            Node::Seq {
                items: Vec::new(),
                flow: false,
            }
        } else {
            Node::Map {
                entries: Vec::new(),
                flow: false,
            }
        }
    };
    match n {
        Node::Map { entries, .. } => {
            let Some(key) = p.as_str() else {
                return Err(format!("expected a key, got {p}"));
            };
            match entries.iter().position(|(k, _)| k.key_str() == Some(key)) {
                Some(i) => {
                    let v = &mut entries[i].1;
                    if let Some(seq) = create
                        && v.is_null()
                    {
                        *v = empty(seq);
                    }
                    Ok(Some(v))
                }
                None => match create {
                    None => Ok(None),
                    Some(seq) => {
                        entries.push((
                            Node::Scalar {
                                value: key.into(),
                                style: Style::Plain,
                            },
                            empty(seq),
                        ));
                        Ok(Some(&mut entries.last_mut().unwrap().1))
                    }
                },
            }
        }
        Node::Seq { items, .. } => {
            let len = items.len();
            match index(p).filter(|&i| i < len) {
                Some(i) => Ok(Some(&mut items[i])),
                None => Err(format!("index {p} out of range")),
            }
        }
        Node::Scalar { .. } => Err(format!("cannot descend into {p}")),
    }
}

/// Follows path from n; with create, missing keys become collections.
fn walk<'a>(
    mut n: &'a mut Node,
    path: &[Value],
    create: bool,
) -> Result<Option<&'a mut Node>, String> {
    for (i, p) in path.iter().enumerate() {
        let seq = path.get(i + 1).and_then(index).is_some();
        match child(n, p, create.then_some(seq))? {
            Some(c) => n = c,
            None => return Ok(None),
        }
    }
    Ok(Some(n))
}

/// A JSON value as a node; whole numbers stay integers.
fn value_node(v: &Value) -> Node {
    match v {
        Value::Null => Node::Scalar {
            value: "null".into(),
            style: Style::Plain,
        },
        Value::Bool(b) => Node::Scalar {
            value: b.to_string(),
            style: Style::Plain,
        },
        Value::Number(n) => {
            let s = match n.as_f64() {
                Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
                _ => n.to_string(),
            };
            Node::Scalar {
                value: s,
                style: Style::Plain,
            }
        }
        Value::String(s) => {
            let style =
                if resolve(s, Style::Plain) == Value::String(s.clone()) && plain_safe(s, false) {
                    Style::Plain
                } else {
                    Style::Double
                };
            Node::Scalar {
                value: s.clone(),
                style,
            }
        }
        Value::Array(a) => Node::Seq {
            items: a.iter().map(value_node).collect(),
            flow: false,
        },
        Value::Object(m) => Node::Map {
            entries: m
                .iter()
                .map(|(k, v)| (value_node(&Value::String(k.clone())), value_node(v)))
                .collect(),
            flow: false,
        },
    }
}

fn set_child(n: &mut Node, p: &Value, mut nn: Node) -> Result<(), String> {
    match child(n, p, None)? {
        Some(old) => {
            // Keep the flow style and quoting of the node being replaced.
            match (&*old, &mut nn) {
                (Node::Map { flow: true, .. }, Node::Map { flow, .. })
                | (Node::Seq { flow: true, .. }, Node::Seq { flow, .. }) => *flow = true,
                (
                    Node::Scalar {
                        style: os @ (Style::Single | Style::Double),
                        ..
                    },
                    Node::Scalar { style, value },
                ) if *style == Style::Plain && (*os == Style::Double || !value.contains('\n')) => {
                    *style = *os
                }
                _ => {}
            }
            *old = nn;
            Ok(())
        }
        None => match n {
            Node::Map { entries, .. } => {
                let key = p.as_str().unwrap_or_default();
                entries.push((value_node(&Value::String(key.into())), nn));
                Ok(())
            }
            _ => Err("cannot set here".into()),
        },
    }
}

fn remove_child(n: &mut Node, p: &Value) -> Result<(), String> {
    match n {
        Node::Map { entries, .. } => {
            let key = p.as_str().unwrap_or_default();
            entries.retain(|(k, _)| k.key_str() != Some(key));
            Ok(())
        }
        Node::Seq { items, .. } => match index(p).filter(|&i| i < items.len()) {
            Some(i) => {
                items.remove(i);
                Ok(())
            }
            None => Err(format!("index {p} out of range")),
        },
        Node::Scalar { .. } => Err("cannot remove here".into()),
    }
}

fn apply_op(root: &mut Node, op: &Op) -> Result<(), String> {
    let Some((last, parent_path)) = op.path.split_last() else {
        return Err("empty path".into());
    };
    let create = op.op == "set" || op.op == "append";
    let Some(parent) = walk(root, parent_path, create)? else {
        // unset below a missing node: nothing to do
        return Ok(());
    };
    match op.op.as_str() {
        "set" => set_child(parent, last, value_node(&op.value)),
        "unset" | "remove" => remove_child(parent, last),
        "append" => match child(parent, last, Some(true))? {
            Some(Node::Seq { items, .. }) => {
                items.push(value_node(&op.value));
                Ok(())
            }
            _ => Err("not a list".into()),
        },
        other => Err(format!("unknown op {other:?}")),
    }
}

/// Edits text and returns it re-encoded; comments, ${VAR} and untouched lines are kept.
pub fn apply_ops(text: &str, ops: &[Op]) -> Result<String, String> {
    if ops.is_empty() {
        return Ok(text.to_owned());
    }
    let mut doc = parse_doc(text)?;
    for (i, op) in ops.iter().enumerate() {
        apply_op(&mut doc, op)
            .map_err(|e| format!("op {i} ({} {}): {e}", op.op, path_str(&op.path)))?;
    }
    let out = emit(&doc);
    let restored = restore_layout(text, &out);
    if same_yaml(&restored, &out) {
        Ok(restored)
    } else {
        Ok(out)
    }
}

// ---------------------------------------------------------------- emitting

/// Whether s can be written as a plain scalar (flow: inside [] or {}).
fn plain_safe(s: &str, flow: bool) -> bool {
    let Some(first) = s.chars().next() else {
        return false;
    };
    if s.starts_with(' ') || s.ends_with(' ') || s.contains(['\n', '\r', '\t']) {
        return false;
    }
    if "-?:,[]{}#&*!|>'\"%@`".contains(first) {
        // "-x", ":x" and "?x" are plain when followed by a safe character, but quoting is simpler.
        return false;
    }
    if s.contains(": ") || s.contains(" #") || s.ends_with(':') {
        return false;
    }
    if flow && s.contains([',', '[', ']', '{', '}']) {
        return false;
    }
    !s.chars().any(|c| c.is_control())
}

fn quote_double(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '\r' => o.push_str("\\r"),
            c if c.is_control() => o.push_str(&format!("\\u{:04X}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn scalar(value: &str, style: Style, flow: bool) -> String {
    match style {
        Style::Plain if value.is_empty() => String::new(),
        Style::Plain
            if plain_safe(value, flow)
                || resolve(value, Style::Plain) != Value::String(value.into()) =>
        {
            value.to_owned()
        }
        Style::Single if !value.contains('\n') => format!("'{}'", value.replace('\'', "''")),
        _ => quote_double(value),
    }
}

fn flow_text(n: &Node) -> String {
    match n {
        Node::Scalar { value, style } => scalar(value, *style, true),
        Node::Seq { items, .. } => format!(
            "[{}]",
            items.iter().map(flow_text).collect::<Vec<_>>().join(", ")
        ),
        Node::Map { entries, .. } => format!(
            "{{{}}}",
            entries
                .iter()
                .map(|(k, v)| format!("{}: {}", flow_text(k), flow_text(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Inline text for a value, or None when it needs block lines below.
fn inline(n: &Node) -> Option<String> {
    match n {
        Node::Scalar { value, style } => Some(scalar(value, *style, false)),
        Node::Seq { items, flow } if *flow || items.is_empty() => Some(flow_text(n)),
        Node::Map { entries, flow } if *flow || entries.is_empty() => Some(flow_text(n)),
        _ => None,
    }
}

fn key_text(k: &Node) -> String {
    match k {
        Node::Scalar { value, style } => scalar(value, *style, false),
        other => flow_text(other),
    }
}

fn emit_map(
    entries: &[(Node, Node)],
    indent: usize,
    first_prefix: Option<String>,
    out: &mut Vec<String>,
) {
    let pad = " ".repeat(indent);
    for (i, (k, v)) in entries.iter().enumerate() {
        let lead = match (&first_prefix, i) {
            (Some(p), 0) => p.clone(),
            _ => pad.clone(),
        };
        let key = key_text(k);
        match inline(v) {
            Some(s) if s.is_empty() => out.push(format!("{lead}{key}:")),
            Some(s) => out.push(format!("{lead}{key}: {s}")),
            None => {
                out.push(format!("{lead}{key}:"));
                match v {
                    Node::Map { entries, .. } => emit_map(entries, indent + 2, None, out),
                    Node::Seq { items, .. } => emit_seq(items, indent + 2, out),
                    Node::Scalar { .. } => unreachable!(),
                }
            }
        }
    }
}

fn emit_seq(items: &[Node], indent: usize, out: &mut Vec<String>) {
    let pad = " ".repeat(indent);
    for it in items {
        match it {
            Node::Map {
                entries,
                flow: false,
            } if !entries.is_empty() => {
                emit_map(entries, indent + 2, Some(format!("{pad}- ")), out)
            }
            Node::Seq { items, flow: false } if !items.is_empty() => {
                out.push(format!("{pad}-"));
                emit_seq(items, indent + 2, out);
            }
            other => {
                let s = inline(other).unwrap_or_default();
                out.push(if s.is_empty() {
                    format!("{pad}-")
                } else {
                    format!("{pad}- {s}")
                });
            }
        }
    }
}

fn emit(doc: &Node) -> String {
    let mut out = Vec::new();
    match doc {
        Node::Map { entries, .. } if !entries.is_empty() => emit_map(entries, 0, None, &mut out),
        _ => out.push("{}".into()),
    }
    out.join("\n") + "\n"
}

// ---------------------------------------------------------------- layout

/// Byte offset of a trailing comment (" #..."), outside quotes.
fn comment_start(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut prev_sig: Option<u8> = None; // last non-space byte outside quotes
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match quote {
            Some(b'"') => {
                if c == b'\\' {
                    i += 1;
                } else if c == b'"' {
                    quote = None;
                    prev_sig = Some(c);
                }
            }
            Some(_) => {
                if c == b'\'' {
                    if b.get(i + 1) == Some(&b'\'') {
                        i += 1;
                    } else {
                        quote = None;
                        prev_sig = Some(c);
                    }
                }
            }
            None => {
                if c == b'#' && (i == 0 || b[i - 1] == b' ' || b[i - 1] == b'\t') {
                    return Some(i);
                }
                if (c == b'"' || c == b'\'')
                    && matches!(prev_sig, None | Some(b':' | b'-' | b'[' | b'{' | b','))
                {
                    quote = Some(c);
                } else if c != b' ' && c != b'\t' {
                    prev_sig = Some(c);
                }
            }
        }
        i += 1;
    }
    None
}

/// The line without its trailing comment and trailing spaces.
fn content(s: &str) -> &str {
    match comment_start(s) {
        Some(i) => s[..i].trim_end(),
        None => s.trim_end(),
    }
}

/// Ignores spacing differences outside the indentation and outside quotes.
fn norm_line(s: &str) -> String {
    let s = content(s);
    let indent = s.len() - s.trim_start_matches(' ').len();
    let mut out = " ".repeat(indent);
    let mut quote: Option<char> = None;
    let mut space = false;
    let mut chars = s[indent..].chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            out.push(c);
            if q == '"' && c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == q {
                quote = None;
            }
            continue;
        }
        if c == ' ' || c == '\t' {
            space = true;
            continue;
        }
        if space {
            let last = out.chars().last();
            // "{ a" and "a }" compare equal to "{a" and "a}".
            if !matches!(last, Some('{' | '[')) && !matches!(c, '}' | ']') {
                out.push(' ');
            }
            space = false;
        }
        if c == '"' || c == '\'' {
            quote = Some(c);
        }
        out.push(c);
    }
    out
}

/// "  key:" of a mapping line, for carrying a comment onto its rewritten value.
fn key_prefix(s: &str) -> Option<&str> {
    let c = content(s);
    let body = c.trim_start_matches(' ').trim_start_matches("- ");
    let colon = body
        .find(": ")
        .or_else(|| body.ends_with(':').then(|| body.len() - 1))?;
    Some(&c[..c.len() - body.len() + colon + 1])
}

struct SrcLine<'a> {
    text: &'a str,
    norm: String,
    /// Comment and blank lines before it.
    trivia: Vec<&'a str>,
}

/// Keeps the original text of every line the emitter only reformatted, and the
/// comment and blank lines around them.
fn restore_layout(orig: &str, out: &str) -> String {
    let mut src: Vec<SrcLine> = Vec::new();
    let mut trivia: Vec<&str> = Vec::new();
    for l in orig.trim_end_matches('\n').split('\n') {
        let t = l.trim_start();
        if t.is_empty() || t.starts_with('#') || t == "---" {
            trivia.push(l);
            continue;
        }
        src.push(SrcLine {
            text: l,
            norm: norm_line(l),
            trivia: std::mem::take(&mut trivia),
        });
    }
    let tail = trivia;
    let b: Vec<&str> = out.split('\n').filter(|l| !l.trim().is_empty()).collect();
    let bn: Vec<String> = b.iter().map(|l| norm_line(l)).collect();
    let (n, m) = (src.len(), b.len());
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if src[i].norm == bn[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut res: Vec<String> = Vec::new();
    let mut pending: Vec<&str> = Vec::new(); // trivia of dropped lines
    let mut dropped: Option<&str> = None; // last dropped line, for its comment
    let (mut i, mut j) = (0, 0);
    while j < m {
        if i < n && src[i].norm == bn[j] {
            res.extend(pending.drain(..).map(String::from));
            res.extend(src[i].trivia.iter().map(|s| s.to_string()));
            res.push(src[i].text.to_owned());
            dropped = None;
            i += 1;
            j += 1;
        } else if i < n && dp[i + 1][j] >= dp[i][j + 1] {
            pending.extend(src[i].trivia.iter());
            dropped = Some(src[i].text);
            i += 1;
        } else {
            res.extend(pending.drain(..).map(String::from));
            let mut line = b[j].to_owned();
            if let Some(d) = dropped.take()
                && key_prefix(d).is_some()
                && key_prefix(d) == key_prefix(b[j])
                && let Some(ci) = comment_start(d)
            {
                // Same key, new value: keep the comment at its column when it fits.
                let col = content(d).len();
                let gap = &d[col..ci];
                let pad = if line.len() + 1 < ci {
                    " ".repeat(ci - line.len())
                } else {
                    gap.to_owned()
                };
                line = format!("{line}{pad}{}", &d[ci..]);
            }
            res.push(line);
            j += 1;
        }
    }
    let mut text = res.join("\n");
    let tail: Vec<&str> = pending.into_iter().chain(tail).collect();
    let tail_lines: Vec<&str> = tail.into_iter().filter(|l| !l.trim().is_empty()).collect();
    if !tail_lines.is_empty() {
        text.push('\n');
        text.push_str(&tail_lines.join("\n"));
    }
    text + "\n"
}

/// Guards restore_layout against changing a value.
fn same_yaml(a: &str, b: &str) -> bool {
    match (
        serde_norway::from_str::<serde_norway::Value>(a),
        serde_norway::from_str::<serde_norway::Value>(b),
    ) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn example() -> String {
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tiamat.example.yaml"))
            .unwrap()
    }

    fn op(o: &str, path: Value, value: Value) -> Op {
        Op {
            op: o.into(),
            path: path.as_array().unwrap().clone(),
            value,
        }
    }

    #[test]
    fn keeps_layout() {
        let src = example();
        let out = apply_ops(
            &src,
            &[op(
                "set",
                json!(["sites", 1, "options", "quality"]),
                json!(70),
            )],
        )
        .unwrap();
        assert!(
            out.contains("      quality: 70\n"),
            "value not changed:\n{out}"
        );
        let (a, b): (Vec<&str>, Vec<&str>) = (src.split('\n').collect(), out.split('\n').collect());
        assert_eq!(a.len(), b.len(), "line count");
        let diff: Vec<String> = a
            .iter()
            .zip(&b)
            .filter(|(x, y)| x != y)
            .map(|(x, y)| format!("{x} => {y}"))
            .collect();
        assert_eq!(
            diff.len(),
            1,
            "expected one changed line:\n{}",
            diff.join("\n")
        );
    }

    #[test]
    fn comment_follows_rewritten_value() {
        let src = example();
        let out = apply_ops(&src, &[op("set", json!(["server", "queue"]), json!(300))]).unwrap();
        assert!(
            out.contains("  queue: 300              # waiting requests; beyond that 429\n"),
            "{out}"
        );
    }

    #[test]
    fn create_and_unset() {
        let src = "# head\nserver:\n  listen: \":8080\"  # port\nsites:\n  - name: a\n    hosts: [a.com]\n";
        let out = apply_ops(
            src,
            &[
                op(
                    "set",
                    json!(["sites", 0, "options", "watermark", "opacity"]),
                    json!(0.3),
                ),
                op("set", json!(["defaults", "auto_formats"]), json!(["webp"])),
                op("unset", json!(["server", "listen"]), Value::Null),
                op("unset", json!(["missing", "deep"]), Value::Null),
            ],
        )
        .unwrap();
        let m = model(&out).unwrap();
        assert_eq!(
            m["sites"][0]["options"]["watermark"]["opacity"],
            json!(0.3),
            "{out}"
        );
        assert_eq!(m["defaults"]["auto_formats"], json!(["webp"]), "{out}");
        assert!(!out.contains("listen") && out.contains("# head"), "{out}");
        assert!(out.contains("hosts: [a.com]"), "flow style lost:\n{out}");
    }

    #[test]
    fn sites() {
        let src = example();
        let out = apply_ops(
            &src,
            &[
                op(
                    "append",
                    json!(["sites"]),
                    json!({"name": "new", "hosts": ["n.com"]}),
                ),
                op("remove", json!(["sites", 0]), Value::Null),
                op(
                    "set",
                    json!(["sites", 0, "signing", "keys", 0, "key"]),
                    json!("${OTHER_KEY}"),
                ),
            ],
        )
        .unwrap();
        let m = model(&out).unwrap();
        let s = m["sites"].as_array().unwrap();
        assert_eq!(s.len(), 3);
        assert_eq!(
            (s[0]["name"].as_str(), s[2]["name"].as_str()),
            (Some("teste"), Some("new"))
        );
        assert!(
            out.contains("key: ${OTHER_KEY}") && out.contains("salt: ${TESTE_SALT}"),
            "{out}"
        );
        assert!(
            out.contains("# Defaults for every site"),
            "comments lost:\n{out}"
        );
        assert!(apply_ops(&src, &[op("remove", json!(["sites", 9]), Value::Null)]).is_err());
    }

    #[test]
    fn no_ops_is_verbatim() {
        let src = "a:   1   # x\n\n\nb: 2\n";
        assert_eq!(apply_ops(src, &[]).unwrap(), src);
    }

    #[test]
    fn restore_layout_guard() {
        // A whitespace-only change inside a quoted string must not be undone.
        let src = "a: \"x  y\"   # c\n";
        let out = apply_ops(src, &[op("set", json!(["a"]), json!("x y"))]).unwrap();
        assert_eq!(model(&out).unwrap()["a"], json!("x y"), "{out}");
        assert!(out.contains("# c"), "{out}");
    }

    #[test]
    fn model_types() {
        let m =
            model("a: 1\nb: 1.5\nc: true\nd: ~\ne: \"1\"\nf: 20s\ng: ${X}\nh: [1, x]\n").unwrap();
        assert_eq!(
            Value::Object(m),
            json!({"a": 1, "b": 1.5, "c": true, "d": null, "e": "1", "f": "20s", "g": "${X}", "h": [1, "x"]})
        );
        assert!(model("- a\n").is_err());
        assert!(model("").unwrap().is_empty());
    }

    #[test]
    fn new_values_are_quoted_when_needed() {
        let out = apply_ops(
            "a: 1\n",
            &[
                op("set", json!(["b"]), json!(":8080")),
                op("set", json!(["c"]), json!("true")),
                op("set", json!(["d"]), json!("plain text")),
                op("set", json!(["e"]), json!({"k": "v"})),
            ],
        )
        .unwrap();
        assert_eq!(
            out,
            "a: 1\nb: \":8080\"\nc: \"true\"\nd: plain text\ne:\n  k: v\n"
        );
    }

    #[test]
    fn comments() {
        assert_eq!(content("a: 1   # x"), "a: 1");
        assert_eq!(content("a: \"x # y\" # z"), "a: \"x # y\"");
        assert_eq!(content("a: b#c"), "a: b#c");
        assert_eq!(norm_line("  a: { x: 1,  y: 2 }  # c"), "  a: {x: 1, y: 2}");
        assert_eq!(key_prefix("  - key: v # c"), Some("  - key:"));
    }
}
