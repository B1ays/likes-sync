//! Offline benchmark of Google Photos database ingestion (no network or real library).
//! Run: cargo run -p likes-core --example google_scan_bench --release
use anyhow::Result;
use likes_core::{db::Db, model::*};
use std::time::Instant;

fn main() -> Result<()> {
    let count = 10_000;
    let items: Vec<Post> = (0..count)
        .map(|i| {
            let id = format!("fixture-{i}");
            let url = format!("https://example.invalid/{id}");
            Post {
                platform: Platform::GooglePhotos,
                id,
                author: "fixture".into(),
                title: String::new(),
                permalink: url.clone(),
                created_at: None,
                community: None,
                nsfw: false,
                media: vec![MediaRef { url, kind: MediaKind::Image }],
            }
        })
        .collect();
    let mut old = Db::open_in_memory()?;
    let mut batch = Db::open_in_memory()?;
    for pass in ["initial", "rescan"] {
        let start = Instant::now();
        for (i, p) in items.iter().enumerate() {
            old.upsert_post(p, Source::GooglePhotosLibrary, count - i as i64, false)?;
        }
        let old_time = start.elapsed();
        let start = Instant::now();
        for (i, page) in items.chunks(200).enumerate() {
            batch.upsert_google_page(page, count - (i * 200) as i64, false, || false)?;
        }
        let batch_time = start.elapsed();
        assert_eq!(old.pending_count()?, count as u64);
        assert_eq!(batch.pending_count()?, count as u64);
        println!(
            "{pass}: one-row transactions {old_time:?}; batched {batch_time:?}; {:.2}x",
            old_time.as_secs_f64() / batch_time.as_secs_f64()
        );
    }
    Ok(())
}
