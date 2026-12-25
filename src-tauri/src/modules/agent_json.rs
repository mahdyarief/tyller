//! Surgical edits of JSON settings files that agents also read: comments,
//! key order, indentation and every untouched byte survive, so a user's
//! hand-edited config is never reformatted by an install.

use serde_json::{Map, Value};


struct Edit {
    start: usize,
    end: usize,
    text: String,
}

fn apply(text: &str, edit: Edit) -> String {
    let mut out = String::with_capacity(text.len() + edit.text.len());
    out.push_str(&text[..edit.start]);
    out.push_str(&edit.text);
    out.push_str(&text[edit.end..]);
    out
}

struct Layout {
    unit: String,
    eol: &'static str,
}

fn layout(text: &str, root: &Node) -> Layout {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let unit = match &root.kind {
        Kind::Object(members) => members
            .first()
            .filter(|member| on_own_line(text, member.start))
            .map(|member| line_indent(text, member.start).to_string())
            .filter(|indent| !indent.is_empty()),
        _ => None,
    };
    Layout {
        unit: unit.unwrap_or_else(|| "  ".to_string()),
        eol,
    }
}

fn line_start(text: &str, pos: usize) -> usize {
    text[..pos].rfind('\n').map_or(0, |index| index + 1)
}

fn on_own_line(text: &str, pos: usize) -> bool {
    text[line_start(text, pos)..pos].trim().is_empty()
}

fn line_indent(text: &str, pos: usize) -> &str {
    let start = line_start(text, pos);
    let line = &text[start..];
    let width = line
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    &line[..width]
}

/// Pretty JSON for `value`, continuation lines indented from `base`.
fn render(value: &Value, base: &str, layout: &Layout) -> String {
    let pretty = serde_json::to_string_pretty(value).unwrap_or_default();
    let mut lines = pretty.lines();
    let mut out = String::new();
    if let Some(first) = lines.next() {
        out.push_str(first);
    }
    for line in lines {
        out.push_str(layout.eol);
        let trimmed = line.trim_start_matches(' ');
        let depth = (line.len() - trimmed.len()) / 2;
        out.push_str(base);
        for _ in 0..depth {
            out.push_str(&layout.unit);
        }
        out.push_str(trimmed);
    }
    out
}

struct Container<'a> {
    open: usize,
    close: usize,
    spans: Vec<(usize, usize)>,
    text: &'a str,
}

impl Container<'_> {
    fn of_object<'a>(text: &'a str, node: &Node, members: &[Member]) -> Container<'a> {
        Container {
            open: node.start,
            close: node.end - 1,
            spans: members
                .iter()
                .map(|member| (member.start, member.value.end))
                .collect(),
            text,
        }
    }

    fn of_array<'a>(text: &'a str, node: &Node, items: &[Node]) -> Container<'a> {
        Container {
            open: node.start,
            close: node.end - 1,
            spans: items.iter().map(|item| (item.start, item.end)).collect(),
            text,
        }
    }

    fn insert(&self, item: impl Fn(&str) -> String, layout: &Layout) -> Edit {
        let text = self.text;
        let container_indent = line_indent(text, self.open);
        match self.spans.last() {
            Some(&(start, end)) if on_own_line(text, start) => {
                let indent = line_indent(text, start);
                Edit {
                    start: end,
                    end,
                    text: format!(",{}{indent}{}", layout.eol, item(indent)),
                }
            }
            Some(&(_, end)) => Edit {
                start: end,
                end,
                text: format!(", {}", item("")),
            },
            None => {
                let indent = format!("{container_indent}{}", layout.unit);
                let body = format!(
                    "{eol}{indent}{}{eol}{container_indent}",
                    item(&indent),
                    eol = layout.eol
                );
                let interior_blank = text[self.open + 1..self.close].trim().is_empty();
                Edit {
                    start: self.open + 1,
                    end: if interior_blank {
                        self.close
                    } else {
                        self.open + 1
                    },
                    text: body,
                }
            }
        }
    }

    fn remove(&self, index: usize) -> Edit {
        let text = self.text;
        let (start, end) = self.spans[index];
        let count = self.spans.len();
        if count == 1 {
            let outside = format!("{}{}", &text[self.open + 1..start], &text[end..self.close]);
            if outside.chars().all(|c| c.is_whitespace() || c == ',') {
                return Edit {
                    start: self.open + 1,
                    end: self.close,
                    text: String::new(),
                };
            }
        }
        if index + 1 < count || count == 1 {
            let comma = comma_after(text, end);
            let mut stop = comma.map_or(end, |comma| comma + 1);
            let mut from = start;
            if on_own_line(text, start) {
                from = line_start(text, start);
                let bytes = text.as_bytes();
                while matches!(bytes.get(stop), Some(b' ' | b'\t')) {
                    stop += 1;
                }
                if text[stop..].starts_with("\r\n") {
                    stop += 2;
                } else if text[stop..].starts_with('\n') {
                    stop += 1;
                }
            } else {
                while text.as_bytes().get(stop) == Some(&b' ') {
                    stop += 1;
                }
            }
            return Edit {
                start: from,
                end: stop,
                text: String::new(),
            };
        }
        // Last of several: drop the comma before it and the element itself,
        // keeping whatever comments sit between the two.
        let previous_end = self.spans[index - 1].1;
        match comma_after(text, previous_end).filter(|comma| *comma < start) {
            Some(comma) => {
                let bytes = text.as_bytes();
                let mut kept_end = start;
                while kept_end > comma + 1 && bytes[kept_end - 1].is_ascii_whitespace() {
                    kept_end -= 1;
                }
                Edit {
                    start: comma,
                    end,
                    text: text[comma + 1..kept_end].to_string(),
                }
            }
            None => Edit {
                start: previous_end,
                end,
                text: String::new(),
            },
        }
    }
}

