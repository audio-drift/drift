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
    /// The runs asking YouTube's player.
    direct_runs: Vec<(u64, Vec<String>)>,
    killed_resolves: usize,
    /// How far a test moved the clock on.
    elapsed: Duration,
    covers: Vec<String>,
    /// The pictures of artists' cards.
    pictures: Vec<(String, u32)>,
    loads: Vec<String>,
    /// The last load was to wait paused.
    loaded_paused: bool,
    commands: Vec<Value>,
    refills: Vec<Duration>,
    /// The browser yt-dlp signs in through.
    cookies: String,
    /// The browsers the fake finds.
    browsers: Vec<String>,
    /// Drift has a yt-dlp of its own, which it may update.
    own_ytdlp: bool,
    /// Looks for a newer yt-dlp started.
    ytdlp_updates: usize,
    /// The versions put in the old one's place.
    ytdlp_installs: Vec<String>,
    /// The waits for YouTube to be reached.
    looks_again: Vec<(u64, Duration)>,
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
    fn direct_links(&mut self, token: u64, ids: &[String]) {
        self.direct_runs.push((token, ids.to_vec()));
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
        // Drift updates its own itself, as the real one says.
        if self.own_ytdlp { String::new() } else { "sudo pacman -Syu yt-dlp".into() }
    }
    fn update_ytdlp(&mut self) -> bool {
        self.ytdlp_updates += usize::from(self.own_ytdlp);
        self.own_ytdlp
    }
    fn install_ytdlp(&mut self, version: &str) {
        self.ytdlp_installs.push(version.to_owned());
    }
    fn mpv_command(&mut self, args: Value) {
        self.commands.push(args);
    }
    fn mpv_load(&mut self, _number: u64, url: &str, paused: bool) {
        self.loaded_paused = paused;
        self.loads.push(url.to_owned());
    }
    fn refill_after(&mut self, delay: Duration) {
        self.refills.push(delay);
    }
    fn look_again_after(&mut self, token: u64, delay: Duration) {
        self.looks_again.push((token, delay));
    }
    fn fetch_cover(&mut self, id: &str) {
        self.covers.push(id.to_owned());
    }
    fn fetch_picture(&mut self, url: &str, side: u32) {
        self.pictures.push((url.to_owned(), side));
    }
    fn now(&self) -> Instant {
        Instant::now() + self.elapsed
    }
}

fn settings() -> settings::Shared {
    settings::Shared::new(Settings::in_memory())
}

/// The radio with links from yt-dlp alone, as most tests are about its ways.
fn fresh(settings: &settings::Shared) -> Backend<FakeIo> {
    let mut backend = Backend::new(FakeIo::default(), I18n::new("en"), settings.clone());
    backend.direct = false;
    backend
}

/// The radio of the song "s" as [`seeded`], with links asked of YouTube's player first.
fn direct(settings: &settings::Shared, tracks: &[Track]) -> Backend<FakeIo> {
    let mut backend = fresh(settings);
    backend.direct = true;
    seed(backend, tracks)
}

/// The radio of the song "s", with these tracks from its mix up next.
fn seeded(settings: &settings::Shared, tracks: &[Track]) -> Backend<FakeIo> {
    seed(fresh(settings), tracks)
}

fn seed(mut backend: Backend<FakeIo>, tracks: &[Track]) -> Backend<FakeIo> {
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    backend.add_radio(&seed, tracks);
    backend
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

    /// mpv starts the file last loaded.
    fn starts(&mut self) {
        self.handle(Message::Mpv(mpv::Event::Started(self.loads)));
    }

    /// The file last loaded has started, and is at this second.
    fn plays_at(&mut self, seconds: f64) {
        self.starts();
        self.handle(Message::Mpv(mpv::Event::Position(seconds)));
    }

    /// The file that has started plays from one second to another.
    fn hears(&mut self, from: i64, to: i64) {
        for second in from..=to {
            self.handle(Message::Mpv(mpv::Event::Position(second as f64)));
        }
    }

    /// The last links run finds all it still looks for, and ends.
    fn finds_the_rest(&mut self) {
        let run = self.resolving.as_ref().expect("a run");
        for id in run.ids.clone() {
            self.found(&id, false);
        }
        self.links_run_ends();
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

    /// The direct run with this index finds this link.
    fn direct_found_by(&mut self, run: usize, id: &str, refused: bool) {
        let token = self.io.direct_runs[run].0;
        let link = Link { id: id.into(), format: "opus 133".into(), url: format!("https://direct/{id}"), refused };
        self.handle(Message::Link(token, link));
    }

    /// The last direct run finds this link.
    fn direct_found(&mut self, id: &str, refused: bool) {
        self.direct_found_by(self.io.direct_runs.len() - 1, id, refused);
    }

    /// The last direct run ends.
    fn direct_ends(&mut self) {
        let token = self.io.direct_runs.last().expect("a direct run").0;
        self.handle(Message::DirectEnded(token));
    }

    /// The tracks each direct run was started for.
    fn direct_runs(&self) -> Vec<Vec<&str>> {
        self.io.direct_runs.iter().map(|(_, ids)| ids.iter().map(String::as_str).collect()).collect()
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
fn queued_songs_move_up_and_leave() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    assert_eq!(ids(&backend.queue()), ["m1", "m2", "m3", "m4", "s"]);
    let loads = backend.io().loads.len();
    backend.command(Command::PlayNext("m3".into(), 2));
    assert_eq!(ids(&backend.queue()), ["m3", "m1", "m2", "m4", "s"]);
    backend.command(Command::RemoveQueued("m1".into(), 1));
    backend.command(Command::RemoveQueued("gone".into(), 0));
    backend.command(Command::PlayNext("gone".into(), 0));
    assert_eq!(ids(&backend.queue()), ["m3", "m2", "m4", "s"]);
    assert_eq!(backend.current().id, "m0");
    assert_eq!(backend.io().loads.len(), loads);
    // No mix brings a removed song straight back.
    backend.add_radio(&track("s", "Seed", "A"), &[track("m1", "Mix 1", "C"), track("n", "New", "C")]);
    assert_eq!(ids(&backend.queue()), ["m3", "m2", "m4", "s", "n"]);
}

#[test]
fn of_a_song_queued_twice_the_nearest_leaves() {
    // The row may be stale by the time the command comes, or past the end.
    let (first, last) = (["m1", "m2", "m0", "s"], ["m0", "m1", "m2", "s"]); // "s" from the refill
    for (row, left) in [(0, first), (1, first), (2, last), (3, last), (9, last)] {
        let mut backend = seeded(&settings(), &mix(3));
        backend.radio().push_back(track("m0", "Mix 0", "C"));
        backend.command(Command::RemoveQueued("m0".into(), row));
        assert_eq!(ids(&backend.queue()), left, "row {row}");
    }
}

#[test]
fn a_removed_song_from_the_radio_before_stays_out() {
    let mut backend = seeded(&settings(), &[track("o1", "Old 1", "X"), track("o2", "Old 2", "X")]);
    backend.command(Command::TogglePause);
    backend.command(Command::Next);
    backend.command(Command::PlayId("b".into())); // a new radio, which has seen neither
    backend.command(Command::Previous);
    backend.command(Command::Previous);
    assert_eq!(backend.current().id, "o1");
    assert_eq!(ids(&backend.queue()), ["o2", "b"]);
    backend.command(Command::RemoveQueued("o2".into(), 0));
    backend.add_radio(&track("b", "", ""), &[track("o2", "Old 2", "X"), track("n", "New", "X")]);
    assert_eq!(ids(&backend.queue()), ["b", "n"]);
}

#[test]
fn a_removed_song_does_not_lead_a_songs_radio() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.add_radio(&track("a", "", ""), &mix(10));
    backend.fail_last(); // the mix of "a" is no longer awaited
    for _ in 0..6 {
        backend.command(Command::Next);
    }
    let asked = |backend: &mut Backend<FakeIo>| backend.io().posts.last().unwrap().1.body["videoId"].clone();
    assert_eq!(ids(&backend.queue()), ["m6", "m7", "m8", "m9"]);
    assert_eq!(asked(&mut backend), "m9");
    backend.command(Command::RemoveQueued("m9".into(), 3));
    assert_eq!(backend.radio().chain_seed().id, "m8");
    assert_eq!(asked(&mut backend), "m8");
    for id in ["m6", "m7", "m8"] {
        backend.command(Command::RemoveQueued(id.into(), 0));
    }
    assert_eq!(asked(&mut backend), "m5"); // the one playing
}

#[test]
fn a_songs_radio_keeps_its_lead_with_nothing_else_to_follow() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.add_radio(&track("a", "", ""), &mix(1));
    backend.fail_last();
    backend.current = Track::default(); // as once several tracks in a row failed
    backend.command(Command::RemoveQueued("m0".into(), 0));
    assert!(backend.queue().is_empty());
    assert_eq!(backend.io().posts.last().unwrap().1.body["videoId"], "m0");
}

#[test]
fn a_queued_song_is_liked_without_playing() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.handle(Message::Mpv(mpv::Event::Duration(200.0)));
    backend.command(Command::LikeQueued("m2".into()));
    let view = backend.view();
    assert_eq!((ids(&view.likes), view.liked), (vec!["m2"], false));
    assert_eq!(view.likes[0].duration, 0.0); // 200 is the length of the one playing
    backend.command(Command::LikeQueued("m2".into()));
    assert!(backend.view().likes.is_empty());
}

#[test]
fn a_removed_song_comes_back_where_it_was() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.command(Command::RemoveQueued("m2".into(), 1));
    let undo = backend.view().undo.expect("something to undo");
    assert_eq!((undo.title.as_str(), undo.disliked), ("Mix 2", false));
    backend.command(Command::Next); // m1 plays, so m2 now belongs at the head
    backend.command(Command::Undo);
    assert_eq!(ids(&backend.queue())[..3], ["m2", "m3", "m4"]);
    assert!(backend.view().undo.is_none());
    let queue = backend.queue();
    backend.command(Command::Undo);
    assert_eq!(backend.queue(), queue);
    // The last one has nothing after it.
    let last = queue.len() - 1;
    backend.command(Command::RemoveQueued(queue[last].id.clone(), last));
    backend.command(Command::Undo);
    assert_eq!(backend.queue(), queue);
}

#[test]
fn undo_takes_back_a_dislike() {
    let settings = settings();
    let mut backend = seeded(&settings, &mix(5));
    backend.set_likes(likes(&["x", "m0", "y"])); // the newest first: y, m0, x
    backend.command(Command::TogglePause);
    backend.resolved(None);
    backend.plays_at(42.0);
    backend.command(Command::Dislike);
    assert!(backend.view().undo.is_some_and(|undo| undo.disliked && undo.title == "Mix 0"));
    backend.command(Command::Undo);
    assert_eq!(backend.current().id, "m0");
    assert_eq!(backend.queue()[0].id, "m1");
    assert_eq!(ids(&backend.view().likes), ["y", "m0", "x"]);
    assert!(settings.lock().strings("disliked").is_empty());
    assert!(!backend.view().has_previous);
    backend.resolved(None);
    backend.plays_at(0.0);
    assert_eq!(backend.io().commands.last(), Some(&json!(["seek", 42, "absolute"])));
}

#[test]
fn undo_is_for_the_last_dislike_only() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.command(Command::Dislike);
    backend.command(Command::Dislike);
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "m3");
    backend.command(Command::Undo);
    assert_eq!((backend.current().id.as_str(), backend.queue()[0].id.as_str()), ("m1", "m3"));
    assert!(backend.radio().is_disliked("m0") && !backend.radio().is_disliked("m1"));
}

#[test]
fn undo_works_with_nothing_else_queued() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.command(Command::Dislike); // its mix hasn't come
    assert!(!backend.status().is_empty());
    backend.command(Command::Undo);
    assert_eq!(backend.current().id, "a");
    assert!(backend.queue().is_empty());
    assert_eq!(backend.status(), "Loading…"); // it still waits for its link
    assert!(!backend.radio().is_disliked("a"));
}

#[test]
fn another_radio_leaves_nothing_to_undo() {
    for radio in [Command::PlayId("z".into()), Command::PlayQueued(0)] {
        let mut backend = seeded(&settings(), &mix(5));
        backend.command(Command::TogglePause);
        backend.command(Command::RemoveQueued("m2".into(), 1));
        backend.command(radio);
        assert!(backend.view().undo.is_none());
    }
}

#[test]
fn undo_gives_a_liked_song_its_turn_back() {
    let mut backend = fresh(&settings());
    backend.set_likes(likes(&["a", "b"]));
    backend.command(Command::PlayLikes);
    backend.command(Command::Dislike);
    assert_eq!(backend.radio().seeds().len(), 1);
    backend.command(Command::Undo);
    let mut seeds = ids(backend.radio().seeds());
    seeds.sort_unstable();
    assert_eq!(seeds, ["a", "b"]);
}

#[test]
fn a_song_put_back_leads_its_songs_radio_again() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.add_radio(&track("a", "", ""), &mix(10));
    backend.fail_last(); // the mix of "a" is no longer awaited
    backend.command(Command::RemoveQueued("m9".into(), 9));
    assert_eq!(backend.radio().chain_seed().id, "m8");
    backend.command(Command::Undo);
    assert_eq!(backend.radio().chain_seed().id, "m9");
    assert_eq!(ids(&backend.queue()), ids(&mix(10)));
    // A mix that came meanwhile has moved the radio on.
    backend.command(Command::RemoveQueued("m9".into(), 9));
    backend.add_radio(&track("m8", "Mix 8", "C"), &[track("n", "New", "C")]);
    backend.command(Command::Undo);
    assert_eq!(backend.radio().chain_seed().id, "n");
}

#[test]
fn a_removed_song_comes_back_before_the_right_one_of_two() {
    let mut backend = seeded(&settings(), &mix(3));
    backend.command(Command::TogglePause);
    backend.radio().push_back(track("m1", "Mix 1", "C"));
    assert_eq!(ids(&backend.queue()), ["m1", "m2", "s", "m1"]);
    backend.command(Command::RemoveQueued("s".into(), 2));
    backend.command(Command::Undo);
    assert_eq!(ids(&backend.queue()), ["m1", "m2", "s", "m1"]);
}

#[test]
fn a_song_disliked_before_its_name_came_comes_back_whole() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.command(Command::ToggleLike);
    backend.command(Command::Dislike);
    backend.command(Command::Dislike); // the same song still, with nothing to go on to
    backend.take_changes();
    backend.add_radio(&track("a", "", ""), &[track("a", "A", "X"), track("b", "B", "X")]);
    assert_eq!(backend.current().id, "b");
    assert_eq!(backend.take_changes() & changed::UNDO, 0); // the bar may be gone by now
    assert_eq!(backend.view().undo.expect("something to undo").title, "A");
    backend.command(Command::Undo);
    assert_eq!(*backend.current(), track("a", "A", "X"));
    assert_eq!(*backend.view().likes, [track("a", "A", "X")]);
    assert_eq!(ids(&backend.queue()), ["b"]);
}

#[test]
fn a_file_played_by_itself_is_not_undone() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayUrl("song.mp3".into()));
    backend.command(Command::Dislike);
    assert!(backend.view().undo.is_none());
}

#[test]
fn a_song_brought_back_starts_at_once_where_it_was() {
    let mut backend = playing();
    backend.finds_the_rest();
    backend.plays_at(42.0);
    backend.command(Command::Dislike);
    backend.plays_at(137.0);
    let seeks = |backend: &mut Backend<FakeIo>| backend.io().commands.iter().filter(|c| c[0] == "seek").count();
    let replaced = backend.loads;
    backend.command(Command::Undo);
    assert_eq!(backend.io().loads.last().unwrap(), "https://stream/a"); // the link it had
    // What "b" said before mpv got the new load.
    backend.handle(Message::Mpv(mpv::Event::Position(137.0)));
    backend.handle(Message::Mpv(mpv::Event::Started(replaced)));
    backend.handle(Message::Mpv(mpv::Event::Position(138.0)));
    assert_eq!((seeks(&mut backend), backend.view().position), (0, 0));
    backend.starts();
    assert_eq!(seeks(&mut backend), 0); // it can't seek before it plays
    backend.handle(Message::Mpv(mpv::Event::Position(0.0)));
    assert_eq!(backend.io().commands.last(), Some(&json!(["seek", 42, "absolute"])));
}

#[test]
fn a_song_waiting_for_its_link_takes_no_position_of_the_one_before() {
    let mut backend = playing();
    let replaced = backend.loads;
    backend.command(Command::PlayId("z".into()));
    backend.command(Command::SeekTo(42));
    backend.handle(Message::Mpv(mpv::Event::Started(replaced)));
    backend.handle(Message::Mpv(mpv::Event::Position(137.0)));
    assert_eq!(backend.view().position, 0);
    backend.found("z", false);
    backend.plays_at(0.0);
    assert_eq!(backend.io().commands.last(), Some(&json!(["seek", 42, "absolute"])));
}

#[test]
fn the_link_of_a_song_that_can_be_brought_back_is_kept() {
    let mut backend = playing();
    backend.finds_the_rest();
    backend.command(Command::Dislike);
    backend.plays_at(5.0);
    assert!(backend.streams.contains_key("a"));
    backend.command(Command::PlayId("z".into())); // now it can't
    assert!(!backend.streams.contains_key("a"));
}

#[test]
fn undo_leaves_a_song_that_never_stopped_alone() {
    let mut backend = fresh(&settings());
    backend.set_likes(likes(&["a"]));
    backend.command(Command::PlayId("a".into()));
    backend.found("a", false);
    backend.plays_at(42.0);
    backend.command(Command::Dislike);
    backend.plays_at(45.0);
    let commands = backend.io().commands.len();
    backend.command(Command::Undo);
    assert_eq!((backend.io().loads.len(), backend.io().commands.len()), (1, commands));
    assert_eq!((backend.view().position, backend.status()), (45, ""));
    assert!(backend.view().liked && !backend.radio().is_disliked("a"));
    // Songs that come now wait for its end.
    backend.add_radio(&track("a", "", ""), &mix(2));
    assert_eq!(backend.current().id, "a");
    assert_eq!(ids(&backend.queue()), ["m0", "m1"]);
}

#[test]
fn undo_loads_a_song_waiting_for_its_link_once() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.command(Command::Dislike);
    let commands = backend.io().commands.len();
    backend.command(Command::Undo);
    assert_eq!((backend.link_runs().len(), backend.io().commands.len()), (1, commands));
    backend.found("a", false);
    assert_eq!(backend.io().loads, ["https://stream/a"]);
}

#[test]
fn undo_plays_a_song_again_that_has_stopped() {
    let stops = [mpv::Event::Ended { error: false }, mpv::Event::Failed(Failure::Stopped)];
    for stop in stops {
        let mut backend = fresh(&settings());
        backend.command(Command::PlayId("a".into()));
        backend.found("a", false);
        backend.plays_at(42.0);
        backend.command(Command::Dislike);
        backend.handle(Message::Mpv(stop));
        backend.command(Command::Undo);
        assert_eq!(backend.io().loads, ["https://stream/a", "https://stream/a"]);
        assert!(backend.status().is_empty());
        backend.plays_at(0.0);
        assert_eq!(backend.io().commands.last(), Some(&json!(["seek", 42, "absolute"])));
    }
}

#[test]
fn a_removed_song_put_back_plays_if_the_radio_waits() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.found("a", false);
    backend.add_radio(&track("a", "", ""), &mix(1));
    backend.command(Command::RemoveQueued("m0".into(), 0));
    backend.handle(Message::Mpv(mpv::Event::Ended { error: false }));
    assert_eq!((backend.current().id.as_str(), backend.status()), ("a", "Finding the next track…"));
    backend.command(Command::Undo);
    assert_eq!((backend.current().id.as_str(), backend.status()), ("m0", "Loading…"));
    assert!(backend.queue().is_empty());
}

#[test]
fn undo_after_x_while_paused() {
    // Moving to another track plays, and so does coming back from it.
    let mut backend = playing();
    backend.found("b", false);
    backend.handle(Message::Mpv(mpv::Event::Paused(true)));
    backend.command(Command::Dislike);
    backend.command(Command::Undo);
    assert_eq!(backend.current().id, "a");
    assert!(backend.playing() && !backend.io().loaded_paused);
    // With nowhere to go the song stays as it was.
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.found("a", false);
    backend.handle(Message::Mpv(mpv::Event::Paused(true)));
    backend.command(Command::Dislike);
    backend.command(Command::Undo);
    assert!(!backend.playing());
    assert_eq!(backend.io().loads.len(), 1);
}

