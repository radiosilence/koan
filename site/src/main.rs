//! koan.rocks. Every page is rendered once at startup, from the templates and
//! the repository's `docs/`, and served from memory; `sdo build` crawls the
//! result into `dist/`. Under `sdo dev` a change to anything it reads
//! restarts it, so there is nothing to re-read while running.

mod docs;

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context as _, bail};
use askama::Template;
use axum::Router;
use axum::response::Html;
use axum::routing::get;
use sando::Assets;

sando::include_config!();

#[derive(Template)]
#[template(path = "index.html")]
struct Index<'a> {
    assets: &'a Assets,
}

#[derive(Template)]
#[template(path = "compare.html")]
struct Compare<'a> {
    assets: &'a Assets,
}

#[derive(Template)]
#[template(path = "privacy.html")]
struct Privacy<'a> {
    assets: &'a Assets,
}

#[derive(Template)]
#[template(path = "join.html")]
struct Join<'a> {
    assets: &'a Assets,
}

#[derive(Template)]
#[template(path = "pair.html")]
struct Pair<'a> {
    assets: &'a Assets,
}

#[derive(Template)]
#[template(path = "docs.html")]
struct DocPage<'a> {
    assets: &'a Assets,
    sections: &'a [docs::Section],
    /// The page's name, matched against the sidebar's to mark it current.
    slug: &'a str,
    canonical: String,
    title: &'a str,
    toc: &'a [(String, String)],
    body: &'a str,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let assets = Assets::from_env()?;
    // The repository the site is in, for docs/, the changelog and the web kit's storybook.
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let pages = pages(&repo, &assets)?;
    check_anchors(&pages)?;

    let mut app = Router::new().route("/healthz", get(|| async { "ok" }));
    for (path, html) in pages {
        app = app.route(&path, get(move || async move { Html(html) }));
    }
    let app = app.fallback_service(assets.service());

    axum::serve(sando::listener().await?, app)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

/// Every page, by path.
fn pages(repo: &Path, assets: &Assets) -> anyhow::Result<BTreeMap<String, String>> {
    let mut pages = BTreeMap::new();
    pages.insert("/".to_owned(), Index { assets }.render()?);
    pages.insert("/compare/".to_owned(), Compare { assets }.render()?);
    pages.insert("/privacy/".to_owned(), Privacy { assets }.render()?);
    pages.insert("/join/".to_owned(), Join { assets }.render()?);
    pages.insert("/pair/".to_owned(), Pair { assets }.render()?);
    pages.extend(storybook(repo, assets)?);

    let (sections, rendered) = docs::render(repo, assets)?;
    let index = docs::Doc {
        slug: String::new(),
        title: "Documentation".to_owned(),
        toc: Vec::new(),
        body: String::new(),
    };
    for doc in rendered.iter().chain([&index]) {
        let path = match doc.slug.as_str() {
            "" => "/docs/".to_owned(),
            slug => format!("/docs/{slug}/"),
        };
        let page = DocPage {
            assets,
            sections: &sections,
            slug: &doc.slug,
            canonical: format!("{ORIGIN}{path}"),
            title: &doc.title,
            toc: &doc.toc,
            body: &doc.body,
        };
        pages.insert(path, page.render()?);
    }
    Ok(pages)
}

/// The web kit's storybook as the kit generates it, with its stylesheet and
/// font at their published names. It is published under `ui/` and links its
/// pages and assets relatively, so it works at koan.rocks/ui/ and at
/// kit.koan.rocks, which serves this directory as its root.
fn storybook(repo: &Path, assets: &Assets) -> anyhow::Result<Vec<(String, String)>> {
    let dir = repo.join("koan-kit-web/storybook");
    let page = |file: &Path, path: &str, root: &str| -> anyhow::Result<(String, String)> {
        let mut html =
            std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
        for name in ["out.css", "geist-mono.woff2"] {
            let published = assets.href(&format!("ui/{name}"));
            let published = published.trim_start_matches("/ui/");
            html = replace_href(
                &html,
                &format!("{root}{name}"),
                &format!("{root}{published}"),
            )?;
        }
        Ok((path.to_owned(), html))
    };
    let mut pages = vec![page(&dir.join("index.html"), "/ui/", "")?];
    for entry in std::fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let file = entry.path().join("index.html");
        if file.is_file() {
            let path = format!("/ui/{}/", entry.file_name().display());
            pages.push(page(&file, &path, "../")?);
        }
    }
    Ok(pages)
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

/// A link to a heading that a page does not have is a typo, or a heading
/// renamed under it. A crawl finds a missing page, but not a missing anchor.
fn check_anchors(pages: &BTreeMap<String, String>) -> anyhow::Result<()> {
    let mut dead = Vec::new();
    for (from, html) in pages {
        for link in attribute_values(html, "href=\"") {
            let Some((path, anchor)) = link.split_once('#') else {
                continue;
            };
            if anchor.is_empty() {
                continue;
            }
            // The site's own absolute URLs, and paths without their trailing slash, name the same page.
            let path = path.strip_prefix(ORIGIN).unwrap_or(path);
            let path = if path.is_empty() { from.as_str() } else { path };
            let Some(target) = pages
                .get(path)
                .or_else(|| pages.get(&format!("{}/", path.trim_end_matches('/'))))
            else {
                continue;
            };
            if !target.contains(&format!("id=\"{anchor}\"")) {
                dead.push(format!("{from}: {link}"));
            }
        }
    }
    if !dead.is_empty() {
        dead.sort();
        dead.dedup();
        bail!("links to headings that do not exist:\n{}", dead.join("\n"));
    }
    Ok(())
}

fn attribute_values<'a>(html: &'a str, prefix: &'a str) -> impl Iterator<Item = &'a str> {
    html.match_indices(prefix).filter_map(move |(at, _)| {
        let value = &html[at + prefix.len()..];
        value.find('"').map(|end| &value[..end])
    })
}

/// SIGINT or SIGTERM: `sdo build` ends the app with SIGINT once its crawl is
/// done.
async fn shutdown() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("installing a SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}
