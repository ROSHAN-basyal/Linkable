//! One phone's control connection (PROTOCOL.md 3).
//!
//! Reading and writing run side by side. Answers go through a short queue: when the phone does not read them, the
//! PC stops reading its requests, so one phone can neither fill the memory nor hold up anybody else.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use lk_proto::{
    Frame,
    frame::aio,
    ipc::Perm,
    msg::{Control, ErrorCode, Perms, TermInfo},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, split},
    sync::{mpsc, oneshot, watch},
    time::{Instant, MissedTickBehavior, interval, sleep, timeout},
};

use crate::{
    registry::{Close, Outgoing, Session},
    shared::Shared,
    wire,
};

const STATE_INTERVAL: Duration = Duration::from_millis(100);
const PING_AFTER: Duration = Duration::from_secs(90);
const IDLE_TIMEOUT: Duration = Duration::from_secs(150);
const MAX_ANSWERS: usize = 16;
const MAX_REPLIES: usize = 16;
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// Notification replies that wait for the phone's result, by request number.
type Results = Mutex<HashMap<u64, (Instant, oneshot::Sender<bool>)>>;

pub(crate) async fn serve(
    socket: &mut (impl AsyncRead + AsyncWrite + Unpin),
    shared: &Arc<Shared>,
    mut session: Session,
) -> anyhow::Result<()> {
    let (mut rd, mut wr) = split(socket);
    let (tx, rx) = mpsc::channel(MAX_ANSWERS);
    let mut outgoing = session.outgoing.take().ok_or_else(|| wire::error(ErrorCode::Internal))?;
    let results = Results::default();
    let mut close = session.close.clone();
    let read = read_loop(&mut rd, &session, shared, tx, &results);
    let write = write_loop(&mut wr, &session, shared, rx, &mut outgoing, &results);
    tokio::pin!(read, write);
    let result = tokio::select! {
        biased;
        reason = closed(&mut close) => {
            if reason == Close::Unpair {
                // Only the writer may touch this direction: it finishes its current frame, then says goodbye.
                let _ = timeout(Duration::from_secs(1), &mut write).await;
            }
            Ok(())
        }
        result = &mut read => result,
        result = &mut write => result,
    };
    shared.agents.disconnected(session.token());
    result
}

/// Resolves when this connection has to end.
pub(crate) async fn closed(close: &mut watch::Receiver<Option<Close>>) -> Close {
    loop {
        if let Some(reason) = *close.borrow_and_update() {
            return reason;
        }
        if close.changed().await.is_err() {
            return Close::Revoked;
        }
    }
}

async fn read_frame(rd: &mut (impl AsyncRead + Unpin), answers: &mpsc::Sender<Control>) -> anyhow::Result<Frame> {
    // The same read keeps its partial frame and its original deadline when we send a ping.
    let frame = timeout(IDLE_TIMEOUT, aio::read(rd));
    tokio::pin!(frame);
    let ping = async {
        sleep(PING_AFTER).await;
        answers.send(Control::Ping { n: 1 }).await
    };
    let result = tokio::select! {
        biased;
        result = &mut frame => result,
        sent = ping => {
            sent?;
            frame.await
        }
    };
    result?.map_err(wire::frame_error)
}

