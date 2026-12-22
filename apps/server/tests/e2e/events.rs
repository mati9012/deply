use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use reqwest::{Method, StatusCode};
use serde_json::Value;
use tokio::{
    net::TcpStream,
    time::{Instant, timeout_at},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Error, Message, client::IntoClientRequest},
};

use crate::harness::{Stack, text, website};

const EVENT_DEADLINE: Duration = Duration::from_secs(60);

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub async fn open(
    stack: &Stack,
    path: &str,
    headers: &[(&'static str, &str)],
) -> Result<Result<Socket, u16>> {
    let mut request = format!("ws://{}/api/v1/{path}", stack.address).into_client_request()?;
    for (name, value) in headers {
        request.headers_mut().insert(*name, value.parse()?);
    }
    match connect_async(request).await {
        Ok((socket, _)) => Ok(Ok(socket)),
        Err(Error::Http(response)) => Ok(Err(response.status().as_u16())),
        Err(error) => Err(error.into()),
    }
}

pub async fn next_event(socket: &mut Socket) -> Result<Option<Value>> {
    let deadline = Instant::now() + EVENT_DEADLINE;
    loop {
        match timeout_at(deadline, socket.next()).await? {
            Some(Ok(Message::Text(text))) => return Ok(Some(serde_json::from_str(&text)?)),
            Some(Ok(Message::Ping(_))) => {}
            Some(Ok(Message::Close(_)) | Err(_)) | None => return Ok(None),
            Some(Ok(other)) => bail!("unexpected message {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_signed_in_panel_receives_live_events() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let origin = stack.url("");
    let cookie = owner.cookie.as_str();
    let rejected = [
        (vec![("origin", origin.as_str())], 401),
        (vec![("cookie", cookie)], 403),
        (
            vec![("cookie", cookie), ("origin", "https://evil.example")],
            403,
        ),
        (
            vec![
                ("cookie", "__Host-deply_session=guessed"),
                ("origin", origin.as_str()),
            ],
            401,
        ),
    ];
    for (headers, expected) in rejected {
        let status = open(&stack, "ws", &headers).await?.err();
        assert_eq!(status, Some(expected), "{headers:?}");
    }

    let mut socket = open(&stack, "ws", &[("cookie", cookie), ("origin", &origin)])
        .await?
        .ok()
        .context("the panel was rejected")?;
    let application = owner.publish_application(&website("v1")).await?;
    let id = owner.request_deployment(&text(&application, "id")?).await?;
    let mut has_change = false;
    loop {
        let event = next_event(&mut socket).await?.context("events ended")?;
        assert_eq!(event["deployment_id"], id.as_str());
        has_change |= event["type"] == "deployment.changed";
        let status = owner.get(&format!("/api/v1/deployments/{id}")).await?;
        assert_ne!(status["status"], "failed", "{status}");
        if event["line"]["message"] == "Deployment is live." {
            break;
        }
    }
    assert!(has_change);

    let logout = owner
        .call(Method::POST, "/api/v1/auth/logout", None)
        .await?;
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);
    while next_event(&mut socket).await?.is_some() {}
    Ok(())
}
