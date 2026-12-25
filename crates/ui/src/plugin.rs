//! `likes-sync plugin check <folder>`: for authors of plugins. See docs/PLUGINS.md.

use std::path::Path;

use likes_core::t;

/// `args`: what follows `plugin` on the command line. Returns the exit code.
pub fn main(args: &[String]) -> i32 {
    let [command, folder] = args else { return usage() };
    if command != "check" {
        return usage();
    }
    let checked = tokio::runtime::Runtime::new()
        .map_err(anyhow::Error::from)
        .and_then(|rt| rt.block_on(likes_plugins::check(Path::new(folder))));
    match checked {
        Ok(d) => {
            let m = d.manifest;
            let feeds: Vec<String> = m.feeds.iter().map(|f| m.feed_name(&f.key)).collect();
            println!(
                "{}",
                t!(
                    cli.plugin_ok,
                    title = m.title,
                    version = m.version,
                    feeds = feeds.join(", "),
                    hosts = m.hosts.join(", ")
                )
            );
            0
        }
        Err(e) => {
            eprintln!("{}", t!(cli.error, e = format_args!("{e:#}")));
            1
        }
    }
}

fn usage() -> i32 {
    eprintln!("{}", t!(cli.plugin_usage));
    2
}
