//! The radio's queue: which song leads next, and which of its mix follow.
//!
//! Each playlist song takes a turn as the seed, in a shuffled order that is
//! drawn again for every pass; a few tracks of the seed's YouTube Music mix
//! follow it. A seen set keeps anything but playlist songs from repeating,
//! and disliked tracks never come back. A song's radio ([`Mode::Chain`])
//! instead hops from mix to mix, from the newest track it found.
//!
//! ```
//! use drift_core::{Mode, RadioQueue, SplitMix64, Track};
//! let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::new(7));
//! radio.set_seeds(vec![Track::new("s1", "Seed", "A")]);
//! let seed = radio.next_seed().cloned().unwrap();
//! let mix = vec![Track::new("s1", "Seed", "A"), Track::new("m1", "One", "B"), Track::new("m2", "One (Live)", "B")];
//! let update = radio.add_radio(&seed, &mix);
//! assert_eq!(update.added, 1);           // the seed itself and the live version are skipped
//! assert_eq!(radio.queue()[0].id, "m1");
//! ```

use std::collections::{HashSet, VecDeque};

use crate::model::Track;
use crate::rng::RandomSource;
use crate::text::song_key;

/// Mix tracks taken after each playlist song before the next.
pub const RADIO_PER_SEED: usize = 5;
/// A song's radio hops from mix to mix; this many from each keeps it close to the song.
pub const CHAIN_PER_SEED: usize = 10;
/// A mood or genre's radio returns to its curated songs sooner, so it doesn't drift out of it.
pub const GENRE_RADIO_PER_SEED: usize = 2;
/// After this many mixes in a row with nothing new a song's radio may repeat what it played.
pub const CHAIN_EMPTY_MIXES: usize = 3;

/// What the radio is playing from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The user's playlist: its songs lead in turn.
    Playlist,
    /// A mood or genre: its curated playlists' songs lead in turn, with shorter mixes.
    Genre,
    /// One song: the radio follows mix after mix from it.
    Chain,
}

impl Mode {
    /// Mix tracks taken per seed in this mode.
    pub fn per_seed(self) -> usize {
        match self {
            Mode::Playlist => RADIO_PER_SEED,
            Mode::Genre => GENRE_RADIO_PER_SEED,
            Mode::Chain => CHAIN_PER_SEED,
        }
    }
}

/// What [`RadioQueue::add_radio`] changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AddRadio {
    /// Tracks appended to the queue.
    pub added: usize,
    /// The current track, known only by its id, got its title from the mix.
    pub named_current: bool,
    /// There was nothing new for long enough that the seen set was forgotten: what was heard may come again.
    pub forgotten: bool,
}

/// The seed rotation and the queue of upcoming tracks.
#[derive(Clone, Debug)]
pub struct RadioQueue<R> {
    mode: Mode,
    rng: R,
    seeds: Vec<Track>,
    order: Vec<usize>,
    cursor: usize,
    cycle: i64,
    empty_mixes: usize,
    chain_seed: Track,
    queue: VecDeque<Track>,
    seen: HashSet<String>,
    disliked: HashSet<String>,
    current: Track,
}

impl<R: RandomSource> RadioQueue<R> {
    /// An empty radio in `mode`, shuffling with `rng`.
    pub fn new(mode: Mode, rng: R) -> Self {
        Self {
            mode,
            rng,
            seeds: Vec::new(),
            order: Vec::new(),
            cursor: 0,
            cycle: -1,
            empty_mixes: 0,
            chain_seed: Track::default(),
            queue: VecDeque::new(),
            seen: HashSet::new(),
            disliked: HashSet::new(),
            current: Track::default(),
        }
    }

    /// The songs that lead the radio in turn; the first pass starts on the next [`Self::next_seed`].
    pub fn set_seeds(&mut self, seeds: Vec<Track>) {
        self.order = (0..seeds.len()).collect();
        self.cursor = self.order.len();
        self.seeds = seeds;
        self.cycle = -1;
        self.empty_mixes = 0;
    }

    /// Adds a song to those that lead the radio, at the end of this pass, as a
    /// like does while the liked songs' radio plays.
    ///
    /// ```
    /// use drift_core::{Mode, RadioQueue, SplitMix64, Track};
    /// let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::new(1));
    /// radio.set_seeds(vec![Track::new("a", "A", "")]);
    /// radio.next_seed();
    /// radio.add_seed(Track::new("b", "B", ""));
    /// assert_eq!(radio.next_seed().map(|t| t.id.as_str()), Some("b"));
    /// ```
    pub fn add_seed(&mut self, seed: Track) {
        self.order.push(self.seeds.len());
        self.seeds.push(seed);
    }

