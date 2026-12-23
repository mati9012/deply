use std::{collections::HashMap, path::Path, time::Duration};

use bollard::{
    errors::Error as DockerError,
    query_parameters::{ListImagesOptionsBuilder, RemoveImageOptions},
};
use deply_core::Failure;
use sysinfo::Disks;
use tokio::time::sleep;

use super::{CONFLICT, DockerRuntime, optional};
use crate::RuntimeError;

const DISK_CHECK_INTERVAL: Duration = Duration::from_secs(2);
const BYTES_PER_GIGABYTE: u64 = 1024 * 1024 * 1024;

impl DockerRuntime {
    pub(super) async fn within_disk_space<T>(
        &self,
        work: impl Future<Output = Result<T, Failure>>,
    ) -> Result<T, Failure> {
        tokio::select! {
            biased;
            failure = self.disk_full() => Err(failure),
            result = work => result,
        }
    }

    async fn disk_full(&self) -> Failure {
        while free_bytes(&self.data_directory).is_none_or(|free| free >= self.minimum_free_bytes) {
            sleep(DISK_CHECK_INTERVAL).await;
        }
        Failure::permanent(
            "disk_full",
            format!(
                "The server has less than {} GB of free disk space, so the version was not prepared. Running applications are not affected.",
                self.minimum_free_bytes.div_ceil(BYTES_PER_GIGABYTE)
            ),
        )
    }

    pub(super) async fn remove_images_except(
        &self,
        used: &[String],
        replaced: &[String],
    ) -> Result<(), RuntimeError> {
        let prefix = format!("{}/", self.instance);
        let options = ListImagesOptionsBuilder::new()
            .filters(&HashMap::from([("reference", vec![format!("{prefix}*")])]))
            .build();
        for image in self.docker.list_images(Some(options)).await? {
            if used.contains(&image.id) {
                continue;
            }
            for tag in image
                .repo_tags
                .iter()
                .filter(|tag| tag.starts_with(&prefix))
            {
                self.remove_image(tag).await?;
            }
        }
        let options = ListImagesOptionsBuilder::new()
            .filters(&HashMap::from([("dangling", vec!["true"])]))
            .build();
        for image in self.docker.list_images(Some(options)).await? {
            if replaced.contains(&image.id) && !used.contains(&image.id) {
                self.remove_image(&image.id).await?;
            }
        }
        Ok(())
    }

    async fn remove_image(&self, name: &str) -> Result<(), RuntimeError> {
        match optional(
            self.docker
                .remove_image(name, None::<RemoveImageOptions>, None)
                .await,
        ) {
            Err(DockerError::DockerResponseServerError {
                status_code: CONFLICT,
                ..
            }) => tracing::debug!(image = name, "an old image is still used"),
            result => {
                if result?.is_some() {
                    tracing::info!(image = name, "an old image was removed");
                }
            }
        }
        Ok(())
    }
}

fn free_bytes(directory: &Path) -> Option<u64> {
    Disks::new_with_refreshed_list()
        .ok()?
        .iter()
        .filter(|disk| directory.starts_with(disk.mount_point()))
        .max_by_key(|disk| disk.mount_point().components().count())
        .map(sysinfo::Disk::available_space)
}
