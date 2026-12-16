//! The reference for the kit: every component in every state, each with the call that drew it, the markup an app
//! receives and its contract.
//!
//! kit.koan.rocks is this module's [`pages`], written under `storybook/` by
//! `cargo run -p koan-kit-web --example storybook --features storybook`, and a test fails when a file is stale. Nothing
//! on it is a copy: an example's code is taken from the code itself by `stringify!`, a component's props from its source
//! ([`contract`]), the colours and sizes from `tokens.css` ([`tokens`]). What is stated by hand, which pieces of the shell
//! a component relies on and what its requests are answered with ([`stories`]), is tested against its markup.
//!
//! The pages are static there, with no Datastar, since a static site ships none (§8). `--serve` runs them with Datastar
//! and stub handlers, so a busy button, a question, a preview and a live search can be tried.

mod contract;
mod prose;
mod stories;
mod tokens;

use std::collections::BTreeMap;

use askama::Template;
use askama_datastar::Html;

use crate as kit;
use crate::attrs::render;
use contract::{Api, Method, Piece};
use prose::{Is, Prose};

/// When the storybook's transfers were measured: a fixed instant, so the generated pages are the same every time.
const STORY_AT: i64 = 1_795_791_315_000;

/// One thing drawn, and the code that drew it.
struct Entry {
    /// The call, or the template.
    pub code: String,
    /// What it drew: nothing for a component that is only placed.
    pub html: Html,
    /// Drawn over its code rather than beside it.
    pub wide: bool,
}

/// The template of some [`Prose`], its components linked to where the storybook shows them.
#[derive(Template)]
#[template(path = "storybook/prose.html")]
struct Words<'a> {
    prose: &'a Prose,
    places: &'a Places,
}

/// Where each component is shown, for links from a page at `root`.
struct Places {
    root: &'static str,
    slugs: BTreeMap<&'static str, &'static str>,
}

impl Places {
    fn words(&self, prose: &Prose) -> Html {
        render(&Words {
            prose,
            places: self,
        })
    }

    fn href(&self, component: &str) -> Option<String> {
        let slug = self.slugs.get(component)?;
        Some(format!("{}{slug}/#{component}", self.root))
    }

    fn method(&self, of: &str, method: &Method) -> Line {
        Line {
            id: format!("{of}.{}", method.name),
            term: method.signature.clone(),
            said: method.doc.iter().map(|doc| self.words(doc)).collect(),
            refuses: method.refuses.iter().map(|doc| self.words(doc)).collect(),
        }
    }

    fn methods(&self, of: &str, methods: &[Method]) -> Vec<Line> {
        methods
            .iter()
            .map(|method| self.method(of, method))
            .collect()
    }

    fn example(&self, entry: &Entry, live: bool, at: &str) -> Example {
        Example {
            code: self.words(&prose::code(&entry.code)),
            markup: entry.html.as_str().trim().to_owned(),
            html: if live {
                entry.html.clone()
            } else {
                at_rest(&entry.html, at)
            },
            wide: entry.wide,
            asks: entry.html.as_str().contains("/stub/"),
        }
    }
}

/// An example's markup for the static pages, where nothing answers `/stub/…`: a link to one stays on the page, and a
/// form sending to one is a dialog's, which outside a dialog checks its fields and goes nowhere.
fn at_rest(html: &Html, at: &str) -> Html {
    let mut out = String::new();
    let mut rest = html.as_str();
    while let Some(found) = rest.find("href=\"/stub/") {
        let value = found + "href=\"".len();
        let end = value + rest[value..].find('"').unwrap_or(0);
        out.push_str(&rest[..value]);
        out.push('#');
        out.push_str(at);
        rest = &rest[end..];
    }
    out.push_str(rest);
    if out.contains("action=\"/stub/") {
        out = out
            .replace("method=\"post\"", "method=\"dialog\"")
            .replace("method=\"get\"", "method=\"dialog\"");
    }
    Html::trusted(out)
}

/// A method in a contract: its signature, what it does and what it panics on.
struct Line {
    /// `Button.post`, which a link to it names.
    id: String,
    term: String,
    said: Vec<Html>,
    refuses: Vec<Html>,
}

/// A piece of the shell a component relies on.
struct Reliance {
    name: &'static str,
    by: &'static [&'static str],
}

/// A request a component makes.
struct Request {
    by: &'static str,
    sends: Html,
    answer: Html,
}

