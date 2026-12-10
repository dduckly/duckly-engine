//! Fixture tests (spec 15.4): every file in `fixtures/` is parsed and checked.
//! Fixtures are embedded at compile time, so the tests never touch the filesystem.

use duckly_model::{
    CatalogRole, ContentType, Eligibility, NotEligibleReason, ProviderId, ResourceKind,
    StreamSource, SubOrigin, eligible,
};
use duckly_stremio::{
    ResponseError, parse_catalog, parse_manifest, parse_meta, parse_streams, parse_subtitles,
    to_descriptor,
};

macro_rules! fixture {
    ($path:literal) => {
        include_str!(concat!("../../../fixtures/", $path)).as_bytes()
    };
}

fn pid() -> ProviderId {
    ProviderId::new("stremio:test")
}

fn paths(warnings: &[duckly_model::Warning]) -> Vec<&str> {
    warnings.iter().map(|w| w.path.as_str()).collect()
}

// ---- manifests ----------------------------------------------------------------------

#[test]
fn minimal_manifest() {
    let parsed = parse_manifest(fixture!("manifests/minimal.json")).expect("valid");
    assert!(parsed.warnings.is_empty());
    let d = to_descriptor(&parsed.value, pid());
    assert_eq!(d.capabilities.len(), 1);
    assert!(d.catalogs.is_empty());
    let movie = ContentType::movie();
    assert_eq!(
        eligible(&d, &ResourceKind::Stream, &movie, "anything"),
        Eligibility::Eligible
    );
}

#[test]
fn a_bad_logo_is_dropped_and_the_manifest_stays() {
    let json = r#"{"id":"x","version":"1","name":"X","resources":["stream"],"types":["movie"],
        "description":"  ","logo":42}"#;
    let parsed = parse_manifest(json.as_bytes()).expect("valid");
    assert!(
        parsed.warnings.iter().any(|w| w.path == "logo"),
        "{:?}",
        parsed.warnings
    );
    let d = to_descriptor(&parsed.value, pid());
    assert_eq!(d.logo, None);
    assert_eq!(d.description, None, "blank text is no description");

    let json = r#"{"id":"x","version":"1","name":"X","resources":["stream"],"types":["movie"],
        "logo":"file:///etc/passwd"}"#;
    let parsed = parse_manifest(json.as_bytes()).expect("valid");
    assert_eq!(to_descriptor(&parsed.value, pid()).logo, None);
}

#[test]
fn full_manifest_inherits_and_keeps_unknown_fields() {
    let parsed = parse_manifest(fixture!("manifests/full.json")).expect("valid");
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    let unknown: Vec<&str> = parsed.value.unknown.keys().map(String::as_str).collect();
    assert_eq!(unknown, ["background", "contactEmail"]);

    let d = to_descriptor(&parsed.value, pid());
    assert_eq!(d.description.as_deref(), Some("Synthetic example"));
    assert_eq!(
        d.logo.as_ref().map(|u| u.as_str()),
        Some("https://example.invalid/logo.png")
    );
    let series = ContentType::series();
    let movie = ContentType::movie();
    // String resources inherit root types and prefixes.
    assert_eq!(
        eligible(&d, &ResourceKind::Meta, &series, "tt1"),
        Eligibility::Eligible
    );
    assert_eq!(
        eligible(&d, &ResourceKind::Meta, &series, "kitsu:1"),
        Eligibility::NotEligible(NotEligibleReason::PrefixMismatch)
    );
    // Object resources use their own types.
    assert_eq!(
        eligible(&d, &ResourceKind::Subtitles, &series, "tt1"),
        Eligibility::NotEligible(NotEligibleReason::TypeMismatch)
    );
    assert_eq!(
        eligible(&d, &ResourceKind::Subtitles, &movie, "tt1"),
        Eligibility::Eligible
    );
    // Catalogs ignore prefixes.
    assert_eq!(
        eligible(&d, &ResourceKind::Catalog, &movie, "top"),
        Eligibility::Eligible
    );

    let roles: Vec<(&str, CatalogRole)> = d
        .catalogs
        .iter()
        .map(|c| (c.catalog_id.as_str(), c.role))
        .collect();
    assert_eq!(
        roles,
        [
            ("top", CatalogRole::Searchable),
            ("search-only", CatalogRole::SearchOnly)
        ]
    );
}

