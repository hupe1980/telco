//! Repository guards, run by `just guards` and CI.
//!
//! - `check-pointers`: no tracked file points into the local planning trees or cites a
//!   planning id, so a clone reads whole.
//! - `check-citations`: every legal rule id in the crates is in the rule catalogue,
//!   and every catalogue entry names a primary-source URL.
//! - `check-sql-clock`: the daemon never asks the database for a business date; "today"
//!   comes from the injected clock as a bind parameter.
//! - `check-actions`: every `uses:` in a workflow is pinned to a 40-character commit SHA
//!   (a tag can be moved under a release), and no workflow reads a stored registry token.
//! - `check-neutral`: a published crate (one without `publish = false`) names no
//!   platform family and no shared profile (`<name>@1`) in its sources, manifest or
//!   README; such names belong to the services that use them.
//! - `check-purity`: the rating core reads no clock, file, environment, process,
//!   network or random source, has no hash-ordered collection, no `unsafe` and no float.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let root = repo_root();
    let result = match std::env::args().nth(1).as_deref() {
        Some("check-pointers") => check_pointers(&root, &tracked_files(&root)),
        Some("check-citations") => check_citations(&root.join("crates")),
        Some("check-purity") => check_purity(&root.join("crates/telco-core/src")),
        Some("check-sql-clock") => check_sql_clock(&root.join("services")).and_then(|a| {
            check_sql_clock(&root.join("crates/telco-service")).map(|b| format!("{a}\n{b}"))
        }),
        Some("check-cents") => check_cents(&root.join("crates"))
            .and_then(|a| check_cents(&root.join("services")).map(|b| format!("{a}\n{b}"))),
        Some("docs-md") => {
            let output = std::env::args_os()
                .nth(2)
                .map_or_else(|| root.join("target/site"), PathBuf::from);
            docs_md(&root.join("site"), &output)
        }
        Some("check-actions") => check_actions(&root.join(".github/workflows")),
        Some("check-neutral") => check_neutral(&root.join("crates")),
        _ => {
            eprintln!(
                "usage: cargo xtask <check-pointers|check-citations|check-purity|check-sql-clock|check-cents|check-actions|check-neutral|docs-md>"
            );
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(problems) => {
            for p in &problems {
                eprintln!("❌ {p}");
            }
            ExitCode::FAILURE
        }
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// Tracked files plus untracked files git does not ignore.
fn tracked_files(root: &Path) -> Vec<PathBuf> {
    let out = Command::new("git")
        .args(["ls-files", "--cached", "--others", "--exclude-standard"])
        .current_dir(root)
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| root.join(l))
            .collect(),
        _ => Vec::new(),
    }
}

const POINTER_PATHS: [&str; 2] = ["concepts/", "specs/"];
const POINTER_IDS: [&str; 4] = ["ADR-", "FR-", "SR-", "SC-"];

/// Finds pointers into the planning trees in `files` (paths relative to `root`).
pub fn check_pointers(root: &Path, files: &[PathBuf]) -> Result<String, Vec<String>> {
    let mut problems = Vec::new();
    let mut scanned = 0;
    for f in files {
        let rel = f
            .strip_prefix(root)
            .unwrap_or(f)
            .to_string_lossy()
            .replace('\\', "/");
        // The guard itself, the ignore file that names the trees, and the fixtures.
        if rel.starts_with("xtask/") || rel == ".gitignore" || rel.starts_with("specs/") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        scanned += 1;
        for (n, line) in text.lines().enumerate() {
            for p in POINTER_PATHS {
                if line.contains(p) && !line.contains(&format!("pricebooks/{p}")) {
                    problems.push(format!("{rel}:{}: points into {p}", n + 1));
                }
            }
            for id in POINTER_IDS {
                if has_id(line, id, 3) {
                    problems.push(format!("{rel}:{}: cites a planning id ({id}…)", n + 1));
                }
            }
            if has_task_id(line) {
                problems.push(format!("{rel}:{}: cites a task id (T###)", n + 1));
            }
        }
    }
    if problems.is_empty() {
        Ok(format!("🔗 pointers: {scanned} files stand alone"))
    } else {
        Err(problems)
    }
}

