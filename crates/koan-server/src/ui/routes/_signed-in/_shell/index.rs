//! The server's own address, which opens on the albums.

use askamastar::{Page, get};
use axum::response::Result;

use crate::ui::cx::Cx;
use crate::ui::parts::browse::Browse;
use crate::ui::routes::_signed_in::_shell::albums::AlbumsPage;

#[get("/")]
pub struct Home;

impl Page for Home {
    type Cx = Cx;
    type View = AlbumsPage;

    async fn load(&self, cx: &Cx) -> Result<AlbumsPage> {
        AlbumsPage::of(cx, Browse::default(), false).await
    }
}
