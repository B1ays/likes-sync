//! Finding pictures by a description. The model that reads it is loaded for the first one and
//! goes away when nobody has asked for a while.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use likes_classifier::words::{Words, for_pictures, for_tags};
use likes_classifier::{AssetPaths, WordsPaths, assets};
use likes_core::model::{AiLevel, Component, MediaQuery, SearchResult, TagCount, TagKind};
use likes_core::t;

use crate::app::App;

/// The model stays loaded this long after the last description: it takes about 700 MB.
const KEEP: Duration = Duration::from_secs(180);
/// A tag has to be on this many files to be suggested.
const TAG_FILES: u64 = 5;
/// A tag this close to a description means nearly the same.
const TAG_CLOSE: f32 = 0.4;
const TAGS_SUGGESTED: usize = 3;
/// How many numbers there are for a tag.
const NUMBERS: usize = 768;

#[derive(Default)]
pub(crate) struct State {
    loaded: Mutex<Option<Loaded>>,
    /// The last description: the same one is asked for again with every filter.
    last: Mutex<Option<(String, Vec<f32>)>>,
    /// What the names of tags mean; None until the file is read.
    tags: Mutex<Option<HashMap<String, Vec<i8>>>>,
    learning: AtomicBool,
}

struct Loaded {
    words: Words,
    used: Instant,
}

/// A failure in one description must not end all the others.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The description in the query, if pictures are to be found by it.
pub(crate) fn asked(query: &MediaQuery) -> Option<String> {
    let text = query.description.as_deref().filter(|_| query.similar_to.is_none())?;
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

pub(crate) async fn search(
    app: &Arc<App>,
    query: MediaQuery,
    text: String,
) -> Result<SearchResult> {
    let embedded = embed(app, &text).await?;
    let direction = for_pictures(&text, &embedded);
    let mut found = app.with_db(move |db| db.search_described(&query, &direction)).await?;
    let tags = app.read_db(|db| db.top_tags(Some(TagKind::General), 20_000)).await?;
    let tags: Vec<_> = tags.into_iter().take_while(|t| t.files >= TAG_FILES).collect();
    let known = {
        let app = app.clone();
        let task = tokio::task::spawn_blocking(move || {
            let mut known = lock(&app.words.tags);
            let known = known.get_or_insert_with(|| {
                read_tags().unwrap_or_else(|e| {
                    tracing::warn!("meanings of tags not read: {e:#}");
                    HashMap::new()
                })
            });
            let suggested = suggest(&for_tags(&embedded), &tags, known);
            let new: Vec<_> =
                tags.into_iter().map(|t| t.name).filter(|t| !known.contains_key(t)).collect();
            (suggested, new)
        });
        task.await.context("tags not compared")?
    };
    found.suggested = known.0;
    if !known.1.is_empty() {
        learn(app, known.1);
    }
    Ok(found)
}

async fn embed(app: &Arc<App>, text: &str) -> Result<Vec<f32>> {
    // also when the answer is known: the features may be off by now
    let dir = likes_core::paths::models_dir()?;
    if app.settings().ai() != AiLevel::Full {
        bail!(t!(error.description_off));
    }
    let needed = [Component::SiglipText, Component::Runtime];
    if !needed.into_iter().all(|c| assets::installed(&dir, c)) {
        bail!(t!(error.description_model));
    }
    if let Some((last, v)) = &*lock(&app.words.last)
        && last == text
    {
        return Ok(v.clone());
    }
    load(app, dir).await?;
    let (app, text) = (app.clone(), text.to_owned());
    tokio::task::spawn_blocking(move || {
        let v = with_words(&app, |w| w.embed(&text)).context("the model was unloaded")??;
        *lock(&app.words.last) = Some((text, v.clone()));
        Ok(v)
    })
    .await?
}

/// Works with the loaded model; None when there is none.
fn with_words<T>(app: &App, work: impl FnOnce(&mut Words) -> T) -> Option<T> {
    let mut loaded = lock(&app.words.loaded);
    let loaded = loaded.as_mut()?;
    loaded.used = Instant::now();
    Some(work(&mut loaded.words))
}

async fn load(app: &Arc<App>, dir: PathBuf) -> Result<()> {
    let ready = {
        let app = app.clone();
        move || with_words(&app, |_| ()).is_some()
    };
    // the model may be busy with the tags
    if tokio::task::spawn_blocking(ready.clone()).await? {
        return Ok(());
    }
    let _preparing = crate::sync::PREPARING.lock().await;
    if tokio::task::spawn_blocking(ready).await? {
        return Ok(());
    }
    let accel = crate::sync::accel(&app.settings(), &dir);
    let words = tokio::task::spawn_blocking(move || {
        Words::load(&WordsPaths::in_dir(&dir), &AssetPaths::in_dir(&dir), &accel)
    })
    .await??;
    *lock(&app.words.loaded) = Some(Loaded { words, used: Instant::now() });
    let app = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let app = app.clone();
            let gone = tokio::task::spawn_blocking(move || {
                let mut loaded = lock(&app.words.loaded);
                if loaded.as_ref().is_some_and(|l| l.used.elapsed() >= KEEP) {
                    *loaded = None;
                }
                loaded.is_none()
            });
            if gone.await.unwrap_or(true) {
                break;
            }
        }
    });
    Ok(())
}

