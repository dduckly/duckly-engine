# 028: Local addons need an explicit flag

- **Status:** accepted
- **Context:** Addons on the user's machine or LAN use plain http and private addresses, which the SSRF rules refuse for remote addons.
- **Decision:** `InstallAddon { local: true }` (CLI `--local`) marks the provider `is_local` and gives its requests `Trust::Local`. Without the flag, plain http is refused before any network call. The preview carries a warning that the addon is trusted as local.
- **Consequences:** The relaxed rules apply only to addons the user named as local; a remote manifest can never opt in by itself.
