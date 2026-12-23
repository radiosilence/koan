//! The form that sorts and filters a browser, and the codecs and genres it
//! offers.

use std::sync::{Arc, PoisonError};

use askamastar::{Address, view};
use koan_core::db::connection::DbError;
use koan_core::db::queries::{self, LibraryStamp};
use koan_kit_web as kit;
use rusqlite::Connection;

use super::{Browse, Kind, Sort, set};
use crate::html::Html;
use crate::ui::{Logged, UiState};

/// How many genres the filter offers.
const GENRES_OFFERED: u32 = 80;

/// The codecs and genres the filters offer.
pub(in crate::ui) type Options = Arc<(Vec<String>, Vec<String>)>;

/// The filter options, read again only when the library has moved: counting
/// genres reads every track. Read outside the lock, and a failed read is shown
/// as no options and not kept.
pub(in crate::ui) fn options(s: &UiState, conn: &Connection, library: LibraryStamp) -> Options {
    let read = || -> Result<Options, DbError> {
        let stamp = library.key();
        let held = s.options.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, options)) = held.as_ref()
            && *at == stamp
        {
            return Ok(options.clone());
        }
        drop(held);
        let options = Arc::new((
            queries::album_codecs(conn)?,
            queries::genres(conn, GENRES_OFFERED)?,
        ));
        let mut held = s.options.lock().unwrap_or_else(PoisonError::into_inner);
        *held = Some((stamp, options.clone()));
        Ok(options)
    };
    read().logged().unwrap_or_default()
}

/// The sort and filter controls: a row above the listing on a wide screen,
/// one "sort · filter" disclosure on a phone. A form that reads its page in
/// place as it changes; without script, an ordinary GET.
#[view("parts/toolbar.html")]
pub(in crate::ui) struct Toolbar {
    browse: Browse,
    kind: Kind,
    options: Options,
    /// The attributes of the page's form.
    form: Html,
    /// The page with nothing asked of it.
    reset: String,
    /// The address of a fresh shuffle, in a random order.
    reshuffle: Option<String>,
}

impl Toolbar {
    /// Over the listing at `A`.
    pub(in crate::ui) fn of<A: Address + From<Browse>>(
        browse: Browse,
        kind: Kind,
        options: Options,
    ) -> Self {
        let plain = A::from(Browse::default());
        let reshuffled = || Browse {
            seed: None,
            ..browse.clone()
        };
        Self {
            form: plain.live_form(),
            reset: plain.to_string(),
            reshuffle: (browse.sort(kind) == Sort::Random)
                .then(|| A::from(reshuffled()).to_string()),
            browse,
            kind,
            options,
        }
    }

    /// The phone's disclosure: "sort · filter", and how many filters are on.
    fn summary(&self) -> String {
        match self.browse.active() {
            0 => "sort · filter".to_owned(),
            n => format!("sort · filter · {n}"),
        }
    }

    fn sort(&self) -> kit::Select<'static> {
        let mut sorts: Vec<Sort> = self.kind.sorts().to_vec();
        if self.browse.recent {
            sorts.insert(0, Sort::Played);
        }
        if set(&self.browse.q).is_some() {
            sorts.insert(0, Sort::Best);
        }
        let kind = self.kind;
        kit::Select::new("sort")
            .options(sorts.into_iter().map(|s| (s.as_str(), s.label())))
            .selected(self.browse.sort(kind).as_str())
            .compact()
    }

    /// Kept with a random order, so applying a filter keeps the shuffle.
    fn seed(&self) -> Option<String> {
        self.browse
            .seed
            .filter(|_| self.browse.sort(self.kind) == Sort::Random)
            .map(|s| s.to_string())
    }

    fn name(&self) -> kit::Input<'static> {
        let (hint, width) = match self.kind {
            Kind::Albums => (
                "Album or artist",
                "w-[12em] max-wide:w-auto max-wide:flex-1",
            ),
            Kind::Artists => ("Artist", "w-[12em] max-wide:w-auto max-wide:flex-1"),
            Kind::Tracks => (
                "Title, artist or record",
                "w-[17em] max-wide:w-auto max-wide:flex-1",
            ),
        };
        kit::Input::search("q")
            .value(self.browse.q.clone())
            .placeholder(hint)
            .label("Filter by name")
            .class(width)
            .compact()
    }

    fn checks(&self) -> Vec<kit::Check<'static>> {
        let mut checks = vec![
            kit::Check::new("fav", "favourites")
                .value("true")
                .checked(self.browse.fav),
            kit::Check::new("recent", "recently played")
                .value("true")
                .checked(self.browse.recent),
        ];
        // A track's codec says as much; the album browsers' lossless means a
        // whole record.
        if self.kind != Kind::Tracks {
            checks.push(
                kit::Check::new("lossless", "lossless")
                    .value("true")
                    .checked(self.browse.lossless),
            );
        }
        checks
    }

    /// "Any", then each value offered, then the current one if a link set one
    /// that is not offered, so it still shows.
    fn choice(
        &self,
        name: &'static str,
        offered: &[String],
        current: &str,
    ) -> kit::Select<'static> {
        let mut values: Vec<String> = offered.to_vec();
        if let Some(c) = set(current)
            && !values.iter().any(|v| v == c)
        {
            values.push(c.to_owned());
        }
        kit::Select::new(name)
            .option("", "Any")
            .options(values.into_iter().map(|v| (v.clone(), v)))
            .selected(current.to_owned())
            .compact()
    }

    fn codec(&self) -> kit::Select<'static> {
        self.choice("codec", &self.options.0, &self.browse.codec)
    }

    fn genre(&self) -> kit::Select<'static> {
        self.choice("genre", &self.options.1, &self.browse.genre)
    }

    fn year(
        &self,
        name: &'static str,
        value: Option<i32>,
        label: &'static str,
    ) -> kit::Input<'static> {
        kit::Input::text(name)
            .value(value.map(|y| y.to_string()).unwrap_or_default())
            .placeholder(if name == "from" { "From" } else { "To" })
            .label(label)
            .attr("inputmode", "numeric")
            .attr("maxlength", "4")
            .class("w-[4.5em]")
            .compact()
    }

    fn from(&self) -> kit::Input<'static> {
        self.year("from", self.browse.from, "From year")
    }

    fn to(&self) -> kit::Input<'static> {
        self.year("to", self.browse.to, "To year")
    }
}
