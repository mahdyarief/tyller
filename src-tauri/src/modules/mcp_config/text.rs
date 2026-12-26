//! Edits one key of a JSON, JSONC or TOML text and leaves the rest of the
//! text, comments included, as it is.

use std::ops::Range;

use serde_json::{Map, Value};
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike};

pub(super) enum Doc {
    Json(String),
    Toml(Box<DocumentMut>),
}

impl Doc {
    pub(super) fn json(text: &str, comments: bool) -> Result<Self, String> {
        let doc = Self::Json(text.to_string());
        if !comments {
            serde_json::from_str::<Value>(text).map_err(|e| e.to_string())?;
        }
        doc.value()?;
        let clean = without_trailing_commas(&blank_comments(text));
        let mut keys = Vec::new();
        let bytes = clean.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'{' => keys.push(std::collections::HashSet::new()),
                b'}' => {
                    keys.pop();
                }
                b'"' => {
                    let end = string_end(bytes, i);
                    if bytes.get(skip_space(bytes, end)) == Some(&b':') {
                        let key: String =
                            serde_json::from_str(&clean[i..end]).map_err(|_| "Invalid key")?;
                        if !keys.last_mut().is_some_and(|map| map.insert(key)) {
                            return Err("Duplicate object key".into());
                        }
                    }
                    i = end;
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
        Ok(doc)
    }

    pub(super) fn toml(text: &str) -> Result<Self, String> {
        // Parser messages can include credentials and keys.
        let doc = text.parse::<DocumentMut>().map_err(|_| "Invalid TOML")?;
        Ok(Self::Toml(Box::new(doc)))
    }

    pub(super) fn text(&self) -> String {
        match self {
            Self::Json(text) => text.clone(),
            Self::Toml(doc) => doc.to_string(),
        }
    }

    pub(super) fn value(&self) -> Result<Map<String, Value>, String> {
        let value: Value = match self {
            Self::Json(text) => {
                serde_json::from_str(&without_trailing_commas(&blank_comments(text)))
                    .map_err(|e| e.to_string())?
            }
            Self::Toml(doc) => {
                toml::from_str(&doc.to_string()).map_err(|e| e.message().to_string())?
            }
        };
        match value {
            Value::Object(map) => Ok(map),
            _ => Err("must contain a JSON object".into()),
        }
    }

    /// Sets `path`, making the objects above it when they are missing.
    pub(super) fn set(&mut self, path: &[&str], value: &Value) -> Result<(), String> {
        match self {
            Self::Json(text) => *text = json_set(text, path, value)?,
            Self::Toml(doc) => toml_set(doc, path, value)?,
        }
        Ok(())
    }

    pub(super) fn remove(&mut self, path: &[&str]) -> Result<(), String> {
        match self {
            Self::Json(text) => {
                while let Some(next) = json_remove(text, path) {
                    *text = next;
                }
            }
            Self::Toml(doc) => toml_remove(doc, path),
        }
        Ok(())
    }
}

/// Same length as `text`, with spaces for comments.
fn blank_comments(text: &str) -> String {
    let mut out = text.as_bytes().to_vec();
    let mut i = 0;
    while i < out.len() {
        let end = match (out[i], out.get(i + 1)) {
            (b'"', _) => {
                i = string_end(&out, i);
                continue;
            }
            (b'/', Some(b'/')) => out[i..]
                .iter()
                .position(|b| matches!(b, b'\n' | b'\r'))
                .map_or(out.len(), |n| i + n),
            // An open comment stays in the text, so parsing refuses it.
            (b'/', Some(b'*')) => match out[i + 2..].windows(2).position(|w| w == b"*/") {
                Some(n) => i + 2 + n + 2,
                None => break,
            },
            _ => {
                i += 1;
                continue;
            }
        };
        for byte in &mut out[i..end] {
            if !matches!(byte, b'\n' | b'\r') {
                *byte = b' ';
            }
        }
        i = end;
    }
    String::from_utf8(out).unwrap_or_default()
}

fn without_trailing_commas(clean: &str) -> String {
    let bytes = clean.as_bytes();
    let mut out = bytes.to_vec();
    let (mut i, mut before) = (0, b'{');
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i = string_end(bytes, i);
                before = b'"';
                continue;
            }
            b',' if !matches!(before, b'{' | b'[' | b',' | b':') => {
                if matches!(bytes.get(skip_space(bytes, i + 1)), Some(b'}' | b']')) {
                    out[i] = b' ';
                }
                before = b',';
            }
            b if !b.is_ascii_whitespace() => before = b,
            _ => {}
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_default()
}

fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

