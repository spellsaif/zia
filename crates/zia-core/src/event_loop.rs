//! Thread-local event loop state connecting JS ops to `compio`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::poll_fn;
use std::net::TcpListener as StdTcpListener;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Poll, Waker};
use std::time::Duration;

use compio::io::compat::AsyncStream;
use compio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use compio::tls::{TlsAcceptor, TlsConnector};
use compio::BufResult;
use lumen::embed::{Ctx, Value};

use crate::h2_server::{serve_h2_connection, TokioIo, H2_PREFACE};
use crate::http::{
    has_complete_headers, parse_http_request, poll_response_head, serialize_http_request,
    serialize_http_response_into, serialize_http_stream_head_into, ChunkDecoder, HeadPoll,
    HttpRequest, HttpResponse, ParsedResponseHead, StreamChunkDecoder, StreamChunkResult,
    MAX_BODY_BYTES, MAX_HEADER_BYTES,
};
use crate::promise::{HostValue, PromiseId, PromiseTable};
use crate::tls;
use crate::ws::{
    compute_accept_key, drive_ws_connection, generate_client_key, parse_upgrade_response,
    serialize_upgrade_response, WsEvent, WsId, WsOutMsg, WsSender,
};

/// Maximum concurrent accepted connections per worker isolate.
pub const MAX_CONNECTIONS_PER_WORKER: usize = 4096;
/// Maximum time an idle keep-alive connection waits for the next request to begin.
const IDLE_KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum time to receive a complete HTTP request header section once bytes arrive.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum time to finish receiving an HTTP request body after headers complete.
const BODY_READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum time allowed for an inbound or outbound TLS handshake.
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum time allowed for an outbound `fetch()` TCP connection attempt.
const FETCH_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum time allowed for an outbound `fetch()` request/response exchange.
const FETCH_RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
/// Upper bound on skipped `1xx` interim responses in a single `fetch()`.
const MAX_INTERIM_RESPONSES: usize = 8;

/// Worker-local RAII guard releasing an active connection slot on drop.
struct ConnectionGuard {
    active: Rc<Cell<usize>>,
}

impl ConnectionGuard {
    fn try_acquire(active: &Rc<Cell<usize>>, limit: usize) -> Option<Self> {
        let count = active.get();
        if count >= limit {
            return None;
        }
        active.set(count + 1);
        Some(Self {
            active: Rc::clone(active),
        })
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.active.set(self.active.get().saturating_sub(1));
    }
}

/// Monotonic, never-reused identifier for a scheduled timer (starts at 1).
pub type TimerId = u64;
/// Monotonic, never-reused identifier for a running HTTP server (starts at 1).
pub type ServerId = u64;
/// Monotonic, never-reused identifier for an in-flight HTTP request (starts at 1).
pub type HttpRequestId = u64;

/// A single chunk pushed from a JS `ReadableStream` to an HTTP connection task.
pub enum StreamChunk {
    Data(Vec<u8>),
    Close,
    Abort,
}

/// Single-threaded chunk queue connecting a JS `ReadableStream` response to a `compio` writer.
#[derive(Default)]
pub struct HttpStreamBody {
    chunks: RefCell<VecDeque<StreamChunk>>,
    waker: RefCell<Option<Waker>>,
    producer_waker: RefCell<Option<Waker>>,
    closed: Cell<bool>,
    cancelled: Cell<bool>,
}

impl HttpStreamBody {
    pub const MAX_CHUNK_BYTES: usize = 64 * 1024;

    pub fn push_chunk(&self, data: Vec<u8>) -> bool {
        if self.closed.get()
            || self.cancelled.get()
            || data.len() > Self::MAX_CHUNK_BYTES
            || !self.chunks.borrow().is_empty()
        {
            return false;
        }
        self.chunks.borrow_mut().push_back(StreamChunk::Data(data));
        if let Some(waker) = self.waker.borrow_mut().take() {
            waker.wake();
        }
        true
    }