#[test]
fn legacy_extras_are_normalized() {
    let parsed = parse_manifest(fixture!("manifests/legacy.json")).expect("valid");
    let d = to_descriptor(&parsed.value, pid());
    type Row<'a> = (&'a str, CatalogRole, Vec<(&'a str, bool)>);
    let summary: Vec<Row<'_>> = d
        .catalogs
        .iter()
        .map(|c| {
            let extras = c
                .extras
                .iter()
                .map(|e| (e.name.as_str(), e.required))
                .collect();
            (c.catalog_id.as_str(), c.role, extras)
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "old",
                CatalogRole::NeedsInput,
                vec![("search", false), ("genre", true), ("skip", false)]
            ),
            ("searchy", CatalogRole::SearchOnly, vec![("search", true)]),
        ]
    );
    // A catalog without a name is shown by its id.
    assert_eq!(d.catalogs.get(1).map(|c| c.name.as_str()), Some("searchy"));
}

#[test]
fn custom_content_type() {
    let parsed = parse_manifest(fixture!("manifests/custom-type.json")).expect("valid");
    let d = to_descriptor(&parsed.value, pid());
    let anime = ContentType::new("anime");
    assert_eq!(
        eligible(&d, &ResourceKind::Stream, &anime, "kitsu:1"),
        Eligibility::Eligible
    );
    assert_eq!(
        eligible(&d, &ResourceKind::Stream, &ContentType::movie(), "kitsu:1"),
        Eligibility::NotEligible(NotEligibleReason::TypeMismatch)
    );
    assert_eq!(d.catalogs.first().map(|c| c.role), Some(CatalogRole::Feed));
}

#[test]
fn malformed_manifest_keeps_the_good_parts() {
    let parsed = parse_manifest(fixture!("manifests/malformed.json")).expect("top level is fine");
    assert_eq!(
        paths(&parsed.warnings),
        [
            "resources[1]",
            "resources[2]",
            "catalogs[1]",
            "catalogs[2]",
            "behaviorHints"
        ]
    );
    let unknown: Vec<&str> = parsed.value.unknown.keys().map(String::as_str).collect();
    assert_eq!(
        unknown,
        ["config", "futureFlag"],
        "unknown fields are kept, not dropped"
    );
    let d = to_descriptor(&parsed.value, pid());
    let resources: Vec<&ResourceKind> = d.capabilities.iter().map(|c| &c.resource).collect();
    assert_eq!(resources, [&ResourceKind::Catalog, &ResourceKind::Meta]);
    assert_eq!(d.catalogs.len(), 1);
}

