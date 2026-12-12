//! The C++ app's Backend tests (`tests/drift_tests.cpp`), on a fake [`Io`]
//! that records what the engine asks of the world and answers nothing:
//! each test feeds the answers itself, as the network or yt-dlp would.

use super::*;
use crate::settings::Settings;

#[derive(Default)]
struct FakeIo {
    posts: Vec<(u64, Request)>,
    fetches: Vec<(u64, String)>,
    killed_fetches: usize,
    resolves: Vec<String>,
    resolve_tokens: Vec<u64>,
    /// The quick runs for several tracks' links.
    link_runs: Vec<(u64, Vec<String>)>,
    killed_resolves: usize,
    covers: Vec<String>,
    loads: Vec<String>,
    commands: Vec<Value>,
    refills: Vec<Duration>,
    /// The browser yt-dlp signs in through.
    cookies: String,
    /// The browsers the fake finds.
    browsers: Vec<String>,
    /// Drift has a yt-dlp of its own, which it may update.
    own_ytdlp: bool,
    /// `yt-dlp -U` runs started.
    ytdlp_updates: usize,
}

impl Io for FakeIo {
    fn post(&mut self, token: u64, request: Request) {
        self.posts.push((token, request));
    }
    fn fetch_playlist(&mut self, token: u64, url: &str) {
        self.fetches.push((token, url.to_owned()));
    }
    fn kill_fetch(&mut self) {
        self.killed_fetches += 1;
    }
    fn resolve(&mut self, token: u64, id: &str) {
        self.resolves.push(id.to_owned());
        self.resolve_tokens.push(token);
    }
    fn find_links(&mut self, token: u64, ids: &[String]) {
        self.link_runs.push((token, ids.to_vec()));
    }
    fn kill_resolve(&mut self) {
        self.killed_resolves += 1;
    }
    fn set_cookies(&mut self, browser: &str) {
        self.cookies = browser.to_owned();
    }
    fn browsers(&self) -> Vec<String> {
        self.browsers.clone()
    }
    fn ytdlp_update(&self) -> String {
        "sudo pacman -Syu yt-dlp".into()
    }
    fn update_ytdlp(&mut self) -> bool {
        self.ytdlp_updates += usize::from(self.own_ytdlp);
        self.own_ytdlp
    }
    fn mpv_command(&mut self, args: Value) {
        self.commands.push(args);
    }
    fn mpv_load(&mut self, url: &str) {
        self.loads.push(url.to_owned());
    }
    fn refill_after(&mut self, delay: Duration) {
        self.refills.push(delay);
    }
    fn fetch_cover(&mut self, id: &str) {
        self.covers.push(id.to_owned());
    }
}

fn settings() -> settings::Shared {
    settings::Shared::new(Settings::in_memory())
}

fn fresh(settings: &settings::Shared) -> Backend<FakeIo> {
    Backend::new(FakeIo::default(), I18n::new("en"), settings.clone())
}

fn track(id: &str, title: &str, artist: &str) -> Track {
    Track::new(id, title, artist)
}

fn mix(count: usize) -> Vec<Track> {
    (0..count).map(|i| track(&format!("m{i}"), &format!("Mix {i}"), "C")).collect()
}

fn ids(tracks: &[Track]) -> Vec<&str> {
    tracks.iter().map(|t| t.id.as_str()).collect()
}

impl Backend<FakeIo> {
    /// The network fails the last request.
    fn fail_last(&mut self) {
        let token = self.io.posts.last().expect("a request").0;
        self.handle(Message::Reply(token, Err("Connection refused".into())));
    }

    /// The last links run finds this link.
    fn found(&mut self, id: &str, refused: bool) {
        let token = self.io.link_runs.last().expect("a links run").0;
        let link = Link { id: id.into(), format: "opus 144".into(), url: format!("https://stream/{id}"), refused };
        self.handle(Message::Link(token, link));
    }

    /// The last links run ends.
    fn links_run_ends(&mut self) {
        let token = self.io.link_runs.last().expect("a links run").0;
        self.handle(Message::LinksEnded(token, Outcome::Finished { success: true, stdout: vec![], stderr: vec![] }));
    }

    /// The tracks each links run was started for.
    fn link_runs(&self) -> Vec<Vec<&str>> {
        self.io.link_runs.iter().map(|(_, ids)| ids.iter().map(String::as_str).collect()).collect()
    }

    /// If a links run is on, it ends with nothing, which leaves its first track to a resolve.
    fn no_quick_links(&mut self) {
        let last = self.io.link_runs.last().map(|(token, _)| *token);
        if self.resolving.as_ref().is_some_and(|run| Some(run.token) == last) {
            self.links_run_ends();
        }
    }

    /// The last yt-dlp started ends, with this link or failing.
    fn resolved(&mut self, url: Option<&str>) {
        self.no_quick_links();
        self.resolved_run(self.io.resolves.len() - 1, url);
    }

    /// The yt-dlp started `index`th ends.
    fn resolved_run(&mut self, index: usize, url: Option<&str>) {
        let (token, id) = (self.io.resolve_tokens[index], self.io.resolves[index].clone());
        let stdout = url.map(|u| format!("{u}\n").into_bytes()).unwrap_or_default();
        let outcome = Outcome::Finished { success: url.is_some(), stdout, stderr: Vec::new() };
        self.handle(Message::Resolved(token, id, outcome, false));
    }

    /// The last yt-dlp started ends with a link YouTube refuses.
    fn resolved_refused(&mut self) {
        self.no_quick_links();
        let index = self.io.resolves.len() - 1;
        let (token, id) = (self.io.resolve_tokens[index], self.io.resolves[index].clone());
        let outcome = Outcome::Finished { success: true, stdout: b"https://stream/refused\n".to_vec(), stderr: vec![] };
        self.handle(Message::Resolved(token, id, outcome, true));
    }

    /// The last yt-dlp started ends with this output.
    fn resolved_output(&mut self, success: bool, stdout: Vec<u8>, stderr: Vec<u8>) {
        self.no_quick_links();
        let index = self.io.resolves.len() - 1;
        let (token, id) = (self.io.resolve_tokens[index], self.io.resolves[index].clone());
        self.handle(Message::Resolved(token, id, Outcome::Finished { success, stdout, stderr }, false));
    }

    fn view(&self) -> Snapshot {
        self.snapshot(&Snapshot::default(), u32::MAX)
    }
}

#[test]
fn radio_skips_seed_and_repeats_and_caps() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed Song", "A");
    let mut songs = vec![seed.clone(), track("d1", "Dup", "B"), track("d2", "B - Dup (Lyrics)", "B")];
    songs.extend(mix(10));
    backend.add_radio(&seed, &songs);
    let queue = backend.queue();
    assert_eq!(queue.len(), 5);
    assert_eq!(queue[0].id, "d1");
    assert_eq!(queue[1].id, "m0");
    backend.add_radio(&seed, &songs);
    assert_eq!(backend.queue().len(), 10);
    assert_eq!(backend.queue()[5].id, "m4");
}

