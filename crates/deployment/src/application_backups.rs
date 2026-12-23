use std::net::IpAddr;

use deply_core::{ApplicationId, BackupId, UserId};
use deply_database::{
    ApplicationBackupRecord, ApplicationRestoreRecord, DatabaseError, LiveApplication,
};
use deply_runtime::FILES_VOLUME;
use tokio::{
    io::{copy, duplex, sink},
    sync::MutexGuard,
    time::sleep,
    try_join,
};

use crate::{
    ControlError, DeploymentEngine, Event, POLL_INTERVAL,
    backups::{BackupError, CHUNK_BYTES, FAILURE_DELAY},
    stack::{DataVolumes, Release},
};

impl DeploymentEngine {
    pub async fn data_volumes(&self, id: ApplicationId) -> Result<DataVolumes, ControlError> {
        let live = self.database.find_live_application(id).await?;
        let Some(compose) = &live.compose else {
            return Ok(DataVolumes::default());
        };
        let environment = self.environment(id).await?;
        Ok(DataVolumes::of(
            &Release::read(compose)?.stack(&environment)?,
        ))
    }

    pub async fn request_application_backup(
        &self,
        id: ApplicationId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        let volumes = self.data_volumes(id).await?.saved;
        if volumes.is_empty() {
            return Err(DatabaseError::NothingToBackUp.into());
        }
        self.database
            .request_application_backup(id, &volumes, user_id, ip)
            .await?;
        self.application_changed(id);
        Ok(())
    }

    pub async fn request_application_restore(
        &self,
        id: ApplicationId,
        backup_id: BackupId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        self.database
            .request_application_restore(id, backup_id, user_id, ip)
            .await?;
        self.application_changed(id);
        Ok(())
    }

    pub async fn run_application_backups(&self) {
        loop {
            let delay = match self.process_application_backups().await {
                Ok(()) => POLL_INTERVAL,
                Err(error) => {
                    tracing::error!(?error, "a backup task of an application failed");
                    FAILURE_DELAY
                }
            };
            sleep(delay).await;
        }
    }

    pub(crate) async fn wait_for_data(&self, id: ApplicationId) -> MutexGuard<'_, ()> {
        loop {
            let access = self.data_access.lock().await;
            let restore = self.database.find_application_restore(id).await;
            if restore.is_ok_and(|restore| restore.is_none_or(|restore| restore.is_failed)) {
                return access;
            }
            drop(access);
            sleep(POLL_INTERVAL).await;
        }
    }

    async fn process_application_backups(&self) -> Result<(), BackupError> {
        for restore in self.database.list_application_restores().await? {
            let _access = self.data_access.lock().await;
            let id = restore.application_id;
            let is_failed = self.restore_application(&restore).await?;
            self.database
                .finish_application_restore(id, is_failed)
                .await?;
            self.application_changed(id);
        }
        while let Some(backup) = self.database.next_application_backup().await? {
            let _access = self.data_access.lock().await;
            if let Err(error) = self.run_application_backup(&backup).await {
                tracing::error!(application = %backup.application_id, ?error, "backup failed");
            }
        }
        Ok(())
    }

    async fn run_application_backup(
        &self,
        backup: &ApplicationBackupRecord,
    ) -> Result<(), BackupError> {
        let id = backup.application_id;
        let (mut writer, reader) = duplex(CHUNK_BYTES);
        let dump = async move {
            self.runtime
                .back_up_volumes(id, &backup.volumes, &mut writer)
                .await?;
            Ok(())
        };
        let size = self.write_backup(id.0, backup.id, reader, dump).await;
        self.database
            .finish_application_backup(backup.id, size.as_ref().ok().copied())
            .await?;
        self.application_changed(id);
        size?;
        for expired in self.database.list_expired_application_backups(id).await? {
            self.delete_backup_file(id.0, expired).await?;
            self.database.forget_application_backup(expired).await?;
        }
        Ok(())
    }

    async fn restore_application(
        &self,
        restore: &ApplicationRestoreRecord,
    ) -> Result<bool, BackupError> {
        let id = restore.application_id;
        let backup = self
            .database
            .find_application_backup(id, restore.backup_id)
            .await?;
        if restore.safety_backup_id.is_none()
            && let Err(error) = self.decrypt(id.0, backup.id, &mut sink()).await
        {
            tracing::error!(application = %id, ?error, "the backup cannot be read");
            return Ok(true);
        }
        let live = self.database.find_live_application(id).await?;
        self.runtime.stop_application(live.deployment_id).await?;
        let safety = if let Some(safety) = restore.safety_backup_id {
            self.database.find_application_backup(id, safety).await?
        } else {
            let safety = self
                .database
                .application_backup_before_restore(id, &backup.volumes)
                .await?;
            if let Err(error) = self.run_application_backup(&safety).await {
                tracing::error!(application = %id, ?error, "the current data was not backed up");
                self.start_again(&live).await;
                return Ok(true);
            }
            self.database.save_safety_backup(id, safety.id).await?;
            safety
        };
        let loaded = self.load_volumes(&backup).await;
        if let Err(error) = &loaded {
            tracing::error!(application = %id, ?error, "the backup was not restored");
            self.load_volumes(&safety).await?;
        }
        if backup.volumes.iter().any(|volume| volume == FILES_VOLUME)
            && let Err(failure) = self.place_live_files(&live, live.deployment_id).await
        {
            tracing::error!(application = %id, ?failure, "repository files were not placed");
        }
        self.start_again(&live).await;
        Ok(loaded.is_err())
    }

    async fn start_again(&self, live: &LiveApplication) {
        if live.application.is_stopped {
            return;
        }
        if let Err(error) = self.launch(live, false).await {
            tracing::error!(application = %live.application.id, ?error, "application was not started");
        }
    }

    async fn load_volumes(&self, backup: &ApplicationBackupRecord) -> Result<(), BackupError> {
        let id = backup.application_id;
        let (mut writer, mut reader) = duplex(CHUNK_BYTES);
        let read = async move { self.decrypt(id.0, backup.id, &mut writer).await };
        let load = async {
            self.runtime
                .restore_volumes(id, &backup.volumes, &mut reader)
                .await?;
            copy(&mut reader, &mut sink()).await?;
            Ok(())
        };
        try_join!(read, load)?;
        Ok(())
    }

    fn application_changed(&self, application_id: ApplicationId) {
        self.events
            .publish(Event::ApplicationChanged { application_id });
    }
}