#[test]
fn not_json_or_missing_required_fields_fail_the_manifest() {
    assert!(parse_manifest(b"<html>").is_err());
    assert!(
        parse_manifest(br#"{ "id": "x", "name": "x", "resources": [], "types": [] }"#).is_err()
    );
}

// ---- catalogs -----------------------------------------------------------------------

#[test]
fn basic_catalog() {
    let parsed = parse_catalog(
        fixture!("responses/catalog/basic.json"),
        &pid(),
        &ContentType::movie(),
        0,
    )
    .expect("valid");
    assert!(parsed.warnings.is_empty());
    let page = parsed.value;
    assert_eq!(page.items.len(), 3);
    assert_eq!(page.next_skip, Some(3));
    let third = page.items.get(2).expect("third item");
    assert_eq!(
        third.media.content_type,
        ContentType::movie(),
        "type falls back to the catalog's"
    );
    assert_eq!(
        third.poster_shape,
        Some(duckly_model::PosterShape::Landscape)
    );
    assert_eq!(
        page.items.first().and_then(|i| i.year_text.clone()),
        Some("1999".to_string())
    );
}

#[test]
fn one_bad_field_degrades_one_item_not_the_list() {
    let parsed = parse_catalog(
        fixture!("responses/catalog/malformed.json"),
        &pid(),
        &ContentType::movie(),
        0,
    )
    .expect("valid");
    let ids: Vec<&str> = parsed
        .value
        .items
        .iter()
        .map(|i| i.media.id.as_str())
        .collect();
    assert_eq!(ids, ["tt0000001", "tt0000003", "tt0000004", "tt0000006"]);
    assert!(parsed.value.items.iter().all(|i| i.poster.is_none()));
    assert_eq!(
        paths(&parsed.warnings),
        ["metas[1]", "metas[2].poster", "metas[3].poster", "metas[4]"]
    );
    // Paging counts what the addon sent, not what survived.
    assert_eq!(parsed.value.next_skip, Some(6));
}

#[test]
fn empty_catalog_ends_the_list() {
    let parsed = parse_catalog(
        fixture!("responses/catalog/empty.json"),
        &pid(),
        &ContentType::movie(),
        40,
    )
    .expect("valid");
    assert!(parsed.value.items.is_empty());
    assert_eq!(parsed.value.next_skip, None);
}

#[test]
fn numbers_are_accepted_where_text_is_expected() {
    let body =
        br#"{ "metas": [ { "id": 1917, "type": "movie", "name": 1917, "releaseInfo": 2019 } ] }"#;
    let parsed = parse_catalog(body, &pid(), &ContentType::movie(), 0).expect("valid");
    let item = parsed.value.items.first().expect("one item");
    assert_eq!(
        (item.media.id.as_str(), item.title.as_str()),
        ("1917", "1917")
    );
    assert_eq!(item.year_text.as_deref(), Some("2019"));
}

#[test]
fn huge_but_valid_catalog() {
    let items: Vec<String> = (0..2000)
        .map(|i| format!(r#"{{ "id": "tt{i:07}", "type": "movie", "name": "Film {i}" }}"#))
        .collect();
    let body = format!(r#"{{ "metas": [{}] }}"#, items.join(","));
    let parsed = parse_catalog(body.as_bytes(), &pid(), &ContentType::movie(), 100).expect("valid");
    assert_eq!(parsed.value.items.len(), 2000);
    assert_eq!(parsed.value.next_skip, Some(2100));
}

#[test]
fn catalog_without_metas_is_invalid() {
    assert!(parse_catalog(br#"{ "items": [] }"#, &pid(), &ContentType::movie(), 0).is_err());
}

// ---- meta ---------------------------------------------------------------------------

#[test]
fn series_with_episodes() {
    let parsed = parse_meta(
        fixture!("responses/meta/series.json"),
        &pid(),
        &ContentType::series(),
    )
    .expect("valid");
    let d = &parsed.value;
    let episodes: Vec<(&str, Option<u32>, Option<u32>, bool)> = d
        .videos
        .iter()
        .map(|v| (v.id.as_str(), v.season, v.episode, v.released.is_some()))
        .collect();
    assert_eq!(
        episodes,
        [
            ("tt0000002:1:1", Some(1), Some(1), true),
            ("tt0000002:1:2", Some(1), Some(2), true),
            ("tt0000002:1:3", Some(1), Some(3), false),
        ]
    );
    assert_eq!(
        paths(&parsed.warnings),
        ["meta.videos[2].released", "meta.videos[3]"]
    );
    assert_eq!(d.default_video_id.as_deref(), Some("tt0000002:1:1"));
    assert_eq!(d.rating_text.as_deref(), Some("8.1"));
    assert_eq!(d.directors, ["A. Director"]);
    assert_eq!(d.cast.len(), 2);
}

#[test]
fn movie_without_videos() {
    let parsed = parse_meta(
        fixture!("responses/meta/movie.json"),
        &pid(),
        &ContentType::movie(),
    )
    .expect("valid");
    let d = &parsed.value;
    assert!(d.videos.is_empty());
    assert_eq!(d.movie_video().id, "tt0000001");
    assert_eq!(
        d.rating_text.as_deref(),
        Some("8.7"),
        "a numeric rating becomes text"
    );
    assert_eq!(d.runtime_text.as_deref(), Some("136 min"));
}

#[test]
fn meta_tolerates_odd_types_but_needs_id_and_name() {
    let body = br#"{ "meta": { "id": "tt1", "name": "X", "description": 42,
        "genres": "Drama", "director": "Solo", "cast": ["A", 7, {"x": 1}] } }"#;
    let parsed = parse_meta(body, &pid(), &ContentType::movie()).expect("degraded, not failed");
    let d = &parsed.value;
    assert_eq!(d.description.as_deref(), Some("42"));
    assert_eq!(d.genres, ["Drama"]);
    assert_eq!(d.directors, ["Solo"]);
    assert_eq!(d.cast, ["A", "7"]);
    assert_eq!(paths(&parsed.warnings), ["meta.cast[2]"]);

    let missing = parse_meta(
        br#"{ "meta": { "id": "tt1" } }"#,
        &pid(),
        &ContentType::movie(),
    );
    assert!(matches!(missing, Err(ResponseError::MissingField(ref p)) if p == "meta.name"));
}

#[test]
fn episodes_named_in_name_instead_of_title_keep_their_names() {
    let body = br#"{ "meta": { "id": "tt9", "type": "series", "name": "Show",
        "videos": [
            { "id": "tt9:1:1", "name": "Netherfield Park", "season": 1, "episode": 1 },
            { "id": "tt9:1:2", "title": "Title wins", "name": "Name loses", "season": 1, "episode": 2 },
            { "id": "tt9:1:3", "title": "  ", "name": "Blank title", "season": 1, "episode": 3 },
            { "id": "tt9:1:4", "season": 1, "episode": 4 }
        ] } }"#;
    let parsed = parse_meta(body, &pid(), &ContentType::series()).expect("valid");
    let titles: Vec<&str> = parsed
        .value
        .videos
        .iter()
        .map(|v| v.title.as_str())
        .collect();
    assert_eq!(
        titles,
        ["Netherfield Park", "Title wins", "Blank title", "tt9:1:4"],
        "title, then name, then the id"
    );
}

#[test]
fn trailers_come_from_both_fields_as_youtube_links() {
    let body = br#"{ "meta": { "id": "tt1", "name": "X",
        "trailerStreams": [ { "title": "Official", "ytId": "aaaaaaaaaaa" },
                            { "title": "Bad", "ytId": "javascript:alert(1)" } ],
        "trailers": [ { "source": "aaaaaaaaaaa", "type": "Trailer" },
                      { "source": "bbbbbbbbbbb" },
                      { "source": "ccccccccccc", "type": "Clip" } ] } }"#;
    let parsed = parse_meta(body, &pid(), &ContentType::movie()).expect("valid");
    let trailers: Vec<(&str, Option<&str>)> = parsed
        .value
        .trailers
        .iter()
        .map(|t| (t.url.as_str(), t.title.as_deref()))
        .collect();
    assert_eq!(
        trailers,
        [
            (
                "https://www.youtube.com/watch?v=aaaaaaaaaaa",
                Some("Official")
            ),
            ("https://www.youtube.com/watch?v=bbbbbbbbbbb", None),
        ],
        "no repeats, no clips, no bad ids"
    );
    assert_eq!(paths(&parsed.warnings), ["meta.trailerStreams[1].ytId"]);
}