#[test]
fn plays_queued_track_and_rebuilds_up_next_from_it() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &[track("a", "A", "X"), track("b", "B", "X"), track("c", "C", "X")]);
    backend.command(Command::PlayQueued(1));
    assert_eq!(backend.current().id, "b");
    assert!(backend.queue().is_empty());
    assert_eq!(backend.io().posts.len(), 1);
    assert_eq!(backend.io().posts[0].1.body["videoId"], "b");
    // Dropped tracks may come back from another mix; the one playing doesn't.
    backend.add_radio(&seed, &[track("a", "A", "X"), track("b", "B", "X")]);
    assert_eq!(ids(&backend.queue()), ["a"]);
    backend.command(Command::PlayQueued(99));
    assert_eq!(backend.current().id, "b");
}

#[test]
fn previous_goes_back_and_next_returns() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &[track("a", "A", "X"), track("b", "B", "X"), track("c", "C", "X")]);
    backend.command(Command::Previous); // nothing has played yet
    assert!(backend.current().id.is_empty());
    backend.command(Command::TogglePause);
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "b");
    backend.command(Command::Previous);
    assert_eq!(backend.current().id, "a");
    assert!(!backend.view().has_previous);
    backend.command(Command::Next); // the track it left, then on as before
    assert_eq!(backend.current().id, "b");
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "c");
}

#[test]
fn disliked_track_stays_out_for_good() {
    let settings = settings();
    let seed = track("s", "Seed", "A");
    {
        let mut backend = fresh(&settings);
        backend.set_seeds(vec![seed.clone()]);
        backend.add_radio(&seed, &[track("a", "A", "X"), track("b", "B", "X")]);
        backend.command(Command::TogglePause);
        backend.command(Command::Dislike);
        assert_eq!(backend.current().id, "b");
        assert!(!backend.view().has_previous); // P doesn't lead back to it either
    }
    let mut later = fresh(&settings);
    later.add_radio(&seed, &[track("a", "A", "X"), track("c", "C", "X")]);
    assert_eq!(ids(&later.queue()), ["c"]);
    // Picking it by hand is the way back.
    later.command(Command::PlayId("a".into()));
    assert_eq!(later.current().id, "a");
    let mut forgiven = fresh(&settings);
    forgiven.add_radio(&seed, &[track("a", "A", "X")]);
    assert_eq!(forgiven.queue().len(), 1);
}

#[test]
fn likes_come_and_go_with_the_track() {
    let mut backend = fresh(&settings());
    backend.command(Command::ToggleLike); // nothing plays yet
    assert!(backend.view().likes.is_empty());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &[track("a", "A", "X"), track("b", "B", "X"), track("c", "C", "X")]);
    backend.command(Command::TogglePause);
    backend.handle(Message::Mpv(mpv::Event::Duration(200.0)));
    backend.take_changes();
    backend.command(Command::ToggleLike);
    assert_eq!(backend.take_changes(), changed::LIKES);
    assert!(backend.view().liked);
    assert_eq!(backend.view().likes[0].duration, 200.0);
    backend.command(Command::Next);
    assert!(!backend.view().liked);
    backend.command(Command::ToggleLike);
    assert_eq!(ids(&backend.view().likes), ["b", "a"]); // the newest first
    backend.command(Command::Unlike("a".into()));
    backend.command(Command::Unlike("a".into()));
    assert_eq!(ids(&backend.view().likes), ["b"]);
    backend.command(Command::ToggleLike);
    assert!(backend.view().likes.is_empty());
    // Never playing a track again takes its like back.
    backend.command(Command::ToggleLike);
    backend.command(Command::Dislike);
    assert_eq!(backend.current().id, "c");
    assert!(backend.view().likes.is_empty());
}

#[test]
fn a_track_liked_by_its_link_alone_gets_its_name() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.command(Command::ToggleLike);
    assert!(backend.view().likes[0].title.is_empty());
    backend.add_radio(&track("a", "", ""), &[track("a", "A", "X"), track("b", "B", "X")]);
    assert_eq!(*backend.view().likes, [track("a", "A", "X")]);
}

fn likes(songs: &[&str]) -> Likes {
    let mut likes = Likes::in_memory();
    for id in songs {
        likes.add(track(id, &format!("Song {id}"), "X"));
    }
    likes
}

#[test]
fn liked_songs_lead_their_own_radio() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayLikes); // none yet, so what plays goes on
    assert!(!backend.view().likes_radio);
    backend.set_likes(likes(&["a", "b", "c"]));
    backend.command(Command::PlayLikes);
    let view = backend.view();
    assert!(view.likes_radio && view.liked && view.current.from_playlist);
    let first = view.current.id.clone();
    let post = backend.io().posts.last().cloned().expect("its mix");
    assert_eq!(post.1.body["videoId"], first);
    backend.add_radio(&view.current, &mix(10));
    assert_eq!(backend.queue().len(), 5);

    // One liked meanwhile joins the songs that lead, one unliked leaves them.
    backend.command(Command::Next);
    backend.command(Command::ToggleLike);
    let gone = if first == "a" { "b" } else { "a" };
    backend.command(Command::Unlike(gone.into()));
    let mut seeds = ids(backend.radio().seeds()).into_iter().map(str::to_owned).collect::<Vec<_>>();
    seeds.sort();
    let mut expected = vec!["a", "b", "c", "m0"];
    expected.retain(|id| *id != gone);
    assert_eq!(seeds, expected);

    // With no likes left the radio still goes on.
    for id in expected {
        backend.command(Command::Unlike(id.to_owned()));
    }
    assert!(backend.view().likes.is_empty());
    assert!(backend.radio().has_seeds());
    // "m0", the one playing, was the last: liked again, it isn't there twice.
    backend.command(Command::ToggleLike);
    assert_eq!(ids(backend.radio().seeds()), ["m0"]);
    // Another liked instead takes over from it.
    backend.command(Command::ToggleLike);
    backend.command(Command::Next);
    backend.command(Command::ToggleLike);
    assert_eq!(ids(backend.radio().seeds()), ["m1"]);

    // Picking a liked song is a radio of its own.
    backend.set_likes(likes(&["a", "b"]));
    backend.command(Command::PlayLiked("a".into()));
    assert_eq!(backend.current().id, "a");
    assert!(backend.view().chain && !backend.view().likes_radio);
}

