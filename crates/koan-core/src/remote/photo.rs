//! Photographs of artists, from wherever metamuse says they are.

use thiserror::Error;

/// Wikimedia refuses a caller that does not say who it is.
pub(crate) const USER_AGENT: &str = concat!(
    "koan/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/radiosilence/koan)"
);

#[derive(Debug, Error)]
pub enum PhotoError {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
}

impl PhotoError {
    /// The server answered and will not serve this address: asking for the
    /// same one again changes nothing.
    pub fn refused(&self) -> bool {
        match self {
            Self::Http(e) => e.status().is_some_and(|s| {
                s.is_client_error() && s != reqwest::StatusCode::TOO_MANY_REQUESTS
            }),
        }
    }
}

/// One client for the process, so its connections are reused; a clone shares
/// them.
pub fn client() -> reqwest::blocking::Client {
    static CLIENT: std::sync::LazyLock<reqwest::blocking::Client> =
        std::sync::LazyLock::new(|| {
            reqwest::blocking::Client::builder()
                .user_agent(USER_AGENT)
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_else(|_| reqwest::blocking::Client::new())
        });
    CLIENT.clone()
}

pub fn download(http: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>, PhotoError> {
    Ok(http.get(url).send()?.error_for_status()?.bytes()?.to_vec())
}
