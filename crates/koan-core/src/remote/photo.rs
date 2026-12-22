//! Photographs of artists, from wherever metamuse says they are.

use std::io::Read;

use thiserror::Error;

/// Wikimedia refuses a caller that does not say who it is.
pub(crate) const USER_AGENT: &str = concat!(
    "koan/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/radiosilence/koan)"
);

/// The most a photograph may be.
const MAX_BYTES: u64 = 16 << 20;

#[derive(Debug, Error)]
pub enum PhotoError {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("cut off: {0}")]
    Read(#[from] std::io::Error),
    #[error("more than {MAX_BYTES} bytes")]
    TooLarge,
}

impl PhotoError {
    /// The server answered and will not serve this address: asking for the
    /// same one again changes nothing.
    pub fn refused(&self) -> bool {
        match self {
            Self::Http(e) => e.status().is_some_and(|s| {
                s.is_client_error() && s != reqwest::StatusCode::TOO_MANY_REQUESTS
            }),
            Self::Read(_) => false,
            Self::TooLarge => true,
        }
    }
}

/// One client for the process, so its connections are reused; a clone shares
/// them. Over https alone, redirects included.
pub fn client() -> reqwest::blocking::Client {
    static CLIENT: std::sync::LazyLock<reqwest::blocking::Client> =
        std::sync::LazyLock::new(|| {
            reqwest::blocking::Client::builder()
                .user_agent(USER_AGENT)
                .https_only(true)
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .expect("a client with no certificates of its own")
        });
    CLIENT.clone()
}

pub fn download(http: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>, PhotoError> {
    let answer = http.get(url).send()?.error_for_status()?;
    let mut bytes = Vec::new();
    answer.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(PhotoError::TooLarge);
    }
    Ok(bytes)
}
