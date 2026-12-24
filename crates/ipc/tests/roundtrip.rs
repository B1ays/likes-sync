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
