//! The HTTP speech engine against a stand-in engine: what is asked, what is
//! sent where, and what an answer must be.

use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

const WAV: &[u8] = b"RIFF\x24\x00\x00\x00WAVEfmt ";

/// A server that answers each request with the next of `answers` (status,
/// body) and records the requests.
async fn stand(answers: Vec<(u16, Vec<u8>)>) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        let mut answers = answers.into_iter();
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = socket.read(&mut chunk).await.unwrap();
                request.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&request).into_owned();
                let Some(head) = text.find("\r\n\r\n") else { continue };
                let length = text
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ").map(str::to_owned))
                    .map_or(0, |v| v.parse::<usize>().unwrap());
                if request.len() >= head + 4 + length || n == 0 {
                    break;
                }
            }
            log.lock().unwrap().push(String::from_utf8_lossy(&request).into_owned());
            let (status, body) = answers.next().unwrap_or((500, Vec::new()));
            let head = format!("HTTP/1.1 {status} x\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
        }
    });
    (port, seen)
}

fn request(text: &str) -> SpeechRequest {
    SpeechRequest { text: text.into(), voice: Some("amy".into()), lang: Some("fr-CH".into()) }
}

async fn say(settings: HttpTtsSettings, text: &str) -> Result<Bytes, TtsError> {
    let engine = HttpTts::new(settings).map_err(TtsError::Unavailable)?;
    engine.synthesize(request(text), CancellationToken::new()).await
}

fn get(port: u16, path: &str) -> HttpTtsSettings {
    HttpTtsSettings { url: format!("http://127.0.0.1:{port}{path}"), ..HttpTtsSettings::default() }
}

#[tokio::test]
async fn a_get_carries_the_values_percent_encoded_and_the_headers() {
    let (port, seen) = stand(vec![(200, WAV.to_vec())]).await;
    let mut settings = get(port, "/api/tts?text={text}&voice={voice}&lang={lang}&raw={x}");
    settings.headers = vec![("Authorization".into(), "Bearer s3cret".into())];
    let audio = say(settings, "Who's there? {voice} & 100%").await.unwrap();
    assert_eq!(audio.as_ref(), WAV);
    let request = seen.lock().unwrap().first().cloned().unwrap();
    let first = request.lines().next().unwrap();
    assert!(
        first.starts_with("GET /api/tts?text=Who%27s%20there%3F%20%7Bvoice%7D%20%26%20100%25&voice=amy&lang=fr-CH"),
        "{first}"
    );
    assert!(request.to_ascii_lowercase().contains("authorization: bearer s3cret"), "{request}");
}

