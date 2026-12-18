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
    #[error("{0}")]
    Other(#[from] anyhow::Error),
}

pub type Result<T, E = ProviderError> = std::result::Result<T, E>;
