use axum::{
    Json,
    extract::rejection::{JsonRejection, PathRejection, QueryRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use deply_auth::PasswordHashingFailed;
use deply_core::InvalidValue;
use deply_database::DatabaseError;
use deply_deployment::{
    ControlError, DeletionError, EnvironmentError, GitHubAppError, GitHubConnectionError,
};
use deply_monitoring::MonitoringError;
use deply_secrets::SealingFailed;
use serde_json::json;

#[derive(Debug)]
pub enum ApiError {
    InvalidRequest(String),
    InvalidCredentials,
    WrongPassword,
    SecondFactorRequired,
    InvalidSecondFactor,
    TooManySecondFactors,
    InvalidSetupCode,
    Unauthenticated,
    ForeignRequest,
    NotFound,
    MethodNotAllowed,
    AlreadyExists,
    DeploymentInProgress,
    NotDeployed,
    ApplicationBusy,
    NothingToBackUp,
    ActionUnavailable,
    NotStarted(String),
    TooManyVariables,
    DomainsUnavailable,
    ServerDomainMissing,
    TwoFactorMissing,
    TwoFactorRequired,
    OwnerRequired,
    ServerAccessProtected,
    PanelPublic,
    ManagedVariable,
    DatabaseUrlTaken,
    DatabaseBusy,
    DatabaseConnected,
    GitHubConnected,
    GitHubRegistrationExpired,
    GitHubRefused,
    GitHubUnavailable,
    BodyTooLarge,
    UnsupportedMediaType,
    TooManyAttempts,
    Internal,
}

impl ApiError {
    fn parts(self) -> (StatusCode, &'static str, String) {
        let (status, code, message) = match self {
            Self::InvalidRequest(message) => {
                return (StatusCode::UNPROCESSABLE_ENTITY, "invalid_request", message);
            }
            Self::NotStarted(message) => {
                return (StatusCode::CONFLICT, "not_started", message);
            }
            Self::InvalidCredentials => (
                StatusCode::UNAUTHORIZED,
                "invalid_credentials",
                "The email or password is wrong.",
            ),
            Self::WrongPassword => (
                StatusCode::FORBIDDEN,
                "wrong_password",
                "The password is wrong.",
            ),
            Self::SecondFactorRequired => (
                StatusCode::UNAUTHORIZED,
                "second_factor_required",
                "Enter the code from your authenticator app.",
            ),
            Self::InvalidSecondFactor => (
                StatusCode::FORBIDDEN,
                "invalid_second_factor",
                "The code is wrong or was already used. Wait for the next one.",
            ),
            Self::TooManySecondFactors => (
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_second_factors",
                "Too many codes were tried. Wait 15 minutes and try again.",
            ),
            Self::InvalidSetupCode => (
                StatusCode::FORBIDDEN,
                "invalid_setup_code",
                "The setup code is wrong or expired. Run \"deply setup\" on the server to get a new one.",
            ),
            Self::Unauthenticated => (
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "Sign in to continue.",
            ),
            Self::ForeignRequest => (
                StatusCode::FORBIDDEN,
                "foreign_request",
                "This request did not come from the Deply address.",
            ),
            Self::NotFound => (StatusCode::NOT_FOUND, "not_found", "This does not exist."),
            Self::MethodNotAllowed => (
                StatusCode::METHOD_NOT_ALLOWED,
                "method_not_allowed",
                "This method is not supported here.",
            ),
            Self::AlreadyExists => (
                StatusCode::CONFLICT,
                "already_exists",
                "This name is already in use.",
            ),
            Self::DeploymentInProgress => (
                StatusCode::CONFLICT,
                "deployment_in_progress",
                "Another deployment of this application is in progress.",
            ),
            Self::NotDeployed => (
                StatusCode::CONFLICT,
                "not_deployed",
                "This application has no live version yet.",
            ),
            Self::ApplicationBusy => (
                StatusCode::CONFLICT,
                "application_busy",
                "The data of this application is being backed up or restored. Try again shortly.",
            ),
            Self::NothingToBackUp => (
                StatusCode::CONFLICT,
                "nothing_to_back_up",
                "This application keeps no data in volumes.",
            ),
            Self::ActionUnavailable => (
                StatusCode::CONFLICT,
                "action_unavailable",
                "This deployment can no longer be changed this way.",
            ),
            Self::TooManyVariables => (
                StatusCode::CONFLICT,
                "too_many_variables",
                "An application can have at most 100 variables and secrets.",
            ),
            Self::DomainsUnavailable => (
                StatusCode::CONFLICT,
                "domains_unavailable",
                "Set DEPLY_SERVER_ADDRESS to the public address of this server to use domains.",
            ),
            Self::ServerDomainMissing => (
                StatusCode::CONFLICT,
                "server_domain_missing",
                "Set the domain of the server first.",
            ),
            Self::TwoFactorMissing => (
                StatusCode::CONFLICT,
                "two_factor_missing",
                "Turn on two-factor login in your account first.",
            ),
            Self::TwoFactorRequired => (
                StatusCode::FORBIDDEN,
                "two_factor_required",
                "This account needs two-factor login.",
            ),
            Self::OwnerRequired => (
                StatusCode::FORBIDDEN,
                "owner_required",
                "Only the owner of this server can do this.",
            ),
            Self::ServerAccessProtected => (
                StatusCode::FORBIDDEN,
                "server_access_protected",
                "This application has access to the server, so only the owner can change its settings and variables.",
            ),
            Self::PanelPublic => (
                StatusCode::CONFLICT,
                "panel_public",
                "Make the panel private before you turn off two-factor login.",
            ),
            Self::ManagedVariable => (
                StatusCode::CONFLICT,
                "managed_variable",
                "This secret comes from a connected database. Disconnect the database to remove it.",
            ),
            Self::DatabaseUrlTaken => (
                StatusCode::CONFLICT,
                "database_url_taken",
                "This application already has DATABASE_URL. Remove it first.",
            ),
            Self::DatabaseBusy => (
                StatusCode::CONFLICT,
                "database_busy",
                "The database is being prepared, backed up or restored. Try again shortly.",
            ),
            Self::DatabaseConnected => (
                StatusCode::CONFLICT,
                "database_connected",
                "Disconnect every application from this database first.",
            ),
            Self::GitHubConnected => (
                StatusCode::CONFLICT,
                "github_connected",
                "Your account is already connected to GitHub. Disconnect it first.",
            ),
            Self::GitHubRegistrationExpired => (
                StatusCode::CONFLICT,
                "github_registration_expired",
                "This GitHub registration was not started here or has expired. Connect again.",
            ),
            Self::GitHubRefused => (
                StatusCode::CONFLICT,
                "github_refused",
                "GitHub refused the connection. Disconnect it and connect again.",
            ),
            Self::GitHubUnavailable => (
                StatusCode::BAD_GATEWAY,
                "github_unavailable",
                "GitHub did not respond correctly. Try again shortly.",
            ),
            Self::BodyTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "body_too_large",
                "The request is too large.",
            ),
            Self::UnsupportedMediaType => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported_media_type",
                "Send the request as application/json.",
            ),
            Self::TooManyAttempts => (
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_attempts",
                "Too many attempts. Wait a minute and try again.",
            ),
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "Something went wrong on the server.",
            ),
        };
        (status, code, message.to_owned())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = self.parts();
        let body = json!({ "error": { "code": code, "message": message } });
        (status, Json(body)).into_response()
    }
}

