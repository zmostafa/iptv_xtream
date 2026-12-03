use std::fmt;

#[derive(Debug)]
pub enum ApiError {
    NetworkError(String),
    InvalidResponse(String),
    AuthenticationFailed,
    /// The panel's flood protection answered (HTTP 469/429/503). Panels typically block the
    /// client for minutes after a burst of requests.
    RateLimited,
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::NetworkError(msg) => write!(f, "Network error: {}", msg),
            ApiError::InvalidResponse(msg) => write!(f, "Invalid response: {}", msg),
            ApiError::AuthenticationFailed => write!(f, "Wrong server URL, username or password."),
            ApiError::RateLimited => write!(
                f,
                "The server is limiting requests from this device. Wait a few minutes and try again."
            ),
        }
    }
}

impl std::error::Error for ApiError {}
