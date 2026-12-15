//! Code tells its own story (CONTRIBUTING.md, principle 5). These rules keep comments few and short,
//! in the Rust crates and in the web code (UI, examples, website).

use std::path::{Path, PathBuf};

struct Area {
    name: &'static str,
    dir: &'static str,
    language: Language,
    /// Comment lines allowed. The count may only go down: when you remove comments, lower it.
    budget: usize,
}

const AREAS: &[Area] = &[
    Area { name: "engine", dir: "crates/engine", language: Language::Rust, budget: 433 },
    Area { name: "mcp-oauth", dir: "crates/mcp-oauth", language: Language::Rust, budget: 97 },
    Area { name: "server", dir: "crates/server", language: Language::Rust, budget: 235 },
    Area { name: "tqs", dir: "crates/tqs", language: Language::Rust, budget: 117 },
    Area { name: "ui", dir: "ui/src", language: Language::Web, budget: 62 },
    Area { name: "examples", dir: "examples", language: Language::Web, budget: 29 },
    Area { name: "website", dir: "website/src", language: Language::Web, budget: 12 },
];
const MAX_BLOCK_LINES: usize = 3;
const MAX_MODULE_DOC_LINES: usize = 6;
const MAX_COMMENT_CHARS: usize = 100;
const NOT_SOURCE_DIRS: &[&str] = &["node_modules", "dist", "build", ".docusaurus", "target"];

#[derive(Clone, Copy, PartialEq)]
enum Language {
    Rust,
    Web,
}

impl Language {
    fn reads(self, path: &Path) -> bool {
        let generated = path.to_string_lossy().contains(".gen.");
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
        let extensions: &[&str] = match self {
            Language::Rust => &["rs"],
            Language::Web => &["ts", "tsx", "js", "mjs", "css"],
        };
        !generated && extensions.contains(&extension)
    }

    fn quotes(self) -> &'static [char] {
        match self {
            Language::Rust => &['"'],
            Language::Web => &['"', '\'', '`'],
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Line,
    Doc,
    ModuleDoc,
    Block,
}

struct Comment {
    kind: Kind,
    text: String,
    own_line: bool,
}

#[derive(Default)]
struct Scanner {
    open_block: Option<Kind>,
}

impl Scanner {
    fn comment_of(&mut self, line: &str, language: Language) -> Option<Comment> {
        let line = line.trim();
        if let Some(kind) = self.open_block {
            return Some(self.inside_block(line, kind));
        }
        let opened = line.strip_prefix("{/*").or_else(|| line.strip_prefix("/*"));
        if let Some(rest) = opened.filter(|_| language == Language::Web) {
            let kind = if rest.starts_with('*') { Kind::Doc } else { Kind::Block };
            return Some(self.inside_block(rest.trim_start_matches('*'), kind));
        }
        let (kind, rest) = if let Some(rest) = line.strip_prefix("//!") {
            (Kind::ModuleDoc, rest)
        } else if let Some(rest) = line.strip_prefix("///") {
            (Kind::Doc, rest)
        } else if let Some(rest) = line.strip_prefix("//") {
            (Kind::Line, rest)
        } else {
            let text = trailing_comment(line, language.quotes())?;
            return Some(Comment { kind: Kind::Line, text, own_line: false });
        };
        Some(Comment { kind, text: rest.trim().to_string(), own_line: true })
    }

    fn inside_block(&mut self, line: &str, kind: Kind) -> Comment {
        let (text, closed) = match line.split_once("*/") {
            Some((text, _)) => (text, true),
            None => (line, false),
        };
        self.open_block = if closed { None } else { Some(kind) };
        let text = text.trim().trim_start_matches('*').trim();
        Comment { kind, text: text.to_string(), own_line: true }
    }
}

fn trailing_comment(code: &str, quotes: &[char]) -> Option<String> {
    let mut open_quote: Option<char> = None;
    let mut prev = ' ';
    for (i, c) in code.char_indices() {
        match open_quote {
            Some(q) if c == q && prev != '\\' => open_quote = None,
            None if quotes.contains(&c) => open_quote = Some(c),
            None if c == '/' && prev == '/' && code[..i - 1].ends_with(' ') => return Some(code[i + 1..].trim().to_string()),
            _ => {}
        }
        prev = c;
    }
    None
}

fn looks_like_code(text: &str) -> bool {
    const CODE_STARTS: &[&str] = &[
        "let ",
        "const ",
        "fn ",
        "function ",
        "pub ",
        "use ",
        "import ",
        "export ",
        "if ",
        "for ",
        "match ",
        "return ",
        "await ",
        "self.",
    ];
    let ends_like_code = text.ends_with(';') || text.ends_with('{') || text == "}";
    CODE_STARTS.iter().any(|p| text.starts_with(p)) && ends_like_code
}

fn mentions_an_issue(text: &str) -> bool {
    text.split('#').skip(1).any(|after| after.starts_with(|c: char| c.is_ascii_digit()))
}

fn source_files(dir: &Path, language: Language) -> Vec<PathBuf> {
    let mut files = vec![];
    for entry in std::fs::read_dir(dir).expect("read source dir").flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() && !NOT_SOURCE_DIRS.contains(&name.to_string_lossy().as_ref()) {
            files.extend(source_files(&path, language));
        } else if path.is_file() && language.reads(&path) {
            files.push(path);
        }
    }
    files
}