#[test]
fn previous_goes_back_and_next_returns() {
    let mut backend = seeded(&settings(), &[track("a", "A", "X"), track("b", "B", "X"), track("c", "C", "X")]);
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
fn a_disliked_song_queued_again_leaves_up_next() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.radio().insert_at(1, track("m0", "Mix 0", "C"));
    backend.radio().push_back(track("m0", "Mix 0", "C"));
    assert_eq!(ids(&backend.queue()), ["m1", "m0", "m2", "m3", "m4", "s", "m0"]);
    let before = backend.view();
    backend.take_changes();
    backend.command(Command::Dislike);
    assert_eq!(backend.current().id, "m1");
    let changes = backend.take_changes();
    assert_eq!(ids(&backend.snapshot(&before, changes).upcoming), ["m2", "m3", "m4", "s"]);
    backend.command(Command::Undo);
    assert_eq!(backend.current().id, "m0");
    assert_eq!(ids(&backend.queue()), ["m1", "m2", "m3", "m4", "s"]);
    assert!(!backend.radio().is_disliked("m0"));
}

#[test]
fn a_disliked_song_with_only_itself_up_next_makes_the_radio_look_for_more() {
    for mix_comes in [false, true] {
        let mut backend = fresh(&settings());
        backend.command(Command::PlayId("a".into()));
        backend.found("a", false);
        backend.fail_last(); // no mix is on its way
        backend.radio().push_back(track("a", "A", "X"));
        let before = backend.view();
        backend.take_changes();
        backend.command(Command::Dislike);
        assert_eq!((backend.io().loads.len(), backend.io().posts.len()), (1, 2));
        assert_eq!(backend.status(), "Finding the next track…");
        let changes = backend.take_changes();
        assert!(backend.snapshot(&before, changes).upcoming.is_empty());
        if mix_comes {
            backend.add_radio(&track("a", "", ""), &mix(2));
            assert_eq!(backend.current().id, "m0");
        }
        backend.command(Command::Undo);
        assert_eq!(backend.current().id, "a");
        assert_ne!(backend.status(), "Finding the next track…");
        assert_eq!(ids(&backend.queue()), if mix_comes { vec!["m0", "m1"] } else { vec![] });
        assert!(!backend.radio().is_disliked("a"));
    }
}

#[test]
fn previous_leaves_a_disliked_song_out_of_up_next() {
    let mut backend = seeded(&settings(), &mix(2));
    backend.command(Command::TogglePause);
    backend.command(Command::Next);
    while backend.radio().take_at(0).is_some() {}
    backend.command(Command::Dislike); // nothing to go on to
    assert_eq!(backend.current().id, "m1");
    backend.command(Command::Previous);
    assert_eq!(backend.current().id, "m0");
    assert!(backend.queue().iter().all(|t| t.id != "m1"));
    backend.command(Command::Undo);
    assert_eq!((backend.current().id.as_str(), backend.queue()[0].id.as_str()), ("m1", "m0"));
}

#[test]
fn undo_leaves_another_disliked_song_out_of_up_next() {
    let songs = [track("a", "A", "X"), track("b", "B", "X"), track("c", "C", "X"), track("d", "D", "X")];
    let mut backend = seeded(&settings(), &songs);
    backend.command(Command::TogglePause);
    backend.command(Command::Next);
    backend.radio().push_front(songs[0].clone());
    backend.command(Command::Next);
    backend.command(Command::Dislike); // "a", played again
    backend.command(Command::Dislike); // "c"
    backend.command(Command::Previous);
    backend.command(Command::Previous);
    assert_eq!(backend.current().id, "a"); // as it played first
    backend.command(Command::Undo);
    assert_eq!(backend.current().id, "c");
    assert!(backend.queue().iter().all(|t| t.id != "a"));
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
    assert_eq!(backend.take_changes(), changed::LIKES | changed::MOST_PLAYED | changed::PLAYS);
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
    assert_eq!(*backend.view().most_played, [track("a", "A", "X")]);
}

fn likes(songs: &[&str]) -> Likes {
    let mut likes = Likes::in_memory();
    for id in songs {
        likes.add(track(id, &format!("Song {id}"), "X"));
    }
    likes
}

/// "a" as the first of a radio, from its stream, with "b" after it and these songs liked. The track comes with a
/// length of `own` seconds, and mpv gives it `length`.
fn plays_with_likes(songs: &[&str], own: f64, length: Option<f64>) -> Backend<FakeIo> {
    let a = Track { duration: own, ..track("a", "Song a", "X") };
    let mut backend = seeded(&settings(), &[a, track("b", "Song b", "X")]);
    backend.set_likes(likes(songs));
    backend.command(Command::TogglePause);
    backend.found("a", false);
    backend.starts();
    if let Some(length) = length {
        backend.handle(Message::Mpv(mpv::Event::Duration(length)));
    }
    backend
}

/// "a", liked and 200 seconds long.
fn plays_a_liked_song() -> Backend<FakeIo> {
    plays_with_likes(&["a"], 200.0, None)
}

#[test]
fn a_play_counts_at_half_the_song() {
    // By mpv's length, or by the track's own until mpv gives one.
    for (own, length) in [(0.0, Some(200.0)), (30.0, Some(200.0)), (200.0, None)] {
        let mut backend = plays_with_likes(&["a"], own, length);
        backend.hears(0, 99);
        assert_eq!(backend.likes.plays("a"), 0);
        backend.hears(100, 100);
        assert_eq!(backend.likes.plays("a"), 1);
        backend.hears(101, 200);
        assert_eq!(backend.likes.plays("a"), 1);
    }
}

#[test]
fn a_play_counts_after_four_minutes_of_a_long_song() {
    for length in [Some(3600.0), None] {
        let mut backend = plays_with_likes(&["a"], 0.0, length);
        backend.hears(0, 239);
        assert_eq!(backend.likes.plays("a"), 0);
        backend.hears(240, 240);
        assert_eq!(backend.likes.plays("a"), 1);
    }
}

#[test]
fn what_was_skipped_over_is_not_heard() {
    // However short the way, the time jumped over isn't heard, and the time before it still is.
    for (seek, to) in [(Command::SeekTo(150), 150), (Command::SeekTo(52), 52), (Command::Seek(2), 52)] {
        let mut backend = plays_a_liked_song();
        backend.hears(0, 50);
        backend.command(seek);
        backend.hears(to, to + 49);
        assert_eq!(backend.likes.plays("a"), 0);
        backend.hears(to + 50, to + 50);
        assert_eq!(backend.likes.plays("a"), 1);
    }
    // Nor is a jump Drift didn't ask for, while a step of two seconds is.
    let mut backend = plays_a_liked_song();
    backend.hears(0, 48);
    backend.hears(50, 50);
    backend.hears(53, 102);
    assert_eq!(backend.likes.plays("a"), 0);
    backend.hears(103, 103);
    assert_eq!(backend.likes.plays("a"), 1);
    // What was heard before a relaunch adds nothing either.
    for (position, to, plays) in [(150, 199, 0), (2, 101, 0), (2, 102, 1)] {
        let settings = settings();
        settings.lock().set("last/track", vec!["a".to_owned(), "Song a".to_owned(), "X".to_owned()]);
        settings.lock().set("last/position", position);
        let mut backend = fresh(&settings);
        backend.set_likes(likes(&["a"]));
        backend.command(Command::Resume);
        backend.found("a", false);
        backend.starts();
        backend.handle(Message::Mpv(mpv::Event::Duration(200.0)));
        backend.hears(0, 0);
        assert_eq!(backend.io().commands.last(), Some(&json!(["seek", position, "absolute"])));
        backend.hears(position, to);
        assert_eq!(backend.likes.plays("a"), plays);
    }
}

#[test]
fn a_song_on_repeat_counts_once() {
    let mut backend = plays_a_liked_song();
    backend.command(Command::SetRepeat(true));
    backend.hears(0, 200);
    backend.hears(0, 200);
    assert_eq!(backend.likes.plays("a"), 1);
    backend.command(Command::Next);
    backend.command(Command::Previous);
    backend.starts();
    backend.hears(0, 99);
    assert_eq!(backend.likes.plays("a"), 1);
    backend.hears(100, 100);
    assert_eq!(backend.likes.plays("a"), 2);
}

#[test]
fn a_link_gone_bad_does_not_start_the_play_anew() {
    let mut backend = plays_a_liked_song();
    backend.hears(0, 60);
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    assert_eq!(backend.io().loads.last().unwrap(), &tools::watch_url("a"));
    backend.starts();
    backend.hears(0, 0);
    backend.hears(60, 99);
    assert_eq!(backend.likes.plays("a"), 0);
    backend.hears(100, 100);
    assert_eq!(backend.likes.plays("a"), 1);
}

#[test]
fn only_liked_songs_are_counted() {
    let mut backend = plays_with_likes(&["x"], 0.0, Some(200.0));
    backend.hears(0, 200);
    assert_eq!(["a", "x"].map(|id| backend.likes.plays(id)), [0, 0]);

    // Liked late, the play it is liked in is one of its plays.
    let mut backend = plays_with_likes(&[], 0.0, Some(200.0));
    backend.hears(0, 150);
    backend.command(Command::ToggleLike);
    assert_eq!(backend.likes.plays("a"), 0);
    backend.hears(151, 151);
    assert_eq!(backend.likes.plays("a"), 1);
    backend.command(Command::ToggleLike);
    backend.hears(152, 160);
    backend.command(Command::ToggleLike);
    backend.hears(161, 200);
    assert_eq!(backend.likes.plays("a"), 1);
}

#[test]
fn undoing_a_dislike_brings_the_count_back() {
    let mut backend = plays_with_likes(&["x", "a", "y"], 200.0, None);
    for (id, plays) in [("x", 5), ("a", 2), ("y", 1)] {
        (0..plays).for_each(|_| assert!(backend.likes.played(id)));
    }
    backend.hears(0, 120);
    assert_eq!(backend.likes.plays("a"), 3);
    backend.command(Command::Dislike);
    assert_eq!(ids(&backend.view().most_played), ["x", "y"]);
    backend.command(Command::Undo);
    assert_eq!(ids(&backend.view().most_played), ["x", "a", "y"]);
    backend.starts();
    backend.hears(0, 0);
    backend.hears(120, 200);
    backend.hears(0, 200);
    assert_eq!(backend.likes.plays("a"), 3);

    // A play not counted yet goes on from the time heard before.
    let mut backend = plays_a_liked_song();
    backend.hears(0, 60);
    backend.command(Command::Dislike);
    backend.command(Command::Undo);
    backend.starts();
    backend.hears(0, 0);
    backend.hears(60, 99);
    assert_eq!(backend.likes.plays("a"), 0);
    backend.hears(100, 100);
    assert_eq!(backend.likes.plays("a"), 1);
}

#[test]
fn a_play_that_outlasts_its_dislike_counts_once() {
    // With nothing to go on to the song plays on, is liked again and counted, and ends before the undo.
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.command(Command::ToggleLike);
    backend.found("a", false);
    backend.starts();
    backend.handle(Message::Mpv(mpv::Event::Duration(200.0)));
    backend.hears(0, 50);
    backend.command(Command::Dislike);
    backend.command(Command::ToggleLike);
    backend.hears(51, 200);
    assert_eq!(backend.likes.plays("a"), 1);
    backend.handle(Message::Mpv(mpv::Event::Ended { error: false }));
    backend.command(Command::Undo);
    backend.starts();
    backend.handle(Message::Mpv(mpv::Event::Duration(200.0)));
    backend.hears(0, 0);
    backend.hears(50, 200);
    assert_eq!(backend.likes.plays("a"), 1);
}

#[test]
fn home_gets_the_most_played_songs() {
    let mut backend = plays_with_likes(&["a", "1", "2", "3", "4", "5", "6", "7", "8", "9"], 200.0, None);
    // With no counts they are the newest likes.
    assert_eq!(ids(&backend.view().most_played), ["9", "8", "7", "6", "5", "4", "3", "2"]);
    backend.hears(0, 99);
    backend.take_changes();
    backend.hears(100, 100);
    assert_eq!(backend.take_changes() & (changed::MOST_PLAYED | changed::LIKES), changed::MOST_PLAYED);
    let first = backend.view();
    assert_eq!(ids(&first.most_played), ["a", "9", "8", "7", "6", "5", "4", "3"]);
    assert_eq!(*first.plays, [1, 0, 0, 0, 0, 0, 0, 0]);
    // Another play leaves it first, so only its count is drawn anew.
    backend.command(Command::Next);
    backend.command(Command::Previous);
    backend.starts();
    backend.hears(0, 99);
    backend.take_changes();
    backend.hears(100, 100);
    assert_eq!(backend.likes.plays("a"), 2);
    assert_eq!(backend.take_changes() & (changed::MOST_PLAYED | changed::LIKES | changed::PLAYS), changed::PLAYS);
    assert_eq!(backend.view().plays[0], 2);
    assert!(Arc::ptr_eq(&first.most_played, &backend.view().most_played));
    // A like that goes makes room for the next one.
    backend.command(Command::Unlike("9".into()));
    assert_eq!(ids(&backend.view().most_played), ["a", "8", "7", "6", "5", "4", "3", "2"]);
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
        backend.plays_at(42.0);
        backend.shutdown();
    }
    {
        let mut backend = fresh(&settings);
        backend.command(Command::Resume);
        assert_eq!(backend.current().title, "Song, A");
        backend.resolved(None);
        backend.plays_at(0.0);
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
    let mut backend = seeded(&settings(), &mix(5));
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
    let mut backend = seeded(&settings(), &[track("first", "First", "C"), track("second", "Second", "C")]);
    backend.command(Command::TogglePause);
    assert_eq!(backend.current().id, "first");
    backend.resolved(None);
    // mpv's own yt-dlp is still finding "first".
    assert_eq!(backend.io().resolves, ["first"]);
    backend.plays_at(1.5);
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
    let runs = [vec!["t1", "t2", "t3", "t4", "t5"], vec!["t2", "t3", "t4", "t5", "s"], vec!["t3", "t4", "t5", "s"]];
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
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.found("m0", false);
    // m1 is the one yt-dlp is at: a new run would only start over.
    backend.command(Command::Next);
    assert!(backend.io().loads.len() == 1 && backend.io().killed_resolves == 0);
    backend.found("m1", false);
    assert_eq!(backend.io().loads, ["https://stream/m0", "https://stream/m1"]);
    assert_eq!(backend.link_runs().len(), 1);
}

#[test]
fn links_are_found_a_few_at_a_time() {
    let nine: Vec<Track> = (1..=9).map(|i| track(&format!("t{i}"), &format!("Track {i}"), "C")).collect();
    // A mix gives five tracks at most.
    let mut backend = seeded(&settings(), &nine[..5]);
    backend.add_radio(&track("s", "Seed", "A"), &nine[5..]);
    backend.command(Command::TogglePause);
    // One yt-dlp for the first five.
    assert_eq!(backend.link_runs(), [["t1", "t2", "t3", "t4", "t5"]]);
    for i in 1..=5 {
        backend.found(&format!("t{i}"), false);
    }
    backend.links_run_ends();
    // None for each track that comes up, while more than two of the next ones have their links.
    backend.plays_at(1.0);
    backend.command(Command::Next);
    backend.plays_at(1.0);
    assert_eq!(backend.link_runs().len(), 1);
    // With two left, one finds the links of all that have come up since.
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "t3");
    assert_eq!(backend.link_runs()[1..], [["t6", "t7", "t8"]]);
    assert_eq!(backend.io().killed_resolves, 0);
}

#[test]
fn a_track_whose_link_is_missing_gets_it_though_later_ones_have_theirs() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    for id in ["m0", "m1", "m2", "m3", "m4"] {
        backend.found(id, false);
    }
    backend.links_run_ends();
    assert_eq!(backend.link_runs().len(), 1);
    // The next track's link is gone, as one YouTube refused is: it is found before its turn,
    // though the three after it have theirs.
    backend.streams.remove("m1");
    backend.plays_at(1.0);
    assert_eq!(backend.link_runs()[1], ["m1", "s"]);
}

#[test]
fn a_run_is_worth_waiting_for_once_it_has_run_longer_than_the_tracks_ahead_take() {
    let started = Instant::now();
    let mut run = Run { token: 1, ids: ["a", "b", "c"].map(String::from).to_vec(), started, direct: false };
    let after = |seconds| started + Duration::from_secs(seconds);
    assert!(run.worth_waiting("a", started));
    assert!(!run.worth_waiting("c", after(1)));
    assert!(run.worth_waiting("b", after(1)) && run.worth_waiting("c", after(2)));
    assert!(!run.worth_waiting("d", after(60)));
    // A direct run has nothing to start: a new one beats waiting for any but the video it is on.
    run.direct = true;
    assert!(run.worth_waiting("a", after(60)));
    assert!(!run.worth_waiting("b", after(60)));
}

