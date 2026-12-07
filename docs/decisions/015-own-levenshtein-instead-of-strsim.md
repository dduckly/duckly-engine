# 015: Own Levenshtein instead of strsim

- **Status:** accepted
- **Context:** Fuzzy title matching needs an edit distance.
- **Decision:** Two-row Levenshtein in the core, inputs cut to 64 characters, no indexing.
- **Consequences:** No dependency; `strsim` stays allowed if more measures are needed.
