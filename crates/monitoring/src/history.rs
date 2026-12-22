use std::{collections::VecDeque, time::Instant};

use deply_core::DeploymentId;
use deply_runtime::ContainerUsage;
use serde::Serialize;
use time::OffsetDateTime;

const SAMPLES_PER_HOUR: usize = 360;
const MILLIS_PER_CORE: f64 = 1000.0;

#[derive(Clone, Debug, Serialize)]
pub struct Sample {
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub cpu_percent: f64,
    pub memory_bytes: u64,
}

struct Reading {
    deployment_id: DeploymentId,
    cpu_nanoseconds: u64,
    taken_at: Instant,
}

#[derive(Default)]
pub struct History {
    previous: Option<Reading>,
    samples: VecDeque<Sample>,
}

impl History {
    pub fn samples(&self) -> Vec<Sample> {
        self.samples.iter().cloned().collect()
    }

    pub fn record(
        &mut self,
        deployment_id: DeploymentId,
        usage: ContainerUsage,
        cpu_millis: i32,
        now: Instant,
    ) {
        let previous = self.previous.replace(Reading {
            deployment_id,
            cpu_nanoseconds: usage.cpu_nanoseconds,
            taken_at: now,
        });
        let Some(previous) = previous.filter(|previous| {
            previous.deployment_id == deployment_id
                && previous.cpu_nanoseconds <= usage.cpu_nanoseconds
        }) else {
            return;
        };
        let elapsed = now.duration_since(previous.taken_at).as_secs_f64();
        if elapsed <= 0.0 {
            return;
        }
        let used =
            std::time::Duration::from_nanos(usage.cpu_nanoseconds - previous.cpu_nanoseconds)
                .as_secs_f64();
        let available_cores = f64::from(cpu_millis) / MILLIS_PER_CORE;
        self.samples.push_back(Sample {
            at: OffsetDateTime::now_utc(),
            cpu_percent: (used / elapsed / available_cores * 100.0).clamp(0.0, 100.0),
            memory_bytes: usage.memory_bytes,
        });
        if self.samples.len() > SAMPLES_PER_HOUR {
            self.samples.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{History, SAMPLES_PER_HOUR};
    use deply_core::DeploymentId;
    use deply_runtime::ContainerUsage;
    use std::time::{Duration, Instant};

    fn usage(cpu_seconds: u64) -> ContainerUsage {
        ContainerUsage {
            cpu_nanoseconds: Duration::from_secs(cpu_seconds).as_nanos() as u64,
            memory_bytes: 1024,
        }
    }

    #[test]
    fn reports_cpu_as_a_share_of_the_limit() {
        let mut history = History::default();
        let id = DeploymentId::generate();
        let start = Instant::now();
        history.record(id, usage(10), 500, start);
        assert!(history.samples().is_empty());
        history.record(id, usage(11), 500, start + Duration::from_secs(10));
        assert!((history.samples()[0].cpu_percent - 20.0).abs() < 0.001);
    }

    #[test]
    fn ignores_the_gap_between_versions_and_restarts() {
        let mut history = History::default();
        let start = Instant::now();
        let id = DeploymentId::generate();
        history.record(id, usage(10), 1000, start);
        history.record(id, usage(1), 1000, start + Duration::from_secs(10));
        history.record(
            DeploymentId::generate(),
            usage(5),
            1000,
            start + Duration::from_secs(20),
        );
        assert!(history.samples().is_empty());
    }

    #[test]
    fn keeps_one_hour() {
        let mut history = History::default();
        let id = DeploymentId::generate();
        let start = Instant::now();
        for step in 0..=(SAMPLES_PER_HOUR as u64 + 50) {
            history.record(
                id,
                usage(step),
                1000,
                start + Duration::from_secs(step * 10),
            );
        }
        assert_eq!(history.samples().len(), SAMPLES_PER_HOUR);
    }
}
