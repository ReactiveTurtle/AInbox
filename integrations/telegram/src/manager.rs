//! One setup owner and one drainable delivery worker. Accepted commands outlive callers.
use std::{path::PathBuf, sync::Arc};

use serde::Serialize;
use serde_json::Value;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{Adapter, Error, now_millis, runner, secrets::SecretStore, setup::Setup};

// Deliberately not Debug/Serialize: ConnectBot contains a secret.
pub enum Operation {
    Register,
    ConnectBot(String),
    BeginPairing {
        polling_ownership_confirmed: bool,
    },
    CheckPairing {
        pairing_id: String,
    },
    ConfirmPairing {
        pairing_id: String,
        user_id: i64,
        chat_id: i64,
    },
    Delivery(bool),
    Replies(bool),
    Test {
        request_id: String,
    },
    Shutdown,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerStatus {
    pub active: bool,
    pub last_error: Option<Error>,
}

struct Command {
    operation: Operation,
    reply: oneshot::Sender<Result<Value, Error>>,
    // The actor, not the HTTP future, owns the reservation until completion.
    permit: OwnedSemaphorePermit,
}

#[derive(Clone)]
pub struct Manager {
    directory: PathBuf,
    instance_id: String,
    commands: mpsc::Sender<Command>,
    interrupt: watch::Sender<bool>,
    admission: Arc<Semaphore>,
    status: watch::Receiver<WorkerStatus>,
}

impl Manager {
    /// Explicit process lifetime only: never called by GET/status or discovery.
    pub async fn start<S: SecretStore + 'static>(
        setup: Setup<S>,
    ) -> Result<(Self, JoinHandle<Result<(), Error>>), Error> {
        let (directory, instance_id) = setup.control_identity().await?;
        let adapter = if setup.status(now_millis()?).await?.delivery.is_some() {
            Some(setup.adapter().await?)
        } else {
            None
        };
        let (commands, receiver) = mpsc::channel(1);
        let (interrupt, _) = watch::channel(false);
        let (status, observed) = watch::channel(WorkerStatus {
            active: false,
            last_error: None,
        });
        let manager = Self {
            directory,
            instance_id,
            commands,
            interrupt: interrupt.clone(),
            admission: Arc::new(Semaphore::new(1)),
            status: observed,
        };
        let actor = Actor {
            profile: manager.instance_id.clone(),
            setup,
            adapter,
            worker: None,
            receiver,
            interrupt,
            status,
            fault: None,
        };
        Ok((manager, tokio::spawn(actor.run())))
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }
    pub fn state_directory(&self) -> &std::path::Path {
        &self.directory
    }
    pub fn worker_status(&self) -> WorkerStatus {
        *self.status.borrow()
    }

    pub async fn execute(&self, operation: Operation) -> Result<Value, Error> {
        let permit = self
            .admission
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::AlreadyRunning)?;
        self.submit(operation, permit).await
    }

    /// Process shutdown waits for an accepted management operation as well as I/O.
    pub async fn shutdown(&self) -> Result<(), Error> {
        let permit = self
            .admission
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::Unavailable)?;
        self.submit(Operation::Shutdown, permit).await.map(|_| ())
    }

    async fn submit(
        &self,
        operation: Operation,
        permit: OwnedSemaphorePermit,
    ) -> Result<Value, Error> {
        let (reply, received) = oneshot::channel();
        self.interrupt.send_replace(true);
        if self
            .commands
            .try_send(Command {
                operation,
                reply,
                permit,
            })
            .is_err()
        {
            self.interrupt.send_replace(false);
            return Err(Error::Unavailable);
        }
        // Dropping received does not drop the command, worker or in-flight I/O.
        received.await.map_err(|_| Error::Unavailable)?
    }
}

type DeliveryTask = JoinHandle<(Adapter, Result<(), Error>)>;

struct Actor<S: SecretStore> {
    profile: String,
    setup: Setup<S>,
    adapter: Option<Adapter>,
    worker: Option<DeliveryTask>,
    receiver: mpsc::Receiver<Command>,
    interrupt: watch::Sender<bool>,
    status: watch::Sender<WorkerStatus>,
    fault: Option<Error>,
}

fn value(item: impl Serialize) -> Result<Value, Error> {
    serde_json::to_value(item).map_err(|_| Error::Storage)
}

