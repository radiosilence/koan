//! A component's contract: what it is given, what it refuses, what it needs on the page and what it asks the server.
//!
//! The first half is read from the crate's own source with `syn`: every constructor, prop and answer with its signature
//! and its doc comment, the `# Panics` section as what it refuses. The second half, what no signature says, is stated in
//! `stories.rs` as [`Need`]s and [`Ask`]s, and the tests hold it to the markup the component writes and to the methods
//! it has, so neither half can drift from the code.

use std::collections::{BTreeMap, BTreeSet};

use syn::{
    Attribute, Expr, Fields, FnArg, GenericArgument, ImplItem, ImplItemFn, Item, Lit, Meta, Pat,
    Variant,
};
use syn::{PathArguments, ReturnType, Type, TypeParamBound, Visibility, WherePredicate};

use super::prose::{self, Prose};

/// Something the page's shell holds once, which components on it rely on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Piece {
    /// Datastar's script.
    Datastar,
    /// The page's one question sheet.
    Confirm,
    /// The server's clock and the transfers' mover, on the `<body>`.
    ServerClock,
    /// The owner of the page's history.
    Navigation,
    /// The region messages float in.
    Flash,
}

impl Piece {
    /// Every piece, in the order the shell places them.
    pub const ALL: [Self; 5] = [
        Self::Datastar,
        Self::ServerClock,
        Self::Navigation,
        Self::Confirm,
        Self::Flash,
    ];

    /// Its name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Datastar => "Datastar",
            Self::Confirm => "Confirm",
            Self::ServerClock => "server_clock()",
            Self::Navigation => "Navigation",
            Self::Flash => "Flash",
        }
    }

    /// How the shell places it.
    #[must_use]
    pub fn placed(self) -> &'static str {
        match self {
            Self::Datastar => "kit::Head::new(css).datastar(\"/assets/datastar.js\")",
            Self::Confirm => "kit::Confirm::new(\"cancel\")",
            Self::ServerClock => "<body{{ kit::server_clock() }}>",
            Self::Navigation => "kit::Navigation::new()",
            Self::Flash => "kit::Flash::region()",
        }
    }

    /// What happens on a page without it.
    #[must_use]
    pub fn without(self) -> &'static str {
        match self {
            Self::Datastar => {
                "Nothing is sent and nothing moves. A link, a plain form and a sheet that does not load still work, though the sheet no longer rises above an on-screen keyboard."
            }
            Self::Confirm => "A button that asks first has nowhere to ask, so it does nothing.",
            Self::ServerClock => {
                "A counter is read against the reader's own clock, and a transfer stands at its last reading."
            }
            Self::Navigation => {
                "An `in_place` link still loads its page and puts it in the address bar, but Back reloads the page whole. Links in a region marked `data-kit-in-place` load whole, as any link does."
            }
            Self::Flash => {
                "A handler's `Flash` has nowhere to land, and a failed request says nothing."
            }
        }
    }

    /// What in a component's markup shows that it relies on this.
    #[cfg(test)]
    pub fn marks(self) -> &'static [&'static str] {
        match self {
            Self::Datastar => &[
                "data-on:",
                "data-init",
                "data-effect",
                "data-bind",
                "data-class:",
                "data-attr:",
            ],
            Self::Confirm => &["$_kitconfirm"],
            Self::ServerClock => &[
                "data-kit-transfer",
                "data-time=\"elapsed\"",
                "data-time=\"remaining\"",
            ],
            Self::Navigation => &[" data-in-place"],
            // No markup shows it: it is the handlers' answers that rely on it.
            Self::Flash => &[],
        }
    }
}

/// A piece of the shell a component relies on, and which of its props does.
#[derive(Clone, Copy, Debug)]
pub struct Need {
    /// What it relies on.
    pub piece: Piece,
    /// The props that rely on it, or none when the component always does.
    pub by: &'static [&'static str],
}

/// A request a component makes: the prop that makes it, what it sends, and what the handler answers.
#[derive(Clone, Copy, Debug)]
pub struct Ask {
    /// The prop or constructor, by name.
    pub by: &'static str,
    /// What goes to the server, and when.
    pub sends: &'static str,
    /// What the handler answers with, in the doc comments' Markdown.
    pub answer: &'static str,
}

/// One method of a component.
pub struct Method {
    /// Its name.
    pub name: String,
    /// Its name and parameters, with the conversions left out: `confirm(question: Text, yes: Text)`.
    pub signature: String,
    /// What it does: its doc comment.
    pub doc: Vec<Prose>,
    /// What it panics on.
    pub refuses: Vec<Prose>,
}

