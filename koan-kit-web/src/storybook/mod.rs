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
//!
//! A [`Book`] is what the pages are drawn from, and this kit's is one of two: koan.rocks fills another with koan-kit,
//! the same design for GPUI, so both read alike.

mod arrangement;
mod contract;
mod prose;
mod stories;
mod tokens;

use std::collections::BTreeMap;

use askama::Template;
use askama_datastar::Html;

use crate as kit;
use crate::attrs::render;
use crate::slot::Wrap as _;
pub use arrangement::{Arranged, COUNTERPARTS, PAGES};
use contract::{Api, Ask, Method, Need, Piece};
use prose::{Is, Prose};

/// When the storybook's transfers were measured: a fixed instant, so the generated pages are the same every time.
const STORY_AT: i64 = 1_795_791_315_000;

/// What a storybook's pages are drawn from.
pub struct Book {
    /// What the kit is called: `kōan kit for web`.
    pub name: &'static str,
    /// The kit's version, with where its source and its notes are.
    pub release: kit::Release<'static>,
    /// The links in the bar.
    pub links: Vec<(&'static str, &'static str)>,
    /// The page's description, for a search engine.
    pub description: &'static str,
    /// What the introduction opens with.
    pub about: Html,
    /// Something composed from the components, for the introduction.
    pub sample: Entry,
    /// Every page, in the order of the navigation. The first is the introduction.
    pub pages: Vec<Arranged>,
    /// Every component the pages name, with its examples.
    pub components: Vec<Component>,
    /// Where a component's counterpart in the other kit is: its name, what the link says, and the address.
    pub counterparts: BTreeMap<&'static str, (String, String)>,
    /// The icons with their names, shown on the page called `icons`.
    pub glyphs: Vec<(Html, String)>,
    /// What the source says of each type.
    pub source: Source,
}

/// Every public type in a kit's source, with its doc comments and signatures.
pub struct Source {
    apis: BTreeMap<String, Api>,
    /// Whether its components rely on pieces of a page's shell and ask a server, as this kit's do.
    web: bool,
}

impl Source {
    /// What `modules`, each a name and its Rust, say of their types.
    ///
    /// # Panics
    ///
    /// When one does not parse.
    #[must_use]
    pub fn read<'a>(modules: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        Self {
            apis: contract::read_sources(modules),
            web: false,
        }
    }
}

/// A component, or a subject several share, such as controls in a row.
pub struct Component {
    /// The type's name, or the subject's.
    name: &'static str,
    /// What it relies on in the page's shell.
    needs: Vec<Need>,
    /// What it asks the server.
    asks: Vec<Ask>,
    /// It in each state.
    entries: Vec<Entry>,
}

impl Component {
    /// The component called `name`, in each state.
    #[must_use]
    pub fn new(name: &'static str, entries: Vec<Entry>) -> Self {
        Self {
            name,
            needs: vec![],
            asks: vec![],
            entries,
        }
    }
}

/// One thing drawn, and the code that drew it.
pub struct Entry {
    /// The call, or the template.
    code: String,
    /// What it drew: nothing for a component that is only placed.
    html: Html,
    /// Drawn over its code rather than beside it.
    wide: bool,
    /// Whether the markup is part of what an app gets, and so is shown.
    markup: bool,
}

impl Entry {
    /// A picture of what `code`, a Rust expression, drew.
    #[must_use]
    pub fn picture(code: &str, picture: Html, wide: bool) -> Self {
        let code = code.trim();
        let code = code
            .strip_prefix('{')
            .and_then(|code| code.strip_suffix('}'))
            .unwrap_or(code);
        Self {
            code: prose::layout(code),
            html: picture,
            wide,
            markup: false,
        }
    }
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
            markup: if entry.markup {
                entry.html.as_str().trim().to_owned()
            } else {
                String::new()
            },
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
    variants: Vec<Line>,
    /// The enums its methods take, each with its variants.
    takes: Vec<(String, Vec<Line>)>,
    wraps: bool,
    /// Whether it says what the component needs on the page and asks the server.
    web: bool,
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
    /// Its counterpart in the other kit, and where that is.
    counterpart: Option<(String, String)>,
}