/// The tags that mean the same as the description, the closest first.
fn suggest(wanted: &[f32], tags: &[TagCount], known: &HashMap<String, Vec<i8>>) -> Vec<TagCount> {
    let mut close: Vec<(f32, &TagCount)> = tags
        .iter()
        .filter_map(|t| {
            let v = known.get(&t.name)?;
            let (mut product, mut length) = (0f32, 0f32);
            for (v, w) in v.iter().zip(wanted) {
                product += *v as f32 * w;
                length += (*v as f32).powi(2);
            }
            let close = product / length.sqrt().max(f32::MIN_POSITIVE);
            (close >= TAG_CLOSE).then_some((close, t))
        })
        .collect();
    close.sort_by(|a, b| b.0.total_cmp(&a.0));
    close.into_iter().take(TAGS_SUGGESTED).map(|(_, t)| t.clone()).collect()
}

/// Finds out in the background what these tags mean: some twenty milliseconds for each.
fn learn(app: &Arc<App>, names: Vec<String>) {
    if app.words.learning.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let mut learnt = 0;
        for name in names {
            let v = match with_words(&app, |w| w.embed(&name)) {
                Some(Ok(v)) => for_tags(&v),
                Some(Err(e)) => {
                    tracing::warn!("meaning of a tag: {e:#}");
                    break;
                }
                None => break,
            };
            let max = v.iter().fold(f32::MIN_POSITIVE, |m, v| m.max(v.abs()));
            let v = v.iter().map(|v| (v / max * 127.).round() as i8).collect();
            if let Some(known) = &mut *lock(&app.words.tags) {
                known.insert(name, v);
                learnt += 1;
            }
            // a description that waits for the model gets it now
            std::thread::sleep(Duration::from_millis(1));
        }
        if learnt > 0 {
            let known = lock(&app.words.tags).clone().unwrap_or_default();
            if let Err(e) = write_tags(&known) {
                tracing::warn!("meanings of tags not saved: {e:#}");
            }
            app.emit(likes_ipc::Event::SettingsChanged); // UI refreshes lists
        }
        app.words.learning.store(false, Ordering::SeqCst);
    });
}

/// Beside the model, whose numbers these are: its name is in the name of the file.
fn tags_file() -> Result<PathBuf> {
    Ok(likes_core::paths::models_dir()?.join("siglip2-text-q4f16.tags"))
}

fn read_tags() -> Result<HashMap<String, Vec<i8>>> {
    match std::fs::File::open(tags_file()?) {
        Ok(f) => parse_tags(std::io::BufReader::new(f)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
        Err(e) => Err(e.into()),
    }
}

/// For each tag the length of its name in two bytes, the name and the numbers.
fn parse_tags(mut from: impl Read) -> Result<HashMap<String, Vec<i8>>> {
    let mut out = HashMap::new();
    let mut length = [0; 2];
    while from.read(&mut length[..1])? == 1 {
        from.read_exact(&mut length[1..])?;
        let mut name = vec![0; u16::from_le_bytes(length).into()];
        from.read_exact(&mut name)?;
        let mut numbers = vec![0; NUMBERS];
        from.read_exact(&mut numbers)?;
        out.insert(String::from_utf8(name)?, numbers.into_iter().map(|b| b as i8).collect());
    }
    Ok(out)
}

fn tags_bytes(tags: &HashMap<String, Vec<i8>>) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, numbers) in tags {
        let Ok(length) = u16::try_from(name.len()) else { continue };
        out.extend(length.to_le_bytes());
        out.extend(name.as_bytes());
        out.extend(numbers.iter().map(|v| *v as u8));
    }
    out
}

fn write_tags(tags: &HashMap<String, Vec<i8>>) -> Result<()> {
    let path = tags_file()?;
    // the models may all be next to the program
    std::fs::create_dir_all(likes_core::paths::models_dir()?)?;
    let new = path.with_extension("tags.new");
    let mut file = std::fs::File::create(&new)?;
    file.write_all(&tags_bytes(tags))?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(new, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(at: usize, value: i8) -> Vec<i8> {
        let mut v = vec![0; NUMBERS];
        (v[at], v[at + 1]) = (100, value);
        v
    }

    #[test]
    fn tags_are_read_as_written() {
        let tags: HashMap<_, _> =
            [("rain".into(), numbers(1, -5)), ("дождь".into(), numbers(7, 9))].into();
        let bytes = tags_bytes(&tags);
        assert_eq!(parse_tags(&bytes[..]).unwrap(), tags);
        assert!(parse_tags(&bytes[..bytes.len() - 1]).is_err());
        assert!(parse_tags(&[][..]).unwrap().is_empty());
    }

    #[test]
    fn suggests_only_tags_that_mean_the_same() {
        let tag = |name: &str| TagCount { kind: TagKind::General, name: name.into(), files: 9 };
        let known: HashMap<_, _> = [
            ("near".into(), numbers(0, 60)),
            ("same".into(), numbers(0, 0)),
            ("far".into(), numbers(5, 0)),
        ]
        .into();
        let mut wanted = vec![0.; NUMBERS];
        wanted[0] = 1.;
        let tags = ["far", "near", "unknown", "same"].map(tag);
        assert_eq!(suggest(&wanted, &tags, &known), ["same", "near"].map(tag));
    }

    #[test]
    fn a_picture_goes_before_a_description() {
        let query = |text: &str, similar_to| MediaQuery {
            description: Some(text.into()),
            similar_to,
            ..Default::default()
        };
        assert_eq!(asked(&query("  a cat  at the window ", None)).unwrap(), "a cat at the window");
        assert_eq!(asked(&query("a cat", Some(1))), None);
        assert_eq!(asked(&query("  ", None)), None);
        assert_eq!(asked(&MediaQuery::default()), None);
    }
}