impl From<DatabaseError> for ApiError {
    fn from(error: DatabaseError) -> Self {
        match error {
            DatabaseError::NotFound => Self::NotFound,
            DatabaseError::AlreadyExists => Self::AlreadyExists,
            DatabaseError::InvalidSetupCode => Self::InvalidSetupCode,
            DatabaseError::DeploymentInProgress => Self::DeploymentInProgress,
            DatabaseError::NotDeployed => Self::NotDeployed,
            DatabaseError::ApplicationBusy => Self::ApplicationBusy,
            DatabaseError::NothingToBackUp => Self::NothingToBackUp,
            DatabaseError::TooManyVariables => Self::TooManyVariables,
            DatabaseError::ManagedVariable => Self::ManagedVariable,
            DatabaseError::VariableTaken => Self::DatabaseUrlTaken,
            DatabaseError::DatabaseBusy => Self::DatabaseBusy,
            DatabaseError::DatabaseConnected => Self::DatabaseConnected,
            DatabaseError::TwoFactorMissing => Self::TwoFactorMissing,
            DatabaseError::PanelPublic => Self::PanelPublic,
            DatabaseError::StaleDeployment => Self::ActionUnavailable,
            other => {
                tracing::error!(error = ?other, "database error");
                Self::Internal
            }
        }
    }
}

