//! A WebSocket endpoint for V8's inspector, so a JavaScript debugger (VS Code's js-debug,
//! Chrome DevTools) can attach to a hook while it runs.

use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use deno_core::futures::channel::mpsc::{unbounded, UnboundedSender};
use deno_core::{
    InspectorMsg, InspectorSessionChannels, InspectorSessionKind, InspectorSessionProxy,
};
use tungstenite::{Message, WebSocket};

/// How long the endpoint accepts a connection before giving up.
const ACCEPT_WINDOW: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(5);

/// A listening inspector endpoint for one hook call.
pub struct Endpoint {
    pub url: String,
    /// Receives once a debugger has connected and its session is registered.
    pub connected: mpsc::Receiver<()>,
}

/// Listens on a free local port and, on the first connection, registers a session with
/// the runtime's inspector through `sessions`. Serves that session until either side
/// closes.
pub fn listen(sessions: UnboundedSender<InspectorSessionProxy>) -> std::io::Result<Endpoint> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let url = format!("ws://127.0.0.1:{port}/hurl-hook");
    let (connected_tx, connected) = mpsc::channel();
    std::thread::Builder::new()
        .name("hurl-inspector".into())
        .spawn(move || {
            if let Some(stream) = accept(&listener) {
                let _ = serve(stream, sessions, connected_tx);
            }
        })?;
    Ok(Endpoint { url, connected })
}

fn accept(listener: &TcpListener) -> Option<TcpStream> {
    listener.set_nonblocking(true).ok()?;
    let deadline = Instant::now() + ACCEPT_WINDOW;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).ok()?;
                return Some(stream);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(POLL * 4),
            Err(_) => return None,
        }
    }
    None
}

fn serve(
    stream: TcpStream,
    sessions: UnboundedSender<InspectorSessionProxy>,
    connected: mpsc::Sender<()>,
) -> anyhow::Result<()> {
    let mut ws: WebSocket<TcpStream> = tungstenite::accept(stream)?;
    ws.get_ref().set_read_timeout(Some(POLL))?;

    let (to_v8, from_frontend) = unbounded::<String>();
    let (to_frontend, mut from_v8) = unbounded::<InspectorMsg>();
    sessions.unbounded_send(InspectorSessionProxy {
        channels: InspectorSessionChannels::Regular {
            tx: to_frontend,
            rx: from_frontend,
        },
        kind: InspectorSessionKind::NonBlocking {
            wait_for_disconnect: false,
        },
    })?;
    let _ = connected.send(());

    loop {
        // V8 to the debugger. A closed channel means the hook finished.
        loop {
            match from_v8.try_next() {
                Ok(Some(msg)) => ws.send(Message::text(msg.content))?,
                Ok(None) => {
                    let _ = ws.close(None);
                    let _ = ws.flush();
                    return Ok(());
                }
                Err(_) => break,
            }
        }
        // The debugger to V8.
        match ws.read() {
            Ok(Message::Text(text)) => {
                if to_v8.unbounded_send(text.to_string()).is_err() {
                    return Ok(());
                }
            }
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return Ok(()),
        }
    }
}
