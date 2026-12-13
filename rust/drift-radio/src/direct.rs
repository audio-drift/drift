//! Stream links straight from YouTube's player endpoint (`youtubei/v1/player`), as yt-dlp asks
//! for them, without starting yt-dlp: a request takes about 0.15 s where yt-dlp takes two seconds
//! to start. Signed out only, and only what two clients give as plain links, with no JavaScript
//! to run and no PO token; the engine leaves what this misses to yt-dlp.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::net;

/// How long one watch page's session is used before another is taken. How long YouTube keeps
/// one isn't known; one served thirty tracks in a row.
const SESSION_LIFE: Duration = Duration::from_secs(60 * 60);

/// The most a watch page or a player request may take. They take well under a second, and a
/// stalled one would hold the track waiting from yt-dlp, which finds its link anyway.
const TIMEOUT: Duration = Duration::from_secs(5);

/// yt-dlp's `std_headers` User-Agent, for the watch page.
const CHROME_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36";

/// The `PREF` and `SOCS` cookies yt-dlp sets on `.youtube.com` before any request.
const YTDLP_COOKIES: &str = "PREF=hl=en&tz=UTC; SOCS=CAI";

/// One innertube client, as yt-dlp sends it.
struct Client {
    /// yt-dlp's name for it, for the log.
    name: &'static str,
    /// `INNERTUBE_CONTEXT_CLIENT_NAME`, sent as `X-YouTube-Client-Name`.
    number: &'static str,
    /// `INNERTUBE_CONTEXT.client`, verbatim.
    context: &'static str,
}

// Both copied from yt-dlp's `yt_dlp/extractor/youtube/_base.py` `INNERTUBE_CLIENTS` at commit
// 4a30f99 (2026-12-12). YouTube retires old client versions, so these strings age: when direct
// links stop coming, compare them with yt-dlp's again.

/// yt-dlp's own client when it has no JavaScript engine: opus 160k mostly, so the links Drift
/// played through yt-dlp. It wants a watch page's session, or asks to sign in.
const VISIONOS: Client = Client {
    name: "visionos",
    number: "101",
    context: r#"{"clientName": "VISIONOS", "clientVersion": "1.02", "deviceMake": "Apple", "deviceModel": "RealityDevice17,1", "userAgent": "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15", "osName": "visionOS", "osVersion": "26.5.23O471"}"#,
};

/// m4a 128k only, but its links were never refused.
const IOS_PRODUCER: Client = Client {
    name: "ios_producer",
    number: "92",
    context: r#"{"clientName": "IOS_PRODUCER", "clientVersion": "0.147.945", "deviceMake": "Apple", "deviceModel": "iPhone16,2", "userAgent": "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)", "osName": "iPhone", "osVersion": "18.3.2.22D82"}"#,
};

/// What a watch page gives the player requests after it.
#[derive(Clone)]
struct Session {
    visitor_data: String,
    /// The `Cookie` header: yt-dlp's and the page's.
    cookies: String,
    taken: Instant,
}

/// The session every player request goes with, for the whole run.
static SESSION: Mutex<Option<Session>> = Mutex::new(None);

/// A stream link found.
#[derive(Debug)]
pub struct Found {
    /// "opus 133", as yt-dlp's `%(acodec)s %(abr)d` says it.
    pub format: String,
    /// The link, which holds the user's IP address: never logged.
    pub url: String,
    /// YouTube refuses it ([`net::refuses_stream`]) though it was asked for again.
    pub refused: bool,
}

/// An audio format the player offered.
#[derive(Debug, PartialEq)]
struct Audio {
    format: String,
    url: String,
}

/// The link to the audio of video `id`, or why there is none. One YouTube refuses is asked for
/// once more, then from the other client, which gives a lesser format but has never been refused.
pub fn link(id: &str) -> Result<Found, String> {
    let audio = ask(&VISIONOS, id)?;
    let mut found = tried(audio);
    for client in [&VISIONOS, &IOS_PRODUCER] {
        if !found.refused {
            break;
        }
        match ask(client, id) {
            Ok(audio) => found = tried(audio),
            Err(why) => {
                crate::log::note("direct", &format!("{id}: no other link from {}: {why}", client.name));
                break;
            }
        }
    }
    Ok(found)
}

fn tried(audio: Audio) -> Found {
    let refused = net::refuses_stream(&audio.url);
    Found { format: audio.format, url: audio.url, refused }
}