    /// Wait for the consumer to take the previous chunk before accepting another.
    async fn push_chunk_wait(&self, data: Vec<u8>) -> bool {
        let mut data = Some(data);
        poll_fn(|cx| {
            if self.closed.get() || self.cancelled.get() {
                return Poll::Ready(false);
            }
            if self.chunks.borrow().is_empty() {
                return Poll::Ready(self.push_chunk(data.take().expect("chunk present")));
            }
            *self.producer_waker.borrow_mut() = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }

    pub fn close(&self) {
        if self.closed.replace(true) || self.cancelled.get() {
            return;
        }
        self.chunks.borrow_mut().push_back(StreamChunk::Close);
        if let Some(waker) = self.producer_waker.borrow_mut().take() {
            waker.wake();
        }
        if let Some(waker) = self.waker.borrow_mut().take() {
            waker.wake();
        }
    }

    pub fn abort(&self) {
        if self.cancelled.replace(true) {
            return;
        }
        self.closed.set(true);
        self.chunks.borrow_mut().clear();
        self.chunks.borrow_mut().push_back(StreamChunk::Abort);
        if let Some(waker) = self.producer_waker.borrow_mut().take() {
            waker.wake();
        }
        if let Some(waker) = self.waker.borrow_mut().take() {
            waker.wake();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.get()
    }

    pub async fn next_chunk(&self) -> StreamChunk {
        poll_fn(|cx| {
            let chunk = self.chunks.borrow_mut().pop_front();
            if let Some(chunk) = chunk {
                if let Some(waker) = self.producer_waker.borrow_mut().take() {
                    waker.wake();
                }
                Poll::Ready(chunk)
            } else if self.cancelled.get() {
                Poll::Ready(StreamChunk::Abort)
            } else if self.closed.get() {
                Poll::Ready(StreamChunk::Close)
            } else {
                *self.waker.borrow_mut() = Some(cx.waker().clone());
                Poll::Pending
            }
        })
        .await
    }
}

/// Reply delivered from JS back to either an HTTP/1.1 or HTTP/2 connection task.
pub enum HttpReply {
    /// Complete response serialized in one shot (hot path).
    Buffered(HttpResponse),
    /// Incremental chunked response driven by a JS `ReadableStream`.
    Stream {
        request_id: HttpRequestId,
        status: u16,
        status_text: String,
        headers: Vec<(String, String)>,
        body: Rc<HttpStreamBody>,
    },
    /// HTTP/1.1 101 Switching Protocols upgrade to an RFC 6455 WebSocket connection.
    WsUpgrade {
        ws_id: WsId,
        accept_key: String,
        sender: Rc<WsSender>,
    },
}

/// RAII guard that removes a stream from `EventLoopState::active_streams` and aborts it on exit.
pub struct ActiveStreamGuard {
    queue: Rc<CompletionQueue>,
    request_id: HttpRequestId,
    body: Rc<HttpStreamBody>,
}

impl ActiveStreamGuard {
    pub fn new(
        queue: Rc<CompletionQueue>,
        request_id: HttpRequestId,
        body: Rc<HttpStreamBody>,
    ) -> Self {
        Self {
            queue,
            request_id,
            body,
        }
    }
}

impl Drop for ActiveStreamGuard {
    fn drop(&mut self) {
        self.body.abort();
        self.queue
            .push_stream_event(CompletionEvent::ReleaseHttpStream {
                request_id: self.request_id,
            });
    }
}

/// Single-threaded oneshot slot carrying an [`HttpReply`] back to a `compio` connection task.
#[derive(Default)]
pub struct HttpReplySlot {
    reply: RefCell<Option<HttpReply>>,
    waker: RefCell<Option<Waker>>,
}

impl HttpReplySlot {
    pub fn send(&self, response: HttpResponse) {
        self.send_reply(HttpReply::Buffered(response));
    }

    pub fn send_reply(&self, reply: HttpReply) {
        *self.reply.borrow_mut() = Some(reply);
        if let Some(waker) = self.waker.borrow_mut().take() {
            waker.wake();
        }
    }

    /// Clears any stale response or waker before reusing this slot for the next
    /// sequential HTTP/1.1 request on the same connection.
    pub fn reset(&self) {
        *self.reply.borrow_mut() = None;
        *self.waker.borrow_mut() = None;
    }

    pub async fn wait_reply(&self) -> HttpReply {
        poll_fn(|cx| {
            if let Some(resp) = self.reply.borrow_mut().take() {
                Poll::Ready(resp)
            } else {
                *self.waker.borrow_mut() = Some(cx.waker().clone());
                Poll::Pending
            }
        })
        .await
    }

    pub async fn wait(&self) -> HttpResponse {
        match self.wait_reply().await {
            HttpReply::Buffered(resp) => resp,
            HttpReply::Stream {
                status,
                status_text,
                headers,
                ..
            } => HttpResponse {
                status,
                status_text,
                headers,
                body: Vec::new(),
            },
            HttpReply::WsUpgrade { .. } => HttpResponse::internal_error("unexpected ws upgrade"),
        }
    }
}

/// Active HTTP server registration held on the JS thread.
pub struct HttpServerEntry {
    pub base_url: String,
    pub handler: Value,
    pub closed: Rc<Cell<bool>>,
    pub accept_cancel: Rc<RefCell<Option<compio::runtime::CancelToken>>>,
}

/// A scheduled `setTimeout` / `setInterval` callback entry.
pub struct TimerEntry {
    pub callback: Value,
    pub args: Vec<Value>,
    pub repeat: Option<Duration>,
}

/// Pure-Rust command queued during JS execution and submitted to `compio` on the loop turn.
pub enum AsyncCommand {
    Sleep {
        id: TimerId,
        duration: Duration,
    },
    SettlePromiseAfter {
        id: PromiseId,
        duration: Duration,
        outcome: Result<HostValue, String>,
    },
    SendHttpChunk {
        id: PromiseId,
        body: Rc<HttpStreamBody>,
        chunk: Vec<u8>,
    },
    ReadFile {
        id: PromiseId,
        path: PathBuf,
    },
    ReadTextFile {
        id: PromiseId,
        path: PathBuf,
    },
    WriteFile {
        id: PromiseId,
        path: PathBuf,
        data: Vec<u8>,
    },
    Stat {
        id: PromiseId,
        path: PathBuf,
    },
    ServeHttp {
        server_id: ServerId,
        listener: StdTcpListener,
        closed: Rc<Cell<bool>>,
        accept_cancel: Rc<RefCell<Option<compio::runtime::CancelToken>>>,
        tls_acceptor: Option<TlsAcceptor>,
    },
    FetchHttp {
        id: PromiseId,
        addr: String,
        method: String,
        target: String,
        host_header: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        tls: Option<(TlsConnector, String)>,
        cancel: Rc<FetchCancel>,
    },
    FetchStream {
        id: PromiseId,
        addr: String,
        method: String,
        target: String,
        host_header: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        tls: Option<(TlsConnector, String)>,
        cancel: Rc<FetchCancel>,
        fetch_bodies: Rc<RefCell<HashMap<PromiseId, FetchBodyReader>>>,
        fetch_stream_cancels: Rc<RefCell<HashMap<PromiseId, Rc<FetchCancel>>>>,
    },
    FetchReadChunk {
        fetch_id: PromiseId,
        promise_id: PromiseId,
        fetch_bodies: Rc<RefCell<HashMap<PromiseId, FetchBodyReader>>>,
        fetch_stream_cancels: Rc<RefCell<HashMap<PromiseId, Rc<FetchCancel>>>>,
    },
    WsConnect {
        ws_id: WsId,
        addr: String,
        host_header: String,
        path: String,
        tls: Option<(TlsConnector, String)>,
        sender: Rc<WsSender>,
    },
}

enum FetchStreamKind {
    Tcp(compio::net::TcpStream),
    Tls(Box<compio::tls::TlsStream<compio::net::TcpStream>>),
}

impl FetchStreamKind {
    async fn read(&mut self, buf: Vec<u8>) -> BufResult<usize, Vec<u8>> {
        match self {
            Self::Tcp(s) => s.read(buf).await,
            Self::Tls(s) => s.read(buf).await,
        }
    }
}

enum FetchBodyMode {
    Chunked(StreamChunkDecoder),
    ContentLength(usize),
    Eof,
}

/// Opaque pull-based reader state for an open streaming `fetch()` response body.
pub struct FetchBodyReader {
    stream: FetchStreamKind,
    raw: Vec<u8>,
    scratch: Vec<u8>,
    eof: bool,
    mode: FetchBodyMode,
    cancel: Rc<FetchCancel>,
}

/// Cooperative cancellation handle for an in-flight `fetch()` task on the thread-local loop.
#[derive(Default)]
pub struct FetchCancel {
    aborted: Cell<bool>,
    token: RefCell<Option<compio::runtime::CancelToken>>,
}

impl FetchCancel {
    fn cancel(&self) {
        self.aborted.set(true);
        if let Some(token) = self.token.borrow_mut().take() {
            token.cancel();
        }
    }
}

/// Event delivered back to the JS thread when a `compio` future completes.
pub enum CompletionEvent {
    FireTimer {
        id: TimerId,
    },
    SettlePromise {
        id: PromiseId,
        outcome: Result<HostValue, String>,
    },
    HandleHttpRequest {
        server_id: ServerId,
        request: HttpRequest,
        reply: Rc<HttpReplySlot>,
    },
    WsEvent {
        ws_id: WsId,
        event: WsEvent,
    },
    ReleaseHttpStream {
        request_id: HttpRequestId,
    },
    ShutdownRequested,
    DrainComplete,
}

/// RAII guard tracking an in-flight HTTP request until its response finishes flushing.
pub struct ActiveRequestGuard {
    counter: Rc<Cell<usize>>,
    drain_waker: Rc<RefCell<Option<Waker>>>,
}

impl Drop for ActiveRequestGuard {
    fn drop(&mut self) {
        let next = self.counter.get().saturating_sub(1);
        self.counter.set(next);
        if next == 0 {
            if let Some(waker) = self.drain_waker.borrow_mut().take() {
                waker.wake();
            }
        }
    }
}

/// Thread-local completion queue shared between spawned `compio` futures and the loop driver.
#[derive(Default)]
pub struct CompletionQueue {
    events: RefCell<VecDeque<CompletionEvent>>,
    waker: RefCell<Option<Waker>>,
    in_flight: Cell<usize>,
    active_requests: Rc<Cell<usize>>,
    drain_waker: Rc<RefCell<Option<Waker>>>,
    next_drain_waiter_id: Cell<u64>,
    drain_start_wakers: RefCell<HashMap<u64, Waker>>,
    draining: Cell<bool>,
}

impl CompletionQueue {
    pub fn mark_spawned(&self) {
        self.in_flight.set(self.in_flight.get() + 1);
    }

    pub fn has_in_flight_or_ready(&self) -> bool {
        self.in_flight.get() > 0 || !self.events.borrow().is_empty()
    }

    pub fn begin_request(&self) -> ActiveRequestGuard {
        self.active_requests.set(self.active_requests.get() + 1);
        ActiveRequestGuard {
            counter: Rc::clone(&self.active_requests),
            drain_waker: Rc::clone(&self.drain_waker),
        }
    }

    pub fn active_requests(&self) -> usize {
        self.active_requests.get()
    }

    pub fn set_draining(&self, draining: bool) {
        self.draining.set(draining);
        if draining {
            let wakers = std::mem::take(&mut *self.drain_start_wakers.borrow_mut());
            for (_, waker) in wakers {
                waker.wake();
            }
        }
    }

    pub fn is_draining(&self) -> bool {
        self.draining.get()
    }

    pub async fn wait_until_drained(&self) {
        poll_fn(|cx| {
            if self.active_requests.get() == 0 {
                Poll::Ready(())
            } else {
                *self.drain_waker.borrow_mut() = Some(cx.waker().clone());
                Poll::Pending
            }
        })
        .await;
    }

    pub async fn wait_for_draining(&self) {
        struct WaiterGuard<'a> {
            queue: &'a CompletionQueue,
            id: u64,
        }
        impl Drop for WaiterGuard<'_> {
            fn drop(&mut self) {
                self.queue.drain_start_wakers.borrow_mut().remove(&self.id);
            }
        }
        let id = self.next_drain_waiter_id.get().wrapping_add(1);
        self.next_drain_waiter_id.set(id);
        let _guard = WaiterGuard { queue: self, id };
        poll_fn(|cx| {
            if self.draining.get() {
                Poll::Ready(())
            } else {
                self.drain_start_wakers
                    .borrow_mut()
                    .insert(id, cx.waker().clone());
                Poll::Pending
            }
        })
        .await;
    }

    pub fn push(&self, event: CompletionEvent) {
        self.in_flight.set(self.in_flight.get().saturating_sub(1));
        self.events.borrow_mut().push_back(event);
        if let Some(waker) = self.waker.borrow_mut().take() {
            waker.wake();
        }
    }

    /// Enqueues a recurring event (e.g. an incoming HTTP request from an accept loop)
    /// without decrementing the one-shot `in_flight` counter.
    pub fn push_stream_event(&self, event: CompletionEvent) {
        self.events.borrow_mut().push_back(event);
        if let Some(waker) = self.waker.borrow_mut().take() {
            waker.wake();
        }
    }

    pub fn pop(&self) -> Option<CompletionEvent> {
        self.events.borrow_mut().pop_front()
    }

    pub async fn wait_for_event(&self) {
        poll_fn(|cx| {
            if !self.events.borrow().is_empty() {
                Poll::Ready(())
            } else {
                *self.waker.borrow_mut() = Some(cx.waker().clone());
                Poll::Pending
            }
        })
        .await;
    }
}

struct PendingHttpRequest {
    slot: Rc<HttpReplySlot>,
    headers: Option<Vec<(String, String)>>,
}

/// Thread-local timer registry, HTTP servers, and pending `compio` commands stored in `OpState`.
#[derive(Default)]
pub struct EventLoopState {
    next_timer_id: TimerId,
    next_server_id: ServerId,
    next_request_id: HttpRequestId,
    next_ws_id: WsId,
    timers: HashMap<TimerId, TimerEntry>,
    servers: HashMap<ServerId, HttpServerEntry>,
    pending_replies: HashMap<HttpRequestId, PendingHttpRequest>,
    active_streams: HashMap<HttpRequestId, Rc<HttpStreamBody>>,
    ws_senders: HashMap<WsId, Rc<WsSender>>,
    promise_io_bytes: HashMap<PromiseId, usize>,
    fetch_cancels: HashMap<PromiseId, Rc<FetchCancel>>,
    fetch_bodies: Rc<RefCell<HashMap<PromiseId, FetchBodyReader>>>,
    fetch_stream_cancels: Rc<RefCell<HashMap<PromiseId, Rc<FetchCancel>>>>,
    tls_client_config: Option<Arc<rustls::ClientConfig>>,
    commands: VecDeque<AsyncCommand>,
}

impl EventLoopState {
    pub fn set_tls_client_config(&mut self, config: Arc<rustls::ClientConfig>) {
        self.tls_client_config = Some(config);
    }

    pub fn tls_client_config(&self) -> Arc<rustls::ClientConfig> {
        self.tls_client_config
            .as_ref()
            .map(Arc::clone)
            .unwrap_or_else(tls::default_client_config)
    }

    pub fn track_promise_io_bytes(&mut self, id: PromiseId, bytes: usize) {
        self.promise_io_bytes.insert(id, bytes);
    }

    pub fn take_promise_io_bytes(&mut self, id: PromiseId) -> usize {
        self.promise_io_bytes.remove(&id).unwrap_or(0)
    }