#[test]
fn signed_out_links_are_asked_of_the_player_first() {
    let mut backend = direct(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    assert_eq!(backend.direct_runs(), [["m0", "m1", "m2", "m3", "m4"]]);
    assert!(backend.link_runs().is_empty() && backend.io().resolves.is_empty());
    // The track waiting loads as soon as its link comes.
    backend.direct_found("m0", false);
    assert_eq!(backend.io().loads, ["https://direct/m0"]);
    assert_eq!(backend.view().quality, "Opus 133 kbps");
}

#[test]
fn signed_in_links_never_come_from_the_player() {
    let settings = settings();
    settings.lock().set("cookies", "firefox");
    let mut backend = direct(&settings, &mix(5));
    backend.command(Command::TogglePause);
    assert!(backend.direct_runs().is_empty());
    assert_eq!(backend.io().resolves, ["m0"]);
}

#[test]
fn a_direct_miss_goes_the_quick_way_then_the_slow_one() {
    let mut backend = direct(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    // The player passed the track waiting by.
    backend.direct_found("m1", false);
    assert_eq!(backend.io().killed_resolves, 1);
    assert!(backend.missed_direct.contains("m0") && !backend.missed_links.contains("m0"));
    // yt-dlp looks only for what the player missed, and judges it as before.
    assert_eq!(backend.link_runs(), [["m0"]]);
    backend.links_run_ends();
    assert_eq!(backend.io().resolves, ["m0"]);
    backend.resolved(Some("https://stream/m0"));
    assert_eq!(backend.io().loads, ["https://stream/m0"]);
    // The next tracks are the player's again.
    assert_eq!(backend.direct_runs()[1], ["m2", "m3", "m4", "s"]);
}

#[test]
fn a_refused_direct_link_is_looked_for_again_then_left_to_mpv() {
    let mut backend = direct(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    for _ in 0..=MORE_LINKS {
        assert!(backend.io().loads.is_empty());
        backend.direct_found("m0", true);
    }
    assert_eq!(backend.direct_runs().len(), 1 + MORE_LINKS as usize);
    assert!(backend.direct_runs().iter().all(|run| run[0] == "m0"));
    assert_eq!(backend.io().loads, ["https://www.youtube.com/watch?v=m0"]);
    assert!(backend.link_runs().is_empty());
}

#[test]
fn direct_rests_after_misses_in_a_row_and_comes_back() {
    let mut backend = direct(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.direct_ends();
    // As if there were no direct links: yt-dlp looks for them all.
    assert_eq!(backend.link_runs(), [["m0", "m1", "m2", "m3", "m4", "s"]]);
    backend.command(Command::PlayId("aaaaaaaaaaa".into()));
    assert_eq!(backend.link_runs()[1], ["aaaaaaaaaaa"]);
    assert_eq!(backend.direct_runs().len(), 1);
    backend.io().elapsed = DIRECT_REST;
    backend.command(Command::PlayId("bbbbbbbbbbb".into()));
    assert_eq!(backend.direct_runs()[1], ["bbbbbbbbbbb"]);
}

#[test]
fn a_direct_link_after_misses_keeps_direct_on() {
    // Before anything plays, the player is asked for the queue's links.
    let mut backend = direct(&settings(), &mix(4));
    assert_eq!(backend.direct_runs(), [["m0", "m1", "m2", "m3"]]);
    // Three it can't play, as an album blocked in the country, then one it can.
    backend.direct_found("m3", false);
    backend.direct_ends();
    assert!(backend.direct_rest.is_none());
    // yt-dlp looks only for those three; the rest is the player's still.
    assert_eq!(backend.link_runs(), [["m0", "m1", "m2"]]);
    for id in ["m0", "m1", "m2"] {
        backend.found(id, false);
    }
    backend.links_run_ends();
    // Two tracks on, the next links come from the player again.
    backend.command(Command::TogglePause);
    backend.command(Command::Next);
    assert_eq!(backend.direct_runs()[1], ["s"]);
    assert_eq!(backend.link_runs().len(), 1);
}

#[test]
fn a_direct_link_between_misses_keeps_direct_on() {
    let mut backend = direct(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.direct_found("m0", false);
    // Two missed, a link, one missed: never three in a row.
    backend.direct_found("m3", false);
    backend.direct_ends();
    assert!(backend.direct_rest.is_none());
    assert_eq!(backend.link_runs(), [["m1", "m2", "m4"]]);
}

#[test]
fn a_skip_stops_the_direct_run_unless_it_is_on_that_track() {
    let mut backend = direct(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.direct_found("m0", false);
    // The player is on m1 now: waiting for it beats starting over.
    backend.command(Command::Next);
    assert_eq!(backend.io().killed_resolves, 0);
    backend.direct_found("m1", false);
    // Not on m3: a new run starts with it.
    backend.command(Command::Next);
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "m3");
    assert_eq!(backend.io().killed_resolves, 1);
    assert_eq!(backend.direct_runs()[1][0], "m3");
    // The stopped run's link to m2 came anyway: P plays it, with no run of its own.
    backend.direct_found_by(0, "m2", false);
    backend.command(Command::Previous);
    assert_eq!(backend.io().loads.last().map(String::as_str), Some("https://direct/m2"));
    assert!(backend.missed_direct.is_empty());
}

#[test]
fn a_track_the_quick_run_passes_by_is_resolved_at_once() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    // The next one's link came, so there is none for the track waiting; the rest can wait.
    backend.found("m1", false);
    assert_eq!(backend.io().killed_resolves, 1);
    assert_eq!(backend.io().resolves, ["m0"]);
    assert!(backend.error().is_empty());
    backend.resolved(Some("https://stream/m0"));
    assert_eq!(backend.io().loads, ["https://stream/m0"]);
    assert_eq!(backend.link_runs()[1], ["m2", "m3", "m4", "s"]);
}

#[test]
fn a_track_passed_by_is_resolved_at_once_though_the_next_link_is_refused() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.found("m1", true);
    assert_eq!(backend.io().killed_resolves, 1);
    assert_eq!(backend.io().resolves, ["m0"]);
    // m1 gets another link after it.
    backend.resolved(Some("https://stream/m0"));
    assert_eq!(backend.link_runs()[1], ["m1", "m2", "m3", "m4", "s"]);
}

#[test]
fn a_quick_link_refused_for_the_track_waiting_is_looked_for_again_at_once() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.found("m0", true);
    assert_eq!(backend.io().killed_resolves, 1);
    assert_eq!(backend.link_runs()[1], ["m0", "m1", "m2", "m3", "m4", "s"]);
    backend.found("m0", false);
    assert_eq!(backend.io().loads, ["https://stream/m0"]);
    // Refused ahead of its turn, another is looked for once the run has ended.
    backend.found("m1", true);
    for id in ["m2", "m3", "m4", "s"] {
        backend.found(id, false);
    }
    assert_eq!(backend.link_runs().len(), 2);
    backend.links_run_ends();
    assert_eq!(backend.link_runs()[2], ["m1"]);
    assert!(backend.io().resolves.is_empty());
}

#[test]
fn quick_links_refused_every_time_leave_the_track_to_its_page() {
    let mut backend = seeded(&settings(), &mix(5));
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
    let mut backend = seeded(&settings, &mix(5));
    backend.command(Command::TogglePause);
    backend.resolved(Some("https://stream/m0"));
    assert_eq!(backend.io().resolves, ["m0", "m1"]);
    assert!(backend.link_runs().is_empty());
}

#[test]
fn signing_in_ends_the_run_for_the_next_tracks() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.io().browsers = vec!["firefox".into()];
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
}

#[test]
fn moods_that_fail_say_nothing() {
    let mut backend = fresh(&settings());
    for posts in [2, 4] {
        backend.command(Command::OpenHome);
        backend.command(Command::OpenHome); // they are on their way already
        assert!(backend.view().loading_genres);
        // Neither region's catalog loads: only the log says so, and Drift's own stay.
        backend.fail_last();
        assert_eq!(backend.io().posts.last().unwrap().1.region, "US");
        backend.command(Command::OpenHome);
        backend.fail_last();
        let view = backend.view();
        assert!(!view.loading_genres && view.error.is_empty() && view.status.is_empty());
        assert_eq!((view.genres.len(), view.genres[0].title.as_str()), (1, "More genres"));
        assert_eq!(backend.io().posts.len(), posts); // the next time Home opens asks again
    }
    // A catalog with nothing in it is no news either.
    backend.command(Command::OpenHome);
    for _ in 0..2 {
        let token = backend.io().posts.last().unwrap().0;
        backend.handle(Message::Reply(token, Ok(b"{}".to_vec())));
    }
    assert!(!backend.view().loading_genres && backend.error().is_empty());
    let log = crate::log::captured();
    assert!(log.iter().any(|line| line.starts_with("[moods]") && line.contains("Connection refused")));
    assert!(log.iter().any(|line| line.starts_with("[moods]") && line.contains("returned none")));
}

#[test]
fn half_a_catalog_is_asked_for_again() {
    let mut backend = fresh(&settings());
    // What a region answers: this one mood, none for "", or nothing for a network that isn't there.
    let answer = |backend: &mut Backend<FakeIo>, mood: Option<&str>| {
        let token = backend.io().posts.last().unwrap().0;
        let reply = mood.map(|title| {
            let item = json!({"musicNavigationButtonRenderer": {"buttonText": {"runs": [{"text": title}]},
                "clickCommand": {"browseEndpoint": {"browseId": "FEmusic_moods_and_genres_category", "params": "p"}}}});
            let header = json!({"gridHeaderRenderer": {"title": {"runs": [{"text": "Moods"}]}}});
            let items = if title.is_empty() { vec![] } else { vec![item] };
            json!({"contents": [{"gridRenderer": {"header": header, "items": items}}]}).to_string().into_bytes()
        });
        backend.handle(Message::Reply(token, reply.ok_or_else(|| "Connection refused".to_owned())));
    };
    let moods = |backend: &mut Backend<FakeIo>| {
        let sections = backend.view().genres;
        let moods = sections.iter().filter(|section| section.title == "Moods");
        moods.flat_map(|section| &section.genres).map(|(title, _)| title.clone()).collect::<Vec<_>>()
    };
    backend.command(Command::OpenHome);
    answer(&mut backend, Some("Chill"));
    answer(&mut backend, None);
    assert_eq!(moods(&mut backend), ["Chill"]);

    // What is there stays while it loads again, and if that brings nothing, not even an error, or a half again.
    let mut posts = 2;
    for (local, other) in [(None, None), (Some(""), Some("")), (None, Some("Focus"))] {
        backend.command(Command::OpenHome);
        backend.command(Command::OpenHome);
        posts += 1;
        assert!(backend.view().loading_genres);
        assert_eq!((backend.io().posts.len(), moods(&mut backend)), (posts, vec!["Chill".to_owned()]));
        answer(&mut backend, local);
        assert_eq!(moods(&mut backend), ["Chill"]);
        answer(&mut backend, other);
        posts += 1;
        assert_eq!(moods(&mut backend), ["Chill"]);
        assert!(!backend.view().loading_genres && backend.error().is_empty());
    }

    // Whole, it isn't asked for any more.
    backend.command(Command::OpenHome);
    answer(&mut backend, Some("Chill"));
    answer(&mut backend, Some("Focus"));
    assert_eq!(moods(&mut backend), ["Chill", "Focus"]);
    backend.command(Command::OpenHome);
    assert_eq!(backend.io().posts.len(), posts + 2);

    // It is loaded anew in another language, where the first region to fail counts as well.
    backend.command(Command::SetLanguage("ru".into()));
    assert!(moods(&mut backend).is_empty());
    answer(&mut backend, None);
    answer(&mut backend, Some("Focus"));
    assert_eq!((backend.io().posts.len(), moods(&mut backend)), (posts + 4, vec!["Focus".to_owned()]));
    backend.command(Command::OpenHome);
    assert_eq!(backend.io().posts.len(), posts + 5);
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
fn search_lists_songs_playlists_and_artists() {
    let mut backend = fresh(&settings());
    backend.command(Command::SetLanguage("ru".into()));
    backend.command(Command::Submit(" waka waka ".into()));
    assert_eq!(backend.status(), "Searching…");
    assert_eq!(backend.io().posts.len(), 3);
    for (_, request) in &backend.io().posts {
        assert_eq!(request.body["query"], "waka waka");
    }
    // Artists are named as the user knows them.
    assert_eq!(backend.io().posts[2].1.language, "ru");
    let [songs, playlists, artists] = [0, 1, 2].map(|i| backend.io().posts[i].0);
    // Artists that come first wait for the songs, as the window opens the first list there is.
    backend.take_changes();
    backend.handle(Message::Reply(artists, Ok(b"{}".to_vec())));
    assert_eq!(backend.take_changes() & changed::RESULTS, 0);
    backend.handle(Message::Reply(songs, Ok(b"{}".to_vec())));
    assert!(backend.status().is_empty());
    backend.handle(Message::Reply(playlists, Ok(b"{}".to_vec())));
    assert_eq!(backend.status(), "Nothing found.");
}

/// Searches, and gives the tokens of the three answers to come: songs, playlists, artists.
fn search(backend: &mut Backend<FakeIo>, query: &str) -> [u64; 3] {
    backend.command(Command::Submit(query.into()));
    backend.take_changes();
    let posts = &backend.io().posts;
    [3, 2, 1].map(|back| posts[posts.len() - back].0)
}

/// What a search answers with one row, the song or, with an id in "VL", the playlist.
fn row_of(id: &str) -> Vec<u8> {
    let title = json!({"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Found"}]}}});
    let row = json!({
        "playlistItemData": {"videoId": id},
        "navigationEndpoint": {"browseEndpoint": {"browseId": id}},
        "flexColumns": [title],
    });
    json!({"contents": [{"musicResponsiveListItemRenderer": row}]}).to_string().into_bytes()
}

/// The ids of the songs and the playlists the window is told of, if it is told.
fn told(backend: &mut Backend<FakeIo>) -> Option<(Vec<String>, Vec<String>)> {
    let view = backend.view();
    (backend.take_changes() & changed::RESULTS != 0).then(|| {
        let songs = view.results.iter().map(|song| song.id.clone()).collect();
        (songs, view.playlists.iter().map(|playlist| playlist.id.clone()).collect())
    })
}

fn lists(songs: &[&str], playlists: &[&str]) -> Option<(Vec<String>, Vec<String>)> {
    let owned = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
    Some((owned(songs), owned(playlists)))
}

#[test]
fn playlists_found_first_wait_for_the_songs() {
    let mut backend = fresh(&settings());
    let [songs, playlists, _] = search(&mut backend, "foo");
    backend.handle(Message::Reply(playlists, Ok(row_of("VLp"))));
    assert_eq!(told(&mut backend), None);
    assert_eq!(backend.status(), "Searching…");
    backend.handle(Message::Reply(songs, Ok(row_of("s"))));
    assert_eq!(told(&mut backend), lists(&["s"], &["p"]));
    assert!(backend.status().is_empty());
}

#[test]
fn playlists_found_after_the_songs_are_told_at_once() {
    let mut backend = fresh(&settings());
    let [songs, playlists, _] = search(&mut backend, "foo");
    backend.handle(Message::Reply(songs, Ok(row_of("s"))));
    assert_eq!(told(&mut backend), lists(&["s"], &[]));
    backend.handle(Message::Reply(playlists, Ok(row_of("VLp"))));
    assert_eq!(told(&mut backend), lists(&["s"], &["p"]));
}

#[test]
fn playlists_show_without_any_songs() {
    let mut backend = fresh(&settings());
    let [songs, playlists, _] = search(&mut backend, "foo");
    backend.handle(Message::Reply(playlists, Ok(row_of("VLp"))));
    assert_eq!(told(&mut backend), None);
    backend.handle(Message::Reply(songs, Err("offline".into())));
    assert_eq!(told(&mut backend), lists(&[], &["p"]));
    assert_eq!(backend.view().error, "Couldn't search YouTube Music: offline");
    assert!(backend.status().is_empty());

    let [songs, playlists, artists] = search(&mut backend, "bar");
    backend.handle(Message::Reply(playlists, Ok(row_of("VLq"))));
    backend.handle(Message::Reply(artists, Ok(b"{}".to_vec())));
    assert_eq!(told(&mut backend), None);
    backend.handle(Message::Reply(songs, Ok(b"{}".to_vec())));
    assert_eq!(told(&mut backend), lists(&[], &["q"]));
    assert!(backend.status().is_empty() && backend.view().error.is_empty());
}

#[test]
fn a_search_that_finds_nothing_says_so_after_its_last_answer() {
    for order in [[0, 1, 2], [1, 0, 2], [1, 2, 0], [2, 1, 0]] {
        let mut backend = fresh(&settings());
        let tokens = search(&mut backend, "foo");
        for answer in order {
            assert_ne!(backend.status(), "Nothing found.");
            backend.handle(Message::Reply(tokens[answer], Ok(b"{}".to_vec())));
        }
        assert_eq!(backend.status(), "Nothing found.");
        assert_eq!(told(&mut backend), lists(&[], &[]));
    }
}

#[test]
fn another_search_takes_nothing_from_the_one_before() {
    // The first one's playlists come before the second search, or after it.
    for before in [true, false] {
        let mut backend = fresh(&settings());
        let [old_songs, old_playlists, _] = search(&mut backend, "foo");
        if before {
            backend.handle(Message::Reply(old_playlists, Ok(row_of("VLold"))));
        }
        let [songs, playlists, _] = search(&mut backend, "bar");
        backend.handle(Message::Reply(old_songs, Ok(row_of("old"))));
        if !before {
            backend.handle(Message::Reply(old_playlists, Ok(row_of("VLold"))));
        }
        assert_eq!(told(&mut backend), None);
        assert_eq!(backend.status(), "Searching…");
        backend.handle(Message::Reply(songs, Ok(row_of("s"))));
        assert_eq!(told(&mut backend), lists(&["s"], &[]));
        backend.handle(Message::Reply(playlists, Ok(row_of("VLp"))));
        assert_eq!(told(&mut backend), lists(&["s"], &["p"]));
    }
}

#[test]
fn a_playlist_the_window_does_not_show_yet_is_not_played() {
    let mut backend = fresh(&settings());
    let [songs, playlists, _] = search(&mut backend, "foo");
    // The window still has the rows of the search before.
    backend.handle(Message::Reply(playlists, Ok(row_of("VLp"))));
    backend.command(Command::PlayPlaylist(0));
    assert_eq!(backend.genre(), "");
    backend.handle(Message::Reply(songs, Ok(row_of("s"))));
    backend.command(Command::PlayPlaylist(0));
    assert_eq!(backend.genre(), "Found");
}

#[test]
fn volume_and_leveling_are_saved() {
    let settings = settings();
    let mut backend = fresh(&settings);
    assert_eq!(backend.view().volume, 80);
    backend.command(Command::ChangeVolume(30));
    assert_eq!(backend.view().volume, 100);
    // Leveling is off until it is asked for.
    assert!(!backend.view().normalize);
    assert!(backend.io().commands.contains(&json!(["set_property", "af", ""])));
    backend.command(Command::SetNormalize(true));
    assert_eq!(backend.io().commands.last(), Some(&json!(["set_property", "af", NORMALIZE])));
    let later = backend_view(&settings);
    assert_eq!((later.volume, later.normalize), (100, true));
    backend.command(Command::SetNormalize(false));
    assert_eq!(backend.io().commands.last(), Some(&json!(["set_property", "af", ""])));
    assert!(!backend_view(&settings).normalize);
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
    let mut backend = seeded(&settings(), &mix(5));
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
    let mut backend = seeded(&settings(), &mix(5));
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
fn queue_covers_are_small_and_only_for_an_open_window() {
    let cover = |side| Some(Arc::new(Cover { side, rgba: vec![0; (side * side * 4) as usize] }));
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.handle(Message::Cover("m1".into(), cover(180)));
    assert!(backend.view().row_covers.is_empty());
    backend.command(Command::RowCovers(true));
    assert_eq!(backend.view().row_covers["m1"].side, 96); // from the one it had
    assert_eq!(backend.io().covers, ["m0", "m1", "m2", "m3", "m4", "s"]); // each asked for once
    backend.handle(Message::Cover("m4".into(), cover(180)));
    assert_eq!(backend.view().row_covers["m4"].side, 96);
    assert!(!backend.covers.contains_key("m4")); // too far ahead to keep whole
    backend.command(Command::RemoveQueued("m4".into(), 3));
    assert!(!backend.view().row_covers.contains_key("m4"));
    backend.command(Command::RowCovers(false));
    assert!(backend.view().row_covers.is_empty());
}

#[test]
fn a_queue_cover_that_fails_is_not_asked_for_again_while_the_window_is_open() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.command(Command::RowCovers(true));
    backend.handle(Message::Cover("m4".into(), None));
    backend.command(Command::RemoveQueued("s".into(), 4));
    backend.command(Command::RowCovers(true));
    let asked = |backend: &mut Backend<FakeIo>| backend.io().covers.iter().filter(|id| *id == "m4").count();
    assert_eq!(asked(&mut backend), 1);
    assert!(!backend.view().row_covers.contains_key("m4"));
    backend.command(Command::RowCovers(false));
    backend.command(Command::RowCovers(true));
    assert_eq!(asked(&mut backend), 2);
}

#[test]
fn home_covers_come_and_go_with_the_window() {
    let cover = || Some(Arc::new(Cover { side: 180, rgba: vec![0; 180 * 180 * 4] }));
    let asked = |backend: &mut Backend<FakeIo>, id: &str| backend.io().covers.iter().filter(|c| *c == id).count();
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.set_likes(likes(&["h0", "h1", "h2", "h3", "h4", "h5", "h6", "h7", "m2"])); // h0 is one too many
    assert_eq!(asked(&mut backend, "h7"), 0);
    backend.command(Command::RowCovers(true));
    assert_eq!(["h0", "h1", "h7", "m2"].map(|id| asked(&mut backend, id)), [0, 1, 1, 1]);
    backend.handle(Message::Cover("h7".into(), cover()));
    assert_eq!(backend.view().row_covers["h7"].side, 96);
    assert!(!backend.covers.contains_key("h7")); // only a track about to play is kept whole

    // One that failed waits until Home opens again.
    backend.handle(Message::Cover("h6".into(), None));
    backend.command(Command::RemoveQueued("m4".into(), 3));
    assert_eq!(asked(&mut backend, "h6"), 1);
    backend.command(Command::OpenHome);
    assert_eq!(["h5", "h6", "h7"].map(|id| asked(&mut backend, id)), [1, 2, 1]);

    // A song that leaves Home takes its cover with it, and the one that comes gets its own.
    backend.command(Command::Unlike("h7".into()));
    assert!(!backend.view().row_covers.contains_key("h7"));
    assert_eq!(asked(&mut backend, "h0"), 1);
    backend.handle(Message::Cover("h6".into(), cover()));
    assert!(backend.view().row_covers.contains_key("h6"));
    backend.command(Command::RowCovers(false));
    assert!(backend.view().row_covers.is_empty());
}