fn skip_space(bytes: &[u8], mut i: usize) -> usize {
    while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

fn value_end(bytes: &[u8], start: usize) -> usize {
    let (mut i, mut depth) = (start, 0usize);
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i = string_end(bytes, i);
                if depth == 0 {
                    return i;
                }
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' if depth == 0 => return i,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            b if depth == 0 && (b == b',' || b.is_ascii_whitespace()) => return i,
            _ => {}
        }
        i += 1;
    }
    i
}

struct Member {
    key: String,
    start: usize,
    value: Range<usize>,
    comma: Option<usize>,
}

struct Object {
    open: usize,
    close: usize,
    members: Vec<Member>,
}

/// The members of the object at `open`. `clean` is checked JSON without comments.
fn object_at(clean: &str, open: usize) -> Option<Object> {
    let bytes = clean.as_bytes();
    if bytes.get(open) != Some(&b'{') {
        return None;
    }
    let mut members = Vec::new();
    let mut i = skip_space(bytes, open + 1);
    while *bytes.get(i)? != b'}' {
        let key_end = string_end(bytes, i);
        let key = serde_json::from_str(clean.get(i..key_end)?).ok()?;
        let colon = skip_space(bytes, key_end);
        let from = skip_space(bytes, colon + 1);
        let value = from..value_end(bytes, from);
        let next = skip_space(bytes, value.end);
        let comma = (bytes.get(next) == Some(&b',')).then_some(next);
        members.push(Member {
            key,
            start: i,
            value,
            comma,
        });
        i = comma.map_or(next, |at| skip_space(bytes, at + 1));
    }
    Some(Object {
        open,
        close: i,
        members,
    })
}

fn root_object(clean: &str) -> Option<Object> {
    object_at(clean, skip_space(clean.as_bytes(), 0))
}

/// The indentation of the line that holds `at`.
fn indent_at(text: &str, at: usize) -> &str {
    let line = &text[text[..at].rfind('\n').map_or(0, |n| n + 1)..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn pretty(value: &Value, unit: &str, indent: &str) -> Result<String, String> {
    use serde::Serialize;
    let mut out = Vec::new();
    let format = serde_json::ser::PrettyFormatter::with_indent(unit.as_bytes());
    value
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut out, format,
        ))
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8(out).map_err(|e| e.to_string())?;
    Ok(text.replace('\n', &format!("\n{indent}")))
}

fn json_set(text: &str, path: &[&str], value: &Value) -> Result<String, String> {
    let clean = blank_comments(text);
    let unit = if text.contains("\n\t") { "\t" } else { "  " };
    let mut object = root_object(&clean).ok_or("must contain a JSON object")?;
    for (depth, key) in path.iter().enumerate() {
        let last = depth + 1 == path.len();
        // Of a repeated key, readers take the last one.
        let Some(member) = object.members.iter().rfind(|m| m.key == *key) else {
            let value = path[depth + 1..].iter().rev().fold(value.clone(), |v, k| {
                Value::Object([(k.to_string(), v)].into_iter().collect())
            });
            return insert(text, &object, key, &value, unit);
        };
        if last {
            let new = pretty(value, unit, indent_at(text, member.start))?;
            return Ok(format!(
                "{}{new}{}",
                &text[..member.value.start],
                &text[member.value.end..]
            ));
        }
        object = object_at(&clean, member.value.start)
            .ok_or_else(|| format!("{key} must be a JSON object"))?;
    }
    Ok(text.to_string())
}

fn insert(
    text: &str,
    object: &Object,
    key: &str,
    value: &Value,
    unit: &str,
) -> Result<String, String> {
    let outer = indent_at(text, object.open);
    let indent = match object.members.last() {
        Some(m)
            if text[..m.start]
                .trim_end_matches([' ', '\t'])
                .ends_with('\n') =>
        {
            indent_at(text, m.start).to_string()
        }
        _ => format!("{outer}{unit}"),
    };
    let head = text[..object.close].trim_end();
    let open_end = object.members.last().filter(|m| m.comma.is_none());
    let (before, comma, after) = match open_end {
        Some(m) => (&head[..m.value.end], ",", &head[m.value.end..]),
        None => (head, "", ""),
    };
    let gap = &text[head.len()..object.close];
    let tail = if gap.contains('\n') {
        gap.to_string()
    } else {
        format!("\n{outer}")
    };
    Ok(format!(
        "{before}{comma}{after}\n{indent}{}: {}{tail}{}",
        Value::from(key),
        pretty(value, unit, &indent)?,
        &text[object.close..]
    ))
}

