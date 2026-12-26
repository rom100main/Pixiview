mod cargo;
mod installation;
mod restart;
mod state;

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{App, AppContext as _, Context, Entity, Global, Subscription, Task};

use cargo::{CargoPackagerSource, CargoStagedUpdate};
use installation::{InstallationKind, RELEASES_PAGE_URL};
use state::{
    CandidateDecision, CheckTrigger, OperationId, UpdateFailure, UpdateMachine, UpdateState,
};

pub use state::UpdatePresentation;

const FIRST_CHECK_DELAY: Duration = Duration::from_secs(10);
const CHECK_INTERVAL: Duration = Duration::from_hours(1);
const WINDOW_POLL_INTERVAL: Duration = Duration::from_millis(200);

const UPDATE_ENDPOINT: &str = "https://rom100main.github.io/Pixiview/latest.json";
const UPDATER_PUBKEY: &str = env!("PIXIVIEW_UPDATER_PUBKEY");

struct GlobalUpdater(Entity<Updater>);

impl Global for GlobalUpdater {}

struct Staged {
    update: CargoStagedUpdate,
    bytes: Vec<u8>,
}

enum OperationMessage {
    Checked {
        id: OperationId,
        outcome: Result<Option<CargoStagedUpdate>, UpdateFailure>,
    },
    Progress {
        id: OperationId,
        received: u64,
        total: Option<u64>,
    },
    Downloaded {
        id: OperationId,
        outcome: Result<Staged, UpdateFailure>,
    },
}

pub struct Updater {
    source: Arc<CargoPackagerSource>,
    installation: InstallationKind,
    machine: UpdateMachine,
    staged: Option<Staged>,
    sender: mpsc::UnboundedSender<OperationMessage>,
    _listener_task: Task<()>,
    schedule_task: Task<()>,
    _quit_subscription: Subscription,
}