#[test]
fn resumes_the_liked_songs_radio() {
    let settings = settings();
    // A playlist started before it is not what the next launch goes on with.
    settings.lock().set("playlistUrl", "https://music.youtube.com/playlist?list=PLx");
    {
        let mut backend = fresh(&settings);
        backend.set_likes(likes(&["a", "b"]));
        backend.command(Command::PlayLikes);
        let seed = backend.current().clone();
        backend.add_radio(&seed, &mix(3));
        backend.command(Command::Next);
        assert_eq!(backend.current().id, "m0");
    }
    let mut backend = fresh(&settings);
    backend.set_likes(likes(&["a", "b"]));
    backend.command(Command::Resume);
    assert_eq!(backend.current().id, "m0");
    assert!(backend.view().likes_radio);
    assert!(backend.io().fetches.is_empty());
    // A liked song follows it, with its mix on the way.
    assert!(["a", "b"].contains(&backend.queue()[0].id.as_str()));
    assert_eq!(backend.queue().len(), 1);

    // The likes gone, the track alone makes a radio.
    let mut without = fresh(&settings);
    without.command(Command::Resume);
    assert_eq!(without.current().id, "m0");
    assert!(without.view().chain && without.io().fetches.is_empty());
}

#[test]
fn resumes_the_last_track_where_it_stopped() {
    let settings = settings();
    let seed = track("s", "Seed", "A");
    // A song's radio: the same song, at the second it had reached.
    {
        let mut backend = fresh(&settings);
        backend.set_seeds(vec![seed.clone()]);
        backend.add_radio(&seed, &[track("a", "Song, A", "X")]);
        backend.command(Command::TogglePause);
        backend.resolved(None);
        backend.command(Command::SeekTo(42));
        backend.handle(Message::Mpv(mpv::Event::Position(42.0)));
        backend.shutdown();
    }
    {
        let mut backend = fresh(&settings);
        backend.command(Command::Resume);
        assert_eq!(backend.current().title, "Song, A");
        backend.resolved(None);
        backend.handle(Message::Mpv(mpv::Event::Position(0.0)));
        assert_eq!(backend.io().commands.last(), Some(&json!(["seek", 42, "absolute"])));
    }

    // A playlist's radio: the track plays while the playlist loads, and the playlist follows it.
    settings.lock().set("playlistUrl", "https://music.youtube.com/playlist?list=PLx");
    settings.lock().set("last/chain", false);
    let mut backend = fresh(&settings);
    backend.command(Command::Resume);
    assert_eq!(backend.current().id, "a");
    let token = backend.io().fetches[0].0;
    let stdout = br#"{"entries": [{"id": "p1", "title": "Playlist Song", "channel": "A"}]}"#.to_vec();
    backend.handle(Message::Fetched(token, Outcome::Finished { success: true, stdout, stderr: Vec::new() }));
    assert_eq!(ids(&backend.queue()), ["p1"]);
    assert_eq!(backend.current().id, "a");
}

#[test]
fn missing_yt_dlp_is_reported() {
    let mut backend = fresh(&settings());
    backend.command(Command::Submit("https://music.youtube.com/playlist?list=PLx".into()));
    assert_eq!(backend.status(), "Loading playlist…");
    let token = backend.io().fetches[0].0;
    backend.handle(Message::Fetched(token, Outcome::FailedToStart));
    assert!(backend.error().contains("yt-dlp"));
    assert!(backend.status().is_empty());
}

#[test]
fn a_failed_playlist_goes_into_the_log() {
    let mut backend = fresh(&settings());
    backend.command(Command::Submit("https://music.youtube.com/playlist?list=PLlogged".into()));
    let token = backend.io().fetches[0].0;
    let stderr = b"WARNING: something\nERROR: [youtube:tab] PLlogged: This playlist does not exist\n".to_vec();
    backend.handle(Message::Fetched(token, Outcome::Finished { success: false, stdout: Vec::new(), stderr }));
    let log = crate::log::captured();
    assert!(log.iter().any(|line| line.starts_with("[yt-dlp]") && line.contains("PLlogged: This playlist")));
    assert!(log.iter().any(|line| line.starts_with("[error]") && line.contains("PLlogged: This playlist")));
}

#[test]
fn failed_stream_is_resolved_once() {
    let mut backend = fresh(&settings());
    backend.add_radio(&track("s", "Seed", "A"), &[track("blocked", "Blocked Song", "B")]);
    assert_eq!(backend.link_runs(), [["blocked"]]);
    backend.resolved(None);
    // Once the quick way, once the slower one, and never again.
    assert_eq!(backend.link_runs().len(), 1);
    assert_eq!(backend.io().resolves, ["blocked"]);
}

#[test]
fn stops_after_tracks_fail_in_a_row() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    for _ in 0..3 {
        // yt-dlp fails, so mpv gets the watch page, and fails on it too.
        backend.resolved(None);
        backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    }
    assert!(backend.error().contains("in a row"));
    assert_eq!(backend.io().loads.len(), 3);
    assert!(backend.current().id.is_empty());
}

#[test]
fn next_stream_waits_for_current_to_play() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &[track("first", "First", "C"), track("second", "Second", "C")]);
    backend.command(Command::TogglePause);
    assert_eq!(backend.current().id, "first");
    backend.resolved(None);
    // mpv's own yt-dlp is still finding "first".
    assert_eq!(backend.io().resolves, ["first"]);
    backend.handle(Message::Mpv(mpv::Event::Position(1.5)));
    assert_eq!(backend.io().resolves, ["first", "second"]);
}

#[test]
fn skipping_loads_only_resolved_streams() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    let five: Vec<Track> = (1..=5).map(|i| track(&format!("t{i}"), &format!("Track {i}"), "C")).collect();
    backend.add_radio(&seed, &five);
    // Skipped before their streams are found: mpv never gets a watch page to run its own yt-dlp on.
    backend.command(Command::TogglePause);
    backend.command(Command::Next);
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "t3");
    assert_eq!(backend.io().killed_resolves, 2);
    // Each skip starts a yt-dlp with the track first at once, without waiting for the killed one to go.
    let runs = [vec!["t1", "t2", "t3"], vec!["t2", "t3", "t4", "t5"], vec!["t3", "t4", "t5", "s"]];
    assert_eq!(backend.link_runs()[..3], runs);
    backend.found("t3", false);
    assert_eq!(backend.io().loads, ["https://stream/t3"]);
    // The same one finds the next tracks while it plays, so skipping to them needs no yt-dlp.
    backend.found("t4", false);
    backend.found("t5", false);
    backend.command(Command::Next);
    backend.command(Command::Next);
    assert_eq!(backend.io().loads, ["https://stream/t3", "https://stream/t4", "https://stream/t5"]);
    assert_eq!(backend.io().killed_resolves, 2);
    assert!(backend.io().resolves.is_empty());
}

#[test]
fn a_skip_waits_for_the_run_about_to_find_its_link() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    backend.found("m0", false);
    // m1 is the one yt-dlp is at: a new run would only start over.
    backend.command(Command::Next);
    assert!(backend.io().loads.len() == 1 && backend.io().killed_resolves == 0);
    backend.found("m1", false);
    assert_eq!(backend.io().loads, ["https://stream/m0", "https://stream/m1"]);
    assert_eq!(backend.link_runs().len(), 1);
    // Once it ends, the track that has come up since gets its link.
    backend.found("m2", false);
    backend.found("m3", false);
    backend.links_run_ends();
    assert_eq!(backend.link_runs()[1], ["m4"]);
}