#[tokio::test]
async fn a_post_sends_a_json_body_whose_strings_hold_the_values() {
    let (port, seen) = stand(vec![(200, b"OggS....".to_vec())]).await;
    let mut settings = get(port, "/v1/audio/speech");
    settings.body = Some(r#"{"model":"tts-1","input":"{text}","voice":"{voice}"}"#.into());
    say(settings, "He said \"go\"\nand {lang}\\").await.unwrap();
    let request = seen.lock().unwrap().first().cloned().unwrap();
    assert!(request.starts_with("POST /v1/audio/speech "), "{request}");
    assert!(request.to_ascii_lowercase().contains("content-type: application/json"), "{request}");
    let body = request.split_once("\r\n\r\n").unwrap().1;
    let json: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(json["input"], "He said \"go\"\nand {lang}\\");
    assert_eq!(json["voice"], "amy");
    assert_eq!(json["model"], "tts-1");
}

#[tokio::test]
async fn an_answer_that_names_the_audio_is_followed_with_the_headers_on_the_same_server_only() {
    let (port, seen) = stand(vec![(200, br#"{"url":"/api/tts_proxy/abc.wav"}"#.to_vec()), (200, WAV.to_vec())]).await;
    let mut settings = get(port, "/api/tts_get_url");
    settings.body = Some(r#"{"engine_id":"tts.piper","message":"{text}"}"#.into());
    settings.headers = vec![("Authorization".into(), "Bearer t".into())];
    settings.response_url = Some("url".into());
    assert_eq!(say(settings.clone(), "hi").await.unwrap().as_ref(), WAV);
    let requests = seen.lock().unwrap().clone();
    assert!(requests[1].starts_with("GET /api/tts_proxy/abc.wav "), "{}", requests[1]);
    assert!(requests[1].to_ascii_lowercase().contains("authorization: bearer t"));

    let (other, other_seen) = stand(vec![(200, WAV.to_vec())]).await;
    let answer = format!(r#"{{"url":"http://127.0.0.1:{other}/a.wav"}}"#);
    let (port, _) = stand(vec![(200, answer.into_bytes())]).await;
    settings.url = format!("http://127.0.0.1:{port}/api/tts_get_url");
    say(settings.clone(), "hi").await.unwrap();
    let request = other_seen.lock().unwrap().first().cloned().unwrap();
    assert!(!request.to_ascii_lowercase().contains("authorization"), "a token left its server: {request}");

    let (port, _) = stand(vec![(200, br#"{"path":"/x"}"#.to_vec())]).await;
    settings.url = format!("http://127.0.0.1:{port}/api/tts_get_url");
    let error = say(settings, "hi").await.unwrap_err();
    assert!(matches!(&error, TtsError::Failed(m) if m.contains("no field url")), "{error}");
}

#[tokio::test]
async fn an_error_a_redirect_a_page_or_too_much_is_a_failure_that_quotes_nothing() {
    for (status, body, says) in [
        (401, b"no".to_vec(), "answered 401"),
        (302, Vec::new(), "redirects"),
        (200, b"<html>login</html>".to_vec(), "not answer with audio"),
        (200, b"{\"error\":1}".to_vec(), "not answer with audio"),
        (200, Vec::new(), "not answer with audio"),
        (200, vec![b'R'; MAX_SPEECH_BYTES + 1], "more than"),
    ] {
        let (port, _) = stand(vec![(status, body)]).await;
        let settings = get(port, "/tts?token=s3cret&t={text}");
        let error = say(settings, "hi").await.unwrap_err().to_string();
        assert!(error.contains(says), "{error}");
        assert!(!error.contains("s3cret") && !error.contains("127.0.0.1"), "{error}");
    }
    let error = say(get(1, "/tts?key=s3cret"), "hi").await.unwrap_err().to_string();
    assert!(!error.contains("s3cret"), "{error}");
}

#[test]
fn a_template_is_refused_when_a_request_could_choose_the_server() {
    for url in [
        "http://{text}/say",
        "http://tts{lang}.local/say",
        "http://{voice}@tts.local/",
        "http://user:pw@tts.local/",
        "ftp://tts.local/",
        "tts.local/say",
        "http:///say",
        "http://tts.local/a b",
    ] {
        assert!(check_template(url).is_err(), "{url}");
    }
    for url in ["http://tts.local:5002/api/tts?text={text}", "https://[::1]:8123/api/{lang}/{text}.wav"] {
        assert_eq!(check_template(url), Ok(()), "{url}");
    }
    let mut settings = get(80, "/");
    settings.method = Some("PUT".into());
    assert!(check_settings(&settings).is_err());
    settings.method = Some("get".into());
    settings.body = Some("{}".into());
    assert!(check_settings(&settings).is_err());
    settings.method = None;
    settings.headers = vec![("Host".into(), "other".into())];
    assert!(check_settings(&settings).is_err());
    settings.headers = vec![("x-key".into(), "a\r\nb".into())];
    assert!(check_settings(&settings).is_err());
    settings.headers = vec![("x-key".into(), "s3cret".into())];
    assert_eq!(check_settings(&settings), Ok(()));
    assert!(!format!("{settings:?}").contains("s3cret"));
}

#[test]
fn a_phrase_cannot_change_the_path() {
    for text in [".", ".."] {
        let error = target("http://h/a/{text}/say", &request(text)).unwrap_err();
        assert!(matches!(error, TtsError::Invalid(_)), "{text}");
        assert_eq!(target("http://h/say?t={text}", &request(text)).unwrap().path(), "/say");
    }
    assert_eq!(target("http://h/a/{text}.wav", &request("..")).unwrap().path(), "/a/...wav");
    assert_eq!(target("http://h/a/{text}", &request("x/../y")).unwrap().path(), "/a/x%2F..%2Fy");
}

proptest! {
    #[test]
    fn no_value_changes_the_server_or_breaks_the_body(
        text in "\\PC{0,200}|[.%/?#{}\"\\\\]{0,12}",
        voice in "[a-zA-Z0-9_.:+ -]{0,20}|\\PC{0,10}",
        lang in "[a-zA-Z-]{0,8}",
    ) {
        fuzz_expand(&text, &voice, &lang);
    }
}
