use anyhow::{Context, Result, bail};
use deply::{Config, issue_setup_code, reset_password, reset_two_factor, serve};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    match std::env::args().nth(1).as_deref() {
        Some("server") => run_server().await,
        Some("setup") => issue_setup_code(Config::from_env()?, &mut std::io::stdout()).await,
        Some("reset-password") => reset_password(Config::from_env()?, &mut std::io::stdout()).await,
        Some("reset-two-factor") => {
            reset_two_factor(Config::from_env()?, &mut std::io::stdout()).await
        }
        _ => bail!("usage: deply <server|setup|reset-password|reset-two-factor>"),
    }
}

async fn run_server() -> Result<()> {
    let config = Config::from_env()?;
    let listener = TcpListener::bind(config.listen)
        .await
        .with_context(|| format!("could not listen on {}", config.listen))?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    serve(config, listener, async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
    .await
}
