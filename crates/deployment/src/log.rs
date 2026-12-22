use deply_core::DeploymentId;
use deply_database::Database;
use tokio::{sync::mpsc, task::JoinHandle};

const PENDING_LINES: usize = 256;
const MAX_LINES: usize = 5000;

pub struct DeploymentLog {
    sender: mpsc::Sender<String>,
    writer: JoinHandle<()>,
}

impl DeploymentLog {
    pub fn open(database: Database, id: DeploymentId) -> Self {
        let (sender, receiver) = mpsc::channel(PENDING_LINES);
        Self {
            sender,
            writer: tokio::spawn(store(database, id, receiver)),
        }
    }

    pub fn sender(&self) -> mpsc::Sender<String> {
        self.sender.clone()
    }

    pub async fn write(&self, message: &str) {
        self.sender.send(message.to_owned()).await.ok();
    }

    pub async fn close(self) {
        drop(self.sender);
        if let Err(error) = self.writer.await {
            tracing::error!(?error, "deployment log writer stopped");
        }
    }
}

async fn store(database: Database, id: DeploymentId, mut lines: mpsc::Receiver<String>) {
    let mut stored = 0;
    while let Some(line) = lines.recv().await {
        stored += 1;
        let message = match stored {
            ..MAX_LINES => line.as_str(),
            MAX_LINES => "The log is too long. The remaining lines were not saved.",
            _ => continue,
        };
        if let Err(error) = database.append_log(id, message).await {
            tracing::error!(deployment = %id, ?error, "log line was not saved");
        }
    }
}
