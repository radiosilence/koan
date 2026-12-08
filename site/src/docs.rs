//! The documentation pages: the markdown in the repository's `docs/`, and the
//! changelog, rendered as pages at `/docs/<name>/`.
//!
//! The markdown is written to read on GitHub as well: one `# Title` heading,
//! links between files by relative path, and pictures as paths into
//! `site/public/`. Here the title belongs to the template, each file is a page
//! named after it, and a picture is the published asset.

use std::path::Path;
use std::process::Command;

use anyhow::{Context as _, bail};
use comrak::nodes::{NodeHtmlBlock, NodeValue};
use comrak::{Anchorizer, Arena, Options, format_html, parse_document};
use sando::Assets;
use syntect::html::{ClassStyle, ClassedHTMLGenerator};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

/// Section and source, in the order the sidebar lists them. A file in `docs/`
/// that is not listed here is not published.
const PAGES: &[(&str, &str)] = &[
    ("Start", "docs/getting-started.md"),
    ("Start", "docs/guide/migrating-from-navidrome.md"),
    ("Server", "docs/guide/headless-server.md"),
    ("Server", "docs/guide/sharing-your-mac.md"),
    ("Server", "docs/guide/authentication.md"),
    ("Server", "docs/guide/push.md"),
    ("Server", "docs/guide/remote-servers.md"),
    ("Library", "docs/guide/file-organization.md"),
    ("Library", "docs/guide/smart-playlists.md"),
    ("Library", "docs/format-strings.md"),
    ("Library", "docs/recipes/cache-management.md"),
    ("Playback", "docs/guide/terminal-ui.md"),
    ("Playback", "docs/guide/desktop.md"),
    ("Playback", "docs/guide/devices.md"),
    ("Playback", "docs/guide/apple-tv.md"),
    ("Playback", "docs/guide/android.md"),
    ("Playback", "docs/guide/shuffle-and-repeat.md"),
    ("Playback", "docs/guide/dsp.md"),
    ("Playback", "docs/guide/headphone-eq.md"),
    ("Automation", "docs/guide/mcp-integration.md"),
    ("Automation", "docs/guide/graphql-api.md"),
    ("Reference", "docs/reference/configuration.md"),
    ("Reference", "docs/reference/cli.md"),
    ("Reference", "docs/reference/keybindings.md"),
    ("Reference", "docs/recipes/troubleshooting.md"),
    ("Reference", "CHANGELOG.md"),
    ("koan-kit", "docs/guide/koan-kit.md"),
    ("koan-kit", "docs/reference/koan-kit-api.md"),
    ("Protocol", "docs/reference/protocol/protocol.md"),
    ("Protocol", "docs/reference/protocol/link-protocol.md"),
    ("Protocol", "docs/reference/protocol/nearby-protocol.md"),
    ("Protocol", "docs/reference/protocol/pairing-and-invites.md"),
    ("Protocol", "docs/reference/protocol/server-extensions.md"),
    ("Protocol", "docs/reference/protocol/push-relay.md"),
];

pub struct Section {
    pub name: &'static str,
    pub pages: Vec<Entry>,
}

pub struct Entry {
    pub slug: String,
    pub title: String,
}

/// One rendered page.
pub struct Doc {
    pub slug: String,
    pub title: String,
    /// The second-level headings, by id, for the page's contents.
    pub toc: Vec<(String, String)>,
    pub body: String,
}

/// Every page and the sidebar, read from the repository at `root`.
pub fn render(root: &Path, assets: &Assets) -> anyhow::Result<(Vec<Section>, Vec<Doc>)> {
    let highlighter = Highlighter {
        syntaxes: two_face::syntax::extra_newlines(),
    };
    let public = root.join("site/public");
    let mut sections: Vec<Section> = Vec::new();
    let mut docs = Vec::new();
    for &(section, source) in PAGES {
        let markdown = if source == "CHANGELOG.md" {
            changelog(root)?
        } else {
            std::fs::read_to_string(root.join(source))
                .with_context(|| format!("reading {source}"))?
        };
        let doc = page(slug(source), &markdown, assets, &public, &highlighter)
            .with_context(|| format!("rendering {source}"))?;
        let entry = Entry {
            slug: doc.slug.clone(),
            title: doc.title.clone(),
        };
        match sections.last_mut() {
            Some(last) if last.name == section => last.pages.push(entry),
            _ => sections.push(Section {
                name: section,
                pages: vec![entry],
            }),
        }
        docs.push(doc);
    }
    Ok((sections, docs))
}

