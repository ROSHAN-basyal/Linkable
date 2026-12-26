//! The pairing window and the one attempt that may run in it (PROTOCOL.md 2).

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use lk_proto::{
    ipc::{PairStage, Pairing},
    msg::{ErrorCode, PairMsg},
    pair,
};
use ring::rand::{SecureRandom, SystemRandom};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{Instant, sleep},
};

use crate::{Change, Clock, shared::Shared, wire};

const WINDOW: Duration = Duration::from_secs(180);
const NEGOTIATION: Duration = Duration::from_secs(15);
const COMPARISON: Duration = Duration::from_secs(60);
const MAX_FAILURES: u8 = 5;
/// Somebody on the network can break the user's attempt and start one of their own just as the user clicks
/// "They match". A code that takes the place of another one can therefore not be confirmed at once.
const READ_NEW_CODE: Duration = Duration::from_millis(1500);
const ENDED: &str = "That pairing attempt has ended.";
// What the user reads (DESIGN.md 6.5). The PC window uses the same words.
const NO_MATCH: &str = "The numbers didn't match, so nothing was connected.";
const TOO_LONG: &str = "That took too long.";
const FAILED: &str = "Couldn't connect the phone.";

struct Attempt {
    token: u64,
    deadline: Instant,
    /// Before this, a confirmation was meant for an earlier code.
    confirmable: Instant,
    local: bool,
    remote: bool,
    /// Both sides confirmed. The attempt can only succeed or fail to save from here on.
    saving: bool,
}

#[derive(Default)]
struct State {
    display: Pairing,
    until: Option<Instant>,
    failures: u8,
    /// A code was on the screen since the window opened.
    code_shown: bool,
    next: u64,
    attempt: Option<Attempt>,
}

pub(crate) struct Gate {
    clock: Arc<dyn Clock>,
    changed: Change,
    signal: Change,
    state: Mutex<State>,
}

pub(crate) struct Lease {
    gate: Arc<Gate>,
    token: u64,
    phone: [u8; 32],
    name: String,
}

