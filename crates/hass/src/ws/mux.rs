//! Command multiplexing over one authenticated connection: a task owns the
//! socket, numbered commands go in, answers and events come back to whoever
//! asked. Every bound the plan names is here and has a test that hits it: 64
//! commands in flight, 16 subscriptions, an answer within `command_timeout`, a
//! ping when quiet and a dead connection when its pong is late, a message over
//! the cap ends the connection.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use super::conn::{self, Frame};
use crate::error::HassError;
use crate::settings::{MAX_PENDING, MAX_SUBSCRIPTIONS};
use oxrtc_net::ws::{WebSocket, WsMessage};

/// What a command came back with: the id it ran under and Home Assistant's `result`.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// The id of the command (a subscription's id, for a subscribing one).
    pub id: u64,
    /// The `result` of the answer.
    pub result: Value,
}

/// The bounds of one connection's multiplexer.
#[derive(Debug, Clone, Copy)]
pub struct MuxLimits {
    /// An answer is due within this.
    pub command_timeout: Duration,
    /// A quiet connection pings after this.
    pub ping_every: Duration,
    /// A ping is dead after this without its pong.
    pub pong_within: Duration,
}

type Reply = oneshot::Sender<Result<Answer, HassError>>;

enum Cmd {
    Call { kind: String, fields: Value, reply: Reply, events: Option<mpsc::Sender<Value>> },
    Unsubscribe { id: u64 },
    Close,
}

struct Pending {
    reply: Option<Reply>,
    events: Option<mpsc::Sender<Value>>,
    deadline: Instant,
}

/// A handle on a connection; cheap to clone, every clone shares the one socket.
#[derive(Debug, Clone)]
pub struct Client {
    tx: mpsc::Sender<Cmd>,
    dead: watch::Receiver<Option<HassError>>,
    limits: MuxLimits,
    version: Option<Arc<str>>,
}

/// A subscription: events arrive on `events`; end it with [`Client::unsubscribe`].
#[derive(Debug)]
pub struct Subscription {
    /// The id the subscription runs under.
    pub id: u64,
    /// Its events, as Home Assistant sent them.
    pub events: mpsc::Receiver<Value>,
}

/// The events one subscription may queue before the oldest news is dropped.
const EVENT_QUEUE: usize = 64;
/// The commands waiting to reach the task.
const COMMAND_QUEUE: usize = MAX_PENDING;

impl Client {
    /// Starts the task over an authenticated socket.
    pub(crate) fn start(ws: WebSocket, limits: MuxLimits, version: Option<String>) -> Self {
        let (tx, rx) = mpsc::channel(COMMAND_QUEUE);
        let (dead_tx, dead) = watch::channel(None);
        tokio::spawn(async move {
            let reason = run(ws, rx, limits).await;
            let _ = dead_tx.send(Some(reason));
        });
        Self { tx, dead, limits, version: version.map(Arc::from) }
    }

    /// Home Assistant's version, as `auth_ok` said it.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// Whether the connection still runs.
    pub fn is_alive(&self) -> bool {
        self.dead.borrow().is_none() && !self.tx.is_closed()
    }

    /// Why the connection ended, once it has.
    pub fn reason(&self) -> Option<HassError> {
        self.dead.borrow().clone()
    }

    fn gone(&self) -> HassError {
        self.reason().map_or_else(|| HassError::Closed("closed".to_owned()), |e| ended(&e))
    }

    /// Runs a command and waits for its answer, within the command timeout.
    pub async fn call(&self, kind: &str, fields: Value) -> Result<Answer, HassError> {
        self.send(kind, fields, None).await
    }

    /// Starts a subscription: `kind` is the subscribing command.
    pub async fn subscribe(&self, kind: &str, fields: Value) -> Result<Subscription, HassError> {
        let (events_tx, events) = mpsc::channel(EVENT_QUEUE);
        let answer = self.send(kind, fields, Some(events_tx)).await?;
        Ok(Subscription { id: answer.id, events })
    }

    /// Ends a subscription at Home Assistant (`unsubscribe_events`); never waits.
    pub fn unsubscribe(&self, subscription: Subscription) {
        self.unsubscribe_id(subscription.id);
    }

