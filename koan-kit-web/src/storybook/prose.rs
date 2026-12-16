//! The doc comments' Markdown and the examples' code, as spans a template writes: no markup is built from a string.

/// A run of text and how it reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// The words.
    pub text: String,
    /// What they are.
    pub is: Is,
}

/// What a run of text is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Is {
    /// Words, or code nothing marks out.
    Plain,
    /// Code among words.
    Code,
    /// Code naming one of the kit's types, linked where the storybook shows it.
    Component(String),
    /// A string literal in code.
    Literal,
    /// A type or a template's tag in code.
    Name,
    /// A comment in code.
    Comment,
}

/// A paragraph, as its spans.
pub type Prose = Vec<Span>;

fn span(text: impl Into<String>, is: Is) -> Span {
    Span {
        text: text.into(),
        is,
    }
}

/// A doc comment's paragraphs, fenced code among them with its line breaks. Anything under a heading of its own is left
/// out.
pub fn paragraphs(markdown: &str) -> Vec<Prose> {
    let mut paragraphs = Vec::new();
    let mut fenced = false;
    let mut lines: Vec<&str> = Vec::new();
    let mut close = |lines: &mut Vec<&str>, fenced: bool| {
        if !lines.is_empty() {
            paragraphs.push(if fenced {
                code(&lines.join("\n"))
            } else {
                inline(&lines.join(" "))
            });
            lines.clear();
        }
    };
    for line in markdown.lines() {
        let line = line.strip_prefix(' ').unwrap_or(line);
        if line.starts_with("```") {
            close(&mut lines, fenced);
            fenced = !fenced;
        } else if fenced {
            lines.push(line);
        } else if line.starts_with("# ") {
            break;
        } else if line.trim().is_empty() {
            close(&mut lines, false);
        } else {
            lines.push(line.trim());
        }
    }
    close(&mut lines, fenced);
    paragraphs
}

/// A template without the comment it opens with.
pub fn uncommented(template: &str) -> &str {
    template
        .split_once("-#}")
        .map_or(template, |(_, rest)| rest)
        .trim()
}

/// A section of a written page: its heading and what is under it.
pub struct Section {
    pub heading: String,
    pub blocks: Vec<Block>,
}

/// A paragraph, or code set apart.
pub struct Block {
    pub prose: Prose,
    pub code: bool,
}

/// A written page's sections, each under a `## ` heading. Lines hidden from rustdoc's reader (`# `) are left out of
/// its Rust, and a block fenced as `shell` is the layout the storybook shows for the shell.
pub fn sections(markdown: &str, shell: &str) -> Vec<Section> {
    markdown
        .split("## ")
        .skip(1)
        .map(|section| {
            let (heading, body) = section.split_once('\n').unwrap_or((section, ""));
            let mut blocks = Vec::new();
            for (at, part) in body.split("```").enumerate() {
                if at % 2 == 1 {
                    let (language, source) = part.split_once('\n').unwrap_or((part, ""));
                    let source: Vec<&str> = source
                        .lines()
                        .filter(|line| language != "rust" || !line.starts_with("# "))
                        .collect();
                    let source = source.join("\n");
                    blocks.push(Block {
                        prose: code(if language == "shell" {
                            shell
                        } else {
                            source.trim()
                        }),
                        code: true,
                    });
                } else {
                    blocks.extend(
                        paragraphs(part)
                            .into_iter()
                            .map(|prose| Block { prose, code: false }),
                    );
                }
            }
            Section {
                heading: heading.trim().to_owned(),
                blocks,
            }
        })
        .collect()
}

