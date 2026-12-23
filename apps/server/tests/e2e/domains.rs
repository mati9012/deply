use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use deply::{CertificateAuthority, PublicAccess, Resolver};
use reqwest::{Certificate, Client, Method, StatusCode, header, redirect::Policy};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep};
use uuid::Uuid;

use crate::{
    harness::{Owner, Stack, docker, free_port, is_rootless, text, website},
    panel::run_browser_test,
};

const PEBBLE_IMAGE: &str = "ghcr.io/letsencrypt/pebble@sha256:0c81f05db371f436c97fb894bd6d2ab8fc9c8e2ce40f8bef8a8e15941bcd75ef";
const DIRECTORY_ROOT: &str = "/data/acme-directory-root.pem";
const SERVER_ADDRESS: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 10);
const DOMAIN: &str = "shop.example.test";
const FOREIGN_DOMAIN: &str = "elsewhere.example.test";
const API_DOMAIN: &str = "api.example.test";
const CERTIFICATE_DEADLINE: Duration = Duration::from_secs(60);

struct Authority {
    network: String,
    issuing_root: Certificate,
}

async fn start_authority(stack: &Stack) -> Result<Authority> {
    let network = format!("{}-acme", stack.instance);
    let name = format!("{}-pebble", stack.instance);
    let directory = std::env::temp_dir().join(&stack.instance);
    docker(&["network", "create", &network])?;
    let port = free_port().await?;
    docker(&[
        "create",
        "--name",
        &name,
        "--network",
        &network,
        "--network-alias",
        "pebble",
        "--env",
        "PEBBLE_VA_NOSLEEP=1",
        "--publish",
        &format!("127.0.0.1:{port}:15000"),
        PEBBLE_IMAGE,
        "-config",
        "/pebble-config.json",
    ])?;
    let config = json!({ "pebble": {
        "listenAddress": "0.0.0.0:14000",
        "managementListenAddress": "0.0.0.0:15000",
        "certificate": "test/certs/localhost/cert.pem",
        "privateKey": "test/certs/localhost/key.pem",
        "httpPort": 8080,
        "tlsPort": 443
    } });
    let config_file = directory.join("pebble-config.json");
    std::fs::write(&config_file, config.to_string())?;
    let target = format!("{name}:/pebble-config.json");
    docker(&["cp", &config_file.to_string_lossy(), &target])?;
    let root_file = directory.join("pebble.pem");
    let source = format!("{name}:/test/certs/pebble.minica.pem");
    docker(&["cp", &source, &root_file.to_string_lossy()])?;
    let root = std::fs::read_to_string(root_file)?;
    docker(&[
        "exec",
        &format!("{}-proxy", stack.instance),
        "sh",
        "-c",
        &format!("echo '{root}' > {DIRECTORY_ROOT}"),
    ])?;
    docker(&["start", &name])?;

    let client = Client::builder()
        .no_proxy()
        .tls_danger_accept_invalid_certs(true)
        .build()?;
    let deadline = Instant::now() + CERTIFICATE_DEADLINE;
    let issuing_root = loop {
        let root = client
            .get(format!("https://127.0.0.1:{port}/roots/0"))
            .send()
            .await;
        match root {
            Ok(root) => break Certificate::from_pem(&root.bytes().await?)?,
            Err(error) => ensure!(Instant::now() < deadline, "Pebble did not start: {error}"),
        }
        sleep(Duration::from_millis(200)).await;
    };
    Ok(Authority {
        network,
        issuing_root,
    })
}

fn visitor(stack: &Stack, authority: &Authority) -> Result<(Client, u16, u16)> {
    let public = stack.public_access.as_ref().context("no public access")?;
    let https = SocketAddr::from((Ipv4Addr::LOCALHOST, public.https_port));
    let client = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(5))
        .tls_certs_merge([authority.issuing_root.clone()])
        .resolve(DOMAIN, https)
        .resolve(FOREIGN_DOMAIN, https)
        .resolve(API_DOMAIN, https)
        .build()?;
    Ok((client, public.http_port, public.https_port))
}

fn website_showing_visitors(version: &str) -> String {
    website(version).replace(
        "RUN mkdir /www",
        r#"RUN mkdir -p /www/cgi-bin && printf '#!/bin/sh\necho; echo $HTTP_X_FORWARDED_FOR\n' > /www/cgi-bin/visitor && chmod +x /www/cgi-bin/visitor"#,
    )
}

fn outgoing_address() -> Result<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.connect((SERVER_ADDRESS, 443))?;
    Ok(socket.local_addr()?.ip())
}

