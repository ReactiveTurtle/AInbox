//! Shared explicitly started host; neither entry point installs or repairs autostart.
use crate::{
    Error,
    manager::Manager,
    secrets::SecretStore,
    setup::{Setup, control_link::ControlBinding},
};
use std::future::Future;

pub async fn serve<S: SecretStore + 'static>(
    setup: Setup<S>,
    ready: impl FnOnce(ControlBinding) -> Result<(), Error>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Error> {
    let prepared = async {
        let (binding, control) = setup.control_server().await?;
        let address = binding
            .control_origin
            .strip_prefix("http://")
            .ok_or(Error::Configuration)?;
        let listener = tokio::net::TcpListener::bind(address)
            .await
            .map_err(|_| Error::Unavailable)?;
        Ok::<_, Error>((binding, control, listener))
    }
    .await;
    let (binding, control, listener) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            setup.close().await?;
            return Err(error);
        }
    };
    let (manager, worker) = Manager::start(setup).await?;
    let outcome = async {
        let routes = control.with_manager(manager.clone())?.routes();
        ready(binding)?;
        axum::serve(listener, routes)
            .with_graceful_shutdown(shutdown)
            .await
            .map_err(|_| Error::Unavailable)
    }
    .await;
    let stopped = manager.shutdown().await;
    let joined = worker.await.map_err(|_| Error::Unavailable)?;
    outcome.and(stopped).and(joined)
}
