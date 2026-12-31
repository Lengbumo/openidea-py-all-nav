//! Python `__all__` navigation for OpenIDEA.
//!
//! Python exports are usually listed as string literals:
//!
//! ```python
//! __all__ = ["Service", "create_service"]
//! ```
//!
//! The Python language server does not treat those strings as symbol
//! references. This plugin supplies a `definition` provider for them: parse the
//! module's literal `__all__`, resolve the name through the project index (or a
//! local declaration / import) and return a normal editor `Location`.

use openidea_plugin::providers::{Document, Providers};
use openidea_plugin::{Error, Invocation, Location, Plugin, Position, Range, host, register_plugin};

#[derive(Default)]
pub struct PythonAllNavigation;

impl Plugin for PythonAllNavigation {
    fn run_command(&mut self, _id: &str, _ctx: &Invocation, _arg: Option<&str>) -> Result<Option<String>, Error> {
        Ok(None)
    }
}

impl Providers for PythonAllNavigation {
    fn definition(&mut self, doc: &Document, at: Position) -> Vec<Location> {
        definition_for(doc, at)
    }
}

register_plugin!(PythonAllNavigation, providers);

const MAX_SYMBOLS: u32 = 100;
const MAX_RESULTS: usize = 20;

#[derive(Clone, Debug)]
struct Literal {
    /// Byte offsets of the whole string token (quote to quote).
    start: usize,
    end: usize,
    value: String,
}

#[derive(Clone, Debug)]
struct ImportBinding {
    /// The name in the imported module (the name before an optional `as`).
    original: String,
    /// Module path without leading dots.
    module: String,
    /// Number of leading dots for a relative import.
    level: u32,
    /// Byte range of the identifier that is bound in this module.
    start: usize,
    end: usize,
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if is_ident_start(c) => chars.all(is_ident_continue),
        _ => false,
    }
}

fn range_of(text: &str, start: usize, end: usize) -> Range {
    Range::new(openidea_plugin::text::position(text, start), openidea_plugin::text::position(text, end))
}

/// Read a Python string literal starting at its opening quote.
/// Returns (end after the closing quote, content start, content end).
fn string_token(text: &str, start: usize) -> (usize, usize, usize) {
    let bytes = text.as_bytes();
    let quote = bytes[start];
    let triple = start + 2 < bytes.len() && bytes[start + 1] == quote && bytes[start + 2] == quote;
    let qlen = if triple { 3 } else { 1 };
    let mut i = start + qlen;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if !triple && bytes[i] == b'\n' {
            return (i, start + qlen, i);
        }
        if bytes[i] == quote {
            if !triple {
                return (i + 1, start + qlen, i);
            }
            if i + 2 < bytes.len() && bytes[i + 1] == quote && bytes[i + 2] == quote {
                return (i + 3, start + qlen, i);
            }
        }
        i += 1;
    }
    (bytes.len(), start + qlen, bytes.len())
}

fn skip_trivia(text: &str, mut i: usize) -> usize {
    let bytes = text.as_bytes();
    loop {
        while i < bytes.len() && (bytes[i] as char).is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        return i;
    }
}

/// Find the literal on the right-hand side of a module-level `__all__`
/// assignment. `from` is the byte just after the `__all__` name.
fn all_rhs_start(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = from;
    let mut annotation = false;
    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' | b'\r' => i += 1,
            b'\n' => {
                if !annotation {
                    return None;
                }
                i += 1;
            }
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b':' if !annotation => {
                annotation = true;
                i += 1;
            }
            b'+' if i + 1 < bytes.len() && bytes[i + 1] == b'=' => return Some(skip_trivia(text, i + 2)),
            b'=' if !(i + 1 < bytes.len() && bytes[i + 1] == b'=') => {
                return Some(skip_trivia(text, i + 1));
            }
            _ => {
                if !annotation {
                    return None;
                }
                i += 1;
            }
        }
    }
    None
}

