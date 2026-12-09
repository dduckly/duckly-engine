# 050: Audio format and channels in stream attributes

- **Status:** accepted (app request, 2026-12-09).
- **Context:** The streams panel shows rows like "HDR10 · Atmos · 18.4 GB". The attribute parser read resolution, codec, HDR, source, size, languages and seeders, but nothing about audio.
- **Decision:**
  - `StreamAttrs` gains `audio: Option<AudioFormat>`, `atmos: bool` and `channels: Option<AudioChannels>` (all `#[serde(default)]`). Closed enums, as for the other attributes (decision 004): `AudioFormat` = TrueHD, DTS:X, DTS-HD MA, DTS, E-AC-3 (DD+/DDP), AC-3 (DD), FLAC, AAC, Opus, MP3; `AudioChannels` = 1.0, 2.0, 5.1, 7.1.
  - Format: the best one named wins, checked best first (`TrueHD`, `DTS:X`, `DTS-HD`, `DTS`, `DDP`/`DD+`/`EAC3`, `DD`/`AC3`, ...), because release names list a core track too. Forms glued to channels (`DDP5.1`, `AAC2.0`, `DD5.1`) count.
  - Channels: the most channels named; `5.1` inside a longer number (`15.1 GB`, `v2.0.1`) does not count.
  - Atmos is a separate flag: it rides on TrueHD or DD+.
  - The confidence value is unchanged (still the five main attributes). No scorer uses audio yet.
  - CLI `streams` prints the audio line.
- **Consequences:** Heuristic like the rest of the parser; the raw name and title stay next to the result.
