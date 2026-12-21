// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Remote control of open GUIs by the AI.
//!
//! Every browser tab with ElagER keeps a WebSocket (`/api/ui/ws`, wss:// under
//! TLS) to the instance and reports where it is (page, open record). AI tools
//! (`ui_*` in `mcp`) send it commands – go to a page, open a record, search,
//! show a message – and wait for the tab's answer. Nothing here writes to the
//! database: what the AI changes still goes through the checked domain functions.
//!
//! Cameras: a tab can share the cameras of the workstation it runs on (the user
//! switches them on there). `snapshot` asks the tab for one picture per camera;
//! the tab posts the pictures (JPEG, or PNG when asked) to `/api/ui/frame` (too large for a WebSocket message)
//! and then answers the command. Only pictures for a pending `snapshot` command
//! of that very tab are accepted.
//!
//! Requests: a tab can ask the AI for something (camera popup: "what is this?").
//! The AI polls `take_asks` (MCP `ui_requests`), takes the requests of its own
//! user and answers through the usual commands; `/mcp/events` tells it at once
//! that a request is waiting (see [`UiHub::subscribe`]).
//!
//! Live view: `GET /api/camera/stream` watches the cameras of a tab as MJPEG. The
//! first viewer of a stream (tab, all cameras combined or one camera; without a camera
//! the one the user picked as the main picture, `camera_selected`) tells the tab
//! `{"type":"stream","camera":"all"|i,"on":true,"fps","max_width"}`, renewed every
//! few seconds as a lease (the tab stops by itself without one); the last viewer
//! gone sends `"on": false`. The tab sends JPEG frames as binary WebSocket messages
//! with a one-byte stream marker (see [`StreamCam::marker`]); each stream keeps only
//! the latest frame in a `watch` channel that all its viewers read.
//!
//! Live refresh: every tab also hears what was committed to stock, boxes,
//! parts, variants, orders, projects and incoming documents
//! (`{"type":"changed","changes":[{kind,table,id}]}`, see `db::changes`) and
//! reloads what it shows of it. A tab with the remote control switched off
//! connects as `"passive"`: it only gets these events.

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket};
use serde_json::{json, Value as J};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

/// MIME type of a camera picture by its first bytes: JPEG, PNG, or None.
pub fn frame_mime(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if b.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else {
        None
    }
}

/// How long a command waits for the tab's answer.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest wait for a snapshot: several cameras, uploads over WLAN.
pub const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a connecting tab has to say hello (and show its token).
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest accepted message from a tab.
pub const MAX_MESSAGE: usize = 64 * 1024;
/// Largest camera picture accepted (JPEG or PNG): the Claude API takes at most 5 MB of
/// base64 per image, that is 3.75 MB raw.
pub const FRAME_MAX: usize = 5 * 1024 * 1024 / 4 * 3;
/// Pictures per snapshot (one per camera).
pub const FRAMES_MAX: usize = 4;
/// Requests waiting for the AI, in all.
const ASKS_MAX: usize = 32;
/// Requests waiting per tab.
const ASKS_PER_TAB: usize = 3;
/// Requests waiting per user.
const ASKS_PER_USER: usize = 8;
/// A request nobody took is dropped after this.
const ASK_TTL: Duration = Duration::from_secs(15 * 60);
/// Camera chat entries kept per user (questions and answers).
const CHAT_PER_USER: usize = 100;
/// Camera chat entries older than this are dropped.
const CHAT_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// Camera chat entries kept in all (many user names: the oldest go first).
const CHAT_MAX: usize = 2000;
/// Requests remembered (request id → user, tab) for answers whose question left the chat.
const REQUESTS_KEPT: usize = 512;
/// Longest answer of the AI kept in the camera chat (characters).
const CHAT_ANSWER_MAX: usize = 2000;
/// Tabs connected at once.
const MAX_TABS: usize = 64;
/// Messages queued for one tab; a tab that does not read gets no more commands.
const QUEUE: usize = 32;
/// Events kept for a slow AI client before it misses some (it is told: `lagged`).
const EVENTS_QUEUE: usize = 64;
/// Server ping interval; keeps proxies from cutting the line and finds dead tabs.
const PING_EVERY: Duration = Duration::from_secs(25);
/// A tab that sends nothing (not even a pong) this long is gone.
const IDLE_LIMIT: Duration = Duration::from_secs(60);
/// Longest wait for one send to a tab.
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// Largest live frame (JPEG) a tab may send.
pub const STREAM_FRAME_MAX: usize = 1024 * 1024;
/// Largest WebSocket message from a tab: a live frame with its marker byte.
pub const WS_MESSAGE_MAX: usize = STREAM_FRAME_MAX + 1;
/// Frames faster than this are dropped (about 15 per second at most).
const STREAM_MIN_GAP: Duration = Duration::from_millis(60);
/// Frames per second the tab is asked for.
pub const STREAM_FPS: u32 = 30;
/// Width of a live picture: one camera, all cameras combined (split screen).
pub const STREAM_WIDTH_ONE: u32 = 800;
pub const STREAM_WIDTH_ALL: u32 = 1280;
/// How often a streaming tab hears its lease again (it stops after ~10 s without).
pub const STREAM_LEASE_EVERY: Duration = Duration::from_secs(3);
/// A live frame older than this is not served in place of a snapshot ([`UiHub::live_frames`]).
pub const LIVE_FRAME_MAX_AGE: Duration = Duration::from_secs(3);

/// Which picture of a tab a live stream shows: all cameras combined, or one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StreamCam {
    All,
    One(u8),
}

impl StreamCam {
    /// From the query parameter: missing or `all`, or a camera index.
    pub fn parse(v: Option<&str>) -> Option<StreamCam> {
        match v.map(str::trim) {
            None | Some("") | Some("all") => Some(StreamCam::All),
            Some(n) => n.parse::<u8>().ok().filter(|i| (*i as usize) < FRAMES_MAX).map(StreamCam::One),
        }
    }
    /// First byte of a frame message: 0xFF all cameras, else the camera index
    /// (the tab sets it, see remote.svelte.js; used here by the tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn marker(self) -> u8 {
        match self {
            StreamCam::All => 0xFF,
            StreamCam::One(i) => i,
        }
    }
    fn from_marker(b: u8) -> Option<StreamCam> {
        match b {
            0xFF => Some(StreamCam::All),
            i if (i as usize) < FRAMES_MAX => Some(StreamCam::One(i)),
            _ => None,
        }
    }
    fn json(self) -> J {
        match self {
            StreamCam::All => json!("all"),
            StreamCam::One(i) => json!(i),
        }
    }
    fn width(self) -> u32 {
        match self {
            StreamCam::All => STREAM_WIDTH_ALL,
            StreamCam::One(_) => STREAM_WIDTH_ONE,
        }
    }
}

/// The latest frame of a running live stream (see [`UiHub::live_frames`]).
#[derive(Debug, Clone)]
pub struct LiveFrame {
    pub cam: StreamCam,
    /// Name of what the frame shows: the camera, or all cameras joined with " | ".
    pub name: String,
    pub jpeg: Bytes,
}

/// One live stream of a tab.
struct Stream {
    /// Distinguishes a stream from a later one under the same key.
    id: u64,
    viewers: usize,
    /// The latest frame; viewers wait on it. Dropped: the stream is over.
    tx: watch::Sender<Option<Bytes>>,
    /// When the last frame was taken (frames faster than [`STREAM_MIN_GAP`] are dropped).
    last: Option<Instant>,
}

fn stream_msg(cam: StreamCam, on: bool) -> String {
    if on {
        json!({"type": "stream", "camera": cam.json(), "on": true, "fps": STREAM_FPS, "max_width": cam.width()}).to_string()
    } else {
        json!({"type": "stream", "camera": cam.json(), "on": false}).to_string()
    }
}

/// A viewer of a live stream; dropping it counts the viewer off (the last one stops the tab).
pub struct StreamViewer {
    hub: std::sync::Arc<UiHub>,
    pub client: u64,
    pub cam: StreamCam,
    /// The camera names the tab reported when the stream was opened.
    pub cameras: Vec<String>,
    pub rx: watch::Receiver<Option<Bytes>>,
    stream: u64,
}

impl Drop for StreamViewer {
    fn drop(&mut self) {
        let mut g = self.hub.lock();
        let key = (self.client, self.cam);
        let last = match g.streams.get_mut(&key) {
            // a newer stream under the same key (the old one ended) is not ours to count down
            Some(s) if s.id == self.stream => {
                s.viewers = s.viewers.saturating_sub(1);
                s.viewers == 0
            }
            _ => false,
        };
        if last {
            g.streams.remove(&key);
            if let Some(c) = g.clients.get(&self.client) {
                let _ = c.tx.try_send(stream_msg(self.cam, false));
            }
        }
    }
}

struct Client {
    user: String,
    since: String,
    /// Last state report: view, id, sub, query, title, visible, focused.
    state: J,
    /// Last report with the tab visible (picks the default target); None: never seen.
    seen: Option<Instant>,
    tx: mpsc::Sender<String>,
}

type Answer = Result<J, String>;

/// A request a tab sent to the AI.
struct Ask {
    id: u64,
    client: u64,
    user: String,
    text: String,
    camera: Option<u64>,
    at: Instant,
    since: String,
}

/// One entry of the camera chat: a question a tab sent to the AI, or an answer of the AI
/// (`ui_notify`). Kept per user in memory, so a reloaded tab or a reopened camera window
/// shows the conversation again.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ChatEntry {
    /// Order of the entries; a question's entry is updated in place (its state).
    pub id: u64,
    /// `question` or `answer`.
    pub kind: &'static str,
    /// The request a question is, or an answer belongs to.
    pub request_id: Option<u64>,
    pub client_id: u64,
    pub text: String,
    /// Local time stamp (RFC 3339).
    pub at: String,
    /// Questions: `waiting`, `taken`, `answered`, `expired`, `lost`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<&'static str>,
    #[serde(skip)]
    user: String,
    #[serde(skip)]
    when: Option<Instant>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    clients: BTreeMap<u64, Client>,
    /// Command id → (client id, waiting caller).
    pending: HashMap<u64, (u64, oneshot::Sender<Answer>)>,
    /// Requests from tabs, oldest first.
    asks: VecDeque<Ask>,
    /// Snapshot command id → (client id, key, pictures posted so far).
    frames: HashMap<u64, (u64, String, Vec<Bytes>)>,
    /// Live streams by (client id, picture).
    streams: HashMap<(u64, StreamCam), Stream>,
    /// Camera chat by user (lower case), oldest first.
    chat: HashMap<String, VecDeque<ChatEntry>>,
    /// Request id → (user, tab) of every request asked lately: an answer finds its owner
    /// also after the chat was emptied or the question pushed out.
    requests: BTreeMap<u64, (String, u64)>,
}

fn now_stamp() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

/// Sends `msg` to every tab of `user`.
fn to_user_tabs(g: &Inner, user: &str, msg: &str) {
    for c in g.clients.values().filter(|c| c.user.eq_ignore_ascii_case(user)) {
        let _ = c.tx.try_send(msg.to_string());
    }
}

