use sqlx::error::ErrorKind;

#[derive(Debug, thiserror::Error)]
pub enum DatabaseError {
    #[error("the record does not exist")]
    NotFound,
    #[error("a record with this name already exists")]
    AlreadyExists,
    #[error("the setup code is wrong or expired")]
    InvalidSetupCode,
    #[error("another deployment of this application is in progress")]
    DeploymentInProgress,
    #[error("the application has too many variables")]
    TooManyVariables,
    #[error("the variable is managed by a connected database")]
    ManagedVariable,
    #[error("the application already has this variable")]
    VariableTaken,
    #[error("the database is not ready or is being backed up or restored")]
    DatabaseBusy,
    #[error("applications are still connected to the database")]
    DatabaseConnected,
    #[error("the data of the application is being backed up or restored")]
    ApplicationBusy,
    #[error("the application keeps no data that can be backed up")]
    NothingToBackUp,
    #[error("the application has no live version")]
    NotDeployed,
    #[error("two-factor login is off")]
    TwoFactorMissing,
    #[error("the panel is public")]
    PanelPublic,
    #[error("the deployment changed state in the meantime")]
    StaleDeployment,
    #[error("another Deply server already uses this database")]
    AnotherServerIsRunning,
    #[error("database query failed")]
    Query(#[source] sqlx::Error),
}

impl From<sqlx::Error> for DatabaseError {
    fn from(error: sqlx::Error) -> Self {
        let kind = error.as_database_error().map(|error| error.kind());
        match (&error, kind) {
            (sqlx::Error::RowNotFound, _) | (_, Some(ErrorKind::ForeignKeyViolation)) => {
                Self::NotFound
            }
            (_, Some(ErrorKind::UniqueViolation)) => Self::AlreadyExists,
            _ => Self::Query(error),
        }
    }
}
