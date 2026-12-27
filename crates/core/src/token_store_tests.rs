#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

#[tokio::test]
async fn a_value_put_under_a_namespace_and_key_is_read_back_under_the_same_pair() {
    let store = MemoryTokenStore::new();
    assert_eq!(store.get("ring", "refresh_token").await, None);
    store.put("ring", "refresh_token", "r-1".into()).await.unwrap();
    assert_eq!(store.get("ring", "refresh_token").await, Some("r-1".into()));
}

#[tokio::test]
async fn a_second_put_replaces_the_first() {
    let store = MemoryTokenStore::new();
    store.put("ring", "refresh_token", "r-1".into()).await.unwrap();
    store.put("ring", "refresh_token", "r-2".into()).await.unwrap();
    assert_eq!(store.get("ring", "refresh_token").await, Some("r-2".into()));
}

#[tokio::test]
async fn one_namespace_s_key_never_reads_back_as_another_s() {
    let store = MemoryTokenStore::new();
    store.put("ring", "refresh_token", "ring-token".into()).await.unwrap();
    store.put("xiaomi", "refresh_token", "xiaomi-token".into()).await.unwrap();
    store.put("ring", "access_token", "ring-access".into()).await.unwrap();
    assert_eq!(store.get("ring", "refresh_token").await, Some("ring-token".into()));
    assert_eq!(store.get("xiaomi", "refresh_token").await, Some("xiaomi-token".into()));
    assert_eq!(store.get("ring", "access_token").await, Some("ring-access".into()));
    assert_eq!(store.get("xiaomi", "access_token").await, None);
}

#[tokio::test]
async fn the_memory_store_never_refuses_a_put() {
    let store = MemoryTokenStore::new();
    for n in 0..8 {
        assert_eq!(store.put("wyze", "api_key", format!("k-{n}")).await, Ok(()));
    }
}
