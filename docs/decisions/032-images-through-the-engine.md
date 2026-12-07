# 032: Images go through the engine

- **Status:** accepted
- **Context:** Poster, background and logo URLs come from addons, i.e. from third parties. A front end that downloads them with its own HTTP client (for example GPUI's `img()` with a URL) bypasses the SSRF rules, size and time limits of the engine. The app spec (`duckly-app.md`, section 6, step A0.1) asks the facade for an image fetch.
- **Decision:** `EngineHandle::fetch_image(&Url) -> Result<Bytes, ApiError>`.
  - It uses the injected `HttpTransport` (`EngineBuilder::transport`, set by the facade), so images follow the remote-addon rules: https only, no private or local addresses (also after DNS and on redirects), no https→http downgrade.
  - Limits (`ImageConfig`): 5 MiB per image, 8 s, at most 6 fetches at a time.
  - The answer must be 2xx with an `image/*` content type and a non-empty body.
  - Successful images are kept in a memory LRU cache by URL with a 64 MiB budget; errors are not cached.
  - Error messages never contain the URL (it may carry a token).
  - It runs on the caller's task, not through the reducer: it changes no state and has no rule the core decides.
  - `Bytes` is re-exported as `duckly::Bytes` (the `bytes` crate is already a dependency of `duckly-ports`).
- **Consequences:** Posters from addons marked local that use plain http are not loaded (placeholder in the app); allowing them needs the provider id with the URL and is left for later. Without a configured transport `fetch_image` fails with `Unsupported`. The CLI gets `image <url>` for manual checks. Fetches are not traced in the ring buffer yet.
