//! Syntax colours for code blocks. A block's text is parsed with its
//! language's tree-sitter grammar, and each capture of the grammar's
//! highlight query maps by its dotted name to one of a few `Token` classes,
//! which the theme colours at paint time.
//!
//! Compiling a grammar's query takes 17 to 54 ms, so each grammar is built
//! once per run, on the background executor, the first time a block of its
//! language is shown, and never at startup. Until it is ready the block
//! paints in its plain colour.

use std::borrow::Cow;
use std::cell::RefCell;
use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use flumen_model::CodeLang;
use gpui::App;
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

/// What a run of code is, as far as its colour goes. Text in no class
/// keeps the code block's colour.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Token {
    Keyword,
    String,
    Comment,
    Number,
    Type,
    Function,
    Constant,
    /// `+`, `=`, `&&`, `->`, and the like.
    Operator,
    /// Brackets, commas, semicolons, and the like.
    Punctuation,
}

impl Token {
    pub const ALL: [Token; 9] = [
        Token::Keyword,
        Token::String,
        Token::Comment,
        Token::Number,
        Token::Type,
        Token::Function,
        Token::Constant,
        Token::Operator,
        Token::Punctuation,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Token::Keyword => "keyword",
            Token::String => "string",
            Token::Comment => "comment",
            Token::Number => "number",
            Token::Type => "type",
            Token::Function => "function",
            Token::Constant => "constant",
            Token::Operator => "operator",
            Token::Punctuation => "punctuation",
        }
    }
}

/// A run of bytes of one token. A block's spans are sorted and never
/// overlap.
#[derive(Clone, PartialEq, Debug)]
pub struct Span {
    pub bytes: Range<u32>,
    pub token: Token,
}

/// The capture names that get a colour, matched as
/// `HighlightConfiguration::configure` matches them: every dotted part of
/// a name here must be in the capture's name, and the name with the most
/// parts wins, so `string` takes `string.special.key`. Variables,
/// properties, and labels keep the block's colour.
const CAPTURES: [(&str, Token); 16] = [
    ("keyword", Token::Keyword),
    // SQL's CASE and WHEN, and its column modifiers.
    ("conditional", Token::Keyword),
    ("storageclass", Token::Keyword),
    // An element name in HTML and a type selector in CSS.
    ("tag", Token::Keyword),
    ("string", Token::String),
    ("comment", Token::Comment),
    ("number", Token::Number),
    ("float", Token::Number),
    ("type", Token::Type),
    ("constructor", Token::Type),
    ("attribute", Token::Type),
    ("function", Token::Function),
    ("constant", Token::Constant),
    ("boolean", Token::Constant),
    ("operator", Token::Operator),
    // `punctuation.bracket`, `punctuation.delimiter`, and the rest.
    ("punctuation", Token::Punctuation),
];

/// Where a language's grammar stands.
pub enum Grammar {
    /// Plain text, or a grammar that failed to build. The block keeps its
    /// colour.
    None,
    /// Being built. Every window draws again when it is ready.
    Building,
    Ready(&'static HighlightConfiguration),
}

const LANGS: usize = CodeLang::ALL.len();

/// The longest text that is highlighted. Parsing takes about 0.6 ms a KiB
/// on the UI thread, so this keeps one block near 8 ms.
pub const MAX_BYTES: usize = 12 * 1024;
static BUILT: [OnceLock<Option<HighlightConfiguration>>; LANGS] =
    [const { OnceLock::new() }; LANGS];
static ASKED: [AtomicBool; LANGS] = [const { AtomicBool::new(false) }; LANGS];

/// `lang`'s grammar if it is ready. The first ask starts building it on
/// the background executor and redraws every window once it is built.
pub fn grammar(lang: CodeLang, cx: &App) -> Grammar {
    if lang == CodeLang::Plain {
        return Grammar::None;
    }
    let ix = lang as usize;
    if let Some(built) = BUILT[ix].get() {
        return built.as_ref().map_or(Grammar::None, Grammar::Ready);
    }
    if !ASKED[ix].swap(true, Ordering::Relaxed) {
        let built = cx.background_executor().spawn(async move {
            BUILT[ix].get_or_init(|| build(lang));
        });
        cx.spawn(async move |cx| {
            built.await;
            cx.refresh();
        })
        .detach();
    }
    Grammar::Building
}

/// `lang`'s grammar, built on this thread if it isn't yet.
pub fn grammar_now(lang: CodeLang) -> Option<&'static HighlightConfiguration> {
    if lang == CodeLang::Plain {
        return None;
    }
    BUILT[lang as usize].get_or_init(|| build(lang)).as_ref()
}

