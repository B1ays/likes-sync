use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    /// Credential missing, expired or revoked: the user must log in again.
    #[error("authorization required: {0}")]
    Auth(String),
    #[error("rate limited, retry after {0:?}")]
    RateLimited(Duration),
    #[error("{0}")]
    Http(#[from] reqwest::Error),
    #[error("unexpected response: {0}")]
    Parse(String),
    /// The server delivered a recognizable original format the application cannot decode.
    #[error("unsupported image format")]
    UnsupportedMedia,
    /// A temporary provider-wide safeguard deferred a file without spending its retries.
    #[error("{0}")]
    Deferred(String),
    #[error("{0}")]
    Other(#[from] anyhow::Error),
}

pub type Result<T, E = ProviderError> = std::result::Result<T, E>;
