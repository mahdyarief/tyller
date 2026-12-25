use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::Path;

const MAX_SKILL_BYTES: usize = 8192;
const MAX_TOTAL_BYTES: usize = 48 * 1024;
const MAX_RESULTS: usize = 32;
const MAX_ENTRIES: usize = 256;

fn valid_id(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_dir() && !m.file_type().is_symlink())
        .unwrap_or(false)
}

pub(super) fn discover(root: &Path) -> Result<Vec<serde_json::Value>, String> {
    let root = fs::canonicalize(root).map_err(|_| "Cannot access workspace")?;
    let agents = root.join(".agents");
    if !real_dir(&agents) {
        return Ok(Vec::new());
    }
    let skills = agents.join("skills");
    if !real_dir(&skills) {
        return Ok(Vec::new());
    }
    let entries = fs::read_dir(&skills).map_err(|_| "Cannot read skills directory")?;
    let mut found: Vec<(String, String, String, String)> = Vec::new();
    let mut inspected = 0usize;
    let mut total_bytes = 0usize;
    for entry in entries {
        inspected += 1;
        if inspected > MAX_ENTRIES {
            break;
        }
        let entry = entry.map_err(|_| "Cannot read skills directory")?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !valid_id(name) {
            continue;
        }
        let dir = entry.path();
        if !real_dir(&dir) {
            continue;
        }
        let dir_canon = match fs::canonicalize(&dir) {
            Ok(path) if path.starts_with(&root) => path,
            _ => continue,
        };
        let file = dir_canon.join("SKILL.md");
        let meta = match fs::symlink_metadata(&file) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if !meta.file_type().is_file() || meta.file_type().is_symlink() {
            continue;
        }
        let file_canon = match fs::canonicalize(&file) {
            Ok(path) if path.starts_with(&root) => path,
            _ => continue,
        };
        let handle = fs::File::open(&file_canon).map_err(|_| "Cannot open skill")?;
        let mut bytes = Vec::new();
        handle
            .take(MAX_SKILL_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read skill")?;
        if bytes.len() > MAX_SKILL_BYTES {
            return Err("skill_too_large".into());
        }
        total_bytes = total_bytes
            .checked_add(bytes.len())
            .ok_or("skill_too_large")?;
        if total_bytes > MAX_TOTAL_BYTES {
            return Err("skills_too_large".into());
        }
        let text = String::from_utf8(bytes).map_err(|_| "skill_not_utf8")?;
        if found.len() >= MAX_RESULTS {
            return Err("too_many_skills".into());
        }
        let revision = format!("{:x}", Sha256::digest(text.as_bytes()));
        let source = format!(".agents/skills/{name}/SKILL.md");
        found.push((name.to_string(), text, source, revision));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found
        .into_iter()
        .map(|(id, text, source, revision)| {
            serde_json::json!({
                "id": id,
                "text": text,
                "source": source,
                "revision": revision,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_skill(root: &Path, name: &str, text: &str) {
        let dir = root.join(".agents/skills").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), text).unwrap();
    }

    #[test]
    fn discovers_valid_skills_only() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_skill(root, "alpha-1", "hello");
        write_skill(root, "bad name", "nope");
        write_skill(root, "has.dot", "nope");
        fs::write(root.join(".agents/skills/loose.md"), "loose").unwrap();
        let list = discover(root).unwrap();
        assert_eq!(list.len(), 1);
        let item = &list[0];
        assert_eq!(item["id"], "alpha-1");
        assert_eq!(item["text"], "hello");
        assert_eq!(item["source"], ".agents/skills/alpha-1/SKILL.md");
        let expected = format!("{:x}", Sha256::digest(b"hello"));
        assert_eq!(item["revision"], expected);
    }

    #[test]
    fn rejects_symlink_escape() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("workspace");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(root.join(".agents/skills")).unwrap();
        fs::create_dir_all(outside.join("SKILL.md").parent().unwrap()).unwrap();
        fs::write(outside.join("SKILL.md"), "secret").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join(".agents/skills/leak")).unwrap();
            let inside = root.join(".agents/skills/real");
            fs::create_dir_all(&inside).unwrap();
            std::os::unix::fs::symlink(outside.join("SKILL.md"), inside.join("SKILL.md")).unwrap();
        }
        assert!(discover(&root).unwrap().is_empty());
    }

    #[test]
    fn bounds_file_size_and_utf8() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_skill(root, "big", &"a".repeat(MAX_SKILL_BYTES + 1));
        assert_eq!(discover(root).unwrap_err(), "skill_too_large");
        let root2 = tmp.path().join("utf8");
        write_skill(&root2, "bad", "ok");
        fs::write(root2.join(".agents/skills/bad/SKILL.md"), [0xff, 0xfe]).unwrap();
        assert_eq!(discover(&root2).unwrap_err(), "skill_not_utf8");
        let root3 = tmp.path().join("total");
        for i in 0..7 {
            write_skill(&root3, &format!("s{i}"), &"a".repeat(MAX_SKILL_BYTES));
        }
        assert_eq!(discover(&root3).unwrap_err(), "skills_too_large");
    }
}
