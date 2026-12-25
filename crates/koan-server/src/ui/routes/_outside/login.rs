//! The sign-in page: a password, or a passkey on its own.

use crate::ui::routes::_outside::login::_actions::{SignIn, WithPasskey};
use crate::ui::routes::_outside::login::_challenge::Challenge;
use askamastar::{Address as _, get, view};
use axum::extract::State;
use axum::http::{Extensions, HeaderMap};
use axum::response::{IntoResponse, Redirect, Response};
use koan_kit_web as kit;

use crate::ui::UiState;
use crate::ui::routes::_outside::Frame;
use crate::ui::routes::_outside::local_path;
use crate::ui::routes::_outside::setup::Setup;
use crate::ui::routes::_outside::setup::open_for_setup;
use crate::ui::routes::_outside::ui::ProxyResume;
use crate::ui::routes::_outside::ui::Vouch;
use crate::ui::routes::_outside::ui::vouched;

#[get("/login")]
pub struct Login {
    next: String,
}

/// The sign-in form, with what went wrong last time.
#[view("_outside/login/page.html")]
pub struct LoginPage {
    frame: Frame,
    next: String,
    error: Option<&'static str>,
    /// On a demo server, the shared account, filled in.
    demo: Option<(&'static str, &'static str)>,
    /// Whether a passkey can sign in here: not where the server's address
    /// allows none. The page's script asks for a challenge as it loads.
    passkey: bool,
}

impl LoginPage {
    pub fn new(s: &UiState, next: &str, error: Option<&'static str>) -> Self {
        Self {
            frame: Frame::new(s, "Sign in"),
            next: next.to_owned(),
            error,
            demo: crate::demo::enabled().then_some((crate::demo::USERNAME, crate::demo::PASSWORD)),
            passkey: s.relying_party().is_some(),
        }
    }

    fn username(&self) -> kit::Field<'static> {
        let mut input = kit::Input::text(SignIn::USERNAME)
            .autocomplete(if self.passkey {
                "username webauthn"
            } else {
                "username"
            })
            .attr("autocapitalize", "none")
            .attr("spellcheck", "false")
            .required()
            .autofocus();
        if let Some((name, _)) = self.demo {
            input = input.value(name);
        }
        kit::Field::new("username", input)
    }

    fn password(&self) -> kit::Field<'static> {
        let mut input = kit::Input::password(SignIn::PASSWORD)
            .autocomplete("current-password")
            .required();
        if let Some((_, password)) = self.demo {
            input = input.value(password);
        }
        kit::Field::new("password", input)
    }
}

pub async fn form(
    State(s): State<UiState>,
    headers: HeaderMap,
    ext: Extensions,
    Login { next }: Login,
) -> Response {
    let next = local_path(&next);
    if !s.auth_enabled {
        return Redirect::to(next).into_response();
    }
    if vouched(&s, &headers, &ext) != Vouch::Absent {
        return ProxyResume::at().next(next).redirect().into_response();
    }
    // Nobody to sign in as yet: make the admin first.
    if open_for_setup(&s).await.is_some() {
        return Setup::at().redirect().into_response();
    }
    LoginPage::new(&s, next, None).into_response()
}
