//! Developer CLI for duckly. For now a scratch pad that exercises the model crate.

use duckly_model::{ContentType, MediaRef, VideoRef};

fn main() {
    let movie = MediaRef::new(ContentType::movie(), "tt0000001");
    let episode = VideoRef::new(ContentType::series(), "tt0000002");
    let custom = ContentType::new("anime");

    println!("movie: {movie:?}");
    println!("episode: {episode:?}");
    println!("custom type: {custom:?}");
    println!(
        "is movie? {}",
        movie.content_type.as_str() == ContentType::MOVIE
    );
}