/// A component's contract as the page writes it.
struct Contract {
    about: Vec<Html>,
    reliances: Vec<Reliance>,
    requests: Vec<Request>,
    answers: Vec<Line>,
    makes: Vec<Line>,
    props: Vec<Line>,
    wraps: bool,
}

/// An example as the page draws it.
struct Example {
    code: Html,
    markup: String,
    html: Html,
    wide: bool,
    asks: bool,
}

/// A component as the page draws it.
struct Shown {
    name: &'static str,
    /// Its id: its name, hyphenated.
    anchor: String,
    contract: Option<Contract>,
    examples: Vec<Example>,
}

impl Shown {
    fn new(
        component: &stories::Component,
        apis: &BTreeMap<String, Api>,
        places: &Places,
        live: bool,
    ) -> Self {
        Self {
            name: component.name,
            anchor: component.name.replace(' ', "-"),
            contract: apis.get(component.name).map(|api| Contract {
                about: api.doc.iter().map(|doc| places.words(doc)).collect(),
                reliances: component
                    .needs
                    .iter()
                    .map(|need| Reliance {
                        name: need.piece.name(),
                        by: need.by,
                    })
                    .collect(),
                requests: component
                    .asks
                    .iter()
                    .map(|ask| Request {
                        by: ask.by,
                        sends: places.words(&prose::inline(ask.sends)),
                        answer: places.words(&prose::inline(ask.answer)),
                    })
                    .collect(),
                answers: places.methods(component.name, &api.answers),
                makes: places.methods(component.name, &api.makes),
                props: places.methods(component.name, &api.props),
                wraps: api.wraps,
            }),
            examples: component
                .entries
                .iter()
                .map(|entry| places.example(entry, live, component.name))
                .collect(),
        }
    }
}

/// What every page of the storybook has: its head, the bar with its tabs, and the pieces the shell holds once.
struct Shell {
    head: Html,
    bar: Html,
    footer: Html,
    confirm: Html,
    flash: Html,
    navigation: Html,
    clock: kit::ServerClock,
    live: bool,
}

/// Where the kit's source is.
const SOURCE: &str = "https://github.com/radiosilence/koan/tree/main/koan-kit-web";

impl Shell {
    fn new(slug: &str, root: &'static str, live: bool) -> Self {
        let title = if slug.is_empty() {
            "kōan web kit".to_owned()
        } else {
            format!("{slug} · kōan web kit")
        };
        let css = format!("{root}out.css");
        let head = kit::Head::new(&css).title(title);
        let head = if live {
            head.datastar("/datastar.js")
        } else {
            head
        };
        let home = if root.is_empty() { "./" } else { root };
        let tabs = slugs().into_iter().map(|each| {
            let href = if each.is_empty() {
                home.to_owned()
            } else {
                format!("{root}{each}/")
            };
            let label = if each.is_empty() { "overview" } else { each };
            kit::Tab::new(label, href).current(each == slug)
        });
        let bar = kit::TopBar::new("kōan web kit", home).release(
            kit::Release::new("koan-kit-web", env!("CARGO_PKG_VERSION"), SOURCE)
                .notes("https://github.com/radiosilence/koan/blob/main/koan-kit-web/CHANGELOG.md"),
        );
        Self {
            head: head.html(),
            bar: render(&Bar {
                top: bar,
                tabs: kit::Tabs::new("pages").scrolls().tabs(tabs),
                source: SOURCE,
            }),
            footer: kit::Footer::new()
                .body(kit::Link::new(
                    "koan-kit is the same design for GPUI",
                    "https://koan.rocks/docs/guide/koan-kit/",
                ))
                .html(),
            confirm: kit::Confirm::new("cancel").html(),
            flash: kit::Flash::region()
                .failed("That did not work. Try again.")
                .unreachable("The storybook's server could not be reached.")
                .html(),
            navigation: kit::Navigation::new().html(),
            clock: kit::ServerClock(STORY_AT),
            live,
        }
    }
}

/// The bar over the storybook, which is the kit's own.
#[derive(Template)]
#[template(path = "storybook/bar.html")]
struct Bar<'a> {
    top: kit::TopBar<'a>,
    tabs: kit::Tabs<'a>,
    source: &'static str,
}

