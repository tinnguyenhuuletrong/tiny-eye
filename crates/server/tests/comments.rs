//! Code tells its own story (CONTRIBUTING.md, principle 5). These rules keep comments few and short.

use std::path::{Path, PathBuf};

/// Comment lines allowed per crate. The count may only go down: when you remove comments, lower it.
const BUDGET: &[(&str, usize)] = &[("engine", 429), ("mcp-oauth", 97), ("server", 232), ("tqs", 115)];
const MAX_BLOCK_LINES: usize = 3;
const MAX_MODULE_DOC_LINES: usize = 6;
const MAX_COMMENT_CHARS: usize = 100;

#[derive(Debug, PartialEq)]
enum Kind {
    Line,
    Doc,
    ModuleDoc,
}

struct Comment {
    kind: Kind,
    text: String,
}

fn comment_of(line: &str) -> Option<Comment> {
    let line = line.trim_start();
    let (kind, rest) = if let Some(rest) = line.strip_prefix("//!") {
        (Kind::ModuleDoc, rest)
    } else if let Some(rest) = line.strip_prefix("///") {
        (Kind::Doc, rest)
    } else if let Some(rest) = line.strip_prefix("//") {
        (Kind::Line, rest)
    } else {
        return trailing_comment(line).map(|text| Comment { kind: Kind::Line, text });
    };
    Some(Comment { kind, text: rest.trim().to_string() })
}

fn trailing_comment(code: &str) -> Option<String> {
    let mut in_string = false;
    let mut prev = ' ';
    for (i, c) in code.char_indices() {
        match c {
            '"' if prev != '\\' => in_string = !in_string,
            '/' if !in_string && prev == '/' && code[..i - 1].ends_with(' ') => return Some(code[i + 1..].trim().to_string()),
            _ => {}
        }
        prev = c;
    }
    None
}

fn looks_like_code(text: &str) -> bool {
    let starts_like_code = ["let ", "fn ", "pub ", "use ", "if ", "for ", "match ", "return ", "self."].iter().any(|p| text.starts_with(p));
    let ends_like_code = text.ends_with(';') || text.ends_with('{') || text == "}";
    starts_like_code && ends_like_code
}

fn mentions_an_issue(text: &str) -> bool {
    text.split('#').skip(1).any(|after| after.starts_with(|c: char| c.is_ascii_digit()))
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = vec![];
    for entry in std::fs::read_dir(dir).expect("read crate dir").flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    files
}

struct Report {
    comment_lines: usize,
    problems: Vec<String>,
}

type Block = Option<(Kind, usize, usize)>;

fn close_block(path: &Path, block: &mut Block, problems: &mut Vec<String>) {
    if let Some((kind, start, len)) = block.take() {
        let max = if kind == Kind::ModuleDoc { MAX_MODULE_DOC_LINES } else { MAX_BLOCK_LINES };
        if len > max {
            problems.push(format!("{}:{start}: {len} comment lines in a row (max {max})", path.display()));
        }
    }
}

fn check_file(path: &Path, full_path: &Path, report: &mut Report) {
    let source = std::fs::read_to_string(full_path).expect("read source");
    let mut block: Block = None;
    for (i, line) in source.lines().enumerate() {
        let at = format!("{}:{}", path.display(), i + 1);
        let Some(comment) = comment_of(line) else {
            close_block(path, &mut block, &mut report.problems);
            continue;
        };
        report.comment_lines += 1;
        if mentions_an_issue(&comment.text) {
            report.problems.push(format!("{at}: issue number in a comment; it belongs in the commit message"));
        }
        if comment.kind == Kind::Line && looks_like_code(&comment.text) {
            report.problems.push(format!("{at}: commented-out code; delete it (git keeps it)"));
        }
        if comment.text.chars().count() > MAX_COMMENT_CHARS {
            report.problems.push(format!("{at}: comment longer than {MAX_COMMENT_CHARS} characters"));
        }
        let own_line = line.trim_start().starts_with("//");
        match &mut block {
            Some((kind, _, len)) if own_line && *kind == comment.kind => *len += 1,
            _ if own_line => {
                close_block(path, &mut block, &mut report.problems);
                block = Some((comment.kind, i + 1, 1));
            }
            _ => close_block(path, &mut block, &mut report.problems),
        }
    }
    close_block(path, &mut block, &mut report.problems);
}

#[test]
fn code_explains_itself_with_few_short_comments() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repo root");
    let mut problems = vec![];
    for &(name, budget) in BUDGET {
        let mut report = Report { comment_lines: 0, problems: vec![] };
        for file in rust_files(&repo.join("crates").join(name)) {
            check_file(file.strip_prefix(&repo).unwrap_or(&file), &file, &mut report);
        }
        problems.extend(report.problems);
        let used = report.comment_lines;
        if used > budget {
            problems.push(format!("{name}: {used} comment lines, budget {budget}. Make the code clearer instead of explaining it."));
        } else if used < budget {
            problems.push(format!("{name}: {used} comment lines, budget {budget}. Lower BUDGET for {name} to {used} in this file."));
        }
    }
    assert!(problems.is_empty(), "\n{}\n", problems.join("\n"));
}

#[test]
fn rules_see_what_they_should() {
    assert!(mentions_an_issue("fixed in #74"));
    assert!(!mentions_an_issue("the # sign"));
    assert!(looks_like_code("let x = 1;"));
    assert!(!looks_like_code("let the caller decide"));
    assert_eq!(trailing_comment("let a = 1; // why").as_deref(), Some("why"));
    assert_eq!(trailing_comment(r#"let url = "http://x";"#), None);
}