// ---- streams ------------------------------------------------------------------------

#[test]
fn every_stream_variant_is_kept() {
    let parsed = parse_streams(fixture!("responses/stream/variants.json"), &pid()).expect("valid");
    let labels: Vec<&str> = parsed.value.iter().map(|s| s.source.label()).collect();
    assert_eq!(
        labels,
        [
            "url", "youtube", "torrent", "external", "unknown", "unknown", "unknown"
        ],
        "nothing is dropped silently"
    );
    assert_eq!(
        paths(&parsed.warnings),
        ["streams[4]", "streams[5]", "streams[6].url"]
    );

    let first = parsed.value.first().expect("first");
    assert_eq!(first.hints.binge_group.as_deref(), Some("example-1080p"));
    assert_eq!(first.hints.video_size, Some(2_254_857_830));
    assert_eq!(
        first.hints.proxy_request_headers,
        [("User-Agent".to_string(), "duckly".to_string())]
    );
    let sub = first.embedded_subtitles.first().expect("embedded subtitle");
    assert_eq!(
        (sub.lang.as_str(), sub.origin),
        ("en", SubOrigin::EmbeddedInStream)
    );

    let torrent = parsed.value.get(2).expect("torrent");
    assert!(matches!(
        &torrent.source,
        StreamSource::Torrent { file_idx: Some(1), sources, .. } if sources.len() == 1
    ));
    let last = parsed.value.last().expect("last");
    assert_eq!(
        last.raw_title.as_deref(),
        Some("Old title field"),
        "`title` is the old `description`"
    );
}

#[test]
fn stream_ids_are_stable_and_distinct() {
    let a = parse_streams(fixture!("responses/stream/variants.json"), &pid()).expect("valid");
    let b = parse_streams(fixture!("responses/stream/variants.json"), &pid()).expect("valid");
    let ids_a: Vec<&str> = a.value.iter().map(|s| s.id.as_str()).collect();
    let ids_b: Vec<&str> = b.value.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids_a, ids_b);
    let mut unique = ids_a.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), ids_a.len());
}

// ---- subtitles ----------------------------------------------------------------------

#[test]
fn subtitles_languages_and_rejected_urls() {
    let parsed =
        parse_subtitles(fixture!("responses/subtitles/basic.json"), &pid()).expect("valid");
    let langs: Vec<&str> = parsed.value.iter().map(|s| s.lang.as_str()).collect();
    assert_eq!(langs, ["en", "sr", "pt", "und"]);
    assert_eq!(
        paths(&parsed.warnings),
        ["subtitles[3]", "subtitles[4]", "subtitles[5]"]
    );
    assert!(parsed.value.iter().all(|s| s.origin == SubOrigin::Provider));
}

#[test]
fn required_genre_catalog_needs_input() {
    let parsed = parse_manifest(fixture!("manifests/required-genre.json")).expect("valid");
    let d = to_descriptor(&parsed.value, pid());
    let catalog = d.catalogs.first().expect("one catalog");
    assert_eq!(
        catalog.role,
        CatalogRole::NeedsInput,
        "only for discover, never a home shelf"
    );
    let base =
        duckly_stremio::base_url("https://host.example.invalid/manifest.json").expect("base");
    let missing = duckly_stremio::catalog_url(&base, catalog, &duckly_model::Extras::default());
    assert_eq!(
        missing,
        Err(duckly_stremio::BuildError::MissingExtra(
            "genre".to_string()
        ))
    );
}
