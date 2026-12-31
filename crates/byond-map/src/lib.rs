//! Parser for BYOND `.dmm` (Dream Maker Map) text format.
//!
//! A map file contains:
//!   * atom templates: `"c" = (/turf/simulated/floor, /area/x { ... })`
//!   * z-level chunks: `(x,y,z) = {"` followed by rows of one char per
//!     tile, terminated by `"}`.
//!
//! This parser is deliberately lenient: values we don't model keep their
//! raw text so round-tripping and inspection stay possible.

use std::collections::BTreeMap;
use std::path::Path;

/// A parsed value from a DMM.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Number(f64),
    Text(String),
    Path(String),
    Typecast(String),
    Null,
    List(Vec<Value>),
    Assoc(Vec<(String, Value)>),
    /// `key = value` pair inside an association list.
    Assign(Box<Value>, Box<Value>),
    Raw(String),
}

impl Value {
    /// Try to read a string value (Text/Path/Raw).
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Text(s) | Value::Path(s) | Value::Raw(s) => Some(s),
            _ => None,
        }
    }
}

/// One `/type` entry inside a template, with its optional variable block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TypeBlock {
    pub path: String,
    pub vars: BTreeMap<String, Value>,
}

/// A template: the ordered list of types sharing one map character.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Template {
    pub types: Vec<TypeBlock>,
}

impl Template {
    /// The turf type (first entry) — the layer-0 atom drawn under everything.
    pub fn turf(&self) -> Option<&TypeBlock> {
        self.types.first()
    }

    /// Look up a variable across all type blocks (later blocks win).
    pub fn var(&self, key: &str) -> Option<&Value> {
        self.types.iter().rev().find_map(|t| t.vars.get(key))
    }
}

/// One loaded map chunk (a rectangular slice of one z-level).
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    /// Rows of tile keys, top row first. Multi-character template keys are
    /// split back into individual tiles (maps may exceed 255 tiles per row).
    pub rows: Vec<Vec<String>>,
}

impl Layer {
    pub fn width(&self) -> usize {
        self.rows.iter().map(|r| r.len()).max().unwrap_or(0)
    }
    pub fn height(&self) -> usize {
        self.rows.len()
    }
    pub fn tile(&self, col: usize, row: usize) -> Option<&str> {
        self.rows.get(row)?.get(col).map(|s| s.as_str())
    }
}

/// A parsed map.
#[derive(Debug, Clone, Default)]
pub struct Map {
    pub templates: BTreeMap<String, Template>,
    pub layers: Vec<Layer>,
}

impl Map {
    /// Total tile count across all layers.
    pub fn tile_count(&self) -> usize {
        self.layers.iter().map(|l| l.width() * l.height()).sum()
    }

    /// Template for a tile key, if defined.
    pub fn template(&self, key: &str) -> Option<&Template> {
        self.templates.get(key)
    }
}

