use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use deply::{CertificateAuthority, PublicAccess, Resolver, reset_two_factor};
use reqwest::{Certificate, Client, Method, StatusCode, header, redirect::Policy};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep};
use uuid::Uuid;

use crate::{
    access::{DISABLE, LOGIN, code_after, enable_two_factor, error, with_code},
    harness::{
        OWNER_PASSWORD, Owner, Stack, docker, free_port, is_rootless, session_cookie, text, website,
    },
    panel::run_browser_test,
};

const PEBBLE_IMAGE: &str = "ghcr.io/letsencrypt/pebble@sha256:0c81f05db371f436c97fb894bd6d2ab8fc9c8e2ce40f8bef8a8e15941bcd75ef";
const DIRECTORY_ROOT: &str = "/data/acme-directory-root.pem";
const SERVER_ADDRESS: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 10);
const DOMAIN: &str = "shop.example.test";
const FOREIGN_DOMAIN: &str = "elsewhere.example.test";
const API_DOMAIN: &str = "api.example.test";
const SERVER_DOMAIN: &str = "firma.test";
const PANEL_HOSTNAME: &str = "deply.firma.test";
const SERVER_HOSTNAMES: [&str; 6] = [
    PANEL_HOSTNAME,
    "deply-check.firma.test",
    "web.firma.test",
    "api-web.firma.test",
    "web-shop.firma.test",
    "deply-shop.firma.test",
];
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

async fn open_to_visitors(stack: &mut Stack, hostnames: &[&str]) -> Result<Authority> {
    let authority = start_authority(stack).await?;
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
    let proxy = format!("{}-proxy", stack.instance);
    let mut connect = vec!["network", "connect"];
    for hostname in hostnames {
        connect.extend(["--alias", hostname]);
    }
    connect.extend([authority.network.as_str(), proxy.as_str()]);
    docker(&connect)?;
    Ok(authority)
}

fn visitor(stack: &Stack, authority: &Authority) -> Result<(Client, u16, u16)> {
    let public = stack.public_access.as_ref().context("no public access")?;
    let https = SocketAddr::from((Ipv4Addr::LOCALHOST, public.https_port));
    let client = [DOMAIN, FOREIGN_DOMAIN, API_DOMAIN]
        .into_iter()
        .chain(SERVER_HOSTNAMES)
        .fold(Client::builder(), |client, hostname| {
            client.resolve(hostname, https)
        })
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(5))
        .pool_max_idle_per_host(0)
        .tls_certs_merge([authority.issuing_root.clone()])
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
    let authority = open_to_visitors(&mut stack, &[DOMAIN, API_DOMAIN]).await?;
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

async fn hostnames(owner: &Owner<'_>) -> Result<Vec<String>> {
    let list = owner.get("/api/v1/domains").await?;
    let domains = list["domains"].as_array().context("no domains")?;
    let mut hostnames = domains
        .iter()
        .map(|domain| text(domain, "hostname"))
        .collect::<Result<Vec<_>>>()?;
    hostnames.sort();
    Ok(hostnames)
}

async fn wait_for_page(client: &Client, https_port: u16, hostname: &str) -> Result<String> {
    let deadline = Instant::now() + CERTIFICATE_DEADLINE;
    loop {
        ensure!(Instant::now() < deadline, "{hostname} is not served");
        let page = client
            .get(format!("https://{hostname}:{https_port}/"))
            .send()
            .await;
        if let Ok(page) = page
            && page.status() == StatusCode::OK
        {
            return Ok(page.text().await?.trim().to_owned());
        }
        sleep(Duration::from_millis(300)).await;
    }
}

async fn assert_hidden(client: &Client, https_port: u16, hostname: &str) {
    let page = client
        .get(format!("https://{hostname}:{https_port}/"))
        .send()
        .await;
    assert!(page.is_err() || page.is_ok_and(|page| page.status() == StatusCode::NOT_FOUND));
}