#[test]
fn a_run_is_worth_waiting_for_once_it_has_run_longer_than_the_tracks_ahead_take() {
    let started = Instant::now();
    let run = Run { token: 1, ids: ["a", "b", "c"].map(String::from).to_vec(), started };
    let after = |seconds| started + Duration::from_secs(seconds);
    assert!(run.worth_waiting("a", started));
    assert!(!run.worth_waiting("c", after(1)));
    assert!(run.worth_waiting("b", after(1)) && run.worth_waiting("c", after(2)));
    assert!(!run.worth_waiting("d", after(60)));
}

#[test]
fn a_track_the_quick_run_passes_by_is_resolved_at_once() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    // The next one's link came, so there is none for the track waiting; the rest can wait.
    backend.found("m1", false);
    assert_eq!(backend.io().killed_resolves, 1);
    assert_eq!(backend.io().resolves, ["m0"]);
    assert!(backend.error().is_empty());
    backend.resolved(Some("https://stream/m0"));
    assert_eq!(backend.io().loads, ["https://stream/m0"]);
    assert_eq!(backend.link_runs()[1], ["m2", "m3"]);
}

#[test]
fn a_track_passed_by_is_resolved_at_once_though_the_next_link_is_refused() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    backend.found("m1", true);
    assert_eq!(backend.io().killed_resolves, 1);
    assert_eq!(backend.io().resolves, ["m0"]);
    // m1 gets another link after it.
    backend.resolved(Some("https://stream/m0"));
    assert_eq!(backend.link_runs()[1], ["m1", "m2", "m3"]);
}

#[test]
fn a_quick_link_refused_for_the_track_waiting_is_looked_for_again_at_once() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    backend.found("m0", true);
    assert_eq!(backend.io().killed_resolves, 1);
    assert_eq!(backend.link_runs()[1], ["m0", "m1", "m2", "m3"]);
    backend.found("m0", false);
    assert_eq!(backend.io().loads, ["https://stream/m0"]);
    // Refused ahead of its turn, another is looked for once the run has ended.
    backend.found("m1", true);
    backend.found("m2", false);
    backend.found("m3", false);
    assert_eq!(backend.link_runs().len(), 2);
    backend.links_run_ends();
    assert_eq!(backend.link_runs()[2], ["m1"]);
    assert!(backend.io().resolves.is_empty());
}

#[test]
fn quick_links_refused_every_time_leave_the_track_to_its_page() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    for _ in 0..=MORE_LINKS {
        assert!(backend.io().loads.is_empty());
        backend.found("m0", true);
    }
    assert_eq!(backend.io().loads, ["https://www.youtube.com/watch?v=m0"]);
}

#[test]
fn signed_in_each_track_gets_a_resolve_with_every_format() {
    let settings = settings();
    settings.lock().set("cookies", "firefox");
    let mut backend = fresh(&settings);
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    backend.resolved(Some("https://stream/m0"));
    assert_eq!(backend.io().resolves, ["m0", "m1"]);
    assert!(backend.link_runs().is_empty());
}

#[test]
fn signing_in_ends_the_run_for_the_next_tracks() {
    let mut backend = fresh(&settings());
    backend.io().browsers = vec!["firefox".into()];
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    backend.found("m0", false);
    backend.command(Command::NextBrowser);
    assert_eq!(backend.io().killed_resolves, 1);
    assert_eq!(backend.io().resolves, ["m1"]);
}

#[test]
fn mix_lookup_waits_after_failure() {
    let mut backend = fresh(&settings());
    backend.command(Command::Submit("https://music.youtube.com/playlist?list=PLx".into()));
    let token = backend.io().fetches[0].0;
    let stdout = br#"{"entries": [{"id": "a1", "title": "Song One", "channel": "A"}]}"#.to_vec();
    backend.handle(Message::Fetched(token, Outcome::Finished { success: true, stdout, stderr: Vec::new() }));
    assert_eq!(backend.io().posts.len(), 1);
    // Offline, an instant retry would fail at once and give up within a second.
    backend.fail_last();
    assert_eq!(backend.io().posts.len(), 1);
    assert_eq!(backend.io().refills, [Duration::from_secs(5)]);
    assert!(!backend.error().contains("YouTube Music"));
    for _ in 0..2 {
        backend.handle(Message::Refill);
        backend.fail_last();
    }
    assert!(backend.error().contains("Couldn't reach YouTube Music"));
    assert_eq!(backend.io().refills.last(), Some(&Duration::from_secs(15)));
}

#[test]
fn small_playlist_radio_starts_over_when_mixes_run_dry() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.add_radio(&seed, &mix(5));
    assert_eq!(backend.queue().len(), 5);
    backend.add_radio(&seed, &mix(5));
    assert_eq!(backend.queue().len(), 10);
}

#[test]
fn genre_radio_returns_to_its_songs_sooner() {
    let mut backend = fresh(&settings());
    backend.start_genre(Genre { title: "Chill".into(), params: "chill".into(), ..Genre::default() });
    assert_eq!(backend.genre(), "Chill");
    assert_eq!(backend.status(), "Loading Chill…");
    backend.fail_last();
    assert!(backend.error().contains("Chill"));
    assert!(backend.status().is_empty());
    assert_eq!(backend.io().posts.len(), 1);
    // Play tries the genre again rather than an old playlist.
    backend.command(Command::TogglePause);
    assert_eq!(backend.io().posts.len(), 2);
    assert_eq!(backend.genre(), "Chill");

    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    assert_eq!(backend.queue().len(), 2);

    // A playlist or a song leaves the genre behind.
    backend.command(Command::PlayId("abcdefghijk".into()));
    assert!(backend.genre().is_empty());
}

#[test]
fn more_genres_follow_the_catalog() {
    let mut backend = fresh(&settings());
    // Drift's own show without the catalog, numbered from where it would end.
    let sections = backend.view().genres;
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].title, "More genres");
    assert_eq!(sections[0].genres[0], ("Phonk".to_owned(), 0));

    backend.command(Command::PlayGenre(0));
    assert_eq!(backend.genre(), "Phonk");
    assert_eq!(backend.status(), "Loading Phonk…");
    assert_eq!(backend.io().posts[0].1.body["query"], "phonk");
    backend.fail_last();
    assert!(backend.error().contains("Phonk"));
    assert_eq!(backend.io().posts.len(), 1);

    // Any word is a genre too.
    backend.command(Command::PlayQuery("  city pop ".into()));
    assert_eq!(backend.genre(), "City pop");
    assert_eq!(backend.io().posts.len(), 2);

    // And one playlist from a search: its songs are read straight away.
    backend.start_genre(Genre { title: "Phonk Hits".into(), playlist: "PLphonk".into(), ..Genre::default() });
    assert_eq!(backend.genre(), "Phonk Hits");
    assert_eq!(backend.io().posts[2].1.body["playlistId"], "PLphonk");
    backend.fail_last();
    assert!(backend.error().contains("Phonk Hits"));
    assert_eq!(backend.io().posts.len(), 3);

    backend.command(Command::LoadGenres);
    assert!(backend.view().loading_genres);
    // Neither region's catalog loads: said once, and Drift's own stay.
    backend.fail_last();
    assert_eq!(backend.io().posts[4].1.region, "US");
    backend.fail_last();
    assert!(!backend.view().loading_genres);
    assert_eq!(backend.io().posts.len(), 5);
    assert!(backend.error().contains("moods and genres"));
    assert_eq!(backend.view().genres.len(), 1);
}