#[test]
fn liked_covers_come_once_they_show_a_few_at_a_time() {
    let cover = || Some(Arc::new(Cover { side: 180, rgba: vec![0; 180 * 180 * 4] }));
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    let ids: Vec<String> = (0..40).map(|i| format!("h{i}")).collect();
    backend.set_likes(likes(&ids.iter().map(String::as_str).collect::<Vec<_>>()));
    backend.command(Command::RowCovers(true));
    let asked = |backend: &mut Backend<FakeIo>| backend.io().covers.iter().filter(|id| id.starts_with('h')).count();
    let under_way = |backend: &Backend<FakeIo>| backend.cover_requests.len();
    // Only Home's, before they show, and never more than so many under way.
    assert!(asked(&mut backend) <= HOME_SONGS);
    backend.command(Command::OpenLiked);
    assert_eq!(under_way(&backend), COVERS_AT_ONCE);
    // Each that comes, or fails, makes room for the next, until all are there.
    for i in 0..200 {
        let Some(id) = backend.cover_requests.iter().next().cloned() else { break };
        backend.handle(Message::Cover(id, if i % 5 == 0 { None } else { cover() }));
        assert!(under_way(&backend) <= COVERS_AT_ONCE);
    }
    assert_eq!((under_way(&backend), asked(&mut backend)), (0, 40));
    assert!(ids.iter().all(|id| backend.row_covers.contains_key(id) || backend.failed_covers.contains(id)));

    // Closing the window lets go of them all.
    backend.command(Command::RowCovers(false));
    assert!(backend.view().row_covers.is_empty());
}

#[test]
fn an_artists_top_songs_have_covers_while_the_card_is_open() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.command(Command::RowCovers(true));
    backend.command(Command::OpenArtist("UCa".into(), "Somebody".into()));
    let artist = Artist { songs: vec![Track::new("t0", "Top", "Somebody")], ..Artist::default() };
    backend.artist = Some(Arc::new(artist));
    backend.artist_changed();
    assert_eq!(backend.io().covers.last().map(String::as_str), Some("t0"));
    backend.handle(Message::Cover("t0".into(), Some(Arc::new(Cover { side: 1, rgba: vec![0; 4] }))));
    assert!(backend.view().row_covers.contains_key("t0"));
    backend.command(Command::CloseArtist);
    assert!(!backend.view().row_covers.contains_key("t0"));
}

#[test]
fn search_results_have_covers_until_the_search_is_closed() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.command(Command::RowCovers(true));
    backend.results = vec![Track::new("r0", "Found", "Somebody")];
    backend.update_row_covers();
    assert_eq!(backend.io().covers.last().map(String::as_str), Some("r0"));
    backend.handle(Message::Cover("r0".into(), Some(Arc::new(Cover { side: 1, rgba: vec![0; 4] }))));
    assert!(backend.view().row_covers.contains_key("r0"));
    backend.command(Command::ClearResults);
    assert!(!backend.view().row_covers.contains_key("r0"));
}

#[test]
fn queue_covers_go_with_their_radio() {
    let cover = || Some(Arc::new(Cover { side: 2, rgba: vec![0; 16] }));
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.command(Command::RowCovers(true));
    backend.handle(Message::Cover("m3".into(), cover()));
    let before = backend.view();
    assert!(Arc::ptr_eq(&before.row_covers, &backend.snapshot(&before, changed::POSITION).row_covers));
    backend.take_changes();
    backend.command(Command::Submit("https://www.youtube.com/playlist?list=PL1".into())); // queues nothing yet
    assert!(backend.take_changes() & changed::ROW_COVERS != 0);
    assert!(backend.view().row_covers.is_empty());
    // One still on its way then comes for nothing.
    backend.handle(Message::Cover("m4".into(), cover()));
    assert_eq!(backend.take_changes() & changed::ROW_COVERS, 0);
    assert!(backend.view().row_covers.is_empty() && !backend.covers.contains_key("m4"));
}

#[test]
fn a_queue_cover_that_comes_once_the_window_has_gone_changes_nothing() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.command(Command::RowCovers(true));
    backend.command(Command::RowCovers(false));
    backend.take_changes();
    backend.handle(Message::Cover("m4".into(), Some(Arc::new(Cover { side: 2, rgba: vec![0; 16] }))));
    assert_eq!(backend.take_changes(), 0);
    assert!(backend.view().row_covers.is_empty() && !backend.covers.contains_key("m4"));
}

#[test]
fn a_cover_that_comes_just_after_a_skip_is_there_for_previous() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.command(Command::Next);
    backend.handle(Message::Cover("m0".into(), Some(Arc::new(Cover { side: 180, rgba: vec![0; 180 * 180 * 4] }))));
    backend.command(Command::Previous);
    assert!(backend.view().cover.is_some_and(|(id, cover)| id == "m0" && cover.side == 180));
    assert_eq!(backend.io().covers.iter().filter(|id| *id == "m0").count(), 1);
}

#[test]
fn the_demos_cover_is_every_queued_songs() {
    for given in [true, false] {
        let mut backend = fresh(&settings());
        backend.demo(given.then(|| Arc::new(Cover { side: 180, rgba: vec![0; 180 * 180 * 4] })));
        backend.command(Command::RowCovers(true));
        let view = backend.view();
        let songs: HashSet<&str> = ids(&view.upcoming).into_iter().chain(ids(&view.most_played)).collect();
        assert_eq!(view.row_covers.len(), if given { songs.len() } else { 0 });
        assert!(view.row_covers.values().all(|cover| cover.side == 96));
        assert!(backend.io().covers.is_empty());
    }
}

#[test]
fn the_demo_has_songs_for_home() {
    let mut backend = fresh(&settings());
    backend.demo(None);
    let view = backend.view();
    assert!(view.likes.len() > HOME_SONGS);
    assert_eq!(view.most_played.len(), HOME_SONGS);
    assert_ne!(view.most_played[..], view.likes[..HOME_SONGS]);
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
    let mut backend = seeded(&settings, &[track("a", "A", "B"), track("b", "B", "B")]);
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
    let mut backend = seeded(&settings(), &mix(5));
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
    backend.plays_at(1.0);
    assert!(backend.error().is_empty());
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    // Neither its link nor its page plays: yt-dlp is asked what it is before it is skipped.
    backend.resolved_output(false, Vec::new(), b"ERROR: [youtube] m4: Video unavailable\n".to_vec());
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    assert!(backend.error().starts_with("Couldn't play"));
}

#[test]
fn an_out_of_date_yt_dlp_of_drift_s_own_updates_itself() {
    let mut backend = seeded(&settings(), &mix(3));
    backend.io().own_ytdlp = true;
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
    backend.plays_at(1.0);
    assert_eq!(backend.io().ytdlp_updates, 1);
}

#[test]
fn the_latest_yt_dlp_failing_is_said_to_be() {
    let mut backend = seeded(&settings(), &mix(3));
    backend.io().own_ytdlp = true;
    backend.command(Command::TogglePause);
    let stderr = b"ERROR: [youtube] m0: The page needs to be reloaded.\n";
    backend.resolved_output(false, Vec::new(), stderr.to_vec());
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::UpToDate));
    assert_eq!(backend.view().status, "Loading…");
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

/// Drift's own yt-dlp is out of date, and updating it fails: "m0" goes to mpv's watch page.
fn own_ytdlp_update_failed() -> Backend<FakeIo> {
    let mut backend = seeded(&settings(), &mix(4));
    backend.io().own_ytdlp = true;
    backend.command(Command::TogglePause);
    let stderr = b"ERROR: [youtube] m0: The page needs to be reloaded.\n";
    backend.resolved_output(false, Vec::new(), stderr.to_vec());
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::Failed("no network".into())));
    backend.resolved_output(false, Vec::new(), stderr.to_vec());
    assert_eq!(backend.io().ytdlp_updates, 1);
    backend
}

#[test]
fn drift_s_own_yt_dlp_it_couldn_t_update_names_no_command() {
    let backend = own_ytdlp_update_failed();
    // Its -U would put the single file in the folder: N tries Drift's own update again instead.
    assert_eq!(
        backend.error(),
        "yt-dlp seems out of date: YouTube won't play with it (The page needs to be reloaded.). Drift couldn't \
         update it; press N to try again."
    );
    assert!(!backend.error().contains("-U"));
}

#[test]
fn n_tries_the_update_drift_couldn_t_make_again_at_once() {
    let mut backend = own_ytdlp_update_failed();
    backend.command(Command::Next);
    // No hour has passed, but N asked for it.
    backend.resolved_output(false, Vec::new(), b"ERROR: [youtube] m1: The page needs to be reloaded.\n".to_vec());
    assert_eq!(backend.io().resolves.last().map(String::as_str), Some("m1"));
    assert_eq!(backend.io().ytdlp_updates, 2);
    assert_eq!(backend.view().status, "Updating yt-dlp…");
}

#[test]
fn the_update_drift_couldn_t_make_waits_for_n() {
    let mut backend = own_ytdlp_update_failed();
    // The watch page fails as well and the radio moves on by itself: no update until the hour is up.
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    backend.resolved_output(false, Vec::new(), b"ERROR: [youtube] m1: The page needs to be reloaded.\n".to_vec());
    assert_eq!(backend.io().resolves.last().map(String::as_str), Some("m1"));
    assert_eq!(backend.io().ytdlp_updates, 1);
}

#[test]
fn a_yt_dlp_just_updated_that_still_fails_is_the_latest_one() {
    let mut backend = seeded(&settings(), &mix(3));
    backend.io().own_ytdlp = true;
    backend.command(Command::TogglePause);
    let stderr = b"ERROR: [youtube] m0: The page needs to be reloaded.\n";
    backend.resolved_output(false, Vec::new(), stderr.to_vec());
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::Updated("2026.12.06".into())));
    backend.resolved_output(false, Vec::new(), stderr.to_vec());
    assert_eq!(backend.io().ytdlp_updates, 1);
    assert_eq!(
        backend.error(),
        "YouTube won't play with yt-dlp, though it is the latest one (The page needs to be reloaded.). A fix usually \
         comes within days, and Drift updates yt-dlp then."
    );
}

#[test]
fn drift_s_own_yt_dlp_is_updated_once_a_day_between_resolves() {
    let mut backend = seeded(&settings(), &mix(6));
    backend.io().own_ytdlp = true;
    backend.command(Command::TogglePause);
    backend.found("m0", false);
    // The yt-dlp finding the next tracks' links runs first; the update waits for it to end.
    backend.plays_at(1.0);
    for i in 1..=LINKS_AHEAD {
        backend.found(&format!("m{i}"), false);
    }
    backend.plays_at(2.0);
    assert_eq!(backend.io().ytdlp_updates, 0);
    backend.links_run_ends();
    backend.plays_at(3.0);
    assert_eq!(backend.io().ytdlp_updates, 1);
    // The old one goes on finding links while the new one is downloaded, which waits for it to end.
    for _ in 0..3 {
        backend.command(Command::Next);
    }
    assert_eq!(backend.link_runs().len(), 2);
    backend.handle(Message::YtdlpDownloaded("2026.12.06".into()));
    assert!(backend.io().ytdlp_installs.is_empty());
    backend.finds_the_rest();
    assert_eq!(backend.io().ytdlp_installs, ["2026.12.06"]);
    // No yt-dlp starts while it is replaced.
    backend.radio().push_back(track("x", "X", "C"));
    for _ in 0..3 {
        backend.command(Command::Next);
    }
    assert_eq!(backend.link_runs().len(), 2);
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::Updated("2026.12.06".into())));
    assert_eq!(backend.link_runs().len(), 3);
    backend.plays_at(4.0);
    assert_eq!((backend.io().ytdlp_updates, backend.io().ytdlp_installs.len()), (1, 1));
}

#[test]
fn direct_links_need_no_yt_dlp_and_do_not_wait_for_its_update() {
    let mut backend = direct(&settings(), &mix(4));
    backend.radio().push_back(track("x", "X", "C"));
    backend.io().own_ytdlp = true;
    backend.command(Command::TogglePause);
    backend.direct_found("m0", false);
    // YouTube's player has nothing for "m1", and yt-dlp is out of date.
    backend.direct_found("m2", false);
    backend.command(Command::Next);
    backend.resolved_output(false, Vec::new(), b"ERROR: [youtube] m1: The page needs to be reloaded.\n".to_vec());
    assert_eq!((backend.io().ytdlp_updates, backend.status()), (1, "Updating yt-dlp…"));
    // "m1" waits for the new one, the songs after it get their links meanwhile.
    let (links, resolves) = (backend.link_runs().len(), backend.io().resolves.len());
    assert_eq!(backend.direct_runs().last().unwrap()[..2], ["m3", "x"]);
    backend.direct_found("m3", false);
    backend.direct_found("x", false);
    backend.handle(Message::YtdlpDownloaded("2026.12.06".into()));
    // A direct run keeps nothing from moving yt-dlp's folder.
    assert_eq!(backend.io().ytdlp_installs, ["2026.12.06"]);
    backend.command(Command::Next);
    assert_eq!(backend.io().loads.last().unwrap(), "https://direct/m2");
    // Nor does direct rest while there is no yt-dlp to find the links instead, and its misses don't count.
    let rest = Some(backend.io.now() + Duration::from_secs(60));
    backend.direct_rest = rest;
    let runs = backend.direct_runs().len();
    for id in ["y1", "y2", "y3", "y4"] {
        backend.radio().push_back(track(id, id, "C"));
    }
    while backend.current().id != "y4" {
        backend.direct_ends();
        backend.command(Command::Next);
    }
    assert!(backend.direct_runs().len() > runs + 1);
    assert_eq!((backend.direct_misses, backend.direct_rest), (0, rest));
    assert_eq!((backend.link_runs().len(), backend.io().resolves.len()), (links, resolves));
}

#[test]
fn a_network_lost_during_a_yt_dlp_update_is_waited_out() {
    let mut backend = direct(&settings(), &mix(5));
    backend.io().own_ytdlp = true;
    backend.command(Command::TogglePause);
    for id in ["m0", "m2", "m3"] {
        backend.direct_found(id, false);
    }
    backend.direct_ends();
    backend.handle(Message::Mpv(mpv::Event::Duration(240.0)));
    backend.plays_at(30.0);
    // "m1" needs a newer yt-dlp, and the network goes while that is on its way.
    backend.resolved_output(false, Vec::new(), b"ERROR: [youtube] m1: The page needs to be reloaded.\n".to_vec());
    let runs = backend.direct_runs().len();
    backend.handle(Message::Mpv(mpv::Event::Ended { error: false }));
    for (round, waits) in [(1, vec![5]), (2, vec![5, 10])] {
        assert_eq!((backend.direct_runs().len(), backend.direct_runs().last().unwrap()[0]), (runs + round, "m0"));
        backend.direct_ends();
        assert_eq!((backend.waits(), backend.resolving.is_none()), (waits, true));
        backend.wait_is_over();
    }
    assert_eq!(backend.direct_runs().len(), runs + 3);
    backend.direct_found("m0", false);
    assert_eq!(backend.io().loads.last().unwrap(), "https://direct/m0");
    assert_eq!(backend.resume_at, 30);

    // N asks for a song the player missed before at once.
    backend.direct_ends();
    backend.command(Command::Next);
    assert_eq!((backend.direct_runs().last().unwrap()[0], backend.resolving.is_some()), ("m1", true));
    // The new yt-dlp looks for what the player missed as soon as it is there.
    backend.direct_ends();
    assert!(backend.look_again.is_some());
    backend.handle(Message::YtdlpDownloaded("2026.12.06".into()));
    assert_eq!(backend.io().ytdlp_installs, ["2026.12.06"]);
    assert_eq!(backend.io().resolves, ["m1"]);
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::Updated("2026.12.06".into())));
    assert_eq!(backend.io().resolves, ["m1", "m1"]);
}

#[test]
fn an_answer_from_before_a_yt_dlp_update_says_nothing_of_the_network_after_it() {
    let mut backend = direct(&settings(), &mix(4));
    backend.io().own_ytdlp = true;
    backend.command(Command::TogglePause);
    backend.direct_ends();
    backend.links_run_unreachable();
    backend.wait_is_over();
    // The next song has a link, and "m0" needs a newer yt-dlp.
    backend.direct_found("m1", false);
    backend.direct_ends();
    backend.resolved_output(false, Vec::new(), b"ERROR: [youtube] m0: The page needs to be reloaded.\n".to_vec());
    assert!(backend.ytdlp_awaited);
    // The network goes again before that is there.
    backend.direct_ends();
    let resolves = backend.io().resolves.len();
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::Failed("no network".into())));
    assert_eq!((backend.io().resolves.len(), backend.io().resolves[resolves].as_str()), (resolves + 1, "m0"));
    backend.resolved_output(false, Vec::new(), NO_NETWORK.into());
    assert_eq!((backend.current().id.as_str(), backend.error()), ("m0", UNREACHABLE));
    assert!(backend.awaiting_stream && backend.look_again.is_some());
    assert!(backend.io().loads.is_empty());
}

#[test]
fn a_track_waits_out_two_drops_in_a_row_during_a_yt_dlp_update() {
    let mut backend = direct(&settings(), &mix(4));
    backend.io().own_ytdlp = true;
    backend.command(Command::TogglePause);
    for id in ["m0", "m1", "m2", "m3"] {
        backend.direct_found(id, false);
    }
    backend.direct_ends();
    backend.handle(Message::Mpv(mpv::Event::Duration(240.0)));
    backend.plays_at(100.0);
    assert!(backend.update_ytdlp(YTDLP_RECHECK, true));
    for second in [100, 105] {
        backend.plays_at(second as f64);
        backend.handle(Message::Mpv(mpv::Event::Ended { error: false }));
        backend.direct_ends();
        backend.wait_is_over();
        backend.direct_found("m0", false);
        assert_eq!((backend.current().id.as_str(), backend.resume_at), ("m0", second));
        backend.plays_at(0.0);
        backend.plays_at(second as f64);
    }
}

#[test]
fn links_refused_while_yt_dlp_is_replaced_are_asked_for_after_a_pause() {
    let mut backend = direct(&settings(), &mix(1));
    backend.ytdlp_stage = YtdlpStage::Installing;
    backend.command(Command::TogglePause);
    for waits in [vec![5], vec![5, 5]] {
        let runs = backend.direct_runs().len();
        while backend.resolving.is_some() && backend.direct_runs().len() < runs + 10 {
            let token = backend.io().direct_runs.last().unwrap().0;
            backend.direct_found("m0", true);
            backend.handle(Message::DirectEnded(token));
        }
        assert_eq!((backend.waits(), backend.resolving.is_none()), (waits, true));
        backend.wait_is_over();
    }
}

#[test]
fn a_new_yt_dlp_waits_for_a_page_opened_while_paused() {
    let mut backend = playing();
    backend.io().own_ytdlp = true;
    backend.finds_the_rest();
    backend.plays_at(6.0);
    backend.handle(Message::Mpv(mpv::Event::Paused(true)));
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    backend.handle(Message::YtdlpDownloaded("2026.12.06".into()));
    backend.starts();
    assert!(backend.io().ytdlp_installs.is_empty());
    // Its length is there before it plays.
    backend.handle(Message::Mpv(mpv::Event::Duration(240.0)));
    assert_eq!(backend.io().ytdlp_installs, ["2026.12.06"]);
}

#[test]
fn a_new_yt_dlp_waits_for_mpv_s_own_run_and_keeps_tracks_off_the_page() {
    let mut backend = playing();
    backend.io().own_ytdlp = true;
    backend.finds_the_rest();
    backend.plays_at(6.0);
    assert_eq!(backend.io().ytdlp_updates, 1);
    // The link goes bad, and mpv looks for another with a yt-dlp of its own, which it starts after the file.
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    backend.handle(Message::YtdlpDownloaded("2026.12.06".into()));
    backend.starts();
    assert!(backend.io().ytdlp_installs.is_empty());
    backend.plays_at(0.0);
    assert_eq!(backend.io().ytdlp_installs, ["2026.12.06"]);
    // While it is replaced, the next one whose link is bad waits for the new one.
    backend.command(Command::Next);
    let loads = backend.io().loads.len();
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    assert_eq!((backend.io().loads.len(), backend.current().id.as_str()), (loads, "b"));
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::Updated("2026.12.06".into())));
    backend.found("b", false);
    assert_eq!((backend.io().loads.len(), backend.current().id.as_str()), (loads + 1, "b"));
}

#[test]
fn a_video_s_own_trouble_is_no_reason_to_update() {
    let mut backend = seeded(&settings(), &mix(3));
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
    let mut backend = seeded(&settings, &mix(3));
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
    let mut backend = seeded(&settings(), &mix(5));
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
    let mut backend = seeded(&settings(), &mix(5));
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
    let mut backend = seeded(&settings(), &mix(5));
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
    let mut backend = seeded(&settings(), &mix(5));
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
    let mut backend = seeded(&settings(), &mix(5));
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
    let mut backend = seeded(&settings(), &[track("a", "A", "C"), track("b", "B", "C")]);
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
    settings.lock().set("normalize", true);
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
    backend.plays_at(1.0);
    assert_eq!(backend.io().ytdlp_updates, 0);
    let token = backend.io().fetches[0].0;
    backend.handle(Message::Fetched(token, playlist_of_one()));
    backend.resolved(Some("https://stream/p1"));
    backend.plays_at(2.0);
    assert_eq!(backend.io().ytdlp_updates, 1);
}

