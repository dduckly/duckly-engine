//! Developer CLI for duckly. Uses only the public engine handle.
//!
//! ```text
//! duckly-cli [--data DIR | --memory] <command>
//!   addon add <manifest-url> [--yes] [--local]
//!   addon list
//!   addon remove <provider-id>
//!   addon refresh <provider-id>
//!   addon scope <provider-id> all|catalog,meta,stream,subtitles
//!   addon hash <provider-id> on|off
//!   home
//!   prefs
//!   library
//!   library add|remove <type> <id>
//!   prefs quality 2160p|1080p|720p|480p|auto
//!   prefs subs|audio <lang,lang...>|none
//!   image <url>
//!   downloads
//!   downloads keep|seed <id> on|off
//!   downloads remove <id>
//!   downloads pause|continue <id>
//!   downloads pause-all|continue-all
//!   downloads play <id>
//!   search <text...>
//!   meta <movie|series> <id>
//!   streams <movie|series> <video-id>
//!   play <movie|series> <video-id> [n] [--keep]
//! ```

use std::error::Error;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use duckly::model::{
    AudioChannels, ContentType, LangTag, MediaRef, Preferences, ProviderId, Resolution,
    ResourceKind, VideoRef,
};
use duckly::protocol::{Command, Loadable, View};
use duckly::{EngineHandle, Options, Playback, Subscription, human_bytes};

const USAGE: &str = "usage: duckly-cli [--data DIR | --memory] <command>
  addon add <manifest-url> [--yes] [--local]
                                     install an addon (shows a preview first);
                                     --local: it runs on this machine or LAN (http ok)
  addon list                         installed addons, settings and health
  addon remove <provider-id>         uninstall
  addon refresh <provider-id>        fetch its manifest again now
  addon scope <provider-id> all|catalog,meta,stream,subtitles
                                     which requests it may receive
  addon hash <provider-id> on|off    may it receive the video file hash
  home                               the first items of every feed
  continue                           started, unfinished videos, most recent first
  prefs                              preferences the engine ranks by
  library                            saved titles, newest first
  library add|remove <type> <id>     save a title, or take it out
  prefs quality 2160p|1080p|720p|480p|auto
                                     streams at this quality come first
  prefs subs|audio <lang,lang...>|none
                                     subtitle or audio languages, best first
  image <url>                        fetch an image the way the app does (size check)
  downloads                          downloaded (torrent) files, kept and cached
  downloads keep <id> on|off         keep after watching, or return to the cache
  downloads seed <id> on|off         share a kept file with other peers
  downloads pause|continue <id>      stop or go on, without keeping it
  downloads pause-all|continue-all   the same for every download
  downloads play <id>                play it again, finished or not
  downloads remove <id>              delete a download and its files
  search <text...>                   search every addon
  meta <movie|series> <id>           details, e.g. `meta movie tt0000001`
  streams <movie|series> <video-id>  ranked streams, e.g. `streams series tt0000002:1:1`
  play <movie|series> <video-id> [n] [--keep]
                                     prepare stream n (default 1) for a player;
                                     --keep: keep a downloaded (torrent) file";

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

