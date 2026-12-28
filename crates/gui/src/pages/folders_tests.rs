//! The folders that are not found, drawn on both pages and pointed at a new place.

use gpui_kit::TestAppContext;
use likes_core::model::{StorageFolder, StorageStats};
use likes_core::protocol::Request;

use super::{pick, point, typed};
use crate::pages::service::form_tests::{PLACES, SERVICES, draw, open};
use crate::shell::Page;

fn stats(folders: &[(&str, bool)]) -> StorageStats {
    let folders = folders
        .iter()
        .map(|(path, present)| StorageFolder { path: (*path).into(), files: 3, present: *present })
        .collect();
    StorageStats { folders, ..Default::default() }
}

#[gpui_kit::test]
fn a_missing_folder_is_pointed_at_its_new_place(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    for place in PLACES {
        let (shell, asked, cx) = open(cx, place);
        for folders in [&[("/a", false)][..], &[("/a", false), ("/b", true)], &[("/b", true)]] {
            for compact in [false, true] {
                for page in [Page::Overview, Page::Storage] {
                    draw(&shell, cx, |s| {
                        s.compact = compact;
                        s.stats = Some(stats(folders));
                        s.page = page;
                    });
                }
            }
            // a field for each missing folder, and only in a browser
            let fields = shell.read_with(cx, |s, _| s.folders.fields.len());
            let missing = folders.iter().filter(|(_, present)| !present).count();
            assert_eq!(fields, if place.0 { 0 } else { missing });
        }

        draw(&shell, cx, |s| s.stats = Some(stats(&[("/a", false)])));
        asked.borrow_mut().clear();
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                if s.caps.local {
                    // nothing is chosen: nothing is asked
                    pick(s, "/a".into(), cx);
                    return point(s, "/a".into(), "/new".into(), cx);
                }
                typed(s, "/a", cx);
                assert!(s.folders.moving.is_none(), "an empty field sends nothing");
                let input = s.folders.fields[0].input.clone();
                input.update(cx, |i, cx| i.set_value(" /new ", window, cx));
                typed(s, "/a", cx);
            })
        });
        cx.run_until_parked();
        let sent = Request::MoveFolder { old: "/a".into(), new: "/new".into() };
        assert_eq!(format!("{:?}", asked.borrow()), format!("{:?}", [sent]));
        // the stand-in daemon refuses: the reason is shown and it can be tried again
        shell.read_with(cx, |s, _| {
            assert!(s.folders.moving.is_none());
            assert_eq!(s.folders.error, Some(("/a".into(), "no daemon".into())));
        });
    }
}
