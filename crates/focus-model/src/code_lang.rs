/// The language a code block is highlighted as. `Plain` is no highlighting.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum CodeLang {
    Plain,
    Rust,
    Python,
    JavaScript,
    TypeScript,
    C,
    Cpp,
    CSharp,
    Go,
    Java,
    Json,
    Sql,
    Shell,
    Html,
    Css,
}

impl CodeLang {
    /// Every language with its stored key and display name, in declaration
    /// order. The key is what the store writes, so a key never changes.
    pub const ALL: [(CodeLang, &'static str, &'static str); 15] = [
        (CodeLang::Plain, "plain", "Plain"),
        (CodeLang::Rust, "rust", "Rust"),
        (CodeLang::Python, "python", "Python"),
        (CodeLang::JavaScript, "js", "JavaScript"),
        (CodeLang::TypeScript, "ts", "TypeScript"),
        (CodeLang::C, "c", "C"),
        (CodeLang::Cpp, "cpp", "C++"),
        (CodeLang::CSharp, "csharp", "C#"),
        (CodeLang::Go, "go", "Go"),
        (CodeLang::Java, "java", "Java"),
        (CodeLang::Json, "json", "JSON"),
        (CodeLang::Sql, "sql", "SQL"),
        (CodeLang::Shell, "shell", "Shell"),
        (CodeLang::Html, "html", "HTML"),
        (CodeLang::Css, "css", "CSS"),
    ];

    pub fn key(self) -> &'static str {
        CodeLang::ALL[self as usize].1
    }

    pub fn name(self) -> &'static str {
        CodeLang::ALL[self as usize].2
    }

    pub fn parse(key: &str) -> Option<CodeLang> {
        CodeLang::ALL
            .iter()
            .find(|(_, k, _)| *k == key)
            .map(|(lang, _, _)| *lang)
    }
}

// `key` and `name` index `ALL` by discriminant.
const _: () = {
    let mut i = 0;
    while i < CodeLang::ALL.len() {
        assert!(CodeLang::ALL[i].0 as usize == i);
        i += 1;
    }
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_parses_back_to_its_language() {
        for (lang, key, _) in CodeLang::ALL {
            assert_eq!(CodeLang::parse(key), Some(lang));
            assert_eq!(lang.key(), key);
        }
        assert_eq!(CodeLang::parse("Rust"), None);
        assert_eq!(CodeLang::parse(""), None);
    }

    #[test]
    fn names_are_what_the_picker_shows() {
        assert_eq!(CodeLang::Plain.name(), "Plain");
        assert_eq!(CodeLang::Cpp.name(), "C++");
        assert_eq!(CodeLang::CSharp.name(), "C#");
        assert_eq!(CodeLang::JavaScript.key(), "js");
    }
}
