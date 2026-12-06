//! Developer CLI for duckly. Uses only the public engine handle.
//!
//! ```text
//! duckly-cli [--data DIR | --memory] <command>
//!   addon add <manifest-url> [--yes]
//!   addon list
//!   addon remove <provider-id>
//!   search <text...>
//!   meta <movie|series> <id>
//!   streams <movie|series> <video-id>
//!   play <movie|series> <video-id> [n]
//! ```

use std::error::Error;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use duckly::model::{ContentType, MediaRef, ProviderId, VideoRef};
use duckly::protocol::{Command, Loadable, View};
use duckly::{EngineHandle, Options, Playback, Subscription};

const USAGE: &str = "usage: duckly-cli [--data DIR | --memory] <command>
  addon add <manifest-url> [--yes]   install an addon (shows a preview first)
  addon list                         installed addons and their health
  addon remove <provider-id>         uninstall
  search <text...>                   search every addon
  meta <movie|series> <id>           details, e.g. `meta movie tt0000001`
  streams <movie|series> <video-id>  ranked streams, e.g. `streams series tt0000002:1:1`
  play <movie|series> <video-id> [n] prepare stream n (default 1) for a player";

type Res = Result<(), Box<dyn Error>>;

fn default_data_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".duckly"))
        .unwrap_or_else(|| PathBuf::from(".duckly"))
}

/// Waits for a view that satisfies `done`; `None` if the engine stopped.
async fn settle(sub: &mut Subscription, done: impl Fn(&View) -> bool) -> Option<Arc<View>> {
    sub.wait_until(done).await
}

fn confirm(question: &str) -> bool {
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line).is_ok();
    read && matches!(line.trim(), "y" | "Y" | "yes")
}

async fn addon_add(h: &EngineHandle, url: &str, yes: bool) -> Res {
    let preview = h.install_addon(url).await?;
    println!(
        "{} v{}  ({})",
        preview.name, preview.version, preview.domain
    );
    println!(
        "  serves: {} for {}",
        preview.resources.join(", "),
        preview.types.join(", ")
    );
    for w in &preview.warnings {
        println!("  warning: {w}");
    }
    for e in &preview.errors {
        println!("  error: {e}");
    }
    if !preview.errors.is_empty() {
        return Err("cannot install".into());
    }
    if !yes && !confirm("Install?") {
        println!("not installed");
        return Ok(());
    }
    let id = h.confirm_install(&preview).await?;
    println!("installed as {id}");
    Ok(())
}

async fn addon_list(h: &EngineHandle) -> Res {
    let mut sub = h.addons();
    let view = settle(&mut sub, |v| matches!(v, View::Addons(_))).await;
    let Some(View::Addons(v)) = view.as_deref() else {
        return Ok(());
    };
    if v.providers.is_empty() {
        println!("no addons yet: duckly-cli addon add <manifest-url>");
    }
    for p in &v.providers {
        let on = if p.enabled { "on " } else { "off" };
        println!(
            "{on} {:<18} {} v{}  {:?}",
            p.id.as_str(),
            p.name,
            p.version,
            p.health.state
        );
    }
    for w in &v.overlap {
        let ids: Vec<&str> = w.providers.iter().map(ProviderId::as_str).collect();
        println!(
            "note: {} ({}*) served by {}; set priority or disable one",
            w.content_type,
            w.prefix,
            ids.join(", ")
        );
    }
    Ok(())
}

async fn search(h: &EngineHandle, text: &str) -> Res {
    let mut sub = h.search(text);
    let view = settle(&mut sub, |v| matches!(v, View::Search(s) if s.complete)).await;
    if let Some(View::Search(v)) = view.as_deref() {
        if v.outcomes.is_empty() {
            println!("no addons installed yet: duckly-cli addon add <manifest-url>");
        }
        for hit in v.hits.iter().take(20) {
            let year = hit.year_text.as_deref().unwrap_or("");
            let also = if hit.also_from.is_empty() {
                String::new()
            } else {
                format!("  (+{} more)", hit.also_from.len())
            };
            println!(
                "{:<10} {:<14} {} {year}{also}",
                hit.media.content_type.as_str(),
                hit.media.id,
                hit.title
            );
        }
        println!();
    }
    println!("{}", h.explain(&sub));
    Ok(())
}

async fn meta(h: &EngineHandle, media: MediaRef) -> Res {
    let mut sub = h.meta(media);
    let view = settle(
        &mut sub,
        |v| matches!(v, View::Meta(m) if !matches!(m.state, Loadable::Loading | Loadable::Idle)),
    )
    .await;
    match view.as_deref() {
        Some(View::Meta(m)) => match &m.state {
            Loadable::Ready(d) => {
                println!("{}  [{}]", d.title, d.provider);
                if let Some(text) = &d.description {
                    println!("{text}");
                }
                if !d.genres.is_empty() {
                    println!("genres: {}", d.genres.join(", "));
                }
                for v in d.videos.iter().take(30) {
                    let se = match (v.season, v.episode) {
                        (Some(s), Some(e)) => format!("S{s:02}E{e:02}"),
                        _ => String::new(),
                    };
                    println!("  {se:<7} {:<22} {}", v.id, v.title);
                }
            }
            Loadable::Failed(e) => println!("failed: {}", e.message),
            _ => {}
        },
        _ => println!("no answer"),
    }
    println!("{}", h.explain(&sub));
    Ok(())
}