#[test]
fn a_playlist_waits_for_the_yt_dlp_update() {
    let mut backend = resumed_playlist();
    let token = backend.io().fetches[0].0;
    backend.handle(Message::Fetched(token, playlist_of_one()));
    backend.resolved(Some("https://stream/a"));
    backend.resolved(Some("https://stream/p1"));
    backend.plays_at(1.0);
    assert_eq!(backend.io().ytdlp_updates, 1);
    backend.links_run_ends();
    backend.handle(Message::YtdlpDownloaded("2026.12.06".into()));
    assert_eq!(backend.io().ytdlp_installs.len(), 1);
    backend.command(Command::Submit("https://music.youtube.com/playlist?list=PLy".into()));
    assert_eq!(backend.status(), "Loading playlist…");
    assert_eq!(backend.io().fetches.len(), 1);
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::Updated("2026.12.06".into())));
    assert_eq!(backend.status(), "Loading playlist…");
    assert_eq!(backend.io().fetches.len(), 2);
    let (token, url) = backend.io().fetches[1].clone();
    assert_eq!(url, "https://music.youtube.com/playlist?list=PLy");
    backend.handle(Message::Fetched(token, playlist_of_one()));
    assert_eq!(backend.current().id, "p1");
}

#[test]
fn a_playlist_does_not_wait_for_a_yt_dlp_to_download() {
    let mut backend = resumed_playlist();
    backend.fetched(playlist_of_one());
    backend.resolved(Some("https://stream/a"));
    backend.resolved(Some("https://stream/p1"));
    backend.plays_at(1.0);
    assert_eq!(backend.io().ytdlp_updates, 1);
    backend.command(Command::Submit("https://music.youtube.com/playlist?list=PLy".into()));
    assert_eq!(backend.io().fetches.len(), 2);
    // Downloaded, the new one lets it finish. Not even needed, it doesn't start the playlist over.
    backend.links_run_ends();
    backend.handle(Message::YtdlpDownloaded("2026.12.06".into()));
    assert!(backend.io().ytdlp_installs.is_empty());
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::UpToDate));
    assert_eq!((backend.io().fetches.len(), backend.io().killed_fetches), (2, 0));
    backend.fetched(playlist_of_one());
    assert_eq!(backend.current().id, "p1");
}

#[test]
fn a_playlist_waiting_for_a_new_yt_dlp_has_it_installed() {
    // Paused, and with no link to look for, nothing else would.
    let mut backend = playing();
    backend.io().own_ytdlp = true;
    backend.finds_the_rest();
    backend.plays_at(6.0);
    backend.handle(Message::Mpv(mpv::Event::Paused(true)));
    backend.command(Command::Submit(PLAYLIST.into()));
    backend.handle(Message::YtdlpDownloaded("2026.12.06".into()));
    assert!(backend.io().ytdlp_installs.is_empty());
    backend.handle(Message::Command(Command::Submit("https://music.youtube.com/playlist?list=PLz".into())));
    assert_eq!((backend.io().fetches.len(), backend.io().ytdlp_installs.len()), (1, 1));
    backend.handle(Message::YtdlpUpdated(tools::YtdlpUpdate::Updated("2026.12.06".into())));
    assert_eq!(backend.io().fetches.len(), 2);

    // Nor once the track has ended, and the playlist that was listed can't be loaded.
    let mut backend = resumed_playlist();
    backend.found("a", false);
    backend.links_run_ends();
    backend.fetched(failure("ERROR: [youtube:tab] PLx: The playlist does not exist."));
    backend.plays_at(5.0);
    backend.command(Command::Next);
    backend.handle(Message::YtdlpDownloaded("2026.12.06".into()));
    backend.handle(Message::Mpv(mpv::Event::Ended { error: false }));
    assert!(backend.io().ytdlp_installs.is_empty());
    backend.fetched(failure("ERROR: [youtube:tab] PLx: The playlist does not exist."));
    assert_eq!(backend.io().ytdlp_installs, ["2026.12.06"]);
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

const PLAYLIST: &str = "https://music.youtube.com/playlist?list=PLy";

/// "a" playing from its stream, "b" to "g" after it, enough not to look for more.
fn playing() -> Backend<FakeIo> {
    let mut backend = fresh(&settings());
    let seed = track("s", "Seed", "A");
    backend.set_seeds(vec![seed.clone()]);
    // A mix gives four songs at most.
    backend.add_radio(&seed, &["a", "b", "c", "d"].map(|id| track(id, id, "X")));
    backend.add_radio(&seed, &["e", "f", "g"].map(|id| track(id, id, "X")));
    backend.command(Command::TogglePause);
    backend.found("a", false);
    backend.plays_at(5.0);
    backend
}

impl Backend<FakeIo> {
    /// The last playlist's yt-dlp ends.
    fn fetched(&mut self, outcome: Outcome) {
        let token = self.io.fetches.last().expect("a playlist's run").0;
        self.handle(Message::Fetched(token, outcome));
    }
}

fn failure(stderr: &str) -> Outcome {
    Outcome::Finished { success: false, stdout: Vec::new(), stderr: stderr.as_bytes().to_vec() }
}

fn offline() -> Outcome {
    failure("ERROR: [youtube:tab] PLy: Unable to download API page (caused by TransportError('no network'))")
}

#[test]
fn a_playlist_that_fails_to_load_leaves_the_radio_as_it_was() {
    let mut backend = playing();
    backend.settings.lock().set("playlistUrl", "https://old/?list=PLx");
    backend.playlist_url = "https://old/?list=PLx".into();
    backend.command(Command::Submit(PLAYLIST.into()));
    assert!(backend.queue().is_empty());
    backend.fetched(failure("ERROR: [youtube:tab] PLy: The playlist does not exist."));
    assert!(backend.error().contains("does not exist"));
    assert_eq!(ids(&backend.queue()), ["b", "c", "d", "e", "f", "g"]);
    assert_eq!(backend.current().id, "a");
    assert_eq!(backend.view().playlist_url, "https://old/?list=PLx");
    assert_eq!(backend.settings.lock().string("playlistUrl"), "https://old/?list=PLx");
    assert!(backend.io().refills.is_empty());
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "b");

    // One that loads takes over, and is the one to start from next time.
    backend.command(Command::Submit(PLAYLIST.into()));
    backend.fetched(playlist_of_one());
    assert_eq!(backend.current().id, "p1");
    assert_eq!(backend.settings.lock().string("playlistUrl"), PLAYLIST);
    assert!(backend.kept.is_none());
}

#[test]
fn the_radio_goes_on_though_its_track_ended_while_a_playlist_failed() {
    let mut backend = playing();
    backend.command(Command::Submit(PLAYLIST.into()));
    backend.handle(Message::Mpv(mpv::Event::Ended { error: false }));
    assert_eq!(backend.current().id, "a");
    backend.fetched(offline());
    assert_eq!(backend.current().id, "b");
    assert_eq!(ids(&backend.queue()), ["c", "d", "e", "f", "g"]);
}

#[test]
fn a_mix_being_looked_up_is_asked_for_again_after_a_failed_playlist() {
    let mut backend = playing();
    backend.command(Command::Next);
    backend.command(Command::Next);
    let mix = backend.io().posts.last().unwrap().1.clone();
    let queue = backend.queue();
    backend.command(Command::Submit(PLAYLIST.into()));
    backend.fetched(offline());
    assert_eq!(backend.io().posts.len(), 2);
    assert_eq!(backend.io().posts[1].1, mix);
    assert_eq!(backend.queue(), queue);
}

#[test]
fn a_song_s_radio_goes_on_after_a_failed_playlist() {
    let mut backend = playing();
    backend.command(Command::PlayId("e".into()));
    let mix = backend.io().posts.last().unwrap().1.clone();
    backend.command(Command::Pause);
    backend.command(Command::Submit(PLAYLIST.into()));
    assert!(!backend.view().chain);
    backend.fetched(offline());
    assert!(backend.view().chain);
    assert_eq!(backend.io().posts.last().unwrap().1, mix);
    // Moving on plays, and the window hears of it.
    backend.take_changes();
    backend.radio.push_back(track("f", "F", "X"));
    backend.command(Command::Next);
    assert!(backend.playing());
    assert_ne!(backend.take_changes() & changed::PLAYING, 0);
}

#[test]
fn a_genre_that_fails_to_load_leaves_the_radio_as_it_was() {
    let mut backend = playing();
    backend.command(Command::PlayQuery("phonk".into()));
    // A second one started meanwhile doesn't lose the way back.
    backend.command(Command::PlayQuery("techno".into()));
    backend.command(Command::Dislike);
    backend.fail_last();
    assert!(backend.error().contains("Techno"));
    assert!(backend.genre().is_empty());
    // "a", disliked while it loaded, stays disliked, and makes way for the next.
    assert_eq!(backend.settings.lock().strings("disliked"), ["a"]);
    assert!(backend.radio().is_disliked("a"));
    assert_eq!(backend.current().id, "b");
    assert_eq!(backend.queue()[0].id, "c");
}

#[test]
fn a_song_disliked_while_a_playlist_loads_leaves_the_radio_put_back() {
    let mut backend = playing();
    backend.radio().insert_at(1, track("a", "a", "X"));
    backend.command(Command::Submit(PLAYLIST.into()));
    backend.command(Command::Dislike);
    backend.fetched(offline());
    assert_eq!(backend.current().id, "b");
    assert_eq!(ids(&backend.queue()), ["c", "d", "e", "f", "g"]);
}

#[test]
fn undo_after_x_works_while_a_playlist_loads_and_after_it_failed() {
    for fails_first in [false, true] {
        let mut backend = playing();
        backend.command(Command::Submit(PLAYLIST.into()));
        backend.command(Command::Dislike);
        if fails_first {
            backend.fetched(offline());
            backend.command(Command::Undo);
        } else {
            backend.command(Command::Undo);
            assert_eq!(backend.status(), "Loading playlist…"); // it still is
            assert!(backend.queue().is_empty());
            backend.fetched(offline());
        }
        assert_eq!(backend.current().id, "a");
        // Only the radio that went on without it had it stop.
        assert_eq!(backend.io().loads.len(), 1 + usize::from(fails_first));
        assert_eq!(ids(&backend.queue()), ["b", "c", "d", "e", "f", "g"]);
        assert!(!backend.radio().is_disliked("a"));
        assert!(backend.settings.lock().strings("disliked").is_empty());
    }
}

#[test]
fn n_while_a_playlist_loads_goes_on_as_soon_as_it_can() {
    // At launch, where the track before plays on once the playlist has loaded.
    let mut backend = resumed_playlist();
    backend.found("a", false);
    backend.plays_at(5.0);
    backend.command(Command::Next);
    assert_eq!((backend.current().id.as_str(), backend.status()), ("a", "Finding the next track…"));
    backend.fetched(playlist_of_one());
    assert_eq!((backend.current().id.as_str(), backend.status()), ("p1", "Loading…"));

    // One that can't be loaded gives way to the radio before, which goes on to its next song.
    let mut backend = playing();
    backend.command(Command::Submit(PLAYLIST.into()));
    backend.command(Command::Next);
    assert_eq!((backend.current().id.as_str(), backend.status()), ("a", "Loading playlist…"));
    backend.fetched(offline());
    assert_eq!(backend.current().id, "b");

    // A genre is no different.
    let mut backend = playing();
    backend.command(Command::PlayQuery("phonk".into()));
    backend.command(Command::Next);
    backend.fail_last();
    assert_eq!(backend.current().id, "b");
}

#[test]
fn n_after_p_while_a_playlist_loads_comes_back() {
    let mut backend = playing();
    backend.command(Command::Next);
    backend.command(Command::Submit(PLAYLIST.into()));
    backend.command(Command::Previous);
    assert_eq!(backend.current().id, "a");
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "b");
    assert!(!backend.waiting);
}

/// What yt-dlp says with no network, when it asks to be updated as well.
const NO_NETWORK: &str = "ERROR: [youtube] a: Unable to download API page: ('Unable to connect to proxy') (caused by \
                          ProxyError('no route')); please report this issue. Confirm you are on the latest version \
                          using  yt-dlp -U";

impl Backend<FakeIo> {
    /// The last quick run ends without having reached YouTube.
    fn links_run_unreachable(&mut self) {
        let token = self.io.link_runs.last().expect("a links run").0;
        self.handle(Message::LinksEnded(token, failure(NO_NETWORK)));
    }

    /// The last wait for YouTube is over.
    fn wait_is_over(&mut self) {
        let token = self.io.looks_again.last().expect("a wait").0;
        self.handle(Message::LookAgain(token));
    }

    fn waits(&self) -> Vec<u64> {
        self.io.looks_again.iter().map(|(_, wait)| wait.as_secs()).collect()
    }
}

#[test]
fn a_track_waits_out_a_lost_network() {
    let mut backend = playing();
    backend.links_run_ends();
    backend.command(Command::Next);
    // "b" has no link, and neither YouTube nor yt-dlp's releases can be reached.
    backend.io().own_ytdlp = true;
    let runs = backend.link_runs().len() + backend.io().resolves.len();
    for wait in [5, 10, 15, 20, 25, 30, 30] {
        backend.resolved_output(false, Vec::new(), NO_NETWORK.into());
        assert_eq!(backend.waits().last(), Some(&wait));
        assert_eq!((backend.current().id.as_str(), backend.error()), ("b", UNREACHABLE));
        // Nothing starts before the wait is over, and one that is out of date changes nothing.
        backend.handle(Message::LookAgain(0));
        assert!(backend.resolving.is_none());
        backend.wait_is_over();
        assert!(backend.resolving.is_some());
    }
    assert!(backend.link_runs().len() + backend.io().resolves.len() > runs);
    assert_eq!((backend.io().ytdlp_updates, backend.io().loads.len()), (0, 1));
    // Paused meanwhile, it waits for Play once the network is back.
    backend.command(Command::Pause);
    backend.found("b", false);
    assert_eq!(backend.io().loads.last().unwrap(), "https://stream/b");
    assert!(backend.io().loaded_paused && backend.error().is_empty());
    assert_eq!(backend.unreached, 0);
}

#[test]
fn a_quick_run_that_reached_nothing_is_not_followed_by_a_slower_one() {
    let mut backend = playing();
    let resolves = backend.io().resolves.len();
    backend.links_run_unreachable();
    assert_eq!((backend.waits(), backend.io().resolves.len()), (vec![5], resolves));
    // "a" plays on, so there is nothing to say yet.
    assert!(backend.error().is_empty());
    // The next track is looked for at once, whatever is left of the wait.
    let runs = backend.link_runs().len();
    backend.command(Command::Next);
    assert_eq!(backend.link_runs().len(), runs + 1);
    backend.links_run_unreachable();
    assert_eq!((backend.current().id.as_str(), backend.error()), ("b", UNREACHABLE));
    // N tries the one after it.
    backend.command(Command::Next);
    assert_eq!((backend.current().id.as_str(), backend.error()), ("c", ""));
    assert_eq!(backend.link_runs().len(), runs + 2);
}

#[test]
fn a_track_only_yt_dlp_cannot_reach_does_not_hold_the_radio_up() {
    // YouTube's player answers, but yt-dlp never gets through, and this one track needs it.
    let mut backend = direct(&settings(), &mix(4));
    backend.io().own_ytdlp = true;
    backend.command(Command::TogglePause);
    backend.direct_found("m1", false);
    backend.direct_ends();
    backend.links_run_unreachable();
    assert_eq!((backend.current().id.as_str(), backend.error()), ("m0", UNREACHABLE));
    backend.wait_is_over();
    // It has the next one's link, and asks for it once more.
    assert_eq!(backend.direct_runs().last().unwrap()[..2], ["m0", "m1"]);
    backend.direct_found("m1", false);
    backend.direct_ends();
    backend.links_run_unreachable();
    // Its hint to update, as `ytdlp_outdated` knows it, is about the network, too.
    let hint = NO_NETWORK.replace("using  yt-dlp", "using yt-dlp");
    assert!(tools::ytdlp_outdated(hint.as_bytes()));
    backend.resolved_output(false, Vec::new(), hint.into());
    assert_eq!(backend.waits(), [5]);
    assert_eq!(backend.io().loads, [tools::watch_url("m0")]);
    assert_eq!(backend.io().ytdlp_updates, 0);
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    assert_eq!(backend.io().loads.last().unwrap(), "https://direct/m1");
    assert_eq!(backend.error(), "Couldn't play “Mix 0”, skipped it.");
}

#[test]
fn an_answer_about_any_song_up_next_says_the_network_is_there() {
    let failing = "ERROR: [youtube] m0: x (caused by <HTTPError 503: Service Unavailable>)\n";
    // The song after "m0" has no link either. A later one plays, its link had already, or "m1" is gone.
    for (later, m1) in [(true, "x (caused by <HTTPError 503: Service Unavailable>)"), (false, "Video unavailable")] {
        let mut backend = direct(&settings(), &mix(4));
        backend.command(Command::TogglePause);
        for round in 0..2 {
            assert_eq!(backend.direct_runs().last().unwrap()[..4], ["m0", "m1", "m2", "m3"]);
            if later {
                backend.direct_found("m2", false);
            }
            backend.direct_ends();
            assert_eq!(backend.link_runs().last().unwrap()[..2], ["m0", "m1"]);
            let token = backend.io().link_runs.last().unwrap().0;
            backend.handle(Message::LinksEnded(token, failure(&format!("{failing}ERROR: [youtube] m1: {m1}\n"))));
            if round == 0 {
                assert_eq!((backend.waits(), backend.error()), (vec![5], UNREACHABLE));
                backend.wait_is_over();
            }
        }
        backend.resolved_output(false, Vec::new(), failing.into());
        assert_eq!((backend.waits(), backend.io().loads.clone()), (vec![5], vec![tools::watch_url("m0")]));
    }
}

#[test]
fn one_track_youtube_fails_on_does_not_hold_a_signed_in_radio_up() {
    let settings = settings();
    settings.lock().set("cookies", "firefox");
    // An answer about the next track says so, be it a link or why there is none.
    for (found, stderr) in [(true, ""), (false, "ERROR: [youtube] m1: Video unavailable\n")] {
        let mut backend = seeded(&settings, &mix(3));
        backend.command(Command::TogglePause);
        let failing = b"ERROR: [youtube] m0: x (caused by <HTTPError 503: Service Unavailable>)\n";
        backend.resolved_output(false, Vec::new(), failing.to_vec());
        assert_eq!(backend.error(), UNREACHABLE);
        backend.wait_is_over();
        assert_eq!(backend.io().resolves, ["m0", "m1"]);
        let link = if found { b"https://stream/m1\n".to_vec() } else { Vec::new() };
        backend.resolved_output(found, link, stderr.into());
        if !found {
            // Once more, without the sign-in.
            backend.resolved_output(false, Vec::new(), stderr.into());
        }
        for _ in 0..2 {
            assert_eq!(backend.io().resolves.last().unwrap(), "m0");
            backend.resolved_output(false, Vec::new(), failing.to_vec());
        }
        assert_eq!((backend.waits(), backend.io().loads.len()), (vec![5], 1));
        backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
        assert_eq!(backend.current().id, "m1");
    }
}

#[test]
fn a_track_waits_out_every_outage_it_meets() {
    let ended = |error| Message::Mpv(mpv::Event::Ended { error });
    let mut backend = plays_at_of_240(100.0);
    for second in [100, 104, 180] {
        backend.plays_at(second as f64);
        backend.handle(ended(false));
        backend.resolved_output(false, Vec::new(), NO_NETWORK.into());
        assert_eq!((backend.current().id.as_str(), backend.error()), ("a", UNREACHABLE));
        backend.wait_is_over();
        backend.finds_the_rest();
        assert_eq!((backend.awaiting_stream, backend.resume_at), (false, second));
        backend.plays_at(0.0);
        backend.plays_at(second as f64);
    }
}

