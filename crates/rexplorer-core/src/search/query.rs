//! What the user typed, ready to be compared with names.

/// Words to find in a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    words: Vec<Word>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Word {
    /// Anywhere in the name.
    Text(Vec<u8>),
    /// The whole name, with `*` and `?`.
    Pattern(Vec<u8>),
}

/// Longer queries are cut: no file name is that long.
const LONGEST: usize = 512;

impl Query {
    /// Reads `text`; quotes keep words together. `None` when there is nothing to look for.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut words = Vec::new();
        let short: String = text.chars().take(LONGEST).collect();
        for (index, part) in short.split('"').enumerate() {
            let quoted = index % 2 == 1;
            let pieces: Vec<&str> = if quoted {
                vec![part]
            } else {
                part.split_whitespace().collect()
            };
            for piece in pieces {
                let mut word = Vec::new();
                fold(piece, &mut word);
                if word.is_empty() {
                    continue;
                }
                words.push(
                    if !quoted && word.iter().any(|c| matches!(c, b'*' | b'?')) {
                        Word::Pattern(word)
                    } else {
                        Word::Text(word)
                    },
                );
            }
        }
        (!words.is_empty()).then_some(Self { words })
    }

    /// Longest piece every matching name contains: looking for it first rules out nearly all of
    /// them. Empty when there is none.
    pub(super) fn anchor(&self) -> &[u8] {
        self.words
            .iter()
            .flat_map(|word| match word {
                Word::Text(text) => vec![text.as_slice()],
                Word::Pattern(pattern) => pattern
                    .split(|c| matches!(c, b'*' | b'?'))
                    .collect::<Vec<_>>(),
            })
            .max_by_key(|piece| piece.len())
            .unwrap_or_default()
    }

    /// Compares with a name already passed through [`fold`]. The lower the rank, the better:
    /// exact names, then beginnings of names, of words, and the rest; short names first.
    pub(super) fn rank(&self, name: &[u8]) -> Option<u32> {
        let mut class = 0;
        for word in &self.words {
            class = class.max(match word {
                Word::Pattern(pattern) => {
                    if !matches_pattern(name, pattern) {
                        return None;
                    }
                    1
                }
                Word::Text(text) => {
                    let at = memchr::memmem::find(name, text)?;
                    let stem = name
                        .iter()
                        .rposition(|c| *c == b'.')
                        .filter(|dot| *dot > 0)
                        .unwrap_or(name.len());
                    if at == 0 && (text.len() == name.len() || text.len() == stem) {
                        0
                    } else if at == 0 {
                        1
                    } else if !name[at - 1].is_ascii_alphanumeric() && name[at - 1].is_ascii() {
                        2
                    } else {
                        3
                    }
                }
            });
        }
        Some(class << 16 | u32::try_from(name.len()).unwrap_or(u32::MAX).min(0xFFFF))
    }
}

/// `*` stands for any letters, `?` for a single one.
fn matches_pattern(name: &[u8], pattern: &[u8]) -> bool {
    let (mut n, mut p) = (0, 0);
    // Where to go on from when what follows the last `*` does not match.
    let mut retry = None;
    while n < name.len() {
        match pattern.get(p) {
            Some(b'*') => {
                retry = Some((p, n));
                p += 1;
            }
            Some(b'?') => {
                p += 1;
                n += 1;
                // The other bytes of the same letter.
                while name.get(n).is_some_and(|byte| byte & 0xC0 == 0x80) {
                    n += 1;
                }
            }
            Some(byte) if *byte == name[n] => {
                p += 1;
                n += 1;
            }
            _ => {
                let Some((star, from)) = retry else {
                    return false;
                };
                retry = Some((star, from + 1));
                p = star + 1;
                n = from + 1;
            }
        }
    }
    pattern[p..].iter().all(|byte| *byte == b'*')
}

/// Adds `text` to `output` in lower case and without accents, so that "reunion" finds "Réunion".
pub(super) fn fold(text: &str, output: &mut Vec<u8>) {
    if text.is_ascii() {
        output.extend(text.bytes().map(|byte| byte.to_ascii_lowercase()));
        return;
    }
    let mut buffer = [0; 4];
    for c in text.chars().flat_map(char::to_lowercase) {
        let plain = match c {
            // Accents written after their letter.
            '\u{300}'..='\u{36F}' => continue,
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
            'ď' => 'd',
            'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
            'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' => 'i',
            'ľ' | 'ĺ' | 'ļ' => 'l',
            'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
            'ò'..='ö' | 'ō' | 'ŏ' | 'ő' => 'o',
            'ŕ' | 'ŗ' | 'ř' => 'r',
            'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => 's',
            'ţ' | 'ť' | 'ț' => 't',
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            'œ' => {
                output.extend(b"oe");
                continue;
            }
            'æ' => {
                output.extend(b"ae");
                continue;
            }
            other => other,
        };
        output.extend(plain.encode_utf8(&mut buffer).bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rank(query: &str, name: &str) -> Option<u32> {
        let mut folded = Vec::new();
        fold(name, &mut folded);
        Query::parse(query).expect("query").rank(&folded)
    }

    #[test]
    fn ignores_case_accents_and_order() {
        assert!(rank("reunion", "Notes de Réunion.txt").is_some());
        assert!(rank("RÉUNION notes", "Notes de reunion.txt").is_some());
        assert!(rank("coeur", "Cœur.jpg").is_some());
        assert!(rank("e\u{301}te\u{301}", "été").is_some());
        assert!(rank("notes absent", "Notes.txt").is_none());
        assert!(rank("\"de re\"", "Notes de réunion").is_some());
        assert!(rank("\"re de\"", "Notes de réunion").is_none());
        assert_eq!(Query::parse("  \"\" "), None);
    }

    #[test]
    fn patterns_cover_the_whole_name() {
        assert!(rank("*.jpg", "Photo 1.JPG").is_some());
        assert!(rank("*.jpg", "photo.jpg.bak").is_none());
        assert!(rank("photo?.*", "photo1.png").is_some());
        assert!(rank("photo?.*", "photo12.png").is_none());
        assert!(rank("?.txt", "字.txt").is_some());
        assert!(rank("a*b*c", "aXbXbXc").is_some());
        assert_eq!(Query::parse("*.jpeg").unwrap().anchor(), b".jpeg");
        assert_eq!(Query::parse("*").unwrap().anchor(), b"");
    }

    #[test]
    fn best_names_come_first() {
        let order = [
            "photo.jpg",
            "photos",
            "photos de vacances",
            "ma photo",
            "telephoto",
        ];
        let ranks: Vec<_> = order.iter().map(|name| rank("photo", name)).collect();
        assert!(
            ranks.iter().all(Option::is_some) && ranks.is_sorted(),
            "{ranks:?}"
        );
    }
}