async fn assert_visitors_are_not_forged(
    authority: &Authority,
    https_port: u16,
    server: IpAddr,
) -> Result<()> {
    let seen = Client::builder()
        .no_proxy()
        .tls_certs_merge([authority.issuing_root.clone()])
        .resolve(DOMAIN, SocketAddr::from((server, https_port)))
        .build()?
        .get(format!("https://{DOMAIN}:{https_port}/cgi-bin/visitor"))
        .header("x-forwarded-for", "192.0.2.99")
        .send()
        .await?
        .text()
        .await?;
    let seen: IpAddr = seen.trim().parse().with_context(|| format!("{seen:?}"))?;
    assert_ne!(seen.to_string(), "192.0.2.99");
    if is_rootless()? {
        assert_eq!(seen, server);
    }
    Ok(())
}

async fn find_domain(owner: &Owner<'_>, hostname: &str) -> Result<Value> {
    let list = owner.get("/api/v1/domains").await?;
    list["domains"]
        .as_array()
        .and_then(|domains| domains.iter().find(|domain| domain["hostname"] == hostname))
        .cloned()
        .with_context(|| format!("{hostname} is missing in {list}"))
}

async fn assert_services_have_domains(
    stack: &Stack,
    owner: &Owner<'_>,
    id: &str,
    authority: &Authority,
) -> Result<()> {
    let api = "FROM scratch\nADD base.tar /\nRUN mkdir /www && echo api > /www/index.html\nCMD [\"httpd\", \"-f\", \"-p\", \"4000\", \"-h\", \"/www\"]\n";
    stack.publish_files(
        "user/web",
        &[
            ("Dockerfile", &website("v3")),
            ("api/Dockerfile", api),
            (
                "compose.yaml",
                "services: {web: {build: ., ports: ['3000']}, api: {build: api, ports: ['4000']}}",
            ),
        ],
    )?;
    let domains = format!("/api/v1/apps/{id}/domains");
    let body = json!({ "hostname": API_DOMAIN, "service": "api" });
    let unknown = owner.call(Method::POST, &domains, Some(&body)).await?;
    assert_eq!(unknown.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let settings = json!({
        "repository": "user/web", "branch": "main", "port": 3000, "health_path": "/health",
        "memory_mb": 256, "cpu_millis": 500, "source": "compose",
        "addresses": [{ "service": "api", "port": 4000 }]
    });
    let saved = owner
        .call(Method::PUT, &format!("/api/v1/apps/{id}"), Some(&settings))
        .await?;
    assert_eq!(saved.status(), StatusCode::OK);
    owner.create(&domains, &body).await?;
    owner.deploy_live(id).await?;
    let (client, _, https_port) = visitor(stack, authority)?;
    let deadline = Instant::now() + CERTIFICATE_DEADLINE;
    for (hostname, expected) in [(API_DOMAIN, "api"), (DOMAIN, "v3")] {
        loop {
            ensure!(Instant::now() < deadline, "{hostname} is not served");
            let page = client
                .get(format!("https://{hostname}:{https_port}/"))
                .send()
                .await;
            if let Ok(page) = page
                && page.text().await?.trim() == expected
            {
                break;
            }
            sleep(Duration::from_millis(200)).await;
        }
    }
    while find_domain(owner, API_DOMAIN).await?["certificate_expires_at"].is_null() {
        ensure!(Instant::now() < deadline, "the certificate is not saved");
        sleep(Duration::from_millis(500)).await;
    }
    let application = owner.get(&format!("/api/v1/apps/{id}")).await?;
    assert_eq!(application["url"], format!("https://{DOMAIN}"));
    assert_eq!(
        application["links"][0]["url"],
        format!("https://{API_DOMAIN}")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn verified_domains_get_a_certificate_and_follow_deployments() -> Result<()> {
    let mut stack = Stack::start().await?;
    let owner = stack.register().await?;
    let application = owner
        .publish_application(&website_showing_visitors("v1"))
        .await?;
    let id = text(&application, "id")?;
    owner.deploy_live(&id).await?;
    let domains = format!("/api/v1/apps/{id}/domains");
    let body = json!({ "hostname": DOMAIN });
    let disabled = owner.call(Method::POST, &domains, Some(&body)).await?;
    assert_eq!(disabled.status(), StatusCode::CONFLICT);

    let cookie = owner.cookie.clone();
    let authority = start_authority(&stack).await?;
    stack.public_access = Some(PublicAccess {
        bind: if is_rootless()? {
            Ipv4Addr::UNSPECIFIED.into()
        } else {
            Ipv4Addr::LOCALHOST.into()
        },
        http_port: free_port().await?,
        https_port: free_port().await?,
        certificates: CertificateAuthority {
            directory: "https://pebble:14000/dir".to_owned(),
            directory_root: Some(DIRECTORY_ROOT.to_owned()),
            issuing_root: Some(authority.issuing_root.clone()),
        },
        ..PublicAccess::new(SERVER_ADDRESS)
    });
    stack.crash_server().await?;
    stack.start_server().await?;
    docker(&[
        "network",
        "connect",
        "--alias",
        DOMAIN,
        "--alias",
        API_DOMAIN,
        &authority.network,
        &format!("{}-proxy", stack.instance),
    ])?;
    let owner = Owner {
        stack: &stack,
        cookie: cookie.clone(),
    };
    let added = owner.create(&domains, &body).await?;
    assert_eq!(added["verified_at"], Value::Null);
    assert_eq!(added["found_addresses"], json!([]));
    owner
        .create(&domains, &json!({ "hostname": FOREIGN_DOMAIN }))
        .await?;
    let repeated = owner.call(Method::POST, &domains, Some(&body)).await?;
    assert_eq!(repeated.status(), StatusCode::CONFLICT);
    for hostname in [
        "localhost",
        "*.example.test",
        "127.0.0.1",
        "web.shop.localhost",
    ] {
        let body = json!({ "hostname": hostname });
        let rejected = owner.call(Method::POST, &domains, Some(&body)).await?;
        assert_eq!(rejected.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
    let anonymous = stack.send(Method::POST, &domains, &[], Some(&body)).await?;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    stack.resolver = Resolver {
        overrides: HashMap::from([
            (DOMAIN.to_owned(), SERVER_ADDRESS.into()),
            (API_DOMAIN.to_owned(), SERVER_ADDRESS.into()),
            (
                FOREIGN_DOMAIN.to_owned(),
                Ipv4Addr::new(198, 51, 100, 1).into(),
            ),
        ]),
    };
    stack.crash_server().await?;
    stack.start_server().await?;
    let owner = Owner {
        stack: &stack,
        cookie,
    };
    let deadline = Instant::now() + CERTIFICATE_DEADLINE;
    while find_domain(&owner, DOMAIN).await?["certificate_expires_at"].is_null() {
        ensure!(
            Instant::now() < deadline,
            "no certificate\n{}",
            docker(&["logs", &format!("{}-proxy", stack.instance)])?
        );
        sleep(Duration::from_millis(500)).await;
    }

    let (client, http_port, https_port) = visitor(&stack, &authority)?;
    let address = format!("https://{DOMAIN}:{https_port}/");
    let page = client.get(&address).send().await?;
    assert_eq!(page.text().await?.trim(), "v1");
    let server = if is_rootless()? {
        outgoing_address()?
    } else {
        Ipv4Addr::LOCALHOST.into()
    };
    assert_visitors_are_not_forged(&authority, https_port, server).await?;
    let plain = client
        .get(format!("http://127.0.0.1:{http_port}/"))
        .header(header::HOST, DOMAIN)
        .send()
        .await?;
    assert!(plain.status().is_redirection());
    let internal = client
        .get(&address)
        .header(header::HOST, "web.shop.localhost")
        .send()
        .await?;
    assert_eq!(internal.status(), StatusCode::NOT_FOUND);
    let foreign = find_domain(&owner, FOREIGN_DOMAIN).await?;
    assert_eq!(foreign["verified_at"], Value::Null);
    assert_eq!(foreign["found_addresses"], json!(["198.51.100.1"]));
    let unverified = client
        .get(format!("https://{FOREIGN_DOMAIN}:{https_port}/"))
        .send()
        .await;
    assert!(unverified.is_err());
    let application = owner.get(&format!("/api/v1/apps/{id}")).await?;
    assert_eq!(application["url"], format!("https://{DOMAIN}"));

    stack.publish("user/web", &website("v2"))?;
    let deployment = owner.request_deployment(&id).await?;
    let deadline = Instant::now() + CERTIFICATE_DEADLINE;
    loop {
        ensure!(Instant::now() < deadline, "the new version is not served");
        let page = client.get(&address).send().await?;
        assert_eq!(page.status(), StatusCode::OK);
        if page.text().await?.trim() == "v2" {
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    owner.wait_for_status(&deployment, &["live"]).await?;

    run_browser_test(&stack, "domains", &[]).await?;
    assert_services_have_domains(&stack, &owner, &id, &authority).await?;

    let domain = text(&find_domain(&owner, DOMAIN).await?, "id")?;
    let path = format!("/api/v1/domains/{domain}");
    let removed = owner.call(Method::DELETE, &path, None).await?;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    let (client, ..) = visitor(&stack, &authority)?;
    assert!(client.get(&address).send().await.is_err());
    let missing = format!("/api/v1/domains/{}/check", Uuid::new_v4());
    assert_eq!(owner.command(&missing).await?, StatusCode::NOT_FOUND);
    Ok(())
}