    /// Takes a song out of those that lead the radio. The last one stays, as
    /// a radio without seeds stops. True if it was taken out.
    ///
    /// ```
    /// use drift_core::{Mode, RadioQueue, SplitMix64, Track};
    /// let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::new(1));
    /// radio.set_seeds(vec![Track::new("a", "A", ""), Track::new("b", "B", "")]);
    /// assert!(radio.remove_seed("a"));
    /// assert_eq!(radio.next_seed().map(|t| t.id.as_str()), Some("b"));
    /// assert!(!radio.remove_seed("b"));
    /// ```
    pub fn remove_seed(&mut self, id: &str) -> bool {
        if self.seeds.len() < 2 {
            return false;
        }
        let Some(index) = self.seeds.iter().position(|seed| seed.id == id) else { return false };
        self.seeds.remove(index);
        if let Some(turn) = self.order.iter().position(|&i| i == index) {
            self.order.remove(turn);
            // The turns after it move up by one, so nobody's is skipped.
            self.cursor -= usize::from(turn < self.cursor);
        }
        for i in &mut self.order {
            *i -= usize::from(*i > index);
        }
        true
    }

    /// The next seed. A new pass reshuffles, and from the second pass on the
    /// playlist songs may play again. `None` without seeds (the C++ read out
    /// of range there).
    pub fn next_seed(&mut self) -> Option<&Track> {
        if self.seeds.is_empty() {
            return None;
        }
        if self.cursor >= self.order.len() {
            self.rng.shuffle(&mut self.order);
            self.cursor = 0;
            self.cycle += 1;
            // Every playlist song has led the radio once; let them play again.
            if self.cycle > 0 {
                for seed in &self.seeds {
                    self.seen.remove(&song_key(seed));
                }
            }
        }
        let seed = &self.seeds[self.order[self.cursor]];
        self.cursor += 1;
        Some(seed)
    }

    /// Queues up to [`Mode::per_seed`] tracks of `seed`'s mix that are new:
    /// not the seed, not seen (by [`song_key`]), not disliked. Once a whole
    /// pass found nothing new, or in [`Mode::Chain`] [`CHAIN_EMPTY_MIXES`] in
    /// a row, the seen set is forgotten so the radio may repeat rather than
    /// stop. In [`Mode::Chain`] the next seed becomes the newest queued track,
    /// or a random one of this mix if none was new.
    pub fn add_radio(&mut self, seed: &Track, mix: &[Track]) -> AddRadio {
        let mut update = AddRadio::default();
        let per_seed = self.mode.per_seed();
        for track in mix {
            if update.added == per_seed {
                break;
            }
            if track.id == seed.id {
                if self.current.id == track.id && self.current.title.is_empty() {
                    // A track from a drift:// link started as an id alone; its own mix names it.
                    self.current.title.clone_from(&track.title);
                    self.current.artist.clone_from(&track.artist);
                    self.seen.insert(song_key(track));
                    update.named_current = true;
                }
                continue;
            }
            // The one playing isn't to follow itself once the seen set was forgotten.
            if track.id == self.current.id || self.disliked.contains(&track.id) || !self.seen.insert(song_key(track)) {
                continue;
            }
            self.queue.push_back(track.clone());
            update.added += 1;
        }
        let chain = self.mode == Mode::Chain;
        self.empty_mixes = if update.added > 0 { 0 } else { self.empty_mixes + 1 };
        let enough = if chain { CHAIN_EMPTY_MIXES } else { self.seeds.len() };
        if self.empty_mixes > 0 && self.empty_mixes >= enough {
            self.seen.clear();
            if chain {
                // A song whose mixes are only itself would otherwise be queued over and over.
                self.seen.extend(self.queue.iter().map(song_key));
            }
            self.empty_mixes = 0;
            update.forgotten = true;
        }
        if chain && update.added > 0 {
            self.chain_seed = self.queue.back().cloned().unwrap_or_default();
        } else if chain && !mix.is_empty() {
            self.chain_seed = mix[self.rng.below(mix.len())].clone();
        }
        update
    }

    /// Starts a chain from `seed`: the next mix to follow is its own.
    pub fn set_chain_seed(&mut self, seed: Track) {
        self.chain_seed = seed;
    }

    /// Queues a seed itself ahead of its mix, unless it was seen or is
    /// disliked (a disliked seed still leads its mix). True if it was queued.
    ///
    /// ```
    /// use drift_core::{Mode, RadioQueue, SplitMix64, Track};
    /// let mut radio = RadioQueue::new(Mode::Chain, SplitMix64::new(1));
    /// let song = Track::new("a", "Song", "");
    /// assert!(radio.queue_seed(&song));
    /// assert!(!radio.queue_seed(&song));
    /// radio.dislike("b");
    /// assert!(!radio.queue_seed(&Track::new("b", "Other", "")));
    /// ```
    pub fn queue_seed(&mut self, seed: &Track) -> bool {
        if self.disliked.contains(&seed.id) || !self.seen.insert(song_key(seed)) {
            return false;
        }
        self.queue.push_back(seed.clone());
        true
    }

