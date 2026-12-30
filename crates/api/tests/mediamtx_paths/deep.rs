//! The same layout for a name with slashes, and the HLS address (PE3).

use super::*;

/// N-PATHS-REGEX PE3: MediaMTX's `^/(.+?)/(whip|whep)$` takes a name with
/// slashes, and so do the session's routes.
#[tokio::test]
async fn a_name_with_slashes_takes_an_offer_a_trickle_and_a_delete() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    api.hub.upsert("live/cam1", &["fake:cam1"]).unwrap();
    let auth = basic(USER, PASS);
    for kind in ["whip", "whep"] {
        let path = format!("/live/cam1/{kind}");
        let reply = post(&api, &path, &[SDP], OFFER).await;
        assert_eq!(reply.status, StatusCode::CREATED, "{kind}: {}", reply.text());
        assert_eq!(reply.headers[header::LOCATION], format!("{path}/{RESOURCE}").as_str());
        let options = api.send(Method::OPTIONS, &path, vec![], Some(&auth)).await;
        assert_eq!(options.status, StatusCode::NO_CONTENT);
        let wrong = api.send(Method::GET, &path, vec![], Some(&auth)).await;
        assert_ne!(wrong.status, StatusCode::OK);
        let session = format!("{path}/{RESOURCE}");
        let reply = api.send_with(Method::PATCH, &session, b"a=candidate:1".to_vec(), Some(&auth), &[FRAGMENT]).await;
        assert_eq!(reply.status, StatusCode::NO_CONTENT, "{kind}");
        let reply = api.send(Method::DELETE, &session, vec![], Some(&auth)).await;
        assert_eq!(reply.status, StatusCode::OK, "{kind}");
        assert_eq!(post(&api, &path, &[SDP], OFFER).await.status, StatusCode::CREATED);
        assert_eq!(api.send(Method::OPTIONS, &path, vec![], None).await.status, StatusCode::UNAUTHORIZED);
    }
    for path in ["/live/nobody/whep", "/live/cam1/x/whep"] {
        failed(&post(&api, path, &[SDP], OFFER).await, StatusCode::NOT_FOUND, "stream not found");
    }
}

#[tokio::test]
async fn mediamtxs_hls_address_redirects_to_the_streams_own_playlist() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    api.hub.upsert("live/cam1", &["fake:cam1"]).unwrap();
    let auth = basic(USER, PASS);
    for name in ["cam", "live/cam1"] {
        let reply = api.send(Method::GET, &format!("/{name}/index.m3u8"), vec![], Some(&auth)).await;
        assert_eq!(reply.status, StatusCode::TEMPORARY_REDIRECT, "{name}: {}", reply.text());
        let location = format!("/api/stream.m3u8?src={name}&video&audio=aac,opus");
        assert_eq!(reply.headers[header::LOCATION], location.as_str());
        let reply = api.send(Method::GET, &format!("/{name}/index.m3u8?src=x&mp4"), vec![], Some(&auth)).await;
        assert_eq!(reply.headers[header::LOCATION], format!("/api/stream.m3u8?src={name}&mp4").as_str());
        let anonymous = api.send(Method::GET, &format!("/{name}/index.m3u8"), vec![], None).await;
        assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    }
    for path in ["/nobody/index.m3u8", "/live/nobody/index.m3u8", "/api/x/index.m3u8"] {
        let reply = api.send(Method::GET, path, vec![], Some(&auth)).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }
}