async fn read_loop(
    rd: &mut (impl AsyncRead + Unpin),
    session: &Session,
    shared: &Arc<Shared>,
    answers: mpsc::Sender<Control>,
    results: &Results,
) -> anyhow::Result<()> {
    loop {
        let frame = read_frame(rd, &answers).await?;
        let message = frame.parse::<Control>().map_err(wire::frame_error)?;
        // Each arm checks the permission it needs. A message that crossed with a permission being switched off is
        // dropped without an answer; the phone learns about it from `perms`.
        let answer = match message {
            Control::Ping { n } => Some(Control::Pong { n }),
            Control::Pong { .. } | Control::Unknown => None,
            Control::Bye | Control::Error { .. } => return Ok(()),
            Control::Unpair => return shared.unpair(session.phone.clone(), Some(session.token())).await,
            Control::NotifPost(post) => {
                let seq = post.seq;
                session
                    .with_permission(Perm::Notifications, || shared.notifications.post(&session.phone, post))?
                    .transpose()?
                    .map(|()| Control::NotifAck { seq })
            }
            Control::NotifRemove { key } => {
                session.with_permission(Perm::Notifications, || shared.notifications.remove(&session.phone, &key))?;
                None
            }
            Control::NotifReplyResult { req, ok, .. } => {
                if let Some((_, tx)) = results.lock().unwrap_or_else(PoisonError::into_inner).remove(&req) {
                    let _ = tx.send(ok);
                }
                None
            }
            Control::TermAlertAck { id } => {
                session.with_permission(Perm::Terminals, || shared.terms.ack(&session.phone, &id))?;
                None
            }
            Control::AgentReady => {
                session.agent_ready();
                None
            }
            Control::AgentAnswer { id, choice, text } => session
                .with_permission(Perm::Terminals, || shared.agents.answer(session.token(), &id, choice, text))?
                .filter(|accepted| *accepted)
                .map(|_| Control::AgentQuestionClear { id }),
            Control::TermEnd { term } => {
                // The terminal may be gone already, which is what the phone wants.
                if let Ok(grant) = session.grant(Perm::Terminals) {
                    shared.terms.request_end(term, grant);
                }
                None
            }
            Control::FileCancel { id } => {
                session.with_permission(Perm::Files, || shared.files.cancel(&id, Some(&session.phone)))?.transpose()?;
                None
            }
            // Only the PC sends the rest.
            _ => return Err(wire::bad_request()),
        };
        if let Some(answer) = answer {
            answers.send(answer).await?;
        }
    }
}

/// What this connection has told the phone, to send only what changed.
struct Sent {
    perms: Perms,
    terms: Vec<TermInfo>,
    offers: HashSet<String>,
    alerts: HashMap<String, String>,
}

async fn write_loop(
    wr: &mut (impl AsyncWrite + Unpin),
    session: &Session,
    shared: &Shared,
    mut answers: mpsc::Receiver<Control>,
    outgoing: &mut mpsc::Receiver<Outgoing>,
    results: &Results,
) -> anyhow::Result<()> {
    let mut close = session.close.clone();
    let mut revision = shared.changed.subscribe();
    let mut sent = first(wr, session, shared).await?;
    let mut ticker = interval(STATE_INTERVAL);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut dirty = true;
    loop {
        let reason = *close.borrow_and_update();
        match reason {
            Some(Close::Unpair) => return wire::json(wr, &Control::Unpair).await,
            Some(_) => return Ok(()),
            None => {}
        }
        tokio::select! {
            _ = close.changed() => {}
            changed = revision.changed(), if !dirty => dirty = changed.is_ok(),
            _ = ticker.tick(), if dirty => {
                dirty = false;
                revision.borrow_and_update();
                update(wr, session, shared, &mut sent).await?;
            }
            Some(answer) = answers.recv() => wire::json(wr, &answer).await?,
            Some(mut queued) = outgoing.recv() => {
                let result = queued.result.take();
                let Some(message) = queued.claim() else { continue };
                let perm = match message {
                    Control::FileCancel { .. } => Perm::Files,
                    Control::AgentNotice { .. } | Control::AgentQuestion { .. } | Control::AgentQuestionClear { .. } => {
                        Perm::Terminals
                    }
                    _ => Perm::Notifications,
                };
                let allowed = matches!(message, Control::AgentQuestionClear { .. }) || session.require(perm).is_ok();
                if let (Control::NotifReply { req, .. }, Some(tx)) = (message, result) {
                    let mut waiting = results.lock().unwrap_or_else(PoisonError::into_inner);
                    waiting.retain(|_, (deadline, tx)| *deadline > Instant::now() && !tx.is_closed());
                    if !allowed || waiting.len() >= MAX_REPLIES {
                        let _ = tx.send(false);
                        continue;
                    }
                    waiting.insert(*req, (Instant::now() + REPLY_TIMEOUT, tx));
                }
                if allowed {
                    wire::json(wr, message).await?;
                }
            }
        }
    }
}

