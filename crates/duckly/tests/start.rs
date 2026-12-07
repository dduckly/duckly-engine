//! The facade starts an engine with its default adapters, torrents included, without
//! touching the network: librqbit only starts with the first torrent.

#![allow(clippy::expect_used)]

use duckly::protocol::View;
use duckly::{Options, start};

#[tokio::test]
async fn the_default_engine_starts_in_memory_without_network() {
    let engine = start(Options::default()).await.expect("engine starts");
    let mut addons = engine.handle().addons();
    let view = addons
        .wait_until(|v| matches!(v, View::Addons(_)))
        .await
        .expect("an addons view");
    let View::Addons(a) = view.as_ref() else {
        panic!("addons")
    };
    assert!(a.providers.is_empty(), "the engine ships without addons");
    engine.shutdown().await;
}
