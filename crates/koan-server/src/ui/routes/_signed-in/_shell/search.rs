//! Search: the library's artists, records and tracks matching what is typed,
//! as the apps' search shelf. A form that reads its page in place as it is
//! typed, so the address is always the search shown.

use askamastar::{Address, Page, get, view};
use axum::response::Result;
use koan_core::shelves::Shelf;
use koan_kit_web as kit;

use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::frame::Section;
use crate::ui::parts::shelf::Previews;

#[get("/search")]
pub struct Search {
    q: String,
}

#[view("_signed-in/_shell/search/page.html")]
pub struct SearchPage {
    frame: Frame,
    q: String,
    /// What was found, where anything was searched for.
    found: Option<Previews>,
}

impl SearchPage {
    fn nothing(&self) -> kit::Empty<'static> {
        kit::Empty::new(format!("Nothing matches “{}”.", self.q)).compact()
    }

    fn field(&self) -> kit::Input<'_> {
        kit::Input::search(Search::Q)
            .value(self.q.as_str())
            .placeholder("Albums, artists, tracks")
            .label("Search")
            .autocomplete("off")
            .attr("autocapitalize", "none")
            .attr("spellcheck", "false")
            .attr("enterkeyhint", "search")
            .autofocus()
            // Kept by its id as the page is drawn again around it, so typing
            // goes on uninterrupted while the answers arrive.
            .id("search")
            .class("w-full max-w-panel px-3 py-2.5 text-input")
    }
}

impl Page for Search {
    type Cx = Cx;
    type View = SearchPage;

    async fn load(&self, cx: &Cx) -> Result<SearchPage> {
        let q = self.q.trim().to_owned();
        let found = if q.is_empty() {
            None
        } else {
            let text = q.clone();
            let read = cx.read(Section::Search, move |db, cx| {
                Previews::read(db, &cx.user, Shelf::Search(&text))
            });
            Some(read.await?)
        };
        Ok(SearchPage {
            frame: Frame::of(cx, Section::Search, "Search"),
            q,
            found,
        })
    }
}