    pub fn take_fetch_cancel(&mut self, id: PromiseId) -> Option<Rc<FetchCancel>> {
        self.fetch_cancels.remove(&id)
    }
    pub fn schedule_timer(
        &mut self,
        callback: Value,
        args: Vec<Value>,
        delay: Duration,
        repeat: Option<Duration>,
    ) -> TimerId {
        self.next_timer_id += 1;
        let id = self.next_timer_id;
        self.timers.insert(
            id,
            TimerEntry {
                callback,
                args,
                repeat,
            },
        );
        self.commands.push_back(AsyncCommand::Sleep {
            id,
            duration: delay,
        });
        id
    }

    pub fn cancel_timer(&mut self, id: TimerId) -> bool {
        self.timers.remove(&id).is_some()
    }

    pub fn register_http_server(
        &mut self,
        base_url: String,
        handler: Value,
        listener: StdTcpListener,
        tls_acceptor: Option<TlsAcceptor>,
    ) -> ServerId {
        self.next_server_id += 1;
        let server_id = self.next_server_id;
        let closed = Rc::new(Cell::new(false));
        let accept_cancel = Rc::new(RefCell::new(None));
        self.servers.insert(
            server_id,
            HttpServerEntry {
                base_url,
                handler,
                closed: Rc::clone(&closed),
                accept_cancel: Rc::clone(&accept_cancel),
            },
        );
        self.commands.push_back(AsyncCommand::ServeHttp {
            server_id,
            listener,
            closed,
            accept_cancel,
            tls_acceptor,
        });
        server_id
    }

    pub fn close_http_server(&mut self, id: ServerId) -> bool {
        if let Some(entry) = self.servers.remove(&id) {
            entry.closed.set(true);
            if let Some(token) = entry.accept_cancel.borrow_mut().take() {
                token.cancel();
            }
            true
        } else {
            false
        }
    }

    pub fn close_all_servers(&mut self) {
        let entries: Vec<_> = self.servers.drain().map(|(_, e)| e).collect();
        for entry in entries {
            entry.closed.set(true);
            if let Some(token) = entry.accept_cancel.borrow_mut().take() {
                token.cancel();
            }
        }
    }

    pub fn close_all_ws(&self) -> bool {
        let mut any = false;
        for sender in self.ws_senders.values() {
            any |= sender.send(WsOutMsg::Close {
                code: 1001,
                reason: "Server shutting down".to_string(),
            });
        }
        any
    }

    pub fn get_server(&self, id: ServerId) -> Option<(String, Value)> {
        self.servers
            .get(&id)
            .map(|e| (e.base_url.clone(), e.handler.clone()))
    }

    pub fn insert_http_reply(
        &mut self,
        slot: Rc<HttpReplySlot>,
        headers: Vec<(String, String)>,
    ) -> HttpRequestId {
        self.next_request_id += 1;
        let id = self.next_request_id;
        let headers = if headers.is_empty() {
            None
        } else {
            Some(headers)
        };
        self.pending_replies
            .insert(id, PendingHttpRequest { slot, headers });
        id
    }

    pub fn take_http_reply(&mut self, id: HttpRequestId) -> Option<Rc<HttpReplySlot>> {
        self.pending_replies.remove(&id).map(|p| p.slot)
    }

    pub fn take_http_request_headers(
        &mut self,
        id: HttpRequestId,
    ) -> Option<Vec<(String, String)>> {
        self.pending_replies
            .get_mut(&id)
            .and_then(|p| p.headers.take())
    }

    pub fn queue_command(&mut self, cmd: AsyncCommand) {
        self.commands.push_back(cmd);
    }

    pub fn drain_commands(&mut self) -> VecDeque<AsyncCommand> {
        std::mem::take(&mut self.commands)
    }

    pub fn has_commands(&self) -> bool {
        !self.commands.is_empty()
    }

    pub fn has_timers(&self) -> bool {
        !self.timers.is_empty()
    }

    pub fn has_servers(&self) -> bool {
        !self.servers.is_empty()
    }

    pub fn take_timer(&mut self, id: TimerId) -> Option<TimerEntry> {
        self.timers.remove(&id)
    }

    pub fn has_ws(&self) -> bool {
        !self.ws_senders.is_empty()
    }

    pub fn remove_ws_sender(&mut self, id: WsId) {
        self.ws_senders.remove(&id);
    }

    pub fn remove_active_stream(&mut self, id: HttpRequestId) {
        self.active_streams.remove(&id);
    }

    pub fn reinsert_timer(&mut self, id: TimerId, entry: TimerEntry) {
        self.timers.insert(id, entry);
    }
}

/// Internal JS bridge function stored in `OpState` that turns incoming HTTP requests
/// into Web `Request` objects and invokes the user's `Zia.serve` handler.
pub struct HttpDispatcher(pub Value);

/// Internal JS bridge function stored in `OpState` that dispatches WebSocket events.
pub struct WsDispatcher(pub Value);

async fn serve_connection<S: AsyncRead + AsyncWrite + Unpin + crate::ws::IntoWsHalves + 'static>(
    mut stream: S,
    server_id: ServerId,
    queue: Rc<CompletionQueue>,
    mut pending: Vec<u8>,
    needs_flush: bool,
) {
    let mut scratch = vec![0u8; 8192];
    let mut wire = Vec::<u8>::with_capacity(256);
    let mut cursor = 0usize;
    let reply = Rc::new(HttpReplySlot::default());

    loop {
        let parsed = match parse_http_request(&pending[cursor..]) {
            Ok(Some((req, consumed))) => {
                cursor += consumed;
                if cursor == pending.len() {
                    pending.clear();
                    cursor = 0;
                } else if cursor >= 4096 {
                    pending.drain(..cursor);
                    cursor = 0;
                }
                req
            }
            Ok(None) => {
                if cursor > 0 {
                    pending.drain(..cursor);
                    cursor = 0;
                }
                let deadline = if pending.is_empty() {
                    IDLE_KEEPALIVE_TIMEOUT
                } else if has_complete_headers(&pending) {
                    BODY_READ_TIMEOUT
                } else {
                    HEADER_READ_TIMEOUT
                };
                scratch.clear();
                scratch.resize(8192, 0);
                let Ok(BufResult(res, buf)) =
                    compio::time::timeout(deadline, stream.read(scratch)).await
                else {
                    let _ = stream.shutdown().await;
                    return;
                };
                scratch = buf;
                match res {
                    Ok(0) | Err(_) => return,
                    Ok(n) => {
                        pending.extend_from_slice(&scratch[..n]);
                        continue;
                    }
                }
            }
            Err(err_msg) => {
                let resp = if err_msg.contains("body exceeds maximum allowed size") {
                    HttpResponse {
                        status: 413,
                        status_text: "Payload Too Large".to_string(),
                        headers: vec![(
                            "content-type".to_string(),
                            "text/plain; charset=utf-8".to_string(),
                        )],
                        body: err_msg.into_bytes(),
                    }
                } else {
                    HttpResponse::bad_request(err_msg)
                };
                serialize_http_response_into(&mut wire, &resp, false);
                let _ = stream.write_all(wire).await;
                if needs_flush {
                    let _ = stream.flush().await;
                }
                let _ = stream.shutdown().await;
                return;
            }
        };

        let req_guard = queue.begin_request();
        let head_request = parsed.method == "HEAD";
        let keep_alive = parsed.keep_alive && !queue.is_draining();
        reply.reset();
        queue.push_stream_event(CompletionEvent::HandleHttpRequest {
            server_id,
            request: parsed,
            reply: Rc::clone(&reply),
        });

        match reply.wait_reply().await {
            HttpReply::Buffered(response) => {
                let keep_alive = keep_alive && !queue.is_draining();
                crate::http::serialize_response(&mut wire, &response, keep_alive, head_request);
                let BufResult(write_res, buf) = stream.write_all(wire).await;
                wire = buf;
                if wire.capacity() > 64 * 1024 {
                    wire = Vec::with_capacity(256);
                }
                if write_res.is_err() || (needs_flush && stream.flush().await.is_err()) {
                    return;
                }
                if !keep_alive {
                    let _ = stream.shutdown().await;
                    return;
                }
            }
            HttpReply::Stream {
                request_id,
                status,
                status_text,
                headers,
                body,
            } => {
                let _stream_guard =
                    ActiveStreamGuard::new(Rc::clone(&queue), request_id, Rc::clone(&body));
                let keep_alive = keep_alive && !queue.is_draining();
                if head_request
                    || crate::http::no_content(status)
                    || !crate::http::valid_head(&status_text, &headers)
                {
                    body.abort();
                    let response = HttpResponse {
                        status,
                        status_text,
                        headers,
                        body: Vec::new(),
                    };
                    crate::http::serialize_response(&mut wire, &response, keep_alive, head_request);
                    let BufResult(result, buf) = stream.write_all(wire).await;
                    wire = buf;
                    if result.is_err() || stream.flush().await.is_err() || !keep_alive {
                        return;
                    }
                    continue;
                }
                serialize_http_stream_head_into(
                    &mut wire,
                    status,
                    &status_text,
                    &headers,
                    keep_alive,
                );
                let BufResult(head_res, buf) = stream.write_all(wire).await;
                wire = buf;
                if head_res.is_err() || stream.flush().await.is_err() {
                    body.abort();
                    return;
                }
                loop {
                    match body.next_chunk().await {
                        StreamChunk::Data(chunk) => {
                            if chunk.is_empty() {
                                continue;
                            }
                            wire.clear();
                            wire.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
                            wire.extend_from_slice(&chunk);
                            wire.extend_from_slice(b"\r\n");
                            let BufResult(write_res, buf) = stream.write_all(wire).await;
                            wire = buf;
                            if write_res.is_err() || stream.flush().await.is_err() {
                                body.abort();
                                return;
                            }
                        }
                        StreamChunk::Close => {
                            let BufResult(end_res, _) = stream.write_all(b"0\r\n\r\n").await;
                            if end_res.is_err() || stream.flush().await.is_err() {
                                return;
                            }
                            break;
                        }
                        StreamChunk::Abort => {
                            let _ = stream.shutdown().await;
                            return;
                        }
                    }
                }
                if wire.capacity() > 64 * 1024 {
                    wire = Vec::with_capacity(256);
                }
                if !keep_alive {
                    let _ = stream.shutdown().await;
                    return;
                }
            }
            HttpReply::WsUpgrade {
                ws_id,
                accept_key,
                sender,
            } => {
                let upgrade_bytes = serialize_upgrade_response(&accept_key);
                let BufResult(write_res, _) = stream.write_all(upgrade_bytes).await;
                if write_res.is_err() || stream.flush().await.is_err() {
                    queue.push_stream_event(CompletionEvent::WsEvent {
                        ws_id,
                        event: WsEvent::Close {
                            code: 1006,
                            reason: "Failed to write WebSocket upgrade response".to_string(),
                            was_clean: false,
                        },
                    });
                    return;
                }
                let leftover = if cursor > 0 {
                    pending.drain(..cursor);
                    pending
                } else {
                    pending
                };
                queue.push_stream_event(CompletionEvent::WsEvent {
                    ws_id,
                    event: WsEvent::Open,
                });
                drop(req_guard);
                drive_ws_connection(ws_id, stream, leftover, false, sender, queue, false).await;
                return;
            }
        }
    }
}

