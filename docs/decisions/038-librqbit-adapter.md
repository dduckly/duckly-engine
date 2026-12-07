# 038: The librqbit adapter

- **Status:** accepted (step T5 of `duckly-torrent.md`)
- **Context:** `TorrentResolver` needs a BitTorrent client behind `TorrentBackend`. librqbit 9.1 streams a file of a torrent as `AsyncRead + AsyncSeek`, waiting for missing pieces and fetching pieces near the read position first.
- **Decision:**
  - `LibrqbitBackend` (in `duckly-torrent`, the only crate that may use a BitTorrent library) starts one librqbit `Session` on the first torrent. Options: DHT on without persistence, listening on a random port, **no UPnP**, **no local service discovery** (it would announce what we download to the LAN), session persistence and fast resume off for now (T8 turns them on for kept files), 16 blocking permits because every open file stream holds one.
  - `open` adds the magnet with `list_only` (metadata only, nothing downloaded) and remembers the torrent bytes, the peers seen and the vetted trackers. `stream` adds the torrent from those bytes with `only_files = [chosen file]`, or widens `only_files` and resumes it when it is already added, then opens a file stream.
  - `TorrentFileSource` serialises reads on one file stream (seek, then read), which is also how librqbit learns where the player is.
  - Facade: feature `torrent` (on by default) registers `TorrentResolver` with `LibrqbitBackend` into `<data_dir>/torrents` (a temp folder for in-memory engines). `Options.torrent` can turn it off or move the folder.
  - `deny.toml` allows `MPL-2.0` for `option-ext` (librqbit-core → directories → dirs-sys), a file-level copyleft crate used unmodified.
- **Consequences:**
  - librqbit 9.1 always opens an IPv6 UDP socket, so a session cannot start on a kernel without IPv6 sockets (some containers); the error says so. macOS and normal Linux/Windows hosts have them. The loopback swarm test skips itself, with a message, on such machines.
  - Until T7, a torrent keeps running after playback until the engine stops; the cache cap and the 5 minute grace come with T7, keeping and seeding with T8.
  - TLS stays rustls only (`rust-tls` feature); `openssl-sys`/`native-tls` remain banned.