/// Parse a DMM from a UTF-8 string.
pub fn parse(text: &str) -> Result<Map, String> {
    let mut map = Map::default();
    let bytes: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    let n = bytes.len();
    while i < n {
        // Skip whitespace and comments.
        match bytes[i] {
            c if c.is_whitespace() => { i += 1; continue }
            '/' if bytes.get(i + 1) == Some(&'/') => {
                while i < n && bytes[i] != '\n' { i += 1; }
                continue;
            }
            _ => {}
        }

        if bytes[i] == '"' {
            // Template: "key" = ( types )   (key may be multi-character)
            i += 1;
            let key_start = i;
            while i < n && bytes[i] != '"' {
                i += 1;
            }
            let key: String = bytes[key_start..i].iter().collect();
            if bytes.get(i) != Some(&'"') {
                return Err(format!("unterminated template key near offset {key_start}"));
            }
            i += 1;
            skip_ws(&bytes, &mut i);
            if bytes.get(i) != Some(&'=') {
                return Err(format!("expected '=' after template key near {i}"));
            }
            i += 1;
            skip_ws(&bytes, &mut i);
            if bytes.get(i) != Some(&'(') {
                return Err(format!("expected '(' for template near {i}"));
            }
            i += 1;
            let types = parse_type_list(&bytes, &mut i)?;
            map.templates.insert(key, Template { types });
        } else if bytes[i] == '(' {
            // Chunk: (x,y,z) = {" rows "}
            let (x, y, z) = parse_coords(&bytes, &mut i)?;
            skip_ws(&bytes, &mut i);
            if bytes.get(i) != Some(&'=') {
                return Err(format!("expected '=' after chunk coords near {i}"));
            }
            i += 1;
            skip_ws(&bytes, &mut i);
            if bytes.get(i) != Some(&'{') {
                return Err(format!("expected '{{' for chunk near {i}"));
            }
            i += 1;
            if bytes.get(i) != Some(&'"') {
                return Err(format!("expected '\"' opening chunk near {i}"));
            }
            i += 1;
            let mut rows = Vec::new();
            let mut row = String::new();
            loop {
                let c = *bytes.get(i).ok_or("unterminated chunk")?;
                i += 1;
                match c {
                    '\n' => {
                        if !row.is_empty() {
                            rows.push(std::mem::take(&mut row));
                        }
                    }
                    '\r' => {}
                    '"' => break,
                    _ => row.push(c),
                }
            }
            if !row.is_empty() {
                rows.push(row);
            }
            // Split each raw row into tile keys (longest match wins).
            let keys: Vec<String> = map.templates.keys().cloned().collect();
            let max_key = keys.iter().map(|k| k.chars().count()).max().unwrap_or(1);
            let rows = rows
                .into_iter()
                .map(|raw| {
                    let chars: Vec<char> = raw.chars().collect();
                    let mut tiles = Vec::new();
                    let mut j = 0;
                    while j < chars.len() {
                        let mut matched = None;
                        for len in (1..=max_key.min(chars.len() - j)).rev() {
                            let candidate: String = chars[j..j + len].iter().collect();
                            if map.templates.contains_key(&candidate) {
                                matched = Some(candidate);
                                break;
                            }
                        }
                        match matched {
                            Some(k) => {
                                j += k.chars().count();
                                tiles.push(k);
                            }
                            None => {
                                // Unknown tile: keep the char as its own key.
                                tiles.push(chars[j].to_string());
                                j += 1;
                            }
                        }
                    }
                    tiles
                })
                .collect();
            // Consume closing '"}'.
            if bytes.get(i) == Some(&'}') {
                i += 1;
            }
            map.layers.push(Layer { x, y, z, rows });
        } else {
            return Err(format!("unexpected character '{}' at offset {i}", bytes[i]));
        }
    }
    Ok(map)
}

/// Parse a map from a file.
pub fn load(path: impl AsRef<Path>) -> Result<Map, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    parse(&text)
}

fn skip_ws(chars: &[char], i: &mut usize) {
    while *i < chars.len() && (chars[*i].is_whitespace() || chars[*i] == ',') {
        *i += 1;
    }
}

/// Parse `(/turf/x, /obj/y { ... }, ...)` — the opening '(' already consumed.
fn parse_type_list(chars: &[char], i: &mut usize) -> Result<Vec<TypeBlock>, String> {
    let mut types = Vec::new();
    loop {
        skip_ws(chars, i);
        if chars.get(*i) == Some(&')') {
            *i += 1;
            return Ok(types);
        }
        if chars.get(*i).is_none() {
            return Err("unterminated type list".into());
        }
        types.push(parse_type_block(chars, i)?);
        skip_ws(chars, i);
    }
}

/// Parse one `/type/path` with optional `{ vars }`.
fn parse_type_block(chars: &[char], i: &mut usize) -> Result<TypeBlock, String> {
    skip_ws(chars, i);
    if chars.get(*i) != Some(&'/') {
        return Err(format!("expected '/' type path at offset {i}"));
    }
    let start = *i;
    while *i < chars.len() && !matches!(chars[*i], '\n' | '\r' | ',' | ')' | '{' | ';') {
        *i += 1;
    }
    let path: String = chars[start..*i].iter().collect();
    skip_ws(chars, i);
    let mut block = TypeBlock {
        path: path.trim().to_string(),
        vars: BTreeMap::new(),
    };
    if chars.get(*i) == Some(&'{') {
        *i += 1;
        block.vars = parse_var_block(chars, i)?;
    }
    Ok(block)
}

