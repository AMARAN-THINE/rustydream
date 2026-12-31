//! Stress test: parse every real Goonstation map.
//! Set GOON_MAPS to the goonstation repo root; skipped otherwise.
use byond_map;

#[test]
fn parses_all_real_maps() {
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = match std::env::var("GOON_MAPS") {
        Ok(r) => std::path::PathBuf::from(r),
        Err(_) => manifest.join("../../../goonstation"),
    };
    if !root.is_dir() {
        eprintln!("no Goonstation at {}: not tested", root.display());
        return;
    }
    let mut count = 0;
    let mut failed = Vec::new();
    let mut unresolved = 0;
    walk(&std::path::PathBuf::from(&root), &mut count, &mut failed, &mut unresolved).unwrap();
    eprintln!("parsed {count} maps, {unresolved} unresolved tile keys");
    assert!(failed.is_empty(), "failures:\n{}", failed.join("\n"));
    assert!(count > 100, "expected many maps, got {count}");
    assert_eq!(unresolved, 0, "all tiles should resolve to templates");
}

fn walk(
    dir: &std::path::Path,
    count: &mut usize,
    failed: &mut Vec<String>,
    unresolved: &mut usize,
) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            walk(&path, count, failed, unresolved)?;
        } else if path.extension().map(|e| e == "dmm").unwrap_or(false) {
            *count += 1;
            eprintln!("parsing {}", path.file_name().unwrap().to_string_lossy());
            match byond_map::load(&path) {
                Ok(map) => {
                    for layer in &map.layers {
                        for row in &layer.rows {
                            for key in row {
                                if !map.templates.contains_key(key) {
                                    *unresolved += 1;
                                }
                            }
                        }
                    }
                    if map.templates.is_empty() && !map.layers.is_empty() {
                        failed.push(format!("{}: no templates", path.display()));
                    }
                }
                Err(e) => failed.push(format!("{}: {e}", path.display())),
            }
        }
    }
    Ok(())
}