impl Gate {
    pub(crate) fn new(clock: Arc<dyn Clock>, changed: Change) -> Self {
        Self { clock, changed, signal: Change::new(), state: Mutex::new(State::default()) }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn notify(&self) {
        self.signal.notify();
        self.changed.notify();
    }

    /// Close the window and the attempt on time, also when nobody asks for the state.
    pub(crate) async fn run(&self) {
        let mut signal = self.signal.subscribe();
        loop {
            signal.borrow_and_update();
            let next = {
                let mut state = self.lock();
                self.expire(&mut state);
                let attempt = state.attempt.as_ref().filter(|attempt| !attempt.saving).map(|attempt| attempt.deadline);
                state.until.into_iter().chain(attempt).min().map(|at| at.saturating_duration_since(self.clock.now()))
            };
            tokio::select! {
                _ = signal.changed() => {}
                _ = sleep(next.unwrap_or_default()), if next.is_some() => {}
            }
        }
    }

    pub(crate) fn open(&self) {
        let mut state = self.lock();
        self.expire(&mut state);
        // Opening again gives a full window and fresh attempts, but never disturbs a comparison.
        if state.attempt.is_some() {
            return;
        }
        state.until = Some(self.clock.now() + WINDOW);
        state.failures = 0;
        state.code_shown = false;
        state.display = Pairing {
            open: true,
            until: Some(self.clock.now_ms().saturating_add(WINDOW.as_millis() as u64)),
            ..Pairing::default()
        };
        self.notify();
    }

    pub(crate) fn close(&self) {
        let mut state = self.lock();
        if state.saving() {
            return;
        }
        state.close();
        state.display = Pairing::default();
        self.notify();
    }

    /// `id` names the attempt the user saw. When another one runs by now, this decision is not about it.
    pub(crate) fn cancel(&self, id: &str) -> anyhow::Result<()> {
        let mut state = self.lock();
        self.expire(&mut state);
        if state.display.attempt.as_deref() != Some(id) {
            anyhow::bail!(ENDED);
        }
        if state.saving() {
            anyhow::bail!("Both devices have confirmed already. Remove the phone if that was a mistake.");
        }
        state.fail(NO_MATCH);
        self.notify();
        Ok(())
    }

    pub(crate) fn confirm(&self, id: &str) -> anyhow::Result<()> {
        let mut state = self.lock();
        self.expire(&mut state);
        if state.display.attempt.as_deref() != Some(id) {
            anyhow::bail!(ENDED);
        }
        if state.display.stage != PairStage::Compare && state.display.stage != PairStage::Confirmed {
            anyhow::bail!("There is no code to compare yet.");
        }
        let attempt = state.attempt.as_mut().ok_or_else(|| wire::error(ErrorCode::PairingClosed))?;
        if self.clock.now() < attempt.confirmable {
            anyhow::bail!("The code has just changed. Compare it again.");
        }
        attempt.local = true;
        state.display.stage = PairStage::Confirmed;
        self.notify();
        Ok(())
    }

    pub(crate) fn snapshot(&self) -> Pairing {
        let mut state = self.lock();
        self.expire(&mut state);
        state.display.clone()
    }

    fn expire(&self, state: &mut State) {
        if state.saving() {
            return;
        }
        let now = self.clock.now();
        if state.until.is_some_and(|until| until <= now) {
            if state.attempt.is_some() {
                state.fail(TOO_LONG);
            }
            state.close();
            self.notify();
        } else if state.attempt.as_ref().is_some_and(|attempt| attempt.deadline <= now) {
            state.fail(TOO_LONG);
            self.notify();
        }
    }

    pub(crate) fn admit(self: &Arc<Self>, phone: [u8; 32], name: String) -> anyhow::Result<Lease> {
        let mut state = self.lock();
        self.expire(&mut state);
        let until = state.until.ok_or_else(|| wire::error(ErrorCode::PairingClosed))?;
        if state.attempt.is_some() {
            return Err(wire::error(ErrorCode::Busy));
        }
        let mut id = [0; 16];
        SystemRandom::new().fill(&mut id).map_err(|_| wire::error(ErrorCode::Internal))?;
        let token = state.next;
        state.next = state.next.wrapping_add(1);
        state.attempt = Some(Attempt {
            token,
            deadline: until.min(self.clock.now() + NEGOTIATION),
            confirmable: self.clock.now(),
            local: false,
            remote: false,
            saving: false,
        });
        state.display.stage = PairStage::Waiting;
        state.display.attempt = Some(pair::hex(&id));
        state.display.phone_name = Some(name.clone());
        state.display.error = None;
        self.notify();
        Ok(Lease { gate: self.clone(), token, phone, name })
    }
}

impl State {
    fn saving(&self) -> bool {
        self.attempt.as_ref().is_some_and(|attempt| attempt.saving)
    }

    fn close(&mut self) {
        self.until = None;
        self.attempt = None;
        self.display.open = false;
        self.display.until = None;
        self.display.attempt = None;
        self.display.code = None;
    }

    fn fail(&mut self, error: &'static str) {
        self.attempt = None;
        self.failures += 1;
        self.display.attempt = None;
        self.display.code = None;
        self.display.stage = PairStage::Failed;
        self.display.error = Some(error.into());
        if self.failures >= MAX_FAILURES {
            self.close();
        }
    }
}

impl Lease {
    fn compare(&self, code: String) -> bool {
        let mut state = self.gate.lock();
        self.gate.expire(&mut state);
        let Some(until) = state.until else { return false };
        let another_code_was_shown = state.code_shown;
        let Some(attempt) = state.attempt.as_mut().filter(|attempt| attempt.token == self.token) else { return false };
        let now = self.gate.clock.now();
        attempt.deadline = until.min(now + COMPARISON);
        if another_code_was_shown {
            attempt.confirmable = now + READ_NEW_CODE;
        }
        state.code_shown = true;
        state.display.stage = PairStage::Compare;
        state.display.code = Some(code);
        self.gate.notify();
        true
    }

    fn remote_confirm(&self) {
        let mut state = self.gate.lock();
        self.gate.expire(&mut state);
        if let Some(attempt) = state.attempt.as_mut().filter(|attempt| attempt.token == self.token) {
            attempt.remote = true;
        }
    }

    fn fail(&self, msg: &'static str) {
        let mut state = self.gate.lock();
        if state.attempt.as_ref().is_some_and(|attempt| attempt.token == self.token && !attempt.saving) {
            state.fail(msg);
            self.gate.notify();
        }
    }