/// Drops chat entries older than [`CHAT_TTL`] (and users left without entries).
fn chat_expire(g: &mut Inner) {
    for list in g.chat.values_mut() {
        while list.front().is_some_and(|c| c.when.is_some_and(|t| t.elapsed() >= CHAT_TTL)) {
            list.pop_front();
        }
    }
    g.chat.retain(|_, l| !l.is_empty());
}

/// Adds a chat entry (or replaces the one with its id), drops old ones and tells the
/// user's tabs.
fn chat_put(g: &mut Inner, e: ChatEntry) {
    chat_expire(g);
    let list = g.chat.entry(e.user.to_lowercase()).or_default();
    match list.iter_mut().find(|c| c.id == e.id) {
        Some(c) => *c = e.clone(),
        None => {
            list.push_back(e.clone());
            if list.len() > CHAT_PER_USER {
                list.pop_front();
            }
            // all users together: the oldest entry anywhere goes
            while g.chat.values().map(VecDeque::len).sum::<usize>() > CHAT_MAX {
                let oldest = g.chat.iter().filter_map(|(u, l)| l.front().map(|c| (c.id, u.clone()))).min();
                match oldest {
                    Some((_, u)) => {
                        if let Some(l) = g.chat.get_mut(&u) {
                            l.pop_front();
                        }
                    }
                    None => break,
                }
            }
            g.chat.retain(|_, l| !l.is_empty());
        }
    }
    to_user_tabs(g, &e.user, &json!({"type": "chat", "entry": e}).to_string());
}

/// Sets the state of question `request_id` in its user's chat.
fn chat_state(g: &mut Inner, request_id: u64, state: &'static str) {
    let Some((user, _)) = g.requests.get(&request_id).cloned() else { return };
    let found = g.chat.get(&user.to_lowercase()).and_then(|l| l.iter().find(|c| c.kind == "question" && c.request_id == Some(request_id)).cloned());
    if let Some(mut e) = found {
        // an answered question stays answered
        if e.state != Some("answered") && e.state != Some(state) {
            e.state = Some(state);
            chat_put(g, e);
        }
    }
}

#[derive(Default)]
pub struct UiHub {
    inner: Mutex<Inner>,
    /// Events for AI clients (`/mcp/events`): new requests from a tab, with the user they belong to.
    events: std::sync::OnceLock<broadcast::Sender<J>>,
}

impl UiHub {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// New tab; returns its id and the queue of messages for it (None: too many tabs).
    pub fn register(&self, user: &str, state: J) -> Option<(u64, mpsc::Receiver<String>)> {
        let (tx, rx) = mpsc::channel(QUEUE);
        let mut g = self.lock();
        if g.clients.len() >= MAX_TABS {
            return None;
        }
        g.next += 1;
        let id = g.next;
        let since = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let seen = is_visible(&state).then(Instant::now);
        g.clients.insert(id, Client { user: user.to_string(), since, state, seen, tx });
        Some((id, rx))
    }

    /// Tab gone: its open commands fail at once instead of timing out.
    pub fn unregister(&self, id: u64) {
        let mut g = self.lock();
        g.clients.remove(&id);
        let lost: Vec<u64> = g.asks.iter().filter(|a| a.client == id).map(|a| a.id).collect();
        g.asks.retain(|a| a.client != id);
        for r in lost {
            chat_state(&mut g, r, "lost");
        }
        // its live streams end: their viewers see the closed channel
        g.streams.retain(|(c, _), _| *c != id);
        let gone: Vec<u64> = g.pending.iter().filter(|(_, (c, _))| *c == id).map(|(k, _)| *k).collect();
        for k in gone {
            if let Some((_, tx)) = g.pending.remove(&k) {
                let _ = tx.send(Err("Die Oberfläche wurde geschlossen".into()));
            }
            g.frames.remove(&k);
        }
    }