/// What a component's source says of it.
#[derive(Default)]
pub struct Api {
    /// Its doc comment.
    pub doc: Vec<Prose>,
    /// Its constructors.
    pub makes: Vec<Method>,
    /// Its props.
    pub props: Vec<Method>,
    /// What its handlers answer with.
    pub answers: Vec<Method>,
    /// Whether it holds the markup of a `wrap` block.
    pub wraps: bool,
    /// Its variants, for an enum.
    pub variants: Vec<Method>,
}

impl Api {
    /// Every method, of whichever kind.
    #[cfg(test)]
    pub fn methods(&self) -> impl Iterator<Item = &Method> {
        self.makes.iter().chain(&self.props).chain(&self.answers)
    }
}

/// The modules whose components the storybook shows.
const SOURCES: &[(&str, &str)] = &[
    ("artwork", include_str!("../artwork.rs")),
    ("badge", include_str!("../badge.rs")),
    ("button", include_str!("../button.rs")),
    ("card", include_str!("../card.rs")),
    ("choice", include_str!("../choice.rs")),
    ("choices", include_str!("../choices.rs")),
    ("content", include_str!("../content.rs")),
    ("cover", include_str!("../cover.rs")),
    ("field", include_str!("../field.rs")),
    ("filter", include_str!("../filter.rs")),
    ("form", include_str!("../form.rs")),
    ("head", include_str!("../head.rs")),
    ("icon", include_str!("../icon/mod.rs")),
    ("link", include_str!("../link.rs")),
    ("menu", include_str!("../menu.rs")),
    ("message", include_str!("../message.rs")),
    ("navigation", include_str!("../navigation.rs")),
    ("pill", include_str!("../pill.rs")),
    ("qr", include_str!("../qr.rs")),
    ("repeat", include_str!("../repeat.rs")),
    ("selection", include_str!("../selection.rs")),
    ("sheet", include_str!("../sheet.rs")),
    ("slider", include_str!("../slider.rs")),
    ("spinner", include_str!("../spinner.rs")),
    ("stars", include_str!("../stars.rs")),
    ("status", include_str!("../status.rs")),
    ("stepper", include_str!("../stepper.rs")),
    ("strip", include_str!("../strip.rs")),
    ("tabs", include_str!("../tabs.rs")),
    ("time", include_str!("../time.rs")),
    ("transfer", include_str!("../transfer.rs")),
    ("viewer", include_str!("../viewer.rs")),
    ("wash", include_str!("../wash.rs")),
];

/// Every public type of the crate's components and what its source says of it, and the props every component has, under
/// [`COMMON`].
pub fn read() -> BTreeMap<String, Api> {
    let mut apis = read_sources(SOURCES.iter().copied());
    let common = expand(include_str!("../attrs.rs"), "component", COMMON)
        .expect("attrs.rs declares component!");
    add(&common, &mut apis);
    apis
}

/// The type an item declares.
fn declares(item: &Item) -> Option<String> {
    match item {
        Item::Struct(item) => Some(item.ident.to_string()),
        Item::Enum(item) => Some(item.ident.to_string()),
        _ => None,
    }
}

/// The type an `impl` block is for.
fn implements(item: &Item) -> Option<String> {
    let Item::Impl(item) = item else { return None };
    let Type::Path(this) = &*item.self_ty else {
        return None;
    };
    Some(this.path.segments.last()?.ident.to_string())
}

/// Every public type in `sources`, each a module's name and its Rust, and what its source says of it. Where two modules
/// each have a type of one name, it is the first's.
pub fn read_sources<'a>(
    sources: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> BTreeMap<String, Api> {
    let mut apis = BTreeMap::new();
    let mut declared = BTreeSet::new();
    for (module, source) in sources {
        let mut file =
            syn::parse_file(source).unwrap_or_else(|error| panic!("{module} parses: {error}"));
        let here: BTreeSet<String> = file.items.iter().filter_map(declares).collect();
        file.items.retain(|item| {
            let of = declares(item).or_else(|| implements(item));
            !of.is_some_and(|name| here.contains(&name) && declared.contains(&name))
        });
        add(&file.items, &mut apis);
        // Props written once for several components by a macro of the module's own: read as if written for each.
        for item in &file.items {
            let Item::Macro(call) = item else { continue };
            let Some(name) = call.mac.path.get_ident() else {
                continue;
            };
            if let Some(body) = expand(source, &name.to_string(), &call.mac.tokens.to_string()) {
                add(&body, &mut apis);
            }
        }
        declared.extend(here);
    }
    apis
}