/// Position of the comma following a value, skipping trivia.
fn comma_after(text: &str, from: usize) -> Option<usize> {
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        pos: from,
    };
    parser.skip_trivia().ok()?;
    (parser.peek() == Some(b',')).then_some(parser.pos)
}

fn find<'a>(members: &'a [Member], key: &str) -> Option<&'a Member> {
    members.iter().find(|member| member.key == key)
}

fn nested(path: &[&str], leaf: Value) -> Value {
    path.iter().rev().fold(leaf, |inner, key| {
        let mut map = Map::new();
        map.insert((*key).to_string(), inner);
        Value::Object(map)
    })
}

/// Walks `path` through objects. `Ok(Err(i))` means the key at depth `i` is
/// missing, with the object that should hold it.
fn walk<'a>(root: &'a Node, path: &[&str]) -> Result<Walk<'a>, String> {
    let mut current = root;
    for (depth, key) in path.iter().enumerate() {
        let Kind::Object(members) = &current.kind else {
            let at = if depth == 0 {
                "the top level".to_string()
            } else {
                format!("\"{}\"", path[depth - 1])
            };
            return Err(format!("{at} is not an object; refusing to edit"));
        };
        match find(members, key) {
            Some(member) => current = &member.value,
            None => {
                return Ok(Walk::Missing {
                    depth,
                    object: current,
                    members,
                });
            }
        }
    }
    Ok(Walk::Found(current))
}

enum Walk<'a> {
    Found(&'a Node),
    Missing {
        depth: usize,
        object: &'a Node,
        members: &'a [Member],
    },
}

fn array_items<'a>(node: &'a Node, path: &[&str]) -> Result<&'a [Node], String> {
    match &node.kind {
        Kind::Array(items) => Ok(items),
        _ => Err(format!(
            "\"{}\" is not an array; refusing to edit",
            path.last().copied().unwrap_or("value")
        )),
    }
}