/// Rust's operators: those of arithmetic, comparison, logic, and
/// assignment, ranges, `?`, and the arrows. `<` and `>` count only between
/// two values, not round a type's arguments.
const RUST_OPERATORS: &str = r#"
(binary_expression operator: _ @operator)
(compound_assignment_expr operator: _ @operator)
(assignment_expression "=" @operator)
(let_declaration "=" @operator)
(unary_expression ["-" "!"] @operator)
(range_expression [".." "..=" "..."] @operator)
(try_expression "?" @operator)
["=>" "->"] @operator
"#;

fn build(lang: CodeLang) -> Option<HighlightConfiguration> {
    // Where several patterns capture one node, tree-sitter-highlight takes
    // the last. TypeScript's query holds only what JavaScript's lacks, and
    // C++'s only what C's lacks, so each goes after the query it extends,
    // as the grammars' own tree-sitter.json files order them. A capture
    // with no colour still takes its node, so Go's catch-all for
    // identifiers, which follows its function patterns, and the editor
    // spell capture that follows SQL's comments are left out.
    let (language, query): (tree_sitter::Language, Cow<str>) = match lang {
        CodeLang::Plain => return None,
        // Rust's own query marks only `*`, `&`, and `'` as operators.
        CodeLang::Rust => (
            tree_sitter_rust::LANGUAGE.into(),
            format!("{}\n{RUST_OPERATORS}", tree_sitter_rust::HIGHLIGHTS_QUERY).into(),
        ),
        CodeLang::Python => (
            tree_sitter_python::LANGUAGE.into(),
            tree_sitter_python::HIGHLIGHTS_QUERY.into(),
        ),
        CodeLang::JavaScript => (
            tree_sitter_javascript::LANGUAGE.into(),
            tree_sitter_javascript::HIGHLIGHT_QUERY.into(),
        ),
        CodeLang::TypeScript => (
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            format!(
                "{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY
            )
            .into(),
        ),
        CodeLang::C => (
            tree_sitter_c::LANGUAGE.into(),
            tree_sitter_c::HIGHLIGHT_QUERY.into(),
        ),
        CodeLang::Cpp => (
            tree_sitter_cpp::LANGUAGE.into(),
            format!(
                "{}\n{}",
                tree_sitter_c::HIGHLIGHT_QUERY,
                tree_sitter_cpp::HIGHLIGHT_QUERY
            )
            .into(),
        ),
        CodeLang::CSharp => (
            tree_sitter_c_sharp::LANGUAGE.into(),
            tree_sitter_c_sharp::HIGHLIGHTS_QUERY.into(),
        ),
        CodeLang::Go => (
            tree_sitter_go::LANGUAGE.into(),
            tree_sitter_go::HIGHLIGHTS_QUERY
                .replace("(identifier) @variable", "")
                .into(),
        ),
        CodeLang::Java => (
            tree_sitter_java::LANGUAGE.into(),
            tree_sitter_java::HIGHLIGHTS_QUERY.into(),
        ),
        CodeLang::Json => (
            tree_sitter_json::LANGUAGE.into(),
            tree_sitter_json::HIGHLIGHTS_QUERY.into(),
        ),
        CodeLang::Sql => (
            tree_sitter_sequel::LANGUAGE.into(),
            tree_sitter_sequel::HIGHLIGHTS_QUERY
                .replace("@comment @spell", "@comment")
                .into(),
        ),
        CodeLang::Shell => (
            tree_sitter_bash::LANGUAGE.into(),
            tree_sitter_bash::HIGHLIGHT_QUERY.into(),
        ),
        CodeLang::Html => (
            tree_sitter_html::LANGUAGE.into(),
            tree_sitter_html::HIGHLIGHTS_QUERY.into(),
        ),
        CodeLang::Css => (
            tree_sitter_css::LANGUAGE.into(),
            tree_sitter_css::HIGHLIGHTS_QUERY.into(),
        ),
    };
    match HighlightConfiguration::new(language, lang.key(), &query, "", "") {
        Ok(mut config) => {
            config.configure(&CAPTURES.map(|(name, _)| name));
            Some(config)
        }
        Err(error) => {
            eprintln!(
                "flumen: the {} grammar failed to build: {error}",
                lang.name()
            );
            None
        }
    }
}

thread_local! {
    static HIGHLIGHTER: RefCell<Highlighter> = RefCell::new(Highlighter::new());
}

