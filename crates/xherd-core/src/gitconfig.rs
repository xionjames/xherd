//! A gitconfig reader (R10): turns the text of one file into its entries,
//! without following includes or evaluating `includeIf` (the import mapping
//! does that). Pure; follows git's own syntax rules.

use std::iter::Peekable;
use std::str::Chars;

/// One `key = value` line. `section` and `key` are lower-cased, as git
/// compares them; a quoted `subsection` keeps its case, the legacy
/// `[section.sub]` form is lower-cased. A bare key (`key` with no `=`) has no
/// value, which git reads as `true`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub section: String,
    pub subsection: Option<String>,
    pub key: String,
    pub value: Option<String>,
}

/// Parses gitconfig text. The error names the line it stops at.
pub fn parse(text: &str) -> Result<Vec<Entry>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut p = Parser {
        chars: text.chars().peekable(),
        line: 1,
    };
    let mut out = Vec::new();
    let mut section: Option<(String, Option<String>)> = None;
    loop {
        p.skip_blank();
        match p.chars.peek().copied() {
            None => return Ok(out),
            Some('\n') => p.bump(),
            Some('#' | ';') => p.skip_line(),
            Some('[') => {
                p.bump();
                section = Some(p.header()?);
            }
            Some(c) if c.is_ascii_alphabetic() => {
                let Some((name, sub)) = &section else {
                    return Err(p.err("a key before any [section]"));
                };
                let (key, value) = p.entry()?;
                out.push(Entry {
                    section: name.clone(),
                    subsection: sub.clone(),
                    key,
                    value,
                });
            }
            Some(_) => return Err(p.err("not a section, key or comment")),
        }
    }
}

struct Parser<'a> {
    chars: Peekable<Chars<'a>>,
    line: usize,
}

