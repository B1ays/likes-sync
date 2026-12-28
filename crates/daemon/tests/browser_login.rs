//! Local profile with no network. A successful logout must never be undone by
//! an in-flight browser sign-in.
use likes_core::model::{AuthMode, Platform};
use likes_daemon::{App, Mode, accounts};

#[tokio::test]
async fn active_login_blocks_only_its_own_logout() {
    let dir = std::env::temp_dir().join(format!("likes-auth-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: this test is the only one in this test binary.
    unsafe {
        std::env::set_var(likes_core::paths::ENV_CONFIG_DIR, dir.join("config"));
        std::env::set_var(likes_core::paths::ENV_DATA_DIR, dir.join("data"));
        std::env::set_var(likes_core::paths::ENV_STORAGE_DIR, dir.join("media"));
        std::env::set_var(likes_core::secrets::ENV_KEY_FILE, dir.join("key"));
    }
    let app = App::new(Mode::Desktop, Box::new(|| {}), Box::new(|| {})).unwrap();
    let p = Platform::X;
    app.settings.lock().unwrap().platform_mut(p).mode = AuthMode::OAuth;
    *app.login_running.lock().unwrap() = Some(p);
    // A site button must not silently launch an OAuth request, even when a
    // mode update and a login are racing. The running guard prevents any launch.
    use likes_ipc::{Handler, Request, Response};
    let handler = likes_daemon::handler::IpcHandler(app.clone());
    let site: Request = serde_json::from_value(serde_json::json!({
        "type":"start_login", "data":{"platform":"x","expected_mode":"cookie"}
    }))
    .unwrap();
    let reply = handler.handle(site).await;
    assert_eq!(reply, Response::error(likes_core::t!(error.sign_in_interrupted)));
    drop(handler);
    assert!(accounts::logout(&app, p).is_err());
    accounts::logout(&app, Platform::REDDIT).unwrap();
    *app.login_running.lock().unwrap() = None;
    accounts::logout(&app, p).unwrap();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