    /// Store the phone once both sides have confirmed. The gate stays free during the disk work.
    async fn save(&self, shared: Arc<Shared>) -> anyhow::Result<bool> {
        {
            let mut state = self.gate.lock();
            self.gate.expire(&mut state);
            let attempt = state.attempt.as_mut().filter(|a| a.token == self.token && a.local && a.remote && !a.saving);
            let Some(attempt) = attempt else { return Ok(false) };
            attempt.saving = true;
        }
        let gate = self.gate.clone();
        let (phone, name) = (pair::hex(&self.phone), self.name.clone());
        // The task finishes even if this connection ends now, so the window cannot stay stuck in `saving`.
        tokio::task::spawn_blocking(move || {
            let saved = shared.pair(phone, name);
            let mut state = gate.lock();
            if let Err(error) = &saved {
                tracing::warn!("Could not save a paired phone: {error:#}");
                state.fail(FAILED);
            } else {
                state.close();
                state.display.stage = PairStage::Done;
            }
            gate.notify();
            saved.map(|()| true).map_err(|_| wire::error(ErrorCode::Internal))
        })
        .await?
    }

    pub(crate) async fn serve(
        self,
        conn: &mut (impl AsyncRead + AsyncWrite + Unpin),
        pc: [u8; 32],
        shared: Arc<Shared>,
    ) -> anyhow::Result<()> {
        let mut signal = self.gate.signal.subscribe();
        let mut reader = wire::Reader::default();
        let mut step = Step::Commit;
        let mut local_sent = false;

        loop {
            let progress = {
                let mut state = self.gate.lock();
                self.gate.expire(&mut state);
                state.attempt.as_ref().filter(|a| a.token == self.token).map(|a| (a.deadline, a.local, a.remote))
            };
            let Some((deadline, local, remote)) = progress else { break };
            if local && !local_sent {
                wire::json(conn, &PairMsg::PairConfirm).await?;
                local_sent = true;
                continue;
            }
            if local && remote {
                if self.save(shared.clone()).await? {
                    return wire::json(conn, &PairMsg::PairDone).await;
                }
                break;
            }
            let frame = tokio::select! {
                biased;
                _ = signal.changed() => continue,
                _ = sleep(deadline.saturating_duration_since(self.gate.clock.now())) => continue,
                frame = reader.read(conn) => frame?,
            };
            match (step, frame.parse::<PairMsg>().map_err(wire::frame_error)?) {
                (next, PairMsg::Unknown) => step = next,
                (_, PairMsg::PairCancel) => {
                    self.fail("Pairing was cancelled on the phone.");
                    return Ok(());
                }
                (Step::Commit, PairMsg::PairCommit { commit }) => {
                    let commit = decode(&commit)?;
                    let mut nonce = [0; 32];
                    SystemRandom::new().fill(&mut nonce).map_err(|_| wire::error(ErrorCode::Internal))?;
                    wire::json(conn, &PairMsg::PairNonce { nonce: STANDARD.encode(nonce) }).await?;
                    step = Step::Reveal { commit, nonce };
                }
                (Step::Reveal { commit, nonce }, PairMsg::PairReveal { nonce: reveal }) => {
                    let phone_nonce = decode(&reveal)?;
                    if !bool::from(pair::commit(&phone_nonce).ct_eq(&commit)) {
                        self.fail(FAILED);
                        break;
                    }
                    if !self.compare(pair::code(&self.phone, &pc, &phone_nonce, &nonce)) {
                        break;
                    }
                    step = Step::Confirm;
                }
                (Step::Confirm, PairMsg::PairConfirm) => {
                    self.remote_confirm();
                    step = Step::Confirm;
                }
                _ => return Err(wire::bad_request()),
            }
        }
        wire::json(conn, &PairMsg::PairCancel).await
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.fail(FAILED);
    }
}

enum Step {
    Commit,
    Reveal { commit: [u8; 32], nonce: [u8; 32] },
    Confirm,
}

fn decode(value: &str) -> anyhow::Result<[u8; 32]> {
    if value.len() != 44 {
        return Err(wire::bad_request());
    }
    STANDARD.decode(value).map_err(|_| wire::bad_request())?.try_into().map_err(|_| wire::bad_request())
}