    /// Puts a track back at the head of the queue, as going back does with the one playing.
    pub fn push_front(&mut self, track: Track) {
        self.queue.push_front(track);
    }

    /// Queues a track at the end as it is, seen or not: the track a resumed
    /// playlist or genre plays before its songs come.
    pub fn push_back(&mut self, track: Track) {
        self.queue.push_back(track);
    }

    /// Puts a track back into the queue at `index`, or at the end if that is past it.
    ///
    /// ```
    /// use drift_core::{Mode, RadioQueue, SplitMix64, Track};
    /// let mut radio = RadioQueue::new(Mode::Chain, SplitMix64::new(1));
    /// for (index, id) in [(0, "a"), (0, "b"), (1, "c"), (9, "d")] {
    ///     radio.insert_at(index, Track::new(id, "", ""));
    /// }
    /// let ids: Vec<&str> = radio.queue().iter().map(|t| t.id.as_str()).collect();
    /// assert_eq!(ids, ["b", "c", "a", "d"]);
    /// ```
    pub fn insert_at(&mut self, index: usize, track: Track) {
        self.queue.insert(index.min(self.queue.len()), track);
    }

    /// Notes a song as heard, so no mix queues it again.
    pub fn mark_seen(&mut self, track: &Track) {
        self.seen.insert(song_key(track));
    }

    /// Switches what the radio plays from, which sets how many tracks of each mix follow a seed.
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// True once [`Self::set_seeds`] gave it songs to lead.
    pub fn has_seeds(&self) -> bool {
        !self.seeds.is_empty()
    }

    /// Takes the upcoming track at `index` out of the queue.
    pub fn take_at(&mut self, index: usize) -> Option<Track> {
        self.queue.remove(index)
    }

    /// Empties the queue and forgets its tracks as seen: they were never
    /// heard, so other mixes may bring them back.
    ///
    /// ```
    /// use drift_core::{Mode, RadioQueue, SplitMix64, Track};
    /// let mut radio = RadioQueue::new(Mode::Chain, SplitMix64::new(1));
    /// let song = Track::new("a", "Song", "");
    /// radio.queue_seed(&song);
    /// radio.drop_unheard();
    /// assert!(radio.queue().is_empty());
    /// assert!(radio.queue_seed(&song));
    /// ```
    pub fn drop_unheard(&mut self) {
        for track in self.queue.drain(..) {
            self.seen.remove(&song_key(&track));
        }
    }

    /// Takes back a dislike, as picking the track by hand does. True if it was disliked.
    pub fn undislike(&mut self, id: &str) -> bool {
        self.disliked.remove(id)
    }

    /// True if the video is kept out of every radio.
    pub fn is_disliked(&self, id: &str) -> bool {
        self.disliked.contains(id)
    }

    /// The disliked video ids, for saving.
    pub fn disliked(&self) -> &HashSet<String> {
        &self.disliked
    }

    /// The songs that lead the radio in turn.
    pub fn seeds(&self) -> &[Track] {
        &self.seeds
    }

    /// Takes the next track to play off the queue.
    pub fn pop_next(&mut self) -> Option<Track> {
        self.queue.pop_front()
    }

    /// Sets the track playing now.
    pub fn set_current(&mut self, track: Track) {
        self.current = track;
    }

    /// Keeps a video out of every radio from now on, and takes it off the queue.
    pub fn dislike(&mut self, id: impl Into<String>) {
        let id = id.into();
        self.queue.retain(|track| track.id != id);
        self.disliked.insert(id);
    }

    /// Forgets the queue and what was seen, as a new radio starts.
    pub fn clear(&mut self) {
        self.queue.clear();
        self.seen.clear();
    }

    /// The upcoming tracks.
    pub fn queue(&self) -> &VecDeque<Track> {
        &self.queue
    }

    /// Song keys that won't be queued again.
    pub fn seen(&self) -> &HashSet<String> {
        &self.seen
    }

    /// The track playing now.
    pub fn current(&self) -> &Track {
        &self.current
    }

    /// The mode the radio plays in.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The seed a song's radio fetches its next mix for.
    pub fn chain_seed(&self) -> &Track {
        &self.chain_seed
    }

    /// Completed shuffle passes, -1 before the first seed.
    pub fn cycle(&self) -> i64 {
        self.cycle
    }

    /// Mixes in a row that had nothing new.
    pub fn empty_mixes(&self) -> usize {
        self.empty_mixes
    }
}