impl Shown {
    fn new(component: &Component, book: &Book, places: &Places, live: bool) -> Self {
        let source = &book.source;
        Self {
            counterpart: book.counterparts.get(component.name).cloned(),
            name: component.name,
            anchor: anchor(component.name),
            contract: source.apis.get(component.name).map(|api| Contract {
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
                variants: places.methods(component.name, &api.variants),
                takes: source.taken(api, places),
                wraps: api.wraps,
                web: source.web,
            }),
            examples: component
                .entries
                .iter()
                .map(|entry| places.example(entry, live, component.name))
                .collect(),
        }
    }
}

impl Source {
    /// The enums `api`'s methods take, where no page of their own shows them.
    fn taken(&self, api: &Api, places: &Places) -> Vec<(String, Vec<Line>)> {
        if self.web {
            return vec![];
        }
        let signatures: Vec<&str> = api
            .makes
            .iter()
            .chain(&api.props)
            .map(|method| method.signature.as_str())
            .collect();
        self.apis
            .iter()
            .filter(|(name, api)| {
                !api.variants.is_empty()
                    && !places.slugs.contains_key(name.as_str())
                    && signatures.iter().any(|signature| {
                        signature
                            .split(|c: char| !c.is_alphanumeric() && c != '_')
                            .any(|word| word == name.as_str())
                    })
            })
            .map(|(name, api)| (name.clone(), places.methods(name, &api.variants)))
            .collect()
    }
}

/// A group of pages in the navigation.
struct NavGroup {
    name: &'static str,
    pages: Vec<NavPage>,
}

/// A page in the navigation.
struct NavPage {
    title: &'static str,
    href: String,
    /// What is on it, as a label and an anchor, when it is the page shown.
    sections: Option<Vec<(String, String)>>,
}

