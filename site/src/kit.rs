//! kit.koan.rocks, published under `ui/`: a page leading to the two kits, the kōan kit for web's storybook as that kit
//! generates it, and koan-kit's, drawn in the same pages. koan-kit's pictures and the code that drew each come from
//! `mise run kit:specimens`; its props from its source.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context as _, bail};
use askama::Template;
use koan_kit_web as kit;
use koan_kit_web::askama_datastar::Html;
use koan_kit_web::storybook::{
    Arranged, Book, COUNTERPARTS, Component, Entry, PAGES, Source, anchor,
};
use sando::Assets;

use crate::gpui::{MOVING, UNDRAWN};

/// A picture's own margin hangs outside the column, so what it shows lines up with the text.
const HUNG: &str = "-m-1 block h-auto max-w-[calc(100%+0.5rem)]";

/// A picture inside a frame.
const FRAMED: &str = "block h-auto max-w-full p-6";

/// Where the pictures are, within the published assets.
const PICTURES: &str = "ui/gpui";

#[derive(Template)]
#[template(path = "kit/index.html")]
struct Index {
    head: Html,
    kits: [Kit; 2],
}

/// One of the kits, on the page that leads to both.
struct Kit {
    name: &'static str,
    href: &'static str,
    about: &'static str,
    drawn: Html,
    code: &'static str,
    arranged: Vec<Arranged>,
}

impl Kit {
    /// Its pages by group, each with its address from the kit's first.
    fn pages(&self) -> Vec<(&str, Vec<(&str, String)>)> {
        let mut groups: Vec<(&str, Vec<(&str, String)>)> = Vec::new();
        for page in &self.arranged {
            let href = if page.slug.is_empty() {
                String::new()
            } else {
                format!("{}/", page.slug)
            };
            match groups.last_mut() {
                Some((group, pages)) if *group == page.group => pages.push((page.title, href)),
                _ => groups.push((page.group, vec![(page.title, href)])),
            }
        }
        groups
    }
}

#[derive(Template)]
#[template(path = "kit/web.html")]
struct Web;

#[derive(Template)]
#[template(path = "kit/about.html")]
struct About;

#[derive(Template)]
#[template(path = "kit/picture.html")]
struct Picture<'a> {
    of: &'a str,
    dark: String,
    light: String,
    width: u32,
    height: u32,
    class: &'static str,
}

/// A specimen in the index `mise run kit:specimens` writes.
#[derive(serde::Deserialize)]
struct Specimen {
    of: String,
    image: String,
    code: String,
}

/// Every page, by path.
pub fn pages(repo: &Path, assets: &Assets) -> anyhow::Result<Vec<(String, String)>> {
    let specimens = specimens(repo)?;
    let picture = |of: &str, root: &str| -> anyhow::Result<Html> {
        let specimen = specimens
            .iter()
            .find(|specimen| specimen.of == of)
            .with_context(|| format!("no specimen of {of}"))?;
        picture(repo, assets, specimen, root, HUNG)
    };
    let index = Index {
        head: kit::Head::new("out.css").title("kōan kit").html(),
        kits: [
            Kit {
                name: "for web",
                href: "web/",
                about: "Askama components wired for Datastar, with the stylesheet that draws them, for pages a Rust server renders.",
                drawn: Html::render(&Web)?,
                code: "{{ kit::Button::primary(\"save\").post(\"/settings\") }}",
                arranged: PAGES.to_vec(),
            },
            Kit {
                name: "for GPUI",
                href: "gpui/",
                about: "A theme and components for native apps on macOS, Linux and iOS, drawn on the GPU.",
                drawn: picture("Stack", "")?,
                code: "Button::new(\"save\", ButtonKind::Prominent).label(\"Save\")",
                arranged: crate::gpui::pages(""),
            },
        ],
    };
    let mut pages = vec![(
        "/ui/".to_owned(),
        publish(&index.render()?, assets, "", "")?,
    )];

    let web = repo.join("koan-kit-web/storybook");
    for (slug, html) in written(&web)? {
        let (path, root) = place("web", &slug);
        pages.push((path, publish(&html, assets, root, &format!("{root}../"))?));
    }
    for (slug, html) in gpui(repo, assets, &specimens)?.pages(false) {
        let (path, root) = place("gpui", slug);
        pages.push((
            path,
            publish(html.as_str(), assets, root, &format!("{root}../"))?,
        ));
    }
    Ok(pages)
}

