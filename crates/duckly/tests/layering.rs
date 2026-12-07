//! Dependency rules (spec section 2, task 0.2): every crate may depend only on what its
//! row allows. Runs with `cargo test`, so CI enforces it. Exceptions are recorded in
//! `docs/decisions/` and named next to the rule.

/// (crate, manifest, allowed normal dependencies)
const RULES: &[(&str, &str, &[&str])] = &[
    (
        "duckly-model",
        include_str!("../../duckly-model/Cargo.toml"),
        // serde_json: decision 001.
        &["serde", "serde_json", "url"],
    ),
    (
        "duckly-ports",
        include_str!("../../duckly-ports/Cargo.toml"),
        &["duckly-model", "async-trait", "bytes", "thiserror", "url"],
    ),
    (
        "duckly-protocol",
        include_str!("../../duckly-protocol/Cargo.toml"),
        &["duckly-model", "serde", "thiserror"],
    ),
    (
        "duckly-stremio",
        include_str!("../../duckly-stremio/Cargo.toml"),
        &[
            "duckly-model",
            "duckly-ports",
            "serde",
            "serde_json",
            "url",
            "regex",
            "thiserror",
            "async-trait",
        ],
    ),
    (
        "duckly-core",
        include_str!("../../duckly-core/Cargo.toml"),
        &[
            "duckly-model",
            "duckly-ports",
            "duckly-protocol",
            "strsim",
            "thiserror",
            "tracing",
        ],
    ),
    (
        "duckly-engine",
        include_str!("../../duckly-engine/Cargo.toml"),
        // duckly-model and async-trait: decision 024.
        &[
            "duckly-core",
            "duckly-model",
            "duckly-ports",
            "duckly-protocol",
            "tokio",
            "futures",
            "tracing",
            "async-trait",
        ],
    ),
    (
        "duckly-net",
        include_str!("../../duckly-net/Cargo.toml"),
        &[
            "duckly-ports",
            "duckly-model",
            "reqwest",
            "ipnet",
            "idna",
            "tokio",
            "async-trait",
            "bytes",
        ],
    ),
    (
        "duckly-gateway",
        include_str!("../../duckly-gateway/Cargo.toml"),
        // Own small HTTP/1.1 server on tokio + httparse: decision 034.
        &[
            "duckly-ports",
            "duckly-model",
            "async-trait",
            "bytes",
            "getrandom",
            "httparse",
            "tokio",
        ],
    ),
    (
        "duckly-torrent",
        include_str!("../../duckly-torrent/Cargo.toml"),
        // The only crate that may use a BitTorrent library: decision 034.
        &[
            "duckly-ports",
            "duckly-model",
            "async-trait",
            "bytes",
            "tokio",
            "url",
            "librqbit",
        ],
    ),
    (
        "duckly-store",
        include_str!("../../duckly-store/Cargo.toml"),
        // serde_json: decision 020.
        &[
            "duckly-ports",
            "duckly-model",
            "rusqlite",
            "rusqlite_migration",
            "tokio",
            "async-trait",
            "serde_json",
        ],
    ),
    (
        "duckly-cli",
        include_str!("../../duckly-cli/Cargo.toml"),
        // The CLI uses only the public facade.
        &["duckly", "tokio"],
    ),
];

/// Names in `[dependencies]` (or `[dev-dependencies]` when `dev` is set).
fn deps(manifest: &str, dev: bool) -> Vec<String> {
    let wanted = if dev {
        "[dev-dependencies]"
    } else {
        "[dependencies]"
    };
    let mut inside = false;
    let mut names = Vec::new();
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == wanted;
            continue;
        }
        if inside && !line.is_empty() && !line.starts_with('#') {
            if let Some((name, _)) = line.split_once('=') {
                names.push(name.trim().to_string());
            }
        }
    }
    names
}

#[test]
fn every_crate_follows_its_dependency_row() {
    let mut broken = Vec::new();
    for (krate, manifest, allowed) in RULES {
        for dep in deps(manifest, false) {
            if !allowed.contains(&dep.as_str()) {
                broken.push(format!("{krate} -> {dep}"));
            }
        }
    }
    assert!(
        broken.is_empty(),
        "dependencies outside the rules: {broken:?}"
    );
}

#[test]
fn the_core_never_sees_a_runtime_or_io_crate() {
    let core = include_str!("../../duckly-core/Cargo.toml");
    for dep in deps(core, false).into_iter().chain(deps(core, true)) {
        assert!(
            !matches!(dep.as_str(), "tokio" | "reqwest" | "rusqlite" | "hyper"),
            "duckly-core must stay pure, found {dep}"
        );
    }
}

#[test]
fn every_crate_uses_the_workspace_lints() {
    let facade = include_str!("../Cargo.toml");
    let all = RULES
        .iter()
        .map(|(k, m, _)| (*k, *m))
        .chain([("duckly", facade)]);
    for (krate, manifest) in all {
        assert!(
            manifest.contains("[lints]\nworkspace = true"),
            "{krate} does not use [workspace.lints], so the safety lints would not apply"
        );
    }
}

#[test]
fn the_parser_reads_sections() {
    let manifest = "[package]\nname = \"x\"\n[dependencies]\na = \"1\"\n# c\nb = { path = \"b\" }\n[dev-dependencies]\nd = \"1\"\n";
    assert_eq!(deps(manifest, false), ["a", "b"]);
    assert_eq!(deps(manifest, true), ["d"]);
}

#[test]
fn only_duckly_torrent_may_use_a_bittorrent_library() {
    let facade = include_str!("../Cargo.toml");
    let all = RULES
        .iter()
        .map(|(k, m, _)| (*k, *m))
        .chain([("duckly", facade)]);
    for (krate, manifest) in all {
        if krate == "duckly-torrent" {
            continue;
        }
        for dep in deps(manifest, false)
            .into_iter()
            .chain(deps(manifest, true))
        {
            assert!(
                !dep.contains("rqbit") && !dep.contains("torrent") || dep == "duckly-torrent",
                "{krate} depends on {dep}; only duckly-torrent may use a BitTorrent library"
            );
        }
    }
}
