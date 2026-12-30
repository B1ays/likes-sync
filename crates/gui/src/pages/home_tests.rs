//! The folder of a service in all its states, and what each button asks of the daemon.

use gpui_kit::TestAppContext;
use likes_core::model::{
    DaemonStatus, FolderPlan, Misplaced, MovingFiles, Platform, StorageFolder, StorageStats,
    SyncPhase,
};
use likes_core::protocol::Request;

use super::{Chosen, ask, confirm, move_rest, offer_common, owners, typed};
use crate::eta::tests::status;
use crate::pages::service::form_tests::{PLACES, SERVICES, draw, open};
use crate::shell::Page;

fn chosen(whose: Option<Platform>, copies: u64) -> Option<Chosen> {
    let plan =
        FolderPlan { files: 5, bytes: 2048, copies, free: Some(1 << 30), path: "/own".into() };
    Some(Chosen { whose, path: Some("/own".into()), plan })
}

fn stats(present: bool) -> StorageStats {
    let folder = |path: &str, present| StorageFolder { path: path.into(), files: 3, present };
    let left = |platform| Misplaced { platform, files: 4, bytes: 1024 };
    StorageStats {
        folders: vec![folder("/own", present), folder("/old", true)],
        misplaced: vec![left(None), left(Some(Platform::PIXIV))],
        ..Default::default()
    }
}

#[gpui_kit::test]
fn a_folder_is_chosen_and_files_follow(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    let pixiv = Some(Platform::PIXIV);
    for place in PLACES {
        let (shell, asked, cx) = open(cx, place);
        for own in [None, Some("/own")] {
            for (compact, present) in [(false, true), (true, true), (false, false), (true, false)] {
                for (total, cancelling) in [(None, false), (Some(0), false), (Some(9), true)] {
                    for page in [Page::Service(Platform::PIXIV), Page::Storage, Page::Settings] {
                        draw(&shell, cx, |s| {
                            s.compact = compact;
                            s.stats = Some(stats(present));
                            s.settings.platform_mut(Platform::PIXIV).folder = own.map(Into::into);
                            let moving = total.map(|total| MovingFiles {
                                platform: pixiv,
                                done: 0,
                                total,
                                cancelling,
                            });
                            s.status = Some(DaemonStatus { moving, ..status(SyncPhase::Idle, 0) });
                            s.homes.error = Some((pixiv, "no".into()));
                            s.page = page;
                        });
                    }
                }
            }
        }
        shell.read_with(cx, |s, _| {
            assert_eq!(owners(s, "/own"), "Pixiv");
            assert_eq!(owners(s, "/old"), likes_core::t!(home.earlier));
        });

        // a question is drawn, and is gone with the page
        draw(&shell, cx, |s| {
            s.status = None;
            s.page = Page::Service(Platform::PIXIV);
            s.homes.chosen = chosen(pixiv, 2);
        });
        shell.read_with(cx, |s, _| assert!(s.homes.chosen.is_some()));
        draw(&shell, cx, |s| s.page = Page::Storage);
        shell.read_with(cx, |s, _| assert!(s.homes.chosen.is_none()));
        // the one about the folder of all stays in the settings
        draw(&shell, cx, |s| {
            s.homes.chosen = chosen(None, 0);
            s.page = Page::Settings;
        });
        shell.read_with(cx, |s, _| assert!(s.homes.chosen.is_some()));

        draw(&shell, cx, |s| s.page = Page::Service(Platform::PIXIV));
        asked.borrow_mut().clear();
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                assert_eq!(s.homes.field.is_some(), !s.caps.local);
                if let Some((_, input, _)) = &s.homes.field {
                    input.clone().update(cx, |i, cx| i.set_value(" /new ", window, cx));
                    typed(s, Platform::PIXIV, cx);
                } else {
                    ask(s, pixiv, Some("/new".into()), cx);
                }
                ask(s, pixiv, None, cx);
            })
        });
        cx.run_until_parked();
        let plan = |platform, path: Option<&str>| Request::PlanFolder {
            platform,
            path: path.map(Into::into),
        };
        // a second question waits for the answer to the first
        assert_eq!(format!("{:?}", asked.borrow()), format!("{:?}", [plan(pixiv, Some("/new"))]));
        // the stand-in daemon refuses: the reason is shown
        shell.read_with(cx, |s, _| {
            assert!(!s.homes.busy);
            assert_eq!(s.homes.error, Some((pixiv, "no daemon".into())));
        });

        asked.borrow_mut().clear();
        for whose in [pixiv, None] {
            shell.update(cx, |s, cx| {
                s.homes.chosen = chosen(whose, 0);
                confirm(s, cx);
                assert!(s.homes.chosen.is_none());
            });
            cx.run_until_parked();
        }
        shell.update(cx, |s, cx| {
            move_rest(s, pixiv, cx);
            offer_common(s, cx);
        });
        cx.run_until_parked();
        let sent = [
            Request::SetFolder { platform: pixiv, path: Some("/own".into()), move_files: true },
            Request::MoveFiles { platform: None },
            Request::MoveFiles { platform: pixiv },
            plan(None, None),
        ];
        assert_eq!(format!("{:?}", asked.borrow()), format!("{sent:?}"));
    }
}