/// The address of a kit's page, and the way back from it to the kit's first.
fn place(kit: &str, slug: &str) -> (String, &'static str) {
    if slug.is_empty() {
        (format!("/ui/{kit}/"), "")
    } else {
        (format!("/ui/{kit}/{slug}/"), "../")
    }
}

/// The pages the kōan kit for web has generated, by slug.
fn written(dir: &Path) -> anyhow::Result<Vec<(String, String)>> {
    let read = |file: &Path| {
        std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))
    };
    let mut pages = vec![(String::new(), read(&dir.join("index.html"))?)];
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let file = entry.path().join("index.html");
        if file.is_file() {
            pages.push((entry.file_name().display().to_string(), read(&file)?));
        }
    }
    Ok(pages)
}

/// The page of the kōan kit for web's storybook that shows `component`.
fn web_page(repo: &Path, component: &str) -> anyhow::Result<String> {
    let section = format!("<section id=\"{}\"", anchor(component));
    written(&repo.join("koan-kit-web/storybook"))?
        .into_iter()
        .find(|(_, html)| html.contains(&section))
        .map(|(slug, _)| slug)
        .with_context(|| format!("no page of the web kit's storybook shows {component}"))
}

/// The page with its stylesheet and font at their published names, beside the first page of the site: it links them
/// from `root`, and they are at `up`.
fn publish(html: &str, assets: &Assets, root: &str, up: &str) -> anyhow::Result<String> {
    let mut html = html.to_owned();
    for name in ["out.css", "geist-mono.woff2"] {
        let published = assets.href(&format!("ui/{name}"));
        let published = published.trim_start_matches("/ui/");
        html = replace_href(&html, &format!("{root}{name}"), &format!("{up}{published}"))?;
    }
    Ok(html)
}

/// Replaces the one `href` that starts with `name`, query and all.
fn replace_href(html: &str, name: &str, with: &str) -> anyhow::Result<String> {
    let needle = format!("href=\"{name}");
    let Some(start) = html.find(&needle) else {
        bail!("the storybook no longer links {name}");
    };
    let value = start + "href=\"".len();
    let end = value
        + html[value..]
            .find('"')
            .context("an unterminated href in the storybook")?;
    Ok(format!("{}{with}{}", &html[..value], &html[end..]))
}

fn specimens(repo: &Path) -> anyhow::Result<Vec<Specimen>> {
    let file = repo.join("site/kit/specimens.json");
    let text =
        std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
    Ok(serde_json::from_str(&text)?)
}

/// The picture of a specimen for a page whose way back to the site's first is `up`, at half its pixels.
fn picture(
    repo: &Path,
    assets: &Assets,
    specimen: &Specimen,
    up: &str,
    class: &'static str,
) -> anyhow::Result<Html> {
    let file = |scheme: &str| format!("{PICTURES}/{}-{scheme}.webp", specimen.image);
    let light = repo.join("site/public").join(file("light"));
    let size = imagesize::size(&light).with_context(|| format!("reading {}", light.display()))?;
    let href = |scheme: &str| {
        let published = assets.href(&file(scheme));
        format!("{up}{}", published.trim_start_matches("/ui/"))
    };
    Ok(Html::render(&Picture {
        of: &specimen.of,
        dark: href("dark"),
        light: href("light"),
        width: u32::try_from(size.width / 2)?,
        height: u32::try_from(size.height / 2)?,
        class,
    })?)
}

/// koan-kit's modules, each a path and its Rust: the components, then the theme.
fn modules(source: &Path) -> anyhow::Result<Vec<(String, String)>> {
    let mut modules = Vec::new();
    for dir in [
        "components",
        "components/chart",
        "components/field",
        "theme",
        "theme/icons",
    ] {
        let mut files = std::fs::read_dir(source.join(dir))?
            .map(|entry| Ok(entry?.path()))
            .collect::<std::io::Result<Vec<_>>>()?;
        // In one order on every machine.
        files.sort();
        for file in files {
            // Not the icons' names, which the page of icons shows as they are drawn.
            if file.extension().is_some_and(|kind| kind == "rs") && !file.ends_with("glyphs.rs") {
                let source = std::fs::read_to_string(&file)?;
                modules.push((file.display().to_string(), source));
            }
        }
    }
    Ok(modules)
}

