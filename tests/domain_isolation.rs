//! Domain-layer isolation (issue #32, ADR 0009): API, federation and
//! delivery handlers must not run direct `sqlx::query*` calls — they go
//! through `src/domain/`. This test scans the sources so a regression
//! fails CI instead of slipping in.
//!
//! Allowed in those layers: `sqlx::` type annotations on transaction
//! parameters (`&mut sqlx::SqliteTransaction`, `&mut
//! sqlx::SqliteConnection`) and the `use sqlx::SqlitePool` import.

fn collect_rs_files(dir: &str, out: &mut Vec<String>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path.to_string_lossy(), out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path.to_string_lossy().into_owned());
        }
    }
}

fn direct_query_lines(path: &str) -> Vec<(usize, String)> {
    let content = match std::fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    content
        .lines()
        .enumerate()
        .filter(|(_, line)| {
            let trimmed = line.trim_start();
            trimmed.starts_with("sqlx::query")
        })
        .map(|(i, line)| (i + 1, line.trim().to_string()))
        .collect()
}

#[test]
fn api_federation_delivery_have_no_direct_sqlx_queries() {
    let mut files = Vec::new();
    for dir in ["src/api", "src/federation", "src/delivery"] {
        collect_rs_files(dir, &mut files);
    }
    assert!(!files.is_empty(), "source directories not found");

    let mut violations = Vec::new();
    for file in &files {
        for (line_no, line) in direct_query_lines(file) {
            violations.push(format!("{file}:{line_no}: {line}"));
        }
    }
    assert!(
        violations.is_empty(),
        "direct sqlx::query* calls outside the domain/db layer (issue #32, ADR 0009):\n{}",
        violations.join("\n")
    );
}
