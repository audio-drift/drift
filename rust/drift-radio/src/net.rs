//! YouTube Music's own API (`youtubei/v1`), as `musicRequest` and
//! `musicBody` in `backend.cpp` call it, and the covers from `i.ytimg.com`.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};

use crate::engine::Cover;

/// A request to one of YouTube Music's endpoints.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    /// "next", "search" or "browse".
    pub endpoint: &'static str,
    /// The body, without its client context.
    pub body: Value,
    /// "hl": the language of the names in the answer.
    pub language: String,
    /// "gl": the country whose catalog it is; empty for the one YouTube Music picks.
    pub region: String,
}

impl Request {
    /// A request answered in English, for YouTube Music's choice of country.
    pub fn new(endpoint: &'static str, body: Value) -> Self {
        Self { endpoint, body, language: "en".into(), region: String::new() }
    }
}

/// The one HTTP agent, for YouTube's API and its streams ([`direct`](crate::direct) too).
pub(crate) fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .new_agent()
    })
}

/// The body with YouTube Music's client context: any recent web client version will do.
pub fn body(request: &Request) -> Value {
    let mut client = json!({"clientName": "WEB_REMIX", "clientVersion": "1.20250101.01.00", "hl": request.language});
    if !request.region.is_empty() {
        client["gl"] = json!(request.region);
    }
    let mut body = request.body.clone();
    body["context"] = json!({ "client": client });
    body
}

/// Sends a request and returns the answer, or what went wrong.
pub fn post(request: &Request) -> Result<Vec<u8>, String> {
    let url = format!("https://music.youtube.com/youtubei/v1/{}?prettyPrint=false", request.endpoint);
    let answer = agent()
        .post(&url)
        .header("Origin", "https://music.youtube.com")
        .send_json(body(request))
        .and_then(|mut response| response.body_mut().with_config().limit(32 << 20).read_to_vec())
        .map_err(|e| e.to_string());
    if let Err(e) = &answer {
        crate::log::note("net", &format!("{}: {e}", request.endpoint));
    }
    answer
}

/// True if YouTube refuses to give the whole file at a stream link, as mpv asks for it. About one
/// link in ten is like that from the start: it gives the first megabyte and answers 403 to anything
/// past it, while another link to the same video works. Any other trouble is left to mpv to find.
pub fn refuses_stream(url: &str) -> bool {
    // Only the answer's status is read; the file is left unread and the connection closed.
    let answer = agent()
        .get(url)
        .header("Range", "bytes=0-")
        .config()
        .timeout_global(Some(Duration::from_secs(3)))
        .build()
        .call();
    matches!(answer, Err(ureq::Error::StatusCode(403)))
}

/// A video's cover as YouTube serves it, a 320×180 JPEG.
pub fn cover_jpeg(id: &str) -> Option<Vec<u8>> {
    let url = format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg");
    agent().get(&url).call().ok()?.body_mut().read_to_vec().ok()
}

/// A video's cover, cropped square as the window shows it.
pub fn cover(id: &str) -> Option<Arc<Cover>> {
    decode_cover(&cover_jpeg(id)?)
}

/// The address of a picture from YouTube Music's answers at this many pixels a side, cropped square around what
/// matters in it. One from elsewhere than its picture servers comes as it is.
fn sized(url: &str, side: u32) -> String {
    let host = url.strip_prefix("https://").and_then(|rest| rest.split('/').next()).unwrap_or_default();
    match url.rsplit_once('=') {
        Some((base, _)) if host.ends_with(".googleusercontent.com") || host.ends_with(".ggpht.com") => {
            format!("{base}=w{side}-h{side}-p-l90-rj")
        }
        _ => url.to_owned(),
    }
}

/// An artist's photo or a release's cover, square, at about this many pixels a side.
pub fn picture(url: &str, side: u32) -> Option<Arc<Cover>> {
    if !url.starts_with("https://") {
        return None;
    }
    let bytes = agent().get(&sized(url, side)).call().ok()?.body_mut().read_to_vec().ok()?;
    let picture = decode_cover(&bytes)?;
    Some(if side <= ROW_COVER { Arc::new(shrink(&picture)) } else { picture })
}

/// Decodes a JPEG and crops its middle square.
pub fn decode_cover(bytes: &[u8]) -> Option<Arc<Cover>> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?;
    let side = image.width().min(image.height());
    let square = image.crop_imm((image.width() - side) / 2, (image.height() - side) / 2, side, side).to_rgba8();
    Some(Arc::new(Cover { side, rgba: square.into_raw() }))
}