#[tokio::test(flavor = "multi_thread")]
async fn applications_get_addresses_under_the_server_domain() -> Result<()> {
    let mut stack = Stack::start().await?;
    let owner = stack.register().await?;
    let older = owner.publish_application(&website("older")).await?;
    let older = text(&older, "id")?;
    owner.deploy_live(&older).await?;
    let server = "/api/v1/server/domain";
    let body = json!({ "hostname": SERVER_DOMAIN });
    let unavailable = owner.call(Method::PUT, server, Some(&body)).await?;
    assert_eq!(unavailable.status(), StatusCode::CONFLICT);

    let cookie = owner.cookie.clone();
    stack.resolver = Resolver {
        overrides: SERVER_HOSTNAMES
            .into_iter()
            .map(|hostname| (hostname.to_owned(), SERVER_ADDRESS.into()))
            .collect(),
    };
    let authority = open_to_visitors(&mut stack, &SERVER_HOSTNAMES).await?;
    let owner = Owner {
        stack: &stack,
        cookie,
    };
    let visibility = format!("/api/v1/apps/{older}/visibility");
    let public = json!({ "is_public": true });
    let missing = owner.call(Method::PUT, &visibility, Some(&public)).await?;
    assert_eq!(missing.status(), StatusCode::CONFLICT);
    for path in [server, visibility.as_str()] {
        let anonymous = stack.send(Method::PUT, path, &[], Some(&body)).await?;
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    }
    for hostname in ["localhost", "*.firma.test", "203.0.113.10"] {
        let body = json!({ "hostname": hostname });
        let refused = owner.call(Method::PUT, server, Some(&body)).await?;
        assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
    let saved = owner.call(Method::PUT, server, Some(&body)).await?;
    assert_eq!(saved.status(), StatusCode::NO_CONTENT);
    let list = owner.get("/api/v1/domains").await?;
    assert_eq!(list["server_domain"]["is_verified"], true, "{list}");
    assert_eq!(hostnames(&owner).await?.len(), 0);

    let showing = website("newer").replace(
        "CMD [\"httpd\"",
        "CMD [\"sh\", \"-c\", \"echo $DEPLY_URL $LINK > /www/index.html; exec \\\"$@\\\"\", \"sh\", \"httpd\"",
    );
    let api = website("api").replace("\"3000\"", "\"4000\"");
    stack.publish_files(
        "user/newer",
        &[
            ("Dockerfile", &showing),
            ("api/Dockerfile", &api),
            (
                "compose.yaml",
                "services: {web: {build: ., ports: ['3000']}, api: {build: api}}",
            ),
        ],
    )?;
    let project = owner
        .create("/api/v1/projects", &json!({ "name": "blog" }))
        .await?;
    let applications = format!("/api/v1/projects/{}/apps", text(&project, "id")?);
    let settings = |name: &str, is_public: bool| {
        json!({
            "name": name, "is_public": is_public, "repository": "user/newer", "branch": "main",
            "port": 3000, "health_path": "/health", "memory_mb": 256, "cpu_millis": 500,
            "source": "compose", "main_service": "web",
            "addresses": [{ "service": "api", "port": 4000 }]
        })
    };
    owner
        .create(&applications, &settings("hidden", false))
        .await?;
    let newer = owner.create(&applications, &settings("web", true)).await?;
    let newer = text(&newer, "id")?;
    assert_eq!(
        hostnames(&owner).await?,
        ["api-web.firma.test", "web.firma.test"]
    );
    let link = json!({ "value": "${DEPLY_URL_API}/v1?${OTHER}", "is_secret": true });
    owner
        .call(
            Method::PUT,
            &format!("/api/v1/apps/{newer}/environment/LINK"),
            Some(&link),
        )
        .await?;
    owner.deploy_live(&newer).await?;
    let (client, _, https_port) = visitor(&stack, &authority)?;
    assert_eq!(
        wait_for_page(&client, https_port, "web.firma.test").await?,
        "https://web.firma.test https://api-web.firma.test/v1?${OTHER}"
    );
    assert_eq!(
        wait_for_page(&client, https_port, "api-web.firma.test").await?,
        "api"
    );
    assert_hidden(&client, https_port, "web-shop.firma.test").await;

    let published = owner.call(Method::PUT, &visibility, Some(&public)).await?;
    assert_eq!(published.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        wait_for_page(&client, https_port, "web-shop.firma.test").await?,
        "older"
    );
    let managed = text(&find_domain(&owner, "web.firma.test").await?, "id")?;
    let kept = owner
        .call(Method::DELETE, &format!("/api/v1/domains/{managed}"), None)
        .await?;
    assert_eq!(kept.status(), StatusCode::NOT_FOUND);

    let private = json!({ "is_public": false });
    owner.call(Method::PUT, &visibility, Some(&private)).await?;
    let (client, _, https_port) = visitor(&stack, &authority)?;
    assert_hidden(&client, https_port, "web-shop.firma.test").await;
    assert_eq!(hostnames(&owner).await?.len(), 2);

    run_browser_test(&stack, "server-domain", &[]).await?;

    let removed = owner.call(Method::DELETE, server, None).await?;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    assert_eq!(hostnames(&owner).await?.len(), 0);
    let (client, _, https_port) = visitor(&stack, &authority)?;
    assert_hidden(&client, https_port, "web.firma.test").await;
    let application = owner.get(&format!("/api/v1/apps/{newer}")).await?;
    assert_eq!(application["is_public"], false);
    assert_eq!(application["hostname"], "web.blog.localhost");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_panel_is_public_only_with_two_factor_login() -> Result<()> {
    const PANEL: &str = "/api/v1/server/panel";
    let mut stack = Stack::start().await?;
    let cookie = stack.register().await?.cookie;
    stack.resolver = Resolver {
        overrides: SERVER_HOSTNAMES
            .into_iter()
            .map(|hostname| (hostname.to_owned(), SERVER_ADDRESS.into()))
            .collect(),
    };
    let authority = open_to_visitors(&mut stack, &SERVER_HOSTNAMES).await?;
    let owner = Owner {
        stack: &stack,
        cookie: cookie.clone(),
    };
    let change = async |path: &str, body: &Value| -> Result<StatusCode> {
        Ok(owner.call(Method::PUT, path, Some(body)).await?.status())
    };
    let public = json!({ "is_public": true });
    let private = json!({ "is_public": false });
    let anonymous = stack.send(Method::PUT, PANEL, &[], Some(&public)).await?;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(change(PANEL, &public).await?, StatusCode::CONFLICT);
    let server = json!({ "hostname": SERVER_DOMAIN });
    assert_eq!(
        change("/api/v1/server/domain", &server).await?,
        StatusCode::NO_CONTENT
    );

    assert_eq!(
        error(
            &stack,
            "/api/v1/auth/two-factor/confirm",
            Some(&cookie),
            &json!({ "code": "1" })
        )
        .await?,
        "not_found"
    );
    assert_eq!(change(PANEL, &public).await?, StatusCode::CONFLICT);
    let secret = enable_two_factor(&owner).await?;
    assert_eq!(change(PANEL, &public).await?, StatusCode::NO_CONTENT);

    let next = code_after(&secret, 1)?;
    let removal = json!({ "password": OWNER_PASSWORD, "code": next });
    assert_eq!(
        error(&stack, DISABLE, Some(&cookie), &removal).await?,
        "panel_public"
    );
    let application = owner.publish_application(&website("web")).await?;
    let domains = format!("/api/v1/apps/{}/domains", text(&application, "id")?);
    let taken = json!({ "hostname": PANEL_HOSTNAME, "service": null });
    assert_eq!(
        error(&stack, &domains, Some(&cookie), &taken).await?,
        "already_exists"
    );
    let local = stack
        .send(Method::GET, "/", &[("host", PANEL_HOSTNAME)], None)
        .await?;
    assert_eq!(local.status(), StatusCode::FORBIDDEN);

    if cfg!(target_os = "linux") {
        stack.query("UPDATE users SET last_two_factor_step = 0")?;
        assert_panel_is_guarded(&stack, &authority, &secret).await?;
    }
    assert_eq!(change(PANEL, &private).await?, StatusCode::NO_CONTENT);
    let (client, _, https_port) = visitor(&stack, &authority)?;
    assert_hidden(&client, https_port, PANEL_HOSTNAME).await;

    assert_eq!(change(PANEL, &public).await?, StatusCode::NO_CONTENT);
    reset_two_factor(stack.config()?, &mut Vec::new()).await?;
    assert_eq!(
        stack.query("SELECT is_panel_public FROM server_domain")?,
        "f"
    );
    let (client, _, https_port) = visitor(&stack, &authority)?;
    let closed = client
        .get(format!("https://{PANEL_HOSTNAME}:{https_port}/"))
        .send()
        .await;
    assert!(closed.is_err() || closed.is_ok_and(|page| !page.status().is_success()));
    Ok(())
}

async fn assert_panel_is_guarded(stack: &Stack, authority: &Authority, secret: &str) -> Result<()> {
    let (client, _, https_port) = visitor(stack, authority)?;
    let page = wait_for_page(&client, https_port, PANEL_HOSTNAME).await?;
    assert!(page.contains("<title>Deply</title>"), "{page}");
    let origin = format!("https://{PANEL_HOSTNAME}:{https_port}");
    let sign_in = async |body: Value, headers: &[(&str, &str)]| -> Result<reqwest::Response> {
        let request = client.post(format!("{origin}{LOGIN}")).json(&body);
        let request = headers.iter().fold(request, |request, (name, value)| {
            request.header(*name, *value)
        });
        Ok(request.send().await?)
    };
    let code = code_after(secret, 0)?;
    let valid = with_code(OWNER_PASSWORD, &code);
    let sibling = [
        ("origin", "https://web.firma.test"),
        ("sec-fetch-site", "same-site"),
    ];
    let refused = sign_in(valid.clone(), &sibling).await?;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let mut only_password = valid.clone();
    only_password["code"] = Value::Null;
    let refused = sign_in(only_password, &[("origin", &origin)]).await?;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);

    let forged = [
        ("origin", origin.as_str()),
        ("x-forwarded-for", "198.51.100.7"),
    ];
    let signed_in = sign_in(valid, &forged).await?;
    assert_eq!(signed_in.status(), StatusCode::OK);
    assert!(
        signed_in
            .headers()
            .contains_key(header::STRICT_TRANSPORT_SECURITY)
    );
    let session = client
        .get(format!("{origin}/api/v1/auth/session"))
        .header(header::COOKIE, session_cookie(&signed_in)?)
        .send()
        .await?;
    assert_eq!(session.status(), StatusCode::OK);
    let forged = stack.query("SELECT count(*) FROM audit_logs WHERE ip = '198.51.100.7'")?;
    assert_eq!(forged, "0");
    Ok(())
}
