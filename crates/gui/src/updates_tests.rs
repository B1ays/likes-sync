//! What the window shows about new versions, in every state and place.

use gpui_kit::TestAppContext;
use likes_core::model::{
    NewRelease, ReleaseNotes, SyncPhase, UpdateFailure, UpdateStatus, UpdateStep, UpdateTrouble,
    UpdateWay,
};
use likes_core::protocol::Request;

use super::{in_sidebar, open};
use crate::eta::tests::status;
use crate::pages::service::form_tests::{PLACES, SERVICES, draw, open as open_shell};
use crate::shell::Page;

fn found() -> Option<NewRelease> {
    Some(NewRelease {
        version: "0.4.0".into(),
        published: Some(chrono::Utc::now()),
        size: Some(37 << 20),
        url: format!("{}/tag/v0.4.0", likes_core::updates::PAGE),
    })
}

#[gpui_kit::test]
fn every_state_draws(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    for place in PLACES {
        let (shell, _, cx) = open_shell(cx, place);
        let base = UpdateStatus::default;
        let install = || UpdateStatus { release: found(), way: UpdateWay::Install, ..base() };
        let step = |step| UpdateStatus { step: Some(step), ..install() };
        let failed = |why| UpdateStatus {
            failure: Some(UpdateFailure { version: "0.4.0".into(), why }),
            ..install()
        };
        let states = [
            install(),
            step(UpdateStep::Downloading { done: 1, total: 2 }),
            step(UpdateStep::Downloading { done: 0, total: 0 }),
            step(UpdateStep::Preparing),
            step(UpdateStep::Waiting),
            step(UpdateStep::Restarting),
            failed(UpdateTrouble::Download),
            failed(UpdateTrouble::Signature),
            failed(UpdateTrouble::Files),
            failed(UpdateTrouble::Start),
            base(),
            UpdateStatus { checking: true, ..base() },
            UpdateStatus { failed: true, checked_at: Some(chrono::Utc::now()), ..base() },
            UpdateStatus { updated: true, checked_at: Some(chrono::Utc::now()), ..base() },
            UpdateStatus { release: found(), ..base() },
            UpdateStatus { release: found(), hidden: true, way: UpdateWay::Package, ..base() },
            UpdateStatus { release: found(), way: UpdateWay::Image, ..base() },
        ];
        for updates in states {
            for (compact, narrow, check) in [(false, false, true), (true, true, false)] {
                for page in [Page::Overview, Page::Settings] {
                    draw(&shell, cx, |s| {
                        s.compact = compact;
                        s.sidebar_collapsed = narrow;
                        s.settings.updates.check = check;
                        let mut st = status(SyncPhase::Idle, 0);
                        st.updates = updates.clone();
                        s.status = Some(st);
                        s.page = page;
                    });
                }
            }
        }
    }
}

#[gpui_kit::test]
fn the_overview_tells_it_once(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    let (shell, _, cx) = open_shell(cx, PLACES[0]);
    for (page, hidden, line) in
        [(Page::Overview, false, false), (Page::Overview, true, true), (Page::Library, false, true)]
    {
        draw(&shell, cx, |s| {
            let mut st = status(SyncPhase::Idle, 0);
            st.updates = UpdateStatus { release: found(), hidden, ..Default::default() };
            s.status = Some(st);
            s.page = page;
        });
        shell.read_with(cx, |s, _| assert_eq!(in_sidebar(s).is_some(), line));
    }
}

#[gpui_kit::test]
fn the_dialog_shows_the_description_and_closes(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    let (shell, asked, cx) = open_shell(cx, PLACES[0]);
    cx.update(|_, cx| shell.update(cx, open));
    cx.run_until_parked();
    assert_eq!(format!("{:?}", asked.borrow()), format!("{:?}", [Request::ReleaseNotes]));
    // the stand-in daemon refuses: nothing is known, and the dialog says so
    shell
        .read_with(cx, |s, _| assert!(s.news.as_ref().unwrap().notes.as_ref().unwrap().is_empty()));
    let text = "### New\n\n- **Albums.** See [more](https://example.com), `code`.\n\n| a | b |\n|---|---|\n| 1 | 2 |";
    let note = |version: &str| ReleaseNotes {
        version: version.into(),
        published: Some(chrono::Utc::now()),
        text: text.into(),
    };
    draw(&shell, cx, |s| {
        s.news.as_mut().unwrap().notes = Some(vec![note("0.4.0"), note("0.3.1")]);
    });
    cx.simulate_keystrokes("escape");
    shell.read_with(cx, |s, _| assert!(s.news.is_none()));
}
