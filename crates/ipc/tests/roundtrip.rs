use std::sync::Arc;
use std::time::Duration;

use likes_core::config::Settings;
use likes_ipc::*;
use tokio::sync::broadcast;

struct Echo;

#[async_trait::async_trait]
impl Handler for Echo {
    async fn handle(&self, req: Request) -> Response {
        match req {
            Request::Ping => Response::Pong { version: "test".into() },
            Request::GetSettings => Response::Settings(Settings::default()),
            other => Response::error(format!("unsupported: {other:?}")),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn request_response_and_events() {
    #[cfg(windows)]
    let pipe = format!(r"\\.\pipe\likes-sync-test-{}", std::process::id());
    #[cfg(unix)]
    let pipe = std::env::temp_dir()
        .join(format!("likes-sync-test-{}.sock", std::process::id()))
        .to_string_lossy()
        .into_owned();
    let (tx, _) = broadcast::channel(16);
    tokio::spawn(serve(pipe.clone(), Arc::new(Echo), tx.clone()));
    tokio::time::sleep(Duration::from_millis(100)).await;

    let p = pipe.clone();
    let (pong, settings) = tokio::task::spawn_blocking(move || {
        let mut c = Client::connect(&p).unwrap();
        (c.call(&Request::Ping).unwrap(), c.call(&Request::GetSettings).unwrap())
    })
    .await
    .unwrap();
    assert_eq!(pong, Response::Pong { version: "test".into() });
    assert_eq!(settings, Response::Settings(Settings::default()));

    let p = pipe.clone();
    let sub = tokio::task::spawn_blocking(move || {
        let mut s = Client::connect(&p).unwrap().subscribe().unwrap();
        s.next().unwrap().unwrap()
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    tx.send(Event::AccountsChanged).unwrap();
    assert_eq!(sub.await.unwrap(), Event::AccountsChanged);
}

/// Clients that come together all get in, and a window that closed is forgotten without
/// waiting for the next event.
#[tokio::test(flavor = "multi_thread")]
async fn many_clients_and_a_gone_subscriber() {
    #[cfg(windows)]
    let pipe = format!(r"\\.\pipe\likes-sync-test-many-{}", std::process::id());
    #[cfg(unix)]
    let pipe = std::env::temp_dir()
        .join(format!("likes-sync-test-many-{}.sock", std::process::id()))
        .to_string_lossy()
        .into_owned();
    assert!(!is_running(&pipe, Duration::ZERO));
    let (tx, _) = broadcast::channel(16);
    tokio::spawn(serve(pipe.clone(), Arc::new(Echo), tx.clone()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(is_running(&pipe, Duration::from_millis(200)));

    let clients: Vec<_> = (0..40)
        .map(|_| {
            let p = pipe.clone();
            std::thread::spawn(move || Client::connect(&p).unwrap().call(&Request::Ping).unwrap())
        })
        .collect();
    for c in clients {
        assert_eq!(c.join().unwrap(), Response::Pong { version: "test".into() });
    }

    let p = pipe.clone();
    let stream = tokio::task::spawn_blocking(move || Client::connect(&p).unwrap().subscribe());
    let stream = stream.await.unwrap().unwrap();
    assert_eq!(tx.receiver_count(), 1);
    drop(stream);
    tokio::time::timeout(Duration::from_secs(5), async {
        while tx.receiver_count() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the subscription ends");
}
