//! Source code, cut in pieces that each have a color.

use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use iced::Color;
use syntect::easy::ScopeRegionIterator;
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

/// Beyond, the rest stays without colors.
const PATIENCE: Duration = Duration::from_millis(1_500);
/// Longer lines are cut: nobody reads them, and they slow everything down.
const LONGEST: usize = 1_000;

static LANGUAGES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// What a piece of code is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    Plain,
    Comment,
    Keyword,
    Text,
    Number,
    Function,
    Type,
    /// Name of a property or of an attribute.
    Key,
    Tag,
    Punctuation,
    Added,
    Removed,
}

impl Token {
    pub fn color(self, is_dark: bool) -> Option<Color> {
        let (dark, light) = match self {
            Self::Plain => return None,
            Self::Comment => (0x7F_8C98, 0x6B_7680),
            Self::Keyword => (0xFF_7AB2, 0xAD_3DA4),
            Self::Text => (0xFF_8170, 0xC4_1A16),
            Self::Number => (0xD9_C97C, 0x9A_5B00),
            Self::Function => (0x78_C2B3, 0x2F_7378),
            Self::Type => (0xAC_F2E4, 0x1C_5D8C),
            Self::Key => (0x6B_C7FF, 0x0F_5FA8),
            Self::Tag => (0x84_B360, 0x3C_7A1E),
            Self::Punctuation => (0x9A_A0A8, 0x6E_747B),
            Self::Added => (0x84_D680, 0x1F_7A32),
            Self::Removed => (0xFF_7A73, 0xB3_261E),
        };
        let [_, r, g, b] = u32::to_be_bytes(if is_dark { dark } else { light });
        Some(Color::from_rgb8(r, g, b))
    }
}

/// Kinds of scopes, the most precise first.
static KINDS: LazyLock<Vec<(Scope, Option<Token>)>> = LazyLock::new(|| {
    [
        ("comment", Some(Token::Comment)),
        ("punctuation.definition.comment", Some(Token::Comment)),
        ("punctuation.definition.string", Some(Token::Text)),
        ("punctuation.definition.tag", Some(Token::Tag)),
        // Belongs to what surrounds it.
        ("punctuation.definition", None),
        ("punctuation", Some(Token::Punctuation)),
        ("keyword.operator", Some(Token::Punctuation)),
        ("constant.character", Some(Token::Number)),
        ("constant", Some(Token::Number)),
        ("string", Some(Token::Text)),
        ("entity.name.function", Some(Token::Function)),
        ("support.function", Some(Token::Function)),
        ("variable.function", Some(Token::Function)),
        ("entity.name.tag.yaml", Some(Token::Key)),
        ("entity.name.tag.toml", Some(Token::Key)),
        ("entity.name.tag", Some(Token::Tag)),
        ("entity.other.attribute-name", Some(Token::Key)),
        ("support.type.property-name", Some(Token::Key)),
        ("entity.name.section", Some(Token::Keyword)),
        ("entity.name", Some(Token::Type)),
        ("support.type", Some(Token::Type)),
        ("support.class", Some(Token::Type)),
        ("keyword", Some(Token::Keyword)),
        ("storage", Some(Token::Keyword)),
        ("variable.language", Some(Token::Keyword)),
        ("markup.heading", Some(Token::Keyword)),
        ("markup.inserted", Some(Token::Added)),
        ("markup.deleted", Some(Token::Removed)),
    ]
    .into_iter()
    .filter_map(|(name, token)| Some((Scope::new(name).ok()?, token)))
    .collect()
});

/// Around the names of an object, that are otherwise plain strings.
static KEYS: LazyLock<Vec<Scope>> = LazyLock::new(|| {
    ["meta.mapping.key", "meta.structure.dictionary.key"]
        .into_iter()
        .filter_map(|name| Scope::new(name).ok())
        .collect()
});

fn token(stack: &ScopeStack) -> Token {
    let scopes = stack.as_slice();
    let found = scopes
        .iter()
        .rev()
        .find_map(|scope| {
            KINDS
                .iter()
                .find(|(kind, _)| kind.is_prefix_of(*scope))
                .and_then(|(_, token)| *token)
        })
        .unwrap_or(Token::Plain);
    let is_key = || {
        scopes
            .iter()
            .any(|scope| KEYS.iter().any(|key| key.is_prefix_of(*scope)))
    };
    if found == Token::Text && is_key() {
        Token::Key
    } else {
        found
    }
}

pub type Line = Vec<(String, Token)>;

#[derive(Debug, Clone)]
pub struct Code {
    pub lines: Vec<Line>,
    /// Length of the longest line, in characters.
    pub widest: usize,
}

/// Language of the file `name`, that starts with `text`.
fn language(name: &str, text: &str) -> Option<&'static SyntaxReference> {
    let extension = Path::new(name)
        .extension()
        .map_or_default(|extension| extension.to_string_lossy().to_lowercase());
    // Close enough to a language that is known.
    let extension = match extension.as_str() {
        "jsonc" | "json5" | "webmanifest" | "geojson" | "ipynb" | "map" | "jsonl" | "ndjson" => {
            "json"
        }
        "mjs" | "cjs" => "js",
        "mts" | "cts" => "ts",
        "xaml" | "csproj" | "vcxproj" | "props" | "targets" | "resx" | "manifest" | "plist"
        | "xsl" | "nuspec" | "gpx" | "kml" | "rss" => "xml",
        "psm1" | "psd1" => "ps1",
        "cfg" | "conf" | "inf" | "reg" | "url" | "properties" | "editorconfig" => "ini",
        "wgsl" | "hlsl" | "fx" => "glsl",
        "lock" if name.eq_ignore_ascii_case("cargo.lock") => "toml",
        other => other,
    };
    LANGUAGES
        .find_syntax_by_extension(name)
        .or_else(|| LANGUAGES.find_syntax_by_extension(extension))
        .or_else(|| LANGUAGES.find_syntax_by_first_line(text.lines().next()?))
        .filter(|syntax| syntax.name != "Plain Text")
}

