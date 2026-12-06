//! Developer CLI for duckly. For now a scratch pad that exercises the model crate.

use duckly_model::{Capability, CatalogRole, ContentType, ExtraDef, ResourceKind};

fn main() {
    let catalogs = [
        ("plain list", vec![ExtraDef::optional("skip")]),
        (
            "top",
            vec![ExtraDef::optional("search"), ExtraDef::optional("genre")],
        ),
        ("search only", vec![ExtraDef::mandatory("search")]),
        ("by genre", vec![ExtraDef::mandatory("genre")]),
    ];

    for (name, extras) in &catalogs {
        println!("{name}: {:?}", CatalogRole::from_extras(extras));
    }

    let stream_cap = Capability {
        resource: ResourceKind::Stream,
        types: vec![ContentType::movie(), ContentType::series()],
        id_prefixes: Some(vec!["tt".to_string()]),
    };
    println!("{stream_cap:?}");
}
