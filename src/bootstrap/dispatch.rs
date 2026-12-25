//! Runtime policy only. The pure Application coordinator owns dispatch decisions.
use ainbox_application::dispatch::{
    ActionDispatchRepository, DispatchCoordinator, DispatchCredentials, DispatchUnavailable,
    ProducerActionTransport,
};
use std::time::Duration;

pub(crate) async fn run<
    R: ActionDispatchRepository,
    C: DispatchCredentials,
    T: ProducerActionTransport,
>(
    mut coordinator: DispatchCoordinator<R, C, T>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> Result<(), DispatchUnavailable> {
    coordinator.recover().await?;
    loop {
        if *stop.borrow() || stop.has_changed().is_err() {
            return Ok(());
        }
        // Finish the bounded started request before observing shutdown.
        coordinator.tick().await?;
        tokio::select! { _ = stop.changed() => {}, _ = tokio::time::sleep(Duration::from_secs(1)) => {} }
    }
}