/// The name the props every component takes are read under.
pub const COMMON: &str = "Component";

/// The items `macro_rules! name` in `source` writes for the type `with`, its one argument.
fn expand(source: &str, name: &str, with: &str) -> Option<Vec<Item>> {
    let (_, rest) = source.split_once(&format!("macro_rules! {name} {{\n    ($"))?;
    let (argument, rest) = rest.split_once(":ident) => {\n")?;
    let (body, _) = rest.split_once("\n    };\n")?;
    let body = body
        .replace(&format!("${argument}"), with)
        .replace("$crate", "crate");
    Some(
        syn::parse_file(&body)
            .unwrap_or_else(|error| panic!("{name}!({with}) parses: {error}"))
            .items,
    )
}

fn add(items: &[Item], apis: &mut BTreeMap<String, Api>) {
    for item in items {
        match item {
            Item::Struct(item) if matches!(item.vis, Visibility::Public(_)) => {
                apis.entry(item.ident.to_string()).or_default().doc = doc(&item.attrs).0;
            }
            Item::Enum(item) if matches!(item.vis, Visibility::Public(_)) => {
                let api = apis.entry(item.ident.to_string()).or_default();
                api.doc = doc(&item.attrs).0;
                api.variants = item.variants.iter().map(Method::of_variant).collect();
            }
            Item::Impl(item) => {
                let Type::Path(this) = &*item.self_ty else {
                    continue;
                };
                let Some(this) = this.path.segments.last() else {
                    continue;
                };
                let api = apis.entry(this.ident.to_string()).or_default();
                if let Some((of, _)) = &item.trait_ {
                    api.wraps |= of.is_ident("Wrap");
                    continue;
                }
                for member in &item.items {
                    let ImplItem::Fn(method) = member else {
                        continue;
                    };
                    if !matches!(method.vis, Visibility::Public(_)) {
                        continue;
                    }
                    let read = Method::read(method);
                    match kind(method, &this.ident) {
                        Kind::Make => api.makes.push(read),
                        Kind::Prop => api.props.push(read),
                        Kind::Answer => api.answers.push(read),
                    }
                }
            }
            _ => {}
        }
    }
}

enum Kind {
    Make,
    Prop,
    Answer,
}

fn kind(method: &ImplItemFn, this: &syn::Ident) -> Kind {
    if method.sig.receiver().is_some() {
        return Kind::Prop;
    }
    let makes = match &method.sig.output {
        ReturnType::Default => false,
        ReturnType::Type(_, ty) => {
            let written = type_name(ty, &BTreeMap::new());
            written.contains("Self") || written.contains(&this.to_string())
        }
    };
    if makes { Kind::Make } else { Kind::Answer }
}

impl Method {
    fn of_variant(variant: &Variant) -> Self {
        let name = variant.ident.to_string();
        let fields: Vec<String> = variant
            .fields
            .iter()
            .map(|field| {
                let ty = type_name(&field.ty, &BTreeMap::new());
                match &field.ident {
                    Some(name) => format!("{name}: {ty}"),
                    None => ty,
                }
            })
            .collect();
        let signature = match &variant.fields {
            Fields::Unit => name.clone(),
            Fields::Unnamed(_) => format!("{name}({})", fields.join(", ")),
            Fields::Named(_) => format!("{name} {{ {} }}", fields.join(", ")),
        };
        let (doc, refuses) = doc(&variant.attrs);
        Self {
            name,
            signature,
            doc,
            refuses,
        }
    }

    fn read(method: &ImplItemFn) -> Self {
        // `T: Into<Text<'a>>` in the brackets or a where clause is written where `T` stands.
        let mut generics = BTreeMap::new();
        for parameter in method.sig.generics.type_params() {
            if let Some(bound) = parameter.bounds.first() {
                let bound = bound_name(bound, &BTreeMap::new());
                generics.insert(parameter.ident.to_string(), bound);
            }
        }
        for predicate in method
            .sig
            .generics
            .where_clause
            .iter()
            .flat_map(|clause| &clause.predicates)
        {
            if let WherePredicate::Type(predicate) = predicate
                && let Some(bound) = predicate.bounds.first()
            {
                let name = type_name(&predicate.bounded_ty, &BTreeMap::new());
                generics.insert(name, bound_name(bound, &BTreeMap::new()));
            }
        }
        let parameters: Vec<String> = method
            .sig
            .inputs
            .iter()
            .filter_map(|input| match input {
                FnArg::Receiver(_) => None,
                FnArg::Typed(input) => {
                    let name = match &*input.pat {
                        Pat::Ident(name) => name.ident.to_string(),
                        _ => "_".to_owned(),
                    };
                    Some(format!("{name}: {}", type_name(&input.ty, &generics)))
                }
            })
            .collect();
        let name = method.sig.ident.to_string();
        let (doc, refuses) = doc(&method.attrs);
        Self {
            signature: format!("{name}({})", parameters.join(", ")),
            name,
            doc,
            refuses,
        }
    }
}

