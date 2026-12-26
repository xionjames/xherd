//! Choice lists written as text in an agent's message (R-518): numbered or
//! lettered options that the UI can offer as buttons. When in doubt, nothing.

use serde::{Deserialize, Serialize};

/// One question with its options, in the order written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextQuestion {
    pub question: String,
    pub options: Vec<TextOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextOption {
    /// As written, without bold: `1.`, `B)`, `(a)`.
    pub marker: String,
    pub text: String,
}

/// The choices `text` asks the reader to make; empty when it asks for none.
pub fn parse(text: &str) -> Vec<TextQuestion> {
    let mut found = Vec::new();
    walk(&without_code(text), None, &mut found);
    found
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Number,
    Upper,
    Lower,
}

struct Marker<'a> {
    style: Style,
    ordinal: u32,
    indent: usize,
    marker: &'a str,
    rest: &'a str,
}

struct Item<'a> {
    marker: &'a str,
    head: &'a str,
    body: Vec<&'a str>,
}

/// The lines outside fenced code blocks.
fn without_code(text: &str) -> Vec<&str> {
    // The run that opened the block: only one at least as long closes it.
    let mut fence: Option<&str> = None;
    let mut lines = Vec::new();
    for line in text.lines() {
        let start = line.trim_start();
        match fence {
            Some(open) => {
                if start.starts_with(open) {
                    fence = None;
                }
            }
            None if start.starts_with("```") || start.starts_with("~~~") => {
                let run = start.len() - start.trim_start_matches(&start[..1]).len();
                fence = Some(&start[..run]);
            }
            None => lines.push(line),
        }
    }
    lines
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// A list item's marker: `1.`, `1)`, `A)`, `A.` or `(a)`, after an optional
/// bullet and bold.
fn marker(line: &str) -> Option<Marker<'_>> {
    let indent = indent_of(line);
    let mut s = line.trim_start();
    s = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .unwrap_or(s)
        .trim_start();
    s = s.strip_prefix("**").unwrap_or(s);
    let parens = s.starts_with('(');
    let body = &s[usize::from(parens)..];
    let digits = body.len() - body.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (style, ordinal, len) = match body.chars().next()? {
        '0'..='9' if digits <= 2 => (Style::Number, body[..digits].parse().ok()?, digits),
        c @ 'A'..='Z' => (Style::Upper, u32::from(c) - u32::from('A') + 1, 1),
        c @ 'a'..='z' => (Style::Lower, u32::from(c) - u32::from('a') + 1, 1),
        _ => return None,
    };
    let close = body[len..].chars().next()?;
    if close != ')' && (parens || close != '.') {
        return None;
    }
    let end = usize::from(parens) + len + 1;
    let rest = &s[end..];
    let rest = rest.strip_prefix("**").unwrap_or(rest);
    if !rest.starts_with(char::is_whitespace) || rest.trim().is_empty() {
        return None;
    }
    Some(Marker {
        style,
        ordinal,
        indent,
        marker: &s[..end],
        rest: rest.trim(),
    })
}

/// Finds the lists of `lines`; `lead` is the line that introduces them when
/// they are nested in an item.
fn walk(lines: &[&str], lead: Option<&str>, found: &mut Vec<TextQuestion>) {
    let mut i = 0;
    while i < lines.len() {
        let Some(first) = marker(lines[i]).filter(|m| m.ordinal == 1) else {
            i += 1;
            continue;
        };
        let (items, end) = read_list(lines, i, &first);
        let before = lines[..i]
            .iter()
            .rev()
            .find(|l| !l.trim().is_empty())
            .copied()
            .or(lead);

        // Sub-lists that are choices replace the list around them.
        let outer = found.len();
        for item in &items {
            walk(&item.body, Some(item.head), found);
        }
        if found.len() == outer && items.len() >= 2 {
            let after = paragraph(&lines[end..]);
            // A numbered list is more often a plan or a summary, so there the
            // sentence must also name the choice. What follows a lettered
            // list may be about something else, so it needs a cue.
            let (lead_in, follow_up): (Cue, Cue) = match first.style {
                Style::Number => (names_choice, names_choice),
                _ => (|_| true, points_at_items),
            };
            let sentence = before
                .and_then(|line| choice_sentence(line, lead_in))
                .or_else(|| {
                    after
                        .iter()
                        .find_map(|line| choice_sentence(line, follow_up))
                });
            if let Some(question) = sentence {
                found.push(TextQuestion {
                    question,
                    options: items.iter().map(option).collect(),
                });
            }
        }
        i = end;
    }
}

