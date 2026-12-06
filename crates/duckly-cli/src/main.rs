//! Developer CLI for duckly. For now a scratch pad that exercises the adapters.

use duckly_model::{ContentType, ProviderId};
use duckly_stremio::parse_meta;

const SERIES: &str = r#"{ "meta": {
  "id": "tt0000002", "type": "series", "name": "Example Show",
  "imdbRating": 8.7, "genres": ["Drama"], "director": "A. Director",
  "behaviorHints": { "defaultVideoId": "tt0000002:1:1" },
  "videos": [
    { "id": "tt0000002:1:1", "title": "Pilot",
      "released": "1994-09-22T00:00:00.000Z", "season": 1, "episode": 1 },
    { "id": "tt0000002:1:2", "title": "Second",
      "released": "yesterday", "season": "1", "episode": "2" },
    { "title": "No id" },
    { "id": "tt0000002:2:x", "season": 2, "episode": "x" }
  ] } }"#;

const MOVIE: &str = r#"{ "meta": { "id": "tt0000001", "type": "movie", "name": "Example Film" } }"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let provider = ProviderId::new("stremio:example");
    let fallback = ContentType::movie();

    let parsed = parse_meta(SERIES.as_bytes(), &provider, &fallback)?;
    let d = &parsed.value;
    println!(
        "{} [{}] rating={:?} genres={:?} directors={:?}",
        d.title, d.media.content_type, d.rating_text, d.genres, d.directors
    );
    println!("default video: {:?}", d.default_video_id);
    println!("videos ({}):", d.videos.len());
    for v in &d.videos {
        println!(
            "  {} {:?} S={:?} E={:?} released={}",
            v.id,
            v.title,
            v.season,
            v.episode,
            v.released.is_some()
        );
    }
    println!("warnings ({}):", parsed.warnings.len());
    for w in &parsed.warnings {
        println!("  {}: {}", w.path, w.message);
    }

    let movie = parse_meta(MOVIE.as_bytes(), &provider, &fallback)?.value;
    println!(
        "movie: {}, videos={}, play={}",
        movie.title,
        movie.videos.len(),
        movie.movie_video().id
    );

    Ok(())
}