/// One player request for `id`, and its best audio. If the player wants a sign-in, the session
/// is taken again and the video asked for once more.
fn ask(client: &Client, id: &str) -> Result<Audio, String> {
    let (kept, new) = session(id, false)?;
    let mut answer = player(client, id, &kept)?;
    if wants_session(&answer) && !new {
        crate::log::note("direct", &format!("{id}: {} wants a sign-in, taking a new session", client.name));
        let (renewed, _) = session(id, true)?;
        answer = player(client, id, &renewed)?;
    }
    best_audio(&answer, id).map_err(|why| format!("{}: {why}", client.name))
}

/// The session, taken from `id`'s watch page if there is none, it is old, or `renew`; true if new.
fn session(id: &str, renew: bool) -> Result<(Session, bool), String> {
    let kept = SESSION.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(session) = kept.filter(|s| !renew && s.taken.elapsed() < SESSION_LIFE) {
        return Ok((session, false));
    }
    let session = watch_page(id)?;
    *SESSION.lock().unwrap_or_else(PoisonError::into_inner) = Some(session.clone());
    Ok((session, true))
}

/// The visitorData and cookies of a watch page, read as yt-dlp reads them.
fn watch_page(id: &str) -> Result<Session, String> {
    let url = format!("https://www.youtube.com/watch?v={id}&bpctr=9999999999&has_verified=1");
    let mut response = net::agent()
        .get(&url)
        .header("User-Agent", CHROME_UA)
        .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
        .header("Accept-Language", "en-us,en;q=0.5")
        .header("Sec-Fetch-Mode", "navigate")
        .header("Cookie", YTDLP_COOKIES)
        .config()
        .timeout_global(Some(TIMEOUT))
        .build()
        .call()
        .map_err(|e| format!("watch page: {e}"))?;
    let mut cookies = YTDLP_COOKIES.to_owned();
    let set = response.headers().get_all("set-cookie").iter().filter_map(|v| v.to_str().ok());
    for cookie in set.filter_map(|v| v.split(';').next()) {
        cookies.push_str("; ");
        cookies.push_str(cookie.trim());
    }
    let html = response.body_mut().with_config().limit(16 << 20).read_to_string().map_err(|e| e.to_string())?;
    let visitor_data = quoted_after(&html, "\"VISITOR_DATA\":\"").ok_or("watch page: no VISITOR_DATA")?;
    Ok(Session { visitor_data, cookies, taken: Instant::now() })
}

fn quoted_after(text: &str, key: &str) -> Option<String> {
    let start = text.find(key)? + key.len();
    let end = text[start..].find('"')?;
    Some(text[start..start + end].to_owned())
}

/// The player's answer for `id`, asked for as `client`.
fn player(client: &Client, id: &str, session: &Session) -> Result<Value, String> {
    let mut context: Value = serde_json::from_str(client.context).map_err(|e| e.to_string())?;
    let user_agent = context["userAgent"].as_str().unwrap_or(CHROME_UA).to_owned();
    let version = context["clientVersion"].as_str().unwrap_or_default().to_owned();
    context["hl"] = json!("en");
    context["timeZone"] = json!("UTC");
    context["utcOffsetMinutes"] = json!(0);
    let body = json!({
        "context": {"client": context},
        "videoId": id,
        "playbackContext": {"contentPlaybackContext": {"html5Preference": "HTML5_PREF_WANTS"}},
        "contentCheckOk": true,
        "racyCheckOk": true,
    });
    net::agent()
        .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
        .header("X-YouTube-Client-Name", client.number)
        .header("X-YouTube-Client-Version", version)
        .header("Origin", "https://www.youtube.com")
        .header("User-Agent", user_agent)
        .header("Cookie", &session.cookies)
        .header("X-Goog-Visitor-Id", &session.visitor_data)
        .config()
        .timeout_global(Some(TIMEOUT))
        .build()
        .send_json(&body)
        .and_then(|mut response| response.body_mut().with_config().limit(32 << 20).read_json())
        .map_err(|e| format!("{}: {e}", client.name))
}

/// The player asks to sign in to prove it isn't a bot, as it does without a session: an
/// age check asks too, but no session helps that.
fn wants_session(answer: &Value) -> bool {
    let status = &answer["playabilityStatus"];
    status["status"] == "LOGIN_REQUIRED" && !status["reason"].as_str().unwrap_or_default().contains("your age")
}

