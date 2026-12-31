use std::cell::Cell;
use std::io;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Duration;

use compio::net::{TcpListener, TcpStream, ToSocketAddrsAsync};

// This fixture exercises Compio's asynchronous resolver contract, not OS DNS.
struct ControlledResolver {
    addr: SocketAddr,
    started: Rc<Cell<bool>>,
    released: Rc<Cell<bool>>,
}

impl ToSocketAddrsAsync for ControlledResolver {
    type Iter = std::iter::Once<SocketAddr>;

    async fn to_socket_addrs_async(&self) -> io::Result<Self::Iter> {
        self.started.set(true);
        for _ in 0..100 {
            if self.released.get() {
                return Ok(std::iter::once(self.addr));
            }
            compio::time::sleep(Duration::from_millis(5)).await;
        }
        Err(io::Error::other("controlled resolver was not released"))
    }
}

#[test]
fn pending_resolver_allows_another_task_to_run() {
    let runtime = compio::runtime::Runtime::new().expect("compio runtime");
    runtime.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
        let started = Rc::new(Cell::new(false));
        let released = Rc::new(Cell::new(false));
        let resolver = ControlledResolver {
            addr: listener.local_addr().expect("local address"),
            started: Rc::clone(&started),
            released: Rc::clone(&released),
        };
        compio::runtime::spawn(async move {
            for _ in 0..100 {
                if started.get() {
                    compio::time::sleep(Duration::from_millis(5)).await;
                    released.set(true);
                    return;
                }
                compio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .detach();
        let stream = TcpStream::connect(resolver).await.expect("connection");
        let (_peer, _) = listener.accept().await.expect("accept");
        drop(stream);
    });
}