#[test]
fn a_lost_network_does_not_turn_direct_links_off() {
    let mut backend = direct(&settings(), &mix(4));
    backend.command(Command::TogglePause);
    assert_eq!(backend.direct_runs().len(), 1);
    // More videos missed than it takes to give up on them.
    backend.direct_ends();
    backend.links_run_unreachable();
    backend.wait_is_over();
    assert_eq!(backend.direct_runs().len(), 2);
    backend.direct_found("m0", false);
    assert_eq!(backend.io().loads, ["https://direct/m0"]);
}

#[test]
fn a_lost_network_says_nothing_of_the_sign_in() {
    let settings = settings();
    settings.lock().set("cookies", "firefox");
    let mut backend = seeded(&settings, &mix(3));
    backend.command(Command::TogglePause);
    backend.resolved_output(false, Vec::new(), NO_NETWORK.into());
    assert_eq!(backend.io().resolves, ["m0"]);
    backend.wait_is_over();
    // Lost only once the sign-in was left off for another try.
    backend.resolved_output(false, Vec::new(), b"ERROR: [youtube] m0: The page needs to be reloaded.\n".to_vec());
    assert_eq!(backend.io().cookies, "");
    backend.resolved_output(false, Vec::new(), NO_NETWORK.into());
    assert_eq!(backend.io().cookies, "firefox");
    assert_eq!((backend.current().id.as_str(), backend.error()), ("m0", UNREACHABLE));
}

#[test]
fn a_track_mpv_loses_with_the_network_goes_on_from_where_it_was() {
    let mut backend = playing();
    backend.links_run_ends();
    backend.plays_at(150.0);
    // Neither the link nor the page opens.
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    assert_eq!((backend.current().id.as_str(), backend.awaiting_stream), ("a", true));
    backend.resolved_output(false, Vec::new(), NO_NETWORK.into());
    assert_eq!((backend.current().id.as_str(), backend.error()), ("a", UNREACHABLE));
    backend.shutdown();
    assert_eq!(backend.settings.lock().int("last/position", 0), 150);
    backend.wait_is_over();
    backend.resolved(Some("https://stream/again"));
    assert_eq!(backend.io().loads.last().unwrap(), "https://stream/again");
    backend.plays_at(0.0);
    assert_eq!(backend.io().commands.last(), Some(&json!(["seek", 150, "absolute"])));
}

#[test]
fn a_track_that_plays_from_nothing_is_skipped() {
    let mut backend = playing();
    backend.links_run_ends();
    for _ in 0..2 {
        assert_eq!(backend.current().id, "a");
        backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
        backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
        if backend.awaiting_stream && backend.current().id == "a" {
            backend.resolved(Some("https://stream/other"));
        }
    }
    assert_eq!(backend.current().id, "b");
    assert!(backend.error().contains("skipped"));
}

/// "a" playing at this second of 240.
fn plays_at_of_240(second: f64) -> Backend<FakeIo> {
    let mut backend = playing();
    backend.links_run_ends();
    backend.handle(Message::Mpv(mpv::Event::Duration(240.0)));
    backend.plays_at(second);
    backend
}

#[test]
fn a_stream_cut_off_halfway_is_not_the_end() {
    let ended = || Message::Mpv(mpv::Event::Ended { error: false });
    let mut backend = plays_at_of_240(100.0);
    for second in [100, 150] {
        backend.handle(ended());
        assert_eq!((backend.current().id.as_str(), backend.awaiting_stream), ("a", true));
        // What mpv still says of the stream before is no end of the one to come.
        backend.handle(ended());
        backend.resolved(Some("https://stream/more"));
        backend.plays_at(0.0);
        assert_eq!(backend.io().commands.last(), Some(&json!(["seek", second, "absolute"])));
        backend.plays_at(second as f64);
        backend.plays_at(150.0);
    }
    // One that gets no further is over, whatever its length is said to be.
    backend.handle(ended());
    assert_eq!(backend.current().id, "b");

    // Not so where the user went back to since.
    let mut backend = plays_at_of_240(200.0);
    backend.handle(ended());
    backend.resolved(Some("https://stream/more"));
    backend.plays_at(0.0);
    backend.command(Command::SeekTo(30));
    backend.plays_at(30.0);
    backend.plays_at(90.0);
    backend.io().elapsed += SEEK_SETTLES;
    backend.plays_at(90.0);
    backend.handle(ended());
    assert_eq!((backend.current().id.as_str(), backend.resume_at), ("a", 90));

    // One near its end is over, or of no known length.
    let mut backend = plays_at_of_240(231.0);
    backend.handle(ended());
    assert_eq!(backend.current().id, "b");
    let mut backend = plays_at_of_240(100.0);
    backend.handle(Message::Mpv(mpv::Event::Duration(0.0)));
    backend.handle(ended());
    assert_eq!(backend.current().id, "b");
}

#[test]
fn a_seek_to_the_end_ends_the_track() {
    let ended = || Message::Mpv(mpv::Event::Ended { error: false });
    for seeks in [vec![Command::SeekTo(239)], vec![Command::Seek(60); 3]] {
        // mpv ends the file before it says where the seek led, or says where it was once more.
        for stale in [false, true] {
            let mut backend = plays_at_of_240(60.0);
            seeks.iter().cloned().for_each(|seek| backend.command(seek));
            if stale {
                backend.handle(Message::Mpv(mpv::Event::Position(60.2)));
            }
            backend.handle(ended());
            assert_eq!(backend.current().id, "b");
        }
    }
    // A stream lost by a seek goes on from there, and one lost later from where it was by then.
    for (heard, second) in [(None, 120), (Some(120.0), 180), (Some(20.0), 180)] {
        let mut backend = plays_at_of_240(60.0);
        backend.command(Command::SeekTo(120));
        if let Some(heard) = heard {
            backend.handle(Message::Mpv(mpv::Event::Position(heard)));
            backend.io().elapsed += SEEK_SETTLES;
            backend.handle(Message::Mpv(mpv::Event::Position(180.0)));
        }
        backend.handle(ended());
        assert_eq!((backend.current().id.as_str(), backend.resume_at), ("a", second));
    }
}

#[test]
fn a_file_mpv_plays_ends_where_it_ends() {
    for error in [false, true] {
        let mut backend = fresh(&settings());
        backend.command(Command::PlayUrl("https://example.com/a.mp3".into()));
        backend.handle(Message::Mpv(mpv::Event::Duration(240.0)));
        backend.plays_at(100.0);
        backend.handle(Message::Mpv(mpv::Event::Ended { error }));
        assert!(backend.link_runs().is_empty() && !backend.awaiting_stream);
    }
}

impl Backend<FakeIo> {
    /// YouTube Music answers each mix asked for with these songs, until no other is, or this many were.
    fn answers_mixes(&mut self, songs: &[(&str, &str)], most: usize) -> usize {
        for asked in 0..most {
            if self.mix_request.is_none() {
                return asked;
            }
            self.answer_last(songs_of(songs));
        }
        most
    }
}

#[test]
fn a_song_whose_mix_is_itself_is_not_asked_about_without_end() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.found("a", false);
    backend.plays_at(1.0);
    assert!(backend.answers_mixes(&[("a", "Song")], 50) < 50);
    // With nothing else to play it plays again, each time after a handful of requests.
    for _ in 0..5 {
        assert_eq!(ids(&backend.queue()), ["a"]);
        backend.handle(Message::Mpv(mpv::Event::Ended { error: false }));
        assert_eq!(backend.current().id, "a");
        let mut asked = 0;
        while backend.queue().is_empty() {
            asked += backend.answers_mixes(&[("a", "Song")], 50);
            assert!(asked < 20, "asked {asked} times");
            backend.handle(Message::Refill);
        }
        asked += backend.answers_mixes(&[("a", "Song")], 50);
        assert!(asked < 20, "asked {asked} times");
        // It plays, so that is no error.
        assert!(backend.error().is_empty());
        backend.found("a", false);
    }
}

#[test]
fn a_song_s_radio_plays_what_it_played_once_there_is_nothing_new() {
    let songs = [("a", "Song"), ("b", "Second"), ("c", "Third")];
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    let mut played = Vec::new();
    for _ in 0..9 {
        assert!(backend.answers_mixes(&songs, 50) < 50);
        backend.handle(Message::Refill);
        assert!(backend.answers_mixes(&songs, 50) < 50);
        played.push(backend.current().id.clone());
        backend.command(Command::Next);
    }
    for id in ["a", "b", "c"] {
        assert!(played.iter().filter(|played| *played == id).count() > 1, "{played:?}");
    }
    assert!(played.windows(2).all(|two| two[0] != two[1]), "{played:?}");
}

#[test]
fn a_radio_of_disliked_songs_asks_ever_less_often() {
    for link in [false, true] {
        let settings = settings();
        settings.lock().set("disliked", vec!["a", "b", "p1"]);
        let mut backend = fresh(&settings);
        if link {
            backend.command(Command::Submit(PLAYLIST.into()));
            backend.fetched(playlist_of_one());
        } else {
            backend.set_seeds(vec![track("a", "A", "X")]);
            backend.chain = true;
            backend.set_mode();
            backend.radio().set_chain_seed(track("a", "A", "X"));
            backend.command(Command::TogglePause);
        }
        for refills in 1..=8 {
            assert!(backend.answers_mixes(&[("a", "A"), ("b", "B")], 50) < 50);
            assert_eq!(backend.io().refills.len(), refills);
            backend.handle(Message::Refill);
        }
        assert_eq!(backend.io().refills.last(), Some(&Duration::from_secs(30)));
        assert_eq!(backend.error(), "YouTube Music returned no tracks.");
        // N asks at once, and a mix with something to play ends it.
        backend.command(Command::Next);
        backend.answer_last(songs_of(&[("c", "C")]));
        assert_eq!((backend.current().id.as_str(), backend.error()), ("c", ""));
    }
}

#[test]
fn a_track_gone_back_to_while_a_playlist_failed_keeps_its_place() {
    let mut backend = playing();
    backend.command(Command::Next);
    backend.command(Command::Submit(PLAYLIST.into()));
    backend.command(Command::Previous);
    assert_eq!(backend.current().id, "a");
    backend.fetched(offline());
    assert_eq!(ids(&backend.queue()), ["b", "c", "d", "e", "f", "g"]);
}

#[test]
fn likes_given_while_a_playlist_failed_lead_the_liked_songs_radio() {
    let mut backend = fresh(&settings());
    backend.set_likes(likes(&["a", "b"]));
    backend.command(Command::PlayLikes);
    backend.command(Command::Submit(PLAYLIST.into()));
    backend.command(Command::Unlike("a".into()));
    backend.likes.add(track("c", "C", "X"));
    backend.fetched(offline());
    assert!(backend.view().likes_radio);
    assert_eq!(ids(backend.radio().seeds()), ["b", "c"]);
}

#[test]
fn a_playlist_resumed_offline_is_loaded_once_there_is_a_network() {
    let mut backend = resumed_playlist();
    backend.fetched(offline());
    assert_eq!(backend.io().refills, [Duration::from_secs(5)]);
    backend.found("a", false);
    backend.plays_at(5.0);
    backend.handle(Message::Refill);
    assert_eq!(backend.io().fetches.len(), 2);
    backend.fetched(offline());
    assert_eq!(backend.io().refills, [Duration::from_secs(5), Duration::from_secs(10)]);
    // The track ends first; N tries at once, and once only while that runs.
    backend.handle(Message::Mpv(mpv::Event::Ended { error: false }));
    backend.command(Command::Next);
    backend.command(Command::Next);
    backend.handle(Message::Refill);
    assert_eq!(backend.io().fetches.len(), 3);
    backend.fetched(offline());
    // So does Play.
    backend.command(Command::TogglePause);
    assert_eq!(backend.io().fetches.len(), 4);
    backend.fetched(playlist_of_one());
    assert!(backend.error().is_empty());
    assert_eq!(backend.current().id, "p1");
    assert!(backend.playing());
}

#[test]
fn a_playlist_loaded_at_last_leaves_the_resumed_track_playing() {
    let mut backend = resumed_playlist();
    backend.fetched(offline());
    backend.handle(Message::Refill);
    backend.fetched(playlist_of_one());
    assert_eq!(backend.current().id, "a");
    assert_eq!(ids(&backend.queue()), ["p1"]);
}

#[test]
fn a_link_with_nothing_behind_it_is_not_tried_over_and_over() {
    let mut backend = resumed_playlist();
    backend.fetched(failure("ERROR: [youtube:tab] PLx: The playlist does not exist."));
    assert!(backend.io().refills.is_empty());
}

#[test]
fn a_genre_resumed_offline_is_asked_for_again() {
    let settings = settings();
    {
        let mut s = settings.lock();
        s.set("last/track", vec!["a", "Song A", "X"]);
        s.set("last/chain", false);
        s.set("last/genre", vec!["Chill", "chill"]);
    }
    let mut backend = fresh(&settings);
    backend.command(Command::Resume);
    backend.fail_last();
    assert_eq!(backend.io().refills.len(), 1);
    backend.handle(Message::Refill);
    assert_eq!(backend.io().posts.len(), 2);
    assert_eq!(backend.io.posts[1].1, backend.io.posts[0].1);
    assert_eq!(backend.current().id, "a");
}

#[test]
fn a_song_s_link_plays_the_song() {
    for link in [
        "https://music.youtube.com/watch?v=dQw4w9WgXcQ&si=x",
        "https://audio-drift.github.io/drift/?v=dQw4w9WgXcQ",
        "drift://play/dQw4w9WgXcQ",
    ] {
        let mut backend = playing();
        backend.command(Command::Submit(link.into()));
        assert_eq!(backend.current().id, "dQw4w9WgXcQ", "{link}");
        assert!(backend.io().fetches.is_empty(), "{link}");
        assert!(backend.view().chain, "{link}");
    }
}

#[test]
fn a_track_paused_while_its_link_is_looked_for_waits() {
    let mut backend = playing();
    backend.command(Command::PlayId("e".into()));
    assert!(backend.awaiting_stream);
    backend.command(Command::Pause);
    // At once, as mpv may not be running to say so.
    assert!(!backend.playing());
    backend.resolved(Some("https://stream/e"));
    assert_eq!(backend.io().loads.last().unwrap(), "https://stream/e");
    assert!(backend.io().loaded_paused);

    // Another track plays.
    backend.command(Command::PlayId("f".into()));
    assert!(backend.playing());
    backend.command(Command::TogglePause);
    backend.command(Command::TogglePause);
    backend.found("f", false);
    assert_eq!(backend.io().loads.last().unwrap(), "https://stream/f");
    assert!(!backend.io().loaded_paused);
}

#[test]
fn a_stream_that_goes_bad_goes_on_from_where_it_was() {
    let mut backend = playing();
    backend.plays_at(150.0);
    backend.handle(Message::Mpv(mpv::Event::Paused(true)));
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    assert_eq!(backend.io().loads.last().unwrap(), &tools::watch_url("a"));
    assert!(backend.io().loaded_paused);
    backend.plays_at(0.0);
    assert_eq!(backend.io().commands.last(), Some(&json!(["seek", 150, "absolute"])));
}

#[test]
fn a_search_left_behind_does_not_bring_its_results() {
    let mut backend = playing();
    backend.command(Command::Submit("foo".into()));
    let songs = backend.io().posts.len() - 3;
    let token = backend.io().posts[songs].0;
    backend.command(Command::PlayQuery("phonk".into()));
    backend.take_changes();
    backend.handle(Message::Reply(token, Ok(b"{}".to_vec())));
    assert_eq!(backend.take_changes(), 0);
    assert_eq!(backend.status(), "Loading Phonk…");
    // Closed, it isn't said to go on.
    backend.command(Command::Submit("foo".into()));
    backend.command(Command::ClearResults);
    assert!(backend.status().is_empty());
}

/// The song's answer, linking to its artist's page; "" for a song whose artist has none.
fn song_of(page: &str) -> Vec<u8> {
    let kind = if page.is_empty() { "USER_CHANNEL" } else { "ARTIST" };
    let config = json!({"browseEndpointContextMusicConfig": {"pageType": format!("MUSIC_PAGE_TYPE_{kind}")}});
    let link = json!({"browseEndpoint": {"browseId": page, "browseEndpointContextSupportedConfigs": config}});
    let byline = json!({"runs": [{"text": "Кино", "navigationEndpoint": link}]});
    json!({"a": {"playlistPanelVideoRenderer": {"longBylineText": byline}}}).to_string().into_bytes()
}

/// An artist's page with a photo, the top song "t", the release "OLAKr" and the similar artist "UCb".
fn artist_page(name: &str) -> Vec<u8> {
    let text = |text: &str| json!({"runs": [{"text": text}]});
    let thumbnail = |url: &str| json!({"thumbnails": [{"url": url}]});
    let column = |s: &str| json!({"musicResponsiveListItemFlexColumnRenderer": {"text": text(s)}});
    let card = |title: &str, page: &str, playlist: &str| {
        json!({"musicTwoRowItemRenderer": {
            "title": text(title),
            "navigationEndpoint": {"browseEndpoint": {"browseId": page}},
            "thumbnailRenderer": thumbnail(&format!("https://p/{title}")),
            "thumbnailOverlay": {"watchPlaylistEndpoint": {"playlistId": playlist}},
        }})
    };
    let song = json!({"playlistItemData": {"videoId": "t"}, "flexColumns": [column("Top"), column(name)]});
    json!({
        "header": {"musicImmersiveHeaderRenderer": {
            "title": text(name),
            "thumbnail": thumbnail("https://p/photo"),
            "playButton": {"watchEndpoint": {"playlistId": "RDAOx"}},
        }},
        "contents": [
            {"musicShelfRenderer": {"contents": [{"musicResponsiveListItemRenderer": song}]}},
            {"musicCarouselShelfRenderer": {"contents": [card("Album", "MPREb_r", "OLAKr")]}},
            {"musicCarouselShelfRenderer": {"contents": [card("Other", "UCb", "")]}},
        ],
    })
    .to_string()
    .into_bytes()
}

impl Backend<FakeIo> {
    /// YouTube Music answers the last request.
    fn answer_last(&mut self, json: Vec<u8>) {
        let token = self.io.posts.last().expect("a request").0;
        self.handle(Message::Reply(token, Ok(json)));
    }

    /// The name on the artist's card, and whether it still loads.
    fn card(&self) -> Option<(String, bool)> {
        let view = self.view();
        view.artist.map(|artist| (artist.name.clone(), view.loading_artist))
    }
}

/// A card of "Кино", loaded.
fn with_card() -> Backend<FakeIo> {
    let mut backend = playing();
    backend.command(Command::RowCovers(true));
    backend.command(Command::OpenArtist("UCa".into(), "Кино".into()));
    backend.answer_last(artist_page("Кино"));
    backend
}

#[test]
fn a_song_leads_to_its_artists_card() {
    let mut backend = playing();
    backend.command(Command::SetLanguage("ru".into()));
    backend.command(Command::OpenArtistOf("v".into(), "Kino".into()));
    assert_eq!(backend.card(), Some(("Kino".into(), true)));
    let asked = backend.io().posts.last().unwrap().1.clone();
    assert_eq!((asked.endpoint, &asked.body["videoId"]), ("next", &json!("v")));
    backend.answer_last(song_of("UCa"));
    assert_eq!(backend.card(), Some(("Kino".into(), true)));
    let asked = backend.io().posts.last().unwrap().1.clone();
    assert_eq!((asked.endpoint, &asked.body["browseId"], asked.language.as_str()), ("browse", &json!("UCa"), "ru"));
    backend.answer_last(artist_page("Кино"));
    assert_eq!(backend.card(), Some(("Кино".into(), false)));
    // The radio plays on.
    assert_eq!(backend.current().id, "a");
    backend.command(Command::CloseArtist);
    assert_eq!(backend.card(), None);
    // Without a name or a video there is no artist to look for.
    let asked = backend.io().posts.len();
    for (id, name) in [("v", ""), ("", "Kino"), (FILE, "Kino")] {
        backend.command(Command::OpenArtistOf(id.into(), name.into()));
    }
    assert_eq!((backend.card(), backend.io().posts.len()), (None, asked));
}

#[test]
fn an_answer_for_another_card_is_dropped() {
    let mut backend = playing();
    backend.command(Command::OpenArtist("UCa".into(), "A".into()));
    let first = backend.io().posts.last().unwrap().0;
    backend.command(Command::OpenArtist("UCb".into(), "B".into()));
    backend.handle(Message::Reply(first, Ok(artist_page("A"))));
    assert_eq!(backend.card(), Some(("B".into(), true)));
    backend.command(Command::CloseArtist);
    backend.answer_last(artist_page("B"));
    assert_eq!(backend.card(), None);
}