/// The items of the list that starts at `start`, and the line after it.
fn read_list<'a>(lines: &[&'a str], start: usize, first: &Marker<'a>) -> (Vec<Item<'a>>, usize) {
    let item = |m: &Marker<'a>| Item {
        marker: m.marker,
        head: m.rest,
        body: Vec::new(),
    };
    let mut items = vec![item(first)];
    let mut end = start + 1;
    for (i, line) in lines.iter().enumerate().skip(start + 1) {
        if line.trim().is_empty() {
            continue;
        }
        if indent_of(line) > first.indent {
            if let Some(last) = items.last_mut() {
                last.body.extend_from_slice(&lines[end..=i]);
            }
        } else {
            let next = items.len() as u32 + 1;
            match marker(line) {
                Some(m) if m.style == first.style && m.ordinal == next => items.push(item(&m)),
                _ => break,
            }
        }
        end = i + 1;
    }
    (items, end)
}

fn option(item: &Item<'_>) -> TextOption {
    let text = std::iter::once(item.head)
        .chain(item.body.iter().map(|l| l.trim()))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    TextOption {
        marker: item.marker.to_string(),
        text: clean(&text),
    }
}

/// Without bold, and without control characters: the text is typed into a
/// terminal, where they are keys.
fn clean(text: &str) -> String {
    text.replace("**", "")
        .replace(char::is_control, " ")
        .trim()
        .to_string()
}

/// The first paragraph of `lines`. Its last line is left out when it
/// introduces another list, which it then belongs to.
fn paragraph<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    let mut rest = lines.iter().skip_while(|l| l.trim().is_empty()).peekable();
    let mut out = Vec::new();
    while let Some(line) = rest.next_if(|l| !l.trim().is_empty() && marker(l).is_none()) {
        out.push(*line);
    }
    let next = rest.find(|l| !l.trim().is_empty());
    if next.and_then(|l| marker(l)).is_some_and(|m| m.ordinal == 1) {
        out.pop();
    }
    out
}

/// What a sentence must also say, given its words, to own a list.
type Cue = fn(&str) -> bool;

/// The sentence of `line` that asks to choose.
fn choice_sentence(line: &str, cue: Cue) -> Option<String> {
    let line = marker(line).map_or(line, |m| m.rest);
    let line = clean(line.trim().trim_start_matches(['#', '>', '-']));
    sentences(&line)
        .find(|s| asks_to_choose(s) && cue(&words(s)))
        .map(str::to_string)
}

fn sentences(line: &str) -> impl Iterator<Item = &str> {
    let mut rest = line.trim();
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .char_indices()
            .find(|&(i, c)| {
                matches!(c, '.' | '?' | '!')
                    && rest[i + 1..].chars().next().is_none_or(char::is_whitespace)
            })
            .map_or(rest.len(), |(i, _)| i + 1);
        let (sentence, tail) = rest.split_at(end);
        rest = tail.trim_start();
        Some(sentence)
    })
}

/// Lower-case words between single spaces, with a space at both ends.
fn words(sentence: &str) -> String {
    let lower = sentence.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    format!(" {} ", words.join(" "))
}

fn has_any(words: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|p| words.contains(&format!(" {p} ")))
}

fn asks_to_choose(sentence: &str) -> bool {
    let words = words(sentence);
    let which = has_any(&words, &["which"]);
    // "Should I proceed?" and "Want me to open it?" ask for a yes or a no, not
    // for one of the items.
    let confirms = has_any(
        &words,
        &[
            "proceed",
            "continue",
            "go ahead",
            "look good",
            "looks good",
            "sound good",
            "sounds good",
        ],
    );
    let yes_or_no = starts_with_any(
        &words,
        &[
            "should i",
            "shall i",
            "want me to",
            "do you want",
            "would you like",
            "would you prefer",
            "can i",
            "ready to",
        ],
    ) && !has_any(&words, &["or"]);
    // "Shall I commit, or would you rather review?" offers something that is
    // not one of the items.
    let or_else = has_any(&words, &["or would you", "or do you"]);
    if (confirms || yes_or_no || or_else) && !which || starts_with_any(&words, &["why"]) {
        return false;
    }
    sentence
        .trim_end_matches([')', '"', '\'', '_', '*'])
        .ends_with('?')
        || has_any(
            &words,
            &["let me know which", "please pick", "please choose"],
        )
        || starts_with_any(&words, &["pick", "choose"])
}

fn starts_with_any(words: &str, phrases: &[&str]) -> bool {
    let mut words = words;
    for filler in [" also", " and", " so", " now"] {
        words = words.strip_prefix(filler).unwrap_or(words);
    }
    phrases.iter().any(|p| words.starts_with(&format!(" {p} ")))
}

fn points_at_items(words: &str) -> bool {
    has_any(words, &["which", "pick", "choose", "prefer", "or"])
}

