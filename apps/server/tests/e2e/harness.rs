use std::{
    io::{ErrorKind, Write},
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicU16, Ordering},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use deply::{Config, GitHub, PublicAccess, Resolver, RuntimeConfig, issue_setup_code, serve};
use reqwest::{Client, Method, Response, StatusCode, header};
use serde_json::{Value, json};
use tokio::{
    net::TcpListener,
    task::JoinHandle,
    time::{Instant, sleep},
};
use uuid::Uuid;

use crate::github::FakeGitHub;

const GIT_IMAGE: &str = "deply-e2e-git-server";
const GIT_HOST: &str = "git-server.test";
const FIRST_EPHEMERAL_PORT: u16 = 32768;
static NEXT_PORT: AtomicU16 = AtomicU16::new(20000);
const PUSH_CHECK_INTERVAL: Duration = Duration::from_millis(500);
const READY_DEADLINE: Duration = Duration::from_secs(60);
const DEPLOYMENT_DEADLINE: Duration = Duration::from_secs(180);
pub const BASE: &str = "FROM scratch\nADD base.tar /";
pub const OWNER_EMAIL: &str = "owner@example.test";
pub const OWNER_PASSWORD: &str = "correct horse battery staple";

pub struct Stack {
    pub instance: String,
    pub address: SocketAddr,
    pub proxy_port: u16,
    pub public_access: Option<PublicAccess>,
    pub resolver: Resolver,
    pub minimum_free_bytes: u64,
    postgres_port: u16,
    git_port: u16,
    pub github: FakeGitHub,
    server: Option<JoinHandle<Result<()>>>,
    client: Client,
}

