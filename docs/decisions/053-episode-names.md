# 053: Episode names from `name` as well as `title`

- **Status:** accepted (found by the app, 2026-12-10).
- **Context:** The Stremio SDK documents an episode's name in `videos[].title`. Some widely used addons send it in `videos[].name` instead, so the engine fell back to the video id and episode lists showed `tt…:1:1`.
- **Decision:** An episode's name is `title`, else `name`, else the video id. Blank text counts as missing. A wrong type in either field is still a parse warning.
- **Consequences:** Episode lists show real names for such addons. The app's fallback ("Episode 1" when the name equals the id) stays for addons that send neither.