/// Colors `text`, or `None` when its language is unknown.
pub fn color(name: &str, text: &str) -> Option<Code> {
    let language = language(name, text)?;
    let tidy;
    let text = if language.name == "JSON" && is_packed(text) {
        tidy = unpack(text);
        &tidy
    } else {
        text
    };

    let started = Instant::now();
    let mut state = Some(ParseState::new(language));
    let mut stack = ScopeStack::new();
    let mut lines = Vec::new();
    let mut widest = 0;
    let mut buffer = String::new();
    for line in text.lines() {
        // Tabs have no fixed width in the interface.
        let mut line = line.replace('\t', "    ");
        if let Some((end, _)) = line.char_indices().nth(LONGEST) {
            line.truncate(end);
            line.push('…');
        }
        widest = widest.max(line.chars().count());
        if started.elapsed() > PATIENCE {
            state = None;
        }
        buffer.clear();
        buffer.push_str(&line);
        buffer.push('\n');
        let parsed = state
            .as_mut()
            .and_then(|state| state.parse_line(&buffer, &LANGUAGES).ok());
        let Some(changes) = parsed else {
            lines.push(vec![(line, Token::Plain)]);
            continue;
        };
        let mut pieces: Line = Vec::new();
        for (piece, change) in ScopeRegionIterator::new(&changes, &buffer) {
            if stack.apply(change).is_err() {
                state = None;
            }
            let piece = piece.trim_end_matches('\n');
            if piece.is_empty() {
                continue;
            }
            let token = token(&stack);
            match pieces.last_mut() {
                Some((last, same)) if *same == token => last.push_str(piece),
                _ => pieces.push((piece.to_owned(), token)),
            }
        }
        lines.push(pieces);
    }
    Some(Code { lines, widest })
}

/// Programs write JSON on a single line, that nobody can read.
fn is_packed(text: &str) -> bool {
    text.len() > 120 && text.len() / text.lines().count().max(1) > 400
}

/// Puts each value of a JSON text on its own line.
fn unpack(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    let (mut depth, mut in_string, mut is_escaped) = (0_usize, false, false);
    let line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", depth));
    };
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            in_string = is_escaped || c != '"';
            is_escaped = c == '\\' && !is_escaped;
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '{' | '[' => {
                out.push(c);
                while chars.next_if(|next| next.is_whitespace()).is_some() {}
                if let Some(end) = chars.next_if(|next| matches!(next, '}' | ']')) {
                    out.push(end);
                } else {
                    depth += 1;
                    line(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                line(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                line(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token_of(code: &Code, piece: &str) -> Token {
        code.lines
            .iter()
            .flatten()
            .find(|(text, _)| text.contains(piece))
            .unwrap_or_else(|| panic!("no {piece} in {code:?}"))
            .1
    }

    #[test]
    fn colors_json() {
        let code = color(
            "a.json",
            "{\n\t\"nom\": \"Été\",\n  \"age\": 12, \"ok\": true\n}",
        )
        .unwrap();
        assert_eq!(code.lines.len(), 4);
        assert_eq!(token_of(&code, "nom"), Token::Key);
        assert_eq!(token_of(&code, "Été"), Token::Text);
        assert_eq!(token_of(&code, "12"), Token::Number);
        assert_eq!(token_of(&code, "true"), Token::Number);
    }

    #[test]
    fn knows_many_languages() {
        for (name, text, piece, token) in [
            ("a.rs", "fn main() { let a = \"x\"; }", "fn", Token::Keyword),
            ("a.py", "# hello\ndef run(): pass", "hello", Token::Comment),
            ("a.ts", "const a: number = 1;", "const", Token::Keyword),
            ("a.toml", "[a]\nname = \"x\"", "x", Token::Text),
            ("a.yml", "name: 12", "name", Token::Key),
            ("a.html", "<b class=\"c\">x</b>", "class", Token::Key),
            ("a.csproj", "<Project>x</Project>", "Project", Token::Tag),
            ("a.css", "a { color: red; }", "color", Token::Key),
            ("a.ps1", "function Test { }", "function", Token::Keyword),
            ("Dockerfile", "FROM rust:1", "FROM", Token::Keyword),
            ("Cargo.lock", "name = \"x\"", "x", Token::Text),
            ("script", "#!/bin/bash\n# note", "note", Token::Comment),
            ("a.sql", "SELECT 1", "SELECT", Token::Keyword),
            ("a.bat", "REM note", "note", Token::Comment),
        ] {
            let code = color(name, text).unwrap_or_else(|| panic!("{name} unknown"));
            assert_eq!(token_of(&code, piece), token, "{name} {code:?}");
        }
        assert!(color("a.txt", "hello").is_none());
        assert!(color("a.qqq", "hello").is_none());
    }

    #[test]
    fn unpacks_json() {
        assert_eq!(
            unpack(r#"{"a":[1,{}],"b":"x,{\"y"}"#),
            "{\n  \"a\": [\n    1,\n    {}\n  ],\n  \"b\": \"x,{\\\"y\"\n}"
        );
    }

    #[test]
    fn stays_quick() {
        let text = "let value = compute(\"text\", 12); // note\n".repeat(3_000);
        let started = Instant::now();
        assert_eq!(color("a.rs", &text).unwrap().lines.len(), 3_000);
        assert!(started.elapsed() < PATIENCE * 2, "{:?}", started.elapsed());
    }
}