impl Parser<'_> {
    fn err(&self, what: &str) -> String {
        format!("line {}: {what}", self.line)
    }

    fn bump(&mut self) {
        if self.chars.next() == Some('\n') {
            self.line += 1;
        }
    }

    /// Spaces and tabs (not newlines).
    fn skip_blank(&mut self) {
        while matches!(self.chars.peek(), Some(c) if *c != '\n' && c.is_whitespace()) {
            self.bump();
        }
    }

    fn skip_line(&mut self) {
        while let Some(c) = self.chars.peek().copied() {
            self.bump();
            if c == '\n' {
                return;
            }
        }
    }

    /// After `[`: `name]`, `name "sub"]` or the legacy `name.sub]`.
    fn header(&mut self) -> Result<(String, Option<String>), String> {
        let mut name = String::new();
        while let Some(c) = self.chars.peek().copied() {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                name.push(c.to_ascii_lowercase());
                self.bump();
            } else {
                break;
            }
        }
        if name.is_empty() {
            return Err(self.err("empty section name"));
        }
        match self.chars.peek().copied() {
            Some(']') => {
                self.bump();
                // Legacy form: the subsection is case-insensitive.
                Ok(match name.split_once('.') {
                    Some((s, sub)) if !s.is_empty() && !sub.is_empty() => {
                        (s.to_string(), Some(sub.to_string()))
                    }
                    Some(_) => return Err(self.err("bad section name")),
                    None => (name, None),
                })
            }
            Some(c) if c == ' ' || c == '\t' => {
                self.skip_blank();
                if self.chars.peek() != Some(&'"') || name.contains('.') {
                    return Err(self.err("bad section header"));
                }
                self.bump();
                let mut sub = String::new();
                loop {
                    match self.chars.next() {
                        Some('"') => break,
                        Some('\\') => match self.chars.next() {
                            Some('\n') | None => {
                                return Err(self.err("unterminated subsection"));
                            }
                            Some(c) => sub.push(c),
                        },
                        Some('\n') | None => return Err(self.err("unterminated subsection")),
                        Some(c) => sub.push(c),
                    }
                }
                if self.chars.next() != Some(']') {
                    return Err(self.err("expected ] after the subsection"));
                }
                Ok((name, Some(sub)))
            }
            _ => Err(self.err("bad section header")),
        }
    }

    /// A key, then nothing (bare key) or `=` and a value.
    fn entry(&mut self) -> Result<(String, Option<String>), String> {
        let mut key = String::new();
        while let Some(c) = self.chars.peek().copied() {
            if c.is_ascii_alphanumeric() || c == '-' {
                key.push(c.to_ascii_lowercase());
                self.bump();
            } else {
                break;
            }
        }
        self.skip_blank();
        match self.chars.peek().copied() {
            None | Some('\n') => {
                self.bump();
                Ok((key, None))
            }
            Some('#' | ';') => {
                self.skip_line();
                Ok((key, None))
            }
            Some('=') => {
                self.bump();
                Ok((key, Some(self.value()?)))
            }
            Some(_) => Err(self.err("bad key name")),
        }
    }

    /// The value after `=`, up to the end of the line or a comment: quotes
    /// toggle, escapes and `\` continuation as git reads them; whitespace
    /// outside quotes is trimmed at both ends, each inner run kept as spaces.
    fn value(&mut self) -> Result<String, String> {
        let mut out = String::new();
        let mut quoted = false;
        let mut spaces = 0usize;
        loop {
            let Some(c) = self.chars.next() else {
                if quoted {
                    return Err(self.err("unterminated quote"));
                }
                return Ok(out);
            };
            match c {
                '\n' => {
                    if quoted {
                        return Err(self.err("unterminated quote"));
                    }
                    self.line += 1;
                    return Ok(out);
                }
                '#' | ';' if !quoted => {
                    self.skip_line();
                    return Ok(out);
                }
                c if !quoted && c.is_whitespace() => {
                    if !out.is_empty() {
                        spaces += 1;
                    }
                    continue;
                }
                _ => {}
            }
            out.extend(std::iter::repeat_n(' ', spaces));
            spaces = 0;
            match c {
                '"' => quoted = !quoted,
                '\\' => match self.chars.next() {
                    Some('\n') => self.line += 1,
                    Some('\r') if self.chars.peek() == Some(&'\n') => self.bump(),
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('b') => {
                        out.pop();
                    }
                    Some(c @ ('"' | '\\')) => out.push(c),
                    _ => return Err(self.err("bad escape")),
                },
                c => out.push(c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(section: &str, sub: Option<&str>, key: &str, value: Option<&str>) -> Entry {
        Entry {
            section: section.into(),
            subsection: sub.map(Into::into),
            key: key.into(),
            value: value.map(Into::into),
        }
    }

    #[test]
    fn gitconfig_reads_sections_and_subsections() {
        let text = "\u{feff}[User]\n\tName = Ada Lovelace\n\temail=ada@example.com\n\
                    [credential \"https://GitHub.com\"]\n\thelper = !gh auth git-credential\n\
                    [url \"git@github.com:\"]\n  insteadOf = https://github.com/\n\
                    [includeIf \"hasconfig:remote.*.url:git@github.com:acme/**\"]\n path = ~/.gitconfig-acme\n";
        assert_eq!(
            parse(text).unwrap(),
            vec![
                e("user", None, "name", Some("Ada Lovelace")),
                e("user", None, "email", Some("ada@example.com")),
                e(
                    "credential",
                    Some("https://GitHub.com"),
                    "helper",
                    Some("!gh auth git-credential")
                ),
                e(
                    "url",
                    Some("git@github.com:"),
                    "insteadof",
                    Some("https://github.com/")
                ),
                e(
                    "includeif",
                    Some("hasconfig:remote.*.url:git@github.com:acme/**"),
                    "path",
                    Some("~/.gitconfig-acme")
                ),
            ]
        );
    }

    #[test]
    fn gitconfig_legacy_subsection_is_lower_cased() {
        assert_eq!(
            parse("[Branch.Main]\nremote = origin").unwrap(),
            vec![e("branch", Some("main"), "remote", Some("origin"))]
        );
    }

    #[test]
    fn gitconfig_quotes_escapes_and_continuation() {
        let text = "[a]\n\
                    q = \"  padded  \" tail   \n\
                    esc = \"say \\\"hi\\\"\\tnow\\\\\"\n\
                    nl = one\\ntwo\n\
                    cont = first \\\n  second\n\
                    inner = a   b\n\
                    hash = \"#not a comment\" # a comment\n\
                    empty =\n\
                    sub = [x \"q\\\"uote\"]\n";
        let got = parse(text).unwrap();
        let v: Vec<_> = got.iter().map(|e| e.value.as_deref().unwrap()).collect();
        assert_eq!(
            v,
            [
                "  padded   tail",
                "say \"hi\"\tnow\\",
                "one\ntwo",
                // As git: the space before `\` and the next line's indent stay.
                "first   second",
                "a   b",
                "#not a comment",
                "",
                "[x q\"uote]",
            ]
        );
    }

    #[test]
    fn gitconfig_comments_bare_keys_and_same_line_keys() {
        let text = "# top\n; also\n[core] bare\n\tfilemode ; note\n[x \"s\\\\y\"] k = v\n\n";
        assert_eq!(
            parse(text).unwrap(),
            vec![
                e("core", None, "bare", None),
                e("core", None, "filemode", None),
                e("x", Some("s\\y"), "k", Some("v")),
            ]
        );
    }

    #[test]
    fn gitconfig_errors_name_the_line() {
        for (text, line) in [
            ("k = v", 1),
            ("[a]\nk = v\n[b", 3),
            ("[a]\n\nk = \"open\n", 3),
            ("[a]\nk = bad\\q", 2),
            ("[a \"x\"\n", 1),
            ("[a]\n9k = v", 2),
            ("[a]\nk v", 2),
            ("[.x]\n", 1),
        ] {
            let err = parse(text).unwrap_err();
            assert!(
                err.starts_with(&format!("line {line}:")),
                "{text:?} → {err}"
            );
        }
    }

    #[test]
    fn gitconfig_continuation_counts_lines() {
        let err = parse("[a]\nk = x\\\ny\n!").unwrap_err();
        assert!(err.starts_with("line 4:"), "{err}");
    }
}