/// The audio format yt-dlp's `bestaudio` takes from a player answer, if it has a plain link: the
/// video's own language (its original, else its default track, as yt-dlp's `lang` ranks them),
/// then YouTube's audio quality, the codec (opus before AAC) and the bitrate. Unlike yt-dlp, a
/// dubbed or described track and a loudness-compressed (DRC) copy are never taken, though they
/// are all there is: yt-dlp, which gets them, finds the video's own then.
fn best_audio(answer: &Value, id: &str) -> Result<Audio, String> {
    let status = &answer["playabilityStatus"];
    let playability = status["status"].as_str().unwrap_or("no status");
    if playability != "OK" {
        let reason = status["reason"].as_str().unwrap_or_default();
        return Err(if reason.is_empty() { playability.to_owned() } else { format!("{playability}: {reason}") });
    }
    if let Some(answered) = answer["videoDetails"]["videoId"].as_str().filter(|answered| *answered != id) {
        return Err(format!("answered for another video, {answered}"));
    }
    let formats = answer["streamingData"]["adaptiveFormats"].as_array().map(Vec::as_slice).unwrap_or_default();
    let audio: Vec<&Value> =
        formats.iter().filter(|f| f["mimeType"].as_str().is_some_and(|m| m.starts_with("audio/"))).collect();
    let best = audio
        .iter()
        .filter(|f| f["url"].is_string() && f["isDrc"] != true)
        .filter_map(|f| Some((language(f)?, f)))
        .max_by_key(|(language, f)| (*language, quality(f), codec_rank(&codec(f)), bitrate(f)));
    let Some((_, format)) = best else {
        let ciphered = audio.iter().filter(|f| f["signatureCipher"].is_string() || f["cipher"].is_string()).count();
        return Err(format!("no plain audio link among {} audio formats, {ciphered} ciphered", audio.len()));
    };
    let url = format["url"].as_str().unwrap_or_default().to_owned();
    Ok(Audio { format: format!("{} {}", codec(format), (bitrate(format) + 500) / 1000), url })
}

/// How yt-dlp ranks a format's audio track: the original language first, then the default.
/// None for a track in another language, or one that describes the picture.
fn language(format: &Value) -> Option<u8> {
    let track = format.get("audioTrack").filter(|track| track.is_object());
    let Some(track) = track else { return Some(0) };
    let name = track["displayName"].as_str().unwrap_or_default().to_lowercase();
    if name.contains("descriptive") {
        None
    } else if name.contains("original") {
        Some(2)
    } else if track["audioIsDefault"] == true {
        Some(1)
    } else {
        None
    }
}

fn quality(format: &Value) -> u8 {
    match format["audioQuality"].as_str().unwrap_or_default() {
        "AUDIO_QUALITY_HIGH" => 3,
        "AUDIO_QUALITY_MEDIUM" => 2,
        "AUDIO_QUALITY_LOW" => 1,
        _ => 0,
    }
}

/// A format's codec from its `mimeType`: `audio/mp4; codecs="mp4a.40.2"` is "mp4a.40.2".
fn codec(format: &Value) -> String {
    let mime = format["mimeType"].as_str().unwrap_or_default();
    let codecs = mime.split("codecs=\"").nth(1).unwrap_or_default();
    codecs.split(['"', ',']).next().unwrap_or_default().trim().to_owned()
}

fn codec_rank(codec: &str) -> u8 {
    match codec {
        "opus" => 2,
        codec if codec.starts_with("mp4a") => 1,
        _ => 0,
    }
}