#[test]
fn resumes_a_genre_stream() {
    let settings = settings();
    {
        let mut s = settings.lock();
        s.set("playlistUrl", "https://music.youtube.com/playlist?list=PLx");
        s.set("last/track", vec!["a", "Song A", "X"]);
        s.set("last/chain", false);
        s.set("last/genre", vec!["Chill", "chill"]);
    }
    let mut backend = fresh(&settings);
    backend.command(Command::Resume);
    // The track plays at once, the genre loads behind it.
    assert_eq!(backend.current().id, "a");
    assert_eq!(backend.genre(), "Chill");
    assert_eq!(settings.lock().strings("last/genre"), ["Chill", "chill", "", "", ""]);
    assert_eq!(backend.io().posts.len(), 1);

    // A song's radio forgets it.
    backend.command(Command::PlayId("abcdefghijk".into()));
    assert_eq!(backend.current().id, "abcdefghijk");
    assert!(!settings.lock().contains("last/genre"));

    // A searched genre comes back by its search.
    settings.lock().set("last/chain", false);
    settings.lock().set("last/genre", vec!["Phonk", "", "phonk", "", ""]);
    let mut later = fresh(&settings);
    later.command(Command::Resume);
    assert_eq!(later.genre(), "Phonk");
    assert_eq!(settings.lock().strings("last/genre"), ["Phonk", "", "phonk", "", ""]);
}

#[test]
fn search_lists_songs_and_playlists() {
    let mut backend = fresh(&settings());
    backend.command(Command::Submit(" waka waka ".into()));
    assert_eq!(backend.status(), "Searching…");
    assert_eq!(backend.io().posts.len(), 2);
    assert_eq!(backend.io().posts[0].1.body["query"], "waka waka");
    let (songs, playlists) = (backend.io().posts[0].0, backend.io().posts[1].0);
    backend.handle(Message::Reply(songs, Ok(b"{}".to_vec())));
    assert!(backend.status().is_empty());
    backend.handle(Message::Reply(playlists, Ok(b"{}".to_vec())));
    assert_eq!(backend.status(), "Nothing found.");
}

#[test]
fn volume_and_leveling_are_saved() {
    let settings = settings();
    let mut backend = fresh(&settings);
    assert_eq!(backend.view().volume, 80);
    backend.command(Command::ChangeVolume(30));
    assert_eq!(backend.view().volume, 100);
    backend.command(Command::SetNormalize(false));
    assert_eq!(backend.io().commands.last(), Some(&json!(["set_property", "af", ""])));
    let later = backend_view(&settings);
    assert_eq!((later.volume, later.normalize), (100, false));
}

#[test]
fn repeat_loops_the_file_in_mpv_and_is_saved() {
    let settings = settings();
    let mut backend = fresh(&settings);
    assert!(!backend.view().repeat);
    assert!(backend.io().commands.contains(&json!(["set_property", "loop-file", "no"])));
    backend.command(Command::SetRepeat(true));
    assert_eq!(backend.io().commands.last(), Some(&json!(["set_property", "loop-file", "inf"])));
    assert!(backend.take_changes() & changed::REPEAT != 0);
    let mut later = fresh(&settings);
    assert!(later.view().repeat);
    assert!(later.io().commands.contains(&json!(["set_property", "loop-file", "inf"])));
    later.command(Command::SetRepeat(false));
    assert!(!backend_view(&settings).repeat);
}

fn backend_view(settings: &settings::Shared) -> Snapshot {
    fresh(settings).view()
}

#[test]
fn snapshots_share_lists_that_did_not_change() {
    let mut backend = fresh(&settings());
    let first = backend.snapshot(&Snapshot::default(), u32::MAX);
    backend.take_changes();
    backend.command(Command::SetVolume(10));
    let changes = backend.take_changes();
    assert_eq!(changes, changed::VOLUME);
    let second = backend.snapshot(&first, changes);
    assert!(Arc::ptr_eq(&first.genres, &second.genres));
    assert!(Arc::ptr_eq(&first.upcoming, &second.upcoming));
}

#[test]
fn a_killed_resolve_that_found_its_link_still_serves_previous() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "m1");
    assert_eq!(backend.link_runs().len(), 2);
    // m0's yt-dlp had its link before the kill reached it.
    let token = backend.io().link_runs[0].0;
    let url = "https://stream/m0".to_owned();
    backend.handle(Message::Link(token, Link { id: "m0".into(), format: "opus 144".into(), url, refused: false }));
    assert!(backend.io().loads.is_empty());
    backend.command(Command::Previous);
    assert_eq!(backend.current().id, "m0");
    assert_eq!(backend.io().loads, ["https://stream/m0"]);
    assert_eq!(backend.link_runs().iter().filter(|run| run.contains(&"m0")).count(), 1);
}

#[test]
fn covers_of_the_next_tracks_are_ready_before_a_skip() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    assert_eq!(backend.io().covers, ["m0", "m1", "m2"]);
    backend.command(Command::TogglePause);
    assert_eq!(backend.io().covers, ["m0", "m1", "m2", "m3"]);
    let cover = |side| Some(Arc::new(Cover { side, rgba: vec![0; (side * side * 4) as usize] }));
    backend.handle(Message::Cover("m0".into(), cover(1)));
    backend.handle(Message::Cover("m1".into(), cover(2)));
    backend.take_changes();
    backend.command(Command::Next);
    assert!(backend.take_changes() & changed::COVER != 0);
    assert_eq!(backend.view().cover.map(|(id, c)| (id, c.side)), Some(("m1".to_owned(), 2)));
    // Neither is fetched again, m0 is kept for P, and the new next track's cover is asked for.
    assert_eq!(backend.io().covers, ["m0", "m1", "m2", "m3", "m4"]);
    backend.command(Command::Previous);
    assert_eq!(backend.view().cover.map(|(id, _)| id), Some("m0".to_owned()));
    assert_eq!(backend.io().covers.len(), 5);
}