impl Updater {
    fn new(
        source: Arc<CargoPackagerSource>,
        installation: InstallationKind,
        cx: &Context<Self>,
    ) -> Self {
        let (sender, mut receiver) = mpsc::unbounded();
        let listener_task = cx.spawn(async move |this, cx| {
            while let Some(message) = receiver.next().await {
                if this
                    .update(cx, |updater, cx| updater.handle(message, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            _quit_subscription: cx.on_app_quit(|updater, _| {
                let staged = updater.take_install();
                async move {
                    if let Some(staged) = staged {
                        restart::install(staged);
                    }
                }
            }),
            source,
            installation,
            machine: UpdateMachine::default(),
            staged: None,
            sender,
            _listener_task: listener_task,
            schedule_task: Task::ready(()),
        }
    }

    #[must_use]
    pub fn get(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalUpdater>()
            .map(|global| global.0.clone())
    }

    #[must_use]
    pub fn presentation(&self) -> UpdatePresentation {
        self.machine.presentation()
    }

    pub fn activate(&mut self, cx: &mut Context<Self>) {
        match self.machine.state() {
            UpdateState::Ready { .. } => self.start_apply(cx),
            UpdateState::External { .. } => cx.open_url(RELEASES_PAGE_URL),
            _ => {}
        }
    }

    fn start_check(&mut self, trigger: CheckTrigger, cx: &mut Context<Self>) {
        let Some(id) = self.machine.begin_check(trigger) else {
            return;
        };
        let source = Arc::clone(&self.source);
        let sender = self.sender.clone();
        let spawned = std::thread::Builder::new()
            .name("pixiview-update-check".into())
            .spawn(move || {
                let outcome = source.check();
                let _ = sender.unbounded_send(OperationMessage::Checked { id, outcome });
            });
        if let Err(error) = spawned {
            eprintln!("Failed to start update discovery: {error}");
            self.handle_failure(id, cx);
            return;
        }
        cx.notify();
    }

    fn start_download(
        &mut self,
        id: OperationId,
        update: CargoStagedUpdate,
        cx: &mut Context<Self>,
    ) {
        let sender = self.sender.clone();
        let progress_sender = self.sender.clone();
        let spawned = std::thread::Builder::new()
            .name("pixiview-update-download".into())
            .spawn(move || {
                let outcome = update
                    .download(|received, total| {
                        let _ = progress_sender.unbounded_send(OperationMessage::Progress {
                            id,
                            received,
                            total,
                        });
                    })
                    .map(|bytes| Staged { update, bytes });
                let _ = sender.unbounded_send(OperationMessage::Downloaded { id, outcome });
            });
        if let Err(error) = spawned {
            eprintln!("Failed to start update download: {error}");
            self.handle_failure(id, cx);
        }
    }

    fn start_apply(&mut self, cx: &mut Context<Self>) {
        if self.staged.is_some() && self.machine.begin_apply().is_some() {
            cx.notify();
            cx.quit();
        }
    }

    const fn take_install(&mut self) -> Option<Staged> {
        if matches!(self.machine.state(), UpdateState::Applying { .. }) {
            self.staged.take()
        } else {
            None
        }
    }

    fn handle(&mut self, message: OperationMessage, cx: &mut Context<Self>) {
        match message {
            OperationMessage::Checked { id, outcome } => self.handle_checked(id, outcome, cx),
            OperationMessage::Progress {
                id,
                received,
                total,
            } => {
                if self.machine.progress(id, received, total) {
                    cx.notify();
                }
            }
            OperationMessage::Downloaded { id, outcome } => match outcome {
                Ok(staged) => {
                    if self.machine.staged(id, staged.update.version().clone()) {
                        self.staged = Some(staged);
                        cx.notify();
                    }
                }
                Err(_) => self.handle_failure(id, cx),
            },
        }
    }

    fn handle_checked(
        &mut self,
        id: OperationId,
        outcome: Result<Option<CargoStagedUpdate>, UpdateFailure>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Err(_) => self.handle_failure(id, cx),
            Ok(None) => {
                if self.machine.restore(id) {
                    cx.notify();
                }
            }
            Ok(Some(update)) => {
                let version = update.version().clone();
                match self.machine.decide_candidate(id, &version) {
                    CandidateDecision::Stale => {}
                    CandidateDecision::Ignore => {
                        if self.machine.restore(id) {
                            cx.notify();
                        }
                    }
                    CandidateDecision::Accept => {
                        if self.installation.is_self_managed() {
                            if self.machine.begin_download(id) {
                                self.start_download(id, update, cx);
                                cx.notify();
                            }
                        } else if self.machine.external(id, version) {
                            cx.notify();
                        }
                    }
                }
            }
        }
    }

    fn handle_failure(&mut self, id: OperationId, cx: &mut Context<Self>) {
        if self.machine.restore(id) {
            cx.notify();
        }
    }

    /// App-scoped automatic scheduling loop.
    fn start_scheduling(&mut self, cx: &mut Context<Self>) {
        self.schedule_task = cx.spawn(async move |this, cx| {
            loop {
                let has_window = this
                    .update(cx, |_updater, cx| !cx.windows().is_empty())
                    .unwrap_or(false);
                if has_window {
                    break;
                }
                cx.background_executor().timer(WINDOW_POLL_INTERVAL).await;
            }
            cx.background_executor().timer(FIRST_CHECK_DELAY).await;
            loop {
                let scheduled = this.update(cx, |updater, cx| {
                    updater.start_check(CheckTrigger::Automatic, cx);
                });
                if scheduled.is_err() {
                    break;
                }
                cx.background_executor().timer(CHECK_INTERVAL).await;
            }
        });
    }
}

fn configured_endpoint() -> Option<String> {
    if cfg!(debug_assertions) {
        std::env::var("PIXIVIEW_UPDATE_ENDPOINT")
            .ok()
            .filter(|value| !value.trim().is_empty())
    } else {
        Some(UPDATE_ENDPOINT.to_owned())
    }
}

pub fn init(cx: &mut App) {
    let Some(endpoint) = configured_endpoint() else {
        return;
    };
    let Ok(source) = CargoPackagerSource::production(&endpoint, UPDATER_PUBKEY) else {
        eprintln!("Update endpoint, public key, or build version is invalid; updater disabled");
        return;
    };
    let updater = cx.new(|cx| Updater::new(Arc::new(source), InstallationKind::detect(), cx));
    updater.update(cx, Updater::start_scheduling);
    cx.set_global(GlobalUpdater(updater));
}