async fn dispatch_plaintext_connection(
    mut stream: compio::net::TcpStream,
    server_id: ServerId,
    queue: Rc<CompletionQueue>,
) {
    let mut pending = Vec::<u8>::with_capacity(8192);
    let mut scratch = vec![0u8; 8192];

    while pending.len() < H2_PREFACE.len() {
        scratch.clear();
        scratch.resize(8192, 0);
        let Ok(BufResult(res, buf)) =
            compio::time::timeout(HEADER_READ_TIMEOUT, stream.read(scratch)).await
        else {
            let _ = stream.shutdown().await;
            return;
        };
        scratch = buf;
        match res {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                pending.extend_from_slice(&scratch[..n]);
                let check_len = pending.len().min(H2_PREFACE.len());
                if pending[..check_len] != H2_PREFACE[..check_len] {
                    // Not an HTTP/2 preface; immediately fall back to HTTP/1.1 with zero extra reads.
                    serve_connection(stream, server_id, queue, pending, false).await;
                    return;
                }
            }
        }
    }

    if pending.starts_with(H2_PREFACE) {
        let io = TokioIo::with_prefix(Box::pin(AsyncStream::new(stream)), pending);
        serve_h2_connection(io, server_id, queue).await;
    } else {
        serve_connection(stream, server_id, queue, pending, false).await;
    }
}

/// Spawns a queued [`AsyncCommand`] onto the thread-local `compio` runtime.
pub fn spawn_command(
    io_rt: &compio::runtime::Runtime,
    cmd: AsyncCommand,
    queue: &Rc<CompletionQueue>,
) {
    queue.mark_spawned();
    let queue = Rc::clone(queue);
    match cmd {
        AsyncCommand::Sleep { id, duration } => {
            io_rt
                .spawn(async move {
                    if !duration.is_zero() {
                        compio::time::sleep(duration).await;
                    }
                    queue.push(CompletionEvent::FireTimer { id });
                })
                .detach();
        }
        AsyncCommand::SettlePromiseAfter {
            id,
            duration,
            outcome,
        } => {
            io_rt
                .spawn(async move {
                    if !duration.is_zero() {
                        compio::time::sleep(duration).await;
                    }
                    queue.push(CompletionEvent::SettlePromise { id, outcome });
                })
                .detach();
        }
        AsyncCommand::SendHttpChunk { id, body, chunk } => {
            io_rt
                .spawn(async move {
                    let accepted = body.push_chunk_wait(chunk).await;
                    queue.push(CompletionEvent::SettlePromise {
                        id,
                        outcome: Ok(HostValue::Bool(accepted)),
                    });
                })
                .detach();
        }
        AsyncCommand::ReadFile { id, path } => {
            io_rt
                .spawn(async move {
                    let outcome = compio::fs::read(&path)
                        .await
                        .map(HostValue::Bytes)
                        .map_err(|err| format!("failed to read '{}': {err}", path.display()));
                    queue.push(CompletionEvent::SettlePromise { id, outcome });
                })
                .detach();
        }
        AsyncCommand::ReadTextFile { id, path } => {
            io_rt
                .spawn(async move {
                    let outcome = match compio::fs::read(&path).await {
                        Ok(bytes) => String::from_utf8(bytes).map(HostValue::Str).map_err(|err| {
                            format!("failed to decode UTF-8 in '{}': {err}", path.display())
                        }),
                        Err(err) => Err(format!("failed to read '{}': {err}", path.display())),
                    };
                    queue.push(CompletionEvent::SettlePromise { id, outcome });
                })
                .detach();
        }
        AsyncCommand::WriteFile { id, path, data } => {
            io_rt
                .spawn(async move {
                    let outcome = compio::fs::write(&path, data)
                        .await
                        .0
                        .map(|()| HostValue::Undefined)
                        .map_err(|err| format!("failed to write '{}': {err}", path.display()));
                    queue.push(CompletionEvent::SettlePromise { id, outcome });
                })
                .detach();
        }
        AsyncCommand::Stat { id, path } => {
            io_rt
                .spawn(async move {
                    let outcome = compio::fs::metadata(&path)
                        .await
                        .map(|meta| {
                            HostValue::Object(vec![
                                ("size".to_string(), HostValue::Num(meta.len() as f64)),
                                ("isFile".to_string(), HostValue::Bool(meta.is_file())),
                                ("isDir".to_string(), HostValue::Bool(meta.is_dir())),
                                ("isSymlink".to_string(), HostValue::Bool(meta.is_symlink())),
                            ])
                        })
                        .map_err(|err| format!("failed to stat '{}': {err}", path.display()));
                    queue.push(CompletionEvent::SettlePromise { id, outcome });
                })
                .detach();
        }
        AsyncCommand::ServeHttp {
            server_id,
            listener,
            closed,
            accept_cancel,
            tls_acceptor,
        } => {
            io_rt
                .spawn(async move {
                    use compio::runtime::FutureExt as _;
                    let Ok(tcp_listener) = compio::net::TcpListener::from_std(listener) else {
                        return;
                    };
                    let active_conns = Rc::new(Cell::new(0usize));
                    while !closed.get() {
                        let token = compio::runtime::CancelToken::new();
                        *accept_cancel.borrow_mut() = Some(token.clone());
                        if closed.get() {
                            break;
                        }
                        match tcp_listener.accept().with_cancel(token).await {
                            Ok((stream, _peer)) => {
                                if closed.get() {
                                    break;
                                }
                                let Some(_conn_guard) = ConnectionGuard::try_acquire(
                                    &active_conns,
                                    MAX_CONNECTIONS_PER_WORKER,
                                ) else {
                                    drop(stream);
                                    continue;
                                };
                                let q = Rc::clone(&queue);
                                let acceptor = tls_acceptor.clone();
                                compio::runtime::spawn(async move {
                                    let _conn_guard = _conn_guard;
                                    if let Some(acceptor) = acceptor {
                                        let Ok(Ok(tls_stream)) = compio::time::timeout(
                                            TLS_HANDSHAKE_TIMEOUT,
                                            acceptor.accept(stream),
                                        )
                                        .await
                                        else {
                                            return;
                                        };
                                        if tls_stream.negotiated_alpn().as_deref()
                                            == Some(b"h2".as_slice())
                                        {
                                            serve_h2_connection(
                                                TokioIo::new(tls_stream),
                                                server_id,
                                                q,
                                            )
                                            .await;
                                        } else {
                                            serve_connection(
                                                tls_stream,
                                                server_id,
                                                q,
                                                Vec::new(),
                                                true,
                                            )
                                            .await;
                                        }
                                    } else {
                                        dispatch_plaintext_connection(stream, server_id, q).await;
                                    }
                                })
                                .detach();
                            }
                            Err(_) => break,
                        }
                    }
                })
                .detach();
        }
        AsyncCommand::FetchHttp {
            id,
            addr,
            method,
            target,
            host_header,
            headers,
            body,
            tls,
            cancel,
        } => {
            if cancel.aborted.get() {
                queue.push(CompletionEvent::SettlePromise {
                    id,
                    outcome: Err("The operation was aborted.".to_string()),
                });
                return;
            }
            io_rt
                .spawn(async move {
                    use compio::runtime::FutureExt as _;
                    if cancel.aborted.get() {
                        queue.push(CompletionEvent::SettlePromise {
                            id,
                            outcome: Err("The operation was aborted.".to_string()),
                        });
                        return;
                    }
                    let token = compio::runtime::CancelToken::new();
                    *cancel.token.borrow_mut() = Some(token.clone());
                    let outcome =
                        run_http_fetch(addr, &method, &target, &host_header, &headers, &body, tls)
                            .with_cancel(token)
                            .await;
                    cancel.token.borrow_mut().take();
                    let outcome = if cancel.aborted.get() {
                        Err("The operation was aborted.".to_string())
                    } else {
                        outcome
                    };
                    queue.push(CompletionEvent::SettlePromise { id, outcome });
                })
                .detach();
        }
        AsyncCommand::FetchStream {
            id,
            addr,
            method,
            target,
            host_header,
            headers,
            body,
            tls,
            cancel,
            fetch_bodies,
            fetch_stream_cancels,
        } => {
            if cancel.aborted.get() {
                queue.push(CompletionEvent::SettlePromise {
                    id,
                    outcome: Err("The operation was aborted.".to_string()),
                });
                return;
            }
            io_rt
                .spawn(async move {
                    use compio::runtime::FutureExt as _;
                    if cancel.aborted.get() {
                        queue.push(CompletionEvent::SettlePromise {
                            id,
                            outcome: Err("The operation was aborted.".to_string()),
                        });
                        return;
                    }
                    let token = compio::runtime::CancelToken::new();
                    *cancel.token.borrow_mut() = Some(token.clone());
                    let outcome = run_http_fetch_stream(
                        id,
                        addr,
                        &method,
                        &target,
                        &host_header,
                        &headers,
                        &body,
                        tls,
                        Rc::clone(&cancel),
                        &fetch_bodies,
                        &fetch_stream_cancels,
                    )
                    .with_cancel(token)
                    .await;
                    cancel.token.borrow_mut().take();
                    let outcome = if cancel.aborted.get() {
                        fetch_bodies.borrow_mut().remove(&id);
                        fetch_stream_cancels.borrow_mut().remove(&id);
                        Err("The operation was aborted.".to_string())
                    } else {
                        outcome
                    };
                    queue.push(CompletionEvent::SettlePromise { id, outcome });
                })
                .detach();
        }
        AsyncCommand::FetchReadChunk {
            fetch_id,
            promise_id,
            fetch_bodies,
            fetch_stream_cancels,
        } => {
            io_rt
                .spawn(async move {
                    use compio::runtime::FutureExt as _;
                    let Some(mut reader) = fetch_bodies.borrow_mut().remove(&fetch_id) else {
                        let aborted = fetch_stream_cancels
                            .borrow_mut()
                            .remove(&fetch_id)
                            .is_some_and(|c| c.aborted.get());
                        let outcome = if aborted {
                            Err("The operation was aborted.".to_string())
                        } else {
                            Ok(HostValue::Null)
                        };
                        queue.push(CompletionEvent::SettlePromise {
                            id: promise_id,
                            outcome,
                        });
                        return;
                    };
                    if reader.cancel.aborted.get() {
                        fetch_stream_cancels.borrow_mut().remove(&fetch_id);
                        queue.push(CompletionEvent::SettlePromise {
                            id: promise_id,
                            outcome: Err("The operation was aborted.".to_string()),
                        });
                        return;
                    }
                    let token = compio::runtime::CancelToken::new();
                    *reader.cancel.token.borrow_mut() = Some(token.clone());
                    let read_res = compio::time::timeout(
                        FETCH_RESPONSE_TIMEOUT,
                        read_next_fetch_chunk(&mut reader),
                    )
                    .with_cancel(token)
                    .await;
                    reader.cancel.token.borrow_mut().take();

                    let outcome = if reader.cancel.aborted.get() {
                        fetch_stream_cancels.borrow_mut().remove(&fetch_id);
                        Err("The operation was aborted.".to_string())
                    } else {
                        match read_res {
                            Ok(Ok(Some(bytes))) => {
                                fetch_bodies.borrow_mut().insert(fetch_id, reader);
                                Ok(HostValue::Bytes(bytes))
                            }
                            Ok(Ok(None)) => {
                                fetch_stream_cancels.borrow_mut().remove(&fetch_id);
                                Ok(HostValue::Null)
                            }
                            Ok(Err(err)) => {
                                fetch_stream_cancels.borrow_mut().remove(&fetch_id);
                                Err(err)
                            }
                            Err(_) => {
                                fetch_stream_cancels.borrow_mut().remove(&fetch_id);
                                Err("fetch body read timed out".to_string())
                            }
                        }
                    };
                    queue.push(CompletionEvent::SettlePromise {
                        id: promise_id,
                        outcome,
                    });
                })
                .detach();
        }
        AsyncCommand::WsConnect {
            ws_id,
            addr,
            host_header,
            path,
            tls,
            sender,
        } => {
            io_rt
                .spawn(async move {
                    let emit_fail = |queue: &CompletionQueue, msg: String| {
                        queue.push_stream_event(CompletionEvent::WsEvent {
                            ws_id,
                            event: WsEvent::Error(msg.clone()),
                        });
                        queue.push(CompletionEvent::WsEvent {
                            ws_id,
                            event: WsEvent::Close {
                                code: 1006,
                                reason: msg,
                                was_clean: false,
                            },
                        });
                    };
                    let key = match if crate::http::valid_target(&host_header)
                        && crate::http::valid_target(&path)
                    {
                        generate_client_key()
                    } else {
                        Err("invalid WebSocket request target".to_string())
                    } {
                        Ok(k) => k,
                        Err(msg) => {
                            emit_fail(&queue, msg);
                            return;
                        }
                    };
                    let stream = match compio::time::timeout(
                        FETCH_CONNECT_TIMEOUT,
                        compio::net::TcpStream::connect(addr.as_str()),
                    )
                    .await
                    {
                        Ok(Ok(s)) => s,
                        Ok(Err(err)) => {
                            emit_fail(&queue, format!("WebSocket connect to {addr} failed: {err}"));
                            return;
                        }
                        Err(_) => {
                            emit_fail(&queue, format!("WebSocket connect to {addr} timed out"));
                            return;
                        }
                    };
                    if let Some((connector, domain)) = tls {
                        let tls_stream = match compio::time::timeout(
                            TLS_HANDSHAKE_TIMEOUT,
                            connector.connect(&domain, stream),
                        )
                        .await
                        {
                            Ok(Ok(s)) => s,
                            Ok(Err(err)) => {
                                emit_fail(
                                    &queue,
                                    format!("WebSocket TLS handshake failed for {domain}: {err}"),
                                );
                                return;
                            }
                            Err(_) => {
                                emit_fail(
                                    &queue,
                                    format!("WebSocket TLS handshake timed out for {domain}"),
                                );
                                return;
                            }
                        };
                        perform_ws_client_handshake(
                            ws_id,
                            tls_stream,
                            host_header,
                            path,
                            key,
                            sender,
                            queue,
                        )
                        .await;
                    } else {
                        perform_ws_client_handshake(
                            ws_id,
                            stream,
                            host_header,
                            path,
                            key,
                            sender,
                            queue,
                        )
                        .await;
                    }
                })
                .detach();
        }
    }
}

