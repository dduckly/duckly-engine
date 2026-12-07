//! URL building, dates, languages, and `StremioProvider`/`StremioFactory` over a fake
//! transport (no network).

use std::sync::Arc;

use async_trait::async_trait;
use duckly_model::{
    CatalogDescriptor, ContentType, ExtraDef, Extras, FailureKind, MediaRef, ProviderId,
    SubtitleHints, Url, VideoRef,
};
use duckly_ports::{
    HttpRequest, HttpResponse, HttpTransport, Provider, ProviderFactory, ProviderRequest,
    ProviderResponse, RequestCtx, StoredProvider, Timings, TransportError,
};
use duckly_stremio::{
    BuildError, StremioFactory, StremioProvider, base_url, catalog_url, encode_extras,
    normalize_lang, parse_iso8601, parse_manifest, provider_id, stream_url, subtitles_url,
    to_descriptor,
};
use futures::executor::block_on;

/// Helpers live in a `cfg(test)` module so `expect` counts as test code.
#[cfg(test)]
mod support {
    use super::*;

    pub fn base() -> Url {
        base_url("https://host.example.invalid/cfg%3D1/manifest.json").expect("valid base")
    }

    pub fn provider() -> StremioProvider {
        let parsed = parse_manifest(MANIFEST.as_bytes()).expect("valid");
        let descriptor = to_descriptor(&parsed.value, ProviderId::new("stremio:x"));
        StremioProvider::new(descriptor, base(), transport())
    }
}

use support::{base, provider};

#[test]
fn extras_are_sorted_and_encoded() {
    let mut extras = Extras {
        search: Some("game of thrones".to_string()),
        genre: Some("Sci-Fi & Fantasy".to_string()),
        skip: Some(100),
        ..Default::default()
    };
    extras
        .other
        .insert("lang".to_string(), "sr/Latn".to_string());
    assert_eq!(
        encode_extras(&extras).as_deref(),
        Some("genre=Sci-Fi%20%26%20Fantasy&lang=sr%2FLatn&search=game%20of%20thrones&skip=100")
    );
    assert_eq!(encode_extras(&Extras::default()), None);
}

#[test]
fn ids_keep_colons_and_the_config_path_survives() {
    let video = VideoRef::new(ContentType::series(), "tt0108778:1:1");
    let url = stream_url(&base(), &video).expect("url");
    assert_eq!(
        url.as_str(),
        "https://host.example.invalid/cfg%3D1/stream/series/tt0108778:1:1.json"
    );
}

#[test]
fn required_and_optioned_extras_are_checked_before_sending() {
    let catalog = CatalogDescriptor::new(
        "by-genre",
        ContentType::movie(),
        "By genre",
        vec![
            ExtraDef {
                options: vec!["Drama".to_string()],
                ..ExtraDef::mandatory("genre")
            },
            ExtraDef::optional("skip"),
        ],
    );
    assert_eq!(
        catalog_url(&base(), &catalog, &Extras::default()),
        Err(BuildError::MissingExtra("genre".to_string()))
    );
    let horror = Extras {
        genre: Some("Horror".to_string()),
        ..Default::default()
    };
    assert!(matches!(
        catalog_url(&base(), &catalog, &horror),
        Err(BuildError::InvalidOption { .. })
    ));
    let drama = Extras {
        genre: Some("Drama".to_string()),
        skip: Some(20),
        ..Default::default()
    };
    let url = catalog_url(&base(), &catalog, &drama).expect("url");
    assert!(
        url.as_str()
            .ends_with("/catalog/movie/by-genre/genre=Drama&skip=20.json"),
        "{url}"
    );
}

#[test]
fn subtitle_hints_become_extras() {
    let hints = SubtitleHints {
        video_hash: Some("8e245d9679d31e12".to_string()),
        video_size: Some(2_254_857_830),
        filename: Some("Example Film.mkv".to_string()),
    };
    let url =
        subtitles_url(&base(), &VideoRef::new(ContentType::movie(), "tt1"), &hints).expect("url");
    assert!(
        url.as_str().ends_with(
            "/subtitles/movie/tt1/filename=Example%20Film.mkv&videoHash=8e245d9679d31e12&videoSize=2254857830.json"
        ),
        "{url}"
    );
}

