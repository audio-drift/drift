//! YouTube Music's own API (`youtubei/v1`), as `musicRequest` and
//! `musicBody` in `backend.cpp` call it, and the covers from `i.ytimg.com`.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use drift_core::{Track, simd};
use eframe::egui::ColorImage;
use serde_json::{Value, json};

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT
        .get_or_init(|| ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).build().new_agent())
}

fn music(endpoint: &str, mut body: Value) -> Result<Vec<u8>, String> {
    // The client version is any recent web one; the endpoint checks only its shape.
    body["context"] = json!({"client": {"clientName": "WEB_REMIX", "clientVersion": "1.20250101.01.00", "hl": "en"}});
    let url = format!("https://music.youtube.com/youtubei/v1/{endpoint}?prettyPrint=false");
    let mut response = agent()
        .post(&url)
        .header("Origin", "https://music.youtube.com")
        .send_json(&body)
        .map_err(|e| format!("Couldn't reach YouTube Music: {e}"))?;
    response.body_mut().with_config().limit(32 << 20).read_to_vec().map_err(|e| e.to_string())
}

/// Songs matching `query`, with YouTube Music's own "Songs" filter.
pub fn search(query: &str) -> Result<Vec<Track>, String> {
    let body = json!({"query": query, "params": "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D"});
    Ok(simd::parse_search(&music("search", body)?))
}

/// The radio mix that follows `seed`.
pub fn mix(seed: &Track) -> Result<Vec<Track>, String> {
    let body = json!({"videoId": seed.id, "playlistId": format!("RDAMVM{}", seed.id), "isAudioOnly": true});
    let tracks = simd::parse_radio(&music("next", body)?);
    if tracks.is_empty() { Err("YouTube Music returned no tracks.".into()) } else { Ok(tracks) }
}

/// A video's cover, cropped square as the window shows it.
pub fn cover(id: &str) -> Option<Arc<ColorImage>> {
    let url = format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg");
    let bytes = agent().get(&url).call().ok()?.body_mut().read_to_vec().ok()?;
    decode_cover(&bytes)
}

/// Decodes a JPEG and crops its middle square.
pub fn decode_cover(bytes: &[u8]) -> Option<Arc<ColorImage>> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?;
    let side = image.width().min(image.height());
    let square = image.crop_imm((image.width() - side) / 2, (image.height() - side) / 2, side, side).to_rgba8();
    Some(Arc::new(ColorImage::from_rgba_unmultiplied([side as usize, side as usize], square.as_raw())))
}
