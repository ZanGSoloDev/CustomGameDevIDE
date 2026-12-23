//! Small hand-written tokenizer. Used for colours, and so completion and rename
//! can tell code from strings and comments.
use std::ops::Range;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Lang {
    Gd,
    Cs,
    Cpp,
    Other,
}

impl Lang {
    pub fn of(p: &Path) -> Lang {
        match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
            "gd" => Lang::Gd,
            "cs" => Lang::Cs,
            "cpp" | "cc" | "cxx" | "c" | "h" | "hpp" | "inl" => Lang::Cpp,
            _ => Lang::Other,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Lang::Gd => "GDScript",
            Lang::Cs => "C#",
            Lang::Cpp => "C++",
            Lang::Other => "Text",
        }
    }
    pub fn keywords(self) -> &'static [&'static str] {
        match self {
            Lang::Gd => &["and", "as", "assert", "await", "break", "class", "class_name", "const", "continue", "elif", "else", "enum", "extends", "false", "for", "func", "if", "in", "is", "match", "not", "null", "or", "pass", "preload", "return", "self", "signal", "static", "super", "true", "var", "void", "when", "while"],
            Lang::Cs => &["abstract", "as", "async", "await", "base", "bool", "break", "case", "catch", "class", "const", "continue", "default", "delegate", "do", "double", "else", "enum", "event", "false", "finally", "float", "for", "foreach", "get", "if", "in", "int", "interface", "internal", "is", "long", "namespace", "new", "null", "object", "out", "override", "partial", "private", "protected", "public", "readonly", "ref", "return", "sealed", "set", "static", "string", "struct", "switch", "this", "throw", "true", "try", "using", "var", "virtual", "void", "while"],
            Lang::Cpp => &["auto", "bool", "break", "case", "class", "const", "constexpr", "continue", "default", "delete", "do", "double", "else", "enum", "explicit", "false", "float", "for", "if", "inline", "int", "namespace", "new", "nullptr", "operator", "override", "private", "protected", "public", "return", "sizeof", "static", "struct", "switch", "template", "this", "true", "typedef", "typename", "using", "virtual", "void", "while"],
            Lang::Other => &[],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tok {
    Keyword,
    Ident,
    Func,
    Type,
    Str,
    Num,
    Comment,
    Anno,
    NodePath,
    Punct,
}

pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub fn lex(text: &str, lang: Lang) -> Vec<(Range<usize>, Tok)> {
    let b = text.as_bytes();
    let mut out: Vec<(Range<usize>, Tok)> = vec![];
    let mut i = 0;
    let until_eol = |i: usize| text[i..].find('\n').map_or(text.len(), |n| i + n);
    while i < b.len() {
        let c = text[i..].chars().next().unwrap();
        let start = i;
        let rest = &text[i..];
        if c.is_whitespace() {
            i += c.len_utf8();
            continue;
        }
        let tok = if (lang == Lang::Gd && c == '#') || (lang == Lang::Other && c == ';') || (matches!(lang, Lang::Cs | Lang::Cpp) && rest.starts_with("//")) {
            i = until_eol(i);
            Tok::Comment
        } else if matches!(lang, Lang::Cs | Lang::Cpp) && rest.starts_with("/*") {
            i = rest[2..].find("*/").map_or(text.len(), |n| i + n + 4);
            Tok::Comment
        } else if lang == Lang::Cpp && c == '#' {
            i += 1 + rest[1..].bytes().take_while(|b| b.is_ascii_alphabetic()).count();
            Tok::Anno
        } else if lang == Lang::Gd && (rest.starts_with("\"\"\"") || rest.starts_with("'''")) {
            i = rest[3..].find(&rest[..3]).map_or(text.len(), |n| i + n + 6);
            Tok::Str
        } else if c == '"' || (c == '\'' && lang != Lang::Other) {
            i += 1;
            while i < b.len() && b[i] != c as u8 && (b[i] != b'\n' || lang == Lang::Other) {
                i += if b[i] == b'\\' && i + 1 < b.len() { 2 } else { 1 };
            }
            i = (i + usize::from(i < b.len() && b[i] == c as u8)).min(b.len());
            while !text.is_char_boundary(i) {
                i += 1;
            }
            Tok::Str
        } else if lang == Lang::Gd && c == '$' {
            i += 1 + rest[1..].chars().take_while(|c| is_word(*c) || "/.".contains(*c)).map(char::len_utf8).sum::<usize>();
            // `$Sprite.position`: the path stops at a dot that starts a member.
            let path = &text[start + 1..i];
            let climbs = path.bytes().take_while(|b| b"./".contains(b)).count();
            if let Some(dot) = path[climbs..].find('.') {
                i = start + 1 + climbs + dot;
            }
            Tok::NodePath
        } else if lang == Lang::Gd && c == '@' {
            i += 1 + rest[1..].chars().take_while(|c| is_word(*c)).map(char::len_utf8).sum::<usize>();
            Tok::Anno
        } else if c.is_ascii_digit() {
            i += rest.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'.' || *b == b'_').count();
            Tok::Num
        } else if is_word(c) {
            i += rest.chars().take_while(|c| is_word(*c)).map(char::len_utf8).sum::<usize>();
            let w = &text[start..i];
            if lang.keywords().binary_search(&w).is_ok() {
                Tok::Keyword
            } else if w.starts_with(char::is_uppercase) && lang != Lang::Other && w.chars().any(char::is_lowercase) && !(lang == Lang::Cs && b.get(i) == Some(&b'(')) {
                Tok::Type
            } else if b.get(i) == Some(&b'(') {
                Tok::Func
            } else {
                Tok::Ident
            }
        } else {
            i += c.len_utf8();
            Tok::Punct
        };
        out.push((start..i, tok));
    }
    out
}

/// Is the end of `before` inside a string or a comment?
pub fn open_at_end(before: &str, lang: Lang) -> Option<Tok> {
    let toks = lex(before, lang);
    let (r, t) = toks.last()?;
    if r.end != before.len() {
        return None;
    }
    let s = &before[r.clone()];
    match t {
        Tok::Comment if !s.ends_with("*/") => Some(Tok::Comment),
        Tok::Str => {
            let q = if s.starts_with("\"\"\"") || s.starts_with("'''") { &s[..3] } else { &s[..1] };
            (s.len() < 2 * q.len() || !s.ends_with(q)).then_some(Tok::Str)
        }
        _ => None,
    }
}

/// Byte range of the identifier touching `at`.
pub fn word_at(text: &str, at: usize) -> Option<Range<usize>> {
    let start = text[..at].char_indices().rev().take_while(|(_, c)| is_word(*c)).last().map_or(at, |(i, _)| i);
    let end = at + text[at..].chars().take_while(|c| is_word(*c)).map(char::len_utf8).sum::<usize>();
    (start < end).then_some(start..end)
}