/// Parse `key = value; ...` until the matching '}'.
fn parse_var_block(chars: &[char], i: &mut usize) -> Result<BTreeMap<String, Value>, String> {
    let mut vars = BTreeMap::new();
    loop {
        skip_ws(chars, i);
        if chars.get(*i) == Some(&'}') {
            *i += 1;
            return Ok(vars);
        }
        if chars.get(*i).is_none() {
            return Err("unterminated variable block".into());
        }
        // key
        let start = *i;
        while *i < chars.len() && !matches!(chars[*i], '=' | ';' | '\n') {
            *i += 1;
        }
        let key: String = chars[start..*i].iter().collect();
        let key = key.trim().to_string();
        skip_ws(chars, i);
        if chars.get(*i) != Some(&'=') {
            return Err(format!("expected '=' in variable block near {i}"));
        }
        *i += 1;
        let value = parse_value(chars, i)?;
        vars.insert(key, value);
        skip_ws(chars, i);
        if chars.get(*i) == Some(&';') || chars.get(*i) == Some(&',') {
            *i += 1;
        }
    }
}

/// Parse one value: string, number, path, list, or null.
fn parse_value(chars: &[char], i: &mut usize) -> Result<Value, String> {
    skip_ws(chars, i);
    match chars.get(*i) {
        Some('&') | Some('\'') | Some('"') => {
            let quote = chars[*i];
            *i += 1;
            let mut s = String::new();
            loop {
                let c = *chars.get(*i).ok_or("unterminated string")?;
                *i += 1;
                if c == quote {
                    break;
                }
                if c == '\\' {
                    // Escaped character: keep it verbatim.
                    if let Some(&next) = chars.get(*i) {
                        s.push(next);
                        *i += 1;
                    }
                    continue;
                }
                s.push(c);
            }
            Ok(Value::Text(s))
        }
        Some('{') | Some('(') => {
            let (open, close) = if chars[*i] == '{' { ('{', '}') } else { ('(', ')') };
            *i += 1;
            let mut items = Vec::new();
            loop {
                skip_ws(chars, i);
                if chars.get(*i) == Some(&close) {
                    *i += 1;
                    return Ok(Value::List(items));
                }
                if chars.get(*i) == Some(&open) {
                    // Nested list: recurse.
                    items.push(parse_value(chars, i)?);
                    continue;
                }
                if chars.get(*i).is_none() {
                    return Err(format!("unterminated {open} list"));
                }
                let before = *i;
                items.push(parse_value(chars, i)?);
                if *i == before {
                    return Err(format!("no progress parsing {open} list"));
                }
                skip_ws(chars, i);
                if chars.get(*i) == Some(&';') || chars.get(*i) == Some(&',') {
                    *i += 1;
                }
            }
        }
        Some('/') => {
            let start = *i;
            while *i < chars.len() && !matches!(chars[*i], ';' | ',' | '\n' | '}' | ')' | ' ') {
                *i += 1;
            }
            let mut path: String = chars[start..*i].iter().collect();
            // typecast: '/path as anything'
            if chars.get(*i) == Some(&' ') {
                let save = *i;
                *i += 1;
                skip_ws(chars, i);
                let wstart = *i;
                while *i < chars.len() && !chars[*i].is_whitespace()
                    && !matches!(chars[*i], ';' | ',' | '\n' | '}' | ')')
                {
                    *i += 1;
                }
                let w: String = chars[wstart..*i].iter().collect();
                if w.eq_ignore_ascii_case("as") {
                    skip_ws(chars, i);
                    let tstart = *i;
                    while *i < chars.len() && !chars[*i].is_whitespace()
                        && !matches!(chars[*i], ';' | ',' | '\n' | '}' | ')')
                    {
                        *i += 1;
                    }
                    let t: String = chars[tstart..*i].iter().collect();
                    path.push_str(&format!(" as {t}"));
                } else {
                    *i = save;
                }
            }
            Ok(Value::Path(path))
        }
        _ => {
            // number / null / list(...) / bare word
            let start = *i;
            while *i < chars.len() && !matches!(chars[*i], ';' | ',' | '\n' | '}' | '=' | '(' | ')') {
                *i += 1;
            }
            let word: String = chars[start..*i].iter().collect();
            let word = word.trim();
            if word.eq_ignore_ascii_case("null") {
                return Ok(Value::Null);
            }
            if word.eq_ignore_ascii_case("list") && chars.get(*i) == Some(&'(') {
                *i += 1;
                let mut items = Vec::new();
                loop {
                    skip_ws(chars, i);
                    if chars.get(*i) == Some(&')') {
                        *i += 1;
                        return Ok(Value::List(items));
                    }
                    if chars.get(*i).is_none() {
                        return Err("unterminated list()".into());
                    }
                    let before = *i;
                    let key = parse_value(chars, i)?;
                    skip_ws(chars, i);
                    if chars.get(*i) == Some(&'=') {
                        *i += 1;
                        let value = parse_value(chars, i)?;
                        items.push(Value::Assign(Box::new(key), Box::new(value)));
                    } else {
                        items.push(key);
                    }
                    if *i == before {
                        return Err("no progress parsing list()".into());
                    }
                    skip_ws(chars, i);
                    if chars.get(*i) == Some(&';') || chars.get(*i) == Some(&',') {
                        *i += 1;
                    }
                }
            }
            if let Ok(num) = word.parse::<f64>() {
                return Ok(Value::Number(num));
            }
            Ok(Value::Raw(word.to_string()))
        }
    }
}