async fn perform_ws_client_handshake<
    S: AsyncRead + AsyncWrite + Unpin + crate::ws::IntoWsHalves,
>(
    ws_id: WsId,
    mut stream: S,
    host_header: String,
    path: String,
    key: String,
    sender: Rc<WsSender>,
    queue: Rc<CompletionQueue>,
) {
    let emit_fail = |queue: &CompletionQueue, msg: String| {
        queue.push_stream_event(CompletionEvent::WsEvent {
            ws_id,
            event: WsEvent::Error(msg.clone()),
        });
        queue.push(CompletionEvent::WsEvent {
            ws_id,
            event: WsEvent::Close {
                code: 1006,
                reason: msg,
                was_clean: false,
            },
        });
    };
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )
    .into_bytes();
    let BufResult(wres, _) = stream.write_all(req).await;
    if wres.is_err() || stream.flush().await.is_err() {
        emit_fail(&queue, "Failed to send WebSocket handshake".to_string());
        return;
    }

    let expected_accept = compute_accept_key(&key);
    let mut buf = Vec::<u8>::with_capacity(1024);
    let mut scratch = vec![0u8; 1024];
    let leftover = loop {
        scratch.clear();
        scratch.resize(1024, 0);
        let Ok(BufResult(rres, sbuf)) =
            compio::time::timeout(HEADER_READ_TIMEOUT, stream.read(scratch)).await
        else {
            emit_fail(&queue, "WebSocket handshake timed out".to_string());
            return;
        };
        scratch = sbuf;
        match rres {
            Ok(0) | Err(_) => {
                emit_fail(&queue, "WebSocket handshake EOF".to_string());
                return;
            }
            Ok(n) => {
                buf.extend_from_slice(&scratch[..n]);
                match parse_upgrade_response(&buf) {
                    Ok(Some((accept, consumed))) => {
                        if accept != expected_accept {
                            emit_fail(&queue, "Invalid Sec-WebSocket-Accept".to_string());
                            return;
                        }
                        buf.drain(..consumed);
                        break buf;
                    }
                    Ok(None) => continue,
                    Err(msg) => {
                        emit_fail(&queue, msg);
                        return;
                    }
                }
            }
        }
    };

    queue.push_stream_event(CompletionEvent::WsEvent {
        ws_id,
        event: WsEvent::Open,
    });
    drive_ws_connection(ws_id, stream, leftover, true, sender, queue, true).await;
}