/// The spans of `text` in `grammar`, with neighbours of one token joined.
/// Text the parser gives up on has none, and so does text over
/// `MAX_BYTES`. Injected languages, such as HTML's `<script>`, are not
/// highlighted.
pub fn spans(grammar: &HighlightConfiguration, text: &str) -> Vec<Span> {
    if text.len() > MAX_BYTES {
        return vec![];
    }
    HIGHLIGHTER.with_borrow_mut(|highlighter| {
        let Ok(events) = highlighter.highlight(grammar, text.as_bytes(), None, None, |_| None)
        else {
            return vec![];
        };
        let mut spans: Vec<Span> = vec![];
        let mut open: Vec<Token> = vec![];
        for event in events {
            match event {
                Ok(HighlightEvent::HighlightStart(capture)) => open.push(CAPTURES[capture.0].1),
                Ok(HighlightEvent::HighlightEnd) => {
                    open.pop();
                }
                Ok(HighlightEvent::Source { start, end }) => {
                    let Some(&token) = open.last() else {
                        continue;
                    };
                    let bytes = start as u32..end as u32;
                    match spans.last_mut() {
                        Some(last) if last.token == token && last.bytes.end == bytes.start => {
                            last.bytes.end = bytes.end
                        }
                        _ => spans.push(Span { bytes, token }),
                    }
                }
                Err(_) => return vec![],
            }
        }
        spans
    })
}