/// A type as a caller thinks of it: no lifetimes but `'static`, and `impl Into<Text>` as `Text`.
fn type_name(ty: &Type, generics: &BTreeMap<String, String>) -> String {
    match ty {
        Type::ImplTrait(ty) => ty
            .bounds
            .iter()
            .find(|bound| matches!(bound, TypeParamBound::Trait(_)))
            .map_or_else(String::new, |bound| bound_name(bound, generics)),
        Type::Path(ty) => path_name(&ty.path, generics),
        Type::Reference(ty) => {
            let lifetime = match &ty.lifetime {
                Some(lifetime) if lifetime.ident == "static" => "'static ",
                _ => "",
            };
            format!("&{lifetime}{}", type_name(&ty.elem, generics))
        }
        Type::Tuple(ty) => {
            let each: Vec<String> = ty
                .elems
                .iter()
                .map(|each| type_name(each, generics))
                .collect();
            format!("({})", each.join(", "))
        }
        Type::Array(ty) => format!("[{}]", type_name(&ty.elem, generics)),
        Type::Slice(ty) => format!("[{}]", type_name(&ty.elem, generics)),
        _ => "_".to_owned(),
    }
}

fn bound_name(bound: &TypeParamBound, generics: &BTreeMap<String, String>) -> String {
    match bound {
        TypeParamBound::Trait(bound) => path_name(&bound.path, generics),
        _ => String::new(),
    }
}

fn path_name(path: &syn::Path, generics: &BTreeMap<String, String>) -> String {
    let Some(last) = path.segments.last() else {
        return String::new();
    };
    let name = last.ident.to_string();
    if let Some(bound) = generics.get(&name) {
        return bound.clone();
    }
    let PathArguments::AngleBracketed(arguments) = &last.arguments else {
        return name;
    };
    let arguments: Vec<String> = arguments
        .args
        .iter()
        .filter_map(|argument| match argument {
            GenericArgument::Type(ty) => Some(type_name(ty, generics)),
            GenericArgument::AssocType(item) => Some(type_name(&item.ty, generics)),
            _ => None,
        })
        .collect();
    match (name.as_str(), arguments.as_slice()) {
        // What converts into it, and what reads as bytes, is the type itself to a caller.
        ("Into", [into]) => into.clone(),
        ("AsRef", [read]) => format!("&{read}"),
        ("IntoIterator", [each]) => format!("iterator of {each}"),
        (_, []) => name,
        (_, some) => format!("{name}<{}>", some.join(", ")),
    }
}

/// A doc comment: what it says, and its `# Panics` section apart.
fn doc(attrs: &[Attribute]) -> (Vec<Prose>, Vec<Prose>) {
    let lines: Vec<String> = attrs
        .iter()
        .filter_map(|attr| match &attr.meta {
            Meta::NameValue(meta) if meta.path.is_ident("doc") => match &meta.value {
                Expr::Lit(value) => match &value.lit {
                    Lit::Str(text) => Some(text.value()),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })
        .collect();
    let text = lines.join("\n");
    let (said, panics) = text.split_once("# Panics").unwrap_or((&text, ""));
    (prose::paragraphs(said), prose::paragraphs(panics))
}

#[cfg(test)]
mod tests {
    #[test]
    fn two_types_of_one_name_are_not_mixed() {
        let read = super::read_sources([
            (
                "shown",
                "/// Shown.\npub struct Veil; impl Veil { pub fn new() -> Self { Self } }",
            ),
            (
                "other",
                "/// Other.\npub struct Veil; impl Veil { pub fn other(self) -> Self { self } }",
            ),
            ("more", "impl Veil { pub fn more(self) -> Self { self } }"),
        ]);
        let veil = &read["Veil"];
        let props: Vec<_> = veil.props.iter().map(|prop| prop.name.as_str()).collect();
        assert_eq!(veil.makes.len(), 1);
        assert_eq!(props, ["more"]);
    }
}