#[test]
fn a_card_that_cannot_load_closes_and_says_why() {
    let mut backend = playing();
    let open = Command::OpenArtistOf("v".into(), "Кино".into());
    backend.command(open.clone());
    backend.fail_last();
    assert_eq!((backend.card(), backend.error()), (None, "Couldn't load Кино: Connection refused"));
    // An uploader's channel, and a page that turns out to be one.
    backend.command(open.clone());
    assert_eq!(backend.error(), "");
    backend.answer_last(song_of(""));
    assert_eq!((backend.card(), backend.error()), (None, "YouTube Music has no page for Кино."));
    backend.command(open);
    backend.answer_last(song_of("UCa"));
    backend.answer_last(b"{}".to_vec());
    assert_eq!((backend.card(), backend.error()), (None, "YouTube Music has no page for Кино."));
}

const NO_PAGE: &str = "YouTube Music has no page for Кино.";

impl Backend<FakeIo> {
    /// The card of "Кино" can't be loaded: it has no page.
    fn finds_no_page(&mut self) {
        self.command(Command::OpenArtistOf("v".into(), "Кино".into()));
        self.answer_last(song_of(""));
        assert_eq!(self.error(), NO_PAGE);
    }
}

#[test]
fn an_artists_error_stays_until_another_track_plays() {
    for (offline, error) in [(false, NO_PAGE), (true, "Couldn't load Кино: Connection refused")] {
        let mut backend = playing();
        backend.finds_the_rest();
        backend.command(Command::OpenArtistOf("v".into(), "Кино".into()));
        if offline {
            backend.fail_last();
        } else {
            backend.answer_last(song_of(""));
        }
        backend.hears(6, 20);
        assert_eq!(backend.error(), error);
        // On repeat, or paused for a while, it is still the same track.
        backend.handle(Message::Mpv(mpv::Event::Paused(true)));
        backend.handle(Message::Mpv(mpv::Event::Paused(false)));
        backend.hears(0, 5);
        assert_eq!(backend.error(), error);
        backend.handle(Message::Mpv(mpv::Event::Ended { error: false }));
        assert_eq!(backend.current().id, "b");
        // Said of the file before.
        backend.hears(6, 6);
        backend.plays_at(0.0);
        assert_eq!(backend.error(), error);
        backend.hears(1, 1);
        assert_eq!(backend.error(), "");
    }
}

#[test]
fn an_artists_error_with_nothing_playing_goes_with_the_first_track() {
    let mut backend = seeded(&settings(), &mix(3));
    backend.finds_no_page();
    backend.command(Command::TogglePause);
    assert_eq!((backend.awaiting_stream, backend.error()), (true, NO_PAGE));
    backend.finds_the_rest();
    backend.plays_at(1.0);
    assert_eq!((backend.current().id.as_str(), backend.error()), ("m0", ""));
}

#[test]
fn an_artists_error_and_a_tracks_take_each_others_place() {
    // The track's comes last, and goes with the first sound of the next one.
    let mut backend = seeded(&settings(), &mix(3));
    backend.command(Command::TogglePause);
    backend.finds_no_page();
    backend.resolved_output(false, Vec::new(), AGE.to_vec());
    assert_eq!((backend.current().id.as_str(), backend.error()), ("m1", "Couldn't play “Mix 0”, skipped it."));
    backend.resolved(Some("https://stream/m1"));
    backend.plays_at(1.0);
    assert_eq!(backend.error(), "");

    // The artist's comes last, and stays as the track that waited for its link starts.
    let mut backend = playing();
    backend.links_run_ends();
    backend.command(Command::Next);
    backend.resolved_output(false, Vec::new(), NO_NETWORK.into());
    assert_eq!((backend.current().id.as_str(), backend.error()), ("b", UNREACHABLE));
    backend.finds_no_page();
    backend.wait_is_over();
    backend.finds_the_rest();
    backend.plays_at(1.0);
    assert_eq!((backend.current().id.as_str(), backend.error()), ("b", NO_PAGE));

    // One who has a page takes it away at once.
    backend.command(Command::OpenArtist("UCa".into(), "Кино".into()));
    backend.answer_last(artist_page("Кино"));
    assert_eq!((backend.card(), backend.error()), (Some(("Кино".into(), false)), ""));
}

#[test]
fn a_playlists_error_after_an_artists_outlives_the_next_track() {
    let mut backend = playing();
    backend.finds_the_rest();
    backend.finds_no_page();
    backend.command(Command::Submit(PLAYLIST.into()));
    backend.fetched(failure("ERROR: [youtube:tab] PLy: The playlist does not exist."));
    backend.handle(Message::Mpv(mpv::Event::Ended { error: false }));
    backend.plays_at(1.0);
    assert_eq!(backend.current().id, "b");
    assert!(backend.error().contains("does not exist"), "{}", backend.error());
}

#[test]
fn an_unreachable_youtube_is_forgotten_with_the_first_sound() {
    let mut backend = playing();
    backend.links_run_ends();
    backend.command(Command::Next);
    backend.resolved_output(false, Vec::new(), NO_NETWORK.into());
    // The one before still has its link.
    backend.command(Command::Previous);
    backend.plays_at(0.0);
    assert_eq!((backend.current().id.as_str(), backend.error()), ("a", UNREACHABLE));
    backend.hears(1, 1);
    assert_eq!(backend.error(), "");
}

#[test]
fn the_card_plays_the_artist_a_release_and_a_song() {
    for (command, genre, playlist) in
        [(Command::PlayArtist, "Кино", "RDAOx"), (Command::PlayRelease("OLAKr".into()), "Album", "OLAKr")]
    {
        let mut backend = with_card();
        backend.command(command);
        assert_eq!(backend.genre(), genre);
        let asked = &backend.io().posts.last().unwrap().1;
        assert_eq!((asked.endpoint, &asked.body["playlistId"]), ("next", &json!(playlist)));
        assert_eq!(backend.card(), Some(("Кино".into(), false)));
    }
    let mut backend = with_card();
    backend.command(Command::PlayArtistSong("t".into()));
    assert!(backend.view().chain);
    assert_eq!(backend.io().posts.last().unwrap().1.body["videoId"], "t");
    // What isn't on the card does nothing.
    let asked = backend.io().posts.len();
    backend.command(Command::PlayArtistSong("gone".into()));
    backend.command(Command::PlayRelease("gone".into()));
    backend.command(Command::CloseArtist);
    backend.command(Command::PlayArtist);
    assert_eq!(backend.io().posts.len(), asked);
}

/// What `next` answers for a playlist or a mix of these songs, each an id and a title.
fn songs_of(songs: &[(&str, &str)]) -> Vec<u8> {
    let song = |(id, title): &(&str, &str)| json!({"playlistPanelVideoRenderer": {"videoId": id, "title": {"runs": [{"text": title}]}}});
    json!({"contents": songs.iter().map(song).collect::<Vec<_>>()}).to_string().into_bytes()
}

/// An album with two remixes of one song, and one song twice.
const ALBUM_SONGS: [(&str, &str); 8] = [
    ("a1", "One"),
    ("a2", "Two (First Remix)"),
    ("a3", "Two (Second Remix)"),
    ("a4", "Four"),
    ("a4", "Four"),
    ("a5", "Five"),
    ("a6", "Six"),
    ("a7", "Seven"),
];

/// The album of the card of "Кино", playing its first song.
fn with_album() -> Backend<FakeIo> {
    let mut backend = with_card();
    backend.command(Command::PlayRelease("OLAKr".into()));
    backend.answer_last(songs_of(&ALBUM_SONGS));
    backend
}

#[test]
fn an_album_plays_in_order_before_any_mix() {
    let mut backend = with_album();
    assert_eq!((backend.current().id.as_str(), backend.status()), ("a1", "Loading…"));
    assert_eq!(ids(&backend.queue()), ["a2", "a3", "a4", "a5", "a6", "a7"]);
    // Songs of mixes come once the album is about to end, after all of it.
    backend.command(Command::Next);
    backend.command(Command::Next);
    assert_eq!(ids(&backend.queue()), ["a4", "a5", "a6", "a7"]);
    backend.answer_last(songs_of(&[("a6", "Six"), ("x1", "Other 1"), ("x2", "Other 2"), ("x3", "Other 3")]));
    assert_eq!(ids(&backend.queue()), ["a4", "a5", "a6", "a7", "x1", "x2"]);

    // A disliked song stays out, and a short release leads on to its mix.
    let mut backend = with_card();
    backend.radio.dislike("a1");
    backend.command(Command::PlayRelease("OLAKr".into()));
    backend.answer_last(songs_of(&ALBUM_SONGS[..2]));
    assert_eq!((backend.current().id.as_str(), backend.queue().len()), ("a2", 0));
    backend.answer_last(songs_of(&[("x1", "Other 1")]));
    assert_eq!(ids(&backend.queue()), ["x1"]);
}

#[test]
fn an_album_goes_on_from_the_song_picked_in_up_next() {
    let mut backend = with_album();
    backend.command(Command::PlayQueued(3));
    assert_eq!(backend.current().id, "a5");
    assert_eq!(ids(&backend.queue()), ["a6", "a7"]);
    // A song of a mix starts its own, as in any radio.
    backend.answer_last(songs_of(&[("x1", "Other 1"), ("x2", "Other 2")]));
    backend.command(Command::PlayQueued(3));
    assert_eq!(backend.current().id, "x2");
    assert!(backend.queue().is_empty());
    assert_eq!(backend.io().posts.last().unwrap().1.body["videoId"], "x2");
}

#[test]
fn an_album_goes_on_at_the_next_launch() {
    let mut backend = with_album();
    backend.command(Command::PlayQueued(3));
    let settings = backend.settings.clone();
    assert_eq!(settings.lock().strings("last/genre"), ["Album", "", "", "", "OLAKr", "album"]);
    let resumed = |id: &str, from_album: bool| {
        settings.lock().set("last/track", vec![id, "Song", "Кино"]);
        settings.lock().set("last/fromPlaylist", from_album);
        // As an older Drift left them, which didn't save the songs still to come.
        settings.lock().remove("last/albumLeft");
        let mut backend = fresh(&settings);
        backend.command(Command::Resume);
        backend.answer_last(songs_of(&ALBUM_SONGS));
        assert_eq!((backend.current().id.as_str(), backend.genre()), (id, "Album"));
        backend
    };
    assert_eq!(ids(&resumed("a5", true).queue()), ["a6", "a7"]);
    // The album has it twice.
    assert_eq!(ids(&resumed("a4", true).queue()), ["a5", "a6", "a7"]);
    // From a song of a mix, the album was over: more mixes follow, not the album again.
    let mut backend = resumed("x1", false);
    assert!(backend.queue().is_empty());
    backend.answer_last(songs_of(&[("a2", "Two (First Remix)"), ("x2", "Other 2")]));
    assert_eq!(ids(&backend.queue()), ["x2"]);
}

/// Quits, and has the next launch play on and load the album.
fn relaunched(mut backend: Backend<FakeIo>) -> Backend<FakeIo> {
    backend.shutdown();
    let mut next = fresh(&backend.settings);
    next.command(Command::Resume);
    assert_eq!((next.current().id.as_str(), next.queue().len()), (backend.current().id.as_str(), 0));
    next.answer_last(songs_of(&ALBUM_SONGS));
    assert_eq!((next.current().id.as_str(), next.genre()), (backend.current().id.as_str(), "Album"));
    next
}

/// On the album's a4, with the rest of it and two songs of a mix up next.
fn with_album_and_mix() -> Backend<FakeIo> {
    let mut backend = with_album();
    for _ in 0..3 {
        backend.command(Command::Next);
    }
    backend.answer_last(songs_of(&[("x1", "Other 1"), ("x2", "Other 2")]));
    assert_eq!(backend.current().id, "a4");
    assert_eq!(ids(&backend.queue()), ["a5", "a6", "a7", "x1", "x2"]);
    backend
}

#[test]
fn an_album_goes_on_after_a_song_of_a_mix_played_amid_it() {
    let mut backend = with_album_and_mix();
    backend.command(Command::PlayNext("x1".into(), 3));
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "x1");
    let backend = relaunched(backend);
    assert_eq!(ids(&backend.queue()), ["a5", "a6", "a7"]);
    // Quitting again before the next song loses nothing, nor does it before the album has loaded.
    let backend = relaunched(backend);
    assert_eq!(ids(&backend.queue()), ["a5", "a6", "a7"]);
    let mut unloaded = fresh(&backend.settings);
    unloaded.command(Command::Resume);
    assert_eq!(ids(&relaunched(unloaded).queue()), ["a5", "a6", "a7"]);
}

#[test]
fn an_album_goes_on_after_a_song_of_the_radio_before() {
    let mut backend = with_album();
    backend.command(Command::Previous);
    assert_eq!(backend.current().id, "a");
    assert_eq!(ids(&relaunched(backend).queue()), ["a1", "a2", "a3", "a4", "a5", "a6", "a7"]);
}

#[test]
fn an_album_goes_on_after_a_later_song_of_it_played_first() {
    let mut backend = with_album();
    backend.command(Command::PlayNext("a7".into(), 5));
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "a7");
    assert_eq!(ids(&relaunched(backend).queue()), ["a2", "a3", "a4", "a5", "a6"]);
}

#[test]
fn an_album_goes_on_as_up_next_was_left() {
    // Changed since the track started.
    let mut backend = with_album_and_mix();
    backend.command(Command::PlayNext("a7".into(), 2));
    backend.command(Command::RemoveQueued("a5".into(), 1));
    let backend = relaunched(backend);
    assert_eq!(ids(&backend.queue()), ["a7", "a6"]);
    // A song disliked since stays out.
    backend.settings.lock().set("disliked", vec!["a7"]);
    assert_eq!(ids(&relaunched(backend).queue()), ["a6"]);
}

#[test]
fn an_album_that_was_over_does_not_come_back() {
    let mut backend = with_album_and_mix();
    for _ in 0..4 {
        backend.command(Command::Next);
    }
    assert_eq!(backend.current().id, "x1");
    let mut backend = relaunched(backend);
    assert!(backend.queue().is_empty());
    backend.answer_last(songs_of(&[("a2", "Two (First Remix)"), ("x3", "Other 3")]));
    assert_eq!(ids(&backend.queue()), ["x3"]);
}

#[test]
fn the_cards_pictures_are_kept_while_it_shows() {
    let cover = || Some(Arc::new(Cover { side: 1, rgba: vec![255; 4] }));
    let mut backend = with_card();
    let small = crate::net::ROW_COVER;
    let asked = [("https://p/photo", PHOTO), ("https://p/Album", small), ("https://p/Other", small)];
    let asked = asked.map(|(url, side)| (url.to_owned(), side));
    assert_eq!(backend.io().pictures, asked);
    backend.handle(Message::Picture(("https://p/photo".into(), PHOTO), cover()));
    backend.handle(Message::Picture(("https://p/Album".into(), small), None)); // not asked for again
    backend.command(Command::RowCovers(true));
    assert_eq!(backend.io().pictures.len(), 3);
    assert_eq!(backend.view().pictures.len(), 1);
    // The window is closed: they go, and so does one that comes late.
    backend.command(Command::RowCovers(false));
    backend.handle(Message::Picture(("https://p/Other".into(), small), cover()));
    assert!(backend.view().pictures.is_empty());
    backend.command(Command::RowCovers(true));
    assert_eq!(backend.io().pictures.len(), 6);
    backend.handle(Message::Picture(("https://p/photo".into(), PHOTO), cover()));
    backend.command(Command::CloseArtist);
    assert!(backend.view().pictures.is_empty());
}

#[test]
fn the_artist_pressed_is_found_among_the_songs() {
    let artists = [("Simon & Garfunkel", "UCa"), ("Кино", "UCb"), ("Кин", "UCc"), ("No page", "")];
    let artists = artists.map(|(name, page)| (name.to_owned(), page.to_owned()));
    for (name, page) in
        [("Кино", "UCb"), ("кин", "UCc"), ("Simon", "UCa"), ("Garfunkel", "UCa"), ("No page", ""), ("KinoVEVO", "UCa")]
    {
        assert_eq!(page_of(&artists, name), page, "{name}");
    }
    assert_eq!(page_of(&artists[3..], "Other"), "");
    assert_eq!(page_of(&[], "Other"), "");
}

fn artist(id: &str, name: &str) -> Tile {
    Tile { id: id.into(), title: name.into(), details: String::new(), picture: format!("https://p/{id}") }
}

fn liked_artists(artists: &[Tile]) -> LikedArtists {
    let mut liked = LikedArtists::default();
    artists.iter().rev().for_each(|artist| liked.toggle(artist.clone()));
    liked
}

#[test]
fn the_artist_on_the_card_is_liked() {
    let mut backend = with_card();
    backend.take_changes();
    backend.command(Command::ToggleArtistLike);
    // The card stays as it is, so nothing on it is taken for another artist's.
    assert_eq!(backend.take_changes(), changed::LIKED_ARTISTS);
    let kino = Tile { picture: "https://p/photo".into(), ..artist("UCa", "Кино") };
    let view = backend.view();
    assert!(view.artist_liked);
    assert_eq!(*view.liked_artists, [kino]);
    // The songs' likes have nothing to do with it, nor has the radio.
    assert!(view.likes.is_empty() && !view.liked);
    assert_eq!(backend.current().id, "a");

    // Another's card isn't liked, and while it loads there is nothing to like.
    backend.command(Command::OpenArtist("UCb".into(), "B".into()));
    backend.command(Command::ToggleArtistLike);
    assert!(!backend.view().artist_liked);
    assert_eq!(backend.view().liked_artists.len(), 1);
    backend.answer_last(artist_page("B"));
    assert!(!backend.view().artist_liked);
    backend.command(Command::ToggleArtistLike);
    let names = |view: &Snapshot| view.liked_artists.iter().map(|artist| artist.title.clone()).collect::<Vec<_>>();
    assert_eq!(names(&backend.view()), ["B", "Кино"]);

    // Found by a song this time, the first one is liked still, and the heart takes that back.
    backend.command(Command::OpenArtistOf("v".into(), "Кино".into()));
    backend.answer_last(song_of("UCa"));
    backend.answer_last(artist_page("Кино"));
    assert!(backend.view().artist_liked);
    backend.command(Command::ToggleArtistLike);
    assert_eq!(names(&backend.view()), ["B"]);
    backend.command(Command::CloseArtist);
    backend.command(Command::ToggleArtistLike);
    assert_eq!(names(&backend.view()), ["B"]);
}

#[test]
fn a_liked_artist_is_named_as_their_page_is() {
    let mut backend = playing();
    backend.set_liked_artists(liked_artists(&[artist("UCb", "B"), artist("UCa", "Kino")]));
    backend.command(Command::OpenArtist("UCa".into(), "Kino".into()));
    backend.answer_last(artist_page("Кино"));
    let kino = Tile { picture: "https://p/photo".into(), ..artist("UCa", "Кино") };
    assert_eq!(*backend.view().liked_artists, [artist("UCb", "B"), kino]);
}

#[test]
fn liked_artists_photos_come_a_few_at_once() {
    let cover = Arc::new(Cover { side: 1, rgba: vec![255; 4] });
    let small = crate::net::ROW_COVER;
    let artists: Vec<_> = (0..60).map(|i| artist(&format!("UC{i}"), "X")).collect();
    let mut backend = playing();
    backend.set_liked_artists(liked_artists(&artists));
    assert!(backend.io().pictures.is_empty()); // no window yet
    backend.command(Command::RowCovers(true));
    assert_eq!(backend.io().pictures.len(), PICTURES_AT_ONCE);
    // One that can't be fetched makes room for the next too.
    for i in 0..60 {
        let picture = (i != 3).then(|| Arc::clone(&cover));
        backend.handle(Message::Picture((format!("https://p/UC{i}"), small), picture));
    }
    let asked: Vec<_> = artists.iter().map(|artist| (artist.picture.clone(), small)).collect();
    assert_eq!(backend.io().pictures, asked);
    assert_eq!(backend.view().pictures.len(), 59);
    assert!(backend.view().picture("https://p/UC0", small).is_some());

    // A card has the same photo larger, and closing it leaves the small one.
    backend.command(Command::OpenArtist("UCa".into(), "Кино".into()));
    backend.answer_last(artist_page("Кино"));
    backend.command(Command::ToggleArtistLike);
    for side in [PHOTO, small] {
        assert!(backend.io().pictures.contains(&("https://p/photo".into(), side)));
        backend.handle(Message::Picture(("https://p/photo".into(), side), Some(Arc::clone(&cover))));
    }
    backend.command(Command::CloseArtist);
    let view = backend.view();
    assert!(view.picture("https://p/photo", small).is_some() && view.picture("https://p/photo", PHOTO).is_none());

    // Hidden while some are underway, those aren't asked for twice.
    backend.command(Command::RowCovers(false));
    assert!(backend.view().pictures.is_empty());
    backend.command(Command::RowCovers(true));
    let asked = backend.io().pictures.len();
    backend.command(Command::RowCovers(false));
    backend.command(Command::RowCovers(true));
    assert_eq!(backend.io().pictures.len(), asked);
}