/// A piece of the shell, and the components that rely on it.
struct Held {
    name: &'static str,
    href: Option<String>,
    code: Html,
    without: Html,
    relied_on: Vec<(&'static str, Option<String>)>,
}

/// A page's components, for the index.
struct Listed {
    slug: &'static str,
    components: Vec<(&'static str, Option<String>, Html)>,
}

#[derive(Template)]
#[template(path = "storybook/overview.html")]
struct Overview {
    shell: Shell,
    sample: Example,
    listed: Vec<Listed>,
    held: Vec<Held>,
    types: Vec<(&'static str, Html)>,
    common: Vec<Line>,
}

#[derive(Template)]
#[template(path = "storybook/foundations.html")]
struct Foundations {
    shell: Shell,
    colours: Vec<tokens::Colour>,
    roles: Vec<tokens::Role>,
    measures: Vec<tokens::Measure>,
    containers: Vec<Example>,
}

#[derive(Template)]
#[template(path = "storybook/components.html")]
struct Components {
    shell: Shell,
    slug: &'static str,
    intro: &'static str,
    shown: Vec<Shown>,
}

impl Components {
    /// Whether anything on the page asks a server.
    fn asks(&self) -> bool {
        self.shown
            .iter()
            .flat_map(|shown| &shown.examples)
            .any(|example| example.asks)
    }
}

#[derive(Template)]
#[template(path = "storybook/icons.html")]
struct Icons {
    shell: Shell,
    icon: Shown,
    /// Each glyph drawn, with its constant's name.
    glyphs: Vec<(Html, String)>,
}

/// The types a prop takes, as a contract writes them.
const TYPES: &[(&str, &str)] = &[
    (
        "Text",
        "Words, escaped wherever they land: a string of any kind, a number, or an `Option` of one, where `None` and empty text are both absent.",
    ),
    (
        "Content",
        "Words, escaped, or markup: anything a `Text` takes, or another component.",
    ),
    (
        "Markup",
        "Markup alone: a component, a `wrap` block's content or a rendered template. No string converts into it, so a person's text cannot arrive here.",
    ),
    (
        "&'static str",
        "The program's own words, such as a signal's name or a Datastar expression. A value known at run time goes in `data` instead.",
    ),
    ("Flag", "A `bool`, by value or by reference."),
    (
        "Amount, Bytes",
        "A number of any kind, by value or by reference.",
    ),
    (
        "Epoch",
        "An instant, as an `i64` since the Unix epoch, by value or by reference.",
    ),
    ("Glyph", "One of the icon set: `kit::icon::HEART`."),
    ("Tone", "`Ok`, `Warn`, `Bad`, `Wait` or `Neutral`."),
];

/// The pages' slugs in the order of their tabs, the overview's empty.
fn slugs() -> Vec<&'static str> {
    let mut slugs = vec!["", "foundations"];
    slugs.extend(stories::pages().iter().map(|page| page.slug));
    slugs.push("icons");
    slugs
}

/// Every page of the storybook by its slug, the overview's empty: static, for kit.koan.rocks, or `live` with Datastar
/// from `/datastar.js` for `--serve`.
///
/// # Panics
///
/// Never: the pages hold components and markup, whose `Display` cannot fail, and read the crate's own source.
#[must_use]
pub fn pages(live: bool) -> Vec<(&'static str, Html)> {
    crate::action::repeat_serials();
    let pages = stories::pages();
    let apis = contract::read();
    let mut slugs: BTreeMap<&'static str, &'static str> = pages
        .iter()
        .flat_map(|page| {
            page.components
                .iter()
                .filter(|component| apis.contains_key(component.name))
                .map(|component| (component.name, page.slug))
        })
        .collect();
    slugs.insert("Icon", "icons");
    let top = Places { root: "", slugs };
    let mut written = vec![("", render(&overview(&pages, &apis, &top, live)))];
    let places = Places { root: "../", ..top };
    written.push((
        "foundations",
        render(&Foundations {
            shell: Shell::new("foundations", places.root, live),
            colours: tokens::colours(),
            roles: tokens::roles(),
            measures: tokens::measures(),
            containers: stories::containers()
                .iter()
                .map(|entry| places.example(entry, live, "containers"))
                .collect(),
        }),
    ));
    for page in &pages {
        let shown = page
            .components
            .iter()
            .map(|component| Shown::new(component, &apis, &places, live))
            .collect();
        written.push((
            page.slug,
            render(&Components {
                shell: Shell::new(page.slug, places.root, live),
                slug: page.slug,
                intro: page.intro,
                shown,
            }),
        ));
    }
    let icon = stories::Component {
        name: "Icon",
        needs: vec![],
        asks: vec![],
        entries: stories::icons(),
    };
    written.push((
        "icons",
        render(&Icons {
            shell: Shell::new("icons", places.root, live),
            icon: Shown::new(&icon, &apis, &places, live),
            glyphs: kit::icon::ALL
                .iter()
                .map(|glyph| {
                    (
                        glyph.svg(24).html(),
                        glyph.name.to_uppercase().replace('-', "_"),
                    )
                })
                .collect(),
        }),
    ));
    written
}

fn overview(
    pages: &[stories::Page],
    apis: &BTreeMap<String, Api>,
    places: &Places,
    live: bool,
) -> Overview {
    let relied_on = |piece: Piece| {
        pages
            .iter()
            .flat_map(|page| &page.components)
            .filter(|component| component.needs.iter().any(|need| need.piece == piece))
            .map(|component| (component.name, places.href(component.name)))
            .collect()
    };
    Overview {
        shell: Shell::new("", places.root, live),
        sample: places.example(&stories::sample(), live, "sample"),
        listed: pages
            .iter()
            .map(|page| Listed {
                slug: page.slug,
                components: page
                    .components
                    .iter()
                    .filter_map(|component| {
                        let lead = apis.get(component.name)?.doc.first()?;
                        Some((
                            component.name,
                            places.href(component.name),
                            places.words(&prose::first_sentence(lead)),
                        ))
                    })
                    .collect(),
            })
            .collect(),
        held: Piece::ALL
            .into_iter()
            .map(|piece| Held {
                name: piece.name(),
                href: places.href(piece.name()),
                code: places.words(&prose::code(piece.placed())),
                without: places.words(&prose::inline(piece.without())),
                relied_on: relied_on(piece),
            })
            .collect(),
        types: TYPES
            .iter()
            .map(|&(name, said)| (name, places.words(&prose::inline(said))))
            .collect(),
        common: places.methods("common", &apis[contract::COMMON].props),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// The class names kit.css and tokens.css give a rule.
    fn kit_classes() -> BTreeSet<String> {
        let css = [
            include_str!("../../kit.css"),
            include_str!("../../tokens.css"),
        ]
        .concat();
        let mut classes = BTreeSet::new();
        for line in css.lines() {
            let selector = line.trim();
            if selector.starts_with("@apply")
                || selector.starts_with("/*")
                || selector.starts_with('*')
            {
                continue;
            }
            let mut rest = selector;
            while let Some(at) = rest.find('.') {
                rest = &rest[at + 1..];
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                    .collect();
                if name.starts_with(|c: char| c.is_ascii_alphabetic()) {
                    classes.insert(name);
                }
            }
        }
        classes
    }

    /// Every class attribute's names in `html`.
    fn classes_in(html: &str) -> Vec<String> {
        let mut classes = Vec::new();
        let mut rest = html;
        while let Some(at) = rest.find(" class=\"") {
            rest = &rest[at + 8..];
            let end = rest.find('"').expect("class attributes are closed");
            classes.extend(rest[..end].split_whitespace().map(str::to_owned));
            rest = &rest[end..];
        }
        classes
    }

    fn components() -> Vec<stories::Component> {
        stories::pages()
            .into_iter()
            .flat_map(|page| page.components)
            .collect()
    }

    #[test]
    fn every_class_a_component_writes_has_a_rule_in_the_kit() {
        let kit = kit_classes();
        // Layout utilities the examples written as templates use, as an app's own would.
        let layout = [
            "flex-1",
            "grid",
            "grid-cols-1",
            "gap-4",
            "p-5",
            "h-9",
            "w-64",
        ];
        let entries = components()
            .into_iter()
            .flat_map(|component| component.entries)
            .chain(stories::containers())
            .chain([stories::sample()]);
        for entry in entries {
            for class in classes_in(entry.html.as_str()) {
                assert!(
                    kit.contains(&class) || layout.contains(&class.as_str()),
                    ".{class} has no rule in kit.css: {}",
                    entry.code
                );
            }
        }
    }

    #[test]
    fn every_component_is_shown() {
        let shown: BTreeSet<_> = components().iter().map(|c| c.name.to_owned()).collect();
        for (name, api) in contract::read() {
            // A component is a public type with a constructor. An import map is a value `Head` takes, and the rest are
            // the arguments of one.
            let aside = ["Choice", "ImportMap", "Icon", "Glyph"];
            if !api.makes.is_empty() && !aside.contains(&name.as_str()) {
                assert!(shown.contains(&name), "the storybook does not show {name}");
            }
        }
    }

    #[test]
    fn a_contract_names_only_what_the_component_has() {
        let apis = contract::read();
        for component in components() {
            let named = component
                .needs
                .iter()
                .flat_map(|need| need.by.iter().copied())
                .chain(component.asks.iter().map(|ask| ask.by));
            for name in named {
                let api = &apis[component.name];
                assert!(
                    api.methods().any(|method| method.name == name),
                    "{} has no {name}",
                    component.name
                );
            }
            for ask in &component.asks {
                for call in ask.answer.split("kit::").skip(1) {
                    let call: String = call.chars().take_while(|c| *c != '(').collect();
                    let (of, method) = call.split_once("::").expect("an answer names a method");
                    assert!(
                        apis.get(of)
                            .is_some_and(|api| api.methods().any(|m| m.name == method)),
                        "{}'s answer kit::{call} does not exist",
                        component.name
                    );
                }
            }
        }
    }

    /// What a component's markup relies on is what its contract says, over the examples that draw it and nothing else.
    #[test]
    fn a_contract_names_every_piece_of_the_shell_its_component_relies_on() {
        for component in components() {
            let own: Vec<_> = component
                .entries
                .iter()
                .filter(|entry| {
                    entry
                        .code
                        .starts_with(&format!("kit::{}::", component.name))
                        && !entry.html.is_empty()
                        && constructors(&entry.code) == 1
                })
                .collect();
            if own.is_empty() {
                continue;
            }
            let relied_on: BTreeSet<_> = Piece::ALL
                .into_iter()
                .filter(|piece| {
                    own.iter().any(|entry| {
                        piece
                            .marks()
                            .iter()
                            .any(|mark| entry.html.as_str().contains(mark))
                    })
                })
                .collect();
            let stated: BTreeSet<_> = component.needs.iter().map(|need| need.piece).collect();
            assert_eq!(
                relied_on, stated,
                "{}: what its markup relies on, and what its contract states",
                component.name
            );
        }
    }

    /// How many components a call builds: `kit::Button::primary(…)`, and not `kit::icon::PIN` or `kit::Tone::Bad`.
    fn constructors(code: &str) -> usize {
        code.split("kit::")
            .skip(1)
            .filter(|path| {
                let path: String = path
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == ':')
                    .collect();
                path.split("::")
                    .nth(1)
                    .is_some_and(|method| method.starts_with(|c: char| c.is_ascii_lowercase()))
            })
            .count()
    }

    #[test]
    fn every_icon_is_named_by_its_constant() {
        let glyphs = include_str!("../icon/glyphs.rs");
        for glyph in kit::icon::ALL {
            let constant = glyph.name.to_uppercase().replace('-', "_");
            assert!(
                glyphs.contains(&format!("pub const {constant}: Glyph")),
                "{constant}"
            );
        }
    }

    /// A component's name in a contract links to its own, and every link within the storybook lands.
    #[test]
    fn links_between_the_pages_land() {
        let pages = pages(false);
        for (slug, html) in &pages {
            for link in html.as_str().split("href=\"").skip(1) {
                let link = link.split('"').next().unwrap_or_default();
                if link.starts_with("http")
                    || link.starts_with("data:")
                    || link.contains(".css")
                    || link.contains(".woff2")
                {
                    continue;
                }
                let (path, anchor) = link.split_once('#').unwrap_or((link, ""));
                let target = match path.trim_start_matches("../").trim_end_matches('/') {
                    "" if path.is_empty() => *slug,
                    "." | "" => "",
                    other => other,
                };
                let Some((_, target)) = pages.iter().find(|(slug, _)| *slug == target) else {
                    panic!("{slug:?} links {link}, which is not a page");
                };
                assert!(
                    anchor.is_empty() || target.as_str().contains(&format!("id=\"{anchor}\"")),
                    "{slug:?} links {link}, which has no such anchor"
                );
            }
        }
    }

    #[test]
    fn the_storybook_is_fresh() {
        for (slug, html) in pages(false) {
            let path = format!("{}/storybook/{slug}/index.html", env!("CARGO_MANIFEST_DIR"));
            let committed = std::fs::read_to_string(&path).unwrap_or_default();
            assert!(
                committed == html.as_str(),
                "{path} is stale: run `cargo run -p koan-kit-web --example storybook --features storybook`"
            );
        }
    }
}
