# 036: Resolvers declare what they play; trackers are vetted

- **Status:** accepted
- **Context:** The core marked every non-URL source (`torrent`, `youtube`, ...) as `Unsupported(NeedsResolver)`, so a torrent resolver would never be offered a stream. Torrent streams also carry tracker URLs chosen by the addon, which a BitTorrent client contacts.
- **Decision:**
  - `Resolver::source_kinds()` (default: none) lists the `StreamSource::label()` values a resolver plays besides plain URLs. The engine builder collects them into `Config.resolvable`, and `unsupported_of(source, &cfg.resolvable)` treats those kinds as playable (listed, ranked, and sent to `Resolve`).
  - New `Purpose::Tracker` for the `UrlVetter`: `udp`, `http` or `https`, public hosts only (the same literal-IP and local-name rules as addons). `duckly-torrent` drops trackers that fail it, keeps at most 20, and ignores `dht:` entries (DHT is always on).
  - `ByteSource::filename()` (default `None`) lets a source give its real file name; the core prefers it over the addon's `filename` hint for the gateway's content type.
  - `duckly-torrent` keeps the BitTorrent client behind its own `TorrentBackend` trait. `TorrentResolver` (spec checks, metadata timeout of 30 s, file choice) is tested with a fake backend; the librqbit adapter is the only code that touches the library.
- **Consequences:** Tracker host names that resolve to private addresses at DNS time cannot be caught before the BitTorrent client connects (it does its own DNS); literal private addresses and local names are caught. Without a registered torrent resolver nothing changes for users.