impl Stack {
    pub async fn start() -> Result<Self> {
        let instance = format!("deply-e2e-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let github = FakeGitHub::start(format!("{instance}-git")).await?;
        let mut stack = Self {
            github,
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, free_port().await?)),
            proxy_port: free_port().await?,
            public_access: None,
            resolver: Resolver::default(),
            minimum_free_bytes: 0,
            postgres_port: free_port().await?,
            git_port: free_port().await?,
            server: None,
            client: new_client()?,
            instance,
        };
        stack.start_postgres().await?;
        stack.start_git_server()?;
        stack.start_server().await?;
        Ok(stack)
    }

    pub fn postgres_image() -> Result<&'static str> {
        include_str!("../../../../compose.yml")
            .lines()
            .find_map(|line| line.trim().strip_prefix("image: "))
            .context("compose.yml has no PostgreSQL image")
    }

    async fn start_postgres(&self) -> Result<()> {
        let name = format!("{}-postgres", self.instance);
        docker(&[
            "run",
            "--detach",
            "--name",
            &name,
            "--env",
            "POSTGRES_PASSWORD=e2e",
            "--publish",
            &format!("127.0.0.1:{}:5432", self.postgres_port),
            Self::postgres_image()?,
        ])?;
        let deadline = Instant::now() + READY_DEADLINE;
        while docker(&[
            "exec",
            &name,
            "pg_isready",
            "--host",
            "127.0.0.1",
            "--username",
            "postgres",
        ])
        .is_err()
        {
            ensure!(Instant::now() < deadline, "PostgreSQL did not start");
            sleep(Duration::from_millis(200)).await;
        }
        Ok(())
    }

    fn start_git_server(&self) -> Result<()> {
        let context = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/e2e/git-server");
        docker(&[
            "build",
            "--quiet",
            "--tag",
            GIT_IMAGE,
            &context.to_string_lossy(),
        ])?;
        let network = format!("{}-build", self.instance);
        docker(&["network", "create", &network])?;
        docker(&[
            "run",
            "--detach",
            "--name",
            &format!("{}-git", self.instance),
            "--network",
            &network,
            "--network-alias",
            GIT_HOST,
            "--publish",
            &format!("127.0.0.1:{0}:{0}", self.git_port),
            "--env",
            &format!("PORT={}", self.git_port),
            GIT_IMAGE,
        ])?;
        Ok(())
    }

    pub fn config(&self) -> Result<Config> {
        let git_address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.git_port));
        Ok(Config {
            listen: self.address,
            public_url: format!("http://{}", self.address).parse()?,
            proxy_port: self.proxy_port,
            public_access: self.public_access.clone(),
            resolver: self.resolver.clone(),
            secret_key_file: self.secret_key_file(),
            backup_directory: self.backup_directory(),
            panel_directory: std::env::temp_dir().join(&self.instance).join("panel"),
            database: format!(
                "postgres://postgres:e2e@127.0.0.1:{}/postgres",
                self.postgres_port
            )
            .parse()?,
            github: GitHub::new(
                self.git_origin().parse()?,
                self.github.url().parse()?,
                Client::builder().no_proxy().resolve(GIT_HOST, git_address),
            )?,
            push_check_interval: PUSH_CHECK_INTERVAL,
            runtime: RuntimeConfig {
                instance: self.instance.clone(),
                socket: docker_socket()?,
                allows_rootful_docker: true,
                minimum_free_bytes: self.minimum_free_bytes,
            },
        })
    }

    pub fn git_origin(&self) -> String {
        format!("http://{GIT_HOST}:{}/cgi-bin/git", self.git_port)
    }

    pub fn secret_key_file(&self) -> PathBuf {
        std::env::temp_dir().join(&self.instance).join("secret.key")
    }

    pub fn backup_directory(&self) -> PathBuf {
        std::env::temp_dir().join(&self.instance).join("backups")
    }

    pub async fn start_server(&mut self) -> Result<()> {
        let listener = self.listen().await?;
        let server = tokio::spawn(serve(self.config()?, listener, std::future::pending()));
        let deadline = Instant::now() + READY_DEADLINE;
        loop {
            if server.is_finished() {
                server.await??;
                bail!("the server stopped during startup");
            }
            let health = self
                .client
                .get(self.url("/health"))
                .timeout(Duration::from_secs(1))
                .send()
                .await;
            if health.is_ok_and(|response| response.status() == StatusCode::OK) {
                break;
            }
            ensure!(Instant::now() < deadline, "the server did not start");
            sleep(Duration::from_millis(100)).await;
        }
        self.server = Some(server);
        Ok(())
    }

    async fn listen(&self) -> Result<TcpListener> {
        let deadline = Instant::now() + READY_DEADLINE;
        loop {
            match TcpListener::bind(self.address).await {
                Err(error) if error.kind() == ErrorKind::AddrInUse && Instant::now() < deadline => {
                    sleep(Duration::from_millis(100)).await;
                }
                result => return Ok(result?),
            }
        }
    }

    pub async fn crash_server(&mut self) -> Result<()> {
        if let Some(server) = self.server.take() {
            server.abort();
            server.await.ok();
        }
        self.client = new_client()?;
        Ok(())
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    pub async fn setup_code(&self) -> Result<String> {
        let mut output = Vec::new();
        issue_setup_code(self.config()?, &mut output).await?;
        let output = String::from_utf8(output)?;
        let code = output
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("Setup code: "))
            .with_context(|| format!("no setup code in {output:?}"))?;
        Ok(code.to_owned())
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Response> {
        let mut request = self.client.request(method, self.url(path));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        Ok(request.send().await?)
    }

    pub async fn register(&self) -> Result<Owner<'_>> {
        let body = json!({
            "setup_code": self.setup_code().await?,
            "email": OWNER_EMAIL,
            "password": OWNER_PASSWORD
        });
        let response = self
            .send(Method::POST, "/api/v1/auth/register", &[], Some(&body))
            .await?;
        ensure!(
            response.status() == StatusCode::CREATED,
            "registration failed"
        );
        Ok(Owner {
            stack: self,
            cookie: session_cookie(&response)?,
        })
    }

    pub fn publish(&self, repository: &str, dockerfile: &str) -> Result<String> {
        self.push(repository, &[], dockerfile.as_bytes())
    }

    pub fn publish_files(&self, repository: &str, files: &[(&str, &str)]) -> Result<String> {
        let directory = std::env::temp_dir()
            .join(&self.instance)
            .join(Uuid::new_v4().to_string());
        for (path, contents) in files {
            let path = directory.join(path);
            std::fs::create_dir_all(path.parent().context("no directory")?)?;
            std::fs::write(path, contents)?;
        }
        let archive = Command::new("tar")
            .args(["--no-xattrs", "-cf", "-", "."])
            .env("COPYFILE_DISABLE", "1")
            .current_dir(&directory)
            .output()?;
        ensure!(archive.status.success(), "the fixture was not packed");
        self.push(repository, &["files"], &archive.stdout)
    }

    fn push(&self, repository: &str, options: &[&str], contents: &[u8]) -> Result<String> {
        let mut child = Command::new("docker")
            .args([
                "exec",
                "--interactive",
                &format!("{}-git", self.instance),
                "publish",
                repository,
                "main",
            ])
            .args(options)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .context("no standard input")?
            .write_all(contents)?;
        let output = child.wait_with_output()?;
        ensure!(output.status.success(), "the fixture was not published");
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    }

    pub async fn visit(&self, hostname: &str, path: &str) -> Result<(StatusCode, String)> {
        let response = self
            .client
            .get(format!("http://127.0.0.1:{}{path}", self.proxy_port))
            .header(header::HOST, hostname)
            .send()
            .await?;
        let status = response.status();
        Ok((status, response.text().await?.trim().to_owned()))
    }

    pub async fn visit_when_ready(&self, hostname: &str, path: &str) -> Result<String> {
        let deadline = Instant::now() + READY_DEADLINE;
        loop {
            let (status, body) = self.visit(hostname, path).await?;
            if status == StatusCode::OK {
                return Ok(body);
            }
            ensure!(Instant::now() < deadline, "{hostname} stays at {status}");
            sleep(Duration::from_millis(100)).await;
        }
    }

    pub fn query(&self, sql: &str) -> Result<String> {
        docker(&[
            "exec",
            &format!("{}-postgres", self.instance),
            "psql",
            "--username",
            "postgres",
            "--tuples-only",
            "--no-align",
            "--command",
            sql,
        ])
    }

    pub fn application_containers(&self) -> Result<Vec<String>> {
        self.containers("app")
    }

    pub fn proxy_reloads(&self) -> Result<usize> {
        let logs = Command::new("docker")
            .args(["logs", &format!("{}-proxy", self.instance)])
            .output()?;
        ensure!(logs.status.success(), "the proxy has no logs");
        Ok(String::from_utf8_lossy(&logs.stderr)
            .matches("servers shutting down")
            .count())
    }

    pub fn containers(&self, role: &str) -> Result<Vec<String>> {
        let names = docker(&[
            "ps",
            "--all",
            "--filter",
            &format!("label=deply.instance={}", self.instance),
            "--filter",
            &format!("label=deply.role={role}"),
            "--format",
            "{{.Names}}",
        ])?;
        Ok(names.lines().map(str::to_owned).collect())
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            server.abort();
        }
        std::fs::remove_dir_all(std::env::temp_dir().join(&self.instance)).ok();
        let filter = format!("name={}", self.instance);
        remove_all(
            &["ps", "--all", "--quiet", "--filter", &filter],
            &["rm", "--force", "--volumes"],
        );
        remove_all(
            &["network", "ls", "--quiet", "--filter", &filter],
            &["network", "rm"],
        );
        remove_all(
            &["volume", "ls", "--quiet", "--filter", &filter],
            &["volume", "rm"],
        );
        let images = format!("reference={}/*", self.instance);
        remove_all(
            &["images", "--quiet", "--filter", &images],
            &["rmi", "--force"],
        );
    }
}

