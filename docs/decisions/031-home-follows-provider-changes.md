# 031: Home follows provider changes

- **Status:** accepted
- **Context:** A home query was planned once, at subscribe time. Installing, removing, enabling, disabling, reordering or rescoping an addon only refreshed the addons view, so the home stayed as it was until the next subscribe. Worst case: a home opened on first start (no addons yet) stayed empty after the first install.
- **Decision:** Every change to the set of usable providers sets `State::providers_changed`. At the end of `update` the core plans every live home again (`replan_homes`): rows that stay keep their loaded pages and in-flight requests; rows of providers that are gone, disabled or scoped out are removed and their requests cancelled; new rows are added and fetched; the order follows provider priority. It runs after the flow, so fetches for a new provider come after its `RegisterProvider`. Changes that do not affect catalogs (the video-hash permission, health) do not trigger it.
- **Consequences:** Front ends keep one home subscription for the app's lifetime. Single-shelf, search, meta and stream queries are not re-planned: they are short-lived and the user starts them again.
