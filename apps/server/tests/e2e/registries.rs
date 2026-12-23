use std::time::Duration;

use anyhow::{Result, ensure};
use reqwest::{Method, StatusCode};
use serde_json::json;
use tokio::time::sleep;

use crate::{
    compose::create,
    harness::{Stack, docker, docker_socket, free_port, text, website},
    panel::run_browser_test,
};

const REGISTRY_IMAGE: &str = "public.ecr.aws/docker/library/registry:3@sha256:5632e29d4a6e320ed59c1a137df0eb5180f5902d27f737f7ff0e337b5c4efa04";
const REGISTRIES: &str = "/api/v1/registries";
const USERNAME: &str = "robot";
const PASSWORD: &str = "s3cret-value";
const ENCODED_LOGIN: &str = "cm9ib3Q6czNjcmV0LXZhbHVl";
const PASSWORD_LINE: &str = "robot:$2y$05$tXuTuPPMLOFMFtZR8CsZ1.Gsk/ecmkgmI4aSmG3abC77zj2njpHnm";
const START: &str =
    "echo \"$PASSWORDS\" > /tmp/passwords; exec registry serve /etc/distribution/config.yml";
const SEARCH: &str = "RUN env; cat /proc/*/environ 2>/dev/null | tr '\\0' '\\n'; echo searched";

async fn start_registry(stack: &Stack) -> Result<String> {
    let host = format!("127.0.0.1:{}", free_port().await?);
    docker(&[
        "run",
        "--detach",
        "--name",
        &format!("{}-registry", stack.instance),
        "--network",
        "host",
        "--env",
        &format!("REGISTRY_HTTP_ADDR={host}"),
        "--env",
        "REGISTRY_AUTH=htpasswd",
        "--env",
        "REGISTRY_AUTH_HTPASSWD_REALM=deply",
        "--env",
        "REGISTRY_AUTH_HTPASSWD_PATH=/tmp/passwords",
        "--env",
        &format!("PASSWORDS={PASSWORD_LINE}"),
        "--entrypoint",
        "sh",
        REGISTRY_IMAGE,
        "-c",
        START,
    ])?;
    Ok(host)
}

async fn push_private_image(stack: &Stack, host: &str) -> Result<String> {
    let directory = std::env::temp_dir().join(&stack.instance).join("registry");
    std::fs::create_dir_all(&directory)?;
    let login = json!({ "auths": { host: { "auth": ENCODED_LOGIN } } });
    std::fs::write(directory.join("config.json"), login.to_string())?;
    let image = format!("{host}/private/tool:1");
    docker(&["tag", "deply-e2e-git-server", &image])?;
    let socket = format!("unix://{}", docker_socket()?.display());
    let directory = directory.display().to_string();
    let mut attempts = 0;
    while let Err(error) = docker(&["--config", &directory, "--host", &socket, "push", &image]) {
        attempts += 1;
        ensure!(attempts < 20, error);
        sleep(Duration::from_millis(500)).await;
    }
    docker(&["rmi", &image])?;
    Ok(image)
}

#[tokio::test(flavor = "multi_thread")]
async fn private_images_need_a_login_that_stays_hidden() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let host = start_registry(&stack).await?;
    let image = push_private_image(&stack, &host).await?;
    let compose = format!(
        "services:\n  web: {{build: ., ports: ['3000']}}\n  tool: {{image: '{image}', entrypoint: [sleep, '3600']}}\n"
    );
    let dockerfile = format!("{}\n{SEARCH}\n", website("v1"));
    stack.publish_files(
        "user/shop",
        &[("Dockerfile", &dockerfile), ("compose.yml", &compose)],
    )?;
    let application = create(&owner, &json!({ "main_service": "web" })).await?;
    let id = text(&application, "id")?;
    let login =
        |password: &str| json!({ "host": host, "username": USERNAME, "password": password });

    let anonymous = stack
        .send(Method::PUT, REGISTRIES, &[], Some(&login(PASSWORD)))
        .await?;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    for wrong in [
        "https://ghcr.io",
        "ghcr.io/me",
        "ghcr.io:0",
        "me@ghcr.io",
        "ghcr",
    ] {
        let mut request = login(PASSWORD);
        request["host"] = json!(wrong);
        let refused = owner.call(Method::PUT, REGISTRIES, Some(&request)).await?;
        assert!(refused.status().is_client_error(), "{wrong}");
    }
    let wrong = owner
        .call(Method::PUT, REGISTRIES, Some(&login("wrong-password")))
        .await?;
    assert_eq!(wrong.status(), StatusCode::CREATED);
    let failed = owner.deploy(&id).await?;
    assert_eq!(text(&failed, "failure_code")?, "image_unavailable");

    run_browser_test(
        &stack,
        "registries",
        &[
            ("DEPLY_E2E_REGISTRY", &host),
            ("DEPLY_E2E_REGISTRY_PASSWORD", PASSWORD),
        ],
    )
    .await?;
    let live = owner.deploy_live(&id).await?;
    let log = owner.logs(&text(&live, "id")?).await?;
    assert!(log.contains("searched"), "{log}");
    for hidden in ["DOCKER_AUTH_CONFIG", ENCODED_LOGIN, PASSWORD] {
        assert!(!log.contains(hidden), "{hidden} in {log}");
    }

    let registries = owner.get(REGISTRIES).await?;
    assert_eq!(registries.as_array().map(Vec::len), Some(1));
    assert_eq!(registries[0]["host"], json!(host));
    assert_eq!(registries[0].as_object().map(serde_json::Map::len), Some(3));
    let stored = stack.query("SELECT encode(sealed_password, 'escape') FROM registries")?;
    assert!(!stored.contains(PASSWORD), "{stored}");

    let path = format!("{REGISTRIES}/{}", text(&registries[0], "id")?);
    let removed = owner.call(Method::DELETE, &path, None).await?;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    assert_eq!(owner.get(REGISTRIES).await?, json!([]));
    Ok(())
}