/// Parse `(x,y,z)` including the parens.
fn parse_coords(chars: &[char], i: &mut usize) -> Result<(i32, i32, i32), String> {
    // '(' already at *i
    *i += 1;
    let mut nums = Vec::new();
    loop {
        skip_ws(chars, i);
        let start = *i;
        if chars.get(*i) == Some(&'-') {
            *i += 1;
        }
        while *i < chars.len() && chars[*i].is_ascii_digit() {
            *i += 1;
        }
        let s = &chars[start..*i];
        if let Ok(v) = s.iter().collect::<String>().parse::<i32>() {
            nums.push(v);
        }
        while *i < chars.len() && chars[*i].is_whitespace() {
            *i += 1;
        }
        match chars.get(*i) {
            Some(',') => *i += 1,
            Some(')') => { *i += 1; break }
            _ => return Err(format!("malformed coordinates near {i}")),
        }
    }
    if nums.len() != 3 {
        return Err(format!("expected 3 coordinates, got {nums:?}"));
    }
    Ok((nums[0], nums[1], nums[2]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"// comment
"a" = (
/turf/simulated/floor,
/area/void)
"w" = (
/turf/simulated/wall {
	icon = 'icons/test.dmi';
	icon_state = "wall";
	name = "wall";
	},
/area/void)
(1,2,3) = {"
aa
aw"}
"#;

    #[test]
    fn parses_templates_and_layers() {
        let map = parse(SAMPLE).unwrap();
        assert_eq!(map.templates.len(), 2);
        let a = map.template("a").unwrap();
        assert_eq!(a.turf().unwrap().path, "/turf/simulated/floor");
        let wall = map.template("w").unwrap();
        assert_eq!(
            wall.var("icon").and_then(|v| v.as_str()),
            Some("icons/test.dmi")
        );
        assert_eq!(wall.var("icon_state").and_then(|v| v.as_str()), Some("wall"));
        assert_eq!(map.layers.len(), 1);
        let l = &map.layers[0];
        assert_eq!((l.x, l.y, l.z), (1, 2, 3));
        assert_eq!(l.tile(0, 0), Some("a"));
        assert_eq!(l.tile(1, 1), Some("w"));
        assert_eq!(map.tile_count(), 4);
    }

    #[test]
    fn parses_list_value() {
        let mut i = 0;
        let chars: Vec<char> = "list(/x,/y)".chars().collect();
        let v = parse_value(&chars, &mut i).unwrap();
        assert!(matches!(v, Value::List(ref items) if items.len() == 2));
    }

    #[test]
    fn parses_coords_negative() {
        let mut i = 0;
        let chars: Vec<char> = "(-1,0,2) = {\"\"}".chars().collect();
        let r = parse_coords(&chars, &mut i);
        eprintln!("chars: {:?}", &chars[..8.min(chars.len())]);
        let (x, y, z) = r.unwrap();
        assert_eq!((x, y, z), (-1, 0, 2));
    }
}