/// A song's `next`, with its lyrics on this page.
fn song_with_lyrics(page: &str) -> Vec<u8> {
    json!({"a": {"tabRenderer": {"endpoint": {"browseEndpoint": {"browseId": page}}}}}).to_string().into_bytes()
}

/// The page as the Android app gets it, each line with its milliseconds.
fn timed_lyrics(lines: &[(&str, u32)]) -> Vec<u8> {
    let line =
        |(text, at): &(&str, u32)| json!({"lyricLine": text, "cueRange": {"startTimeMilliseconds": at.to_string()}});
    let lines: Vec<Value> = lines.iter().map(line).collect();
    json!({"a": {"lyricsData": {"timedLyricsData": lines, "sourceMessage": "Source: X"}}}).to_string().into_bytes()
}

/// The page as the web player gets it.
fn plain_lyrics(text: &str) -> Vec<u8> {
    json!({"a": {"musicDescriptionShelfRenderer": {"description": {"runs": [{"text": text}]}}}})
        .to_string()
        .into_bytes()
}

/// "a" plays at second 5 in the full window, with the page for the lyrics open.
fn reading() -> Backend<FakeIo> {
    let mut backend = playing();
    backend.command(Command::RowCovers(true));
    backend.command(Command::ShowLyrics(true));
    backend
}

impl Backend<FakeIo> {
    /// The lyrics' lines, if they are there.
    fn lines(&self) -> Option<String> {
        match self.view().lyrics {
            LyricsState::Found(lyrics) => Some(lyrics.lines.join("|")),
            _ => None,
        }
    }

    /// The last request: its endpoint, the id it is about, and whether it is the app's.
    fn asked_last(&mut self) -> (&'static str, String, bool) {
        let request = &self.io.posts.last().expect("a request").1;
        let id = [&request.body["videoId"], &request.body["browseId"]].into_iter().find_map(Value::as_str);
        (request.endpoint, id.unwrap_or_default().to_owned(), request.mobile)
    }
}

#[test]
fn the_lyrics_follow_the_song() {
    let mut backend = playing();
    backend.command(Command::SetLanguage("ru".into()));
    // Nothing is asked for before the page is open, nor while no full window shows.
    let asked = backend.io().posts.len();
    backend.command(Command::ShowLyrics(true));
    assert_eq!((backend.view().lyrics, backend.io().posts.len()), (LyricsState::Unasked, asked));
    backend.command(Command::RowCovers(true));
    assert_eq!((backend.view().lyrics, backend.asked_last()), (LyricsState::Loading, ("next", "a".into(), false)));
    backend.answer_last(song_with_lyrics("MPLYa"));
    assert_eq!(backend.asked_last(), ("browse", "MPLYa".into(), true));
    assert_eq!(backend.io().posts.last().unwrap().1.language, "ru");
    backend.answer_last(timed_lyrics(&[("One", 1000), ("Two", 5500), ("Three", 9000)]));
    assert_eq!((backend.lines().as_deref(), backend.view().lyrics_line), (Some("One|Two|Three"), Some(0)));

    // Between the seconds too, and only a new line is news.
    let at = |backend: &mut Backend<FakeIo>, second: f64| {
        backend.take_changes();
        backend.handle(Message::Mpv(mpv::Event::Position(second)));
        (backend.view().lyrics_line, backend.take_changes() & changed::LYRICS_LINE != 0)
    };
    assert_eq!(at(&mut backend, 5.4), (Some(0), false));
    assert_eq!(at(&mut backend, 5.6), (Some(1), true));
    assert_eq!(at(&mut backend, 30.0), (Some(2), true));
    // Back, as after a seek or when the track repeats.
    assert_eq!(at(&mut backend, 0.5), (None, true));

    // Closed and opened, they are still there.
    let asked = backend.io().posts.len();
    backend.command(Command::ShowLyrics(false));
    backend.command(Command::ShowLyrics(true));
    assert_eq!((backend.lines().is_some(), backend.io().posts.len()), (true, asked));
}

#[test]
fn another_track_has_other_lyrics() {
    let mut backend = reading();
    let first = backend.io().posts.last().unwrap().0;
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "b");
    assert_eq!((backend.view().lyrics, backend.asked_last().1), (LyricsState::Loading, "b".into()));
    // What comes late for the track before is dropped.
    let asked = backend.io().posts.len();
    backend.handle(Message::Reply(first, Ok(song_with_lyrics("MPLYa"))));
    assert_eq!(backend.io().posts.len(), asked);
    backend.answer_last(song_with_lyrics("MPLYb"));
    backend.answer_last(timed_lyrics(&[("One", 0)]));
    assert_eq!((backend.lines().as_deref(), backend.view().lyrics_line), (Some("One"), Some(0)));
    // With the page closed the next track's aren't asked for, and the old ones are gone.
    backend.command(Command::ShowLyrics(false));
    backend.command(Command::Next);
    let view = backend.view();
    assert_eq!((view.current.id.as_str(), view.lyrics, view.lyrics_line), ("c", LyricsState::Unasked, None));
    assert!(!backend.io().posts.iter().any(|(_, r)| r.body["videoId"] == "c" && r.body.get("playlistId").is_none()));
}

#[test]
fn lyrics_without_times_none_and_a_lost_network() {
    // Without times the words are still there.
    let mut backend = reading();
    backend.answer_last(song_with_lyrics("MPLYa"));
    backend.answer_last(b"{}".to_vec());
    assert_eq!(backend.asked_last(), ("browse", "MPLYa".into(), false));
    backend.answer_last(plain_lyrics("One\r\nTwo"));
    backend.handle(Message::Mpv(mpv::Event::Position(8.0)));
    assert_eq!((backend.lines().as_deref(), backend.view().lyrics_line), (Some("One|Two"), None));
    // So they are if only the app's answer can't be had.
    let mut backend = reading();
    backend.answer_last(song_with_lyrics("MPLYa"));
    backend.fail_last();
    backend.answer_last(plain_lyrics("One"));
    assert_eq!(backend.lines().as_deref(), Some("One"));

    // A song without any, and one without even a page for them. The radio has no error to show for it.
    let mut backend = reading();
    backend.answer_last(song_with_lyrics("MPLYa"));
    backend.answer_last(b"{}".to_vec());
    backend.answer_last(b"{}".to_vec());
    assert_eq!((backend.view().lyrics, backend.error()), (LyricsState::Missing, ""));
    let mut backend = reading();
    backend.answer_last(b"{}".to_vec());
    assert_eq!(backend.view().lyrics, LyricsState::Missing);

    // The network lost: not asked again by itself, but when the page opens again.
    let mut backend = reading();
    backend.fail_last();
    assert_eq!((backend.view().lyrics, backend.error()), (LyricsState::Failed, ""));
    let asked = backend.io().posts.len();
    backend.handle(Message::Mpv(mpv::Event::Position(6.0)));
    assert_eq!(backend.io().posts.len(), asked);
    backend.command(Command::ShowLyrics(false));
    backend.command(Command::ShowLyrics(true));
    assert_eq!((backend.view().lyrics, backend.io().posts.len()), (LyricsState::Loading, asked + 1));
}

#[test]
fn the_demo_has_lyrics_without_a_network() {
    let mut backend = fresh(&settings());
    backend.demo(None);
    backend.command(Command::RowCovers(true));
    backend.command(Command::ShowLyrics(true));
    assert_eq!((backend.lines().is_some(), backend.view().lyrics_line), (true, Some(0)));
    for _ in 0..4 {
        backend.handle(Message::Tick);
    }
    assert_eq!((backend.view().lyrics_line, backend.io().posts.len()), (Some(1), 0));
}

#[test]
fn the_same_song_again_starts_its_lyrics_over() {
    let mut backend = reading();
    backend.command(Command::ToggleLike);
    backend.answer_last(song_with_lyrics("MPLYa"));
    backend.answer_last(timed_lyrics(&[("One", 20_000), ("Two", 50_000)]));
    backend.handle(Message::Mpv(mpv::Event::Position(60.0)));
    assert_eq!(backend.view().lyrics_line, Some(1));
    backend.command(Command::PlayLiked("a".into()));
    assert_eq!((backend.current().id.as_str(), backend.lines().is_some()), ("a", true));
    assert_eq!(backend.view().lyrics_line, None);
}

#[test]
fn a_closed_page_asks_no_further() {
    for hide in [Command::ShowLyrics(false), Command::RowCovers(false)] {
        let mut backend = reading();
        backend.command(hide);
        let asked = backend.io().posts.len();
        backend.answer_last(song_with_lyrics("MPLYa"));
        assert_eq!((backend.view().lyrics, backend.io().posts.len()), (LyricsState::Unasked, asked));
        // Opened again it starts anew.
        backend.command(Command::RowCovers(true));
        backend.command(Command::ShowLyrics(true));
        assert_eq!((backend.view().lyrics, backend.asked_last().1), (LyricsState::Loading, "a".into()));
    }
}

#[test]
fn a_line_plays_from_its_very_start() {
    let mut backend = reading();
    backend.answer_last(song_with_lyrics("MPLYa"));
    backend.answer_last(timed_lyrics(&[("One", 25_580), ("Two", 29_700)]));
    backend.command(Command::PlayLine("a".into(), 1));
    assert_eq!(backend.io().commands.last(), Some(&json!(["seek", 29.7, "absolute"])));
    backend.handle(Message::Mpv(mpv::Event::Position(29.7)));
    assert_eq!(backend.view().lyrics_line, Some(1));
    // Neither a line there isn't, nor one of the track before.
    let sent = backend.io().commands.len();
    backend.command(Command::PlayLine("a".into(), 2));
    backend.command(Command::PlayLine("s".into(), 0));
    assert_eq!(backend.io().commands.len(), sent);
}

#[test]
fn a_track_without_a_link_says_loading_until_it_is_heard() {
    let mut backend = playing();
    backend.take_changes();
    backend.command(Command::Next);
    assert_eq!((backend.current().id.as_str(), backend.status()), ("b", "Loading…"));
    assert_eq!(backend.view().status, "Loading…");
    assert!(backend.take_changes() & changed::STATUS != 0);
    // The track before's.
    backend.handle(Message::Mpv(mpv::Event::Position(6.0)));
    backend.found("b", false);
    backend.handle(Message::Mpv(mpv::Event::Position(7.0)));
    backend.plays_at(0.0);
    assert_eq!((backend.take_changes() & changed::STATUS, backend.status()), (0, "Loading…"));
    backend.handle(Message::Mpv(mpv::Event::Position(0.4)));
    assert_eq!((backend.take_changes(), backend.status()), (changed::STATUS, ""));
    backend.handle(Message::Mpv(mpv::Event::Position(0.6)));
    assert_eq!(backend.take_changes(), 0);
}

#[test]
fn a_track_with_a_link_never_says_loading() {
    let mut backend = playing();
    backend.finds_the_rest();
    for next in ["b", "c"] {
        backend.take_changes();
        backend.command(Command::Next);
        assert_eq!((backend.current().id.as_str(), backend.status()), (next, ""));
        backend.plays_at(0.0);
        backend.handle(Message::Mpv(mpv::Event::Position(1.0)));
        assert_eq!((backend.take_changes() & changed::STATUS, backend.status()), (0, ""));
    }
    // Nor does it after one that did.
    let mut backend = playing();
    backend.found("c", false);
    backend.command(Command::Next);
    assert_eq!(backend.status(), "Loading…");
    backend.command(Command::Next);
    assert_eq!((backend.current().id.as_str(), backend.status()), ("c", ""));
}

#[test]
fn a_track_that_will_not_play_leaves_no_loading() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    assert_eq!(backend.status(), "Loading…");
    // The next one waits, too.
    backend.resolved_output(false, Vec::new(), AGE.to_vec());
    assert_eq!((backend.current().id.as_str(), backend.status()), ("m1", "Loading…"));
    // Neither yt-dlp nor mpv, which looks for itself, finds anything, and the one after has its link.
    let expiry = backend.io.now() + STREAM_LIFE;
    let stream = Stream { url: "https://stream/m2".into(), quality: String::new(), expiry };
    backend.streams.insert("m2".into(), stream);
    backend.resolved(None);
    assert_eq!((backend.io.loads.last().unwrap(), backend.status()), (&tools::watch_url("m1"), "Loading…"));
    backend.starts();
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    assert_eq!((backend.current().id.as_str(), backend.status()), ("m2", ""));

    // After several in a row there is no track.
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    for _ in 0..MAX_FAILURES {
        backend.resolved_output(false, Vec::new(), AGE.to_vec());
    }
    assert_eq!((backend.current().id.as_str(), backend.status()), ("", ""));

    // With no mpv to play it, or one that went away, nothing loads either.
    for failure in [Failure::NotInstalled, Failure::Stopped] {
        let mut backend = playing();
        backend.command(Command::Next);
        backend.found("b", false);
        backend.handle(Message::Mpv(mpv::Event::Failed(failure)));
        assert_eq!(backend.status(), "");
    }
}

#[test]
fn a_track_mpv_looks_for_itself_says_loading() {
    let mut backend = playing();
    backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    assert_eq!((backend.io.loads.last().unwrap(), backend.status()), (&tools::watch_url("a"), "Loading…"));
    // It has yet to get to where it was.
    backend.plays_at(0.1);
    assert_eq!(backend.status(), "Loading…");
    backend.handle(Message::Mpv(mpv::Event::Position(5.0)));
    assert_eq!(backend.status(), "");
}

#[test]
fn loading_takes_no_other_status_s_place() {
    // One set for the whole track stays, and isn't shown anew as the track is heard.
    let mut backend = playing();
    backend.io().browsers = vec!["firefox".into()];
    backend.command(Command::Next);
    backend.command(Command::NextBrowser);
    let signed_in = backend.status().to_owned();
    assert!(signed_in.starts_with("Signed in to YouTube through"));
    backend.resolved(Some("https://stream/b"));
    backend.take_changes();
    backend.plays_at(1.0);
    assert_eq!((backend.take_changes() & changed::STATUS, backend.status()), (0, signed_in.as_str()));

    // One that ends while the track waits gives way to it.
    let mut backend = playing();
    backend.command(Command::Next);
    backend.command(Command::Submit("waka".into()));
    assert_eq!(backend.status(), "Searching…");
    backend.take_changes();
    backend.command(Command::ClearResults);
    assert_eq!(backend.status(), "Loading…");
    assert!(backend.take_changes() & changed::STATUS != 0);
    backend.command(Command::Submit("waka".into()));
    let [.., songs, playlists, artists] = &backend.io().posts[..] else { panic!("three searches") };
    for token in [songs.0, playlists.0, artists.0] {
        backend.handle(Message::Reply(token, Ok(b"{}".to_vec())));
    }
    assert_eq!(backend.status(), "Nothing found.");
    backend.found("b", false);
    backend.plays_at(1.0);
    assert_eq!(backend.status(), "Nothing found.");

    // So does the update the track waits for.
    let updated = tools::YtdlpUpdate::Updated("2026.12.06".into());
    for (result, status) in [(tools::YtdlpUpdate::UpToDate, "Loading…"), (updated, "yt-dlp updated to 2026.12.06.")] {
        let mut backend = playing();
        backend.io().own_ytdlp = true;
        backend.command(Command::Next);
        let error = b"ERROR: [youtube] b: The page needs to be reloaded.\n".to_vec();
        backend.resolved_output(false, Vec::new(), error);
        assert_eq!(backend.status(), "Updating yt-dlp…");
        backend.handle(Message::YtdlpUpdated(result));
        assert_eq!(backend.status(), status);
    }

    // The track before's radio is still loading its own.
    let mut backend = playing();
    backend.command(Command::Next);
    backend.command(Command::Submit(PLAYLIST.into()));
    backend.found("b", false);
    backend.plays_at(1.0);
    assert_eq!(backend.status(), "Loading playlist…");
}

#[test]
fn nothing_loads_while_youtube_cannot_be_reached() {
    let mut backend = playing();
    backend.links_run_ends();
    backend.command(Command::Next);
    for _ in 0..2 {
        backend.resolved_output(false, Vec::new(), NO_NETWORK.into());
        assert_eq!((backend.error(), backend.status()), (UNREACHABLE, ""));
        backend.wait_is_over();
        assert_eq!((backend.error(), backend.status()), (UNREACHABLE, ""));
    }
    // Another track is looked for at once.
    backend.command(Command::Next);
    assert_eq!((backend.current().id.as_str(), backend.error(), backend.status()), ("c", "", "Loading…"));
}

#[test]
fn a_track_that_still_waits_says_loading_once_the_error_is_gone() {
    let offline = || {
        let mut backend = playing();
        backend.links_run_ends();
        backend.command(Command::Next);
        backend.resolved_output(false, Vec::new(), NO_NETWORK.into());
        assert_eq!((backend.error(), backend.status()), (UNREACHABLE, ""));
        backend
    };
    // A search takes the error away, and is given up.
    let mut backend = offline();
    backend.command(Command::Submit("foo".into()));
    assert_eq!((backend.error(), backend.status()), ("", "Searching…"));
    backend.command(Command::ClearResults);
    assert_eq!(backend.status(), "Loading…");

    // The network is back: found, and not heard yet.
    let mut backend = offline();
    backend.wait_is_over();
    backend.found("b", false);
    assert_eq!((backend.error(), backend.status()), ("", "Loading…"));
    backend.plays_at(1.0);
    assert_eq!(backend.status(), "");

    // Disliked with nothing to go on to, and taken back.
    let mut backend = offline();
    while backend.radio().take_at(0).is_some() {}
    backend.command(Command::Dislike);
    backend.command(Command::Undo);
    assert_eq!((backend.current().id.as_str(), backend.status()), ("b", "Loading…"));
}

#[test]
fn a_paused_track_says_loading_until_it_can_play() {
    let mut backend = playing();
    backend.command(Command::Next);
    backend.command(Command::Pause);
    assert_eq!((backend.playing(), backend.status()), (false, "Loading…"));
    backend.found("b", false);
    backend.plays_at(0.0);
    assert_eq!(backend.status(), "");
    backend.command(Command::Play);
    backend.handle(Message::Mpv(mpv::Event::Paused(false)));
    assert_eq!((backend.playing(), backend.status()), (true, ""));

    // Paused between its link and its first sound.
    let mut backend = playing();
    backend.command(Command::Next);
    backend.found("b", false);
    backend.plays_at(0.0);
    assert_eq!(backend.status(), "Loading…");
    backend.handle(Message::Mpv(mpv::Event::Paused(true)));
    assert_eq!(backend.status(), "");
}

#[test]
fn the_demo_and_a_file_are_not_left_loading() {
    let mut backend = fresh(&settings());
    backend.demo(None);
    let status = backend.status().to_owned();
    for command in [Command::Next, Command::TogglePause, Command::TogglePause] {
        backend.command(command);
        backend.handle(Message::Tick);
        assert_eq!(backend.status(), status);
    }

    // A file played over a track that waits, and one mpv can't play.
    let mut backend = playing();
    backend.command(Command::Next);
    assert_eq!(backend.status(), "Loading…");
    backend.command(Command::PlayUrl("song.mp3".into()));
    assert_eq!(backend.status(), "");
    backend.plays_at(1.0);
    assert_eq!(backend.status(), "");
    let mut backend = fresh(&settings());
    backend.command(Command::PlayUrl("song.mp3".into()));
    while !backend.ended {
        backend.starts();
        backend.handle(Message::Mpv(mpv::Event::Ended { error: true }));
    }
    backend.command(Command::ClearResults);
    assert_ne!(backend.status(), "Loading…");
}