/// `prefix` followed by at least `min_digits` digits, not preceded by a letter.
fn has_id(line: &str, prefix: &str, min_digits: usize) -> bool {
    line.match_indices(prefix).any(|(i, _)| {
        let before_ok = line[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        let digits = line[i + prefix.len()..]
            .chars()
            .take_while(char::is_ascii_digit)
            .count();
        before_ok && digits >= min_digits.min(1) && (prefix == "ADR-" || digits == min_digits)
    })
}

fn has_task_id(line: &str) -> bool {
    let b = line.as_bytes();
    (0..b.len()).any(|i| {
        b[i] == b'T'
            && i + 4 <= b.len()
            && b[i + 1..i + 4].iter().all(u8::is_ascii_digit)
            && (i == 0 || !b[i - 1].is_ascii_alphanumeric())
            && (i + 4 == b.len() || !b[i + 4].is_ascii_alphanumeric())
    })
}

/// Every rule-id string literal in `crates_dir` is catalogued with a source URL.
pub fn check_citations(crates_dir: &Path) -> Result<String, Vec<String>> {
    let mut files = Vec::new();
    collect_rs(crates_dir, &mut files);
    let catalogue: Vec<(String, String)> = files
        .iter()
        .filter(|f| f.ends_with("rules.rs"))
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .flat_map(|t| catalogue_entries(&t))
        .collect();
    let mut problems = Vec::new();
    for (id, source) in &catalogue {
        if !source.starts_with("https://") {
            problems.push(format!("rule {id} has no primary-source URL"));
        }
    }
    let mut cited = 0;
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        for lit in string_literals(&text) {
            if is_rule_id(&lit) {
                cited += 1;
                if !catalogue.iter().any(|(id, _)| *id == lit) {
                    problems.push(format!(
                        "{}: rule id \"{lit}\" is not in the rule catalogue (rules.rs)",
                        f.display()
                    ));
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(format!(
            "📜 citations: {} rules catalogued, {cited} citations resolve",
            catalogue.len()
        ))
    } else {
        Err(problems)
    }
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != "target") {
                collect_rs(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn catalogue_entries(text: &str) -> Vec<(String, String)> {
    // `const NAME: &str = "https://…";` lets several rules share one source.
    let consts: Vec<(String, String)> = text
        .lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("const ")?;
            let (name, value) = rest.split_once(": &str = ")?;
            Some((
                name.trim().to_owned(),
                string_literals(value).into_iter().next()?,
            ))
        })
        .collect();
    let mut out = Vec::new();
    let mut id = None;
    for line in text.lines() {
        let l = line.trim();
        if let Some(v) = l.strip_prefix("id: ") {
            id = string_literals(v).into_iter().next();
        } else if let Some(v) = l.strip_prefix("source: ")
            && let Some(i) = id.take()
        {
            let source = string_literals(v).into_iter().next().unwrap_or_else(|| {
                let name = v.trim().trim_end_matches(',');
                consts
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, s)| s.clone())
                    .unwrap_or_default()
            });
            out.push((i, source));
        }
    }
    out
}

fn string_literals(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('"') else { break };
        out.push(after[..end].to_owned());
        rest = &after[end + 1..];
    }
    out
}