fn names_choice(words: &str) -> bool {
    has_any(
        words,
        &[
            "which one",
            "which option",
            "which of",
            "which do you",
            "which would you",
            "which approach",
            "pick",
            "choose",
            "prefer",
            "option",
            "options",
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// `question: marker text | marker text` for each question.
    fn shown(text: &str) -> Vec<String> {
        parse(text)
            .into_iter()
            .map(|q| {
                let options: Vec<String> = q
                    .options
                    .iter()
                    .map(|o| format!("{} {}", o.marker, o.text))
                    .collect();
                format!("{}: {}", q.question, options.join(" | "))
            })
            .collect()
    }

    #[test]
    fn finds_choices() {
        let cases: &[(&str, &[&str])] = &[
            (
                "Which store should we use?\n\nA) SQLite\nB) Memory",
                &["Which store should we use?: A) SQLite | B) Memory"],
            ),
            (
                "I see two ways.\n\n1. **SQLite**: durable\n2. **Memory**: fast\n\nWhich one do you prefer?",
                &["Which one do you prefer?: 1. SQLite: durable | 2. Memory: fast"],
            ),
            (
                "Pick one:\n- **(a)** keep it\n- **(b)** drop it,\n  with its tests\n",
                &["Pick one:: (a) keep it | (b) drop it, with its tests"],
            ),
            (
                "Here are the options:\n\n**A.** Retry\n\n**B.** Fail\n\nLet me know which works for you.",
                &["Let me know which works for you.: A. Retry | B. Fail"],
            ),
            (
                "1) Rebase\n2) Merge\nPlease choose.",
                &["Please choose.: 1) Rebase | 2) Merge"],
            ),
            (
                "Two questions.\n\n1. Which store?\n   A) SQLite\n   B) Memory\n2. Which targets?\n   a) Linux\n   b) Mac",
                &[
                    "Which store?: A) SQLite | B) Memory",
                    "Which targets?: a) Linux | b) Mac",
                ],
            ),
            (
                "**1. Which store?**\nA) SQLite\nB) Memory\n\n**2. Which target?**\nA) Linux\nB) Mac",
                &[
                    "Which store?: A) SQLite | B) Memory",
                    "Which target?: A) Linux | B) Mac",
                ],
            ),
            (
                "Done so far:\n1. parser\n2. tests\n\nWhich option do you want for the rest?\n1. Ship\n2. Wait",
                &["Which option do you want for the rest?: 1. Ship | 2. Wait"],
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(shown(text), *expected, "{text}");
        }
    }

    #[test]
    fn leaves_other_lists_alone() {
        for text in [
            "Plan:\n1. Add the store\n2. Wire the API\n\nShould I proceed?",
            "I changed:\n1. the store\n2. the API\n\nWhich branch should this go to?",
            "Steps:\nA) build\nB) test\n\nShould I continue?",
            "Proposed options:\n1. a\n2. b\n\nDoes that sound good?",
            "Summary of changes:\n1. the store\n2. the API",
            "Which one?\n```\nA) x\nB) y\n```",
            "Which one?\nA) only this",
            "Which one?\nB) x\nC) y",
            "Which one?\n- x\n- y",
            "I picked these:\n1. a\n2. b",
            "Done:\nA) build\nB) test\n\nWant me to open the PR?",
            "Why did it fail?\nA) the lock\nB) the timeout\nBoth are fixed now.",
            "I changed:\n1. the store\n2. the API\n\nWould you prefer I also update the docs?",
            "Plan:\n1. a\n2. b\n\nDo you want any other options?",
            "What I did:\n1. a\n2. b\n\nThe CLI will now pick the value from the env.",
            "Steps:\nA) build\nB) test\n\nAnything else?",
            "I fixed these:\nA) the lock\nB) the timeout\n\nShall I commit this or would you rather review it first?",
            "Summary:\n1. a\n2. b\n\nDoes this plan work, or do you prefer changes?",
            "Which one?\n````md\n```\nA) x\nB) y\n```\n````",
        ] {
            assert_eq!(shown(text), Vec::<String>::new(), "{text}");
        }
    }

    #[test]
    fn options_carry_no_control_characters() {
        assert_eq!(
            shown("Which one?\nA) x\u{1b}\ry\nB) z"),
            ["Which one?: A) x  y | B) z"]
        );
    }

    proptest! {
        #[test]
        fn never_panics(text in "(?s).{0,200}") {
            parse(&text);
        }

        #[test]
        fn never_panics_on_lists(lines in prop::collection::vec(
            "( {0,4})(- )?(\\*\\*)?(\\(?[0-9a-cA-C]{1,3}[.)])?(\\*\\*)?( ?)(pick|which one\\?|é|```)?",
            0..12,
        )) {
            parse(&lines.join("\n"));
        }
    }
}
