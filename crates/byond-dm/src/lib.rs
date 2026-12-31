//! Minimal DM (Dream Maker) source scanner.
//!
//! Not a DM compiler — just an index builder: walks `.dm` files and records
//! `icon` / `icon_state` assignments attributed to each declared `/type/path`,
//! so renderers can resolve a turf type to the graphic it draws without
//! running a DM runtime.
//!
//! Heuristics:
//!   * A type declaration is a line starting with `/` followed by an
//!     identifier path, optionally with a `{ ... }` body.
//!   * Assignments inside `/proc/...` or `/var/...` scopes are ignored.
//!   * The most specific (longest) matching type wins at lookup time.

use std::collections::BTreeMap;
use std::path::Path;

/// Icon info attributed to a type path.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TypeIcons {
    pub icon: Option<String>,
    pub icon_state: Option<String>,
}

/// Index of icon assignments by type path.
#[derive(Debug, Default)]
pub struct IconIndex {
    entries: BTreeMap<String, TypeIcons>,
}

impl IconIndex {
    /// Icons recorded for an exact type path.
    pub fn get(&self, path: &str) -> Option<&TypeIcons> {
        self.entries.get(path)
    }

    /// Resolve icons for a type path, walking up ancestors until a type with
    /// at least an icon_state is found.
    pub fn resolve<'a, 'b>(&'a self, path: &'b str) -> Option<(&'b str, &'a TypeIcons)> {
        let mut cur: &str = path;
        loop {
            if let Some(e) = self.entries.get(cur) {
                if e.icon_state.is_some() || e.icon.is_some() {
                    return Some((cur, e));
                }
            }
            match cur.rfind('/') {
                Some(pos) if pos > 0 => cur = &cur[..pos],
                _ => return None,
            }
        }
    }

    /// Walk up ancestors and return the nearest value for a single field,
    /// so `icon` and `icon_state` can be inherited independently.
    pub fn resolve_field(&self, path: &str, icon: bool) -> Option<&str> {
        let mut cur: &str = path;
        loop {
            if let Some(e) = self.entries.get(cur) {
                let v = if icon { e.icon.as_deref() } else { e.icon_state.as_deref() };
                if v.is_some() {
                    return v;
                }
            }
            match cur.rfind('/') {
                Some(pos) if pos > 0 => cur = &cur[..pos],
                _ => return None,
            }
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Scan a directory tree for `.dm` files and build the icon index.
pub fn index_dir(root: &Path) -> Result<IconIndex, String> {
    let mut index = IconIndex::default();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().map(|e| e == "dm").unwrap_or(false) {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                index_file(&mut index, &text);
            }
        }
    }
    Ok(index)
}

/// Scan DM source text, recording icon assignments per type.
fn index_file(index: &mut IconIndex, text: &str) {
    // State machine: we track the current type path, whether we are inside a
    // proc/var scope (whose assignments belong to no static type), and brace
    // depth.
    let mut cur_type: Option<String> = None;
    let mut in_proc = false;
    let mut depth: i32 = 0;
    let mut type_depth: i32 = 0; // depth at which cur_type's body ends
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        // Strip trailing comments (naive: // outside quotes).
        let cleaned = strip_comment(trimmed);

        // Type/proc declaration: starts with '/'.
        if cleaned.starts_with('/') && !in_proc {
            if let Some((path, opens_body)) = parse_type_decl(cleaned) {
                if is_proc_or_var(&path) {
                    in_proc = true;
                    cur_type = None;
                    continue;
                }
                cur_type = Some(path.clone());
                if opens_body {
                    type_depth = depth;
                } else {
                    // Declaration without a body on this line: assignments may
                    // follow on subsequent lines until an indented block or a
                    // new declaration; treat as depth -1 sentinel.
                    type_depth = depth - 1;
                }
                // Count braces on this line.
                depth += count_braces(cleaned);
                continue;
            }
        }

        if in_proc {
            depth += count_braces(cleaned);
            if depth <= 0 {
                in_proc = false;
                depth = 0;
            }
            continue;
        }

        // Assignment lines inside a type body.
        if let Some(ty) = cur_type.clone() {
            if let Some((key, value)) = parse_assignment(cleaned) {
                let entry = index.entries.entry(ty).or_default();
                match key {
                    "icon" => entry.icon = Some(value),
                    "icon_state" => entry.icon_state = Some(value),
                    _ => {}
                }
            }
        }

        depth += count_braces(cleaned);
        if depth <= type_depth && depth >= 0 && !cleaned.ends_with('{') {
            // End of the type body (best effort).
            if depth == type_depth && type_depth >= 0 {
                cur_type = None;
            }
        }
    }
}

