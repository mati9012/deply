use anyhow::{Context, Result, ensure};
use deply::{reset_password, reset_two_factor};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::{
    access::{CONFIRM, DISABLE, LOGIN, SESSION, TWO_FACTOR, WRONG_PASSWORD, code_after},
    compose::create,
    github::{PRIVATE_REPOSITORY, connect},
    harness::{OWNER_PASSWORD, Owner, Stack, docker, session_cookie, text, website},
    panel::run_browser_test,
};

const ACCOUNTS: &str = "/api/v1/accounts";
const EMAIL: &str = "friend@example.test";
const PASSWORD: &str = "a friendly horse staple";

fn account(password: &str) -> Value {
    json!({ "email": " Friend@Example.test", "new_password": PASSWORD, "password": password })
}

async fn refusal(
    caller: &Owner<'_>,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> Result<String> {
    let response = caller.call(method, path, body).await?;
    ensure!(!response.status().is_success(), "{path} was allowed");
    let body: Value = response.json().await?;
    text(&body["error"], "code")
}

async fn sign_in(stack: &Stack) -> Result<Owner<'_>> {
    let login = json!({ "email": EMAIL, "password": PASSWORD });
    let response = stack.send(Method::POST, LOGIN, &[], Some(&login)).await?;
    Ok(Owner {
        stack,
        cookie: session_cookie(&response)?,
    })
}

async fn enroll(member: &Owner<'_>) -> Result<()> {
    let password = json!({ "password": PASSWORD });
    let enrollment = member.create(TWO_FACTOR, &password).await?;
    let code = json!({ "code": code_after(&text(&enrollment, "secret")?, 0)? });
    let confirmed = member.call(Method::POST, CONFIRM, Some(&code)).await?;
    ensure!(confirmed.status().is_success(), "the code was refused");
    Ok(())
}

async fn add_member<'a>(owner: &Owner<'a>) -> Result<Owner<'a>> {
    let body = account(OWNER_PASSWORD);
    let created = owner.call(Method::POST, ACCOUNTS, Some(&body)).await?;
    ensure!(created.status() == StatusCode::CREATED, "no account");
    let member = sign_in(owner.stack).await?;
    enroll(&member).await?;
    Ok(member)
}

