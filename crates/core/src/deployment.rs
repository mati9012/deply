use std::fmt;

use serde::{Serialize, Serializer};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum DeploymentStatus {
    Queued,
    Preparing,
    Building,
    Built,
    Starting,
    HealthChecking,
    SwitchingTraffic,
    Live,
    Successful,
    Failed,
    Cancelled,
}

impl DeploymentStatus {
    #[must_use]
    pub fn can_become(self, next: Self) -> bool {
        use DeploymentStatus::{
            Building, Built, Cancelled, Failed, HealthChecking, Live, Preparing, Queued, Starting,
            Successful, SwitchingTraffic,
        };
        match (self, next) {
            (Queued, Preparing)
            | (Preparing, Building | Starting)
            | (Building, Built)
            | (Built, Starting)
            | (Starting, HealthChecking)
            | (HealthChecking, SwitchingTraffic)
            | (SwitchingTraffic, Live)
            | (Live, Successful) => true,
            (SwitchingTraffic, Cancelled) => false,
            (current, Failed | Queued | Cancelled) => current.is_active(),
            _ => false,
        }
    }

    #[must_use]
    pub fn is_active(self) -> bool {
        !matches!(
            self,
            Self::Live | Self::Successful | Self::Failed | Self::Cancelled
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, sqlx::Type)]
#[sqlx(transparent)]
pub struct Version(i32);

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "v0.1.{}", self.0)
    }
}

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
    pub is_transient: bool,
}

impl Failure {
    #[must_use]
    pub fn permanent(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            is_transient: false,
        }
    }

    #[must_use]
    pub fn transient(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            is_transient: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DeploymentStatus::{
        Building, Built, Cancelled, Failed, HealthChecking, Live, Preparing, Queued, Starting,
        Successful, SwitchingTraffic,
    };

    #[test]
    fn follows_the_pipeline_in_order() {
        let pipeline = [
            Queued,
            Preparing,
            Building,
            Built,
            Starting,
            HealthChecking,
            SwitchingTraffic,
            Live,
            Successful,
        ];
        for pair in pipeline.windows(2) {
            assert!(pair[0].can_become(pair[1]));
        }
    }

    #[test]
    fn never_skips_the_health_check() {
        assert!(!Starting.can_become(SwitchingTraffic));
        assert!(!Built.can_become(Live));
        assert!(!HealthChecking.can_become(Live));
    }

    #[test]
    fn cannot_be_cancelled_while_traffic_moves() {
        assert!(HealthChecking.can_become(Cancelled));
        assert!(!SwitchingTraffic.can_become(Cancelled));
        assert!(!Live.can_become(Cancelled));
    }

    #[test]
    fn finished_deployments_cannot_fail_or_restart() {
        for status in [Live, Successful, Failed] {
            assert!(!status.can_become(Failed));
            assert!(!status.can_become(Queued));
        }
    }
}