    /// Whether tab `client` may post a picture for snapshot `cmd` with `key`
    /// (checked before the body is read).
    pub fn frame_expected(&self, client: u64, cmd: u64, key: &str) -> Result<(), &'static str> {
        match self.lock().frames.get(&cmd) {
            Some((c, k, v)) if *c == client && crate::api::constant_eq(k.as_bytes(), key.as_bytes()) => {
                if v.len() >= FRAMES_MAX { Err("zu viele Bilder") } else { Ok(()) }
            }
            _ => Err("kein offener Kamera-Auftrag dieser Oberfläche"),
        }
    }

    /// A picture the tab `client` took for its pending snapshot command `cmd`.
    /// `key` is the one-time key sent with that command.
    pub fn add_frame(&self, client: u64, cmd: u64, key: &str, jpeg: Bytes) -> Result<(), &'static str> {
        if jpeg.len() > FRAME_MAX {
            return Err("Bild zu groß");
        }
        if frame_mime(&jpeg).is_none() {
            return Err("kein JPEG oder PNG");
        }
        let mut g = self.lock();
        match g.frames.get_mut(&cmd) {
            Some((c, k, v)) if *c == client && crate::api::constant_eq(k.as_bytes(), key.as_bytes()) => {
                if v.len() >= FRAMES_MAX {
                    return Err("zu viele Bilder");
                }
                v.push(jpeg);
                Ok(())
            }
            _ => Err("kein offener Kamera-Auftrag dieser Oberfläche"),
        }
    }

    pub fn update(&self, id: u64, state: J) {
        let mut guard = self.lock();
        let g = &mut *guard;
        if let Some(c) = g.clients.get_mut(&id) {
            if is_visible(&state) {
                c.seen = Some(Instant::now());
            }
            let before = c.state.get("cameras").cloned();
            c.state = state;
            // the cameras changed (off, other ones, other order): the tab's live streams end,
            // since a stream is keyed by index; viewers connect again and see the new names
            if c.state.get("cameras") != before.as_ref() {
                let tab = c.tx.clone();
                let gone: Vec<(u64, StreamCam)> = g.streams.keys().filter(|(cl, _)| *cl == id).copied().collect();
                for key in gone {
                    g.streams.remove(&key);
                    let _ = tab.try_send(stream_msg(key.1, false));
                }
            }
        }
    }

    /// Starts watching a live stream of tab `target`, by default the camera tab of
    /// `user` used last, else any tab with a camera on (other stations may watch, too:
    /// the caller is an authenticated ElagER user). The first viewer tells the tab to
    /// start sending; every further viewer reads the same frames (one upload per stream).
    /// `cam` None: the camera the user picked as the main picture (`camera_selected`),
    /// fixed for this stream; no such report: all cameras combined.
    pub fn watch_stream(self: &std::sync::Arc<Self>, target: Option<u64>, user: &str, cam: impl Into<Option<StreamCam>>) -> Result<StreamViewer, StreamError> {
        let cam = cam.into();
        let mut g = self.lock();
        let client = match target {
            Some(t) => {
                g.clients.get(&t).ok_or_else(|| StreamError::NotFound(format!("Oberfläche #{t} ist nicht verbunden")))?;
                t
            }
            None => g
                .clients
                .iter()
                .filter(|(_, c)| has_camera(&c.state))
                .max_by_key(|(_, c)| (c.user.eq_ignore_ascii_case(user), rank(c)))
                .map(|(id, _)| *id)
                .ok_or_else(|| StreamError::NotFound("Keine Oberfläche mit eingeschalteter Kamera – in ElagER über den Kamera-Knopf oben rechts einschalten".into()))?,
        };
        let c = &g.clients[&client];
        let cameras: Vec<String> = c.state.get("cameras").and_then(J::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        let cam = cam.unwrap_or_else(|| selected_of(&c.state).map_or(StreamCam::All, StreamCam::One));
        match cam {
            _ if cameras.is_empty() => return Err(StreamError::NotFound(format!("Oberfläche #{client} hat keine Kamera eingeschaltet"))),
            StreamCam::One(i) if i as usize >= cameras.len() => return Err(StreamError::NotFound(format!("Oberfläche #{client} hat keine Kamera Nr. {i}"))),
            _ => {}
        }
        let tab = c.tx.clone();
        let key = (client, cam);
        let (rx, stream) = match g.streams.get_mut(&key) {
            Some(s) => {
                s.viewers += 1;
                (s.tx.subscribe(), s.id)
            }
            None => {
                g.next += 1;
                let id = g.next;
                let (tx, rx) = watch::channel(None);
                g.streams.insert(key, Stream { id, viewers: 1, tx, last: None });
                // a full queue loses the start; the next lease repeats it
                let _ = tab.try_send(stream_msg(cam, true));
                (rx, id)
            }
        };
        drop(g);
        Ok(StreamViewer { hub: self.clone(), client, cam, cameras, rx, stream })
    }

    /// The latest frames of the running live streams of `user`'s camera tab (`target`, by
    /// default the one used last with a camera on, as for a snapshot): the tab's id, its
    /// camera names and the frames not older than [`LIVE_FRAME_MAX_AGE`], single cameras
    /// first. While a tab streams, these are served instead of asking it for a snapshot,
    /// which would compete with the stream. None: no such tab or no fresh frame; the
    /// caller falls back to a snapshot (and its error messages).
    pub fn live_frames(&self, target: Option<u64>, user: &str, cam: Option<StreamCam>) -> Option<(u64, Vec<String>, Vec<LiveFrame>)> {
        let g = self.lock();
        let client = match target {
            Some(t) => t,
            None => g.clients.iter().filter(|(_, c)| c.user.eq_ignore_ascii_case(user) && has_camera(&c.state)).max_by_key(|(_, c)| rank(c)).map(|(id, _)| *id)?,
        };
        let c = g.clients.get(&client).filter(|c| c.user.eq_ignore_ascii_case(user) && has_camera(&c.state))?;
        let cameras: Vec<String> = c.state.get("cameras").and_then(J::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        let mut frames: Vec<LiveFrame> = g
            .streams
            .iter()
            .filter(|((cl, k), s)| *cl == client && cam.is_none_or(|want| want == *k) && s.last.is_some_and(|t| t.elapsed() <= LIVE_FRAME_MAX_AGE))
            .filter_map(|((_, k), s)| {
                let jpeg = s.tx.borrow().clone()?;
                let name = match k {
                    StreamCam::All => cameras.join(" | "),
                    StreamCam::One(i) => cameras.get(*i as usize).cloned().unwrap_or_default(),
                };
                Some(LiveFrame { cam: *k, name, jpeg })
            })
            .collect();
        frames.sort_by_key(|f| match f.cam {
            StreamCam::One(i) => i as u16,
            StreamCam::All => u16::MAX,
        });
        (!frames.is_empty()).then_some((client, cameras, frames))
    }

    /// The camera `user` picked as the main picture in the camera window of the tab a
    /// snapshot would use (`target`, by default the most recently used own tab with a
    /// camera on): that tab's id and the index in its `cameras`. The caller keeps to this
    /// tab, so the index is not applied to another one used meanwhile. None: no such tab,
    /// or it did not report a selection (an older tab) or one that is not among its cameras.
    pub fn selected_camera(&self, target: Option<u64>, user: &str) -> Option<(u64, u8)> {
        let g = self.lock();
        let client = pick(&g, target, Some(user), true).ok()?;
        g.clients.get(&client).and_then(|c| selected_of(&c.state)).map(|i| (client, i))
    }

    /// Whether `user`'s camera tab (`target`, by default the one a snapshot would use) has
    /// pictures frozen for the AI (it reports `held`); those come before the live view.
    pub fn holds_pictures(&self, target: Option<u64>, user: &str) -> bool {
        let g = self.lock();
        let Ok(client) = pick(&g, target, Some(user), true) else { return false };
        g.clients.get(&client).is_some_and(|c| c.state.get("held").and_then(J::as_bool) == Some(true))
    }

    /// The camera chat of `user`, oldest first.
    pub fn chat_history(&self, user: &str) -> Vec<J> {
        let mut g = self.lock();
        chat_expire(&mut g);
        g.chat.get(&user.to_lowercase()).map(|l| l.iter().map(|c| serde_json::to_value(c).unwrap_or(J::Null)).collect()).unwrap_or_default()
    }

    /// Empties the camera chat of `user` (button in the camera window); its tabs hear it.
    pub fn chat_clear(&self, user: &str) {
        let mut g = self.lock();
        g.chat.remove(&user.to_lowercase());
        to_user_tabs(&g, user, &json!({"type": "chat_history", "entries": []}).to_string());
    }

    /// An answer of the AI (`ui_notify`): kept in the camera chat of the tab's user and sent
    /// to all their tabs, then shown as a message on the tab. With `request_id` it belongs to
    /// that question (of `user`, if given) and goes to its tab, or, when that tab is gone
    /// (reloaded), to another tab of the same user; without one to `target`, else the tab of
    /// `user` used last. A tab that cannot show it does not lose it: the answer stays in the
    /// chat (`stored`), the tab gets it when it connects again.
    pub async fn notify(&self, target: Option<u64>, user: Option<&str>, text: &str, request_id: Option<u64>) -> anyhow::Result<J> {
        let text: String = text.chars().filter(|c| *c == '\n' || !c.is_control()).take(CHAT_ANSWER_MAX).collect();
        let client = {
            let mut g = self.lock();
            let (client, owner) = match request_id {
                Some(r) => {
                    // the owner is remembered apart from the chat: emptied or full, the answer still lands
                    let (owner, asked_on) = g
                        .requests
                        .get(&r)
                        .filter(|(u, _)| user.is_none_or(|w| u.eq_ignore_ascii_case(w)))
                        .cloned()
                        .ok_or_else(|| anyhow::anyhow!("Anfrage #{r} unbekannt – request_id aus ui_requests nehmen"))?;
                    // a tab of someone else is no place for the answer
                    let own_tab = |c: &u64| g.clients.get(c).is_some_and(|t| t.user.eq_ignore_ascii_case(&owner));
                    let mut client = target.filter(own_tab).or(Some(asked_on).filter(own_tab));
                    if client.is_none() {
                        client = pick(&g, None, Some(&owner), false).ok();
                    }
                    // answered: not handed out again by ui_requests
                    g.asks.retain(|a| a.id != r);
                    (client, owner)
                }
                None => {
                    let c = pick(&g, target, user, false)?;
                    (Some(c), g.clients[&c].user.clone())
                }
            };
            g.next += 1;
            let id = g.next;
            let entry = ChatEntry { id, kind: "answer", request_id, client_id: client.unwrap_or(0), text: text.clone(), at: now_stamp(), state: None, user: owner, when: Some(Instant::now()) };
            chat_put(&mut g, entry);
            if let Some(r) = request_id {
                chat_state(&mut g, r, "answered");
            }
            client
        };
        let Some(client) = client else {
            return Ok(json!({"shown": false, "stored": true, "note": "Keine Oberfläche verbunden: die Antwort steht im Kamera-Chat, sobald ElagER wieder offen ist"}));
        };
        let mut args = json!({"text": text.chars().take(500).collect::<String>()});
        if let Some(r) = request_id {
            args["request_id"] = json!(r);
        }
        match self.command(Some(client), None, "notify", args).await {
            Ok(mut v) => {
                if let Some(o) = v.as_object_mut() {
                    o.insert("stored".into(), json!(true));
                    o.insert("client_id".into(), json!(client));
                }
                Ok(v)
            }
            Err(e) => Ok(json!({"shown": false, "stored": true, "client_id": client, "note": format!("{e} – die Antwort steht im Kamera-Chat")})),
        }
    }

    /// Forgets pending snapshots (tests).
    #[cfg(test)]
    pub fn clear_frames_for_test(&self) {
        self.lock().frames.clear();
    }

    /// Marks a snapshot of tab `client` as pending (tests: the tab does not deliver one now).
    #[cfg(test)]
    pub fn lock_frames_for_test(&self, client: u64) {
        self.lock().frames.insert(u64::MAX, (client, String::new(), Vec::new()));
    }

    /// Renews the leases of tab `client`'s live streams (called regularly by its loop).
    pub fn stream_lease(&self, client: u64) {
        let g = self.lock();
        let Some(c) = g.clients.get(&client) else { return };
        for (_, cam) in g.streams.keys().filter(|(cl, _)| *cl == client) {
            let _ = c.tx.try_send(stream_msg(*cam, true));
        }
    }

    /// A live frame from tab `client`: marker byte, then a JPEG. Frames for streams
    /// nobody watches, too fast or not JPEG are dropped (Err says why, for tests).
    pub fn stream_frame(&self, client: u64, msg: Bytes) -> Result<(), &'static str> {
        if msg.len() < 2 || msg.len() > WS_MESSAGE_MAX {
            return Err("Bildgröße");
        }
        let cam = StreamCam::from_marker(msg[0]).ok_or("Kamera")?;
        let jpeg = msg.slice(1..);
        if frame_mime(&jpeg) != Some("image/jpeg") {
            return Err("kein JPEG");
        }
        let mut g = self.lock();
        let s = g.streams.get_mut(&(client, cam)).ok_or("niemand sieht zu")?;
        if s.last.is_some_and(|t| t.elapsed() < STREAM_MIN_GAP) {
            return Err("zu schnell");
        }
        s.last = Some(Instant::now());
        s.tx.send_replace(Some(jpeg));
        Ok(())
    }

    /// Tabs with a camera on (all users; `user`'s own first, then most recently used):
    /// client id, user, camera names and how many viewers watch it now.
    pub fn camera_tabs(&self, user: &str) -> Vec<J> {
        let mut tabs: Vec<J> = self.list(None).into_iter().filter(|c| has_camera(&c["state"])).collect();
        // stable sort: within each group the order of `list` (visible, most recent) stays
        tabs.sort_by_key(|c| !c["user"].as_str().is_some_and(|u| u.eq_ignore_ascii_case(user)));
        let g = self.lock();
        tabs.into_iter()
            .map(|c| {
                let id = c["client_id"].as_u64().unwrap_or(0);
                let viewers: usize = g.streams.iter().filter(|((cl, _), _)| *cl == id).map(|(_, s)| s.viewers).sum();
                json!({"client_id": id, "user": c["user"], "cameras": c["state"]["cameras"], "camera_selected": selected_of(&c["state"]), "visible": c["state"]["visible"].as_bool().unwrap_or(false), "viewers": viewers})
            })
            .collect()
    }

    /// Answer of a tab to command `cmd`; only the tab that got it may answer.
    pub fn resolve(&self, client: u64, cmd: u64, answer: Answer) {
        let mut g = self.lock();
        if g.pending.get(&cmd).is_some_and(|(c, _)| *c == client) {
            if let Some((_, tx)) = g.pending.remove(&cmd) {
                let _ = tx.send(answer);
            }
        }
    }

    fn events(&self) -> &broadcast::Sender<J> {
        self.events.get_or_init(|| broadcast::channel(EVENTS_QUEUE).0)
    }

    /// The events for AI clients from now on: `{"type": "ask", "user", "request_id", "client_id"}`.
    pub fn subscribe(&self) -> broadcast::Receiver<J> {
        self.events().subscribe()
    }

    /// How many requests of `user` wait for the AI.
    pub fn pending_asks(&self, user: &str) -> usize {
        let mut g = self.lock();
        expire(&mut g);
        g.asks.iter().filter(|a| a.user.eq_ignore_ascii_case(user)).count()
    }

    /// Tab `client` asks the AI (`text`, optionally about camera `camera`).
    pub fn ask(&self, client: u64, text: &str, camera: Option<u64>) -> Result<u64, &'static str> {
        let mut g = self.lock();
        expire(&mut g);
        let c = g.clients.get(&client).ok_or("Oberfläche nicht verbunden")?;
        let (user, cams) = (c.user.clone(), c.state.get("cameras").and_then(J::as_array).map_or(0, |a| a.len()));
        let of_user = g.asks.iter().filter(|a| a.user.eq_ignore_ascii_case(&user)).count();
        if g.asks.iter().filter(|a| a.client == client).count() >= ASKS_PER_TAB || of_user >= ASKS_PER_USER || g.asks.len() >= ASKS_MAX {
            return Err("Zu viele offene Anfragen – die KI holt sie noch nicht ab");
        }
        g.next += 1;
        let id = g.next;
        let text = plain_text(text, 200);
        let since = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let event = json!({"type": "ask", "user": user, "request_id": id, "client_id": client});
        let entry = ChatEntry { id, kind: "question", request_id: Some(id), client_id: client, text: text.clone(), at: now_stamp(), state: Some("waiting"), user: user.clone(), when: Some(Instant::now()) };
        g.asks.push_back(Ask { id, client, user, text, camera: camera.filter(|c| (*c as usize) < cams), at: Instant::now(), since });
        g.requests.insert(id, (entry.user.clone(), client));
        while g.requests.len() > REQUESTS_KEPT {
            g.requests.pop_first();
        }
        chat_put(&mut g, entry);
        drop(g);
        // nobody listening is fine: the AI may still poll ui_requests
        let _ = self.events().send(event);
        Ok(id)
    }

    /// Takes the waiting requests of `user` (the AI works on them now) and tells
    /// their tabs.
    pub fn take_asks(&self, user: &str) -> Vec<J> {
        let mut g = self.lock();
        expire(&mut g);
        let (mine, rest): (Vec<Ask>, Vec<Ask>) = g.asks.drain(..).partition(|a| a.user.eq_ignore_ascii_case(user));
        g.asks = rest.into();
        for a in &mine {
            chat_state(&mut g, a.id, "taken");
        }
        mine.into_iter()
            .map(|a| {
                let tab = g.clients.get(&a.client);
                if let Some(c) = tab {
                    let _ = c.tx.try_send(json!({"type": "ask", "id": a.id, "state": "taken"}).to_string());
                }
                json!({
                    "request_id": a.id, "client_id": a.client, "user_text": a.text, "camera": a.camera, "since": a.since,
                    "cameras": tab.map(|c| c.state.get("cameras").cloned().unwrap_or(J::Null)).unwrap_or(J::Null),
                })
            })
            .collect()
    }

    /// Drops requests nobody took in time (called regularly by every tab's loop).
    pub fn expire_asks(&self) {
        expire(&mut self.lock());
    }

    /// Connected tabs (of `user`, if given), visible and most recently used first.
    pub fn list(&self, user: Option<&str>) -> Vec<J> {
        let g = self.lock();
        let mut v: Vec<(&u64, &Client)> = g.clients.iter().filter(|(_, c)| user.is_none_or(|u| c.user.eq_ignore_ascii_case(u))).collect();
        v.sort_by_key(|(_, c)| std::cmp::Reverse(rank(c)));
        v.into_iter()
            .map(|(id, c)| {
                json!({
                    "client_id": id,
                    "user": c.user,
                    "connected_since": c.since,
                    "idle_seconds": c.seen.map(|s| s.elapsed().as_secs()),
                    "state": c.state,
                })
            })
            .collect()
    }

    /// Sends `cmd` to tab `target`, by default to the visible tab used last
    /// (of `user`, if given), and waits for its answer.
    pub async fn command(&self, target: Option<u64>, user: Option<&str>, cmd: &str, args: J) -> anyhow::Result<J> {
        Ok(self.command_inner(target, user, cmd, args, false).await?.0)
    }

    /// Pictures of the cameras a tab shares (by default the visible tab used last
    /// that has a camera on): the tab's answer and one picture (JPEG or PNG) per camera.
    pub async fn snapshot(&self, target: Option<u64>, user: Option<&str>, args: J) -> anyhow::Result<(J, Vec<Bytes>)> {
        let (answer, frames) = self.command_inner(target, user, "snapshot", args, true).await?;
        if frames.is_empty() {
            anyhow::bail!("Die Oberfläche hat kein Bild geliefert");
        }
        Ok((answer, frames))
    }

    /// A command to the camera of a tab, without pictures (camera_hold): the same choice of tab
    /// as [`Self::snapshot`] (own tabs with a camera on), the tab's answer.
    pub async fn camera_command(&self, target: Option<u64>, user: Option<&str>, cmd: &str, args: J) -> anyhow::Result<J> {
        Ok(self.command_inner(target, user, cmd, args, true).await?.0)
    }

    async fn command_inner(&self, target: Option<u64>, user: Option<&str>, cmd: &str, args: J, camera: bool) -> anyhow::Result<(J, Vec<Bytes>)> {
        let (rx, cmd_id) = {
            let mut g = self.lock();
            let client = pick(&g, target, user, camera)?;
            if camera && g.frames.values().any(|(c, _, _)| *c == client) {
                anyhow::bail!("Die Oberfläche #{client} nimmt gerade schon Bilder auf");
            }
            g.next += 1;
            let cmd_id = g.next;
            let (tx, rx) = oneshot::channel();
            // pictures come over HTTP: only with the key of this very command
            let key = camera.then(|| uuid::Uuid::new_v4().simple().to_string());
            let mut args = args;
            if let (Some(k), Some(o)) = (&key, args.as_object_mut()) {
                o.insert("key".into(), J::String(k.clone()));
            }
            let msg = json!({"type": "cmd", "id": cmd_id, "cmd": cmd, "args": args}).to_string();
            let sent = g.clients.get(&client).map(|c| c.tx.try_send(msg));
            match sent {
                Some(Ok(())) => {}
                Some(Err(mpsc::error::TrySendError::Full(_))) => anyhow::bail!("Die Oberfläche #{client} kommt nicht hinterher – später erneut versuchen"),
                _ => anyhow::bail!("Die Oberfläche #{client} ist nicht mehr erreichbar"),
            }
            g.pending.insert(cmd_id, (client, tx));
            if let Some(k) = key {
                g.frames.insert(cmd_id, (client, k, Vec::new()));
            }
            (rx, cmd_id)
        };
        // Removes the entries also when the caller is dropped mid-wait (MCP request cancelled).
        struct Forget<'a>(&'a UiHub, u64);
        impl Drop for Forget<'_> {
            fn drop(&mut self) {
                let mut g = self.0.lock();
                g.pending.remove(&self.1);
                g.frames.remove(&self.1);
            }
        }
        let _forget = Forget(self, cmd_id);
        let wait = if camera { SNAPSHOT_TIMEOUT } else { ANSWER_TIMEOUT };
        let answer = tokio::time::timeout(wait, rx).await;
        match answer {
            Ok(Ok(Ok(v))) => {
                let frames = self.lock().frames.remove(&cmd_id).map(|(_, _, f)| f).unwrap_or_default();
                Ok((v, frames))
            }
            Ok(Ok(Err(e))) => Err(anyhow::anyhow!("Oberfläche: {e}")),
            Ok(Err(_)) => Err(anyhow::anyhow!("Die Oberfläche wurde geschlossen")),
            Err(_) => Err(anyhow::anyhow!("Die Oberfläche antwortet nicht (nach {} s)", wait.as_secs())),
        }
    }
}

