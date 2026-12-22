use std::time::Duration;

use deply_core::{ApplicationId, DeploymentId, Version};
use deply_database::DatabaseError;
use deply_runtime::ApplicationLogLine;
use futures_util::StreamExt;
use serde::Serialize;
use time::OffsetDateTime;
use tokio::{sync::mpsc, time::sleep};

use crate::DeploymentEngine;

const RECONNECT_DELAY: Duration = Duration::from_secs(2);

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ApplicationLog {
    Source { version: Version },
    Line(ApplicationLogLine),
}

impl DeploymentEngine {
    pub async fn stream_logs(
        &self,
        id: ApplicationId,
        output: mpsc::Sender<ApplicationLog>,
    ) -> Result<(), DatabaseError> {
        tokio::select! {
            () = output.closed() => Ok(()),
            result = self.follow_live_versions(id, &output) => result,
        }
    }

    async fn follow_live_versions(
        &self,
        id: ApplicationId,
        output: &mpsc::Sender<ApplicationLog>,
    ) -> Result<(), DatabaseError> {
        let mut followed = None;
        let mut last_line_at = None;
        loop {
            match self.database.find_live_application(id).await {
                Err(DatabaseError::NotDeployed) => {}
                Err(error) => return Err(error),
                Ok(live) => {
                    if followed != Some(live.deployment_id) {
                        let version = self
                            .database
                            .find_deployment(live.deployment_id)
                            .await?
                            .version;
                        output.send(ApplicationLog::Source { version }).await.ok();
                        followed = Some(live.deployment_id);
                        last_line_at = None;
                    }
                    self.follow_container(live.deployment_id, &mut last_line_at, output)
                        .await;
                }
            }
            sleep(RECONNECT_DELAY).await;
        }
    }

    async fn follow_container(
        &self,
        id: DeploymentId,
        last_line_at: &mut Option<OffsetDateTime>,
        output: &mpsc::Sender<ApplicationLog>,
    ) {
        let lines = self
            .runtime
            .follow_application_logs(id, *last_line_at)
            .await;
        let mut lines = match lines {
            Ok(lines) => lines,
            Err(error) => {
                tracing::debug!(deployment = %id, ?error, "application logs are unavailable");
                return;
            }
        };
        while let Some(Ok(line)) = lines.next().await {
            *last_line_at = Some(line.at);
            output.send(ApplicationLog::Line(line)).await.ok();
        }
    }
}