/// A legal rule id: a two-letter jurisdiction, a dash, then an instrument and article.
fn is_rule_id(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() > 6
        && b[0].is_ascii_uppercase()
        && b[1].is_ascii_uppercase()
        && b[2] == b'-'
        && s[3..].chars().any(|c| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && matches!(&s[..2], "DE" | "EU")
}

/// Ambient state, hash order and randomness the rating core must not touch.
const IMPURE: [&str; 10] = [
    "SystemTime",
    "Instant::now",
    "std::fs",
    "std::env",
    "std::process",
    "std::net",
    "thread_rng",
    "getrandom",
    "HashMap",
    "HashSet",
];

/// Whole words the rating core must not contain.
const FORBIDDEN_WORDS: [&str; 3] = ["unsafe", "f32", "f64"];

/// Scans the non-comment lines of every `.rs` file in `src`.
pub fn check_purity(src: &Path) -> Result<String, Vec<String>> {
    let mut files = Vec::new();
    collect_rs(src, &mut files);
    let mut problems = Vec::new();
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        for (n, line) in text.lines().enumerate() {
            let code = line.trim_start();
            if code.starts_with("//") {
                continue;
            }
            let at = format!("{}:{}", f.display(), n + 1);
            for token in IMPURE {
                if code.contains(token) {
                    problems.push(format!("{at}: `{token}` in the rating core"));
                }
            }
            for word in FORBIDDEN_WORDS {
                if has_word(code, word) {
                    problems.push(format!("{at}: `{word}` in the rating core"));
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(format!(
            "🧊 pure: {} files without clock, I/O, hash order, unsafe or floats",
            files.len()
        ))
    } else {
        Err(problems)
    }
}

fn has_word(line: &str, word: &str) -> bool {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    line.match_indices(word).any(|(i, _)| {
        line[..i].chars().next_back().is_none_or(|c| !is_word(c))
            && line[i + word.len()..]
                .chars()
                .next()
                .is_none_or(|c| !is_word(c))
    })
}

/// SQL that reads the database's clock. `clock_timestamp()` stays allowed: it records
/// when a row was written, never a business date.
const SQL_CLOCK: [&str; 5] = [
    "now()",
    "current_date",
    "current_timestamp",
    "localtimestamp",
    "transaction_timestamp()",
];

/// Scans `.rs` and `.sql` files below `dir` for database-side business dates.
pub fn check_sql_clock(dir: &Path) -> Result<String, Vec<String>> {
    let mut files = Vec::new();
    collect_ext(dir, &["rs", "sql"], &mut files);
    let mut problems = Vec::new();
    for f in &files {
        // The injected clock itself is the one place that reads the system time.
        if f.ends_with("src/clock.rs") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        for (n, line) in text.lines().enumerate() {
            let code = line.trim_start();
            if code.starts_with("//") || code.starts_with("--") {
                continue;
            }
            // A monotonic Rust timer measures latency and has no business date.
            let lower = if f.extension().is_some_and(|ext| ext == "rs") {
                code.replace("Instant::now()", "").to_ascii_lowercase()
            } else {
                code.to_ascii_lowercase()
            };
            for token in SQL_CLOCK {
                if lower.contains(token) {
                    problems.push(format!(
                        "{}:{}: `{token}` takes the date from the database; bind the clock's today instead",
                        f.display(),
                        n + 1
                    ));
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(format!(
            "🕰️ sql clock: {} files take today from the injected clock",
            files.len()
        ))
    } else {
        Err(problems)
    }
}

/// Cents by hand: an amount times 100, then an integer cast, truncates a fraction of a
/// cent without a word. Compared with all whitespace removed, so a chain split across
/// lines is caught too.
const HAND_CENTS: [&str; 4] = [
    "*Decimal::ONE_HUNDRED",
    "checked_mul(Decimal::ONE_HUNDRED)",
    "checked_mul(100.into())",
    "*dec!(100)",
];

/// Amounts become cents only through `telco_core::money::minor_units`, which refuses a
/// fraction of a cent instead of truncating it.
pub fn check_cents(dir: &Path) -> Result<String, Vec<String>> {
    let mut files = Vec::new();
    collect_ext(dir, &["rs"], &mut files);
    let mut problems = Vec::new();
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        let code: String = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .flat_map(str::chars)
            .filter(|c| !c.is_whitespace())
            .collect();
        for token in HAND_CENTS {
            if code.contains(token) {
                problems.push(format!(
                    "{}: `{token}` makes cents by hand; use telco_core::money::minor_units",
                    f.display()
                ));
            }
        }
    }
    if problems.is_empty() {
        Ok(format!(
            "🪙 cents: {} files convert amounts through minor_units",
            files.len()
        ))
    } else {
        Err(problems)
    }
}

/// Write a Markdown twin of every docs page at `docs/<page>.md` and
/// The facts an answer engine should quote, ahead of the page list.
const FACTS: &str = "\
- Status: pre-1.0 and experimental; APIs can change between minor versions.
- Licence: MIT OR Apache-2.0. Language: Rust 1.94+. Source: https://github.com/hupe1980/telco
- Crates: telco-core (pure rating and contract dates), telco-events (CloudEvents catalogue), \
telco-render (letters and call itemisations: HTML, PDF/UA-1, PDF/A-3b), telco (CLI), telco-service (service shell).
- telco rates and explains; the account system (konto, or one that takes the same signed handover) \
issues the invoice, keeps the account and collects the money.
- Every line of a closed month can be recomputed and explained with cited evidence; an AI model \
never decides a charge, it may only word a checked reply draft.
";

/// `llms.txt` listing them, so a coding agent reads the docs without HTML.
pub fn docs_md(site: &Path, public: &Path) -> Result<String, Vec<String>> {
    let content = site.join("content/docs");
    let config =
        std::fs::read_to_string(site.join("config.toml")).map_err(|e| vec![e.to_string()])?;
    let field = |text: &str, key: &str| -> Option<String> {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{key} = ")))
            .map(|v| v.trim().trim_matches('"').to_owned())
    };
    let summary = field(&config, "description").unwrap_or_default();
    if !public.is_dir() {
        return Err(vec![format!(
            "{} is missing: create the output directory first",
            public.display()
        )]);
    }
    let mut pages = Vec::new();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&content)
        .map_err(|e| vec![e.to_string()])?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md") && !p.ends_with("_index.md"))
        .collect();
    files.sort();
    for f in files {
        let text = std::fs::read_to_string(&f).map_err(|e| vec![e.to_string()])?;
        let Some(rest) = text.strip_prefix("+++") else {
            continue;
        };
        let Some((front, body)) = rest.split_once("+++") else {
            continue;
        };
        let title = field(front, "title").unwrap_or_default();
        let desc = field(front, "description").unwrap_or_default();
        let weight: i64 = field(front, "weight")
            .and_then(|w| w.parse().ok())
            .unwrap_or(0);
        let slug = f
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        // Markdown downloads are one directory shallower than rendered guide pages.
        let mut markdown = body.replace("](../../", "](../");
        for (start, _) in body.match_indices("](@/") {
            let Some((target, _)) = body[start + 4..].split_once(')') else {
                continue;
            };
            let (path, fragment) = target.split_at(target.find('#').unwrap_or(target.len()));
            if let Some(slug) = path.strip_suffix(".md") {
                markdown = markdown.replace(
                    &format!("](@/{target})"),
                    &format!("](../{slug}/{fragment})"),
                );
            }
        }
        let twin = format!("# {title}\n\n> {desc}\n{markdown}");
        std::fs::create_dir_all(public.join("docs")).map_err(|e| vec![e.to_string()])?;
        std::fs::write(public.join(format!("docs/{slug}.md")), twin)
            .map_err(|e| vec![e.to_string()])?;
        pages.push((weight, title, slug, desc));
    }
    pages.sort();
    let mut llms = format!(
        "# telco\n\n> {summary}\n\n{FACTS}\nEvery page also exists as Markdown at the same address with `.md`.\n\n## Docs\n\n"
    );
    for (_, title, slug, desc) in &pages {
        let _ = writeln!(llms, "- [{title}](docs/{slug}.md): {desc}");
    }
    llms.push_str("\n## Optional\n\n- [Source](https://github.com/hupe1980/telco): crates, services, price books\n- [Deutsch](de/): the home page in German\n");
    std::fs::write(public.join("llms.txt"), llms).map_err(|e| vec![e.to_string()])?;
    Ok(format!(
        "📄 docs-md: {} pages as Markdown, llms.txt written",
        pages.len()
    ))
}

fn collect_ext(dir: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != "target") {
                collect_ext(&p, exts, out);
            }
        } else if p.extension().is_some_and(|x| exts.iter().any(|e| x == *e)) {
            out.push(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
    }

    #[test]
    fn neutral_guard_fails_on_a_published_crate_only() {
        let problems = check_neutral(&fixtures().join("neutral/crates")).unwrap_err();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("leaky") && problems[0].contains("open-utility"));
        assert_eq!(
            names_the_stack("the erasure@1 profile").as_deref(),
            Some("erasure@1")
        );
        assert_eq!(names_the_stack("serde_json@1.0.157"), None);
        assert_eq!(names_the_stack("user@1"), Some("user@1".to_owned()));
    }

    #[test]
    fn pointers_guard_fails_on_its_fixture() {
        let root = fixtures().join("pointers");
        let files = vec![root.join("bad.md")];
        let problems = check_pointers(&root, &files).unwrap_err();
        assert!(problems.iter().any(|p| p.contains("points into concepts/")));
        assert!(problems.iter().any(|p| p.contains("ADR-")));
        assert!(problems.iter().any(|p| p.contains("FR-")));
        assert!(problems.iter().any(|p| p.contains("task id")));
    }

    #[test]
    fn pointers_guard_passes_clean_text() {
        let root = fixtures().join("pointers");
        assert!(check_pointers(&root, &[root.join("good.md")]).is_ok());
    }

    #[test]
    fn citations_guard_fails_on_its_fixture() {
        let problems = check_citations(&fixtures().join("citations")).unwrap_err();
        assert!(problems.iter().any(|p| p.contains("DE-TKG-99-1-invented")));
        assert!(problems.iter().any(|p| p.contains("no primary-source URL")));
    }

    #[test]
    fn purity_guard_fails_on_its_fixture() {
        let problems = check_purity(&fixtures().join("purity")).unwrap_err();
        for needle in ["std::fs", "HashMap", "SystemTime", "`f64`", "`unsafe`"] {
            assert!(
                problems.iter().any(|p| p.contains(needle)),
                "{needle}: {problems:?}"
            );
        }
        assert!(
            !problems.iter().any(|p| p.contains("bad.rs:1:")),
            "a comment was flagged"
        );
    }

    #[test]
    fn purity_guard_passes_the_real_core() {
        assert!(check_purity(&repo_root().join("crates/telco-core/src")).is_ok());
    }

    #[test]
    fn sql_clock_guard_fails_on_its_fixture() {
        let problems = check_sql_clock(&fixtures().join("sqlclock")).unwrap_err();
        assert!(problems.iter().any(|p| p.contains("now()")));
        assert!(problems.iter().any(|p| p.contains("current_date")));
        assert!(!problems.iter().any(|p| p.contains("clock_timestamp")));
    }

    #[test]
    fn cents_guard_fails_on_its_fixture() {
        let problems = check_cents(&fixtures().join("cents")).unwrap_err();
        assert!(problems.iter().any(|p| p.contains("*Decimal::ONE_HUNDRED")));
        assert!(
            problems
                .iter()
                .any(|p| p.contains("checked_mul(100.into())"))
        );
        assert_eq!(problems.len(), 2, "{problems:?}");
    }

    #[test]
    fn cents_guard_passes_the_crates_and_services() {
        assert!(check_cents(&repo_root().join("crates")).is_ok());
        assert!(check_cents(&repo_root().join("services")).is_ok());
    }

    #[test]
    fn sql_clock_guard_passes_the_services_and_their_scaffold() {
        assert!(check_sql_clock(&repo_root().join("services")).is_ok());
        assert!(check_sql_clock(&repo_root().join("crates/telco-service")).is_ok());
    }

    #[test]
    fn citations_guard_passes_the_real_crates() {
        assert!(check_citations(&repo_root().join("crates")).is_ok());
    }
}

/// Whether `text` names the platform family or a shared profile (`erasure@1`).
fn names_the_stack(text: &str) -> Option<String> {
    if text.contains("open-utility") {
        return Some("open-utility".to_owned());
    }
    text.match_indices("@1").find_map(|(i, _)| {
        let name: String = text[..i]
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_lowercase() || *c == '-')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let after = text[i + 2..].chars().next();
        (name.len() > 2 && !after.is_some_and(|c| c.is_ascii_digit() || c == '.'))
            .then(|| format!("{name}@1"))
    })
}

/// Every published crate under `dir` is free of the stack's names.
fn check_neutral(dir: &Path) -> Result<String, Vec<String>> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let mut problems = Vec::new();
    let mut crates = 0;
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| vec![format!("{}: {e}", dir.display())])?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("Cargo.toml").is_file())
        .collect();
    dirs.sort();
    for c in dirs {
        let manifest = std::fs::read_to_string(c.join("Cargo.toml")).unwrap_or_default();
        if manifest
            .lines()
            .any(|l| l.replace(' ', "") == "publish=false")
        {
            continue;
        }
        crates += 1;
        let mut files = vec![c.join("Cargo.toml"), c.join("README.md")];
        walk(&c.join("src"), &mut files);
        for f in files {
            let Ok(text) = std::fs::read_to_string(&f) else {
                continue;
            };
            for (n, line) in text.lines().enumerate() {
                if let Some(name) = names_the_stack(line) {
                    problems.push(format!("{}:{}: names {name}", f.display(), n + 1));
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(format!(
            "🧭 check-neutral: {crates} published crates name no platform or shared profile"
        ))
    } else {
        Err(problems)
    }
}

/// Every `uses:` pinned to a full commit SHA, and no stored publishing token.
fn check_actions(dir: &Path) -> Result<String, Vec<String>> {
    let mut problems = Vec::new();
    let mut checked = 0;
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| vec![format!("{}: {e}", dir.display())])?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "yml" || x == "yaml"))
        .collect();
    files.sort();
    for f in files {
        let text = std::fs::read_to_string(&f).map_err(|e| vec![e.to_string()])?;
        let name = f
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        problems.extend(unpinned(&name, &text));
        checked += text
            .lines()
            .filter(|l| l.trim_start().trim_start_matches("- ").starts_with("uses:"))
            .count();
    }
    if problems.is_empty() {
        Ok(format!(
            "🔒 check-actions: {checked} actions pinned to a commit, no stored publishing token"
        ))
    } else {
        Err(problems)
    }
}

