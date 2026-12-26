use cargo_packager_updater::semver::Version;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpdateFailure {
    Check,
    Download,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckTrigger {
    Automatic,
    #[cfg(test)]
    Manual,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OperationId(u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    Downloading { received: u64, total: Option<u64> },
    Ready { version: Version },
    External { version: Version },
    Applying { version: Version },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdatePresentation {
    Hidden,
    Downloading { received: u64, total: Option<u64> },
    Ready { version: String },
    External { version: String },
    Applying,
}

impl UpdateState {
    #[must_use]
    pub fn presentation(&self) -> UpdatePresentation {
        match self {
            Self::Idle | Self::Checking => UpdatePresentation::Hidden,
            Self::Downloading { received, total } => UpdatePresentation::Downloading {
                received: *received,
                total: *total,
            },
            Self::Ready { version } => UpdatePresentation::Ready {
                version: version.to_string(),
            },
            Self::External { version } => UpdatePresentation::External {
                version: version.to_string(),
            },
            Self::Applying { .. } => UpdatePresentation::Applying,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CandidateDecision {
    Accept,
    Ignore,
    Stale,
}

#[derive(Debug)]
pub struct UpdateMachine {
    state: UpdateState,
    previous: UpdateState,
    in_flight: Option<OperationId>,
    trigger: Option<CheckTrigger>,
    next_operation: u64,
}

impl Default for UpdateMachine {
    fn default() -> Self {
        Self {
            state: UpdateState::Idle,
            previous: UpdateState::Idle,
            in_flight: None,
            trigger: None,
            next_operation: 0,
        }
    }
}

impl UpdateMachine {
    #[must_use]
    pub const fn state(&self) -> &UpdateState {
        &self.state
    }

    #[must_use]
    pub fn presentation(&self) -> UpdatePresentation {
        self.state.presentation()
    }

    #[must_use]
    #[cfg(test)]
    pub const fn is_busy(&self) -> bool {
        self.in_flight.is_some()
    }

    pub fn begin_check(&mut self, trigger: CheckTrigger) -> Option<OperationId> {
        if self.in_flight.is_some() {
            return None;
        }
        if trigger == CheckTrigger::Automatic
            && matches!(
                self.state,
                UpdateState::Ready { .. } | UpdateState::External { .. }
            )
        {
            return None;
        }

        let id = OperationId(self.next_operation);
        self.next_operation = self.next_operation.saturating_add(1);
        self.previous = self.state.clone();
        self.trigger = Some(trigger);
        self.in_flight = Some(id);
        self.state = UpdateState::Checking;
        Some(id)
    }

    pub fn decide_candidate(&self, id: OperationId, version: &Version) -> CandidateDecision {
        if self.in_flight != Some(id) {
            return CandidateDecision::Stale;
        }
        if let UpdateState::Ready { version: staged } = &self.previous
            && version <= staged
        {
            return CandidateDecision::Ignore;
        }
        CandidateDecision::Accept
    }

    pub fn begin_download(&mut self, id: OperationId) -> bool {
        if self.in_flight != Some(id) {
            return false;
        }
        self.state = UpdateState::Downloading {
            received: 0,
            total: None,
        };
        true
    }

    pub fn progress(&mut self, id: OperationId, received: u64, total: Option<u64>) -> bool {
        if self.in_flight != Some(id) {
            return false;
        }
        self.state = UpdateState::Downloading { received, total };
        true
    }

    pub fn staged(&mut self, id: OperationId, version: Version) -> bool {
        if self.in_flight != Some(id) {
            return false;
        }
        self.finish();
        self.state = UpdateState::Ready { version };
        true
    }

    pub fn external(&mut self, id: OperationId, version: Version) -> bool {
        if self.in_flight != Some(id) {
            return false;
        }
        self.finish();
        self.state = UpdateState::External { version };
        true
    }

    /// Preserve the staged offer after an unsuccessful check or download.
    pub fn restore(&mut self, id: OperationId) -> bool {
        if self.in_flight != Some(id) {
            return false;
        }
        self.state = self.previous.clone();
        self.finish();
        true
    }

    pub fn begin_apply(&mut self) -> Option<OperationId> {
        let UpdateState::Ready { version } = &self.state else {
            return None;
        };
        if self.in_flight.is_some() {
            return None;
        }
        let version = version.clone();
        let id = OperationId(self.next_operation);
        self.next_operation = self.next_operation.saturating_add(1);
        self.previous = self.state.clone();
        self.in_flight = Some(id);
        self.state = UpdateState::Applying { version };
        Some(id)
    }

    const fn finish(&mut self) {
        self.in_flight = None;
        self.trigger = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), String>;

    const fn version(major: u64, minor: u64, patch: u64) -> Version {
        Version::new(major, minor, patch)
    }

    fn ensure(condition: bool, message: &str) -> TestResult {
        if condition {
            Ok(())
        } else {
            Err(message.to_owned())
        }
    }

    fn ensure_eq<T: PartialEq + std::fmt::Debug>(actual: &T, expected: &T) -> TestResult {
        if actual == expected {
            Ok(())
        } else {
            Err(format!("expected {expected:?}, got {actual:?}"))
        }
    }

    fn start(machine: &mut UpdateMachine, trigger: CheckTrigger) -> Result<OperationId, String> {
        machine
            .begin_check(trigger)
            .ok_or_else(|| "check should start".to_owned())
    }

    fn stage(machine: &mut UpdateMachine, version: Version) -> TestResult {
        let id = start(machine, CheckTrigger::Automatic)?;
        ensure_eq(
            &machine.decide_candidate(id, &version),
            &CandidateDecision::Accept,
        )?;
        ensure(machine.begin_download(id), "download should start")?;
        ensure(machine.staged(id, version), "update should stage")
    }

    #[test]
    fn concurrent_checks_are_coalesced() -> TestResult {
        let mut machine = UpdateMachine::default();
        let _ = start(&mut machine, CheckTrigger::Manual)?;
        ensure_eq(&machine.begin_check(CheckTrigger::Automatic), &None)?;
        ensure_eq(&machine.begin_check(CheckTrigger::Manual), &None)
    }

    #[test]
    fn automatic_discovery_is_skipped_while_staged() -> TestResult {
        let mut machine = UpdateMachine::default();
        stage(&mut machine, version(0, 2, 0))?;
        ensure_eq(&machine.begin_check(CheckTrigger::Automatic), &None)?;
        ensure(
            matches!(machine.state(), UpdateState::Ready { .. }),
            "state should remain Ready",
        )
    }

    #[test]
    fn manual_check_replaces_staged_only_with_a_newer_version() -> TestResult {
        let mut machine = UpdateMachine::default();
        stage(&mut machine, version(0, 2, 0))?;

        let id = start(&mut machine, CheckTrigger::Manual)?;
        ensure_eq(
            &machine.decide_candidate(id, &version(0, 2, 0)),
            &CandidateDecision::Ignore,
        )?;
        ensure(machine.restore(id), "restore should succeed")?;
        ensure_eq(
            machine.state(),
            &UpdateState::Ready {
                version: version(0, 2, 0),
            },
        )?;

        let id = start(&mut machine, CheckTrigger::Manual)?;
        ensure_eq(
            &machine.decide_candidate(id, &version(0, 3, 0)),
            &CandidateDecision::Accept,
        )
    }

    #[test]
    fn failed_recheck_restores_staged_update() -> TestResult {
        let mut machine = UpdateMachine::default();
        stage(&mut machine, version(0, 2, 0))?;

        let id = start(&mut machine, CheckTrigger::Manual)?;
        ensure(machine.restore(id), "restore should succeed")?;
        ensure_eq(
            machine.state(),
            &UpdateState::Ready {
                version: version(0, 2, 0),
            },
        )?;
        ensure(!machine.is_busy(), "machine should not be busy")
    }

    #[test]
    fn stale_completions_are_rejected() -> TestResult {
        let mut machine = UpdateMachine::default();
        let stale = start(&mut machine, CheckTrigger::Automatic)?;
        ensure(machine.restore(stale), "initial restore should succeed")?;

        let fresh = start(&mut machine, CheckTrigger::Manual)?;
        ensure(!machine.restore(stale), "stale restore must be rejected")?;
        ensure(machine.restore(fresh), "fresh restore should succeed")
    }

    #[test]
    fn download_progress_is_reported_until_staged() -> TestResult {
        let mut machine = UpdateMachine::default();
        let id = start(&mut machine, CheckTrigger::Manual)?;
        let candidate = version(0, 2, 0);
        ensure_eq(
            &machine.decide_candidate(id, &candidate),
            &CandidateDecision::Accept,
        )?;
        ensure(machine.begin_download(id), "download should begin")?;
        ensure(machine.progress(id, 10, Some(20)), "progress should update")?;
        ensure_eq(
            &machine.presentation(),
            &UpdatePresentation::Downloading {
                received: 10,
                total: Some(20),
            },
        )?;
        ensure(machine.progress(id, 20, None), "progress should update")?;
        ensure_eq(
            &machine.presentation(),
            &UpdatePresentation::Downloading {
                received: 20,
                total: None,
            },
        )?;
        ensure(machine.staged(id, candidate), "staged should succeed")?;
        ensure_eq(
            &machine.presentation(),
            &UpdatePresentation::Ready {
                version: "0.2.0".to_string(),
            },
        )
    }

    #[test]
    fn externally_managed_discovery_exposes_release() -> TestResult {
        let mut machine = UpdateMachine::default();
        let id = start(&mut machine, CheckTrigger::Automatic)?;
        let candidate = version(0, 2, 0);
        ensure_eq(
            &machine.decide_candidate(id, &candidate),
            &CandidateDecision::Accept,
        )?;
        ensure(machine.external(id, candidate), "external should succeed")?;
        ensure_eq(
            &machine.presentation(),
            &UpdatePresentation::External {
                version: "0.2.0".to_string(),
            },
        )
    }

    #[test]
    fn applying_is_only_allowed_while_staged_and_blocks_checks() -> TestResult {
        let mut machine = UpdateMachine::default();
        ensure(
            machine.begin_apply().is_none(),
            "apply must not start before Ready",
        )?;

        stage(&mut machine, version(0, 2, 0))?;
        let id = machine
            .begin_apply()
            .ok_or_else(|| "apply should start".to_owned())?;
        ensure_eq(&machine.presentation(), &UpdatePresentation::Applying)?;
        ensure_eq(&machine.begin_check(CheckTrigger::Manual), &None)?;

        ensure(machine.restore(id), "restore should succeed")?;
        ensure(
            matches!(machine.state(), UpdateState::Ready { .. }),
            "state should return to Ready",
        )
    }
}
