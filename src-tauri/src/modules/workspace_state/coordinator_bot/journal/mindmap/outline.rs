use super::{INVALID, LIMIT};

struct Node<'a> {
    heading: bool,
    depth: usize,
    label: &'a str,
}

fn bullet(line: &str) -> Option<&str> {
    let marker = line.split_once([' ', '\t'])?;
    let numbered = marker
        .0
        .strip_suffix(['.', ')'])
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    (numbered || matches!(marker.0, "-" | "*" | "+")).then(|| marker.1.trim_start())
}

fn item<'a>(raw: &'a str, plain: bool, previous: &mut usize) -> Result<Node<'a>, String> {
    let line = raw.trim();
    let depth = line.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&depth) && line[depth..].starts_with(' ') {
        return Ok(Node {
            heading: true,
            depth,
            label: line[depth..].trim_start(),
        });
    }
    let label = match bullet(line) {
        Some(s) => ["[ ] ", "[x] ", "[X] "]
            .into_iter()
            .find_map(|prefix| s.strip_prefix(prefix))
            .unwrap_or(s)
            .trim_start(),
        None if plain => line,
        None => return Err(INVALID.into()),
    };
    // Only one node per input line, including after a checkbox.
    if label.is_empty()
        || bullet(label).is_some()
        || label.starts_with('>')
        || label.starts_with("```")
    {
        return Err(INVALID.into());
    }
    let mut depth = raw
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| if c == '\t' { 2 } else { 1 })
        .sum::<usize>();
    if depth > 32 {
        return Err(INVALID.into());
    }
    if plain {
        if depth < 2 || depth % 2 != 0 || depth > *previous + 2 {
            return Err(INVALID.into());
        }
        *previous = depth;
        depth -= 2;
    }
    Ok(Node {
        heading: false,
        depth,
        label,
    })
}

pub(super) fn document(title: &str, outline: &str) -> Result<String, String> {
    let mut lines = outline.lines().filter(|s| !s.trim().is_empty()).peekable();
    if lines.peek().is_some_and(|s| s.trim().starts_with("```")) {
        let opening = lines.next().unwrap().trim();
        if opening[3..].contains('`') || lines.next_back().map(str::trim) != Some("```") {
            return Err(INVALID.into());
        }
    }
    let mut lines = lines.filter(|s| s.trim() != "---").peekable();
    // Some engines supply the title followed by unmarked, indented labels.
    let plain = lines.peek().is_some_and(|s| s.trim() == title);
    if plain
        || lines.peek().is_some_and(|s| {
            s.trim()
                .strip_prefix("# ")
                .is_some_and(|t| t.trim() == title)
        })
    {
        lines.next();
    }
    let mut previous = 0;
    let mut nodes = Vec::new();
    for raw in lines {
        if nodes.len() >= 499 {
            return Err(LIMIT.into());
        }
        nodes.push(item(raw, plain, &mut previous)?);
    }
    let (first, rest) = nodes.split_first().ok_or(INVALID)?;
    // A heading owns all following lists until a sibling or higher heading.
    let wrapper = !rest.is_empty()
        && rest.iter().all(|n| {
            if first.heading {
                !n.heading || n.depth > first.depth
            } else {
                !n.heading && n.depth > first.depth
            }
        });
    let mut document = format!("# {title}\n\n");
    let mut headings = 0;
    let mut indent = 0;
    if wrapper {
        if first.heading {
            headings = first.depth.saturating_sub(1);
        } else {
            indent = rest.iter().map(|n| n.depth).min().unwrap_or(0);
        }
    }
    for node in &nodes[usize::from(wrapper)..] {
        if node.heading {
            document.push_str(&"#".repeat((node.depth - headings).max(2)));
            document.push(' ');
        } else {
            document.push_str(&" ".repeat(node.depth - indent));
            document.push_str("- ");
        }
        document.push_str(node.label);
        document.push('\n');
    }
    if document.encode_utf16().count() > 100_000 {
        return Err(LIMIT.into());
    }
    Ok(document)
}