/// The findings of one workflow file.
fn unpinned(name: &str, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let t = line.trim_start().trim_start_matches("- ");
        if let Some(target) = t.strip_prefix("uses:") {
            let target = target
                .split('#')
                .next()
                .unwrap_or_default()
                .trim()
                .trim_matches('"');
            let pinned = match target.split_once('@') {
                _ if target.starts_with("./") => true,
                Some((_, rev)) => rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()),
                None => false,
            };
            if !pinned {
                out.push(format!(
                    "{name}:{}: `{target}` is not pinned to a commit SHA",
                    n + 1
                ));
            }
        }
        if t.contains("secrets.CARGO_REGISTRY_TOKEN") || t.contains("secrets.CRATES_IO_TOKEN") {
            out.push(format!(
                "{name}:{}: a stored registry token; publish by Trusted Publishing",
                n + 1
            ));
        }
    }
    out
}

#[cfg(test)]
mod action_tests {
    use super::unpinned;

    #[test]
    fn a_tag_a_short_sha_and_a_stored_token_are_refused() {
        let wf = "steps:\n  - uses: actions/checkout@v4\n  - uses: x/y@3d3c42e\n  - uses: x/y@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7\n  - uses: ./local\n    env: { CARGO_REGISTRY_TOKEN: ${{ secrets.CARGO_REGISTRY_TOKEN }} }\n";
        let found = unpinned("ci.yml", wf);
        assert_eq!(found.len(), 3, "{found:#?}");
        assert!(found[0].contains("ci.yml:2") && found[0].contains("actions/checkout@v4"));
        assert!(found[1].contains("ci.yml:3"));
        assert!(found[2].contains("stored registry token"));
    }
}