    /// The same by the subscription's id, for a guard that outlives its events.
    pub fn unsubscribe_id(&self, id: u64) {
        let _ = self.tx.try_send(Cmd::Unsubscribe { id });
    }

    /// Closes the connection in order.
    pub fn close(&self) {
        let _ = self.tx.try_send(Cmd::Close);
    }

    async fn send(&self, kind: &str, fields: Value, events: Option<mpsc::Sender<Value>>) -> Result<Answer, HassError> {
        if !self.is_alive() {
            return Err(self.gone());
        }
        let (reply, answer) = oneshot::channel();
        let cmd = Cmd::Call { kind: kind.to_owned(), fields, reply, events };
        self.tx.try_send(cmd).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => HassError::Limit("too many commands waiting".to_owned()),
            mpsc::error::TrySendError::Closed(_) => self.gone(),
        })?;
        let patience = self.limits.command_timeout + Duration::from_secs(1);
        match tokio::time::timeout(patience, answer).await {
            Err(_) => Err(HassError::Timeout(millis(self.limits.command_timeout))),
            Ok(Err(_)) => Err(self.gone()),
            Ok(Ok(result)) => result,
        }
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

struct Task {
    ws: WebSocket,
    limits: MuxLimits,
    next_id: u64,
    pending: HashMap<u64, Pending>,
    subs: HashMap<u64, mpsc::Sender<Value>>,
    /// The ping in flight: its id and when it left.
    ping: Option<(u64, Instant)>,
    last_heard: Instant,
}

async fn run(ws: WebSocket, mut rx: mpsc::Receiver<Cmd>, limits: MuxLimits) -> HassError {
    let mut task = Task {
        ws,
        limits,
        next_id: 1,
        pending: HashMap::new(),
        subs: HashMap::new(),
        ping: None,
        last_heard: Instant::now(),
    };
    let reason = task.serve(&mut rx).await;
    task.ws.close(Duration::from_secs(2)).await;
    for (_, pending) in task.pending.drain() {
        if let Some(reply) = pending.reply {
            let _ = reply.send(Err(ended(&reason)));
        }
    }
    reason
}

/// What a command that was waiting, or came too late, is told: the connection
/// ended. Home Assistant stopping stays `Busy` (the caller asks again on its
/// backoff, not at once); any other reason is `Closed` with its text.
fn ended(reason: &HassError) -> HassError {
    match reason {
        HassError::Busy(_) => reason.clone(),
        other => HassError::Closed(other.to_string()),
    }
}

