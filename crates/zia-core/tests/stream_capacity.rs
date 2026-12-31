use zia_core::event_loop::{HttpStreamBody, StreamChunk};

#[test]
fn queue_admits_one_bounded_chunk_at_a_time() {
    let body = HttpStreamBody::default();
    let limit = HttpStreamBody::MAX_CHUNK_BYTES;
    assert!(!body.push_chunk(vec![0; limit + 1]));
    assert!(body.push_chunk(vec![1; limit]));
    assert!(!body.push_chunk(vec![2; limit]));

    let runtime = compio::runtime::Runtime::new().expect("compio");
    runtime.block_on(async {
        assert!(matches!(body.next_chunk().await, StreamChunk::Data(data) if data.len() == limit));
        assert!(body.push_chunk(vec![2]));
        body.close();
        assert!(matches!(body.next_chunk().await, StreamChunk::Data(data) if data == vec![2]));
        assert!(matches!(body.next_chunk().await, StreamChunk::Close));
    });
}

#[test]
fn abort_discards_pending_data_and_closes_admission() {
    let body = HttpStreamBody::default();
    assert!(body.push_chunk(vec![1; 128]));
    body.abort();
    assert!(!body.push_chunk(vec![2]));
    let runtime = compio::runtime::Runtime::new().expect("compio");
    runtime.block_on(async {
        assert!(matches!(body.next_chunk().await, StreamChunk::Abort));
    });
}