#[test]
fn dates() {
    let ms = |s| parse_iso8601(s).map(|t| t.as_unix_millis());
    assert_eq!(ms("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(ms("1999-03-31"), Some(922_838_400_000));
    assert_eq!(ms("2000-02-29T12:00:00.250Z"), Some(951_825_600_250));
    assert_eq!(ms("1999-02-30x"), None);
    assert_eq!(
        ms("2000-01-01T00:00:00+02:00"),
        None,
        "offsets are refused, not guessed"
    );
}

#[test]
fn languages() {
    let tags: Vec<String> = ["eng", "English", "pt-BR", "ger", "deu", "  SRP ", "klingon"]
        .into_iter()
        .map(|l| normalize_lang(l).as_str().to_string())
        .collect();
    assert_eq!(tags, ["en", "en", "pt", "de", "de", "sr", "klingon"]);
}

// ---- provider and factory over a fake transport -------------------------------------

const MANIFEST: &str = r#"{ "id": "org.example", "version": "1.2.3", "name": "Example",
  "resources": ["catalog", "meta"], "types": ["movie"],
  "catalogs": [ { "type": "movie", "id": "top", "extra": [ { "name": "search" } ] } ] }"#;

/// Answers by path suffix; everything else is 404.
struct FakeTransport(Vec<(&'static str, u16, &'static str, &'static str)>);

#[async_trait]
impl HttpTransport for FakeTransport {
    async fn get(&self, req: HttpRequest) -> Result<HttpResponse, TransportError> {
        let path = req.url.path().to_string();
        let (status, content_type, body) = self
            .0
            .iter()
            .find(|(suffix, ..)| path.ends_with(suffix))
            .map_or((404, "application/json", "{}"), |(_, s, c, b)| (*s, *c, *b));
        Ok(HttpResponse {
            status,
            headers: vec![("content-type".to_string(), content_type.to_string())],
            body: body.as_bytes().to_vec().into(),
            timings: Timings::default(),
        })
    }
}

fn transport() -> Arc<dyn HttpTransport> {
    Arc::new(FakeTransport(vec![
        ("/manifest.json", 200, "application/json", MANIFEST),
        (
            "/catalog/movie/top/search=x.json",
            200,
            "application/json; charset=utf-8",
            r#"{"metas":[]}"#,
        ),
        (
            "/meta/movie/tt1.json",
            200,
            "text/html",
            "<html>login</html>",
        ),
        ("/meta/movie/tt2.json", 503, "text/plain", "busy"),
    ]))
}

fn ctx() -> RequestCtx {
    RequestCtx {
        request_id: duckly_model::RequestId(1),
    }
}

#[test]
fn empty_is_not_failed() {
    let request = ProviderRequest::Catalog {
        content_type: ContentType::movie(),
        catalog_id: "top".to_string(),
        extras: Extras {
            search: Some("x".to_string()),
            ..Default::default()
        },
    };
    let answer = block_on(provider().fetch(request, &ctx())).expect("an empty answer is a success");
    assert!(matches!(answer.value, ProviderResponse::Catalog(ref page) if page.items.is_empty()));
}

#[test]
fn html_and_5xx_are_failures() {
    let meta = |id: &str| ProviderRequest::Meta(MediaRef::new(ContentType::movie(), id));
    let html = block_on(provider().fetch(meta("tt1"), &ctx())).expect_err("html");
    assert!(
        matches!(html.kind, FailureKind::InvalidPayload { ref path } if path == "content-type")
    );
    let busy = block_on(provider().fetch(meta("tt2"), &ctx())).expect_err("503");
    assert_eq!(busy.kind, FailureKind::HttpStatus(503));
    assert!(
        !busy.detail.contains("host.example.invalid"),
        "errors never carry the URL"
    );
}

#[test]
fn unknown_catalog_is_an_invalid_request() {
    let request = ProviderRequest::Catalog {
        content_type: ContentType::movie(),
        catalog_id: "nope".to_string(),
        extras: Extras::default(),
    };
    let error = block_on(provider().fetch(request, &ctx())).expect_err("not sent");
    assert!(!error.kind.counts_against_health());
}

#[test]
fn factory_probes_and_builds() {
    let factory = StremioFactory::new(transport());
    let url = Url::parse("https://host.example.invalid/cfg%3D1/manifest.json").expect("url");
    let parsed = block_on(factory.probe(&url, false)).expect("probe");
    assert_eq!(parsed.value.id, provider_id(&url));
    assert_eq!(parsed.value.version, "1.2.3");
    let id = provider_id(&url);
    assert!(id.as_str().starts_with("stremio:") && id.as_str().len() == "stremio:".len() + 8);

    let stored = StoredProvider {
        descriptor: parsed.value,
        transport_url: url.to_string(),
        enabled: true,
        position: 0,
        scopes: None,
    };
    let built = factory.build(&stored).expect("build");
    assert_eq!(built.descriptor().id, id);

    let missing = Url::parse("https://host.example.invalid/other/manifest.jsn").expect("url");
    assert!(block_on(factory.probe(&missing, false)).is_err());
}
