//! Tunable numbers and user preferences. Defaults follow spec section 7.7.

use std::collections::BTreeSet;
use std::time::Duration;

use duckly_model::{Codec, LangTag, Preferences, Resolution};

/// Circuit breaker settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreakerConfig {
    /// How many recent calls the failure ratio looks at.
    pub window: usize,
    /// The ratio rule needs at least this many calls.
    pub min_samples: usize,
    /// Open when this percentage of the window failed.
    pub failure_percent: usize,
    /// Or when this many calls in a row failed.
    pub consecutive: u32,
    /// First rest period.
    pub cooldown: Duration,
    /// Rest periods double up to this.
    pub max_cooldown: Duration,
}

impl Default for BreakerConfig {
    fn default() -> Self {
        Self {
            window: 20,
            min_samples: 6,
            failure_percent: 50,
            consecutive: 5,
            cooldown: Duration::from_secs(30),
            max_cooldown: Duration::from_secs(300),
        }
    }
}

/// Everything the reducer can be tuned with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// How many requests may run at once per provider.
    pub max_per_provider: usize,
    /// Timeout of one catalog request.
    pub catalog_timeout: Duration,
    /// How long a search waits for slow providers.
    pub search_deadline: Duration,
    /// Timeout of one meta request.
    pub meta_timeout: Duration,
    /// Ask the next meta provider when the current one is silent this long.
    pub hedge_after: Duration,
    /// Timeout of stream requests, also the streams deadline.
    pub stream_timeout: Duration,
    /// Timeout of subtitle requests, also the subtitles deadline.
    pub subtitles_timeout: Duration,
    /// Circuit breaker settings.
    pub breaker: BreakerConfig,
    /// A video counts as watched past this percentage.
    pub watched_percent: u64,
    /// Progress is saved at most this often while playing.
    pub progress_interval: Duration,
    /// How long an install preview can be confirmed.
    pub preview_ttl: Duration,
    /// Preferred audio languages, best first.
    pub preferred_langs: Vec<LangTag>,
    /// Preferred subtitle languages: the preferred one, then fallbacks.
    pub subtitle_langs: Vec<LangTag>,
    /// Streams at this resolution are listed first; `None` is Auto.
    pub preferred_quality: Option<Resolution>,
    /// Preferred video codec.
    pub preferred_codec: Option<Codec>,
    /// Streams bigger than this get a penalty.
    pub max_size: Option<u64>,
    /// Keep streams this build cannot play out of the main list.
    pub hide_unsupported: bool,
    /// Source kinds (`StreamSource::label()`) a registered resolver can play besides plain
    /// URLs, e.g. `"torrent"`. Filled by the engine from its resolvers.
    pub resolvable: BTreeSet<String>,
    /// How often manifests are fetched again.
    pub refresh_every: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_per_provider: 4,
            catalog_timeout: Duration::from_secs(8),
            search_deadline: Duration::from_secs(8),
            meta_timeout: Duration::from_secs(8),
            hedge_after: Duration::from_millis(1500),
            stream_timeout: Duration::from_secs(15),
            subtitles_timeout: Duration::from_secs(5),
            breaker: BreakerConfig::default(),
            watched_percent: 90,
            progress_interval: Duration::from_secs(10),
            preview_ttl: Duration::from_secs(600),
            preferred_langs: vec![LangTag::new("en")],
            subtitle_langs: vec![LangTag::new("en")],
            preferred_quality: None,
            preferred_codec: None,
            max_size: None,
            hide_unsupported: true,
            resolvable: BTreeSet::new(),
            refresh_every: Duration::from_secs(24 * 60 * 60),
        }
    }
}

impl Config {
    /// The user's preferences as the engine applies them (decision 045).
    pub fn preferences(&self) -> Preferences {
        Preferences {
            audio_langs: self.preferred_langs.clone(),
            subtitle_langs: self.subtitle_langs.clone(),
            quality: self.preferred_quality,
        }
    }

    /// Takes over the user's preferences.
    pub fn apply(&mut self, prefs: &Preferences) {
        self.preferred_langs.clone_from(&prefs.audio_langs);
        self.subtitle_langs.clone_from(&prefs.subtitle_langs);
        self.preferred_quality = prefs.quality;
    }
}