impl<S: SecretStore + 'static> Actor<S> {
    fn resume(&mut self) {
        if self.fault.is_some() || self.worker.is_some() {
            return;
        }
        let Some(mut adapter) = self.adapter.take() else {
            return;
        };
        let stop = self.interrupt.subscribe();
        let status = self.status.clone();
        status.send_replace(WorkerStatus {
            active: true,
            last_error: None,
        });
        self.worker = Some(tokio::spawn(async move {
            let result = runner::run_until(&mut adapter, stop, |event| {
                status.send_replace(WorkerStatus {
                    active: true,
                    last_error: event.error,
                });
                Ok(())
            })
            .await;
            (adapter, result)
        }));
    }

    fn retain_worker(
        &mut self,
        finished: Result<(Adapter, Result<(), Error>), tokio::task::JoinError>,
    ) -> Result<(), Error> {
        let (adapter, result) = finished.map_err(|_| Error::Unavailable)?;
        self.adapter = Some(adapter);
        self.fault = result.err();
        self.status.send_replace(WorkerStatus {
            active: false,
            last_error: self.fault,
        });
        Ok(())
    }

    async fn drain(&mut self) -> Result<(), Error> {
        self.interrupt.send_replace(true);
        if let Some(worker) = self.worker.take() {
            self.retain_worker(worker.await)?;
        }
        Ok(())
    }

    async fn apply(&mut self, operation: Operation) -> Result<Value, Error> {
        if self.setup.control_identity().await?.1 != self.profile {
            return Err(Error::ForeignState);
        }
        match operation {
            Operation::Register => {
                self.setup.register_consumer().await?;
            }
            Operation::ConnectBot(token) => self.setup.connect_bot(token).await?,
            Operation::BeginPairing {
                polling_ownership_confirmed,
            } => {
                return value(
                    self.setup
                        .begin_pairing(polling_ownership_confirmed, now_millis()?)
                        .await?,
                );
            }
            Operation::CheckPairing { pairing_id } => {
                if self
                    .setup
                    .status(now_millis()?)
                    .await?
                    .pairing_id
                    .as_deref()
                    != Some(pairing_id.as_str())
                {
                    return Err(Error::PairingExpired);
                }
                self.setup.poll_pairing(now_millis()?).await?;
            }
            Operation::ConfirmPairing {
                pairing_id,
                user_id,
                chat_id,
            } => {
                self.setup
                    .confirm_pairing(&pairing_id, user_id, chat_id, now_millis()?)
                    .await?;
            }
            Operation::Delivery(enabled) => {
                if self.adapter.is_none() {
                    self.adapter = Some(self.setup.adapter().await?);
                }
                self.adapter
                    .as_mut()
                    .ok_or(Error::SetupIncomplete)?
                    .set_enabled(enabled, now_millis()?)
                    .await?;
                self.fault = None;
            }
            Operation::Replies(enabled) => {
                if self.adapter.is_none() {
                    self.adapter = Some(self.setup.adapter().await?);
                }
                let offset = self.setup.pairing_offset().await?;
                self.adapter
                    .as_mut()
                    .ok_or(Error::SetupIncomplete)?
                    .set_replies_enabled(enabled, offset)
                    .await?;
                self.fault = None;
            }
            Operation::Test { request_id } => {
                if self.adapter.is_none() {
                    self.adapter = Some(self.setup.adapter().await?);
                }
                return value(
                    self.adapter
                        .as_mut()
                        .ok_or(Error::SetupIncomplete)?
                        .send_test(request_id)
                        .await?,
                );
            }
            Operation::Shutdown => return Err(Error::Configuration),
        }
        value(self.setup.status(now_millis()?).await?)
    }

    async fn run(mut self) -> Result<(), Error> {
        self.resume();
        let result = async {
            loop {
                let command = tokio::select! {
                    biased;
                    command = self.receiver.recv() => command,
                    finished = async { self.worker.as_mut().expect("guarded worker").await }, if self.worker.is_some() => {
                        self.worker.take();
                        self.retain_worker(finished)?;
                        continue;
                    }
                };
                let Some(command) = command else { break; };
                self.drain().await?;
                if matches!(command.operation, Operation::Shutdown) {
                    return Ok(Some(command));
                }
                let outcome = self.apply(command.operation).await;
                // Reset only while this actor still owns the command permit. A new
                // caller can then signal quiesce without its signal being overwritten.
                self.interrupt.send_replace(false);
                self.resume();
                drop(command.permit);
                let _ = command.reply.send(outcome);
            }
            Ok(None)
        }.await;
        let drained = self.drain().await;
        let closed = if let Some(adapter) = self.adapter.take() {
            adapter.close().await
        } else {
            Ok(())
        };
        let setup_closed = self.setup.close().await;
        self.status.send_replace(WorkerStatus {
            active: false,
            last_error: None,
        });
        let shutdown = result?;
        let outcome = drained.and(closed).and(setup_closed);
        if let Some(command) = shutdown {
            drop(command.permit);
            let _ = command.reply.send(outcome.map(|()| Value::Null));
        }
        outcome
    }
}