/// The most pixels a side of a cover in Up next.
pub const ROW_COVER: u32 = 96;

/// A cover at [`ROW_COVER`] pixels a side; a smaller one as it is.
pub fn shrink(cover: &Cover) -> Cover {
    let whole = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(cover.side, cover.side, cover.rgba.as_slice());
    match whole {
        Some(whole) if cover.side > ROW_COVER => {
            let small = image::imageops::resize(&whole, ROW_COVER, ROW_COVER, image::imageops::FilterType::Triangle);
            Cover { side: ROW_COVER, rgba: small.into_raw() }
        }
        _ => Cover { side: cover.side, rgba: cover.rgba.clone() },
    }
}

/// A GET with Drift's user agent, which GitHub's API wants.
pub fn get(url: &str, user_agent: &str, timeout: Duration) -> Result<ureq::http::Response<ureq::Body>, String> {
    let response =
        agent().get(url).header("User-Agent", user_agent).config().timeout_global(Some(timeout)).build().call();
    response.map_err(|e| {
        crate::log::note("net", &format!("{url}: {e}"));
        e.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_asked_for_in_its_size() {
        for (url, asked) in [
            (
                "https://yt3.googleusercontent.com/a-b=w540-h225-p-l90-rj",
                "https://yt3.googleusercontent.com/a-b=w96-h96-p-l90-rj",
            ),
            ("https://yt3.ggpht.com/ytc/x=w750-h312-l90-rj-dcgaCSyDwH", "https://yt3.ggpht.com/ytc/x=w96-h96-p-l90-rj"),
            ("https://yt3.ggpht.com/ytc/x", "https://yt3.ggpht.com/ytc/x"),
            ("https://i.ytimg.com/vi/x/hq720.jpg?sqp=a&rs=b", "https://i.ytimg.com/vi/x/hq720.jpg?sqp=a&rs=b"),
        ] {
            assert_eq!(sized(url, 96), asked);
        }
        assert!(picture("http://yt3.ggpht.com/x", 96).is_none());
    }

    /// Against YouTube Music itself: from a song to its artist's page and the pictures there.
    #[test]
    #[ignore = "needs the network"]
    fn youtube_gives_an_artist() {
        let ask = |endpoint, body| post(&Request::new(endpoint, body)).expect("an answer");
        let artists =
            drift_core::parse_track_artists(&ask("next", json!({"videoId": "Z4jQ4hZfk00", "isAudioOnly": true})));
        let page = &artists.first().expect("an artist of the song").1;
        let four =
            drift_core::parse_track_artists(&ask("next", json!({"videoId": "GnUBDp3NWj8", "isAudioOnly": true})));
        assert_eq!(four.len(), 4, "{four:?}");
        assert!(four.iter().all(|(_, page)| page.starts_with("UC")), "{four:?}");
        let artist = drift_core::parse_artist(&ask("browse", json!({"browseId": page}))).expect("an artist");
        assert_eq!((artist.name.as_str(), artist.songs.len()), ("Kino", 5));
        assert!(!artist.details.is_empty() && !artist.releases.is_empty() && !artist.similar.is_empty());
        assert_eq!(picture(&artist.photo, 240).expect("a photo").side, 240);
        for tile in artist.releases.iter().chain(&artist.similar) {
            assert!(picture(&tile.picture, ROW_COVER).is_some_and(|p| p.side <= ROW_COVER), "{tile:?}");
        }
        for playlist in [&artist.playlist, &artist.releases[0].id] {
            let songs = drift_core::parse_radio(&ask("next", json!({"playlistId": playlist, "isAudioOnly": true})));
            assert!(songs.len() > 3, "{playlist}: {songs:?}");
        }
    }

    #[test]
    fn a_cover_shrinks_to_a_row_and_never_grows() {
        // The left half red, the right half blue.
        let halves = |side: u32| {
            let pixel = |i: u32| if i % side < side / 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] };
            Cover { side, rgba: (0..side * side).flat_map(pixel).collect() }
        };
        let small = shrink(&halves(180));
        assert_eq!((small.side, small.rgba.len()), (ROW_COVER, (ROW_COVER * ROW_COVER * 4) as usize));
        assert_eq!(small.rgba[..4], [255, 0, 0, 255]);
        assert_eq!(small.rgba[small.rgba.len() - 4..], [0, 0, 255, 255]);
        for side in [ROW_COVER, 2] {
            let cover = halves(side);
            let same = shrink(&cover);
            assert_eq!((same.side, same.rgba), (side, cover.rgba));
        }
    }
}
