#![allow(clippy::unwrap_used, clippy::expect_used)]

use infrarust_test_harness::{
    ConnectionState, FakeBackend, ProtocolVersion, ServerSpec, TestProxy,
};

/// The next protocol after Minecraft 26.4.1.
const NEWER_THAN_KNOWN: ProtocolVersion = ProtocolVersion(780);

#[tokio::test]
async fn a_client_newer_than_the_known_protocols_is_told_so_in_an_intercepted_mode() {
    let backend = FakeBackend::builder().spawn().await.unwrap();
    let proxy = TestProxy::builder()
        .server(ServerSpec::offline("lobby").backend(backend.addr()))
        .start()
        .await
        .unwrap();

    let outcome = proxy
        .client(NEWER_THAN_KNOWN)
        .login("Steve")
        .await
        .unwrap()
        .disconnected()
        .unwrap();

    assert_eq!(outcome.state, ConnectionState::Login, "{outcome:?}");
    assert!(
        outcome
            .text
            .contains("does not support your Minecraft version"),
        "{outcome:?}"
    );
    assert!(
        outcome
            .text
            .contains(&ProtocolVersion::HIGHEST_KNOWN.to_string()),
        "{outcome:?}"
    );

    proxy.shutdown().await.unwrap();
}