async fn ranked_streams(h: &EngineHandle, video: VideoRef) -> Option<(Subscription, Arc<View>)> {
    let mut sub = h.streams(video);
    let view = settle(&mut sub, |v| matches!(v, View::Streams(s) if s.complete)).await?;
    Some((sub, view))
}

async fn streams(h: &EngineHandle, video: VideoRef) -> Res {
    let Some((sub, view)) = ranked_streams(h, video).await else {
        return Ok(());
    };
    if let View::Streams(v) = view.as_ref() {
        for (i, r) in v.items.iter().enumerate() {
            let name = r
                .stream
                .raw_name
                .as_deref()
                .unwrap_or("-")
                .replace('\n', " ");
            let title = r
                .stream
                .raw_title
                .as_deref()
                .unwrap_or("")
                .replace('\n', " ");
            println!(
                "{:>2}. {:>4}  {name} | {title}  [{}]",
                i + 1,
                r.score,
                r.stream.provider
            );
            let reasons: Vec<String> = r
                .reasons
                .iter()
                .map(|x| format!("{} {:+}", x.label, x.points))
                .collect();
            println!("          {}", reasons.join(", "));
        }
        if !v.unsupported.is_empty() {
            println!(
                "({} more this build cannot play, e.g. torrents)",
                v.unsupported.len()
            );
        }
        println!();
    }
    println!("{}", h.explain(&sub));
    Ok(())
}

async fn play(h: &EngineHandle, video: VideoRef, n: usize) -> Res {
    let Some((sub, view)) = ranked_streams(h, video.clone()).await else {
        return Ok(());
    };
    let View::Streams(v) = view.as_ref() else {
        return Ok(());
    };
    let Some(choice) = v.items.get(n.saturating_sub(1)) else {
        return Err(format!("there is no stream {n} ({} playable)", v.items.len()).into());
    };
    match h.prepare_playback(choice.stream.id.clone(), video).await? {
        Playback::Play(handle) => {
            println!("{}", handle.title);
            if let duckly::protocol::PlayTarget::Direct { url, headers } = &handle.target {
                println!("open in a player: {url}");
                for (k, val) in headers {
                    println!("  header {k}: {val}");
                }
            }
            if let Some(at) = handle.start_at {
                println!("resume at {} s", at.as_secs());
            }
        }
        Playback::External(url) => println!("open in the browser: {url}"),
    }
    drop(sub);
    Ok(())
}

fn content_type(arg: Option<&String>) -> Result<ContentType, Box<dyn Error>> {
    match arg.map(String::as_str) {
        Some(t) if !t.is_empty() => Ok(ContentType::new(t)),
        _ => Err(USAGE.into()),
    }
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run() -> Res {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut options = Options {
        data_dir: Some(default_data_dir()),
        ..Options::default()
    };
    if args.first().map(String::as_str) == Some("--memory") {
        args.remove(0);
        options.data_dir = None;
    } else if args.first().map(String::as_str) == Some("--data") && args.len() > 1 {
        args.remove(0);
        options.data_dir = Some(PathBuf::from(args.remove(0)));
    }
    let yes = args.iter().any(|a| a == "--yes");
    args.retain(|a| a != "--yes");

    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if words.is_empty() || words == ["help"] || words == ["--help"] {
        println!("{USAGE}");
        return Ok(());
    }

    let engine = duckly::start(options).await?;
    let h = engine.handle();
    let result = match words.as_slice() {
        ["addon", "add", url] => addon_add(&h, url, yes).await,
        ["addon", "list"] => addon_list(&h).await,
        ["addon", "remove", id] => h
            .dispatch(Command::RemoveAddon(ProviderId::new(*id)))
            .await
            .map_err(Into::into),
        ["search", ..] => search(&h, &args.get(1..).unwrap_or_default().join(" ")).await,
        ["meta", _, id] => meta(&h, MediaRef::new(content_type(args.get(1))?, *id)).await,
        ["streams", _, id] => streams(&h, VideoRef::new(content_type(args.get(1))?, *id)).await,
        ["play", _, id] => play(&h, VideoRef::new(content_type(args.get(1))?, *id), 1).await,
        ["play", _, id, n] => {
            let n: usize = n.parse().map_err(|_| USAGE)?;
            play(&h, VideoRef::new(content_type(args.get(1))?, *id), n).await
        }
        _ => Err(USAGE.into()),
    };
    drop(h);
    engine.shutdown().await;
    result
}