/// The tab a command goes to: `target`, else the visible tab of `user` used last (with a
/// camera on, for `camera` commands).
fn pick(g: &Inner, target: Option<u64>, user: Option<&str>, camera: bool) -> anyhow::Result<u64> {
    let client = match target {
        Some(t) => {
            let c = g.clients.get(&t).ok_or_else(|| {
                anyhow::anyhow!("Oberfläche #{t} ist nicht verbunden – ui_status zeigt die verbundenen")
            })?;
            if camera {
                // pictures only of the asked user's own tabs, and only with a camera on
                if user.is_some_and(|u| !c.user.eq_ignore_ascii_case(u)) {
                    anyhow::bail!("Oberfläche #{t} gehört {} – Kamerabilder nur von eigenen Oberflächen", c.user);
                }
                if !has_camera(&c.state) {
                    anyhow::bail!("Oberfläche #{t} hat keine Kamera eingeschaltet – in ElagER über den Kamera-Knopf oben rechts einschalten");
                }
            }
            t
        }
        None if camera => g
            .clients
            .iter()
            .filter(|(_, c)| user.is_none_or(|u| c.user.eq_ignore_ascii_case(u)) && has_camera(&c.state))
            .max_by_key(|(_, c)| rank(c))
            .map(|(id, _)| *id)
            .ok_or_else(|| match user {
                Some(u) => anyhow::anyhow!("Keine Oberfläche von {u} mit eingeschalteter Kamera – in ElagER über den Kamera-Knopf oben rechts einschalten"),
                None => anyhow::anyhow!("Keine Oberfläche mit eingeschalteter Kamera – in ElagER über den Kamera-Knopf oben rechts einschalten"),
            })?,
        None => g
            .clients
            .iter()
            .filter(|(_, c)| user.is_none_or(|u| c.user.eq_ignore_ascii_case(u)))
            .max_by_key(|(_, c)| rank(c))
            .map(|(id, _)| *id)
            .ok_or_else(|| match user {
                Some(u) if !g.clients.is_empty() => {
                    let mut others: Vec<&str> = g.clients.values().map(|c| c.user.as_str()).collect();
                    others.sort_unstable();
                    others.dedup();
                    anyhow::anyhow!(
                        "Keine ElagER-Oberfläche von {u} verbunden (verbunden: {}) – mit user oder client_id eine andere wählen",
                        others.join(", ")
                    )
                }
                Some(u) => anyhow::anyhow!("Keine ElagER-Oberfläche von {u} verbunden"),
                None => anyhow::anyhow!("Keine ElagER-Oberfläche verbunden – ElagER im Browser öffnen"),
            })?,
    };
    Ok(client)
}

/// Fields a tab may report (state) or answer with (result).
/// `camera_selected`: index (0-based) in `cameras` of the camera the user picked as the main
/// picture in the camera window, `camera_selected_name` its name.
const TAB_FIELDS: &[&str] = &["view", "id", "sub", "query", "path", "title", "visible", "focused", "shown", "cameras", "camera_selected", "camera_selected_name", "frames", "held", "taken_at"];

/// What a tab says goes into the AI's context: only known fields with plain
/// values, texts short and without control characters. A forged tab cannot
/// push arbitrary text (instructions) into the conversation this way.
pub fn clean(v: &J) -> J {
    let Some(o) = v.as_object() else { return J::Null };
    let mut out = serde_json::Map::new();
    for k in TAB_FIELDS {
        let val = match o.get(*k) {
            // as long as a name in `cameras`
            Some(J::String(t)) if *k == "camera_selected_name" => J::String(t.chars().filter(|c| !c.is_control()).take(60).collect()),
            Some(J::String(t)) => J::String(t.chars().filter(|c| !c.is_control()).take(200).collect()),
            Some(x @ (J::Number(_) | J::Bool(_))) => x.clone(),
            // shared cameras: up to four short names
            Some(J::Array(a)) if *k == "cameras" => J::Array(
                a.iter()
                    .take(FRAMES_MAX)
                    .filter_map(|c| c.as_str().map(|t| J::String(t.chars().filter(|c| !c.is_control()).take(60).collect())))
                    .collect(),
            ),
            // the page's query parameters: flat text pairs only
            Some(J::Object(q)) if *k == "query" => J::Object(
                q.iter()
                    .take(10)
                    .filter_map(|(qk, qv)| {
                        let qv = match qv {
                            J::String(t) => t.clone(),
                            J::Number(n) => n.to_string(),
                            _ => return None,
                        };
                        let short = |t: &str| t.chars().filter(|c| !c.is_control()).take(100).collect::<String>();
                        Some((short(qk), J::String(short(&qv))))
                    })
                    .collect(),
            ),
            _ => continue,
        };
        out.insert((*k).to_string(), val);
    }
    J::Object(out)
}

/// Drops requests nobody took in time and tells their tabs.
fn expire(g: &mut Inner) {
    while g.asks.front().is_some_and(|a| a.at.elapsed() >= ASK_TTL) {
        let a = g.asks.pop_front().unwrap();
        if let Some(c) = g.clients.get(&a.client) {
            let _ = c.tx.try_send(json!({"type": "ask", "id": a.id, "state": "expired"}).to_string());
        }
        chat_state(g, a.id, "expired");
    }
}

/// Text a person typed, safe for the AI's context: no control, format or
/// invisible characters (bidi overrides, zero width, tag characters).
fn plain_text(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{180E}' | '\u{2028}' | '\u{2029}' | '\u{3164}' | '\u{FFA0}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}')
        })
        .take(max)
        .collect()
}

/// The selected camera of a tab state (`camera_selected`), if it names one of its cameras.
fn selected_of(state: &J) -> Option<u8> {
    let n = state.get("cameras").and_then(J::as_array).map_or(0, Vec::len).min(FRAMES_MAX);
    let i = state.get("camera_selected").and_then(J::as_u64)?;
    ((i as usize) < n).then_some(i as u8)
}

fn has_camera(state: &J) -> bool {
    state.get("cameras").and_then(J::as_array).is_some_and(|a| !a.is_empty())
}