async fn addon_add(h: &EngineHandle, url: &str, yes: bool, local: bool) -> Res {
    let preview = if local {
        h.install_local_addon(url).await?
    } else {
        h.install_addon(url).await?
    };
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
        let mut notes = Vec::new();
        if p.local {
            notes.push("local".to_string());
        }
        if let Some(scopes) = &p.scopes {
            let names: Vec<String> = scopes
                .iter()
                .map(|r| format!("{r:?}").to_lowercase())
                .collect();
            notes.push(format!("only {}", names.join(",")));
        }
        if p.send_video_hash {
            notes.push("gets file hash".to_string());
        }
        if p.configuration_required {
            notes.push("needs setup on its configure page".to_string());
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!("  [{}]", notes.join("; "))
        };
        println!(
            "{on} {:<18} {} v{}  {:?}{notes}",
            p.id.as_str(),
            p.name,
            p.version,
            p.health.state
        );
        let serves: Vec<String> = p
            .resources
            .iter()
            .map(|r| format!("{r:?}").to_lowercase())
            .collect();
        let types: Vec<&str> = p.types.iter().map(|t| t.as_str()).collect();
        println!(
            "    {}  ({} · {}, {} catalogs)",
            p.description.as_deref().unwrap_or("-"),
            serves.join(","),
            types.join(","),
            p.catalogs.len()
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

fn parse_scopes(text: &str) -> Result<Option<Vec<ResourceKind>>, Box<dyn Error>> {
    if text == "all" {
        return Ok(None);
    }
    let mut out = Vec::new();
    for name in text.split(',') {
        out.push(match name.trim() {
            "catalog" => ResourceKind::Catalog,
            "meta" => ResourceKind::Meta,
            "stream" => ResourceKind::Stream,
            "subtitles" => ResourceKind::Subtitles,
            other => return Err(format!("unknown resource `{other}`").into()),
        });
    }
    Ok(Some(out))
}

async fn downloads(h: &EngineHandle) -> Res {
    let list = h.downloads().await;
    if list.is_empty() {
        println!("no downloads");
    }
    for d in list {
        let name = d.title.or(d.name).unwrap_or_else(|| "?".to_string());
        let progress = if d.complete {
            "complete".to_string()
        } else {
            format!("{} of {}", human_bytes(d.downloaded), human_bytes(d.size))
        };
        let mut notes = vec![if d.kept { "kept" } else { "cache" }];
        if d.seeding {
            notes.push("seeding");
        } else if d.paused {
            notes.push("paused");
        }
        if d.watching {
            notes.push("watching");
        }
        let a = &d.activity;
        let live = if a.peers > 0 {
            format!(
                "  {} peers, down {}/s, up {}/s",
                a.peers,
                human_bytes(a.down_rate),
                human_bytes(a.up_rate)
            )
        } else {
            String::new()
        };
        println!(
            "{}  {name}  {progress}  up {}{live}  [{}]",
            d.id,
            human_bytes(d.uploaded),
            notes.join(", ")
        );
    }
    Ok(())
}

async fn image(h: &EngineHandle, url: &str) -> Res {
    let url = duckly::model::Url::parse(url)?;
    let bytes = h.fetch_image(&url).await?;
    let kind = match bytes.get(..4) {
        Some([0x89, b'P', b'N', b'G']) => "png",
        Some([0xff, 0xd8, ..]) => "jpeg",
        Some([b'R', b'I', b'F', b'F']) => "webp",
        Some([b'G', b'I', b'F', _]) => "gif",
        _ => "other",
    };
    println!("image: {} bytes ({kind})", bytes.len());
    Ok(())
}

/// Shows the preferences after `change`; saves them when `change` altered them.
async fn prefs(h: &EngineHandle, change: impl FnOnce(&mut Preferences) -> Res) -> Res {
    let mut sub = h.preferences();
    let view = settle(&mut sub, |v: &View| matches!(v, View::Preferences(_))).await;
    let Some(View::Preferences(current)) = view.as_deref() else {
        return Ok(());
    };
    let mut wanted = current.clone();
    change(&mut wanted)?;
    let expected = wanted.clone().normalized();
    if expected != *current {
        h.set_preferences(wanted).await?;
    }
    let view = settle(
        &mut sub,
        |v: &View| matches!(v, View::Preferences(p) if *p == expected),
    )
    .await;
    if let Some(View::Preferences(p)) = view.as_deref() {
        let langs = |l: &[LangTag]| {
            if l.is_empty() {
                "none".to_string()
            } else {
                l.iter().map(LangTag::as_str).collect::<Vec<_>>().join(",")
            }
        };
        println!(
            "quality    {}",
            match p.quality {
                None => "auto",
                Some(Resolution::P2160) => "2160p",
                Some(Resolution::P1080) => "1080p",
                Some(Resolution::P720) => "720p",
                Some(Resolution::P480) => "480p",
                Some(_) => "other",
            }
        );
        println!("subtitles  {}", langs(&p.subtitle_langs));
        println!("audio      {}", langs(&p.audio_langs));
    }
    Ok(())
}

/// Prints the library once `change` (a title and whether it is in) shows in it.
async fn library(h: &EngineHandle, change: Option<(MediaRef, bool)>) -> Res {
    let mut sub = h.library();
    let view = settle(&mut sub, |v: &View| match (v, &change) {
        (View::Library(l), Some((media, inside))) => {
            l.items.iter().any(|i| i.media == *media) == *inside
        }
        (View::Library(_), None) => true,
        _ => false,
    })
    .await;
    let Some(View::Library(v)) = view.as_deref() else {
        return Ok(());
    };
    if v.items.is_empty() {
        println!("the library is empty: library add <type> <id>");
    }
    for item in &v.items {
        println!(
            "{:<8} {:<18} {}",
            item.media.content_type.as_str(),
            item.media.id,
            item.title
        );
    }
    Ok(())
}

async fn continue_watching(h: &EngineHandle) -> Res {
    let mut sub = h.continue_watching();
    let view = settle(&mut sub, |v: &View| matches!(v, View::Continue(_))).await;
    let Some(View::Continue(v)) = view.as_deref() else {
        return Ok(());
    };
    if v.items.is_empty() {
        println!("nothing to continue: the player has not reported a position yet");
    }
    for item in &v.items {
        let at = item.position_ms / 1000;
        let of = item
            .duration_ms
            .map(|d| format!(" of {}:{:02}", d / 60_000, (d / 1000) % 60))
            .unwrap_or_default();
        let episode = item
            .video_title
            .as_deref()
            .map(|t| format!(" - {t}"))
            .unwrap_or_default();
        println!(
            "{:<18} {}{episode}  at {}:{:02}{of}",
            item.video.id,
            item.title,
            at / 60,
            at % 60
        );
    }
    Ok(())
}

async fn home(h: &EngineHandle) -> Res {
    let mut sub = h.home();
    let loaded = |v: &View| matches!(v, View::Home(home) if home.shelves.iter().all(|s| !matches!(s.state, Loadable::Loading | Loadable::Idle)));
    let view = settle(&mut sub, loaded).await;
    let Some(View::Home(v)) = view.as_deref() else {
        return Ok(());
    };
    if v.shelves.is_empty() {
        println!("no feeds: install an addon with catalogs first");
    }
    for shelf in &v.shelves {
        println!(
            "{} · {}  [{}]",
            shelf.title, shelf.content_type, shelf.provider
        );
        match &shelf.state {
            Loadable::Ready(items) => {
                for item in items.iter().take(5) {
                    let year = item.year_text.as_deref().unwrap_or("");
                    println!("  {:<14} {} {year}", item.media.id, item.title);
                }
                if items.len() > 5 || shelf.next_skip.is_some() {
                    println!("  …");
                }
            }
            Loadable::Failed(e) => println!("  failed: {}", e.message),
            _ => println!("  (no answer)"),
        }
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
                for t in &d.trailers {
                    println!("trailer: {}  {}", t.title.as_deref().unwrap_or("-"), t.url);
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
            let a = &r.stream.attrs;
            let mut audio: Vec<String> = Vec::new();
            if let Some(format) = a.audio {
                audio.push(format!("{format:?}"));
            }
            if a.atmos {
                audio.push("Atmos".to_string());
            }
            if let Some(ch) = a.channels {
                audio.push(
                    match ch {
                        AudioChannels::Surround71 => "7.1",
                        AudioChannels::Surround51 => "5.1",
                        AudioChannels::Stereo => "2.0",
                        AudioChannels::Mono => "1.0",
                        _ => "other",
                    }
                    .to_string(),
                );
            }
            if !audio.is_empty() {
                println!("          audio: {}", audio.join(" "));
            }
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

/// Prints where to open a playback; serves gateway playbacks until Enter.
async fn show_playback(h: &EngineHandle, playback: Playback) -> Res {
    match playback {
        Playback::Play(handle) => {
            println!("{}", handle.title);
            if let Some(at) = handle.start_at {
                println!("resume at {} s", at.as_secs());
            }
            match &handle.target {
                duckly::protocol::PlayTarget::Direct { url, headers } => {
                    println!("open in a player: {url}");
                    for (k, val) in headers {
                        println!("  header {k}: {val}");
                    }
                }
                duckly::protocol::PlayTarget::Gateway { url, .. } => {
                    // The gateway lives in this process: keep it alive while the player reads.
                    println!("open in a player: {url}");
                    println!(
                        "serving it from here; press Enter to stop, or s and Enter for status"
                    );
                    loop {
                        let line = tokio::task::spawn_blocking(|| {
                            let mut line = String::new();
                            std::io::stdin().read_line(&mut line).map(|_| line)
                        })
                        .await;
                        match line {
                            Ok(Ok(line)) if line.trim() == "s" => {
                                println!("{}", h.explain_playback().await);
                            }
                            _ => break,
                        }
                    }
                    h.report(duckly::protocol::PlayerReport::Stopped).await?;
                }
                _ => println!("this build cannot open that playback target"),
            }
        }
        Playback::External(url) => println!("open in the browser: {url}"),
    }
    Ok(())
}

async fn play(h: &EngineHandle, video: VideoRef, n: usize, keep: bool) -> Res {
    let Some((sub, view)) = ranked_streams(h, video.clone()).await else {
        return Ok(());
    };
    let View::Streams(v) = view.as_ref() else {
        return Ok(());
    };
    let Some(choice) = v.items.get(n.saturating_sub(1)) else {
        return Err(format!("there is no stream {n} ({} playable)", v.items.len()).into());
    };
    if keep && !choice.can_keep {
        println!("note: this stream is not downloaded, so --keep does nothing");
    }
    let playback = h
        .prepare_playback_with(choice.stream.id.clone(), video, keep)
        .await?;
    show_playback(h, playback).await?;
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
    let local = args.iter().any(|a| a == "--local");
    let keep = args.iter().any(|a| a == "--keep");
    args.retain(|a| a != "--yes" && a != "--local" && a != "--keep");

    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if words.is_empty() || words == ["help"] || words == ["--help"] {
        println!("{USAGE}");
        return Ok(());
    }

    let engine = duckly::start(options).await?;
    let h = engine.handle();
    let result = match words.as_slice() {
        ["addon", "add", url] => addon_add(&h, url, yes, local).await,
        ["addon", "refresh", id] => h
            .dispatch(Command::RefreshAddon(ProviderId::new(*id)))
            .await
            .map_err(Into::into),
        ["addon", "scope", id, scopes] => {
            let cmd = Command::SetAddonScopes {
                provider: ProviderId::new(*id),
                scopes: parse_scopes(scopes)?,
            };
            h.dispatch(cmd).await.map_err(Into::into)
        }
        ["prefs"] => prefs(&h, |_| Ok(())).await,
        ["library"] => library(&h, None).await,
        ["library", op @ ("add" | "remove"), ty, id] => {
            let media = MediaRef::new(ContentType::new(*ty), *id);
            let add = *op == "add";
            if add {
                h.library_add(media.clone()).await?;
            } else {
                h.library_remove(media.clone()).await?;
            }
            library(&h, Some((media, add))).await
        }
        ["prefs", "quality", q] => {
            let quality = match *q {
                "auto" => None,
                "2160p" | "4k" => Some(Resolution::P2160),
                "1080p" => Some(Resolution::P1080),
                "720p" => Some(Resolution::P720),
                "480p" => Some(Resolution::P480),
                other => return Err(format!("unknown quality `{other}`").into()),
            };
            prefs(&h, |p| {
                p.quality = quality;
                Ok(())
            })
            .await
        }
        ["prefs", which @ ("subs" | "audio"), langs] => {
            let list: Vec<LangTag> = if *langs == "none" {
                Vec::new()
            } else {
                langs.split(',').map(LangTag::new).collect()
            };
            let subs = *which == "subs";
            prefs(&h, move |p| {
                if subs {
                    p.subtitle_langs = list;
                } else {
                    p.audio_langs = list;
                }
                Ok(())
            })
            .await
        }
        ["addon", "hash", id, on @ ("on" | "off")] => {
            let cmd = Command::SetSendVideoHash {
                provider: ProviderId::new(*id),
                allowed: *on == "on",
            };
            h.dispatch(cmd).await.map_err(Into::into)
        }
        ["home"] => home(&h).await,
        ["continue"] => continue_watching(&h).await,
        ["image", url] => image(&h, url).await,
        ["downloads"] => downloads(&h).await,
        ["downloads", "keep", id, on @ ("on" | "off")] => {
            h.set_keep(id, *on == "on").await.map_err(Into::into)
        }
        ["downloads", "seed", id, on @ ("on" | "off")] => {
            h.set_seeding(id, *on == "on").await.map_err(Into::into)
        }
        ["downloads", "remove", id] => h.remove_download(id).await.map_err(Into::into),
        ["downloads", op @ ("pause" | "continue"), id] => {
            h.set_paused(id, *op == "pause").await.map_err(Into::into)
        }
        ["downloads", "pause-all"] => h.pause_all().await.map_err(Into::into),
        ["downloads", "continue-all"] => h.resume_all().await.map_err(Into::into),
        ["downloads", "play", id] => {
            let playback = h.play_download(id).await?;
            show_playback(&h, playback).await
        }
        ["addon", "list"] => addon_list(&h).await,
        ["addon", "remove", id] => h
            .dispatch(Command::RemoveAddon(ProviderId::new(*id)))
            .await
            .map_err(Into::into),
        ["search", ..] => search(&h, &args.get(1..).unwrap_or_default().join(" ")).await,
        ["meta", _, id] => meta(&h, MediaRef::new(content_type(args.get(1))?, *id)).await,
        ["streams", _, id] => streams(&h, VideoRef::new(content_type(args.get(1))?, *id)).await,
        ["play", _, id] => play(&h, VideoRef::new(content_type(args.get(1))?, *id), 1, keep).await,
        ["play", _, id, n] => {
            let n: usize = n.parse().map_err(|_| USAGE)?;
            play(&h, VideoRef::new(content_type(args.get(1))?, *id), n, keep).await
        }
        _ => Err(USAGE.into()),
    };
    drop(h);
    engine.shutdown().await;
    result
}
