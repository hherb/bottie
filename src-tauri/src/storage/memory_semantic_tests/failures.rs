//! A failed batch says why. It marks the index failed, or says that it could not (#226).

use super::{
    super::{ConversationStore, memory_semantic::SemanticEmbedder, tests::test_database_path},
    EMBEDDING_DIMENSIONS, FixtureEmbedder, SemanticIndexState, append_chunked_message,
};

/// Makes the store refuse `event`, as a full disk would.
fn refuse(store: &ConversationStore, event: &str) {
    store
        .open()
        .and_then(|connection| {
            Ok(connection.execute_batch(&format!(
                "CREATE TRIGGER refuse BEFORE {event} BEGIN SELECT RAISE(ABORT, 'refused'); END;"
            ))?)
        })
        .expect("trigger should be created");
}

/// A store with chunks to embed.
fn store_with_chunks() -> ConversationStore {
    let store =
        ConversationStore::initialize(test_database_path()).expect("storage should initialize");
    let conversation = store
        .create_conversation("Semantic failures")
        .expect("conversation should create");
    append_chunked_message(&store, &conversation.id);
    store
}

/// Runs one batch that must fail; returns its log text and the state and code the settings view then shows.
fn failed_batch(
    store: &ConversationStore,
    embedder: &mut impl SemanticEmbedder,
) -> (String, SemanticIndexState, Option<String>) {
    let error = store
        .process_next_semantic_batch(embedder, 2)
        .expect_err("the batch should fail");
    let progress = store
        .semantic_index_progress()
        .expect("progress should load");
    (error.log_text(), progress.state, progress.error_code)
}

/// Returns a fixed answer to every request.
struct Fixed(Result<Vec<Vec<f32>>, String>);

impl SemanticEmbedder for Fixed {
    fn embed(&mut self, _: &[String]) -> Result<Vec<Vec<f32>>, String> {
        self.0.clone()
    }
}

#[test]
fn a_failed_batch_names_its_code_and_stores_only_the_code() {
    for (answer, cause, code) in [
        (
            Err("embedding_runtime: OrtSession".to_owned()),
            "embedding_runtime: OrtSession",
            "embedding_runtime",
        ),
        (Ok(Vec::new()), "embedding_count", "embedding_count"),
        (
            Ok(vec![vec![0.0; 2]; 2]),
            "embedding_dimensions",
            "embedding_dimensions",
        ),
        (
            Ok(vec![vec![f32::NAN; EMBEDDING_DIMENSIONS]; 2]),
            "embedding_values",
            "embedding_values",
        ),
    ] {
        assert_eq!(
            failed_batch(&store_with_chunks(), &mut Fixed(answer)),
            (
                format!("internal: {cause}"),
                SemanticIndexState::Failed,
                Some(code.to_owned())
            )
        );
    }
}

/// The settings view would otherwise show "Indexing" until the next wake.
#[test]
fn a_batch_that_cannot_be_saved_marks_the_index_failed() {
    let store = store_with_chunks();
    refuse(&store, "INSERT ON memory_embedding_records");

    assert_eq!(
        failed_batch(&store, &mut FixtureEmbedder::new(EMBEDDING_DIMENSIONS)),
        (
            "internal: index_storage: internal: Error code 1811: constraint failed".to_owned(),
            SemanticIndexState::Failed,
            Some("index_storage".to_owned())
        )
    );
}

/// On a full disk the `failed` state cannot be stored either, and the stored row still says "indexing". The settings
/// view reads through another handle of the store than the worker, and must still stop showing work in progress (#330).
#[test]
fn a_failure_that_cannot_be_stored_is_reported_until_a_state_is_stored_again() {
    let store = store_with_chunks();
    let settings_view = store.clone();
    refuse(
        &store,
        "UPDATE ON memory_semantic_metadata WHEN NEW.state = 'failed'",
    );

    let (logged, ..) = failed_batch(&store, &mut FixtureEmbedder::new(2));

    assert_eq!(
        logged,
        "internal: embedding_dimensions; state not saved: internal: Error code 1811: constraint failed"
    );
    let shown = settings_view
        .semantic_index_progress()
        .expect("progress should load");
    assert_eq!(
        (shown.state, shown.error_code.as_deref()),
        (SemanticIndexState::Failed, Some("embedding_dimensions"))
    );

    // The next batch works, so the stored state counts again.
    store
        .process_next_semantic_batch(&mut FixtureEmbedder::new(EMBEDDING_DIMENSIONS), 2)
        .expect("the batch should be saved");
    let shown = settings_view
        .semantic_index_progress()
        .expect("progress should load");
    assert_ne!(shown.state, SemanticIndexState::Failed);
    assert_eq!(shown.error_code, None);
}