async fn save(caller: &Owner<'_>, id: &str, settings: &Value) -> Result<StatusCode> {
    let mut body = json!({
        "repository": "user/shop", "branch": "main", "port": 3000,
        "health_path": "/health", "memory_mb": 256, "cpu_millis": 500, "source": "compose"
    });
    for (key, value) in settings.as_object().context("no settings")? {
        body[key] = value.clone();
    }
    let path = format!("/api/v1/apps/{id}");
    Ok(caller.call(Method::PUT, &path, Some(&body)).await?.status())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_needs_two_factor_login_and_never_becomes_the_owner() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let valid = account(OWNER_PASSWORD);
    let anonymous = stack
        .send(Method::POST, ACCOUNTS, &[], Some(&valid))
        .await?;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let guess = account(WRONG_PASSWORD);
    assert_eq!(
        refusal(&owner, Method::POST, ACCOUNTS, Some(&guess)).await?,
        "wrong_password"
    );
    let created = owner.call(Method::POST, ACCOUNTS, Some(&valid)).await?;
    assert_eq!(created.status(), StatusCode::CREATED);
    assert_eq!(
        refusal(&owner, Method::POST, ACCOUNTS, Some(&valid)).await?,
        "already_exists"
    );

    let member = sign_in(&stack).await?;
    let session = member.get(SESSION).await?;
    assert_eq!(
        session,
        json!({ "email": EMAIL, "has_two_factor": false, "is_owner": false })
    );
    let project = json!({ "name": "blog" });
    for (method, path) in [
        (Method::GET, "/api/v1/apps"),
        (Method::POST, "/api/v1/projects"),
        (Method::GET, "/api/v1/databases"),
        (Method::GET, "/api/v1/github"),
        (Method::GET, "/api/v1/server"),
        (Method::GET, "/api/v1/ws"),
        (Method::GET, ACCOUNTS),
    ] {
        let code = refusal(&member, method, path, Some(&project)).await?;
        assert_eq!(code, "two_factor_required", "{path}");
    }
    enroll(&member).await?;

    let accounts = owner.get(ACCOUNTS).await?;
    let id = text(&accounts[1], "id")?;
    assert_eq!(accounts[1]["email"], EMAIL);
    assert_eq!(accounts[1]["has_two_factor"], true);
    assert!(!accounts.to_string().contains("argon2"));
    let domain = json!({ "hostname": "evil.example" });
    let public = json!({ "is_public": true });
    for (method, path, body) in [
        (Method::GET, ACCOUNTS.to_owned(), None),
        (Method::POST, ACCOUNTS.to_owned(), Some(&valid)),
        (Method::DELETE, format!("{ACCOUNTS}/{id}"), None),
        (
            Method::PUT,
            "/api/v1/server/domain".to_owned(),
            Some(&domain),
        ),
        (Method::DELETE, "/api/v1/server/domain".to_owned(), None),
        (
            Method::PUT,
            "/api/v1/server/panel".to_owned(),
            Some(&public),
        ),
    ] {
        let code = refusal(&member, method, &path, body).await?;
        assert_eq!(code, "owner_required", "{path}");
    }
    let removal = json!({ "password": PASSWORD, "code": "000000" });
    assert_eq!(
        refusal(&member, Method::POST, DISABLE, Some(&removal)).await?,
        "two_factor_required"
    );

    let project = member.create("/api/v1/projects", &project).await?;
    member
        .create_application(&text(&project, "id")?, "web", "user/web")
        .await?;
    reset_two_factor(stack.config()?, &mut Vec::new()).await?;
    reset_password(stack.config()?, &mut Vec::new()).await?;
    assert_eq!(member.get(SESSION).await?["has_two_factor"], true);
    let signed_out = owner.call(Method::GET, SESSION, None).await?;
    assert_eq!(signed_out.status(), StatusCode::UNAUTHORIZED);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_account_loses_access_and_leaves_its_applications() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let member = add_member(&owner).await?;
    connect(&member).await?;
    let project = member
        .create("/api/v1/projects", &json!({ "name": "blog" }))
        .await?;
    let application = member
        .create_application(&text(&project, "id")?, "web", PRIVATE_REPOSITORY)
        .await?;
    stack.publish(PRIVATE_REPOSITORY, &website("private"))?;
    let id = text(&application, "id")?;
    member.deploy_live(&id).await?;

    let accounts = owner.get(ACCOUNTS).await?;
    let path = |index: usize| -> Result<String> {
        Ok(format!("{ACCOUNTS}/{}", text(&accounts[index], "id")?))
    };
    assert_eq!(
        refusal(&owner, Method::DELETE, &path(0)?, None).await?,
        "not_found"
    );
    let removed = owner.call(Method::DELETE, &path(1)?, None).await?;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    let expelled = member.call(Method::GET, "/api/v1/apps", None).await?;
    assert_eq!(expelled.status(), StatusCode::UNAUTHORIZED);
    assert!(sign_in(&stack).await.is_err());

    let hostname = text(&application, "hostname")?;
    assert_eq!(stack.visit(&hostname, "/").await?.1, "private");
    assert_eq!(stack.query("SELECT count(*) FROM github_connections")?, "0");
    connect(&owner).await?;
    let refused = owner.deploy(&id).await?;
    assert_eq!(refused["failure_code"], "repository_not_found");
    let settings = json!({ "repository": PRIVATE_REPOSITORY, "source": "dockerfile" });
    assert_eq!(save(&owner, &id, &settings).await?, StatusCode::OK);
    owner.deploy_live(&id).await?;
    let audit = stack.query("SELECT string_agg(action || ' ' || resource, ',') FROM audit_logs")?;
    for action in ["account.create", "account.remove"] {
        assert!(audit.contains(action) && audit.contains(EMAIL), "{audit}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_cannot_use_the_github_connection_of_the_owner() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    connect(&owner).await?;
    stack.publish(PRIVATE_REPOSITORY, &website("private"))?;
    let project = owner
        .create("/api/v1/projects", &json!({ "name": "blog" }))
        .await?;
    let project = text(&project, "id")?;
    let public = owner
        .create_application(&project, "public", "user/web")
        .await?;
    let member = add_member(&owner).await?;

    assert!(member.get("/api/v1/github").await?["connection"].is_null());
    for (method, path) in [
        (Method::GET, "/api/v1/github/repositories"),
        (Method::DELETE, "/api/v1/github"),
    ] {
        assert_eq!(refusal(&member, method, path, None).await?, "not_found");
    }
    let registration: Value = owner
        .call(Method::POST, "/api/v1/github/registration", None)
        .await?
        .json()
        .await?;
    assert_eq!(registration["error"]["code"], "github_connected");

    let own = member
        .create_application(&project, "own", PRIVATE_REPOSITORY)
        .await?;
    let settings = json!({ "repository": PRIVATE_REPOSITORY, "source": "dockerfile" });
    let public = text(&public, "id")?;
    assert_eq!(save(&member, &public, &settings).await?, StatusCode::OK);
    for id in [text(&own, "id")?, public.clone()] {
        for caller in [&member, &owner] {
            let refused = caller.deploy(&id).await?;
            assert_eq!(refused["failure_code"], "repository_not_found");
        }
    }
    assert_eq!(save(&owner, &public, &settings).await?, StatusCode::OK);
    let refused = owner.deploy(&public).await?;
    assert_eq!(refused["failure_code"], "repository_not_found");

    connect(&member).await?;
    member.deploy_live(&text(&own, "id")?).await?;
    assert_eq!(stack.query("SELECT count(*) FROM github_connections")?, "2");
    Ok(())
}

const REQUESTS_SERVER: &str = "
services:
  web: {build: ., ports: ['3000']}
  tool: {build: ., command: [sleep, '3600'], volumes: ['/var/run/docker.sock:/docker.sock']}
";
const CAN_REQUEST_SERVER: &str = "
services:
  web: {build: ., ports: ['3000']}
  tool: {build: ., command: [sleep, '3600'], privileged: '${POWER:-false}'}
";

#[tokio::test(flavor = "multi_thread")]
async fn a_member_cannot_reach_the_server_through_a_compose_file() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let member = add_member(&owner).await?;
    let publish = |compose: &str| {
        let files = [("Dockerfile", &*website("shop")), ("compose.yml", compose)];
        stack.publish_files("user/shop", &files)
    };
    publish(REQUESTS_SERVER)?;
    let application = create(&member, &json!({ "main_service": "web" })).await?;
    let id = text(&application, "id")?;
    for caller in [&member, &owner] {
        let refused = caller.deploy(&id).await?;
        assert_eq!(refused["failure_code"], "server_access_denied");
        let message = text(&refused, "failure_message")?;
        assert!(message.contains("tool: /var/run/docker.sock"), "{message}");
    }
    assert!(stack.application_containers()?.is_empty());

    publish(CAN_REQUEST_SERVER)?;
    let settings = json!({ "main_service": "web", "repository": "user/other" });
    assert_eq!(save(&owner, &id, &settings).await?, StatusCode::OK);
    let settings = json!({ "main_service": "web" });
    assert_eq!(save(&owner, &id, &settings).await?, StatusCode::OK);
    owner.deploy_live(&id).await?;
    let power = format!("/api/v1/apps/{id}/environment/POWER");
    let on = json!({ "value": "true", "is_secret": false });
    let saved = member.call(Method::PUT, &power, Some(&on)).await?;
    assert_eq!(saved.status(), StatusCode::NO_CONTENT);
    let restart = format!("/api/v1/apps/{id}/restart");
    let restarted = refusal(&member, Method::POST, &restart, None).await?;
    assert_eq!(restarted, "not_started");
    let refused = member.deploy(&id).await?;
    assert_eq!(refused["failure_code"], "server_access_denied");

    assert_eq!(save(&owner, &id, &settings).await?, StatusCode::OK);
    let live = owner.deploy_live(&id).await?;
    let tool = format!("{}-app-{}-tool", stack.instance, text(&live, "id")?);
    let privileged = docker(&["inspect", "--format", "{{.HostConfig.Privileged}}", &tool])?;
    assert_eq!(privileged.trim(), "true");
    for (method, path) in [
        (Method::PUT, power.clone()),
        (Method::DELETE, power.clone()),
        (Method::PUT, format!("/api/v1/apps/{id}/environment/PATH")),
    ] {
        let code = refusal(&member, method, &path, Some(&on)).await?;
        assert_eq!(code, "server_access_protected", "{path}");
    }
    assert_eq!(save(&member, &id, &settings).await?, StatusCode::FORBIDDEN);
    assert_eq!(member.command(&restart).await?, StatusCode::NO_CONTENT);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_gives_access_to_another_person_in_the_browser() -> Result<()> {
    let stack = Stack::start().await?;
    stack.register().await?;
    run_browser_test(&stack, "accounts", &[]).await
}