/// Ensures the array at `path` holds exactly one element that `is_ours`
/// accepts, equal to `element`: replaced in place when it changed, appended
/// when absent, and extra copies removed. Returns the text unchanged when
/// already current.
pub fn upsert(
    text: &str,
    path: &[&str],
    element: &Value,
    is_ours: &dyn Fn(&Value) -> bool,
) -> Result<String, String> {
    let root = parse(text)?;
    let layout = layout(text, &root);
    match walk(&root, path)? {
        Walk::Missing {
            depth,
            object,
            members,
        } => {
            let value = nested(&path[depth + 1..], Value::Array(vec![element.clone()]));
            let key = serde_json::to_string(path[depth]).unwrap_or_default();
            let container = Container::of_object(text, object, members);
            let edit = container.insert(
                |indent| format!("{key}: {}", render(&value, indent, &layout)),
                &layout,
            );
            Ok(apply(text, edit))
        }
        Walk::Found(node) => {
            let items = array_items(node, path)?;
            let ours: Vec<usize> = items
                .iter()
                .enumerate()
                .filter(|(_, item)| is_ours(&item.value(text)))
                .map(|(index, _)| index)
                .collect();
            let container = Container::of_array(text, node, items);
            match ours.as_slice() {
                [] => Ok(apply(
                    text,
                    container.insert(|indent| render(element, indent, &layout), &layout),
                )),
                [only] if items[*only].value(text) == *element => Ok(text.to_string()),
                [first, extra @ ..] => {
                    let target = &items[*first];
                    let indent = line_indent(text, target.start);
                    let mut out = apply(
                        text,
                        Edit {
                            start: target.start,
                            end: target.end,
                            text: render(element, indent, &layout),
                        },
                    );
                    for index in extra.iter().rev() {
                        out = remove_item(&out, path, *index)?;
                    }
                    Ok(out)
                }
            }
        }
    }
}

fn remove_item(text: &str, path: &[&str], index: usize) -> Result<String, String> {
    let root = parse(text)?;
    let Walk::Found(node) = walk(&root, path)? else {
        return Ok(text.to_string());
    };
    let items = array_items(node, path)?;
    Ok(apply(
        text,
        Container::of_array(text, node, items).remove(index),
    ))
}

/// Removes every element of the array at `path` that `is_ours` accepts, then
/// the array and its parent objects if that left them empty.
pub fn remove_matching(
    text: &str,
    path: &[&str],
    is_ours: &dyn Fn(&Value) -> bool,
) -> Result<String, String> {
    let mut out = text.to_string();
    let mut removed = false;
    loop {
        let root = parse(&out)?;
        let Walk::Found(node) = walk(&root, path)? else {
            return Ok(out);
        };
        let items = array_items(node, path)?;
        let Some(index) = items.iter().position(|item| is_ours(&item.value(&out))) else {
            break;
        };
        out = apply(&out, Container::of_array(&out, node, items).remove(index));
        removed = true;
    }
    // Only a removal can leave empties behind; arrays the user left empty stay.
    if removed {
        prune_empty(out, path)
    } else {
        Ok(out)
    }
}

fn prune_empty(mut text: String, path: &[&str]) -> Result<String, String> {
    for depth in (1..=path.len()).rev() {
        let root = parse(&text)?;
        let parent_path = &path[..depth - 1];
        let Walk::Found(array_or_object) = walk(&root, &path[..depth])? else {
            return Ok(text);
        };
        let empty = match &array_or_object.kind {
            Kind::Array(items) => items.is_empty(),
            Kind::Object(members) => members.is_empty(),
            _ => false,
        };
        if !empty {
            break;
        }
        let Walk::Found(parent) = walk(&root, parent_path)? else {
            break;
        };
        let Kind::Object(members) = &parent.kind else {
            break;
        };
        let Some(index) = members
            .iter()
            .position(|member| member.key == path[depth - 1])
        else {
            break;
        };
        text = apply(
            &text,
            Container::of_object(&text, parent, members).remove(index),
        );
    }
    Ok(text)
}

/// The array at `path`, when present and an array, as plain values.
pub fn array_at(text: &str, path: &[&str]) -> Option<Vec<Value>> {
    let root = parse(text).ok()?;
    let Walk::Found(node) = walk(&root, path).ok()? else {
        return None;
    };
    let items = array_items(node, path).ok()?;
    Some(items.iter().map(|item| item.value(text)).collect())
}

/// Whether `text` is acceptable as the top-level object we can edit.
pub fn validate(text: &str) -> Result<(), String> {
    match parse(text)?.kind {
        Kind::Object(_) => Ok(()),
        _ => Err("the top-level value is not an object".to_string()),
    }
}


mod parse;

use parse::{comma_after, parse, Kind, Member, Node};

#[cfg(test)]
mod tests;