/// One paragraph's Markdown: code, and links, which rustdoc resolves and this reads the type from.
pub fn inline(markdown: &str) -> Prose {
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut rest = markdown;
    while let Some(c) = rest.chars().next() {
        let taken = match c {
            '[' => link(rest),
            '`' => rest[1..]
                .find('`')
                .map(|end| (span(&rest[1..=end], Is::Code), end + 2)),
            _ => None,
        };
        if let Some((found, length)) = taken {
            if !plain.is_empty() {
                spans.push(span(std::mem::take(&mut plain), Is::Plain));
            }
            spans.push(found);
            rest = &rest[length..];
        } else {
            plain.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    if !plain.is_empty() {
        spans.push(span(plain, Is::Plain));
    }
    spans
}

/// A paragraph's first sentence, for a list of many: up to the first full stop, colon or semicolon that ends a clause.
pub fn first_sentence(prose: &Prose) -> Prose {
    let mut sentence = Vec::new();
    for each in prose {
        if each.is == Is::Plain
            && let Some(end) = [". ", ": ", "; "]
                .iter()
                .filter_map(|stop| each.text.find(stop))
                .min()
        {
            sentence.push(span(format!("{}.", &each.text[..end]), Is::Plain));
            return sentence;
        }
        sentence.push(each.clone());
    }
    if let Some(last) = sentence.last_mut()
        && last.is == Is::Plain
    {
        last.text = format!("{}.", last.text.trim_end_matches(['.', ':']));
    }
    sentence
}

/// The link `text` opens with, and how much of `text` it is: `` [`label`](path) `` or `` [`Path`] ``.
fn link(text: &str) -> Option<(Span, usize)> {
    let end = text.find(']')?;
    let label = &text[1..end];
    let code = label.strip_prefix('`').and_then(|l| l.strip_suffix('`'));
    let (path, length) = match text[end + 1..].strip_prefix('(') {
        Some(target) => {
            let close = target.find(')')?;
            (&target[..close], end + close + 3)
        }
        // Brackets that are not a link: `[(value, label)]` in words.
        None => (code?, end + 1),
    };
    // `crate::Button::confirm` and `Button::confirm` are both `Button`'s.
    let of = path
        .trim_start_matches("crate::")
        .split("::")
        .next()
        .unwrap_or_default();
    let is = if of.starts_with(|c: char| c.is_ascii_uppercase()) && of != "Self" {
        Is::Component(of.to_owned())
    } else if code.is_some() {
        Is::Code
    } else {
        Is::Plain
    };
    Some((span(code.unwrap_or(label), is), length))
}

/// Code as it is read: its strings, the types it names and its comments, told apart from the rest. One reader for the
/// Rust and the askama examples, whose strings, paths and tags are written alike.
pub fn code(source: &str) -> Prose {
    let mut spans: Prose = Vec::new();
    let mut plain = String::new();
    let mut rest = source;
    while let Some(c) = rest.chars().next() {
        let word = rest
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        let after_word = plain.ends_with(|c: char| c.is_alphanumeric() || c == '_');
        let taken = if rest.starts_with("{#") {
            rest.find("#}").map(|end| (end + 2, Is::Comment))
        } else if rest.starts_with("// ") || rest.starts_with("/// ") {
            Some((rest.find('\n').unwrap_or(rest.len()), Is::Comment))
        } else if c == '"' {
            string(rest).map(|end| (end, Is::Literal))
        } else if c.is_ascii_uppercase() && !after_word && plain.ends_with("::") {
            Some((word, Is::Name))
        } else {
            None
        };
        if let Some((length, is)) = taken {
            if !plain.is_empty() {
                spans.push(span(std::mem::take(&mut plain), Is::Plain));
            }
            spans.push(span(&rest[..length], is));
            rest = &rest[length..];
        } else {
            plain.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    if !plain.is_empty() {
        spans.push(span(plain, Is::Plain));
    }
    spans
}

/// How long the string literal `text` opens with is, its quotes included.
fn string(text: &str) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return Some(at + 1),
            _ => {}
        }
    }
    None
}

/// A call as rustfmt lays it out, from the one line `stringify!` gives.
pub fn layout(call: &str) -> String {
    let Ok(file) = syn::parse_file(&format!("fn entry() {{\n{call}\n}}")) else {
        return call.to_owned();
    };
    let written = prettyplease::unparse(&file);
    let body = written
        .strip_prefix("fn entry() {\n")
        .and_then(|body| body.strip_suffix("}\n"))
        .unwrap_or(&written);
    let lines: Vec<&str> = body
        .lines()
        .map(|line| line.strip_prefix("    ").unwrap_or(line))
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(prose: &Prose) -> String {
        prose.iter().map(|span| span.text.as_str()).collect()
    }

    #[test]
    fn a_doc_comment_reads_as_its_words_with_its_links_resolved() {
        let read = inline(
            "Asks in the page's [`Confirm`](crate::Confirm), as [`post`](Self::post) does; `&str` [sic].",
        );
        assert_eq!(
            words(&read),
            "Asks in the page's Confirm, as post does; &str [sic]."
        );
        assert_eq!(read[1].is, Is::Component("Confirm".to_owned()));
        assert_eq!(read[3].is, Is::Code);
    }

    #[test]
    fn highlighting_loses_no_character() {
        for source in [
            r#"kit::Button::primary("say \"hi\"").post("/x") // a comment"#,
            "{# a comment #}\n{% if x %}<a href=\"{{ url }}\">kōan's — \"unclosed</a>",
        ] {
            assert_eq!(words(&code(source)), source);
        }
    }

    #[test]
    fn a_long_call_is_laid_out_one_prop_to_a_line() {
        let call = r#"kit::Field::password("token", "api token").placeholder("paste the token").hint("Stored sealed; the gateway never shows it again.")"#;
        assert!(layout(call).lines().count() > 2, "{}", layout(call));
        assert_eq!(layout("kit::Spinner::new()"), "kit::Spinner::new()");
    }
}