async fn exchange_http<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    req_bytes: Vec<u8>,
    head_request: bool,
) -> Result<HostValue, String> {
    let BufResult(write_res, _) = stream.write_all(req_bytes).await;
    write_res.map_err(|err| format!("fetch write failed: {err}"))?;
    stream
        .flush()
        .await
        .map_err(|err| format!("fetch flush failed: {err}"))?;

    let mut raw = Vec::new();
    let mut scratch = vec![0u8; 8192];
    let mut head = None;
    let mut interim_count = 0usize;
    let mut eof = false;

    let final_head = loop {
        loop {
            match poll_response_head(&raw, eof)? {
                HeadPoll::NeedMore => break,
                HeadPoll::Interim(consumed) => {
                    interim_count += 1;
                    if interim_count > MAX_INTERIM_RESPONSES {
                        return Err("too many interim HTTP responses".to_string());
                    }
                    raw.drain(..consumed);
                }
                HeadPoll::Final(parsed) => {
                    head = Some(parsed);
                    break;
                }
            }
        }
        if let Some(parsed) = head.take() {
            break parsed;
        }
        if eof {
            return Err("incomplete HTTP response headers".to_string());
        }
        scratch.clear();
        scratch.resize(8192, 0);
        let BufResult(read_res, buf) = stream.read(scratch).await;
        scratch = buf;
        match read_res {
            Ok(0) => eof = true,
            Ok(n) => {
                raw.extend_from_slice(&scratch[..n]);
            }
            Err(err) => return Err(format!("fetch read failed: {err}")),
        }
    };

    if head_request || crate::http::no_content(final_head.status) {
        return Ok(HostValue::Object(vec![
            (
                "status".to_string(),
                HostValue::Num(final_head.status as f64),
            ),
            (
                "statusText".to_string(),
                HostValue::Str(final_head.status_text),
            ),
            (
                "headers".to_string(),
                HostValue::HeaderPairs(final_head.headers),
            ),
            ("body".to_string(), HostValue::Bytes(Vec::new())),
        ]));
    }

    if final_head
        .content_length
        .is_some_and(|len| len > MAX_BODY_BYTES)
    {
        return Err("response body exceeds maximum allowed size".to_string());
    }

    // Reuse `raw` directly for the body to avoid a second full-body allocation.
    raw.drain(..final_head.header_bytes);

    let body = if final_head.is_chunked {
        let mut decoder = ChunkDecoder::default();
        loop {
            if let Some(decoded) = decoder.poll(&raw, eof)? {
                break decoded;
            }
            if eof {
                return Err("incomplete chunked response".to_string());
            }
            scratch.clear();
            scratch.resize(8192, 0);
            let BufResult(read_res, buf) = stream.read(scratch).await;
            scratch = buf;
            match read_res {
                Ok(0) => eof = true,
                Ok(n) => {
                    if raw.len().saturating_add(n) > MAX_BODY_BYTES + MAX_HEADER_BYTES {
                        return Err("fetch response exceeds maximum allowed size".to_string());
                    }
                    raw.extend_from_slice(&scratch[..n]);
                }
                Err(err) => return Err(format!("fetch read failed: {err}")),
            }
        }
    } else if let Some(expected_len) = final_head.content_length {
        while raw.len() < expected_len {
            if eof {
                return Err("truncated HTTP response body".to_string());
            }
            scratch.clear();
            scratch.resize(8192, 0);
            let BufResult(read_res, buf) = stream.read(scratch).await;
            scratch = buf;
            match read_res {
                Ok(0) => eof = true,
                Ok(n) => raw.extend_from_slice(&scratch[..n]),
                Err(err) => return Err(format!("fetch read failed: {err}")),
            }
        }
        raw.truncate(expected_len);
        raw
    } else {
        if raw.len() > MAX_BODY_BYTES {
            return Err("response body exceeds maximum allowed size".to_string());
        }
        while !eof {
            scratch.clear();
            scratch.resize(8192, 0);
            let BufResult(read_res, buf) = stream.read(scratch).await;
            scratch = buf;
            match read_res {
                Ok(0) => eof = true,
                Ok(n) => {
                    if raw.len().saturating_add(n) > MAX_BODY_BYTES {
                        return Err("response body exceeds maximum allowed size".to_string());
                    }
                    raw.extend_from_slice(&scratch[..n]);
                }
                Err(err) => return Err(format!("fetch read failed: {err}")),
            }
        }
        raw
    };

    Ok(HostValue::Object(vec![
        (
            "status".to_string(),
            HostValue::Num(final_head.status as f64),
        ),
        (
            "statusText".to_string(),
            HostValue::Str(final_head.status_text),
        ),
        (
            "headers".to_string(),
            HostValue::HeaderPairs(final_head.headers),
        ),
        ("body".to_string(), HostValue::Bytes(body)),
    ]))
}

async fn run_http_fetch(
    addr: String,
    method: &str,
    target: &str,
    host_header: &str,
    headers: &[(String, String)],
    body: &[u8],
    tls: Option<(TlsConnector, String)>,
) -> Result<HostValue, String> {
    let req_bytes = serialize_http_request(method, target, host_header, headers, body);
    if req_bytes.is_empty() {
        return Err("invalid HTTP request fields".into());
    }
    let stream = compio::time::timeout(
        FETCH_CONNECT_TIMEOUT,
        compio::net::TcpStream::connect(addr.as_str()),
    )
    .await
    .map_err(|_| format!("fetch connect to {addr} timed out"))?
    .map_err(|err| format!("fetch connect to {addr} failed: {err}"))?;

    let head_request = method == "HEAD";
    if let Some((connector, domain)) = tls {
        let tls_stream =
            compio::time::timeout(TLS_HANDSHAKE_TIMEOUT, connector.connect(&domain, stream))
                .await
                .map_err(|_| format!("TLS handshake timed out for {domain}"))?
                .map_err(|err| format!("TLS handshake failed for {domain}: {err}"))?;
        compio::time::timeout(
            FETCH_RESPONSE_TIMEOUT,
            exchange_http(tls_stream, req_bytes, head_request),
        )
        .await
        .map_err(|_| "fetch response timed out".to_string())?
    } else {
        compio::time::timeout(
            FETCH_RESPONSE_TIMEOUT,
            exchange_http(stream, req_bytes, head_request),
        )
        .await
        .map_err(|_| "fetch response timed out".to_string())?
    }
}

impl FetchStreamKind {
    async fn write_all(&mut self, buf: Vec<u8>) -> BufResult<(), Vec<u8>> {
        match self {
            Self::Tcp(s) => s.write_all(buf).await,
            Self::Tls(s) => s.write_all(buf).await,
        }
    }

    async fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Tcp(s) => s.flush().await,
            Self::Tls(s) => s.flush().await,
        }
    }
}

async fn exchange_http_head(
    stream: &mut FetchStreamKind,
    req_bytes: Vec<u8>,
) -> Result<(ParsedResponseHead, Vec<u8>, Vec<u8>, bool), String> {
    let BufResult(write_res, _) = stream.write_all(req_bytes).await;
    write_res.map_err(|err| format!("fetch write failed: {err}"))?;
    stream
        .flush()
        .await
        .map_err(|err| format!("fetch flush failed: {err}"))?;

    let mut raw = Vec::new();
    let mut scratch = vec![0u8; 8192];
    let mut head = None;
    let mut interim_count = 0usize;
    let mut eof = false;

    let final_head = loop {
        loop {
            match poll_response_head(&raw, eof)? {
                HeadPoll::NeedMore => break,
                HeadPoll::Interim(consumed) => {
                    interim_count += 1;
                    if interim_count > MAX_INTERIM_RESPONSES {
                        return Err("too many interim HTTP responses".to_string());
                    }
                    raw.drain(..consumed);
                }
                HeadPoll::Final(parsed) => {
                    head = Some(parsed);
                    break;
                }
            }
        }
        if let Some(parsed) = head.take() {
            break parsed;
        }
        if eof {
            return Err("incomplete HTTP response headers".to_string());
        }
        scratch.clear();
        scratch.resize(8192, 0);
        let BufResult(read_res, buf) = stream.read(scratch).await;
        scratch = buf;
        match read_res {
            Ok(0) => eof = true,
            Ok(n) => raw.extend_from_slice(&scratch[..n]),
            Err(err) => return Err(format!("fetch read failed: {err}")),
        }
    };

    raw.drain(..final_head.header_bytes);
    Ok((final_head, raw, scratch, eof))
}

#[allow(clippy::too_many_arguments)]
async fn run_http_fetch_stream(
    id: PromiseId,
    addr: String,
    method: &str,
    target: &str,
    host_header: &str,
    headers: &[(String, String)],
    body: &[u8],
    tls: Option<(TlsConnector, String)>,
    cancel: Rc<FetchCancel>,
    fetch_bodies: &RefCell<HashMap<PromiseId, FetchBodyReader>>,
    fetch_stream_cancels: &RefCell<HashMap<PromiseId, Rc<FetchCancel>>>,
) -> Result<HostValue, String> {
    let req_bytes = serialize_http_request(method, target, host_header, headers, body);
    if req_bytes.is_empty() {
        return Err("invalid HTTP request fields".into());
    }
    let tcp = compio::time::timeout(
        FETCH_CONNECT_TIMEOUT,
        compio::net::TcpStream::connect(addr.as_str()),
    )
    .await
    .map_err(|_| format!("fetch connect to {addr} timed out"))?
    .map_err(|err| format!("fetch connect to {addr} failed: {err}"))?;

    let mut stream = if let Some((connector, domain)) = tls {
        let tls_stream =
            compio::time::timeout(TLS_HANDSHAKE_TIMEOUT, connector.connect(&domain, tcp))
                .await
                .map_err(|_| format!("TLS handshake timed out for {domain}"))?
                .map_err(|err| format!("TLS handshake failed for {domain}: {err}"))?;
        FetchStreamKind::Tls(Box::new(tls_stream))
    } else {
        FetchStreamKind::Tcp(tcp)
    };

    let (final_head, raw, scratch, eof) = compio::time::timeout(
        FETCH_RESPONSE_TIMEOUT,
        exchange_http_head(&mut stream, req_bytes),
    )
    .await
    .map_err(|_| "fetch response timed out".to_string())??;

    let head_request = method == "HEAD";
    let no_body = head_request
        || crate::http::no_content(final_head.status)
        || final_head.content_length == Some(0);

    let body_id = if no_body {
        HostValue::Null
    } else {
        let mode = if final_head.is_chunked {
            FetchBodyMode::Chunked(StreamChunkDecoder::default())
        } else if let Some(len) = final_head.content_length {
            FetchBodyMode::ContentLength(len)
        } else {
            FetchBodyMode::Eof
        };
        if !cancel.aborted.get() {
            fetch_stream_cancels
                .borrow_mut()
                .insert(id, Rc::clone(&cancel));
            fetch_bodies.borrow_mut().insert(
                id,
                FetchBodyReader {
                    stream,
                    raw,
                    scratch,
                    eof,
                    mode,
                    cancel,
                },
            );
        }
        HostValue::Num(id as f64)
    };

    Ok(HostValue::Object(vec![
        (
            "status".to_string(),
            HostValue::Num(final_head.status as f64),
        ),
        (
            "statusText".to_string(),
            HostValue::Str(final_head.status_text),
        ),
        (
            "headers".to_string(),
            HostValue::HeaderPairs(final_head.headers),
        ),
        ("bodyId".to_string(), body_id),
    ]))
}