/// `None` when there is nothing at `path`.
fn json_remove(text: &str, path: &[&str]) -> Option<String> {
    let clean = blank_comments(text);
    let (last, parents) = path.split_last()?;
    let mut object = root_object(&clean)?;
    for key in parents {
        let member = object.members.iter().rfind(|m| m.key == *key)?;
        object = object_at(&clean, member.value.start)?;
    }
    let index = object.members.iter().rposition(|m| m.key == *last)?;
    let member = &object.members[index];
    let mut out = text.to_string();
    // From the back, so the places before stay valid.
    if let Some(comma) = member.comma {
        out.replace_range(comma..=comma, "");
    }
    // A line of its own goes with its line break.
    let lead = text[..member.start].trim_end_matches([' ', '\t']);
    let rest =
        text[member.comma.map_or(member.value.end, |c| c + 1)..].trim_start_matches([' ', '\t']);
    let start = if lead.ends_with('\n') && rest.starts_with(['\n', '\r']) {
        let lead = &lead[..lead.len() - 1];
        lead.strip_suffix('\r').unwrap_or(lead).len()
    } else {
        member.start
    };
    out.replace_range(start..member.value.end, "");
    if member.comma.is_none() {
        if let Some(comma) = index.checked_sub(1).and_then(|i| object.members[i].comma) {
            out.replace_range(comma..=comma, "");
        }
    }
    Some(out)
}

fn toml_value(value: &Value) -> Result<toml_edit::Value, String> {
    Ok(match value {
        Value::Null => return Err("TOML has no empty value".into()),
        Value::Bool(v) => (*v).into(),
        Value::Number(n) => match n.as_i64() {
            Some(v) => v.into(),
            None => n.as_f64().ok_or("number is too large")?.into(),
        },
        Value::String(v) => v.as_str().into(),
        Value::Array(items) => toml_edit::Value::Array(
            items
                .iter()
                .map(toml_value)
                .collect::<Result<toml_edit::Array, _>>()?,
        ),
        Value::Object(map) => {
            let mut table = InlineTable::new();
            for (key, item) in map {
                table.insert(key, toml_value(item)?);
            }
            table.into()
        }
    })
}

fn toml_set(doc: &mut DocumentMut, path: &[&str], value: &Value) -> Result<(), String> {
    let (last, parents) = path.split_last().ok_or("empty path")?;
    let mut table: &mut dyn TableLike = doc.as_table_mut();
    for key in parents {
        if !table.contains_key(key) {
            let mut parent = Table::new();
            parent.set_implicit(true);
            table.insert(key, Item::Table(parent));
        }
        table = table
            .get_mut(key)
            .and_then(Item::as_table_like_mut)
            .ok_or_else(|| format!("{key} must be a table"))?;
    }
    let item = match value {
        // A whole server gets a section of its own.
        Value::Object(map) if path.len() == 2 => {
            let mut section = Table::new();
            for (key, item) in map {
                section.insert(key, Item::Value(toml_value(item)?));
            }
            Item::Table(section)
        }
        _ => {
            let mut new = toml_value(value)?;
            if let Some(old) = table.get(last).and_then(Item::as_value) {
                *new.decor_mut() = old.decor().clone();
            }
            Item::Value(new)
        }
    };
    table.insert(last, item);
    Ok(())
}

fn toml_remove(doc: &mut DocumentMut, path: &[&str]) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let mut table: &mut dyn TableLike = doc.as_table_mut();
    for key in parents {
        match table.get_mut(key).and_then(Item::as_table_like_mut) {
            Some(next) => table = next,
            None => return,
        }
    }
    // Text above a section belongs to it in this library, also a file header.
    let Some(Item::Table(gone)) = table.remove(last) else {
        return;
    };
    let above = gone.decor().prefix().and_then(|p| p.as_str()).unwrap_or("");
    if !above.contains('#') {
        return;
    }
    let above = format!("{}\n", above.trim_end());
    match next_section(doc.as_table_mut(), gone.position()) {
        Some(next) => {
            let own = next.decor().prefix().and_then(|p| p.as_str()).unwrap_or("");
            let prefix = format!("{above}{own}");
            next.decor_mut().set_prefix(prefix);
        }
        None => {
            let trailing = format!("{above}{}", doc.trailing().as_str().unwrap_or(""));
            doc.set_trailing(trailing);
        }
    }
}

/// The first `[section]` written after `position`.
fn next_section(table: &mut Table, position: Option<isize>) -> Option<&mut Table> {
    fn walk<'a>(table: &'a mut Table, after: isize, best: &mut Option<&'a mut Table>) {
        for (_, item) in table.iter_mut() {
            let children: Vec<&mut Table> = match item {
                Item::Table(child) => vec![child],
                Item::ArrayOfTables(list) => list.iter_mut().collect(),
                _ => continue,
            };
            for child in children {
                let at = child.position().filter(|at| *at > after);
                let first = at.is_some_and(|at| {
                    best.as_ref()
                        .and_then(|b| b.position())
                        .is_none_or(|b| at < b)
                });
                if first && !child.is_implicit() && !child.is_dotted() {
                    *best = Some(child);
                } else {
                    walk(child, after, best);
                }
            }
        }
    }
    let mut best = None;
    walk(table, position?, &mut best);
    best
}