struct Report {
    comment_lines: usize,
    problems: Vec<String>,
}

/// (kind, first line, text lines) of the comment block being read.
type Block = Option<(Kind, usize, usize)>;

fn close_block(path: &Path, block: &mut Block, problems: &mut Vec<String>) {
    if let Some((kind, start, len)) = block.take() {
        let max = if kind == Kind::ModuleDoc { MAX_MODULE_DOC_LINES } else { MAX_BLOCK_LINES };
        if len > max {
            problems.push(format!("{}:{start}: {len} comment lines in a row (max {max})", path.display()));
        }
    }
}

fn check_file(shown: &Path, full_path: &Path, language: Language, report: &mut Report) {
    let source = std::fs::read_to_string(full_path).expect("read source");
    let mut scanner = Scanner::default();
    let mut block: Block = None;
    for (i, line) in source.lines().enumerate() {
        let Some(comment) = scanner.comment_of(line, language) else {
            close_block(shown, &mut block, &mut report.problems);
            continue;
        };
        if comment.text.is_empty() {
            continue;
        }
        report.comment_lines += 1;
        let at = format!("{}:{}", shown.display(), i + 1);
        if mentions_an_issue(&comment.text) {
            report.problems.push(format!("{at}: issue number in a comment; it belongs in the commit message"));
        }
        if matches!(comment.kind, Kind::Line | Kind::Block) && looks_like_code(&comment.text) {
            report.problems.push(format!("{at}: commented-out code; delete it (git keeps it)"));
        }
        if comment.text.chars().count() > MAX_COMMENT_CHARS {
            report.problems.push(format!("{at}: comment longer than {MAX_COMMENT_CHARS} characters"));
        }
        match &mut block {
            Some((kind, _, len)) if comment.own_line && *kind == comment.kind => *len += 1,
            _ if comment.own_line => {
                close_block(shown, &mut block, &mut report.problems);
                block = Some((comment.kind, i + 1, 1));
            }
            _ => close_block(shown, &mut block, &mut report.problems),
        }
    }
    close_block(shown, &mut block, &mut report.problems);
}

#[test]
fn code_explains_itself_with_few_short_comments() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repo root");
    let mut problems = vec![];
    for area in AREAS {
        let mut report = Report { comment_lines: 0, problems: vec![] };
        for file in source_files(&repo.join(area.dir), area.language) {
            check_file(file.strip_prefix(&repo).unwrap_or(&file), &file, area.language, &mut report);
        }
        problems.extend(report.problems);
        let (name, used, budget) = (area.name, report.comment_lines, area.budget);
        if used > budget {
            problems.push(format!("{name}: {used} comment lines, budget {budget}. Make the code clearer instead of explaining it."));
        } else if used < budget {
            problems.push(format!("{name}: {used} comment lines, budget {budget}. Lower the budget of {name} to {used} in this file."));
        }
    }
    assert!(problems.is_empty(), "\n{}\n", problems.join("\n"));
}

#[test]
fn rules_see_what_they_should() {
    assert!(mentions_an_issue("fixed in #74"));
    assert!(!mentions_an_issue("the # sign"));
    assert!(looks_like_code("let x = 1;"));
    assert!(looks_like_code("const x = f();"));
    assert!(!looks_like_code("let the caller decide"));
    assert_eq!(trailing_comment("let a = 1; // why", &['"']).as_deref(), Some("why"));
    assert_eq!(trailing_comment(r#"let url = "http://x";"#, &['"']), None);
    assert_eq!(trailing_comment("const u = 'a // b';", Language::Web.quotes()), None);

    let mut scanner = Scanner::default();
    let lines = ["/**", " * Why this is safe.", " */", "{/* note */}"];
    let texts: Vec<String> = lines.iter().filter_map(|l| scanner.comment_of(l, Language::Web)).map(|c| c.text).collect();
    assert_eq!(texts, ["", "Why this is safe.", "", "note"]);
}