async fn read_next_fetch_chunk(reader: &mut FetchBodyReader) -> Result<Option<Vec<u8>>, String> {
    loop {
        match &mut reader.mode {
            FetchBodyMode::Chunked(decoder) => match decoder.poll(&mut reader.raw, reader.eof)? {
                StreamChunkResult::Data(bytes) => return Ok(Some(bytes)),
                StreamChunkResult::Done => return Ok(None),
                StreamChunkResult::NeedMore => {}
            },
            FetchBodyMode::ContentLength(remaining) => {
                if *remaining == 0 {
                    return Ok(None);
                }
                if !reader.raw.is_empty() {
                    let take = (*remaining).min(reader.raw.len());
                    let chunk: Vec<u8> = reader.raw.drain(..take).collect();
                    *remaining -= take;
                    return Ok(Some(chunk));
                }
                if reader.eof {
                    return Err("truncated HTTP response body".to_string());
                }
            }
            FetchBodyMode::Eof => {
                if !reader.raw.is_empty() {
                    return Ok(Some(std::mem::take(&mut reader.raw)));
                }
                if reader.eof {
                    return Ok(None);
                }
            }
        }
        if reader.eof {
            return Ok(None);
        }
        reader.scratch.clear();
        reader.scratch.resize(8192, 0);
        let scratch = std::mem::take(&mut reader.scratch);
        let BufResult(read_res, buf) = reader.stream.read(scratch).await;
        reader.scratch = buf;
        match read_res {
            Ok(0) => reader.eof = true,
            Ok(n) => reader.raw.extend_from_slice(&reader.scratch[..n]),
            Err(err) => return Err(format!("fetch read failed: {err}")),
        }
    }
}

/// Schedules a timer on the current runtime's event loop.
pub fn schedule_timer(
    ctx: &mut Ctx,
    callback: Value,
    args: Vec<Value>,
    delay: Duration,
    repeat: Option<Duration>,
) -> TimerId {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.schedule_timer(callback, args, delay, repeat)
}

/// Cancels a pending timer if active. Unknown IDs are safe no-ops returning `false`.
pub fn cancel_timer(ctx: &mut Ctx, id: TimerId) -> bool {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.cancel_timer(id)
}

/// Registers an already-bound `SO_REUSEPORT` listener and handler on the event loop.
pub fn start_http_server(
    ctx: &mut Ctx,
    base_url: String,
    handler: Value,
    listener: StdTcpListener,
    tls_acceptor: Option<TlsAcceptor>,
) -> ServerId {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.register_http_server(base_url, handler, listener, tls_acceptor)
}

/// Closes a running HTTP server registered via [`start_http_server`].
pub fn close_http_server(ctx: &mut Ctx, id: ServerId) -> bool {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.close_http_server(id)
}

/// Completes a pending HTTP request with an [`HttpResponse`].
pub fn reply_http_request(ctx: &mut Ctx, request_id: HttpRequestId, response: HttpResponse) {
    let slot = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .and_then(|s| s.take_http_reply(request_id));
    if let Some(slot) = slot {
        slot.send(response);
    }
}

/// Begins a chunked/streaming HTTP response for `request_id`.
pub fn reply_http_stream_start(
    ctx: &mut Ctx,
    request_id: HttpRequestId,
    status: u16,
    status_text: String,
    headers: Vec<(String, String)>,
) -> bool {
    let Some(state) = ctx.op_state().get_mut::<EventLoopState>() else {
        return false;
    };
    let Some(slot) = state.take_http_reply(request_id) else {
        return false;
    };
    let body = Rc::new(HttpStreamBody::default());
    state.active_streams.insert(request_id, Rc::clone(&body));
    slot.send_reply(HttpReply::Stream {
        request_id,
        status,
        status_text,
        headers,
        body,
    });
    true
}

/// Admits a bounded chunk immediately or returns a promise for native capacity.
pub fn reply_http_stream_chunk(
    ctx: &mut Ctx,
    request_id: HttpRequestId,
    chunk: Vec<u8>,
) -> Result<Value, Value> {
    let Some(body) = ctx
        .op_state()
        .get::<EventLoopState>()
        .and_then(|s| s.active_streams.get(&request_id).cloned())
    else {
        return Ok(Value::Bool(false));
    };
    if body.is_cancelled() {
        if let Some(s) = ctx.op_state().get_mut::<EventLoopState>() {
            s.active_streams.remove(&request_id);
        }
        return Ok(Value::Bool(false));
    }
    if chunk.len() > HttpStreamBody::MAX_CHUNK_BYTES {
        return Err(ctx.make_error("RangeError", "HTTP stream chunk exceeds native capacity"));
    }
    // The worker owns both sides of this queue. Admit immediately when there
    // is room; only allocate a promise and I/O task for real backpressure.
    let has_capacity = body.chunks.borrow().is_empty();
    if has_capacity {
        return Ok(Value::Bool(body.push_chunk(chunk)));
    }
    let (id, promise) = create_deferred(ctx)?;
    ctx.op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime")
        .queue_command(AsyncCommand::SendHttpChunk { id, body, chunk });
    Ok(promise)
}

/// Cleanly ends an active streaming HTTP response.
pub fn reply_http_stream_close(ctx: &mut Ctx, request_id: HttpRequestId) {
    if let Some(body) = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .and_then(|s| s.active_streams.remove(&request_id))
    {
        body.close();
    }
}

/// Aborts an active streaming HTTP response (for example when the JS stream errors).
pub fn reply_http_stream_abort(ctx: &mut Ctx, request_id: HttpRequestId) {
    if let Some(body) = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .and_then(|s| s.active_streams.remove(&request_id))
    {
        body.abort();
    }
}

/// Takes the parsed incoming headers for a pending HTTP request on first JS access.
pub fn take_http_request_headers(
    ctx: &mut Ctx,
    request_id: HttpRequestId,
) -> Option<Vec<(String, String)>> {
    ctx.op_state()
        .get_mut::<EventLoopState>()
        .and_then(|s| s.take_http_request_headers(request_id))
}

/// Creates a new deferred JS `Promise` registered in the runtime's [`PromiseTable`].
pub fn create_deferred(ctx: &mut Ctx) -> Result<(PromiseId, Value), Value> {
    let factory = ctx
        .op_state()
        .get::<PromiseTable>()
        .expect("PromiseTable must be installed in Runtime")
        .factory()
        .clone();

    let tuple = ctx.invoke(factory, Value::Undefined, &[])?;
    let promise = ctx.member_get_index(&tuple, 0)?;
    let resolve = ctx.member_get_index(&tuple, 1)?;
    let reject = ctx.member_get_index(&tuple, 2)?;

    let table = ctx
        .op_state()
        .get_mut::<PromiseTable>()
        .expect("PromiseTable must be installed in Runtime");
    let id = table.insert(resolve, reject);
    Ok((id, promise))
}

/// Schedules a host-backed Promise to settle after `duration` on the `compio` loop.
pub fn settle_promise_after(
    ctx: &mut Ctx,
    id: PromiseId,
    duration: Duration,
    outcome: Result<HostValue, String>,
) {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.queue_command(AsyncCommand::SettlePromiseAfter {
        id,
        duration,
        outcome,
    });
}

/// Queues an async binary file read on `compio::fs`.
pub fn spawn_read_file(ctx: &mut Ctx, id: PromiseId, path: PathBuf) {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.queue_command(AsyncCommand::ReadFile { id, path });
}

/// Queues an async UTF-8 text file read on `compio::fs`.
pub fn spawn_read_text_file(ctx: &mut Ctx, id: PromiseId, path: PathBuf) {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.queue_command(AsyncCommand::ReadTextFile { id, path });
}

/// Queues an async file write on `compio::fs`, transferring ownership of `data`.
pub fn spawn_write_file(ctx: &mut Ctx, id: PromiseId, path: PathBuf, data: Vec<u8>) {
    let bytes = data.len();
    if let Some(gov) = ctx.op_state().get_mut::<crate::memory::MemoryGovernor>() {
        gov.track_io_alloc(bytes);
    }
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.track_promise_io_bytes(id, bytes);
    state.queue_command(AsyncCommand::WriteFile { id, path, data });
}

/// Queues an async file metadata query on `compio::fs`.
pub fn spawn_stat(ctx: &mut Ctx, id: PromiseId, path: PathBuf) {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.queue_command(AsyncCommand::Stat { id, path });
}

/// Queues an outbound HTTP/1.1 (or HTTPS over rustls) fetch on `compio::net`.
#[allow(clippy::too_many_arguments)]
pub fn spawn_fetch_http(
    ctx: &mut Ctx,
    id: PromiseId,
    addr: impl ToString,
    method: String,
    target: String,
    host_header: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    tls_domain: Option<String>,
) {
    // Account for the owned request payload until its completion is dispatched.
    let bytes = body.len();
    if let Some(gov) = ctx.op_state().get_mut::<crate::memory::MemoryGovernor>() {
        gov.track_io_alloc(bytes);
    }
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.track_promise_io_bytes(id, bytes);
    let tls = tls_domain.map(|domain| {
        let connector = tls::connector_from_config(state.tls_client_config());
        (connector, domain)
    });
    let cancel = Rc::new(FetchCancel::default());
    state.fetch_cancels.insert(id, Rc::clone(&cancel));
    state.queue_command(AsyncCommand::FetchHttp {
        id,
        addr: addr.to_string(),
        method,
        target,
        host_header,
        headers,
        body,
        tls,
        cancel,
    });
}

/// Queues a streaming outbound HTTP/1.1 (or HTTPS over rustls) fetch on `compio::net`.
/// Resolves with response head metadata and an optional pull-based `bodyId`.
#[allow(clippy::too_many_arguments)]
pub fn spawn_fetch_stream(
    ctx: &mut Ctx,
    id: PromiseId,
    addr: impl ToString,
    method: String,
    target: String,
    host_header: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    tls_domain: Option<String>,
) {
    let bytes = body.len();
    if let Some(gov) = ctx.op_state().get_mut::<crate::memory::MemoryGovernor>() {
        gov.track_io_alloc(bytes);
    }
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.track_promise_io_bytes(id, bytes);
    let tls = tls_domain.map(|domain| {
        let connector = tls::connector_from_config(state.tls_client_config());
        (connector, domain)
    });
    let cancel = Rc::new(FetchCancel::default());
    state.fetch_cancels.insert(id, Rc::clone(&cancel));
    let fetch_bodies = Rc::clone(&state.fetch_bodies);
    let fetch_stream_cancels = Rc::clone(&state.fetch_stream_cancels);
    state.queue_command(AsyncCommand::FetchStream {
        id,
        addr: addr.to_string(),
        method,
        target,
        host_header,
        headers,
        body,
        tls,
        cancel,
        fetch_bodies,
        fetch_stream_cancels,
    });
}