/// How many bytes each token covers, in `Token::ALL` order, leaving out
/// tokens that cover none.
pub fn coverage(spans: &[Span]) -> Vec<(Token, u32)> {
    Token::ALL
        .iter()
        .map(|&token| {
            let bytes = spans
                .iter()
                .filter(|span| span.token == token)
                .map(|span| span.bytes.end - span.bytes.start)
                .sum();
            (token, bytes)
        })
        .filter(|(_, bytes)| *bytes > 0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes of `text` each token covers, joined, such as
    /// `keyword=fn|let`.
    fn tokens(lang: CodeLang, text: &str) -> Vec<(Token, String)> {
        let grammar = grammar_now(lang).expect("the grammar builds");
        spans(grammar, text)
            .into_iter()
            .map(|span| {
                let bytes = span.bytes.start as usize..span.bytes.end as usize;
                (span.token, text[bytes].to_owned())
            })
            .collect()
    }

    fn has(found: &[(Token, String)], token: Token, text: &str) -> bool {
        found.iter().any(|(t, s)| *t == token && s == text)
    }

    #[test]
    fn a_text_over_the_cap_has_no_spans() {
        let grammar = grammar_now(CodeLang::Rust).expect("the grammar builds");
        let line = "let s = \"x\";\n";
        let at_cap = line.repeat(MAX_BYTES / line.len());
        assert!(
            !spans(grammar, &at_cap).is_empty(),
            "up to the cap it colours"
        );
        let over = line.repeat(MAX_BYTES / line.len() + 1);
        assert!(over.len() > MAX_BYTES);
        assert!(
            spans(grammar, &over).is_empty(),
            "past the cap it paints plain"
        );
    }

    #[test]
    fn rust_marks_its_operators_but_not_a_types_brackets() {
        let found = tokens(
            CodeLang::Rust,
            "fn f(v: Vec<u8>) -> Option<u8> {\n    let n = v.len() + 1 - 2;\n    if n >= 3 && !v.is_empty() { n += 1; }\n    for i in 0..n {}\n    v.first().copied()?;\n}",
        );
        for op in ["=", "+", "-", ">=", "&&", "!", "+=", "..", "?", "->"] {
            assert!(has(&found, Token::Operator, op), "{op}: {found:?}");
        }
        assert!(
            !has(&found, Token::Operator, "<"),
            "a type's brackets aren't operators: {found:?}"
        );
    }

    #[test]
    fn plain_has_no_grammar() {
        assert!(grammar_now(CodeLang::Plain).is_none());
    }

    #[test]
    fn rust_colours_keywords_strings_comments_and_calls() {
        let found = tokens(
            CodeLang::Rust,
            "// Greets.\nfn main() {\n    let name = \"Ada\";\n    greet(&name, 42);\n}",
        );
        assert!(has(&found, Token::Comment, "// Greets."), "{found:?}");
        assert!(has(&found, Token::Keyword, "fn"), "{found:?}");
        assert!(has(&found, Token::Keyword, "let"), "{found:?}");
        assert!(has(&found, Token::String, "\"Ada\""), "{found:?}");
        assert!(has(&found, Token::Function, "greet"), "{found:?}");
        assert!(has(&found, Token::Punctuation, "{"), "{found:?}");
        assert!(has(&found, Token::Operator, "&"), "{found:?}");
        assert!(
            !found.iter().any(|(_, s)| s == "name"),
            "variables keep the block's colour: {found:?}"
        );
    }

    #[test]
    fn typescript_adds_its_own_query_to_javascripts() {
        let found = tokens(
            CodeLang::TypeScript,
            "interface P { x: number }\nconst p: P = { x: 1 };",
        );
        assert!(
            has(&found, Token::Keyword, "interface"),
            "TypeScript's own query: {found:?}"
        );
        assert!(
            has(&found, Token::Keyword, "const"),
            "JavaScript's query: {found:?}"
        );
        assert!(has(&found, Token::Type, "number"), "{found:?}");
        assert!(has(&found, Token::Number, "1"), "{found:?}");
    }

    #[test]
    fn cpp_adds_its_own_query_to_cs() {
        let found = tokens(
            CodeLang::Cpp,
            "// A thing.\nclass Thing { int size() { return 3; } };",
        );
        assert!(
            has(&found, Token::Keyword, "class"),
            "C++'s own query: {found:?}"
        );
        assert!(
            has(&found, Token::Comment, "// A thing."),
            "C's query, since C++'s has no comments: {found:?}"
        );
        assert!(has(&found, Token::Keyword, "return"), "{found:?}");
        assert!(
            has(&found, Token::Function, "size"),
            "C++'s method name, over C's catch-all for identifiers: {found:?}"
        );
    }

    #[test]
    fn go_names_its_functions_and_sql_its_comments() {
        let go = tokens(
            CodeLang::Go,
            "func Sum(xs []int) int {\n\treturn len(xs) + f(1)\n}",
        );
        assert!(has(&go, Token::Function, "Sum"), "{go:?}");
        assert!(has(&go, Token::Function, "f"), "{go:?}");
        assert!(!go.iter().any(|(_, s)| s == "xs"), "{go:?}");
        let sql = tokens(CodeLang::Sql, "-- Recent.\nSELECT a FROM t;");
        assert!(has(&sql, Token::Comment, "-- Recent."), "{sql:?}");
    }

    #[test]
    fn a_dotted_capture_takes_its_first_parts_colour() {
        let found = tokens(
            CodeLang::Json,
            "{\"name\": \"flumen\", \"n\": 10, \"ok\": true}",
        );
        assert!(
            has(&found, Token::String, "\"name\""),
            "a key is string.special.key: {found:?}"
        );
        assert!(has(&found, Token::String, "\"flumen\""), "{found:?}");
        assert!(has(&found, Token::Number, "10"), "{found:?}");
        assert!(
            has(&found, Token::Constant, "true"),
            "constant.builtin: {found:?}"
        );
    }

    #[test]
    fn every_language_colours_its_keywords_or_tags_and_strings() {
        let samples: [(CodeLang, &str); 13] = [
            (CodeLang::Python, "def f(x):\n    return \"x\""),
            (CodeLang::JavaScript, "const s = \"x\";"),
            (CodeLang::C, "int main(void) { return \"x\"[0]; }"),
            (CodeLang::CSharp, "class A { string s = \"x\"; }"),
            (CodeLang::Go, "package main\nimport \"fmt\""),
            (CodeLang::Java, "class A { String s = \"x\"; }"),
            (CodeLang::Sql, "SELECT name FROM t WHERE name = 'x';"),
            (CodeLang::Shell, "if true; then echo \"x\"; fi"),
            (CodeLang::Html, "<p class=\"x\">hi</p>"),
            (CodeLang::Css, "p { font-family: \"x\"; }"),
            (CodeLang::Rust, "let s = \"x\";"),
            (CodeLang::TypeScript, "let s: string = \"x\";"),
            (CodeLang::Cpp, "const char* s = \"x\";"),
        ];
        for (lang, text) in samples {
            let grammar = grammar_now(lang).expect("the grammar builds");
            let covered: Vec<Token> = coverage(&spans(grammar, text))
                .into_iter()
                .map(|(token, _)| token)
                .collect();
            assert!(
                covered.contains(&Token::Keyword) && covered.contains(&Token::String),
                "{}: {covered:?}",
                lang.name()
            );
        }
    }

    #[test]
    fn spans_are_sorted_disjoint_and_on_character_boundaries() {
        let text = "// é ü\nfn f() -> &'static str { \"ünïcode\" }\n/* never closed";
        let grammar = grammar_now(CodeLang::Rust).unwrap();
        let spans = spans(grammar, text);
        assert!(!spans.is_empty());
        for pair in spans.windows(2) {
            assert!(pair[0].bytes.end <= pair[1].bytes.start, "{spans:?}");
        }
        for span in &spans {
            assert!(span.bytes.start < span.bytes.end, "{span:?}");
            assert!(span.bytes.end as usize <= text.len(), "{span:?}");
            assert!(text.is_char_boundary(span.bytes.start as usize));
            assert!(text.is_char_boundary(span.bytes.end as usize));
        }
    }

    #[test]
    fn coverage_counts_bytes_per_token_in_a_fixed_order() {
        let span = |bytes: Range<u32>, token| Span { bytes, token };
        assert_eq!(
            coverage(&[
                span(0..2, Token::Keyword),
                span(3..9, Token::String),
                span(10..12, Token::Keyword),
            ]),
            vec![(Token::Keyword, 4), (Token::String, 6)]
        );
        assert_eq!(coverage(&[]), vec![]);
    }
}