impl Task {
    async fn serve(&mut self, rx: &mut mpsc::Receiver<Cmd>) -> HassError {
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let step = tokio::select! {
                cmd = rx.recv() => match cmd {
                    None | Some(Cmd::Close) => return HassError::Closed("closed by this server".to_owned()),
                    Some(Cmd::Call { kind, fields, reply, events }) => self.call(kind, fields, reply, events).await,
                    Some(Cmd::Unsubscribe { id }) => self.unsubscribe(id).await,
                },
                heard = self.ws.recv() => match heard {
                    Ok(Some(WsMessage::Text(text))) => self.heard(&text).await,
                    Ok(Some(WsMessage::Binary(_))) => Err(HassError::Protocol("a binary message".to_owned())),
                    Ok(None) => Err(super::closed(&self.ws, "Home Assistant closed the connection")),
                    Err(e) => Err(e.into()),
                },
                _ = tick.tick() => self.tick().await,
            };
            if let Err(reason) = step {
                return reason;
            }
        }
    }

    async fn write(&mut self, text: String) -> Result<(), HassError> {
        match tokio::time::timeout(self.limits.command_timeout, self.ws.send_text(text)).await {
            Err(_) => Err(HassError::Closed("a write to Home Assistant stalled".to_owned())),
            Ok(Err(e)) => Err(e.into()),
            Ok(Ok(())) => Ok(()),
        }
    }

    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    async fn call(
        &mut self,
        kind: String,
        fields: Value,
        reply: Reply,
        events: Option<mpsc::Sender<Value>>,
    ) -> Result<(), HassError> {
        let subscribing = self.pending.values().filter(|p| p.events.is_some()).count();
        if self.pending.len() >= MAX_PENDING {
            let _ = reply.send(Err(HassError::Limit(format!("{MAX_PENDING} commands are already in flight"))));
            return Ok(());
        }
        if events.is_some() && self.subs.len() + subscribing >= MAX_SUBSCRIPTIONS {
            let _ = reply.send(Err(HassError::Limit(format!("{MAX_SUBSCRIPTIONS} subscriptions are already open"))));
            return Ok(());
        }
        let id = self.id();
        let deadline = Instant::now() + self.limits.command_timeout;
        self.pending.insert(id, Pending { reply: Some(reply), events, deadline });
        self.write(conn::command(id, &kind, fields)).await
    }

    async fn unsubscribe(&mut self, subscription: u64) -> Result<(), HassError> {
        if self.subs.remove(&subscription).is_none() || self.pending.len() >= MAX_PENDING {
            return Ok(());
        }
        let id = self.id();
        let deadline = Instant::now() + self.limits.command_timeout;
        self.pending.insert(id, Pending { reply: None, events: None, deadline });
        self.write(conn::command(id, "unsubscribe_events", serde_json::json!({ "subscription": subscription }))).await
    }

    async fn heard(&mut self, text: &str) -> Result<(), HassError> {
        self.last_heard = Instant::now();
        for frame in conn::parse_frames(text)? {
            match frame {
                Frame::Result { id, outcome } => self.answered(id, outcome),
                Frame::Event { id, event } => {
                    let gone = self.subs.get(&id).is_some_and(|sub| match sub.try_send(event) {
                        Err(mpsc::error::TrySendError::Closed(_)) => true,
                        // A reader that does not keep up loses the news, never blocks the connection.
                        _ => false,
                    });
                    if gone {
                        self.unsubscribe(id).await?;
                    }
                }
                Frame::Pong { id } => {
                    if self.ping.is_some_and(|(sent, _)| sent == id) {
                        self.ping = None;
                    } else {
                        // A caller's own `ping` command (`HassApi::ping`): its pong is its answer.
                        self.answered(id, Ok(Value::Null));
                    }
                }
                Frame::Ping { id } => self.write(conn::pong(id)).await?,
                Frame::AuthRequired | Frame::AuthOk { .. } | Frame::AuthInvalid { .. } => {
                    return Err(HassError::Protocol("an authentication message after the login".to_owned()));
                }
            }
        }
        Ok(())
    }

    fn answered(&mut self, id: u64, outcome: Result<Value, conn::CommandError>) {
        let Some(pending) = self.pending.remove(&id) else { return };
        if let (Ok(_), Some(events)) = (&outcome, pending.events) {
            self.subs.insert(id, events);
        }
        if let Some(reply) = pending.reply {
            let _ = reply.send(outcome.map(|result| Answer { id, result }).map_err(HassError::from));
        }
    }

    async fn tick(&mut self) -> Result<(), HassError> {
        let now = Instant::now();
        let late: Vec<u64> = self.pending.iter().filter(|(_, p)| p.deadline <= now).map(|(id, _)| *id).collect();
        for id in late {
            if let Some(Pending { reply: Some(reply), .. }) = self.pending.remove(&id) {
                let _ = reply.send(Err(HassError::Timeout(millis(self.limits.command_timeout))));
            }
        }
        // A caller that gave up (its future dropped) frees its slot.
        self.pending.retain(|_, p| p.reply.as_ref().is_none_or(|r| !r.is_closed()) || p.events.is_some());
        match self.ping {
            Some((_, sent)) if now.duration_since(sent) > self.limits.pong_within => {
                Err(HassError::Closed(format!("no pong within {} ms", millis(self.limits.pong_within))))
            }
            Some(_) => Ok(()),
            None if now.duration_since(self.last_heard) >= self.limits.ping_every => {
                let id = self.id();
                self.ping = Some((id, now));
                self.write(conn::command(id, "ping", Value::Null)).await
            }
            None => Ok(()),
        }
    }
}

#[cfg(test)]
#[path = "mux_tests.rs"]
mod tests;