/// koan-kit's storybook.
fn gpui(repo: &Path, assets: &Assets, specimens: &[Specimen]) -> anyhow::Result<Book> {
    let source = repo.join("crates/koan-kit/src");
    let modules = modules(&source)?;
    let entries = |name: &str| -> anyhow::Result<Vec<Entry>> {
        specimens
            .iter()
            .filter(|specimen| specimen.of == name)
            .map(|specimen| {
                let file = repo
                    .join("site/public")
                    .join(PICTURES)
                    .join(format!("{}-light.webp", specimen.image));
                // Beside its code where it fits there, or over it.
                let wide = imagesize::size(&file)?.width > 720;
                let picture = picture(repo, assets, specimen, "../../", HUNG)?;
                Ok(Entry::picture(&specimen.code, picture, wide))
            })
            .collect()
    };
    let first_window =
        std::fs::read_to_string(repo.join("crates/koan-kit/examples/first_window.rs"))?;
    let code: Vec<&str> = first_window
        .lines()
        .skip_while(|line| line.starts_with("//!") || line.is_empty())
        .collect();
    let pages = crate::gpui::pages(&(code.join("\n") + "\n"));
    let mut components = Vec::new();
    for name in pages.iter().flat_map(|page| page.components) {
        let entries = entries(name)?;
        if entries.is_empty() && !UNDRAWN.contains(name) && !MOVING.contains(name) {
            bail!("no specimen of {name}: add one, then `mise run kit:specimens`");
        }
        components.push(Component::new(name, entries));
    }
    let mut counterparts = BTreeMap::new();
    for (theirs, page, name) in COUNTERPARTS {
        if !pages
            .iter()
            .any(|each| each.slug == *page && each.components.contains(name))
        {
            bail!("the web kit links {name} at gpui/{page}/, which does not show it");
        }
        let on = web_page(repo, theirs)?;
        counterparts.insert(
            *name,
            (
                format!("{theirs} for web"),
                format!("https://kit.koan.rocks/web/{on}/#{}", anchor(theirs)),
            ),
        );
    }
    for specimen in specimens {
        if !pages
            .iter()
            .any(|page| page.components.contains(&specimen.of.as_str()))
        {
            bail!("no page of koan-kit's storybook shows {}", specimen.of);
        }
    }
    let sample = specimens
        .iter()
        .find(|specimen| specimen.of == "Page")
        .context("no specimen of Page")?;
    Ok(Book {
        name: "kōan kit for GPUI",
        release: kit::Release::new("koan-kit", version(repo)?, SOURCE)
            .notes("https://koan.rocks/docs/changelog/"),
        links: vec![("web", "https://kit.koan.rocks/web/"), ("github", SOURCE)],
        description: "The kōan kit for GPUI: every component with the Rust that draws it, its constructors and its props.",
        about: Html::render(&About)?,
        sample: Entry::picture(
            &sample.code,
            picture(repo, assets, sample, "../", FRAMED)?,
            true,
        ),
        pages,
        components,
        counterparts,
        glyphs: glyphs(&std::fs::read_to_string(
            source.join("theme/icons/glyphs.rs"),
        )?)?,
        source: Source::read(
            modules
                .iter()
                .map(|(name, source)| (name.as_str(), source.as_str())),
        ),
    })
}

/// Where koan-kit's source is.
const SOURCE: &str = "https://github.com/radiosilence/koan/tree/main/crates/koan-kit";

/// koan-kit's version, which is the workspace's.
fn version(repo: &Path) -> anyhow::Result<String> {
    let text = std::fs::read_to_string(repo.join("Cargo.toml"))?;
    text.lines()
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .map(str::to_owned)
        .context("the workspace's version")
}

/// Each icon as koan-kit names it. The set is the web kit's, whose drawings these are.
fn glyphs(source: &str) -> anyhow::Result<Vec<(Html, String)>> {
    let named: Vec<(Html, String)> = source
        .lines()
        .filter_map(|line| {
            let (icon, drawing) = line.trim().strip_prefix("Icon::")?.split_once(" => &")?;
            Some((icon, drawing.trim_end_matches(',')))
        })
        .map(|(icon, drawing)| {
            let name = drawing.to_lowercase().replace('_', "-");
            let glyph = kit::icon::ALL
                .iter()
                .find(|glyph| glyph.name == name)
                .with_context(|| format!("the web kit has no {name}, which {icon} draws"))?;
            Ok((glyph.svg(24).html(), icon.to_owned()))
        })
        .collect::<anyhow::Result<_>>()?;
    if named.is_empty() {
        bail!("koan-kit's icons are no longer named as they were");
    }
    Ok(named)
}
