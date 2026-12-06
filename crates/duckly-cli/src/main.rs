//! Developer CLI for duckly. For now a scratch pad that exercises the model crate.

use duckly_model::StreamSource;
use url::Url;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let sources = [
        StreamSource::Url {
            url: Url::parse("https://example.invalid/v/1.mp4")?,
        },
        StreamSource::YouTube {
            video_id: "abc123XYZ00".to_string(),
        },
        StreamSource::External {
            url: Url::parse("https://example.invalid/watch/1")?,
        },
        StreamSource::Torrent {
            info_hash: "0123456789abcdef0123456789abcdef01234567".to_string(),
            file_idx: Some(1),
            sources: Vec::new(),
        },
        StreamSource::Unknown(serde_json::json!({ "weird": true })),
    ];

    for source in &sources {
        println!("{:<9} {}", source.label(), serde_json::to_string(source)?);
    }

    Ok(())
}