fn new_client() -> Result<Client> {
    Ok(Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()?)
}

fn remove_all(list: &[&str], remove: &[&str]) {
    let found = docker(list).unwrap_or_default();
    let targets: Vec<&str> = found.lines().collect();
    if !targets.is_empty()
        && let Err(error) = docker(&[remove, &targets].concat())
    {
        eprintln!("cleanup failed: {error}");
    }
}

pub struct Owner<'a> {
    pub stack: &'a Stack,
    pub cookie: String,
}

impl Owner<'_> {
    pub async fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Response> {
        self.stack
            .send(method, path, &[("cookie", &self.cookie)], body)
            .await
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        let response = self.call(Method::GET, path, None).await?;
        ensure!(response.status() == StatusCode::OK, "GET {path} failed");
        Ok(response.json().await?)
    }

    pub async fn create(&self, path: &str, body: &Value) -> Result<Value> {
        let response = self.call(Method::POST, path, Some(body)).await?;
        let status = response.status();
        let created: Value = response.json().await?;
        ensure!(
            status == StatusCode::CREATED,
            "POST {path} failed: {created}"
        );
        Ok(created)
    }

    pub async fn create_application(
        &self,
        project_id: &str,
        name: &str,
        repository: &str,
    ) -> Result<Value> {
        self.create(
            &format!("/api/v1/projects/{project_id}/apps"),
            &json!({
                "name": name,
                "repository": repository,
                "branch": "main",
                "port": 3000,
                "health_path": "/health",
                "memory_mb": 128,
                "cpu_millis": 500
            }),
        )
        .await
    }

    pub async fn request_deployment(&self, application_id: &str) -> Result<String> {
        self.start_deployment(&format!("/api/v1/apps/{application_id}/deploy"))
            .await
    }

    pub async fn start_deployment(&self, path: &str) -> Result<String> {
        let response = self.call(Method::POST, path, None).await?;
        ensure!(
            response.status() == StatusCode::ACCEPTED,
            "deployment was not accepted"
        );
        text(&response.json().await?, "id")
    }

    pub async fn command(&self, path: &str) -> Result<StatusCode> {
        Ok(self.call(Method::POST, path, None).await?.status())
    }

    pub async fn publish_application(&self, dockerfile: &str) -> Result<Value> {
        self.stack.publish("user/web", dockerfile)?;
        let project = self
            .create("/api/v1/projects", &json!({ "name": "shop" }))
            .await?;
        self.create_application(&text(&project, "id")?, "web", "user/web")
            .await
    }

    pub async fn wait_for_status(&self, deployment_id: &str, wanted: &[&str]) -> Result<Value> {
        let deadline = Instant::now() + DEPLOYMENT_DEADLINE;
        loop {
            let deployment = self
                .get(&format!("/api/v1/deployments/{deployment_id}"))
                .await?;
            if wanted.contains(&text(&deployment, "status")?.as_str()) {
                return Ok(deployment);
            }
            ensure!(
                Instant::now() < deadline,
                "deployment is stuck: {deployment}\n{}",
                self.logs(deployment_id).await?
            );
            sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn deploy(&self, application_id: &str) -> Result<Value> {
        let id = self.request_deployment(application_id).await?;
        self.wait_for_status(&id, &["live", "failed"]).await
    }

    pub async fn deploy_live(&self, application_id: &str) -> Result<Value> {
        let deployment = self.deploy(application_id).await?;
        ensure!(
            deployment["status"] == "live",
            "deployment failed: {deployment}\n{}",
            self.logs(&text(&deployment, "id")?).await?
        );
        Ok(deployment)
    }

    pub async fn logs(&self, deployment_id: &str) -> Result<String> {
        let lines = self
            .get(&format!("/api/v1/deployments/{deployment_id}/logs"))
            .await?;
        Ok(lines
            .as_array()
            .context("logs are not a list")?
            .iter()
            .filter_map(|line| line["message"].as_str())
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

pub fn text(value: &Value, key: &str) -> Result<String> {
    value[key]
        .as_str()
        .map(str::to_owned)
        .with_context(|| format!("{key} is missing in {value}"))
}

pub fn session_cookie(response: &Response) -> Result<String> {
    let cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .context("no session cookie")?
        .to_str()?;
    Ok(cookie.split(';').next().unwrap_or_default().to_owned())
}

pub fn website(version: &str) -> String {
    format!(
        "{BASE}
RUN mkdir /www && echo ok > /www/health && echo {version} > /www/index.html
CMD [\"httpd\", \"-f\", \"-p\", \"3000\", \"-h\", \"/www\"]
"
    )
}

pub fn docker(arguments: &[&str]) -> Result<String> {
    let output = Command::new("docker").args(arguments).output()?;
    ensure!(
        output.status.success(),
        "docker {} failed: {}",
        arguments.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

pub fn is_rootless() -> Result<bool> {
    Ok(docker(&["info", "--format", "{{.SecurityOptions}}"])?.contains("name=rootless"))
}

pub fn docker_socket() -> Result<PathBuf> {
    let host = std::env::var("DOCKER_HOST").or_else(|_| {
        docker(&[
            "context",
            "inspect",
            "--format",
            "{{.Endpoints.docker.Host}}",
        ])
    })?;
    host.strip_prefix("unix://")
        .map(PathBuf::from)
        .context("the tests need Docker on a Unix socket")
}

pub async fn free_port() -> Result<u16> {
    loop {
        let port = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
        ensure!(port < FIRST_EPHEMERAL_PORT, "no free port");
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await.is_ok() {
            return Ok(port);
        }
    }
}
