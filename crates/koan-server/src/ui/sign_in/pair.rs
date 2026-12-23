//! Approving a device that is waiting to be signed in, for someone without
//! the app: type the code the device shows, or follow its link here. See
//! `crate::pair`.
//!
//! Laid out like the sign-in page, since it is reached from a phone that may
//! never have opened the UI.

use askamastar::{Address as _, get, post, view};
use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use koan_kit_web as kit;

use super::Frame;
use super::session::SignOut;
use crate::auth::AuthUser;
use crate::pair::{PairError, pairings};
use crate::share::blocking;
use crate::ui::{UiState, open};

const LIMITED: &str =
    "Too many codes were tried that no device was waiting with. Try again in a minute.";

#[view("sign_in/pair.html")]
pub(super) struct PairPage {
    frame: Frame,
    shows: Shows,
}

enum Shows {
    Code {
        error: Option<&'static str>,
    },
    NoAccounts,
    Confirm {
        device: String,
        from: String,
        local: bool,
        user: String,
        pair: String,
    },
    Declined {
        device: String,
    },
    Approved {
        device: String,
        user: String,
    },
    Message {
        heading: &'static str,
        text: &'static str,
    },
}

impl PairPage {
    fn new(s: &UiState, shows: Shows) -> Self {
        Self {
            frame: Frame::new(s, "Sign in a device"),
            shows,
        }
    }

    /// The code as it is typed, formatted in place, the caret kept among the
    /// same symbols. A copy of koan-core's `remote::pair::format_code`; the
    /// two change together.
    fn code(&self) -> kit::Field<'static> {
        kit::Field::new(
            "code",
            kit::Input::text(Pair::CODE)
                .placeholder("XXXX-XXXX")
                .autocomplete("off")
                .attr("autocapitalize", "characters")
                .attr("spellcheck", "false")
                .attr("maxlength", "20")
                .required()
                .autofocus()
                .datastar(
                    "on:input",
                    "let at = el.value.slice(0, el.selectionStart).replace(/[^0-9a-z]/gi, '').length; el.value = el.value.toUpperCase().replace(/[IL]/g, '1').replace(/O/g, '0').replace(/[^0-9A-HJKMNP-TV-Z]/g, '').slice(0, 8).replace(/^.{4}(?=.)/, (m) => m + '-'); at = Math.min(at > 4 ? at + 1 : at, el.value.length); el.setSelectionRange(at, at)",
                ),
        )
    }

    fn not_me(&self, user: &str) -> kit::Button<'static> {
        kit::Button::quiet(format!("Not {user}? Sign out")).submit()
    }
}

/// The form asking for a code. Submitted, it goes to the pairing it names.
#[get("/pair")]
pub(in crate::ui) struct Pair {
    code: String,
}

pub(super) async fn code(State(s): State<UiState>, Pair { code }: Pair) -> Response {
    match code.trim() {
        "" => PairPage::new(&s, asking(&s, None)).into_response(),
        code => Pairing::at(code).redirect().into_response(),
    }
}

fn asking(s: &UiState, error: Option<&'static str>) -> Shows {
    if s.auth_enabled {
        Shows::Code { error }
    } else {
        Shows::NoAccounts
    }
}

/// "Sign in this device as you?", for the pairing an id or a code names.
#[get("/pair/{pair}")]
pub(in crate::ui) struct Pairing {
    pair: String,
}

pub(super) async fn confirm(
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    Pairing { pair }: Pairing,
) -> Response {
    if !s.auth_enabled {
        return PairPage::new(&s, Shows::NoAccounts).into_response();
    }
    let error = match pairings().info(&pair, user.user_id) {
        Ok(info) => {
            let shows = Shows::Confirm {
                from: info.from.to_string(),
                local: info.local(),
                device: info.device,
                user: user.username,
                pair,
            };
            return PairPage::new(&s, shows).into_response();
        }
        Err(PairError::Limited) => LIMITED,
        Err(_) => {
            "No device is waiting with that code. Codes last ten minutes: check the device for a new one."
        }
    };
    let page = PairPage::new(&s, asking(&s, Some(error)));
    (StatusCode::NOT_FOUND, page).into_response()
}

