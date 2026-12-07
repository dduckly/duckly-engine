# 034: Torrent streaming and a loopback gateway are in scope

- **Status:** accepted (amends spec section 1 and the dependency allowlist)
- **Context:** The spec listed "no torrent engine, no streaming server" as non-goals and kept only the slots (`Resolver`, `ByteSource`, `GatewayPort`, `NoGateway`). The user decided to play torrent streams with seeking, and to let the user keep or not keep each download (kept files keep seeding). The full design and the user's decisions D1-D8 are in the project doc `duckly-torrent.md`.
- **Decision:**
  - New crate `duckly-gateway` implements `GatewayPort` as `LoopbackGateway`: `127.0.0.1` only, random port, started on the first publish; `GET`/`HEAD`; single HTTP range (`206`/`416`, `Accept-Ranges`); `Host` must be the loopback name of its own port (DNS rebinding); 128-bit random token per session in the path; no listing, no CORS; `Connection: close`; idle sessions closed after 10 min, at most 4 sessions. The facade uses it instead of `NoGateway`.
  - The gateway is a small HTTP/1.1 server on tokio with `httparse` for the request head, not `hyper`: it needs one method family, one header (`Range`) and no keep-alive, and the smaller surface is easier to audit. Allowlist additions for `duckly-gateway`: `httparse`, `getrandom` (token).
  - A later crate `duckly-torrent` (librqbit) may depend on a torrent library; no other crate may (enforced by the layering test when it is added). It sits behind the facade feature `torrent`.
- **Consequences:** Players reach byte sources through `http://127.0.0.1:<port>/s/<token>/<name>`. HTTP/1.1 only and one request per connection: players (mpv/IINA/ffmpeg, VLC) handle this and open a new connection per seek anyway. Until `duckly-torrent` exists nothing produces bytes, so users see no change yet.