#[test]
fn browsers_take_turns_and_are_saved() {
    let settings = settings();
    let mut backend = fresh(&settings);
    assert!(backend.io().commands.contains(&json!(["set_property", "ytdl-raw-options", ""])));
    backend.command(Command::NextBrowser);
    assert!(backend.error().is_empty() && backend.view().status.contains("No browser"));
    backend.io().browsers = vec!["firefox".into(), "chromium".into()];
    backend.command(Command::NextBrowser);
    assert!(backend.error().is_empty());
    assert_eq!(backend.io().cookies, "firefox");
    assert_eq!(
        backend.io().commands.last(),
        Some(&json!(["set_property", "ytdl-raw-options", "cookies-from-browser=firefox"]))
    );
    assert_eq!(backend.view().cookies, "Firefox");
    backend.command(Command::NextBrowser);
    assert_eq!(backend.io().cookies, "chromium");
    backend.command(Command::NextBrowser);
    assert_eq!(backend.io().cookies, "");
    assert!(backend.view().cookies.is_empty());
    backend.command(Command::NextBrowser);
    assert_eq!(settings.lock().string("cookies"), "firefox");
    // The next run signs in through it from the start.
    let again = fresh(&settings);
    assert_eq!(again.io.cookies, "firefox");
}

#[test]
fn unreadable_cookies_are_dropped_without_an_error() {
    let settings = settings();
    settings.lock().set("cookies", "chrome");
    let mut backend = fresh(&settings);
    assert_eq!(backend.io().cookies, "chrome");
    backend.add_radio(&track("s", "Seed", "A"), &[track("a", "A", "B")]);
    assert_eq!(backend.io().resolves, ["a"]);
    let stderr =
        b"ERROR: Failed to decrypt with DPAPI. See  https://github.com/yt-dlp/yt-dlp/issues/10927  for more info\n";
    backend.resolved_output(false, Vec::new(), stderr.to_vec());
    // Tried again at once, without the sign-in, which nobody asked about just now.
    assert_eq!(backend.link_runs(), [["a"]]);
    assert_eq!(backend.io().cookies, "");
    assert!(backend.error().is_empty() && backend.view().status.is_empty());
    assert!(backend.view().cookies.is_empty());
    // Chrome never gives them up on Windows, so the next launch doesn't try.
    assert!(!settings.lock().contains("cookies"));
}

#[test]
fn cookies_that_may_be_read_next_time_stay_chosen() {
    let settings = settings();
    settings.lock().set("cookies", "firefox");
    let mut backend = fresh(&settings);
    backend.add_radio(&track("s", "Seed", "A"), &[track("a", "A", "B")]);
    backend.resolved_output(false, Vec::new(), b"ERROR: could not find firefox cookies database\n".to_vec());
    assert_eq!(backend.link_runs(), [["a"]]);
    assert_eq!(backend.io().cookies, "");
    assert!(backend.error().is_empty());
    assert_eq!(settings.lock().string("cookies"), "firefox");
}

#[test]
fn a_sign_in_just_chosen_is_said_not_to_work() {
    let settings = settings();
    let mut backend = fresh(&settings);
    backend.io().browsers = vec!["chrome".into(), "edge".into()];
    backend.command(Command::NextBrowser);
    backend.add_radio(&track("s", "Seed", "A"), &[track("a", "A", "B")]);
    backend.resolved_output(false, Vec::new(), b"ERROR: Failed to decrypt with DPAPI.\n".to_vec());
    assert!(backend.error().is_empty());
    assert_eq!(backend.view().status, "The YouTube sign-in from Chrome didn't work, playing without it.");
    assert!(backend.view().cookies.is_empty());
    // S goes on to the next browser, not back to the one that failed.
    backend.command(Command::NextBrowser);
    assert_eq!(backend.io().cookies, "edge");
    assert_eq!(settings.lock().string("cookies"), "edge");
}

#[test]
fn site_errors_are_not_blamed_on_cookies() {
    let settings = settings();
    settings.lock().set("cookies", "firefox");
    let mut backend = fresh(&settings);
    backend.add_radio(&track("s", "Seed", "A"), &[track("a", "A", "B"), track("b", "B", "B")]);
    let stderr = b"ERROR: [youtube] a: Sign in to confirm you're not a bot. Use --cookies-from-browser or --cookies\n";
    backend.resolved_output(false, Vec::new(), stderr.to_vec());
    // Tried without the sign-in, which fails as well: the sign-in isn't the trouble, and stays.
    assert_eq!(backend.io().resolves, ["a", "a"]);
    assert_eq!(backend.io().cookies, "");
    backend.resolved_output(false, Vec::new(), stderr.to_vec());
    assert_eq!(backend.io().cookies, "firefox");
    assert!(backend.error().is_empty());
    assert_eq!(backend.io().resolves, ["a", "a", "b"]);
}

#[test]
fn a_sign_in_yt_dlp_fails_with_is_left_off_for_the_run() {
    let settings = settings();
    settings.lock().set("cookies", "firefox");
    let mut backend = fresh(&settings);
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &[track("a", "A", "B"), track("b", "B", "B")]);
    backend.command(Command::TogglePause);
    let stderr = b"ERROR: [youtube] a: The page needs to be reloaded.\n";
    backend.resolved_output(false, Vec::new(), stderr.to_vec());
    assert_eq!(backend.io().resolves, ["a", "a"]);
    assert_eq!(backend.io().cookies, "");
    // Without it the track plays, so the sign-in is what failed: off until the next launch.
    backend.resolved(Some("https://stream/a"));
    assert_eq!(backend.io().loads, ["https://stream/a"]);
    assert_eq!(backend.io().cookies, "");
    assert_eq!(backend.io().commands.last(), Some(&json!(["set_property", "ytdl-raw-options", ""])));
    assert!(backend.error().is_empty());
    assert_eq!(settings.lock().string("cookies"), "firefox");
    // The next track goes without it from the start, and a failure there is no reason to try twice.
    assert_eq!(backend.link_runs(), [["b", "s"]]);
    backend.resolved_output(false, Vec::new(), stderr.to_vec());
    assert_eq!(backend.io().resolves, ["a", "a", "b", "s"]);
}

#[test]
fn an_out_of_date_yt_dlp_is_said_to_be() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    let outdated = "yt-dlp seems out of date: YouTube won't play with it (The page needs to be reloaded.). \
                    Update it with “sudo pacman -Syu yt-dlp”, then press N.";
    for i in 0..MAX_FAILURES {
        let stderr = format!("ERROR: [youtube] m{i}: The page needs to be reloaded.\n");
        backend.resolved_output(false, Vec::new(), stderr.into_bytes());
        assert_eq!(backend.error(), outdated);
        // mpv's own yt-dlp fails on the page as well; the window goes on saying why, not which track.
        backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
        assert_eq!(backend.error(), outdated);
    }
    assert!(backend.current().id.is_empty());
    // Updated, N plays again, and a track that resolves ends it.
    backend.command(Command::Next);
    backend.resolved(Some("https://stream/m4"));
    backend.handle(Message::Mpv(mpv::Event::Position(1.0)));
    assert!(backend.error().is_empty());
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    assert!(backend.error().starts_with("Couldn't play"));
}