#[cfg(test)]
mod estate_tests {
    use std::path::Path;

    fn read(p: &str) -> String {
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(p)).unwrap()
    }

    /// The base demo exposes the Desk, the scoped customer API and konto on loopback.
    #[test]
    fn the_demo_publishes_only_loopback_entries() {
        let compose = read("compose.yaml");
        let mut ports = Vec::new();
        let mut service = "";
        let mut in_ports = false;
        for line in compose.lines() {
            if line.starts_with("  ") && !line.starts_with("   ") {
                service = line.trim().trim_end_matches(':');
            }
            if in_ports && line.starts_with("      - ") {
                ports.push((service, line.trim()));
            } else {
                in_ports = line == "    ports:";
            }
        }
        ports.sort_unstable();
        assert_eq!(
            ports,
            [
                (
                    "desk",
                    r#"- "${TELCO_BIND:-127.0.0.1}:${TELCO_PORT:-9400}:9400""#
                ),
                ("konto", r#"- "127.0.0.1:${TELCO_KONTO_PORT:-9409}:8080""#),
                (
                    "portald",
                    r#"- "127.0.0.1:${TELCO_PORTAL_PORT:-9406}:9406""#
                ),
            ]
        );
    }

    /// The account system uses credentials from the repository in the demo and in
    /// development: loopback only, and the same image by digest in both.
    #[test]
    fn the_local_account_system_is_pinned_and_loopback_only() {
        let images = ["compose.yaml", "deploy/dev/compose.yaml"].map(|f| {
            let compose = read(f);
            assert!(
                compose
                    .lines()
                    .filter(|l| l.contains("TELCO_KONTO_PORT"))
                    .all(|l| l.trim().starts_with(r#"- "127.0.0.1:"#)),
                "{f}"
            );
            compose
                .lines()
                .find(|l| l.contains("/konto-kontod"))
                .expect("konto runs beside telco")
                .trim()
                .to_owned()
        });
        assert!(images[0].contains("@sha256:"), "{}", images[0]);
        assert_eq!(images[0], images[1]);
    }

    /// The image runs as a non-root user on a distroless base without a shell.
    #[test]
    fn the_image_is_distroless_and_nonroot() {
        let file = read("deploy/Dockerfile");
        let last_from = file.lines().rfind(|l| l.starts_with("FROM ")).unwrap();
        assert!(
            last_from.contains("gcr.io/distroless/") && last_from.contains(":nonroot@sha256:"),
            "{last_from}"
        );
        let last_user = file.lines().rfind(|l| l.starts_with("USER ")).unwrap();
        assert_eq!(last_user, "USER nonroot");
        for f in ["deploy/Dockerfile", "web/desk/Dockerfile"] {
            assert!(
                read(f)
                    .lines()
                    .filter(|l| l.starts_with("FROM "))
                    .all(|l| l.contains("@sha256:")),
                "{f}: every base image is pinned by digest"
            );
        }
    }

    /// telco issues no invoice and keeps no accounts: nothing may send a reader to the
    /// service, settings or guides that once did.
    #[test]
    fn nothing_names_the_former_ledger() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let gone = [
            ["account", "ingd"].concat(),
            ["TELCO_INVOICE_", "ISSUER"].concat(),
            ["TELCO_", "ACCOUNTS"].concat(),
            ["TELCO_", "ACCOUNTING_URL"].concat(),
            ["docs/invoice-", "issuer"].concat(),
            // The account system's own payment events: telco reads the shared outcome.
            ["de.konto.", "payment."].concat(),
        ];
        let mut found = Vec::new();
        for file in super::tracked_files(&root) {
            if file.ends_with("CHANGELOG.md") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            for name in &gone {
                if text.contains(name.as_str()) {
                    found.push(format!("{}: {name}", file.display()));
                }
            }
        }
        assert!(found.is_empty(), "{found:#?}");
    }

    /// The proof runs veraPDF pinned by digest and downloads nothing itself.
    #[test]
    fn the_proof_runs_only_a_pinned_tool() {
        let script = read("scripts/proof.sh");
        let digest = script
            .lines()
            .find_map(|l| l.strip_prefix("VERAPDF=verapdf/cli@sha256:"))
            .and_then(|l| l.split_whitespace().next())
            .expect("veraPDF by digest");
        assert!(digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(!script.contains("curl") && !script.contains("java -"));
    }

    /// The playground writes text, never markup, and caps what a share link may expand to.
    #[test]
    fn the_playground_writes_text_only_and_bounds_links() {
        let js = read("site/static/playground/playground.js");
        for sink in [
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "document.write",
            "eval(",
            "new Function",
        ] {
            let code: String = js
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(!code.contains(sink), "playground.js uses {sink}");
        }
        assert!(
            js.contains("const MAX_LINK_BYTES = 256 * 1024;"),
            "the decompression cap"
        );
        assert!(
            js.contains("if (size > MAX_LINK_BYTES)"),
            "the cap is enforced while reading"
        );
    }

    /// Every release binary is attested before it is uploaded; nothing else is attached.
    #[test]
    fn release_binaries_are_attested_before_upload() {
        let wf = read(".github/workflows/release.yml");
        let job = &wf[wf.find("  binaries:").expect("a binaries job")
            ..wf.find("  github-release:").expect("a release job")];
        let attest = job
            .find("actions/attest-build-provenance@")
            .expect("the binaries are attested");
        let upload = job
            .find("actions/upload-artifact@")
            .expect("the binaries are uploaded");
        assert!(attest < upload, "attest before upload");
        assert!(
            job.contains("subject-path: dist/*") && job.contains("path: dist/*"),
            "the same files are attested and uploaded"
        );
        assert!(job.contains("id-token: write") && job.contains("attestations: write"));
    }
}
