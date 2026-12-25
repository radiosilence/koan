//! A sign-in's second step, its password passed: a security key, or a code
//! from an authenticator app, or a recovery code.

use askamastar::{post, view};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use koan_auth::second_factor::{self as factor, Purpose, Ticket};
use koan_kit_web as kit;

use crate::auth::routes::{Answer, ClientIp, finish_second};
use crate::share::blocking;
use crate::ui::routes::_outside::Frame;
use crate::ui::routes::_outside::auth::signed_in;
use crate::ui::routes::_outside::local_path;
use crate::ui::routes::_outside::login::Login;
use crate::ui::routes::_outside::login::LoginPage;
use crate::ui::{Logged, UiState, open};

/// The page asking for the second factor.
#[view("_outside/login/-actions/second_step.html")]
pub struct SecondStep {
    frame: Frame,
    next: String,
    /// Holds the sign-in, and with the account's security keys, the challenge
    /// they answer.
    ticket: String,
    totp: bool,
    /// `navigator.credentials.get`'s options, as JSON.
    key_options: Option<String>,
    error: Option<&'static str>,
}

impl SecondStep {
    pub async fn new(
        s: &UiState,
        next: &str,
        ticket: String,
        held: &Ticket,
        error: Option<&'static str>,
    ) -> Self {
        let (pool, user_id) = (s.pool.clone(), held.user_id);
        let (totp, ids) = blocking(move || {
            let db = open(&pool)?;
            let factors = factor::factors(&db.conn, user_id).logged()?;
            let ids = factor::key_ids(&db.conn, user_id).logged()?;
            Some((factors.totp, ids))
        })
        .await
        .unwrap_or_default();
        let key_options = s
            .relying_party()
            .filter(|_| !ids.is_empty())
            .map(|rp| koan_auth::webauthn::request_options(&rp, &held.challenge, &ids).to_string());
        Self {
            frame: Frame::new(s, "Sign in"),
            next: next.to_owned(),
            ticket,
            totp,
            key_options,
            error,
        }
    }

    fn code(&self) -> kit::Field<'static> {
        let label = if self.totp {
            "code from your authenticator app"
        } else {
            "recovery code"
        };
        let mut input = kit::Input::text(Second::CODE)
            .autocomplete("one-time-code")
            .attr("autocapitalize", "none")
            .attr("spellcheck", "false")
            .required();
        if self.totp || self.key_options.is_none() {
            input = input.autofocus();
        }
        kit::Field::new(label, input).hint(if self.totp {
            "Lost the app? A recovery code works here too."
        } else {
            "Lost your key? Type one of your recovery codes."
        })
    }

    fn continue_button(&self) -> kit::Button<'static> {
        if self.key_options.is_none() {
            kit::Button::primary("Continue")
        } else {
            kit::Button::standard("Continue")
        }
    }

    fn key_button(&self) -> kit::Button<'static> {
        let b = kit::Button::primary("Use a security key or passkey");
        if self.totp { b } else { b.autofocus() }
    }
}

/// The second factor for a sign-in whose password passed.
#[post("/login/second")]
pub struct Second {
    ticket: String,
    #[serde(default)]
    next: String,
    #[serde(default)]
    code: String,
    /// A security key's answer, as the page's script wrote it.
    #[serde(default)]
    assertion: String,
}

pub async fn answer(State(s): State<UiState>, ClientIp(from): ClientIp, f: Second) -> Response {
    let next = local_path(&f.next);
    let answer = if f.assertion.is_empty() {
        Answer::Code(f.code)
    } else {
        serde_json::from_str(&f.assertion).map_or(Answer::Code(String::new()), Answer::Key)
    };
    let refused =
        match finish_second(&s.auth, f.ticket.clone(), answer, s.relying_party(), from).await {
            Ok((_, access, refresh)) => return signed_in(&s, next, &access, &refresh),
            Err(refused) => refused.status(),
        };
    let (status, error) = match refused {
        StatusCode::UNAUTHORIZED => (refused, "That was not right. Try again."),
        StatusCode::TOO_MANY_REQUESTS => (
            refused,
            "Too many wrong answers for this account. Try again in a minute.",
        ),
        StatusCode::LOCKED => (
            refused,
            "Too many wrong codes in a row. Sign in with a passkey, or ask an admin to turn two-step sign-in off.",
        ),
        StatusCode::CONFLICT => (
            refused,
            "This server's address takes no security keys. Use a code.",
        ),
        StatusCode::GONE => (
            StatusCode::UNAUTHORIZED,
            "That took too long or too many tries. Sign in again.",
        ),
        _ => (refused, "Signing in failed. Try again."),
    };
    // Again on the same ticket, so that its tries and its lifetime run on,
    // while it has any left; once it has none, the password is asked again.
    let is_over = matches!(
        refused,
        StatusCode::GONE | StatusCode::TOO_MANY_REQUESTS | StatusCode::LOCKED
    );
    let held = s.auth.users.tickets().get(&f.ticket, Purpose::SignIn);
    match held.filter(|_| !is_over) {
        Some(held) => {
            let page = SecondStep::new(&s, next, f.ticket, &held, Some(error)).await;
            (StatusCode::UNAUTHORIZED, page).into_response()
        }
        None => (status, LoginPage::new(&s, next, Some(error))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn two_step_sign_in_asks_for_a_code_after_the_password() {
        let f = setup(true);
        let db = Database::open(f.state.pool.path()).unwrap();
        let key = koan_auth::second_factor::totp_key(&f.state.private_pem);
        let secret = koan_auth::second_factor::begin_totp(&db.conn, &key, 1).unwrap();
        db.conn
            .execute("UPDATE totp SET confirmed = 1 WHERE user_id = 1", [])
            .unwrap();
        let code = || {
            let step = koan_auth::totp::step(koan_core::clock::unix_secs());
            format!("{:06}", koan_auth::totp::hotp(&secret, step as u64))
        };

        // The password alone opens no session: the second step's page.
        let r = send(
            &f.app,
            form("/login", "username=alice&password=hunter2&next=%2Fqueue"),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains("two-step sign-in"), "{}", r.body);
        assert!(r.cookies().is_empty());
        let ticket = input_value(&r.body, "ticket").unwrap();

        let r = send(
            &f.app,
            form(
                "/login/second",
                &format!("ticket={ticket}&code=000000&next=%2Fqueue"),
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
        assert!(r.cookies().is_empty());
        // The same ticket again, its tries running on.
        assert!(r.body.contains(&format!("value=\"{ticket}\"")));
        let ticket = input_value(&r.body, "ticket").unwrap();

        let r = send(
            &f.app,
            form(
                "/login/second",
                &format!("ticket={ticket}&code={}&next=%2Fqueue", code()),
            ),
        )
        .await;
        assert_eq!((r.status, r.location()), (StatusCode::SEE_OTHER, "/queue"));
        assert!(!r.cookie("koan_access").is_empty());

        // The ticket answered once.
        let r = send(
            &f.app,
            form("/login/second", &format!("ticket={ticket}&code={}", code())),
        )
        .await;
        assert!(r.cookies().is_empty());
    }
}