#[test]
fn an_out_of_date_yt_dlp_of_drift_s_own_updates_itself() {
    let mut backend = fresh(&settings());
    backend.io().own_ytdlp = true;
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(3));
    backend.command(Command::TogglePause);
    backend.resolved_output(false, Vec::new(), b"ERROR: [youtube] m0: The page needs to be reloaded.\n".to_vec());
    // The track waits for the update rather than going to mpv, and no other yt-dlp starts meanwhile.
    assert_eq!(backend.io().ytdlp_updates, 1);
    assert_eq!(backend.view().status, "Updating yt-dlp…");
    assert!(backend.io().loads.is_empty());
    assert_eq!(backend.io().resolves, ["m0"]);
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::Updated("2026.12.06".into())));
    assert_eq!(backend.view().status, "yt-dlp updated to 2026.12.06.");
    assert!(backend.error().is_empty());
    assert_eq!(backend.io().resolves, ["m0", "m0"]);
    backend.resolved(Some("https://stream/m0"));
    assert_eq!(backend.io().loads, ["https://stream/m0"]);
    // Playing, it has been looked at just now: not again today.
    backend.handle(Message::Mpv(mpv::Event::Position(1.0)));
    assert_eq!(backend.io().ytdlp_updates, 1);
}

#[test]
fn the_latest_yt_dlp_failing_is_said_to_be() {
    let mut backend = fresh(&settings());
    backend.io().own_ytdlp = true;
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(3));
    backend.command(Command::TogglePause);
    let stderr = b"ERROR: [youtube] m0: The page needs to be reloaded.\n";
    backend.resolved_output(false, Vec::new(), stderr.to_vec());
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::UpToDate));
    assert!(backend.view().status.is_empty());
    // Tried once more, and failing the same, no second update: the window says there is no newer one yet.
    assert_eq!(backend.io().resolves, ["m0", "m0"]);
    backend.resolved_output(false, Vec::new(), stderr.to_vec());
    assert_eq!(backend.io().ytdlp_updates, 1);
    assert_eq!(
        backend.error(),
        "YouTube won't play with yt-dlp, though it is the latest one (The page needs to be reloaded.). A fix usually \
         comes within days, and Drift updates yt-dlp then."
    );
    assert_eq!(backend.io().loads, ["https://www.youtube.com/watch?v=m0"]);
}

#[test]
fn drift_s_own_yt_dlp_is_updated_once_a_day_between_resolves() {
    let mut backend = fresh(&settings());
    backend.io().own_ytdlp = true;
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(6));
    backend.command(Command::TogglePause);
    backend.found("m0", false);
    // The yt-dlp finding the next tracks' links runs first; the update waits for it to end.
    backend.handle(Message::Mpv(mpv::Event::Position(1.0)));
    for i in 1..=PREFETCH {
        backend.found(&format!("m{i}"), false);
    }
    backend.handle(Message::Mpv(mpv::Event::Position(2.0)));
    assert_eq!(backend.io().ytdlp_updates, 0);
    backend.links_run_ends();
    backend.handle(Message::Mpv(mpv::Event::Position(3.0)));
    assert_eq!(backend.io().ytdlp_updates, 1);
    // No yt-dlp starts while it is replaced.
    backend.command(Command::Next);
    backend.command(Command::Next);
    assert_eq!(backend.link_runs().len(), 1);
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::UpToDate));
    assert_eq!(backend.link_runs().len(), 2);
    backend.handle(Message::Mpv(mpv::Event::Position(4.0)));
    assert_eq!(backend.io().ytdlp_updates, 1);
}

#[test]
fn a_video_s_own_trouble_is_no_reason_to_update() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(3));
    backend.command(Command::TogglePause);
    backend.resolved_output(false, Vec::new(), b"ERROR: [youtube] m0: Video unavailable\n".to_vec());
    assert!(backend.error().is_empty());
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    assert_eq!(backend.error(), "Couldn't play “Mix 0”, skipped it.");
}

#[test]
fn a_skip_during_the_try_without_the_sign_in_signs_in_again() {
    let settings = settings();
    settings.lock().set("cookies", "firefox");
    let mut backend = fresh(&settings);
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(3));
    backend.command(Command::TogglePause);
    backend.resolved_output(false, Vec::new(), b"ERROR: [youtube] m0: The page needs to be reloaded.\n".to_vec());
    assert_eq!(backend.io().resolves, ["m0", "m0"]);
    assert_eq!(backend.io().cookies, "");
    backend.command(Command::Next);
    assert_eq!(backend.io().resolves, ["m0", "m0", "m1"]);
    assert_eq!(backend.io().cookies, "firefox");
    // The killed run ends with nothing, which says nothing about the sign-in.
    backend.resolved_run(1, None);
    assert_eq!(backend.io().cookies, "firefox");
    assert!(backend.error().is_empty());
}

#[test]
fn a_refused_link_is_replaced_before_its_turn() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    backend.resolved(Some("https://stream/m0"));
    backend.resolved_refused();
    assert_eq!(backend.io().resolves, ["m0", "m1", "m1"]);
    backend.resolved(Some("https://stream/m1"));
    backend.handle(Message::Mpv(mpv::Event::Ended { error: false }));
    assert_eq!(backend.io().loads, ["https://stream/m0", "https://stream/m1"]);
    assert!(backend.error().is_empty());
}

#[test]
fn a_track_whose_links_are_all_refused_goes_to_its_page() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    for _ in 0..=MORE_LINKS {
        assert!(backend.io().loads.is_empty());
        backend.resolved_refused();
    }
    assert_eq!(backend.io().resolves, ["m0", "m0", "m0"]);
    assert_eq!(backend.io().loads, ["https://www.youtube.com/watch?v=m0"]);
}

#[test]
fn a_refused_link_of_a_skipped_track_is_not_kept() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    backend.command(Command::Next);
    // The killed run for m0 had its link already, a refused one.
    let token = backend.io().link_runs[0].0;
    let url = "https://stream/refused".to_owned();
    backend.handle(Message::Link(token, Link { id: "m0".into(), format: "opus 144".into(), url, refused: true }));
    assert_eq!(backend.link_runs().len(), 2);
    backend.command(Command::Previous);
    assert!(backend.io().loads.is_empty());
    assert_eq!(backend.link_runs()[2][0], "m0");
}

const AGE: &[u8] =
    b"ERROR: [youtube] x: Sign in to confirm your age. This video may be inappropriate for some users.\n";

#[test]
fn an_age_restricted_track_leaves_up_next_before_its_turn() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    backend.resolved(Some("https://stream/m0"));
    backend.resolved_output(false, Vec::new(), AGE.to_vec());
    assert!(!ids(&backend.queue()).contains(&"m1"));
    assert_eq!(backend.queue()[0].id, "m2");
    assert_eq!(backend.io().resolves, ["m0", "m1", "m2"]);
    assert_eq!(backend.current().id, "m0");
    assert!(backend.error().is_empty());
}

