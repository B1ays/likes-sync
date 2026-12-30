//! The page of the user's own folders in all its states, and what each button asks of the
//! daemon.

use gpui_kit::TestAppContext;
use likes_core::model::{
    AddingFiles, CountBytes, DaemonStatus, LocalFolder, LocalPlan, OWN_FILES, Platform, Source,
    SyncPhase,
};
use likes_core::protocol::Request;

use super::{Chosen, ask, change, confirm, facts, given, typed};
use crate::eta::tests::status;
use crate::pages::service::form_tests::{PLACES, SERVICES, draw, open};
use crate::shell::Page;

const PAGE: Page = Page::Service(Platform::LOCAL);

fn folder(id: i64, present: bool, skipped: &[&str]) -> LocalFolder {
    LocalFolder {
        id,
        path: format!("/pictures/{id}"),
        files: 40,
        bytes: 1 << 20,
        skipped: skipped.iter().map(|s| s.to_string()).collect(),
        present,
        checked_at: None,
    }
}

fn plan(parts: &[(&str, u64)]) -> LocalPlan {
    let part = |(key, files): &(&str, u64)| CountBytes {
        key: key.to_string(),
        files: *files,
        bytes: files << 10,
    };
    LocalPlan { path: "/pictures/new".into(), parts: parts.iter().map(part).collect() }
}

#[test]
fn what_is_left_out_is_named() {
    let of = |skipped: &[&str]| facts(&folder(1, true, skipped));
    assert_eq!(of(&[]), "40 файлов");
    assert_eq!(of(&["Drafts"]), "40 файлов · без подпапки Drafts");
    assert_eq!(
        of(&[OWN_FILES, "a", "b"]),
        "40 файлов · без подпапок a, b · без файлов в самой папке"
    );
}

#[gpui_kit::test]
fn folders_are_added_changed_and_removed(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    for place in PLACES {
        let (shell, asked, cx) = open(cx, place);
        for list in [None, Some(vec![]), Some(vec![folder(1, true, &["a"]), folder(2, false, &[])])]
        {
            for compact in [false, true] {
                for adding in [None, Some(AddingFiles { folder: 1, done: 0, total: 0 })] {
                    for page in [PAGE, Page::Sources, Page::Overview, Page::Storage] {
                        draw(&shell, cx, |s| {
                            s.compact = compact;
                            s.local.list = list.clone();
                            s.local.error = Some((None, "no".into()));
                            s.status = Some(DaemonStatus {
                                current_source: adding.as_ref().map(|_| Source::LOCAL_FOLDERS),
                                adding: adding.clone(),
                                ..status(SyncPhase::Fetching, 0)
                            });
                            s.page = page;
                        });
                    }
                }
            }
        }

        // the questions are drawn, and are gone with the page
        draw(&shell, cx, |s| {
            s.status = None;
            s.page = PAGE;
        });
        for (id, parts) in
            [(None, &[(OWN_FILES, 1), ("a", 2)][..]), (Some(1), &[("a", 2)]), (None, &[])]
        {
            draw(&shell, cx, |s| {
                let skipped = ["a".to_string()].into();
                s.local.chosen = Some(Chosen { id, plan: plan(parts), skipped });
            });
            shell.read_with(cx, |s, _| assert!(s.local.chosen.is_some()));
        }
        draw(&shell, cx, |s| {
            s.local.chosen = None;
            s.local.removing = Some(1);
        });
        shell.read_with(cx, |s, _| {
            assert_eq!(s.local.removing, Some(1));
            // a new folder and the one that is not found
            assert_eq!(s.local.fields.len(), if s.caps.local { 0 } else { 2 });
        });
        draw(&shell, cx, |s| s.page = Page::Sources);
        shell.read_with(cx, |s, _| {
            assert!(s.local.removing.is_none() && s.local.fields.is_empty());
            assert!(s.local.list.is_some());
        });
        draw(&shell, cx, |s| s.page = PAGE);

        asked.borrow_mut().clear();
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                let input = s.local.fields.iter().find(|f| f.of.is_none()).map(|f| f.input.clone());
                match input {
                    Some(input) => {
                        input.update(cx, |i, cx| i.set_value(" /new ", window, cx));
                        typed(s, None, cx);
                    }
                    None => given(s, None, "/new".into(), cx),
                }
                // a second question waits for the answer to the first
                ask(s, None, "/other".into(), cx);
            })
        });
        cx.run_until_parked();
        // the stand-in daemon refuses: the reason is shown
        shell.read_with(cx, |s, _| {
            assert!(!s.local.busy);
            assert_eq!(s.local.error, Some((None, "no daemon".into())));
        });
        for id in [None, Some(1)] {
            shell.update(cx, |s, cx| {
                let skipped = ["a".to_string()].into();
                s.local.chosen = Some(Chosen { id, plan: plan(&[("a", 2), ("b", 1)]), skipped });
                confirm(s, cx);
            });
            cx.run_until_parked();
            // what was chosen is still there to try again
            shell.read_with(cx, |s, _| {
                assert!(s.local.chosen.is_some());
                assert_eq!(s.local.error.as_ref().unwrap().0, id);
            });
        }
        shell.update(cx, |s, cx| given(s, Some(2), "/there".into(), cx));
        cx.run_until_parked();
        shell.update(cx, |s, cx| {
            change(s, Some(1), Request::RemoveLocalFolder { id: 1 }, cx);
        });
        cx.run_until_parked();
        let skipped = vec!["a".to_string()];
        let sent = [
            Request::PlanLocalFolder { path: "/new".into() },
            Request::AddLocalFolder { path: "/pictures/new".into(), skipped: skipped.clone() },
            Request::SetLocalSkipped { id: 1, skipped },
            Request::MoveLocalFolder { id: 2, path: "/there".into() },
            Request::RemoveLocalFolder { id: 1 },
        ];
        assert_eq!(format!("{:?}", asked.borrow()), format!("{sent:?}"));
    }
}