/// Bits per second: the average, else the peak.
fn bitrate(format: &Value) -> u64 {
    format["averageBitrate"].as_u64().or(format["bitrate"].as_u64()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opus(itag: u32, kbps: u64, quality: &str) -> Value {
        json!({
            "itag": itag,
            "url": format!("https://stream/{itag}"),
            "mimeType": "audio/webm; codecs=\"opus\"",
            "bitrate": kbps * 1000 + 9000,
            "averageBitrate": kbps * 1000 + 200,
            "audioQuality": quality,
        })
    }

    fn m4a(itag: u32, kbps: u64) -> Value {
        json!({
            "itag": itag,
            "url": format!("https://stream/{itag}"),
            "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
            "bitrate": kbps * 1000,
            "audioQuality": "AUDIO_QUALITY_MEDIUM",
        })
    }

    fn answer(formats: Vec<Value>) -> Value {
        let video = json!({"itag": 18, "url": "https://stream/18", "mimeType": "video/mp4; codecs=\"avc1.42001E\""});
        let mut all = vec![video];
        all.extend(formats);
        json!({
            "playabilityStatus": {"status": "OK"},
            "videoDetails": {"videoId": "v"},
            "streamingData": {"adaptiveFormats": all},
        })
    }

    fn with(mut format: Value, key: &str, value: Value) -> Value {
        format[key] = value;
        format
    }

    fn best(formats: Vec<Value>) -> Result<Audio, String> {
        best_audio(&answer(formats), "v")
    }

    #[test]
    fn takes_the_best_audio_as_yt_dlp_does() {
        let found =
            best(vec![opus(249, 50, "AUDIO_QUALITY_LOW"), m4a(140, 129), opus(251, 133, "AUDIO_QUALITY_MEDIUM")]);
        assert_eq!(found, Ok(Audio { format: "opus 133".into(), url: "https://stream/251".into() }));
        // A better quality wins over the codec, and the average bitrate is the one said.
        let found = best(vec![opus(249, 50, "AUDIO_QUALITY_LOW"), m4a(140, 129)]).unwrap();
        assert_eq!(found.format, "mp4a.40.2 129");
    }

    #[test]
    fn never_takes_a_drc_copy() {
        let drc = with(opus(251, 140, "AUDIO_QUALITY_MEDIUM"), "isDrc", json!(true));
        assert_eq!(best(vec![drc.clone(), m4a(140, 129)]).unwrap().url, "https://stream/140");
        assert!(best(vec![drc]).is_err());
    }

    #[test]
    fn takes_the_original_language_and_never_a_dub() {
        let track = |name: &str, default: bool| json!({"displayName": name, "id": "x", "audioIsDefault": default});
        let original = with(m4a(140, 129), "audioTrack", track("English original", false));
        let dubbed = with(opus(251, 133, "AUDIO_QUALITY_MEDIUM"), "audioTrack", track("German", false));
        let default_dub = with(opus(251, 133, "AUDIO_QUALITY_MEDIUM"), "audioTrack", track("French", true));
        let described = with(opus(251, 133, "AUDIO_QUALITY_MEDIUM"), "audioTrack", track("English descriptive", true));
        assert_eq!(best(vec![dubbed.clone(), original.clone()]).unwrap().url, "https://stream/140");
        // The original beats a default dub, as in yt-dlp.
        assert_eq!(best(vec![default_dub.clone(), original]).unwrap().url, "https://stream/140");
        // With no original named, the default track is the video's own.
        assert_eq!(best(vec![dubbed.clone(), default_dub]).unwrap().format, "opus 133");
        assert!(best(vec![dubbed, described]).is_err());
    }

    #[test]
    fn a_format_without_a_plain_link_is_a_miss() {
        let ciphered = json!({"itag": 251, "signatureCipher": "s=x", "mimeType": "audio/webm; codecs=\"opus\""});
        assert_eq!(best(vec![ciphered]), Err("no plain audio link among 1 audio formats, 1 ciphered".into()));
        // Not the video's muxed format either: yt-dlp may find better.
        assert!(best(vec![]).is_err());
    }

    #[test]
    fn says_why_the_player_refused() {
        let bot =
            json!({"playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": "Sign in to confirm you’re not a bot"}});
        assert_eq!(best_audio(&bot, "v"), Err("LOGIN_REQUIRED: Sign in to confirm you’re not a bot".into()));
        assert!(wants_session(&bot));
        let age = json!({"playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": "Sign in to confirm your age"}});
        assert!(!wants_session(&age));
        assert!(!wants_session(&answer(vec![m4a(140, 129)])));
        let other = with(answer(vec![m4a(140, 129)]), "videoDetails", json!({"videoId": "w"}));
        assert_eq!(best_audio(&other, "v"), Err("answered for another video, w".into()));
    }

    /// The one check that YouTube still answers as Drift expects, over the real network (two to
    /// four requests from the user's address), so it is left out of `cargo test`:
    ///
    /// ```text
    /// cargo test -p drift-radio direct::tests::youtube_gives_a_link -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "asks YouTube itself"]
    fn youtube_gives_a_link() {
        crate::log::off();
        let found = link("dQw4w9WgXcQ").expect("a link");
        println!("{}: refused {}", found.format, found.refused);
        assert!(found.format.starts_with("opus") || found.format.starts_with("mp4a"), "{}", found.format);
        assert!(!found.refused);
    }
}