#[test]
fn an_age_restricted_track_playing_now_is_skipped_at_once() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &mix(5));
    backend.command(Command::TogglePause);
    backend.resolved_output(false, Vec::new(), AGE.to_vec());
    assert_eq!(backend.error(), "Couldn't play “Mix 0”, skipped it.");
    assert_eq!(backend.current().id, "m1");
    assert!(backend.io().loads.is_empty());
    // Nothing but those in a row still stops, with no yt-dlp left running for no track.
    for _ in 1..MAX_FAILURES {
        backend.resolved_output(false, Vec::new(), AGE.to_vec());
    }
    assert!(backend.error().contains("in a row"));
    assert!(backend.current().id.is_empty());
    assert_eq!(backend.io().resolves, ["m0", "m1", "m2"]);
}

#[test]
fn an_age_restricted_track_is_tried_both_ways_when_signed_in() {
    let settings = settings();
    settings.lock().set("cookies", "firefox");
    let mut backend = fresh(&settings);
    backend.add_radio(&track("s", "Seed", "A"), &[track("a", "A", "B"), track("b", "B", "B")]);
    backend.resolved_output(false, Vec::new(), AGE.to_vec());
    assert_eq!(backend.io().resolves, ["a", "a"]);
    backend.resolved_output(false, Vec::new(), AGE.to_vec());
    assert_eq!(ids(&backend.queue()), ["b"]);
    assert_eq!(backend.io().resolves, ["a", "a", "b"]);
    assert_eq!(backend.io().cookies, "firefox");
}

#[test]
fn shows_the_format_of_the_stream_playing() {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, &[track("a", "A", "C"), track("b", "B", "C")]);
    let stdout = b"opus 256\nhttps://stream/a\n".to_vec();
    backend.resolved_output(true, stdout, Vec::new());
    backend.command(Command::TogglePause);
    assert_eq!(backend.io().loads, ["https://stream/a"]);
    assert_eq!(backend.view().quality, "Opus 256 kbps");
    let stdout = b"mp4a.40.2 NA\nhttps://stream/b\n".to_vec();
    backend.resolved_output(true, stdout, Vec::new());
    backend.command(Command::Next);
    assert_eq!(backend.view().quality, "AAC");
    // mpv finding the stream itself, nothing is known of it.
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    assert!(backend.view().quality.is_empty());
}

#[test]
fn a_restarted_mpv_is_set_up_again() {
    let settings = settings();
    settings.lock().set("volume", 30);
    settings.lock().set("repeat", true);
    settings.lock().set("cookies", "firefox");
    let mut backend = fresh(&settings);
    let setup = [
        json!(["set_property", "volume", 30]),
        json!(["set_property", "af", NORMALIZE]),
        json!(["set_property", "loop-file", "inf"]),
        json!(["set_property", "ytdl-raw-options", "cookies-from-browser=firefox"]),
    ];
    assert_eq!(backend.io().commands, setup);
    assert_eq!(backend.io().cookies, "firefox");
    backend.io().commands.clear();
    // mpv crashes, and the next track starts another, which knows none of it.
    backend.handle(Message::Mpv(mpv::Event::Failed(Failure::Stopped)));
    assert_eq!(backend.io().commands, setup);
    // With no mpv to start, they would only pile up.
    backend.handle(Message::Mpv(mpv::Event::Failed(Failure::NotInstalled)));
    assert_eq!(backend.io().commands.len(), setup.len());
}

/// A playlist's radio resumed: its track resolves while yt-dlp lists the playlist. Drift updates its own yt-dlp.
fn resumed_playlist() -> Backend<FakeIo> {
    let settings = settings();
    settings.lock().set("playlistUrl", "https://music.youtube.com/playlist?list=PLx");
    settings.lock().set("last/track", vec!["a", "Song", "X"]);
    settings.lock().set("last/chain", false);
    let mut backend = fresh(&settings);
    backend.io().own_ytdlp = true;
    backend.command(Command::Resume);
    assert_eq!(backend.io().fetches.len(), 1);
    backend
}

fn playlist_of_one() -> Outcome {
    let stdout = br#"{"entries": [{"id": "p1", "title": "Playlist Song", "channel": "A"}]}"#.to_vec();
    Outcome::Finished { success: true, stdout, stderr: Vec::new() }
}

#[test]
fn the_daily_yt_dlp_update_waits_for_the_playlist() {
    let mut backend = resumed_playlist();
    backend.resolved(Some("https://stream/a"));
    backend.handle(Message::Mpv(mpv::Event::Position(1.0)));
    assert_eq!(backend.io().ytdlp_updates, 0);
    let token = backend.io().fetches[0].0;
    backend.handle(Message::Fetched(token, playlist_of_one()));
    backend.resolved(Some("https://stream/p1"));
    backend.handle(Message::Mpv(mpv::Event::Position(2.0)));
    assert_eq!(backend.io().ytdlp_updates, 1);
}

#[test]
fn a_playlist_waits_for_the_yt_dlp_update() {
    let mut backend = resumed_playlist();
    let token = backend.io().fetches[0].0;
    backend.handle(Message::Fetched(token, playlist_of_one()));
    backend.resolved(Some("https://stream/a"));
    backend.resolved(Some("https://stream/p1"));
    backend.handle(Message::Mpv(mpv::Event::Position(1.0)));
    assert_eq!(backend.io().ytdlp_updates, 1);
    backend.command(Command::Submit("https://music.youtube.com/playlist?list=PLy".into()));
    assert_eq!(backend.status(), "Loading playlist…");
    assert_eq!(backend.io().fetches.len(), 1);
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::UpToDate));
    assert_eq!(backend.status(), "Loading playlist…");
    assert_eq!(backend.io().fetches.len(), 2);
    let (token, url) = backend.io().fetches[1].clone();
    assert_eq!(url, "https://music.youtube.com/playlist?list=PLy");
    backend.handle(Message::Fetched(token, playlist_of_one()));
    assert_eq!(backend.current().id, "p1");
}

#[test]
fn an_out_of_date_yt_dlp_is_updated_before_the_playlist_goes_on() {
    let mut backend = resumed_playlist();
    backend.resolved_output(false, Vec::new(), b"ERROR: [youtube] a: The page needs to be reloaded.\n".to_vec());
    assert_eq!(backend.io().ytdlp_updates, 1);
    assert_eq!(backend.status(), "Updating yt-dlp…");
    assert_eq!(backend.io().killed_fetches, 1);
    // The killed run's answer is no playlist that failed to load.
    let killed = backend.io().fetches[0].0;
    let outcome = Outcome::Finished { success: false, stdout: Vec::new(), stderr: Vec::new() };
    backend.handle(Message::Fetched(killed, outcome));
    assert!(backend.error().is_empty());
    assert_eq!(backend.io().fetches.len(), 1);
    // With the new yt-dlp both start over: the playlist and the track.
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::Updated("2026.12.06".into())));
    assert_eq!(backend.status(), "Loading playlist…");
    assert_eq!(backend.io().fetches.len(), 2);
    assert_eq!(backend.io().resolves, ["a", "a"]);
    let token = backend.io().fetches[1].0;
    backend.handle(Message::Fetched(token, playlist_of_one()));
    assert_eq!(ids(&backend.queue()), ["p1"]);
    assert_eq!(backend.current().id, "a");
}
