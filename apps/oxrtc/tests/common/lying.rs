//! A camera that lies: an RTSP server that describes a parameter set of the
//! test's choosing, plays for a moment and drops the connection, and the
//! parameter sets it can be given.

use std::net::SocketAddr;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// An RTSP camera that answers `DESCRIBE` with the parameter set `sps`, plays
/// for a moment and drops the connection: what a slate is then shaped after.
pub async fn lying_camera(sps: Vec<u8>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(converse(stream, sps.clone(), address));
        }
    });
    format!("rtsp://{address}/cam")
}

async fn converse(mut stream: TcpStream, sps: Vec<u8>, address: SocketAddr) {
    let mut held = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        while let Some(end) = held.windows(4).position(|w| w == b"\r\n\r\n") {
            let request = String::from_utf8_lossy(&held[..end]).into_owned();
            held.drain(..end + 4);
            let method = request.split(' ').next().unwrap_or_default().to_owned();
            let cseq = request.lines().find_map(|l| l.strip_prefix("CSeq: ")).unwrap_or("1").to_owned();
            let body = format!(
                "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=x\r\nt=0 0\r\nm=video 0 RTP/AVP 96\r\n\
                 a=rtpmap:96 H264/90000\r\na=fmtp:96 packetization-mode=1;sprop-parameter-sets={},{}\r\n\
                 a=control:trackID=0\r\n",
                STANDARD.encode(&sps),
                STANDARD.encode([0x68, 0xCE, 0x3C, 0x80]),
            );
            let extra = match method.as_str() {
                "OPTIONS" => "Public: OPTIONS, DESCRIBE, SETUP, PLAY, TEARDOWN\r\n\r\n".to_owned(),
                "DESCRIBE" => format!(
                    "Content-Base: rtsp://{address}/cam/\r\nContent-Type: application/sdp\r\n\
                     Content-Length: {}\r\n\r\n{body}",
                    body.len()
                ),
                "SETUP" => "Session: 1\r\nTransport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n\r\n".to_owned(),
                _ => "Session: 1\r\n\r\n".to_owned(),
            };
            let reply = format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\n{extra}");
            if stream.write_all(reply.as_bytes()).await.is_err() {
                return;
            }
            if method == "PLAY" {
                tokio::time::sleep(Duration::from_millis(200)).await;
                return;
            }
        }
        match stream.read(&mut buffer).await {
            Ok(n) if n > 0 => held.extend_from_slice(&buffer[..n]),
            _ => return,
        }
    }
}

/// An H.264 SPS of `profile` and `level` for a picture of `mbs` macroblocks,
/// written bit by bit.
pub fn sps(profile: u8, level: u8, mbs: (u32, u32), shape: Shape) -> Vec<u8> {
    let mut w = oxrtc_slate::h264::bitwriter::BitWriter::new();
    w.bits(u32::from(profile), 8);
    w.bits(0, 8);
    w.bits(u32::from(level), 8);
    w.ue(0); // seq_parameter_set_id
    if profile >= 100 {
        w.ue(if shape == Shape::Yuv444 { 3 } else { 1 });
        if shape == Shape::Yuv444 {
            w.bit(false); // separate_colour_plane_flag
        }
        let extra = if shape == Shape::TenBits { 2 } else { 0 };
        w.ue(extra);
        w.ue(extra);
        w.bit(false);
        w.bit(false);
    }
    w.ue(0); // log2_max_frame_num_minus4
    if shape == Shape::PocOne {
        w.ue(1);
        w.bit(false);
        w.ue(0); // offset_for_non_ref_pic (se 0)
        w.ue(0); // offset_for_top_to_bottom_field (se 0)
        w.ue(1);
        w.ue(0);
    } else {
        w.ue(2);
    }
    w.ue(1); // max_num_ref_frames
    w.bit(false);
    w.ue(mbs.0 - 1);
    w.ue(mbs.1 - 1);
    w.bit(shape != Shape::Interlaced); // frame_mbs_only_flag
    if shape == Shape::Interlaced {
        w.bit(false); // mb_adaptive_frame_field_flag
    }
    w.bit(true); // direct_8x8_inference_flag
    w.bit(false); // frame_cropping_flag
    w.bit(false); // vui_parameters_present_flag
    let mut nal = vec![0x67];
    nal.extend(w.finish());
    nal
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Plain,
    Interlaced,
    Yuv444,
    TenBits,
    PocOne,
}