impl From<ControlError> for ApiError {
    fn from(error: ControlError) -> Self {
        match error {
            ControlError::Database(error)
            | ControlError::Environment(EnvironmentError::Database(error)) => error.into(),
            ControlError::Environment(EnvironmentError::Sealing(error)) => error.into(),
            ControlError::Runtime(error) => {
                tracing::error!(?error, "runtime error");
                Self::Internal
            }
            ControlError::NotStarted(failure) => Self::NotStarted(failure.message),
        }
    }
}

impl From<DeletionError> for ApiError {
    fn from(error: DeletionError) -> Self {
        match error {
            DeletionError::Control(error) => error.into(),
            DeletionError::File(error) => {
                tracing::error!(?error, "backup files were not removed");
                Self::Internal
            }
        }
    }
}

impl From<EnvironmentError> for ApiError {
    fn from(error: EnvironmentError) -> Self {
        match error {
            EnvironmentError::Database(error) => error.into(),
            EnvironmentError::Sealing(error) => error.into(),
        }
    }
}

impl From<GitHubConnectionError> for ApiError {
    fn from(error: GitHubConnectionError) -> Self {
        match error {
            GitHubConnectionError::Database(DatabaseError::AlreadyExists) => Self::GitHubConnected,
            GitHubConnectionError::Database(error) => error.into(),
            GitHubConnectionError::Sealing(error) => error.into(),
            GitHubConnectionError::GitHub(GitHubAppError::Unavailable) => Self::GitHubUnavailable,
            GitHubConnectionError::GitHub(error) => {
                tracing::warn!(?error, "GitHub connection error");
                Self::GitHubRefused
            }
        }
    }
}

impl From<SealingFailed> for ApiError {
    fn from(error: SealingFailed) -> Self {
        tracing::error!(?error, "secrets error");
        Self::Internal
    }
}

impl From<MonitoringError> for ApiError {
    fn from(error: MonitoringError) -> Self {
        tracing::error!(?error, "monitoring error");
        Self::Internal
    }
}

impl From<PasswordHashingFailed> for ApiError {
    fn from(_: PasswordHashingFailed) -> Self {
        tracing::error!("password hashing failed");
        Self::Internal
    }
}

impl From<InvalidValue> for ApiError {
    fn from(error: InvalidValue) -> Self {
        Self::InvalidRequest(error.to_string())
    }
}

impl From<JsonRejection> for ApiError {
    fn from(rejection: JsonRejection) -> Self {
        match rejection.status() {
            StatusCode::PAYLOAD_TOO_LARGE => Self::BodyTooLarge,
            StatusCode::UNSUPPORTED_MEDIA_TYPE => Self::UnsupportedMediaType,
            _ => Self::InvalidRequest(rejection.body_text()),
        }
    }
}

impl From<PathRejection> for ApiError {
    fn from(_: PathRejection) -> Self {
        Self::NotFound
    }
}

impl From<QueryRejection> for ApiError {
    fn from(rejection: QueryRejection) -> Self {
        Self::InvalidRequest(rejection.body_text())
    }
}
