use std::{
    net::{IpAddr, Ipv4Addr, UdpSocket},
    path::Path,
    sync::{Mutex, PoisonError},
};

use serde::Serialize;
use sysinfo::{Disks, Error, System};

const DOCUMENTATION_ADDRESS: (Ipv4Addr, u16) = (Ipv4Addr::new(192, 0, 2, 1), 9);

#[derive(Clone, Debug, Default, Serialize)]
pub struct ServerUsage {
    pub name: Option<String>,
    pub address: Option<IpAddr>,
    pub cpu_percent: f32,
    pub memory_used_bytes: u64,
    pub memory_total_bytes: u64,
    pub disk_used_bytes: u64,
    pub disk_total_bytes: u64,
}

pub struct ServerStatus {
    address: Option<IpAddr>,
    system: Mutex<System>,
    current: Mutex<ServerUsage>,
}

impl ServerStatus {
    pub fn new() -> Result<Self, Error> {
        let status = Self {
            address: outgoing_address(),
            system: Mutex::new(System::new()?),
            current: Mutex::default(),
        };
        status.refresh();
        Ok(status)
    }

    pub fn current(&self) -> ServerUsage {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn refresh(&self) {
        let mut system = self.system.lock().unwrap_or_else(PoisonError::into_inner);
        system.refresh_cpu_usage();
        system.refresh_memory();
        let disks = Disks::new_with_refreshed_list().ok();
        let (disk_total_bytes, disk_free_bytes) = disks
            .iter()
            .flat_map(|disks| disks.iter())
            .find(|disk| disk.mount_point() == Path::new("/"))
            .map_or((0, 0), |disk| (disk.total_space(), disk.available_space()));
        let usage = ServerUsage {
            name: System::host_name().ok(),
            address: self.address,
            cpu_percent: system.global_cpu_usage(),
            memory_used_bytes: system.used_memory(),
            memory_total_bytes: system.total_memory(),
            disk_used_bytes: disk_total_bytes.saturating_sub(disk_free_bytes),
            disk_total_bytes,
        };
        *self.current.lock().unwrap_or_else(PoisonError::into_inner) = usage;
    }
}

fn outgoing_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect(DOCUMENTATION_ADDRESS).ok()?;
    Some(socket.local_addr().ok()?.ip())
}
