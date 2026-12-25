use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    /// Credential missing, expired or revoked: the user must log in again.
    #[error("authorization required: {0}")]
    Auth(String),
    #[error("rate limited, retry after {0:?}")]
    RateLimited(Duration),
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error("unexpected response: {0}")]
    Parse(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub type Result<T, E = ProviderError> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::ProviderError;

    #[test]
    fn a_reason_is_said_once() {
        let e = ProviderError::Other(anyhow::anyhow!("no such name"));
        assert_eq!(format!("{:#}", anyhow::Error::from(e)), "no such name");
    }
}
