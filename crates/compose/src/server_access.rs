use crate::{MountSource, Options, Service, Stack};

const HARMLESS_CAPABILITIES: [&str; 14] = [
    "AUDIT_WRITE",
    "CHOWN",
    "DAC_OVERRIDE",
    "FOWNER",
    "FSETID",
    "KILL",
    "MKNOD",
    "NET_BIND_SERVICE",
    "NET_RAW",
    "SETFCAP",
    "SETGID",
    "SETPCAP",
    "SETUID",
    "SYS_CHROOT",
];
const HARMLESS_SECURITY: [&str; 3] = [
    "no-new-privileges",
    "no-new-privileges:true",
    "no-new-privileges=true",
];
const PRIVATE_NAMESPACES: [&str; 4] = ["none", "private", "shareable", "bridge"];

impl Stack {
    #[must_use]
    pub fn server_access(&self) -> Vec<String> {
        self.services
            .iter()
            .flat_map(|service| {
                option_access(&service.options)
                    .into_iter()
                    .chain(mount_access(service))
                    .map(|access| format!("{}: {access}", service.name))
            })
            .collect()
    }
}

fn mount_access(service: &Service) -> Vec<String> {
    service
        .mounts
        .iter()
        .filter_map(|mount| match &mount.source {
            MountSource::Server(path) => Some(format!("{path} from the server")),
            MountSource::SharedVolume(name) => Some(format!("the shared volume {name}")),
            MountSource::Volume(volume) => {
                let is_plain = volume.driver.as_deref().is_none_or(|name| name == "local")
                    && volume.driver_options.is_empty();
                (!is_plain).then(|| format!("the driver of the volume {}", volume.name))
            }
            MountSource::Repository(_) => None,
        })
        .collect()
}

fn option_access(options: &Options) -> Vec<String> {
    let Options {
        is_privileged,
        added_capabilities,
        security,
        devices,
        network,
        pid,
        ipc,
        uts,
        user_namespace,
        cgroup,
        runtime,
        is_read_only: _,
        init: _,
        has_terminal: _,
        keeps_input_open: _,
        dropped_capabilities: _,
        groups: _,
        dns: _,
        dns_search: _,
        dns_options: _,
        extra_hosts: _,
        kernel_settings: _,
        temporary_directories: _,
        limits: _,
        shared_memory: _,
        stop_signal: _,
        domain: _,
    } = options;
    let is_within = |allowed: &[&str], values: &[String]| {
        values.iter().all(|value| allowed.contains(&value.as_str()))
    };
    let is_shared = |mode: &Option<String>| {
        mode.as_deref().is_some_and(|mode| {
            !PRIVATE_NAMESPACES.contains(&mode) && !mode.starts_with("service:")
        })
    };
    [
        ("privileged", *is_privileged),
        (
            "cap_add",
            !is_within(&HARMLESS_CAPABILITIES, added_capabilities),
        ),
        (
            "security_opt",
            security
                .as_ref()
                .is_some_and(|security| !is_within(&HARMLESS_SECURITY, security)),
        ),
        ("devices", !devices.is_empty()),
        ("network_mode", is_shared(network)),
        ("pid", is_shared(pid)),
        ("ipc", is_shared(ipc)),
        ("uts", is_shared(uts)),
        ("userns_mode", user_namespace.is_some()),
        ("cgroup", is_shared(cgroup)),
        ("runtime", runtime.is_some()),
    ]
    .into_iter()
    .filter(|(_, is_used)| *is_used)
    .map(|(name, _)| name.to_owned())
    .collect()
}

#[cfg(test)]
mod tests {
    use crate::{ComposeSource, RepositoryFiles, Stack, Variables};

    fn server_access(settings: &str, sections: &str) -> Vec<String> {
        let text = format!(
            "services: {{web: {{image: nginx, {settings}}}, db: {{image: nginx}}}}\n{sections}"
        );
        let files = RepositoryFiles::from([("compose.yml".to_owned(), Some(text))]);
        let stack = Stack::read(&ComposeSource {
            path: "compose.yml",
            files: &files,
            main_service: Some("web"),
            port: Some(3000),
            variables: &Variables::new(),
        });
        stack.map_or_else(|rejected| rejected.0, |stack| stack.server_access())
    }

    #[test]
    fn finds_every_way_to_the_server() {
        for (settings, sections, expected) in [
            ("privileged: true", "", "web: privileged"),
            ("cap_add: [SYS_ADMIN]", "", "web: cap_add"),
            ("cap_add: [ALL]", "", "web: cap_add"),
            (
                "security_opt: [seccomp=unconfined]",
                "",
                "web: security_opt",
            ),
            (
                "security_opt: ['no-new-privileges:false']",
                "",
                "web: security_opt",
            ),
            ("devices: [/dev/fuse]", "", "web: devices"),
            ("network_mode: host", "", "web: network_mode"),
            ("network_mode: 'container:other'", "", "web: network_mode"),
            ("pid: host", "", "web: pid"),
            ("ipc: 'container:other'", "", "web: ipc"),
            ("uts: host", "", "web: uts"),
            ("userns_mode: host", "", "web: userns_mode"),
            ("cgroup: host", "", "web: cgroup"),
            ("runtime: other", "", "web: runtime"),
            (
                "volumes: ['/var/run/docker.sock:/docker.sock']",
                "",
                "web: /var/run/docker.sock from the server",
            ),
            (
                "volumes: ['data:/data']",
                "volumes: {data: {external: true, name: other}}",
                "web: the shared volume other",
            ),
            (
                "volumes: ['data:/data']",
                "volumes: {data: {driver_opts: {type: none, o: bind, device: /}}}",
                "web: the driver of the volume data",
            ),
        ] {
            assert_eq!(server_access(settings, sections), [expected], "{settings}");
        }
    }

    #[test]
    fn allows_settings_that_stay_in_the_container() {
        for (settings, sections) in [
            ("read_only: true", ""),
            ("cap_drop: [ALL]", ""),
            ("cap_add: [NET_BIND_SERVICE]", ""),
            ("security_opt: ['no-new-privileges:true']", ""),
            ("network_mode: 'service:db'", ""),
            (
                "volumes: ['data:/data', './config:/config']",
                "volumes: {data: {}}",
            ),
        ] {
            assert!(server_access(settings, sections).is_empty(), "{settings}");
        }
    }
}