/// True for `/proc/...`, `/verb/...`, `/var/...` declarations whose
/// assignments are dynamic, not static type state.
fn is_proc_or_var(path: &str) -> bool {
    if path.starts_with("/proc") || path.starts_with("/var") || path.starts_with("/datum/vars") {
        return true;
    }
    path.split('/').any(|seg| seg == "proc" || seg == "verb")
}

fn strip_comment(s: &str) -> &str {
    let mut in_str: Option<char> = None;
    for (i, c) in s.char_indices() {
        match in_str {
            Some(q) => {
                if c == q {
                    in_str = None;
                }
            }
            None => match c {
                '\'' | '"' => in_str = Some(c),
                '/' if s[i..].starts_with("//") => return &s[..i],
                _ => {}
            },
        }
    }
    s
}

/// Parse `/some/path` or `/some/path {` or `/some/path/thing` declarations.
/// Returns (path, has_open_brace).
fn parse_type_decl(s: &str) -> Option<(String, bool)> {
    let mut end = s.len();
    let mut has_brace = false;
    for (i, c) in s.char_indices() {
        if c == '{' {
            end = i;
            has_brace = true;
            break;
        }
        if c == '(' || c == '=' || c.is_whitespace() {
            end = i;
            break;
        }
    }
    let path = s[..end].trim();
    if path.starts_with('/') && path.len() > 1 && path.chars().all(|c| c.is_alphanumeric() || c == '/' || c == '_' || c == '.') {
        Some((path.to_string(), has_brace))
    } else {
        None
    }
}

/// Parse `key = "value"` or `key = 'value'` (string values only).
fn parse_assignment(s: &str) -> Option<(&'static str, String)> {
    for key in ["icon_state", "icon"] {
        if let Some(rest) = s.strip_prefix(key) {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('=') {
                let rest = rest.trim();
                let quote = rest.chars().next()?;
                if quote == '\'' || quote == '"' {
                    let inner: String = rest
                        .chars()
                        .skip(1)
                        .take_while(|&c| c != quote)
                        .collect();
                    return Some((key, inner));
                }
            }
        }
    }
    None
}

/// Net brace count on a line (crude but adequate for DM bodies).
fn count_braces(s: &str) -> i32 {
    let mut open = 0;
    let mut close = 0;
    let mut in_str: Option<char> = None;
    for c in s.chars() {
        match in_str {
            Some(q) => {
                if c == q {
                    in_str = None;
                }
            }
            None => match c {
                '\'' | '"' => in_str = Some(c),
                '{' => open += 1,
                '}' => close += 1,
                _ => {}
            },
        }
    }
    open - close
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_icon_assignments() {
        let src = "\
/turf/simulated/floor/twotone
	icon_state = \"twotone_base\"

/turf/simulated/floor/twotone/darkblue
	icon_state = \"darkblue\"
	icon = 'icons/turf/floors.dmi'

/obj/machinery/door
	icon_state = \"door\"

/obj/machinery/door/proc/open()
	icon_state = \"should_be_ignored\"
";
        let mut index = IconIndex::default();
        index_file(&mut index, src);
        let db = index.get("/turf/simulated/floor/twotone/darkblue").unwrap();
        assert_eq!(db.icon_state.as_deref(), Some("darkblue"));
        assert_eq!(db.icon.as_deref(), Some("icons/turf/floors.dmi"));
        assert!(index.get("/turf/simulated/floor/twotone").unwrap().icon_state.is_some());
        // proc scope ignored
        assert!(index.get("/obj/machinery/door/proc/open").is_none()
            || index.get("/obj/machinery/door/proc/open").unwrap().icon_state.is_none());
    }

    #[test]
    fn resolves_through_ancestors() {
        let src = "\
/turf/simulated/floor
	icon_state = \"floor_base\"

/turf/simulated
	icon_state = \"sim_base\"
";
        let mut index = IconIndex::default();
        index_file(&mut index, src);
        let (path, e) = index.resolve("/turf/simulated/floor/grime").unwrap();
        assert_eq!(path, "/turf/simulated/floor");
        assert_eq!(e.icon_state.as_deref(), Some("floor_base"));
    }
}