/// The messages every connection starts with (3.2).
async fn first(wr: &mut (impl AsyncWrite + Unpin), session: &Session, shared: &Shared) -> anyhow::Result<Sent> {
    let perms = session.permissions()?;
    wire::json(wr, &Control::Perms(perms)).await?;
    let hashes = if perms.notifications { shared.notifications.icons() } else { vec![] };
    wire::json(wr, &Control::IconsHave { hashes }).await?;
    let terms = if session.permissions()?.terminals { shared.terms.snapshot() } else { vec![] };
    wire::json(wr, &Control::Terms { list: terms.clone() }).await?;
    Ok(Sent { perms, terms, offers: HashSet::new(), alerts: HashMap::new() })
}

async fn update(
    wr: &mut (impl AsyncWrite + Unpin),
    session: &Session,
    shared: &Shared,
    sent: &mut Sent,
) -> anyhow::Result<()> {
    let perms = session.permissions()?;
    if sent.perms != perms {
        sent.perms = perms;
        wire::json(wr, &Control::Perms(perms)).await?;
    }
    // Permissions are read again before each part, because every write can take a while.
    let terms = if session.permissions()?.terminals { shared.terms.snapshot() } else { vec![] };
    if terms != sent.terms {
        wire::json(wr, &Control::Terms { list: terms.clone() }).await?;
        sent.terms = terms;
    }
    if session.permissions()?.terminals {
        for message in shared.terms.alert_messages(&session.phone, &mut sent.alerts) {
            session.require(Perm::Terminals)?;
            wire::json(wr, &message).await?;
        }
    }
    if session.permissions()?.files {
        let mut current = HashSet::new();
        for offer in shared.files.offers(&session.phone) {
            let Control::FileOffer { id, .. } = &offer else { continue };
            if !sent.offers.contains(id) {
                session.require(Perm::Files)?;
                wire::json(wr, &offer).await?;
            }
            current.insert(id.clone());
        }
        sent.offers = current;
    } else {
        // They are offered again when the permission comes back.
        sent.offers.clear();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, duplex};

    #[tokio::test(start_paused = true)]
    async fn a_quiet_connection_pings_then_keeps_its_read_deadline() -> anyhow::Result<()> {
        let (mut pc, mut phone) = duplex(128);
        let (answers, mut outgoing) = mpsc::channel(1);
        let start = Instant::now();
        let reader = async {
            let frame = read_frame(&mut pc, &answers).await?;
            assert!(matches!(frame.parse()?, Control::Pong { n: 1 }));
            let next = Instant::now();
            assert!(read_frame(&mut pc, &answers).await?.parse::<Control>().is_ok());
            assert_eq!(Instant::now() - next, Duration::from_secs(120));
            let next = Instant::now();
            assert!(read_frame(&mut pc, &answers).await.is_err());
            assert_eq!(Instant::now() - next, IDLE_TIMEOUT);
            Ok::<_, anyhow::Error>(())
        };
        let peer = async {
            sleep(Duration::from_secs(89)).await;
            assert!(outgoing.try_recv().is_err());
            assert!(matches!(outgoing.recv().await, Some(Control::Ping { n: 1 })));
            assert_eq!(Instant::now() - start, PING_AFTER);
            wire::json(&mut phone, &Control::Pong { n: 1 }).await?;

            // Split a frame over the idle ping. The read must resume where it was.
            let pong = Frame::json(&Control::Pong { n: 1 })?.encode()?;
            phone.write_all(&pong[..2]).await?;
            assert!(matches!(outgoing.recv().await, Some(Control::Ping { n: 1 })));
            sleep(Duration::from_secs(30)).await;
            phone.write_all(&pong[2..]).await?;
            assert!(matches!(outgoing.recv().await, Some(Control::Ping { n: 1 })));
            Ok::<_, anyhow::Error>(())
        };
        tokio::try_join!(reader, peer)?;
        Ok(())
    }
}