/// Queues a single pull-based read for the next chunk of an open streaming `fetch()` body.
pub fn fetch_read_chunk(ctx: &mut Ctx, fetch_id: PromiseId, promise_id: PromiseId) {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    let fetch_bodies = Rc::clone(&state.fetch_bodies);
    let fetch_stream_cancels = Rc::clone(&state.fetch_stream_cancels);
    state.queue_command(AsyncCommand::FetchReadChunk {
        fetch_id,
        promise_id,
        fetch_bodies,
        fetch_stream_cancels,
    });
}

/// Closes an open streaming `fetch()` body immediately, dropping its socket.
pub fn close_fetch_body(ctx: &mut Ctx, fetch_id: PromiseId) -> bool {
    let Some(state) = ctx.op_state().get::<EventLoopState>() else {
        return false;
    };
    let removed_body = state.fetch_bodies.borrow_mut().remove(&fetch_id);
    let removed_cancel = state.fetch_stream_cancels.borrow_mut().remove(&fetch_id);
    if let Some(cancel) = removed_cancel {
        cancel.cancel();
        return true;
    }
    removed_body.is_some()
}

/// Cancels an in-flight `fetch()` header request or open streaming body.
pub fn cancel_fetch(ctx: &mut Ctx, id: PromiseId) -> bool {
    let Some(state) = ctx.op_state().get_mut::<EventLoopState>() else {
        return false;
    };
    let mut cancelled = false;
    if let Some(cancel) = state.take_fetch_cancel(id) {
        cancel.cancel();
        cancelled = true;
    }
    state.fetch_bodies.borrow_mut().remove(&id);
    if let Some(cancel) = state.fetch_stream_cancels.borrow_mut().remove(&id) {
        cancel.cancel();
        cancelled = true;
    }
    cancelled
}

/// Upgrades a pending HTTP/1.1 request to an RFC 6455 WebSocket connection.
pub fn upgrade_http_to_ws(
    ctx: &mut Ctx,
    request_id: HttpRequestId,
    sec_websocket_key: &str,
) -> Option<WsId> {
    let state = ctx.op_state().get_mut::<EventLoopState>()?;
    let slot = state.take_http_reply(request_id)?;
    state.next_ws_id += 1;
    let ws_id = state.next_ws_id;
    let sender = Rc::new(WsSender::default());
    state.ws_senders.insert(ws_id, Rc::clone(&sender));
    slot.send_reply(HttpReply::WsUpgrade {
        ws_id,
        accept_key: compute_accept_key(sec_websocket_key),
        sender,
    });
    Some(ws_id)
}

/// Queues an outbound `ws://` or `wss://` client handshake on the thread-local `compio` loop.
pub fn connect_ws_client(
    ctx: &mut Ctx,
    addr: impl ToString,
    host_header: String,
    path: String,
    tls_domain: Option<String>,
) -> WsId {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    let tls = tls_domain.map(|domain| {
        (
            tls::connector_from_config(state.tls_client_config()),
            domain,
        )
    });
    state.next_ws_id += 1;
    let ws_id = state.next_ws_id;
    let sender = Rc::new(WsSender::default());
    state.ws_senders.insert(ws_id, Rc::clone(&sender));
    state.queue_command(AsyncCommand::WsConnect {
        ws_id,
        addr: addr.to_string(),
        host_header,
        path,
        tls,
        sender,
    });
    ws_id
}

/// Queues a UTF-8 text frame on an open WebSocket connection.
pub fn ws_send_text(ctx: &mut Ctx, ws_id: WsId, text: String) -> bool {
    ctx.op_state()
        .get::<EventLoopState>()
        .and_then(|s| s.ws_senders.get(&ws_id))
        .is_some_and(|sender| sender.send(WsOutMsg::Text(text)))
}

/// Queues a binary frame on an open WebSocket connection.
pub fn ws_send_binary(ctx: &mut Ctx, ws_id: WsId, bytes: Vec<u8>) -> bool {
    ctx.op_state()
        .get::<EventLoopState>()
        .and_then(|s| s.ws_senders.get(&ws_id))
        .is_some_and(|sender| sender.send(WsOutMsg::Binary(bytes)))
}

/// Queues a Close frame on an open WebSocket connection.
pub fn ws_close(ctx: &mut Ctx, ws_id: WsId, code: u16, reason: String) -> bool {
    ctx.op_state()
        .get::<EventLoopState>()
        .and_then(|s| s.ws_senders.get(&ws_id))
        .is_some_and(|sender| sender.send(WsOutMsg::Close { code, reason }))
}

/// Returns queued unsent application payload bytes for an open WebSocket connection.
pub fn ws_buffered_amount(ctx: &mut Ctx, ws_id: WsId) -> usize {
    ctx.op_state()
        .get::<EventLoopState>()
        .and_then(|s| s.ws_senders.get(&ws_id))
        .map(|sender| sender.buffered_amount())
        .unwrap_or(0)
}

/// Converts a `Send`-safe [`HostValue`] into a JS [`Value`] on the isolate thread.
pub fn host_value_to_js(ctx: &mut Ctx, value: HostValue) -> Result<Value, Value> {
    match value {
        HostValue::Undefined => Ok(Value::Undefined),
        HostValue::Null => Ok(Value::Null),
        HostValue::Bool(b) => Ok(Value::Bool(b)),
        HostValue::Num(n) => Ok(Value::Num(n)),
        HostValue::Str(s) => Ok(Value::Str(s.into())),
        HostValue::Bytes(bytes) => ctx.make_owned_uint8array(bytes),
        HostValue::HeaderPairs(headers) => {
            let mut pairs = Vec::with_capacity(headers.len());
            for (name, value) in headers {
                pairs.push(ctx.make_array(vec![Value::Str(name.into()), Value::Str(value.into())]));
            }
            Ok(ctx.make_array(pairs))
        }
        HostValue::Object(fields) => {
            let obj = Value::Obj(ctx.new_object());
            for (key, field_val) in fields {
                let js_val = host_value_to_js(ctx, field_val)?;
                ctx.member_set(&obj, &key, js_val)?;
            }
            Ok(obj)
        }
    }
}

#[cfg(test)]
mod stream_capacity_tests {
    use super::*;
    use std::future::Future;
    use std::task::Context;

    #[test]
    fn producer_waits_until_consumer_releases_capacity() {
        let body = HttpStreamBody::default();
        assert!(body.push_chunk(vec![1]));
        let mut waiting = std::pin::pin!(body.push_chunk_wait(vec![2]));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(waiting.as_mut().poll(&mut cx).is_pending());
        let mut read = std::pin::pin!(body.next_chunk());
        assert!(matches!(
            read.as_mut().poll(&mut cx),
            Poll::Ready(StreamChunk::Data(bytes)) if bytes == vec![1]
        ));
        assert!(matches!(waiting.as_mut().poll(&mut cx), Poll::Ready(true)));
    }

    #[test]
    fn abort_releases_waiting_producer_without_admitting_chunk() {
        let body = HttpStreamBody::default();
        assert!(body.push_chunk(vec![1]));
        let mut waiting = std::pin::pin!(body.push_chunk_wait(vec![2]));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(waiting.as_mut().poll(&mut cx).is_pending());
        body.abort();
        assert!(matches!(waiting.as_mut().poll(&mut cx), Poll::Ready(false)));
    }

    #[test]
    fn connection_guard_enforces_cap_and_releases_on_drop() {
        let active = Rc::new(Cell::new(0));
        let g1 = ConnectionGuard::try_acquire(&active, 2).expect("first permit");
        let g2 = ConnectionGuard::try_acquire(&active, 2).expect("second permit");
        assert!(ConnectionGuard::try_acquire(&active, 2).is_none());
        assert_eq!(active.get(), 2);
        drop(g1);
        assert_eq!(active.get(), 1);
        let _g3 = ConnectionGuard::try_acquire(&active, 2).expect("reacquired permit");
        assert_eq!(active.get(), 2);
        drop(g2);
        assert_eq!(active.get(), 1);
    }

    #[test]
    fn active_stream_guard_aborts_and_emits_release_event() {
        let queue = Rc::new(CompletionQueue::default());
        let body = Rc::new(HttpStreamBody::default());
        assert!(body.push_chunk(vec![1, 2, 3]));
        let guard = ActiveStreamGuard::new(Rc::clone(&queue), 42, Rc::clone(&body));
        drop(guard);
        assert!(body.is_cancelled());
        match queue.pop() {
            Some(CompletionEvent::ReleaseHttpStream { request_id }) => assert_eq!(request_id, 42),
            _ => panic!("expected ReleaseHttpStream event"),
        }
    }

    #[test]
    fn drain_waiters_wake_and_cleanup_without_leaking() {
        let queue = CompletionQueue::default();
        let mut cx = Context::from_waker(Waker::noop());
        {
            let mut f = std::pin::pin!(queue.wait_for_draining());
            assert!(f.as_mut().poll(&mut cx).is_pending());
            assert_eq!(queue.drain_start_wakers.borrow().len(), 1);
        }
        // Dropping the future before drain removes its waker entry.
        assert_eq!(queue.drain_start_wakers.borrow().len(), 0);

        let guard = queue.begin_request();
        let mut drained = std::pin::pin!(queue.wait_until_drained());
        assert!(drained.as_mut().poll(&mut cx).is_pending());
        drop(guard);
        assert!(drained.as_mut().poll(&mut cx).is_ready());
    }
}
