use std::path::Path;

use anyhow::{Result, ensure};
use reqwest::{Method, StatusCode, header};
use tokio::process::Command;

use crate::harness::Stack;

#[tokio::test(flavor = "multi_thread")]
async fn panel_files_are_served_with_a_strict_policy() -> Result<()> {
    let stack = Stack::start().await?;
    for path in ["/", "/setup", "/applications/unknown"] {
        let page = stack.send(Method::GET, path, &[], None).await?;
        assert_eq!(page.status(), StatusCode::OK, "{path}");
        let policy = page.headers()[header::CONTENT_SECURITY_POLICY].to_str()?;
        assert!(policy.starts_with("default-src 'none'; script-src 'self';"));
        assert!(policy.contains("frame-ancestors 'none'"));
        assert!(!policy.contains("unsafe"));
        assert_eq!(page.headers()[header::CACHE_CONTROL], "no-cache");
        assert_eq!(page.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    }
    for path in [
        "/api",
        "/api/v2/projects",
        "/assets/missing.js",
        "/assets/..%2f..%2fpackage.json",
        "/.env",
        "/index.html.map",
    ] {
        let missing = stack.send(Method::GET, path, &[], None).await?;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let posted = stack.send(Method::POST, "/", &[], None).await?;
    assert_eq!(posted.status(), StatusCode::NOT_FOUND);
    let foreign = [("host", "evil.example")];
    let rebound = stack.send(Method::GET, "/", &foreign, None).await?;
    assert_eq!(rebound.status(), StatusCode::FORBIDDEN);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_manages_applications_in_the_browser() -> Result<()> {
    let stack = Stack::start().await?;
    let git = format!("{}-git", stack.instance);
    let code = stack.setup_code().await?;
    run_browser_test(
        &stack,
        "panel",
        &[("DEPLY_E2E_CODE", &code), ("DEPLY_E2E_GIT", &git)],
    )
    .await
}

pub async fn run_browser_test(
    stack: &Stack,
    name: &str,
    environment: &[(&str, &str)],
) -> Result<()> {
    let status = Command::new("npm")
        .args(["run", "e2e", "--", &format!("{name}.spec.ts")])
        .arg(format!("--output=test-results/{name}"))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../web"))
        .env("DEPLY_E2E_URL", stack.url(""))
        .envs(environment.iter().copied())
        .status()
        .await?;
    ensure!(status.success(), "the browser test failed");
    Ok(())
}