/// Why a live stream cannot be watched.
#[derive(Debug)]
pub enum StreamError {
    NotFound(String),
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StreamError::NotFound(m) => f.write_str(m),
        }
    }
}

fn is_visible(state: &J) -> bool {
    state.get("visible").and_then(J::as_bool).unwrap_or(false)
}

/// Default target order: visible now, then most recently seen visible.
fn rank(c: &Client) -> (bool, Option<Instant>) {
    (is_visible(&c.state), c.seen)
}

/// Whether remote control is allowed at all: in the network only with a token.
pub fn allowed(st: &crate::api::AppState) -> Result<(), &'static str> {
    if !st.loopback_only && st.token.is_none() {
        return Err("Fernsteuerung im Netzwerk nur mit --token ([Server] Token)");
    }
    Ok(())
}

/// One GUI tab. First message: `{"type":"hello","token":…,"user":…,"state":{…}}`
/// (browsers cannot send an Authorization header on a WebSocket, and the token
/// does not belong into the URL). Then `state` reports and `result` answers.
/// `session`: the tab's browser is logged in (cookie of the upgrade request):
/// no token needed, and the tab belongs to that user, whatever `user` says;
/// `session_id` its cookie (a passive tab closes once that session ends).
pub async fn serve_tab(st: crate::api::Shared, mut ws: WebSocket, session: Option<crate::auth::SessionUser>, session_id: Option<String>) {
    let first_text = async {
        loop {
            match ws.recv().await {
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Text(t))) if t.len() <= MAX_MESSAGE => return serde_json::from_str::<J>(&t).ok(),
                _ => return None,
            }
        }
    };
    let hello = tokio::time::timeout(HELLO_TIMEOUT, first_text).await.ok().flatten();
    let Some(hello) = hello.filter(|h| h["type"] == "hello") else {
        return close(ws, "hello", "hello erwartet").await;
    };
    // a tab with the remote control switched off only hears what changed
    // (on a network server without token: a logged-in tab)
    let passive = hello["passive"] == true;
    if let Err(e) = allowed(&st) {
        if !(passive && session.is_some()) {
            return close(ws, "network", e).await;
        }
    }
    if let (Some(t), None) = (&st.token, &session) {
        let given = hello["token"].as_str().unwrap_or("");
        if !crate::api::constant_eq(given.as_bytes(), t.as_bytes()) {
            return close(ws, "token", "Anmeldung erforderlich (Token)").await;
        }
    }
    if passive {
        return serve_passive(st, ws, session, session_id).await;
    }
    let user: String = hello["user"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(50).collect();
    let user = match &session {
        Some(s) => s.name.clone(),
        None if user.is_empty() => st.default_user.clone(),
        None => user,
    };
    let Some((id, mut rx)) = st.ui.register(&user, clean(&hello["state"])) else {
        return close(ws, "busy", "Zu viele Oberflächen verbunden").await;
    };
    let welcome = json!({"type": "welcome", "client_id": id}).to_string();
    let mut ok = send(&mut ws, Message::Text(welcome.into())).await;
    // the camera chat so far (a reloaded tab shows it again)
    let history = json!({"type": "chat_history", "entries": st.ui.chat_history(&user)}).to_string();
    ok = ok && send(&mut ws, Message::Text(history.into())).await;
    // committed changes of stock, boxes, parts, …: the tab reloads what is affected
    let mut changes = Some(st.db.subscribe_changes());
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);
    let mut last_heard = tokio::time::Instant::now();
    let mut lease = tokio::time::interval_at(tokio::time::Instant::now() + STREAM_LEASE_EVERY, STREAM_LEASE_EVERY);
    while ok {
        tokio::select! {
            _ = lease.tick() => st.ui.stream_lease(id),
            ch = next_change(&mut changes) => {
                if let Some(m) = visible_msg(ch, session.as_ref()) {
                    ok = send(&mut ws, Message::Text(m.into())).await;
                }
            }
            out = rx.recv() => match out {
                Some(m) => ok = send(&mut ws, Message::Text(m.into())).await,
                None => break,
            },
            _ = ping.tick() => {
                st.ui.expire_asks();
                if last_heard.elapsed() >= IDLE_LIMIT {
                    break;
                }
                ok = send(&mut ws, Message::Ping(Default::default())).await;
            }
            inc = ws.recv() => match inc {
                Some(Ok(Message::Text(t))) if t.len() <= MAX_MESSAGE => {
                    last_heard = tokio::time::Instant::now();
                    let Ok(m) = serde_json::from_str::<J>(&t) else { continue };
                    match m["type"].as_str() {
                        Some("state") => st.ui.update(id, clean(&m["state"])),
                        Some("chat_load") => {
                            let history = json!({"type": "chat_history", "entries": st.ui.chat_history(&user)}).to_string();
                            ok = send(&mut ws, Message::Text(history.into())).await;
                        }
                        Some("chat_clear") => st.ui.chat_clear(&user),
                        Some("ask") => {
                            let reply = match st.ui.ask(id, m["text"].as_str().unwrap_or(""), m["camera"].as_u64()) {
                                Ok(n) => json!({"type": "ask", "id": n, "state": "queued"}),
                                Err(e) => json!({"type": "ask", "state": "error", "error": e}),
                            };
                            ok = send(&mut ws, Message::Text(reply.to_string().into())).await;
                        }
                        Some("result") => {
                            if let Some(cmd) = m["id"].as_u64() {
                                let answer = match m["ok"].as_bool() {
                                    Some(true) => Ok(clean(&m["data"])),
                                    // the reason reaches the AI as well: short, one line
                                    _ => Err(m["error"].as_str().unwrap_or("Fehler").chars().filter(|c| !c.is_control()).take(200).collect()),
                                };
                                st.ui.resolve(id, cmd, answer);
                            }
                        }
                        _ => {}
                    }
                }
                // a live frame: marker byte + JPEG; one that does not fit is simply dropped
                Some(Ok(Message::Binary(b))) => {
                    last_heard = tokio::time::Instant::now();
                    let _ = st.ui.stream_frame(id, b);
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => last_heard = tokio::time::Instant::now(),
                Some(Ok(Message::Text(_))) => break, // too long
                _ => break,
            },
        }
    }
    st.ui.unregister(id);
}

/// A tab without remote control (`"passive": true` in its hello): not
/// registered (the AI cannot steer it, no cameras, no chat), it only gets the
/// change events its user may read ([`visible`]). Names of tables and ids
/// only, so on a network server without token a login is enough; a
/// configured token is still checked. A logged-in tab is closed once its
/// session ends (logout, idle, too old; checked with every ping and before
/// every change sent). Rights
/// changed meanwhile count from the next connection on.
async fn serve_passive(st: crate::api::Shared, mut ws: WebSocket, session: Option<crate::auth::SessionUser>, session_id: Option<String>) {
    let mut changes = Some(st.db.subscribe_changes());
    let mut ok = send(&mut ws, Message::Text(json!({"type": "welcome", "client_id": null, "passive": true}).to_string().into())).await;
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);
    let mut last_heard = tokio::time::Instant::now();
    while ok {
        tokio::select! {
            ch = next_change(&mut changes) => {
                // nothing more after the logout
                if session_id.as_deref().is_some_and(|id| !st.auth.is_open(id)) {
                    return close(ws, "session", "Abgemeldet").await;
                }
                if let Some(m) = visible_msg(ch, session.as_ref()) {
                    ok = send(&mut ws, Message::Text(m.into())).await;
                }
            }
            _ = ping.tick() => {
                if last_heard.elapsed() >= IDLE_LIMIT {
                    break;
                }
                if session_id.as_deref().is_some_and(|id| !st.auth.is_open(id)) {
                    return close(ws, "session", "Abgemeldet").await;
                }
                ok = send(&mut ws, Message::Ping(Default::default())).await;
            }
            inc = ws.recv() => match inc {
                // state reports and the like are not for a passive tab: heard, not used
                Some(Ok(Message::Text(t))) if t.len() <= MAX_MESSAGE => last_heard = tokio::time::Instant::now(),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => last_heard = tokio::time::Instant::now(),
                _ => break,
            },
        }
    }
}

/// The next batch of committed changes; `Err` when some were missed (the tab
/// reloads everything). Never ready once the channel is closed.
async fn next_change(rx: &mut Option<crate::db::changes::Receiver>) -> Result<crate::db::changes::Batch, ()> {
    loop {
        let Some(r) = rx.as_mut() else { return std::future::pending().await };
        match r.recv().await {
            Ok(b) => return Ok(b),
            Err(broadcast::error::RecvError::Lagged(_)) => return Err(()),
            Err(broadcast::error::RecvError::Closed) => *rx = None,
        }
    }
}

/// May the tab's user read changes of `kind`? Without a session (this
/// computer, the token) everything; FiBu documents need `einstellungen`
/// (like `/sales`), orders `bestellungen`; stock, boxes, parts, variants
/// and projects every logged-in user (they read them anyway).
fn visible(kind: &str, session: Option<&crate::auth::SessionUser>) -> bool {
    use crate::auth::Right;
    let Some(s) = session else { return true };
    match kind {
        "incoming" => s.may(Right::Einstellungen),
        "order" => s.may(Right::Bestellungen),
        _ => true,
    }
}

/// [`changed_msg`] with only what the user may read; None: nothing left to send.
fn visible_msg(ch: Result<crate::db::changes::Batch, ()>, session: Option<&crate::auth::SessionUser>) -> Option<String> {
    match ch {
        Ok(b) => {
            let mine: Vec<_> = b.iter().filter(|c| visible(c.kind, session)).cloned().collect();
            (!mine.is_empty()).then(|| changed_msg(Ok(std::sync::Arc::new(mine))))
        }
        Err(()) => Some(changed_msg(Err(()))),
    }
}

/// The message telling a tab what changed: `{"type":"changed","changes":[{kind,table,id}]}`,
/// or `"all": true` when changes were missed. Names only, never data.
fn changed_msg(ch: Result<crate::db::changes::Batch, ()>) -> String {
    match ch {
        Ok(b) => json!({"type": "changed", "changes": &*b}).to_string(),
        Err(()) => json!({"type": "changed", "changes": [], "all": true}).to_string(),
    }
}

/// One send with a time limit; false: the tab is gone or stuck.
async fn send(ws: &mut WebSocket, m: Message) -> bool {
    matches!(tokio::time::timeout(SEND_TIMEOUT, ws.send(m)).await, Ok(Ok(())))
}