/// What every page of the storybook has: its head, the bar, the navigation, and the pieces the shell holds once.
struct Shell {
    head: Html,
    bar: Html,
    nav: Vec<NavGroup>,
    title: &'static str,
    intro: Html,
    before: Option<(&'static str, String)>,
    after: Option<(&'static str, String)>,
    root: &'static str,
    footer: Html,
    confirm: Html,
    flash: Html,
    navigation: Html,
    clock: kit::ServerClock,
    description: &'static str,
    live: bool,
}

/// Where the kit's source is.
const SOURCE: &str = "https://github.com/radiosilence/koan/tree/main/koan-kit-web";

/// The id a heading or a component has on its page.
#[must_use]
pub fn anchor(name: &str) -> String {
    name.replace(' ', "-")
}

/// A page's address from one at `root`.
fn address(root: &str, slug: &str) -> String {
    match (root, slug) {
        ("", "") => "./".to_owned(),
        (_, "") => root.to_owned(),
        _ => format!("{root}{slug}/"),
    }
}

impl Shell {
    /// The shell of `page`, which holds `sections`.
    fn new(book: &Book, page: &Arranged, sections: &[&str], places: &Places, live: bool) -> Self {
        let root = places.root;
        let title = if page.slug.is_empty() {
            book.name.to_owned()
        } else {
            format!("{} · {}", page.title, book.name)
        };
        let css = format!("{root}out.css");
        let head = kit::Head::new(&css).title(title);
        let head = if live {
            head.datastar("/datastar.js")
        } else {
            head
        };
        let mut nav: Vec<NavGroup> = Vec::new();
        for each in &book.pages {
            if nav.last().is_none_or(|group| group.name != each.group) {
                nav.push(NavGroup {
                    name: each.group,
                    pages: Vec::new(),
                });
            }
            if let Some(group) = nav.last_mut() {
                group.pages.push(NavPage {
                    title: each.title,
                    href: address(root, each.slug),
                    sections: (each.slug == page.slug).then(|| {
                        sections
                            .iter()
                            .map(|name| ((*name).to_owned(), anchor(name)))
                            .collect()
                    }),
                });
            }
        }
        let at = book.pages.iter().position(|each| each.slug == page.slug);
        let beside = |at: Option<usize>| {
            at.and_then(|at| book.pages.get(at))
                .map(|each| (each.title, address(root, each.slug)))
        };
        let home = address(root, "");
        Self {
            head: head.html(),
            bar: render(&Bar {
                top: kit::TopBar::new(book.name, &home).release(book.release.clone()),
                links: &book.links,
            }),
            nav,
            title: page.title,
            intro: places.words(&prose::inline(page.intro)),
            before: beside(at.and_then(|at| at.checked_sub(1))),
            after: beside(at.map(|at| at + 1)),
            root,
            footer: kit::Footer::new()
                .body(kit::Link::new("kōan kit", "https://kit.koan.rocks"))
                .html(),
            confirm: kit::Confirm::new("cancel").html(),
            flash: kit::Toasts::new()
                .wrap(
                    kit::Flash::region()
                        .failed("That did not work. Try again.")
                        .unreachable("The storybook's server could not be reached.")
                        .into(),
                )
                .html(),
            navigation: kit::Navigation::new().html(),
            clock: kit::ServerClock(STORY_AT),
            description: book.description,
            live,
        }
    }
}

/// The bar over the storybook, which is the kit's own.
#[derive(Template)]
#[template(path = "storybook/bar.html")]
struct Bar<'a> {
    top: kit::TopBar<'a>,
    links: &'a [(&'static str, &'static str)],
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
    title: &'static str,
    href: String,
    components: Vec<(&'static str, Option<String>, Html)>,
}

#[derive(Template)]
#[template(path = "storybook/introduction.html")]
struct Introduction {
    shell: Shell,
    name: &'static str,
    about: Html,
    sample: Example,
    listed: Vec<Listed>,
}

/// A section of written instructions.
struct Instructions {
    heading: String,
    anchor: String,
    /// Each with whether it is code.
    blocks: Vec<(Html, bool)>,
}

#[derive(Template)]
#[template(path = "storybook/about.html")]
struct About;

#[derive(Template)]
#[template(path = "storybook/contracts.html")]
struct Contracts {
    shell: Shell,
    held: Vec<Held>,
    types: Vec<(&'static str, Html)>,
    common: Vec<Line>,
}

#[derive(Template)]
#[template(path = "storybook/colour.html")]
struct Colours {
    shell: Shell,
    colours: Vec<tokens::Colour>,
}

#[derive(Template)]
#[template(path = "storybook/type.html")]
struct Type {
    shell: Shell,
    roles: Vec<tokens::Role>,
    measures: Vec<tokens::Measure>,
}

#[derive(Template)]
#[template(path = "storybook/containers.html")]
struct Containers {
    shell: Shell,
    containers: Vec<Example>,
}

#[derive(Template)]
#[template(path = "storybook/components.html")]
struct Components {
    shell: Shell,
    instructions: Vec<Instructions>,
    /// Which to use when.
    choices: Vec<(Html, Html)>,
    /// Every icon with its constant's name, on the icons' page.
    glyphs: Vec<(Html, String)>,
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

/// This kit's storybook, as a book.
fn web() -> Book {
    Book {
        name: "kōan kit for web",
        release: kit::Release::new("koan-kit-web", env!("CARGO_PKG_VERSION"), SOURCE)
            .notes("https://github.com/radiosilence/koan/blob/main/koan-kit-web/CHANGELOG.md"),
        links: vec![
            ("gpui", "https://kit.koan.rocks/gpui/"),
            ("docs.rs", "https://docs.rs/koan-kit-web"),
            ("github", SOURCE),
        ],
        description: "The kōan kit for web: every component in every state, with the call that draws it, its markup and its contract.",
        about: render(&About),
        sample: stories::sample(),
        pages: PAGES.to_vec(),
        components: stories::components(),
        counterparts: COUNTERPARTS
            .iter()
            .map(|(name, page, theirs)| {
                let at = format!("https://kit.koan.rocks/gpui/{page}/#{}", anchor(theirs));
                (*name, (format!("{theirs} for GPUI"), at))
            })
            .collect(),
        glyphs: kit::icon::ALL
            .iter()
            .map(|glyph| {
                (
                    glyph.svg(24).html(),
                    glyph.name.to_uppercase().replace('-', "_"),
                )
            })
            .collect(),
        source: Source {
            apis: contract::read(),
            web: true,
        },
    }
}

/// Every page of this kit's storybook by its slug, the introduction's empty: static, for kit.koan.rocks, or `live` with
/// Datastar from `/datastar.js` for `--serve`.
///
/// # Panics
///
/// Never: the pages hold components and markup, whose `Display` cannot fail, and read the crate's own source.
#[must_use]
pub fn pages(live: bool) -> Vec<(&'static str, Html)> {
    crate::action::repeat_serials();
    web().pages(live)
}

impl Book {
    /// Every page by its slug, the introduction's empty. Each links the others, `out.css` and `geist-mono.woff2`
    /// relative to the introduction's address.
    #[must_use]
    pub fn pages(&self, live: bool) -> Vec<(&'static str, Html)> {
        let mut places = Places {
            root: "",
            slugs: self
                .pages
                .iter()
                .flat_map(|page| {
                    page.components
                        .iter()
                        .filter(|name| self.source.apis.contains_key(**name))
                        .map(|name| (*name, page.slug))
                })
                .collect(),
        };
        self.pages
            .iter()
            .map(|page| {
                places.root = if page.slug.is_empty() { "" } else { "../" };
                (page.slug, self.page(page, &places, live))
            })
            .collect()
    }

    /// One page.
    fn page(&self, page: &Arranged, places: &Places, live: bool) -> Html {
        let shell = |sections: &[&str]| Shell::new(self, page, sections, places, live);
        match page.slug {
            "" => render(&Introduction {
                shell: shell(&["a page", "components"]),
                name: self.name,
                about: self.about.clone(),
                sample: places.example(&self.sample, live, "a-page"),
                listed: self.listed(places),
            }),
            "contracts" if self.source.web => render(&Contracts {
                shell: shell(&["every component", "the shell", "types", "common props"]),
                held: held(&self.components, places),
                types: TYPES
                    .iter()
                    .map(|&(name, said)| (name, places.words(&prose::inline(said))))
                    .collect(),
                common: places.methods("common", &self.source.apis[contract::COMMON].props),
            }),
            "colour" if self.source.web => render(&Colours {
                shell: shell(&[]),
                colours: tokens::colours(),
            }),
            "type" if self.source.web => render(&Type {
                shell: shell(&["type", "size"]),
                roles: tokens::roles(),
                measures: tokens::measures(),
            }),
            "containers" if self.source.web => render(&Containers {
                shell: shell(&[]),
                containers: stories::containers()
                    .iter()
                    .map(|entry| places.example(entry, live, "main"))
                    .collect(),
            }),
            slug => {
                let layout = prose::uncommented(include_str!("../../templates/story/shell.html"));
                let sections = prose::sections(&page.guide, layout);
                let names: Vec<&str> = sections
                    .iter()
                    .map(|section| section.heading.as_str())
                    .chain(page.components.iter().copied())
                    .collect();
                render(&Components {
                    shell: shell(&names),
                    instructions: sections
                        .iter()
                        .map(|section| Instructions {
                            heading: section.heading.clone(),
                            anchor: anchor(&section.heading),
                            blocks: section
                                .blocks
                                .iter()
                                .map(|block| (places.words(&block.prose), block.code))
                                .collect(),
                        })
                        .collect(),
                    choices: page
                        .choices
                        .iter()
                        .map(|(need, answer)| {
                            (
                                places.words(&prose::inline(need)),
                                places.words(&prose::inline(answer)),
                            )
                        })
                        .collect(),
                    glyphs: if slug == "icons" {
                        self.glyphs.clone()
                    } else {
                        vec![]
                    },
                    shown: page
                        .components
                        .iter()
                        .filter_map(|name| {
                            self.components
                                .iter()
                                .find(|component| component.name == *name)
                        })
                        .map(|component| Shown::new(component, self, places, live))
                        .collect(),
                })
            }
        }
    }

    /// Every page that shows components, with the first sentence about each.
    fn listed(&self, places: &Places) -> Vec<Listed> {
        self.pages
            .iter()
            .filter(|page| !page.components.is_empty())
            .map(|page| Listed {
                title: page.title,
                href: address(places.root, page.slug),
                components: page
                    .components
                    .iter()
                    .filter_map(|name| {
                        let lead = self.source.apis.get(*name)?.doc.first()?;
                        Some((
                            *name,
                            places.href(name),
                            places.words(&prose::first_sentence(lead)),
                        ))
                    })
                    .collect(),
            })
            .collect()
    }
}

/// The pieces of the shell, each with the components that rely on it.
fn held(components: &[Component], places: &Places) -> Vec<Held> {
    Piece::ALL
        .into_iter()
        .map(|piece| Held {
            name: piece.name(),
            href: places.href(piece.name()),
            code: places.words(&prose::code(piece.placed())),
            without: places.words(&prose::inline(piece.without())),
            relied_on: components
                .iter()
                .filter(|component| component.needs.iter().any(|need| need.piece == piece))
                .map(|component| (component.name, places.href(component.name)))
                .collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// The class names kit.css and tokens.css give a rule.
    fn kit_classes() -> BTreeSet<String> {
        let css = [
            include_str!("../../kit.css"),
            include_str!("../../motion.css"),
            include_str!("../../wash.css"),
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
            "flex",
            "flex-wrap",
            "gap-2",
            "p-4",
            "relative",
            "size-[132px]",
            "text-meta",
            "absolute",
            "bottom-1",
            "left-1",
            "gap-1",
            "w-40",
            "max-h-48",
            "ml-auto",
            "h-24",
            "items-end",
            "bg-strong",
            "p-2",
            "w-full",
        ];
        let entries = stories::components()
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
    fn every_component_is_on_one_page() {
        let mut placed: Vec<_> = PAGES.iter().flat_map(|page| page.components).collect();
        placed.sort_unstable();
        let components = stories::components();
        let mut written: Vec<_> = components.iter().map(|component| &component.name).collect();
        written.sort_unstable();
        assert_eq!(placed, written);
    }

    #[test]
    fn every_component_is_shown() {
        let shown: BTreeSet<_> = stories::components()
            .iter()
            .map(|c| c.name.to_owned())
            .collect();
        let read = contract::read();
        for name in shown
            .iter()
            .filter(|name| name.starts_with(char::is_uppercase))
        {
            assert!(
                read.contains_key(name),
                "{name} has no contract: its module is missing from SOURCES"
            );
        }
        for (name, api) in read {
            // A component is a public type with a constructor. An import map is a value `Head` takes, and the rest are
            // the arguments of one.
            let aside = ["Choice", "ImportMap", "Icon", "Glyph", "Slide"];
            if !api.makes.is_empty() && !aside.contains(&name.as_str()) {
                assert!(shown.contains(&name), "the storybook does not show {name}");
            }
        }
    }

    #[test]
    fn a_contract_names_only_what_the_component_has() {
        let apis = contract::read();
        for component in stories::components() {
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

    /// What an example's markup relies on is what the contracts of the components it builds say, and only under the
    /// props they name.
    #[test]
    fn a_contract_names_what_its_component_relies_on_and_which_props_do() {
        let components = stories::components();
        let mut checked = BTreeSet::new();
        let mut wrong = Vec::new();
        for entry in components.iter().flat_map(|component| &component.entries) {
            if entry.html.is_empty() {
                continue;
            }
            let code: String = entry.code.split_whitespace().collect();
            let built: Vec<_> = components
                .iter()
                .filter(|component| code.contains(&format!("kit::{}::", component.name)))
                .collect();
            checked.extend(built.iter().map(|component| component.name));
            // A button is what these say without Datastar too: they keep it so.
            let html = entry
                .html
                .as_str()
                .replace(" data-class:busy=\"true\"", "")
                .replace(" data-attr:disabled=\"true\"", "");
            for piece in Piece::ALL {
                let relies = piece.marks().iter().any(|mark| html.contains(mark));
                let states = built
                    .iter()
                    .flat_map(|component| component.needs.iter().map(move |need| (component, need)))
                    .any(|(component, need)| {
                        need.piece == piece
                            && (need.by.is_empty()
                                || need.by.iter().any(|prop| {
                                    code.contains(&format!(".{prop}("))
                                        || code.contains(&format!("kit::{}::{prop}(", component.name))
                                }))
                    })
                    // Any component takes a Datastar attribute of the app's own.
                    || (piece == Piece::Datastar && code.contains(".datastar("));
                if relies != states {
                    wrong.push(format!("{}: {}", piece.name(), entry.code));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "the markup and the contracts disagree on what is relied on:\n{}",
            wrong.join("\n")
        );
        // The shell's own pieces are drawn once, by the storybook's shell; an icon is made by its
        // glyph, and controls in a row are not a component.
        let unchecked: BTreeSet<_> = components
            .iter()
            .map(|component| component.name)
            .filter(|name| !checked.contains(name))
            .collect();
        assert_eq!(
            unchecked,
            BTreeSet::from([
                "Confirm",
                "Flash",
                "Head",
                "Icon",
                "Navigation",
                "SkipLink",
                "Toast",
                "Toasts",
                "Wash",
                "controls in a row",
            ])
        );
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
