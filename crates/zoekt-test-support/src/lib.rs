use zoekt_core::Repository;
use zoekt_index::{Document, InMemoryIndex};

pub fn sample_index() -> InMemoryIndex {
    InMemoryIndex::build(
        Repository {
            name: "sample".to_string(),
            ..Repository::default()
        },
        vec![
            Document::new(
                "src/lib.rs",
                b"pub fn alpha() {}\npub fn beta() {}".to_vec(),
            ),
            Document::new("README.md", b"sample search project".to_vec()),
        ],
    )
}