/// The changelog as the next release would write it, unreleased entries
/// included, from koan's own generator.
fn changelog(root: &Path) -> anyhow::Result<String> {
    let output = Command::new("python3")
        .arg(root.join("mise-tasks/changelog/_default"))
        .arg("--stdout")
        .current_dir(root)
        .output()
        .context("running mise-tasks/changelog/_default")?;
    if !output.status.success() {
        bail!(
            "mise-tasks/changelog/_default failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8(output.stdout).context("the changelog is not UTF-8")
}

fn slug(source: &str) -> String {
    Path::new(source)
        .file_stem()
        .map_or_else(String::new, |stem| stem.to_string_lossy().to_lowercase())
}

fn page(
    slug: String,
    markdown: &str,
    assets: &Assets,
    public: &Path,
    highlighter: &Highlighter,
) -> anyhow::Result<Doc> {
    let mut options = Options::default();
    options.extension.table = true;
    options.extension.strikethrough = true;
    options.extension.autolink = true;
    options.extension.tasklist = true;
    options.extension.footnotes = true;
    // The markdown is the repository's own, and some of it is HTML.
    options.render.r#unsafe = true;

    let arena = Arena::new();
    let root = parse_document(&arena, markdown, &options);

    let mut title = String::new();
    if let Some(first) = root.first_child()
        && matches!(first.data().value, NodeValue::Heading(ref h) if h.level == 1)
    {
        title = first.collect_text();
        first.detach();
    }
    if title.is_empty() {
        bail!("no `# Title` heading at the top");
    }

    let mut ids = Vec::new();
    let mut toc = Vec::new();
    let mut anchors = Anchorizer::new();
    for node in root.descendants() {
        let level = match node.data().value {
            NodeValue::Heading(ref heading) => Some(heading.level),
            _ => None,
        };
        if let Some(level) = level {
            let text = node.collect_text();
            let id = anchors.anchorize(&text);
            if level == 2 {
                toc.push((id.clone(), text));
            }
            ids.push(id);
            continue;
        }
        let mut data = node.data_mut();
        match &mut data.value {
            NodeValue::Link(link) => link.url = link_target(&link.url),
            NodeValue::Image(image) => {
                if let Some((_, name)) = image.url.split_once("site/public/") {
                    // `href` panics on a name it has not published; say which picture instead.
                    if !public.join(name).is_file() {
                        bail!("a picture that is not in site/public: {}", image.url);
                    }
                    image.url = assets.href(name);
                }
            }
            NodeValue::CodeBlock(block) => {
                let html = highlighter.block(&block.info, &block.literal)?;
                data.value = NodeValue::HtmlBlock(NodeHtmlBlock::new(html));
            }
            _ => {}
        }
    }

    let mut html = String::new();
    format_html(root, &options, &mut html).context("writing the HTML")?;
    Ok(Doc {
        slug,
        title,
        toc,
        body: with_ids(&html, &ids)?,
    })
}

/// A link to another markdown file becomes a link to its page; anything
/// with a scheme is left as written.
fn link_target(url: &str) -> String {
    let has_scheme = url.split_once(':').is_some_and(|(scheme, _)| {
        scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    if has_scheme {
        return url.to_owned();
    }
    let (path, anchor) = match url.find('#') {
        Some(at) => url.split_at(at),
        None => (url, ""),
    };
    match path.strip_suffix(".md") {
        Some(file) => {
            let name = file.rsplit('/').next().unwrap_or(file).to_lowercase();
            format!("/docs/{name}/{anchor}")
        }
        None => url.to_owned(),
    }
}

/// Gives each heading its id, in document order. The renderer writes a
/// heading as a bare `<hN>` and code is escaped, so each such tag is one,
/// unless the markdown holds a heading as raw HTML: then the counts differ
/// and every id after it would be wrong, so that fails instead.
fn with_ids(html: &str, ids: &[String]) -> anyhow::Result<String> {
    let mut out = String::with_capacity(html.len() + ids.len() * 24);
    let mut found = 0;
    let expected = ids.len();
    let mut ids = ids.iter();
    let mut rest = html;
    while let Some(at) = rest.find("<h") {
        let tag = &rest[at..];
        let bytes = tag.as_bytes();
        let heading = bytes.len() > 3 && (b'1'..=b'6').contains(&bytes[2]) && bytes[3] == b'>';
        out.push_str(&rest[..at]);
        found += usize::from(heading);
        if heading && let Some(id) = ids.next() {
            out.push_str(&tag[..3]);
            out.push_str(" id=\"");
            out.push_str(id);
            out.push_str("\">");
            rest = &tag[4..];
        } else {
            out.push_str("<h");
            rest = &tag[2..];
        }
    }
    out.push_str(rest);
    if found != expected {
        bail!("a heading written as raw HTML; write it as markdown");
    }
    Ok(out)
}

struct Highlighter {
    syntaxes: SyntaxSet,
}

impl Highlighter {
    /// A code block, its tokens marked by their scopes as `hl-` classes.
    fn block(&self, info: &str, code: &str) -> anyhow::Result<String> {
        let language = info.split_whitespace().next().unwrap_or("");
        let syntax = (!language.is_empty())
            .then(|| self.syntaxes.find_syntax_by_token(language))
            .flatten()
            .unwrap_or_else(|| self.syntaxes.find_syntax_plain_text());
        let mut generator = ClassedHTMLGenerator::new_with_class_style(
            syntax,
            &self.syntaxes,
            ClassStyle::SpacedPrefixed { prefix: "hl-" },
        );
        for line in LinesWithEndings::from(code) {
            generator
                .parse_html_for_line_which_includes_newline(line)
                .with_context(|| format!("highlighting {language}"))?;
        }
        Ok(format!(
            "<pre class=\"code\"><code>{}</code></pre>\n",
            generator.finalize()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_to_markdown_files_become_pages() {
        assert_eq!(link_target("../guide/dsp.md#eq"), "/docs/dsp/#eq");
        assert_eq!(link_target("CHANGELOG.md"), "/docs/changelog/");
        assert_eq!(link_target("https://x.org/a.md"), "https://x.org/a.md");
        assert_eq!(link_target("#here"), "#here");
    }

    #[test]
    fn headings_get_their_ids_in_order() {
        let html = "<h2>A</h2>\n<p>x<hr></p><h3>B</h3>";
        assert_eq!(
            with_ids(html, &["a".into(), "b".into()]).expect("ids"),
            "<h2 id=\"a\">A</h2>\n<p>x<hr></p><h3 id=\"b\">B</h3>"
        );
        assert!(with_ids("<h2>raw</h2>", &[]).is_err());
    }
}