#[post("/pair/{pair}/approve")]
pub(in crate::ui) struct Approve {
    pair: String,
}

pub(super) async fn approve(
    s: State<UiState>,
    user: Extension<AuthUser>,
    Approve { pair }: Approve,
) -> PairPage {
    settle(s, user, pair, false).await
}

#[post("/pair/{pair}/decline")]
pub(in crate::ui) struct Decline {
    pair: String,
}

pub(super) async fn decline(
    s: State<UiState>,
    user: Extension<AuthUser>,
    Decline { pair }: Decline,
) -> PairPage {
    settle(s, user, pair, true).await
}

async fn settle(
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    pair: String,
    decline: bool,
) -> PairPage {
    if !s.auth_enabled {
        return PairPage::new(&s, Shows::NoAccounts);
    }
    let (pool, id, name) = (s.pool.clone(), user.user_id, user.username.clone());
    let settled = blocking(move || {
        let db = open(&pool)?;
        Some(pairings().settle(&db.conn, &pair, id, &name, decline))
    })
    .await;
    let shows = match settled {
        Some(Ok(info)) if decline => Shows::Declined {
            device: info.device,
        },
        Some(Ok(info)) => Shows::Approved {
            device: info.device,
            user: user.username,
        },
        Some(Err(PairError::Limited)) => Shows::Message {
            heading: "Wait a minute",
            text: LIMITED,
        },
        Some(Err(PairError::NotFound)) => Shows::Message {
            heading: "Nothing to sign in",
            text: "The device stopped waiting, or its code lapsed. Check the device for a new code.",
        },
        Some(Err(PairError::Internal(_))) | None => Shows::Message {
            heading: "Something went wrong",
            text: "The device could not be signed in. Try again.",
        },
    };
    PairPage::new(&s, shows)
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn a_waiting_device_is_approved_from_the_pair_page() {
        let f = setup(true);
        let r = send(&f.app, get("/pair/ABCD-EFGH").body(Body::empty()).unwrap()).await;
        assert_eq!(r.location(), "/auth/resume?next=%2Fpair%2FABCD-EFGH");

        let opened = crate::pair::pairings()
            .open("Living <room> TV", None, "10.0.0.8".parse().unwrap())
            .unwrap();
        let typed = opened.code.to_lowercase();
        let device = crate::pair::device(opened, true);
        let r = send(
            &f.app,
            authed(&f.state, &format!("/pair?code={typed}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(r.location(), format!("/pair/{typed}"));
        let r = send(
            &f.app,
            authed(&f.state, r.location()).body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(
            r.body
                .contains("Sign in <span class=\"normal-case\">Living &#60;room&#62; TV</span>?"),
            "{}",
            r.body
        );
        assert!(r.body.contains("<strong>alice</strong>"));
        assert!(r.body.contains("Requested from 10.0.0.8, on your network."));
        let far = crate::pair::pairings()
            .open("Far TV", None, "2001:db8::7".parse().unwrap())
            .unwrap();
        let r = send(
            &f.app,
            authed(&f.state, &format!("/pair/{}", far.code))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert!(
            r.body
                .contains("Requested from 2001:db8::7, from the internet."),
            "{}",
            r.body
        );
        drop(far);

        let post = |origin: &str| {
            Request::post(format!("/pair/{typed}/approve"))
                .header(header::HOST, HOST)
                .header(header::ORIGIN, origin)
                .header(
                    header::COOKIE,
                    format!("koan_access={}", access_token(&f.state)),
                )
                .body(Body::empty())
                .unwrap()
        };
        let r = send(&f.app, post("https://evil.test")).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        let r = send(&f.app, post(ORIGIN)).await;
        assert!(r.body.contains("Signed in"), "{}", r.body);
        let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
        let keys = queries::api_keys::list_api_keys(&db.conn, Some(1)).unwrap();
        assert_eq!(keys[0].name, "Living <room> TV");

        // Settled: the code no longer names anything.
        let r = send(&f.app, post(ORIGIN)).await;
        assert!(r.body.contains("Nothing to sign in"));
        device.join().unwrap();
    }
}