/// Scan one bracketed collection and collect its string literals.
/// Returns the byte after the closing bracket, or None when unterminated.
fn scan_collection(text: &str, open: usize, out: &mut Vec<Literal>) -> Option<usize> {
    let bytes = text.as_bytes();
    if open >= bytes.len() || !matches!(bytes[open], b'[' | b'(' | b'{') {
        return None;
    }
    let mut depth = 0i32;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'\'' | b'"' => {
                let start = i;
                let (end, content_start, content_end) = string_token(text, i);
                if depth > 0 && end > start {
                    out.push(Literal {
                        start,
                        end,
                        value: text[content_start..content_end].to_string(),
                    });
                }
                i = end.max(i + 1);
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                i += 1;
            }
            b')' | b']' | b'}' => {
                depth -= 1;
                i += 1;
                if depth <= 0 {
                    return Some(i);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// All string literals in module-level literal `__all__` assignments.
fn all_literals(text: &str) -> Vec<Literal> {
    let mut out = Vec::new();
    let mut line_start = 0usize;
    while line_start < text.len() {
        let line_end = text[line_start..].find('\n').map_or(text.len(), |i| line_start + i);
        let line = &text[line_start..line_end];
        if let Some(after) = line.strip_prefix("__all__") {
            let boundary = after.chars().next().is_some_and(|c| c.is_whitespace() || c == ':' || c == '+' || c == '=');
            if boundary {
                if let Some(rhs) = all_rhs_start(text, line_start + "__all__".len()) {
                    scan_collection(text, rhs, &mut out);
                }
            }
        }
        if line_end >= text.len() {
            break;
        }
        line_start = line_end + 1;
    }
    out
}

/// The name written inside the `__all__` string under the cursor, if any.
fn all_name_at(text: &str, at: Position) -> Option<String> {
    let offset = openidea_plugin::text::offset(text, at)?;
    let literals = all_literals(text);
    for literal in literals {
        if literal.start <= offset && offset < literal.end && is_identifier(&literal.value) {
            return Some(literal.value);
        }
    }
    None
}

fn end_of_identifier(s: &str) -> usize {
    s.char_indices().find_map(|(i, c)| (!is_ident_continue(c)).then_some(i)).unwrap_or(s.len())
}

/// Find a definition assigned at module top level in the same document.
fn local_definition(text: &str, name: &str) -> Option<Range> {
    let mut offset = 0usize;
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let first = line.chars().next();
        if first.is_some_and(|c| !c.is_whitespace()) {
            let rest = line.strip_prefix("async ").unwrap_or(line);
            for keyword in ["def ", "class "] {
                if let Some(after) = rest.strip_prefix(keyword) {
                    let n = end_of_identifier(after);
                    if n > 0 && &after[..n] == name {
                        let start = offset + (line.len() - after.len());
                        return Some(range_of(text, start, start + n));
                    }
                }
            }
            if first.is_some_and(is_ident_start) {
                let n = end_of_identifier(line);
                if n > 0 && &line[..n] == name {
                    let after = line[n..].trim_start();
                    if after.starts_with(':') || (after.starts_with('=') && !after.starts_with("==")) {
                        return Some(range_of(text, offset, offset + n));
                    }
                }
            }
        }
        offset += line.len() + 1;
    }
    None
}

fn find_import_keyword(stmt: &str) -> Option<usize> {
    let mut from = 0usize;
    while let Some(i) = stmt[from..].find("import") {
        let at = from + i;
        let before = stmt[..at].chars().next_back();
        let after = stmt[at + "import".len()..].chars().next();
        if before.is_some_and(|c| c.is_whitespace()) && after.is_some_and(|c| c.is_whitespace() || c == '(') {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

/// Byte index of the newline ending the statement starting at `start`.
fn statement_end(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start;
    let mut depth = 0i32;
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'\'' | b'"' => {
                let (end, _, _) = string_token(text, i);
                i = end.max(i + 1);
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                i += 1;
            }
            b')' | b']' | b'}' => {
                depth -= 1;
                i += 1;
            }
            b'\n' if depth <= 0 => return i,
            b'\\' => i = (i + 2).min(bytes.len()),
            _ => i += 1,
        }
    }
    bytes.len()
}

type Token<'a> = (&'a str, usize, usize);

/// Identifier tokens in a name list, ignoring whitespace, commas and parens.
fn name_tokens(text: &str, start: usize, end: usize) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut i = start;
    while i < end {
        let c = text[i..end].chars().next().unwrap();
        if c.is_whitespace() || c == ',' || c == '(' || c == ')' {
            i += c.len_utf8();
            continue;
        }
        if is_ident_start(c) {
            let s = i;
            i += c.len_utf8();
            while i < end {
                let ch = text[i..end].chars().next().unwrap();
                if is_ident_continue(ch) {
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push((&text[s..i], s, i));
        } else {
            i += c.len_utf8();
        }
    }
    tokens
}

fn parse_import_binding(text: &str, start: usize, end: usize, target: &str) -> Option<ImportBinding> {
    let stmt = &text[start..end];
    if let Some(rest) = stmt.strip_prefix("import ") {
        let body_start = start + "import ".len();
        let mut seg_start = 0usize;
        for segment in rest.split(',') {
            let trimmed = segment.trim();
            if !trimmed.is_empty() {
                let mut parts = trimmed.split_whitespace();
                let original = parts.next()?;
                let alias = if parts.next() == Some("as") { parts.next() } else { None };
                let (binding, rel_start) = match alias {
                    Some(alias) => (alias, trimmed.rfind(alias).unwrap_or(0)),
                    None => (original.split('.').next().unwrap(), 0),
                };
                if binding == target {
                    let lead = segment.len() - segment.trim_start().len();
                    let s = body_start + seg_start + lead + rel_start;
                    return Some(ImportBinding {
                        original: original.to_string(),
                        module: original.to_string(),
                        level: 0,
                        start: s,
                        end: s + binding.len(),
                    });
                }
            }
            seg_start += segment.len() + 1;
        }
        return None;
    }
    if !stmt.starts_with("from ") {
        return None;
    }
    let import_at = find_import_keyword(stmt)?;
    let head = stmt["from ".len()..import_at].trim();
    let level = head.chars().take_while(|c| *c == '.').count() as u32;
    let module: String = head[level as usize..].chars().filter(|c| !c.is_whitespace()).collect();
    let names_start = start + import_at + "import".len();
    let tokens = name_tokens(text, names_start, end);
    let mut i = 0usize;
    while i < tokens.len() {
        let (original, original_start, original_end) = tokens[i];
        if original == "as" {
            i += 1;
            continue;
        }
        let (binding, start_byte, end_byte) = if i + 2 < tokens.len() && tokens[i + 1].0 == "as" {
            (tokens[i + 2].0, tokens[i + 2].1, tokens[i + 2].2)
        } else {
            (original, original_start, original_end)
        };
        if binding == target {
            return Some(ImportBinding {
                original: original.to_string(),
                module,
                level,
                start: start_byte,
                end: end_byte,
            });
        }
        i += if i + 2 < tokens.len() && tokens[i + 1].0 == "as" { 3 } else { 1 };
    }
    None
}

/// The import binding for `target` in this document, if it is imported by name.
fn import_binding(text: &str, target: &str) -> Option<ImportBinding> {
    let mut pos = 0usize;
    while pos < text.len() {
        let line_end = text[pos..].find('\n').map_or(text.len(), |i| pos + i);
        let line = &text[pos..line_end];
        let trimmed = line.trim_start();
        let start = pos + (line.len() - trimmed.len());
        if trimmed.starts_with("from ") || trimmed.starts_with("import ") {
            let end = statement_end(text, start);
            if let Some(binding) = parse_import_binding(text, start, end, target) {
                return Some(binding);
            }
            if end >= text.len() {
                break;
            }
            pos = end + 1;
            continue;
        }
        if line_end >= text.len() {
            break;
        }
        pos = line_end + 1;
    }
    None
}

fn normalized(path: &str) -> String {
    path.replace('\\', "/")
}

fn parent_dir(path: &str) -> Option<&str> {
    let p = path.trim_end_matches('/');
    p.rfind('/').map(|i| &p[..i])
}

fn path_matches(candidate: &str, binding: &ImportBinding, doc_path: &str) -> bool {
    let candidate = normalized(candidate);
    let doc = normalized(doc_path);
    if binding.level == 0 {
        let rel = binding.module.replace('.', "/");
        if rel.is_empty() {
            return false;
        }
        return candidate.ends_with(&format!("/{rel}.py")) || candidate.ends_with(&format!("/{rel}/__init__.py"));
    }
    let Some(mut base) = parent_dir(&doc) else {
        return false;
    };
    for _ in 1..binding.level {
        match parent_dir(base) {
            Some(parent) => base = parent,
            None => return false,
        }
    }
    if binding.module.is_empty() {
        let original = normalized(&binding.original);
        return candidate == format!("{base}/__init__.py")
            || candidate == format!("{base}/{original}.py")
            || candidate == format!("{base}/{original}/__init__.py");
    }
    let rel = binding.module.replace('.', "/");
    candidate == format!("{base}/{rel}.py") || candidate == format!("{base}/{rel}/__init__.py")
}

fn definition_for(doc: &Document, at: Position) -> Vec<Location> {
    let Some(name) = all_name_at(&doc.text, at) else {
        return Vec::new();
    };

    // A top-level `def`, `class` or assignment in this document wins: it is the
    // actual module binding, and using the buffer also works before the index
    // catches up with an unsaved edit.
    if let Some(range) = local_definition(&doc.text, &name) {
        return vec![Location { path: doc.path.clone(), range }];
    }

    let binding = import_binding(&doc.text, &name);
    let mut exact = host::project_of(&doc.path)
        .and_then(|project| project.symbols(&name, MAX_SYMBOLS).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|symbol| symbol.name == name)
        .collect::<Vec<_>>();

    let same_file = |symbols: &[&openidea_plugin::SymbolInfo]| -> Vec<Location> {
        symbols
            .iter()
            .filter(|symbol| normalized(&symbol.location.path) == normalized(&doc.path))
            .map(|symbol| symbol.location.clone())
            .take(MAX_RESULTS)
            .collect()
    };

    if let Some(binding) = &binding {
        let matches = exact
            .iter()
            .filter(|symbol| path_matches(&symbol.location.path, binding, &doc.path))
            .map(|symbol| symbol.location.clone())
            .take(MAX_RESULTS)
            .collect::<Vec<_>>();
        if !matches.is_empty() {
            return matches;
        }
        let refs = exact.iter().collect::<Vec<_>>();
        let local = same_file(&refs);
        if !local.is_empty() {
            return local;
        }
        // Resolving through the index failed (perhaps it is a re-export or not
        // indexed yet). Going to the import binding is still useful: the next
        // definition request there is answered by the normal Python server.
        let _ = exact.drain(..);
        return vec![Location { path: doc.path.clone(), range: range_of(&doc.text, binding.start, binding.end) }];
    }

    let refs = exact.iter().collect::<Vec<_>>();
    let local = same_file(&refs);
    if !local.is_empty() {
        return local;
    }
    exact.truncate(MAX_RESULTS);
    exact.into_iter().map(|symbol| symbol.location).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::SymbolInfo;
    use openidea_plugin::mock::MockHost;

    fn at(text: &str, needle: &str) -> Position {
        let offset = text.find(needle).unwrap() + 1;
        openidea_plugin::text::position(text, offset)
    }

    #[test]
    fn reads_literals_from_multiline_all() {
        let text = "from pkg import Service\n\n__all__ = [\n    \"Service\",\n    \"create_service\",\n]\n";
        let literals = all_literals(text);
        assert_eq!(literals.len(), 2);
        assert_eq!(literals[0].value, "Service");
        assert_eq!(literals[1].value, "create_service");
        assert_eq!(all_name_at(text, at(text, "Service\"")).as_deref(), Some("Service"));
        assert_eq!(all_name_at(text, at(text, "create_service")).as_deref(), Some("create_service"));
        assert!(all_name_at(text, at(text, "pkg import")).is_none());
    }

    #[test]
    fn reads_tuple_annotation_and_augmentation() {
        let text = "__all__: tuple[str, ...] = (\"A\", \"B\")\n__all__ += [\"C\"]\n";
        let literals = all_literals(text);
        assert_eq!(literals.iter().map(|l| l.value.as_str()).collect::<Vec<_>>(), vec!["A", "B", "C"]);
    }

    #[test]
    fn ignores_comments_and_unrelated_strings() {
        let text = "__all__ = [\n    # \"hidden\",\n    \"visible\",\n]\nmessage = \"not_exported\"\n";
        let literals = all_literals(text);
        assert_eq!(literals.len(), 1);
        assert_eq!(literals[0].value, "visible");
    }

    #[test]
    fn does_not_treat_indented_all_as_module_all() {
        let text = "def f():\n    __all__ = [\"inside\"]\n";
        assert!(all_literals(text).is_empty());
    }

    #[test]
    fn finds_local_def_class_and_assignment() {
        let text = "def helper():\n    pass\n\nclass Service:\n    pass\n\nVALUE = 1\n";
        assert_eq!(text[..0].len(), 0);
        let r = local_definition(text, "helper").unwrap();
        assert_eq!((r.start.line, r.start.character), (0, 4));
        let r = local_definition(text, "Service").unwrap();
        assert_eq!((r.start.line, r.start.character), (3, 6));
        let r = local_definition(text, "VALUE").unwrap();
        assert_eq!((r.start.line, r.start.character), (6, 0));
        assert!(local_definition(text, "missing").is_none());
    }

    #[test]
    fn parses_multiline_from_import_aliases() {
        let text = "from pkg._impl import (\n    Service,\n    create_service as make_service,\n)\n";
        let b = import_binding(text, "Service").unwrap();
        assert_eq!(b.module, "pkg._impl");
        assert_eq!(b.original, "Service");
        assert_eq!(b.level, 0);
        assert_eq!(&text[b.start..b.end], "Service");
        let b = import_binding(text, "make_service").unwrap();
        assert_eq!(b.original, "create_service");
        assert_eq!(&text[b.start..b.end], "make_service");
        assert!(import_binding(text, "other").is_none());
    }

    #[test]
    fn parses_relative_and_plain_imports() {
        let text = "from ._impl import Service\nfrom ..util import helper as h\nimport os.path as path\n";
        assert_eq!(import_binding(text, "Service").unwrap().level, 1);
        assert_eq!(import_binding(text, "h").unwrap().module, "util");
        assert_eq!(import_binding(text, "h").unwrap().level, 2);
        let b = import_binding(text, "path").unwrap();
        assert_eq!(&text[b.start..b.end], "path");
        assert!(import_binding(text, "os").is_none());
    }

    fn symbol(path: &str, line: u32, col: u32, name: &str) -> SymbolInfo {
        SymbolInfo {
            name: name.to_string(),
            kind: "class".to_string(),
            container: None,
            location: Location {
                path: path.to_string(),
                range: Range::new(Position::new(line, col), Position::new(line, col + name.len() as u32)),
            },
        }
    }

    #[test]
    fn definition_uses_project_symbol_and_import_path() {
        let host = MockHost::install();
        let doc_path = "/project/src/pkg/__init__.py";
        let text = "from pkg._impl import Service\n\n__all__ = [\n    \"Service\",\n]\n";
        let target = "/project/src/pkg/_impl.py";
        host.set_symbols("/project", vec![symbol(target, 4, 6, "Service")]);
        let doc = Document {
            path: doc_path.to_string(),
            language: "python".to_string(),
            version: 1,
            text: text.to_string(),
        };
        let mut plugin = PythonAllNavigation::default();
        let result = plugin.definition(&doc, at(text, "Service\""));
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].path, target);
        assert_eq!(result[0].range.start.line, 4);
    }

    #[test]
    fn definition_falls_back_to_import_binding() {
        let _host = MockHost::install();
        let doc_path = "/project/src/pkg/__init__.py";
        let text = "from pkg._impl import Service\n\n__all__ = [\"Service\"]\n";
        let doc = Document {
            path: doc_path.to_string(),
            language: "python".to_string(),
            version: 1,
            text: text.to_string(),
        };
        let result = PythonAllNavigation::default().definition(&doc, at(text, "Service\""));
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].path, doc_path);
        assert_eq!((result[0].range.start.line, result[0].range.start.character), (0, 22));
    }

    #[test]
    fn local_definition_wins_without_project_index() {
        let _host = MockHost::install();
        let doc_path = "/project/src/pkg/mod.py";
        let text = "def Service():\n    pass\n\n__all__ = [\"Service\"]\n";
        let doc = Document {
            path: doc_path.to_string(),
            language: "python".to_string(),
            version: 1,
            text: text.to_string(),
        };
        let result = PythonAllNavigation::default().definition(&doc, at(text, "Service\""));
        assert_eq!(result.len(), 1);
        assert_eq!((result[0].range.start.line, result[0].range.start.character), (0, 4));
    }

    #[test]
    fn outside_all_returns_nothing() {
        let _host = MockHost::install();
        let doc_path = "/project/src/pkg/mod.py";
        let text = "message = \"hello\"\n__all__ = [\"Service\"]\n";
        let doc = Document {
            path: doc_path.to_string(),
            language: "python".to_string(),
            version: 1,
            text: text.to_string(),
        };
        let result = PythonAllNavigation::default().definition(&doc, at(text, "hello"));
        assert!(result.is_empty());
    }
}
