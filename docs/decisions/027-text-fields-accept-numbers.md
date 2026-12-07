# 027: Text fields accept numbers

- **Status:** accepted
- **Context:** Real addons send `"releaseInfo": 2019` or `"name": 1917`; a strict string type dropped the whole item.
- **Decision:** Text fields take a string or a number; any other type is a warning and only that field is left out. `id` and `name` stay required per item.
- **Consequences:** Items degrade instead of disappearing, as spec 6.7 asks.
