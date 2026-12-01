use thiserror::Error;

pub type AppResult<T> = Result<T, AppError>;

/// Unified domain & infrastructure error type across Xboard crates.
/// Aligns with legacy `App\Helpers\ResponseEnum` and `App\Exceptions\ApiException`.
#[derive(Debug, Error)]
pub enum AppError {
    /// Request payload or query validation failure (HTTP 422)
    #[error("{message}")]
    Validation {
        message: String,
        errors: Option<serde_json::Value>,
    },

    /// Missing or invalid credentials / expired token (HTTP 401)
    #[error("{0}")]
    Unauthorized(String),

    /// Insufficient privileges, banned user, or disabled machine (HTTP 403)
    #[error("{0}")]
    Forbidden(String),

    /// Requested entity does not exist (HTTP 404)
    #[error("{0}")]
    NotFound(String),

    /// Rate limit exceeded (HTTP 429)
    #[error("{0}")]
    TooManyRequests(String),

    /// Explicit business rule rejection (aligns with `ApiException`)
    #[error("{message}")]
    Business {
        http_status: u16,
        code: u32,
        message: String,
    },

    /// PostgreSQL / SQLx error (logged internally, sanitized 500 response externally)
    #[error("数据库服务异常")]
    Database(#[from] sqlx::Error),

    /// Redis error (logged internally, sanitized 500 response externally)
    #[error("缓存服务异常")]
    Redis(#[from] redis::RedisError),

    /// Unexpected internal error (HTTP 500)
    #[error("服务器内部错误")]
    Internal(#[from] anyhow::Error),
}

impl AppError {
    pub fn validation(message: impl Into<String>) -> Self {
        Self::Validation {
            message: message.into(),
            errors: None,
        }
    }

    pub fn validation_with_details(
        message: impl Into<String>,
        errors: serde_json::Value,
    ) -> Self {
        Self::Validation {
            message: message.into(),
            errors: Some(errors),
        }
    }

    pub fn business(http_status: u16, code: u32, message: impl Into<String>) -> Self {
        Self::Business {
            http_status,
            code,
            message: message.into(),
        }
    }

    /// Maps the error variant to its HTTP status code.
    pub fn http_status_code(&self) -> u16 {
        match self {
            Self::Validation { .. } => 422,
            Self::Unauthorized(_) => 401,
            Self::Forbidden(_) => 403,
            Self::NotFound(_) => 404,
            Self::TooManyRequests(_) => 429,
            Self::Business { http_status, .. } => *http_status,
            Self::Database(_) | Self::Redis(_) | Self::Internal(_) => 500,
        }
    }

    /// Public user-facing message (sanitizes internal storage errors).
    pub fn client_message(&self) -> &str {
        match self {
            Self::Validation { message, .. } => message,
            Self::Unauthorized(msg) => msg,
            Self::Forbidden(msg) => msg,
            Self::NotFound(msg) => msg,
            Self::TooManyRequests(msg) => msg,
            Self::Business { message, .. } => message,
            Self::Database(_) | Self::Redis(_) | Self::Internal(_) => "服务器错误",
        }
    }

    pub fn validation_errors(&self) -> Option<&serde_json::Value> {
        match self {
            Self::Validation { errors, .. } => errors.as_ref(),
            _ => None,
        }
    }
}