/// Refuses a tab. `code` tells the client whether retrying can help:
/// "token" and "network" need new settings, everything else may retry later.
async fn close(mut ws: WebSocket, code: &str, why: &str) {
    let _ = send(&mut ws, Message::Text(json!({"type": "error", "code": code, "error": why}).to_string().into())).await;
    let _ = send(&mut ws, Message::Close(None)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn command_roundtrip_and_errors() {
        let hub = std::sync::Arc::new(UiHub::default());
        let e = hub.command(None, None, "notify", json!({})).await.unwrap_err();
        assert!(e.to_string().contains("Keine ElagER-Oberfläche"), "{e}");

        let (a, mut rx_a) = hub.register("anna", json!({"view": "parts", "visible": true})).unwrap();
        let (hidden, _rx_h) = hub.register("anna", json!({"view": "parts", "visible": false})).unwrap();
        let (b, mut rx_b) = hub.register("bert", json!({"view": "orders", "visible": true})).unwrap();
        // b is visible and was seen last: default target; the hidden tab that came
        // after a never is
        assert_ne!(hub.list(None)[0]["client_id"], hidden);
        assert_eq!(hub.list(Some("ANNA")).len(), 2);
        let h = hub.clone();
        let call = tokio::spawn(async move { h.command(None, None, "navigate", json!({"view": "storage"})).await });
        let m: J = serde_json::from_str(&rx_b.recv().await.unwrap()).unwrap();
        assert_eq!(m["cmd"], "navigate");
        let cmd = m["id"].as_u64().unwrap();
        hub.resolve(a, cmd, Ok(json!("falsch"))); // a may not answer for b
        hub.resolve(b, cmd, Ok(json!({"path": "#/storage"})));
        assert_eq!(call.await.unwrap().unwrap()["path"], "#/storage");

        // a user's own tab, tab refuses
        let h = hub.clone();
        let call = tokio::spawn(async move { h.command(None, Some("anna"), "navigate", json!({})).await });
        let m: J = serde_json::from_str(&rx_a.recv().await.unwrap()).unwrap();
        hub.resolve(a, m["id"].as_u64().unwrap(), Err("ungespeicherte Änderungen".into()));
        assert!(call.await.unwrap().unwrap_err().to_string().contains("ungespeicherte"));

        // tab closes while a command waits
        let h = hub.clone();
        let call = tokio::spawn(async move { h.command(Some(a), None, "notify", json!({})).await });
        rx_a.recv().await.unwrap();
        hub.unregister(a);
        assert!(call.await.unwrap().unwrap_err().to_string().contains("geschlossen"));
        assert!(hub.command(Some(a), None, "notify", json!({})).await.unwrap_err().to_string().contains("nicht verbunden"));
        assert!(hub.command(None, Some("carl"), "notify", json!({})).await.unwrap_err().to_string().contains("von carl"));
        assert_eq!(hub.list(None).len(), 2);
        hub.unregister(hidden);
    }

    #[test]
    fn requests_go_to_the_ai_of_their_user_once() {
        let hub = UiHub::default();
        // the tab's messages about its request (chat entries go along, see camera_chat_keeps_every_answer)
        let next_ask = |rx: &mut mpsc::Receiver<String>| -> J {
            loop {
                let m: J = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
                if m["type"] == "ask" {
                    return m;
                }
            }
        };
        let (anna, mut rx_a) = hub.register("anna", json!({"cameras": ["Mikroskop"]})).unwrap();
        let (bert, _rx_b) = hub.register("bert", json!({})).unwrap();
        let n = hub.ask(anna, "Was ist\ndas?\u{202E}\u{E0041}\u{200B}", Some(0)).unwrap();
        hub.ask(bert, "x", Some(9)).unwrap();
        assert!(hub.take_asks("tester").is_empty());
        let got = hub.take_asks("ANNA");
        assert_eq!(got.len(), 1);
        assert_eq!((got[0]["request_id"].as_u64(), got[0]["client_id"].as_u64(), got[0]["user_text"].as_str()), (Some(n), Some(anna), Some("Was istdas?")));
        assert_eq!(got[0]["cameras"], json!(["Mikroskop"]));
        // the tab hears that the AI took it; taken once only
        let m: J = next_ask(&mut rx_a);
        assert_eq!((m["id"].as_u64(), m["state"].as_str()), (Some(n), Some("taken")));
        assert!(hub.take_asks("anna").is_empty());
        // bert's tab has no camera: the index is dropped
        assert_eq!(hub.take_asks("bert")[0]["camera"], J::Null);
        // a request nobody takes expires, and its tab hears it
        let old = hub.ask(anna, "x", None).unwrap();
        hub.lock().asks.iter_mut().for_each(|a| a.at = Instant::now().checked_sub(ASK_TTL).unwrap());
        hub.expire_asks();
        let m: J = next_ask(&mut rx_a);
        assert_eq!((m["id"].as_u64(), m["state"].as_str()), (Some(old), Some("expired")));
        assert!(hub.take_asks("anna").is_empty());
        // a tab may not flood the queue; a closed tab's requests go
        for _ in 0..ASKS_PER_TAB {
            hub.ask(anna, "x", None).unwrap();
        }
        assert!(hub.ask(anna, "x", None).is_err());
        hub.unregister(anna);
        assert!(hub.take_asks("anna").is_empty());
        assert!(hub.ask(anna, "x", None).is_err());
    }

    /// Answers the next `notify` command waiting in `rx` (the tab shows it).
    async fn answer_notify(hub: &UiHub, client: u64, rx: &mut mpsc::Receiver<String>) -> J {
        loop {
            let m: J = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
            if m["type"] == "cmd" {
                assert_eq!(m["cmd"], "notify");
                hub.resolve(client, m["id"].as_u64().unwrap(), Ok(json!({"shown": true})));
                return m;
            }
        }
    }

    /// The camera chat: questions and every answer kept in order, linked by request_id, sent
    /// to the user's tabs, there again after a reload, an answer without request_id too.
    #[tokio::test]
    async fn camera_chat_keeps_every_answer() {
        let hub = std::sync::Arc::new(UiHub::default());
        let (tab, mut rx) = hub.register("anna", json!({"cameras": ["Mikroskop"], "visible": true})).unwrap();
        let (_bert, _rx_b) = hub.register("bert", json!({"visible": true})).unwrap();
        let q1 = hub.ask(tab, "Was ist das?", None).unwrap();
        let q2 = hub.ask(tab, "Und das?", None).unwrap();
        let pushed: J = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!((pushed["type"].as_str(), pushed["entry"]["kind"].as_str(), pushed["entry"]["state"].as_str()), (Some("chat"), Some("question"), Some("waiting")), "{pushed}");
        while rx.try_recv().is_ok() {}
        hub.take_asks("anna");
        assert_eq!(hub.chat_history("anna")[0]["state"], "taken");

        // two answers to two requests, in the order given: both stay
        for (r, text) in [(q2, "Ein WS2812S"), (q1, "Ein 10k-Widerstand")] {
            let h = hub.clone();
            let call = tokio::spawn(async move { h.notify(None, Some("anna"), text, Some(r)).await });
            let cmd = answer_notify(&hub, tab, &mut rx).await;
            assert_eq!(cmd["args"]["request_id"].as_u64(), Some(r));
            let v = call.await.unwrap().unwrap();
            assert_eq!((v["shown"].as_bool(), v["stored"].as_bool()), (Some(true), Some(true)), "{v}");
        }
        let h = hub.chat_history("anna");
        let got: Vec<(&str, Option<u64>, &str, Option<&str>)> = h.iter().map(|e| (e["kind"].as_str().unwrap(), e["request_id"].as_u64(), e["text"].as_str().unwrap(), e["state"].as_str())).collect();
        assert_eq!(
            got,
            [
                ("question", Some(q1), "Was ist das?", Some("answered")),
                ("question", Some(q2), "Und das?", Some("answered")),
                ("answer", Some(q2), "Ein WS2812S", None),
                ("answer", Some(q1), "Ein 10k-Widerstand", None),
            ]
        );
        assert!(hub.chat_history("bert").is_empty(), "only the user's own chat");
        assert!(hub.notify(None, Some("bert"), "x", Some(q1)).await.is_err(), "not bert's question");
        assert!(hub.notify(None, Some("anna"), "x", Some(9999)).await.unwrap_err().to_string().contains("unbekannt"));

        // the tab reloads (new connection): the chat is still there; an answer to the old tab's
        // question reaches the new tab
        hub.unregister(tab);
        let (tab2, mut rx2) = hub.register("anna", json!({"visible": true})).unwrap();
        assert_eq!(hub.chat_history("ANNA").len(), 4);
        let h2 = hub.clone();
        let call = tokio::spawn(async move { h2.notify(None, Some("anna"), "Nachtrag", Some(q1)).await });
        answer_notify(&hub, tab2, &mut rx2).await;
        assert_eq!(call.await.unwrap().unwrap()["client_id"].as_u64(), Some(tab2));
        // without request_id: shown on the tab and kept as well
        let h2 = hub.clone();
        let call = tokio::spawn(async move { h2.notify(None, Some("anna"), "Hallo\nzweite Zeile", None).await });
        answer_notify(&hub, tab2, &mut rx2).await;
        call.await.unwrap().unwrap();
        let last = hub.chat_history("anna").last().cloned().unwrap();
        assert_eq!((last["kind"].as_str(), last["request_id"].clone(), last["text"].as_str()), (Some("answer"), J::Null, Some("Hallo\nzweite Zeile")));
        assert_eq!(hub.chat_history("anna").len(), 6);

        // no tab at all: the answer to a question is kept, not lost
        hub.unregister(tab2);
        let v = hub.notify(None, Some("anna"), "später", Some(q2)).await.unwrap();
        assert_eq!((v["shown"].as_bool(), v["stored"].as_bool()), (Some(false), Some(true)), "{v}");
        assert_eq!(hub.chat_history("anna").len(), 7);

        // a question of a tab closed before the AI took it is marked lost
        let (tab3, mut rx3) = hub.register("anna", json!({})).unwrap();
        let q3 = hub.ask(tab3, "weg?", None).unwrap();
        hub.unregister(tab3);
        let q = hub.chat_history("anna").into_iter().find(|e| e["request_id"].as_u64() == Some(q3)).unwrap();
        assert_eq!(q["state"], "lost");
        while rx3.try_recv().is_ok() {}

        // an answer finds its question's owner also after the chat was emptied
        let (tab5, mut rx5) = hub.register("anna", json!({})).unwrap();
        let q5 = hub.ask(tab5, "noch da?", None).unwrap();
        hub.chat_clear("anna");
        // answered before ui_requests took it: not handed out again; a foreign tab given is ignored
        let (bert2, _rx_b2) = hub.register("bert", json!({})).unwrap();
        let h5 = hub.clone();
        let call = tokio::spawn(async move { h5.notify(Some(bert2), None, "ja", Some(q5)).await });
        answer_notify(&hub, tab5, &mut rx5).await;
        assert_eq!(call.await.unwrap().unwrap()["client_id"].as_u64(), Some(tab5), "the owner's tab, not bert's");
        assert!(hub.take_asks("anna").is_empty(), "answered requests are not handed out again");
        let h = hub.chat_history("anna");
        assert_eq!((h.len(), h[0]["kind"].as_str(), h[0]["text"].as_str(), h[0]["request_id"].as_u64()), (1, Some("answer"), Some("ja"), Some(q5)));
        assert!(hub.chat_history("bert").is_empty());
        hub.unregister(tab5);
        hub.unregister(bert2);

        // clearing: empty, the user's tabs hear it; at most CHAT_PER_USER entries
        let (tab4, mut rx4) = hub.register("anna", json!({})).unwrap();
        hub.chat_clear("anna");
        assert!(hub.chat_history("anna").is_empty());
        let m: J = serde_json::from_str(&rx4.try_recv().unwrap()).unwrap();
        assert_eq!((m["type"].as_str(), m["entries"].as_array().map(Vec::len)), (Some("chat_history"), Some(0)));
        for i in 0..CHAT_PER_USER + 5 {
            let h = hub.clone();
            let call = tokio::spawn(async move { h.notify(Some(tab4), None, &format!("n{i}"), None).await });
            answer_notify(&hub, tab4, &mut rx4).await;
            call.await.unwrap().unwrap();
        }
        let h = hub.chat_history("anna");
        assert_eq!((h.len(), h[0]["text"].as_str()), (CHAT_PER_USER, Some("n5")));
        // a question pushed out of the chat by the cap can still be answered
        let h6 = hub.clone();
        let call = tokio::spawn(async move { h6.notify(None, Some("anna"), "spät", Some(q1)).await });
        answer_notify(&hub, tab4, &mut rx4).await;
        call.await.unwrap().unwrap();
        assert_eq!(hub.chat_history("anna").last().unwrap()["text"], "spät");
        // stale entries expire, a user without entries is gone
        hub.lock().chat.values_mut().flatten().for_each(|c| c.when = Instant::now().checked_sub(CHAT_TTL));
        assert!(hub.chat_history("anna").is_empty());
        assert!(hub.lock().chat.is_empty());
    }

    /// The chat of all users together keeps at most CHAT_MAX entries, the oldest go first.
    #[test]
    fn camera_chat_global_cap() {
        let hub = UiHub::default();
        let mut g = hub.lock();
        for i in 0..(CHAT_MAX + 50) as u64 {
            let user = format!("u{}", i % 40);
            let e = ChatEntry { id: i + 1, kind: "answer", request_id: None, client_id: 0, text: format!("{i}"), at: String::new(), state: None, user, when: Some(Instant::now()) };
            chat_put(&mut g, e);
        }
        let total: usize = g.chat.values().map(VecDeque::len).sum();
        assert_eq!(total, CHAT_MAX);
        assert!(g.chat.values().flatten().all(|c| c.id > 50), "the oldest went");
    }

    /// A tab reporting frozen pictures (held) is known to hold them.
    #[test]
    fn holds_pictures_from_the_tab_state() {
        let hub = UiHub::default();
        let (tab, _rx) = hub.register("anna", json!({"cameras": ["Mikroskop"], "visible": true})).unwrap();
        assert!(!hub.holds_pictures(None, "anna"));
        hub.update(tab, json!({"cameras": ["Mikroskop"], "visible": true, "held": true}));
        assert!(hub.holds_pictures(None, "anna") && hub.holds_pictures(Some(tab), "anna"));
        assert!(!hub.holds_pictures(Some(tab), "bert"), "only own tabs");
    }

    #[tokio::test]
    async fn snapshot_takes_frames_of_the_camera_tab_only() {
        let hub = std::sync::Arc::new(UiHub::default());
        let (plain, _rx_p) = hub.register("anna", json!({"view": "parts", "visible": true})).unwrap();
        assert!(hub.snapshot(None, Some("anna"), json!({})).await.unwrap_err().to_string().contains("Kamera"));
        let (cam, mut rx_c) = hub.register("anna", clean(&json!({"view": "parts", "visible": false, "cameras": ["Logitech C920", 5, "x\u{7}y"]}))).unwrap();
        assert_eq!(hub.list(None).iter().find(|c| c["client_id"] == cam).unwrap()["state"]["cameras"], json!(["Logitech C920", "xy"]));
        let h = hub.clone();
        // the camera tab is chosen although the other one is visible
        let call = tokio::spawn(async move { h.snapshot(None, Some("anna"), json!({})).await });
        let m: J = serde_json::from_str(&rx_c.recv().await.unwrap()).unwrap();
        assert_eq!(m["cmd"], "snapshot");
        let cmd = m["id"].as_u64().unwrap();
        let key = m["args"]["key"].as_str().unwrap().to_string();
        assert_eq!(key.len(), 32);
        let jpeg = Bytes::from_static(&[0xFF, 0xD8, 0xFF, 0xE0, 1, 2]);
        assert!(hub.frame_expected(cam, cmd, &key).is_ok() && hub.frame_expected(plain, cmd, &key).is_err());
        assert!(hub.add_frame(plain, cmd, &key, jpeg.clone()).is_err(), "only the asked tab");
        assert!(hub.add_frame(cam, cmd, &key, Bytes::from_static(b"GIF89a")).is_err(), "JPEG or PNG only");
        assert!(hub.add_frame(cam, cmd, &key, Bytes::from_static(b"\x89PNG")).is_err(), "a whole PNG signature");
        assert!(hub.add_frame(cam, cmd + 99, &key, jpeg.clone()).is_err(), "no such command");
        assert!(hub.add_frame(cam, cmd, "0123456789abcdef0123456789abcdef", jpeg.clone()).is_err(), "wrong key");
        for _ in 0..FRAMES_MAX {
            hub.add_frame(cam, cmd, &key, jpeg.clone()).unwrap();
        }
        assert!(hub.add_frame(cam, cmd, &key, jpeg.clone()).is_err(), "at most one per camera");
        assert!(hub.frame_expected(cam, cmd, &key).is_err());
        // one snapshot per tab at a time
        let e = hub.snapshot(Some(cam), Some("anna"), json!({})).await.unwrap_err().to_string();
        assert!(e.contains("schon"), "{e}");
        hub.resolve(cam, cmd, Ok(json!({"frames": 4})));
        let (answer, frames) = call.await.unwrap().unwrap();
        assert_eq!((answer["frames"].as_u64(), frames.len()), (Some(4), FRAMES_MAX));
        // finished: no more pictures for that command
        assert!(hub.add_frame(cam, cmd, &key, jpeg.clone()).is_err());

        // a chosen tab must be the user's own and have a camera on
        let (other, _rx_o) = hub.register("bert", json!({"cameras": ["Cam"]})).unwrap();
        assert!(hub.snapshot(Some(other), Some("anna"), json!({})).await.unwrap_err().to_string().contains("eigenen"));
        assert!(hub.snapshot(Some(plain), Some("anna"), json!({})).await.unwrap_err().to_string().contains("keine Kamera"));

        // the caller gives up (MCP request cancelled): pictures are no longer taken
        let h = hub.clone();
        let call = tokio::spawn(async move { h.snapshot(None, Some("anna"), json!({})).await });
        let m: J = serde_json::from_str(&rx_c.recv().await.unwrap()).unwrap();
        let (cmd, key) = (m["id"].as_u64().unwrap(), m["args"]["key"].as_str().unwrap().to_string());
        call.abort();
        let _ = call.await;
        assert!(hub.add_frame(cam, cmd, &key, jpeg.clone()).is_err(), "dropped caller");
        // the tab closes during a snapshot: the caller hears it, the pictures are gone
        let h = hub.clone();
        let call = tokio::spawn(async move { h.snapshot(None, Some("anna"), json!({})).await });
        let m: J = serde_json::from_str(&rx_c.recv().await.unwrap()).unwrap();
        let (cmd, key) = (m["id"].as_u64().unwrap(), m["args"]["key"].as_str().unwrap().to_string());
        hub.add_frame(cam, cmd, &key, jpeg.clone()).unwrap();
        hub.unregister(cam);
        assert!(call.await.unwrap().unwrap_err().to_string().contains("geschlossen"));
        assert!(hub.add_frame(cam, cmd, &key, jpeg).is_err());
    }

    #[tokio::test]
    async fn committed_changes_reach_the_tabs_as_names_only() {
        let tx = crate::db::changes::channel();
        let mut rx = Some(tx.subscribe());
        crate::db::changes::send(&tx, vec![crate::db::changes::Change { kind: "box", table: "kiste".into(), id: Some(7) }]);
        let m: J = serde_json::from_str(&changed_msg(next_change(&mut rx).await)).unwrap();
        assert_eq!(m, json!({"type": "changed", "changes": [{"kind": "box", "table": "kiste", "id": 7}]}));
        // missed batches: reload everything
        let m: J = serde_json::from_str(&changed_msg(Err(()))).unwrap();
        assert_eq!(m["all"], true);
        // the channel gone: never ready (no busy loop)
        drop(tx);
        assert!(tokio::time::timeout(Duration::from_millis(50), next_change(&mut rx)).await.is_err());
        assert!(rx.is_none());
    }

    #[test]
    fn changes_are_filtered_by_the_rights_of_the_session() {
        use crate::auth::{Right, SessionUser};
        use crate::db::changes::Change;
        let user = |rechte: Vec<Right>| SessionUser { id: 1, name: "lars".into(), rolle: None, rechte, client: None };
        let batch = || Ok(std::sync::Arc::new(vec![Change { kind: "incoming", table: "elager_eingangsbeleg".into(), id: Some(1) }, Change { kind: "order", table: "bestellen".into(), id: Some(2) }, Change { kind: "stock", table: "bauteilkiste".into(), id: None }]));
        let kinds = |m: Option<String>| -> Vec<String> { m.map(|m| serde_json::from_str::<J>(&m).unwrap()["changes"].as_array().unwrap().iter().map(|c| c["kind"].as_str().unwrap().to_string()).collect()).unwrap_or_default() };
        assert_eq!(kinds(visible_msg(batch(), None)), ["incoming", "order", "stock"], "this computer, the token: all");
        assert_eq!(kinds(visible_msg(batch(), Some(&user(vec![])))), ["stock"], "reading only");
        assert_eq!(kinds(visible_msg(batch(), Some(&user(vec![Right::Bestellungen])))), ["order", "stock"]);
        assert_eq!(kinds(visible_msg(batch(), Some(&user(vec![Right::Einstellungen])))), ["incoming", "stock"]);
        let only_fibu = Ok(std::sync::Arc::new(vec![Change { kind: "incoming", table: "elager_eingangsbeleg".into(), id: Some(1) }]));
        assert!(visible_msg(only_fibu, Some(&user(vec![]))).is_none(), "nothing left: nothing sent");
        assert!(visible_msg(Err(()), Some(&user(vec![]))).unwrap().contains("\"all\":true"));
    }

    fn next_msg(rx: &mut mpsc::Receiver<String>) -> J {
        serde_json::from_str(&rx.try_recv().expect("a message for the tab")).unwrap()
    }

    fn frame(cam: StreamCam, n: u8) -> Bytes {
        Bytes::from(vec![cam.marker(), 0xFF, 0xD8, 0xFF, 0xE0, n])
    }

    /// The gap check would drop frames sent back to back in a test.
    fn forget_gap(hub: &UiHub) {
        hub.lock().streams.values_mut().for_each(|s| s.last = None);
    }

    /// The latest live frames of a user's own camera tab, fresh ones only, single cameras first.
    #[test]
    fn live_frames_of_own_streaming_tab() {
        let hub = std::sync::Arc::new(UiHub::default());
        let (cam, _rx) = hub.register("anna", json!({"cameras": ["Mikroskop", "Übersicht"], "visible": true})).unwrap();
        let (_bert, _rx_b) = hub.register("bert", json!({"cameras": ["Cam"]})).unwrap();
        assert!(hub.live_frames(None, "anna", None).is_none(), "no stream running");
        let all = hub.watch_stream(Some(cam), "anna", StreamCam::All).unwrap();
        assert!(hub.live_frames(None, "anna", None).is_none(), "stream without a frame yet");
        let one = hub.watch_stream(Some(cam), "anna", StreamCam::One(0)).unwrap();
        hub.stream_frame(cam, frame(StreamCam::All, 1)).unwrap();
        hub.stream_frame(cam, frame(StreamCam::One(0), 2)).unwrap();
        let (client, cameras, frames) = hub.live_frames(None, "ANNA", None).unwrap();
        assert_eq!((client, cameras.len()), (cam, 2));
        let got: Vec<(StreamCam, &str, u8)> = frames.iter().map(|f| (f.cam, f.name.as_str(), f.jpeg[4])).collect();
        assert_eq!(got, [(StreamCam::One(0), "Mikroskop", 2), (StreamCam::All, "Mikroskop | Übersicht", 1)]);
        // one camera asked for, an unknown or foreign tab, another user: nothing
        let (_, _, frames) = hub.live_frames(Some(cam), "anna", Some(StreamCam::All)).unwrap();
        assert_eq!(frames.len(), 1);
        assert!(hub.live_frames(Some(cam), "anna", Some(StreamCam::One(1))).is_none());
        assert!(hub.live_frames(Some(cam), "bert", None).is_none(), "pictures only of own tabs");
        assert!(hub.live_frames(Some(99), "anna", None).is_none());
        assert!(hub.live_frames(None, "bert", None).is_none(), "bert's tab does not stream");
        // stale frames are not served
        hub.lock().streams.values_mut().for_each(|s| s.last = Instant::now().checked_sub(LIVE_FRAME_MAX_AGE * 2));
        assert!(hub.live_frames(None, "anna", None).is_none());
        drop((all, one));
    }

    /// The camera the user picked (camera_selected) is the default of snapshots and live streams,
    /// only if it is one of the tab's cameras; the name stays as short as a camera name.
    #[test]
    fn selected_camera_from_the_tab_state() {
        let hub = std::sync::Arc::new(UiHub::default());
        let state = clean(&json!({"cameras": ["USB Microscope", "HD video"], "camera_selected": 1, "camera_selected_name": format!("HD video{}", "x".repeat(100)), "visible": true}));
        assert_eq!((state["camera_selected"].as_u64(), state["camera_selected_name"].as_str().map(|n| n.chars().count())), (Some(1), Some(60)));
        let (tab, mut rx) = hub.register("anna", state).unwrap();
        assert_eq!(hub.selected_camera(None, "anna"), Some((tab, 1)));
        assert_eq!(hub.selected_camera(Some(tab), "anna"), Some((tab, 1)));
        assert_eq!(hub.selected_camera(Some(tab), "bert"), None, "only own tabs");
        assert_eq!(hub.camera_tabs("anna")[0]["camera_selected"].as_u64(), Some(1));
        // without a camera the stream shows the selected one
        let v = hub.watch_stream(Some(tab), "anna", None).unwrap();
        assert_eq!(v.cam, StreamCam::One(1));
        assert_eq!(next_msg(&mut rx)["camera"], 1);
        drop(v);
        let _stop = next_msg(&mut rx);
        // the selection points past the cameras (one went off) or is missing: none, all cameras
        hub.update(tab, json!({"cameras": ["USB Microscope"], "camera_selected": 1, "visible": true}));
        assert_eq!(hub.selected_camera(None, "anna"), None);
        hub.update(tab, json!({"cameras": ["USB Microscope", "HD video"], "visible": true}));
        assert_eq!(hub.selected_camera(None, "anna"), None);
        assert_eq!(hub.watch_stream(Some(tab), "anna", None).unwrap().cam, StreamCam::All);
    }

    #[test]
    fn stream_keys_parse() {
        assert_eq!(StreamCam::parse(None), Some(StreamCam::All));
        assert_eq!(StreamCam::parse(Some("all")), Some(StreamCam::All));
        assert_eq!(StreamCam::parse(Some("2")), Some(StreamCam::One(2)));
        assert_eq!(StreamCam::parse(Some("4")), None);
        assert_eq!(StreamCam::parse(Some("x")), None);
        assert_eq!((StreamCam::All.marker(), StreamCam::One(1).marker()), (0xFF, 1));
    }

    #[tokio::test]
    async fn live_stream_viewers_leases_and_frames() {
        let hub = std::sync::Arc::new(UiHub::default());
        let (_plain, _rx_p) = hub.register("anna", json!({"visible": true})).unwrap();
        assert!(matches!(hub.watch_stream(None, "anna", StreamCam::All), Err(StreamError::NotFound(_))), "no camera on anywhere");
        let (cam, mut rx) = hub.register("anna", json!({"cameras": ["Mikroskop", "Übersicht"]})).unwrap();
        let (bert, _rx_b) = hub.register("bert", json!({"cameras": ["Cam"]})).unwrap();
        // another station may watch bert's camera; by default anna gets her own tab
        let other = hub.watch_stream(Some(bert), "anna", StreamCam::All).unwrap();
        assert_eq!(other.client, bert);
        drop(other);
        assert_eq!(hub.camera_tabs("anna")[0]["client_id"].as_u64(), Some(cam), "own tab first");
        assert_eq!(hub.camera_tabs("anna").len(), 2);
        assert!(hub.watch_stream(Some(cam), "anna", StreamCam::One(2)).is_err(), "no camera 2");

        // first viewer of "all" starts it; a second viewer does not ask again
        let mut v1 = hub.watch_stream(None, "ANNA", StreamCam::All).unwrap();
        assert_eq!((v1.client, v1.cameras.len()), (cam, 2));
        let m = next_msg(&mut rx);
        assert_eq!((m["type"].as_str(), m["camera"].as_str(), m["on"].as_bool(), m["max_width"].as_u64()), (Some("stream"), Some("all"), Some(true), Some(STREAM_WIDTH_ALL as u64)), "{m}");
        let mut v2 = hub.watch_stream(Some(cam), "anna", StreamCam::All).unwrap();
        assert!(rx.try_recv().is_err());
        // a single camera is a stream of its own
        let mut one = hub.watch_stream(Some(cam), "anna", StreamCam::One(1)).unwrap();
        let m = next_msg(&mut rx);
        assert_eq!((m["camera"].as_u64(), m["max_width"].as_u64()), (Some(1), Some(STREAM_WIDTH_ONE as u64)), "{m}");

        // leases repeat "on" for every running stream of the tab
        hub.stream_lease(cam);
        let mut cams: Vec<String> = (0..2).map(|_| next_msg(&mut rx)["camera"].to_string()).collect();
        cams.sort();
        assert_eq!(cams, ["\"all\"", "1"]);
        assert!(rx.try_recv().is_err());

        // a frame reaches all viewers of its stream, only of its stream
        hub.stream_frame(cam, frame(StreamCam::All, 1)).unwrap();
        v1.rx.changed().await.unwrap();
        v2.rx.changed().await.unwrap();
        assert_eq!(v1.rx.borrow_and_update().as_deref(), Some(&[0xFF, 0xD8, 0xFF, 0xE0, 1][..]));
        assert_eq!(v2.rx.borrow_and_update().as_deref(), Some(&[0xFF, 0xD8, 0xFF, 0xE0, 1][..]));
        assert!(!one.rx.has_changed().unwrap());
        // too fast, not JPEG, nobody watching, wrong tab, unknown marker: dropped
        assert_eq!(hub.stream_frame(cam, frame(StreamCam::All, 2)), Err("zu schnell"));
        forget_gap(&hub);
        assert!(hub.stream_frame(cam, Bytes::from_static(b"\xFF\x89PNG\r\n\x1a\n")).is_err());
        assert_eq!(hub.stream_frame(cam, frame(StreamCam::One(0), 3)), Err("niemand sieht zu"));
        assert!(hub.stream_frame(bert, frame(StreamCam::All, 3)).is_err());
        assert!(hub.stream_frame(cam, Bytes::from(vec![7, 0xFF, 0xD8, 0xFF])).is_err());
        assert!(hub.stream_frame(cam, Bytes::from(vec![0xFF; WS_MESSAGE_MAX + 1])).is_err(), "too large");
        hub.stream_frame(cam, frame(StreamCam::One(1), 4)).unwrap();
        one.rx.changed().await.unwrap();
        assert!(!v1.rx.has_changed().unwrap());

        // last viewer gone: "off"
        drop(v2);
        assert!(rx.try_recv().is_err(), "one viewer left");
        drop(v1);
        let m = next_msg(&mut rx);
        assert_eq!((m["camera"].as_str(), m["on"].as_bool()), (Some("all"), Some(false)), "{m}");
        assert_eq!(hub.stream_frame(cam, frame(StreamCam::All, 5)), Err("niemand sieht zu"));

        // a state report with the same cameras changes nothing
        hub.update(cam, json!({"cameras": ["Mikroskop", "Übersicht"], "view": "orders"}));
        assert!(rx.try_recv().is_err());
        let mut all = hub.watch_stream(Some(cam), "anna", StreamCam::All).unwrap();
        next_msg(&mut rx);
        // other order of the cameras: camera 1 would now be another one, so every stream of
        // the tab ends (viewers see the closed channel) and the tab hears "off"
        hub.update(cam, json!({"cameras": ["Übersicht", "Mikroskop"]}));
        assert!(one.rx.changed().await.is_err());
        assert!(all.rx.changed().await.is_err());
        let mut offs: Vec<String> = (0..2).map(|_| { let m = next_msg(&mut rx); assert_eq!(m["on"], false); m["camera"].to_string() }).collect();
        offs.sort();
        assert_eq!(offs, ["\"all\"", "1"]);
        drop(one);
        drop(all);
        assert!(rx.try_recv().is_err(), "ended streams send no second off");
        assert!(hub.lock().streams.is_empty());
        // camera 1 switched off: no camera 1 any more
        hub.update(cam, json!({"cameras": ["Mikroskop"]}));
        assert!(hub.watch_stream(Some(cam), "anna", StreamCam::One(1)).is_err());
        // the tab goes: its streams end
        let mut v = hub.watch_stream(None, "anna", StreamCam::All).unwrap();
        next_msg(&mut rx);
        hub.unregister(cam);
        assert!(v.rx.changed().await.is_err());
        drop(v);
        assert!(hub.lock().streams.is_empty());
    }

    #[test]
    fn frame_mime_by_signature() {
        assert_eq!(frame_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(frame_mime(b"\x89PNG\r\n\x1a\n\0\0"), Some("image/png"));
        assert_eq!(frame_mime(b"\x89PNG"), None);
        assert_eq!(frame_mime(b"GIF89a"), None);
        assert_eq!(frame_mime(&[]), None);
    }
}
