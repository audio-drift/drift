//! macOS: Now Playing in Control Center and the media keys, through
//! MediaPlayer.framework, as `nowplaying.mm` sets them up for the C++ app.
//! mpv runs with `--input-media-keys=no`, so the keys come here.
//!
//! The info is updated on Slint's thread, from each snapshot, the position
//! too: macOS has no signal for a seek alone. The cover is fetched once per
//! track on a thread of its own and shown when it arrives.
// Every call into MediaPlayer.framework is unsafe in objc2's bindings; each is
// a plain message send with valid arguments, made on the main thread.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use drift_radio::engine::changed;
use drift_radio::{Command, CommandSender};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::NSImage;
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSData, NSDictionary, NSNumber, NSString};
use objc2_media_player::{
    MPChangePlaybackPositionCommandEvent, MPChangeRepeatModeCommandEvent, MPMediaItemArtwork,
    MPMediaItemPropertyArtist, MPMediaItemPropertyArtwork, MPMediaItemPropertyPlaybackDuration,
    MPMediaItemPropertyTitle, MPNowPlayingInfoCenter, MPNowPlayingInfoPropertyElapsedPlaybackTime,
    MPNowPlayingInfoPropertyPlaybackRate, MPNowPlayingPlaybackState, MPRemoteCommand, MPRemoteCommandCenter,
    MPRemoteCommandEvent, MPRemoteCommandHandlerStatus, MPRepeatType,
};

use crate::app::{App, post};

/// The cover shown with the track it was fetched for.
#[derive(Default)]
struct Artwork {
    id: String,
    artwork: Option<Retained<MPMediaItemArtwork>>,
}

thread_local! {
    static ARTWORK: RefCell<Artwork> = RefCell::default();
    /// The repeat mode macOS was told last.
    static REPEAT: Cell<Option<bool>> = const { Cell::new(None) };
}

fn handle(command: &MPRemoteCommand, engine: CommandSender, make: fn() -> Command) {
    let block = RcBlock::new(move |_: NonNull<MPRemoteCommandEvent>| {
        engine.send(make());
        MPRemoteCommandHandlerStatus::Success
    });
    // SAFETY: the block lives as long as the command keeps it; it only sends a command.
    unsafe {
        command.addTargetWithHandler(&block);
    }
}

fn object<T: objc2::Message>(value: Retained<T>) -> Retained<AnyObject> {
    // SAFETY: every Objective-C object is an AnyObject.
    unsafe { Retained::cast_unchecked(value) }
}

/// Takes the media keys and Control Center's buttons, and keeps Now Playing up to date.
pub fn start(app: &Rc<App>) {
    let engine = app.sender();
    // SAFETY: the shared command center exists for the app's whole life.
    unsafe {
        let commands = MPRemoteCommandCenter::sharedCommandCenter();
        handle(&commands.togglePlayPauseCommand(), engine.clone(), || Command::TogglePause);
        handle(&commands.playCommand(), engine.clone(), || Command::Play);
        handle(&commands.pauseCommand(), engine.clone(), || Command::Pause);
        handle(&commands.nextTrackCommand(), engine.clone(), || Command::Next);
        handle(&commands.previousTrackCommand(), engine.clone(), || Command::Previous);
        let seek = RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
            // SAFETY: this command's events are position changes.
            let event = event.cast::<MPChangePlaybackPositionCommandEvent>();
            let seconds = event.as_ref().positionTime();
            engine.send(Command::SeekTo(seconds as i64));
            MPRemoteCommandHandlerStatus::Success
        });
        commands.changePlaybackPositionCommand().addTargetWithHandler(&seek);
        // Repeating the track is "One"; the radio never ends, so "All" is taken as off.
        let repeat_engine = app.sender();
        let repeat = RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
            // SAFETY: this command's events are repeat mode changes.
            let event = event.cast::<MPChangeRepeatModeCommandEvent>();
            repeat_engine.send(Command::SetRepeat(event.as_ref().repeatType() == MPRepeatType::One));
            MPRemoteCommandHandlerStatus::Success
        });
        commands.changeRepeatModeCommand().addTargetWithHandler(&repeat);
    }

    app.follow(Box::new(|_, view| {
        if REPEAT.get() != Some(view.repeat) {
            REPEAT.set(Some(view.repeat));
            let repeat = if view.repeat { MPRepeatType::One } else { MPRepeatType::Off };
            // SAFETY: the shared command center exists for the app's whole life.
            unsafe {
                MPRemoteCommandCenter::sharedCommandCenter().changeRepeatModeCommand().setCurrentRepeatType(repeat)
            };
        }
        if !view.changed(changed::CURRENT | changed::PLAYING | changed::DURATION | changed::POSITION) {
            return;
        }
        let id = view.current.id.clone();
        if view.changed(changed::CURRENT) && !id.is_empty() && ARTWORK.with_borrow(|a| a.id != id) {
            ARTWORK.set(Artwork { id: id.clone(), artwork: None });
            std::thread::spawn(move || {
                let Some(jpeg) = drift_radio::net::cover_jpeg(&id) else { return };
                post(move |app| {
                    // Skipped on while it loaded.
                    if ARTWORK.with_borrow(|a| a.id != id) {
                        return;
                    }
                    ARTWORK.with_borrow_mut(|a| a.artwork = artwork(&jpeg));
                    update(&app.engine.snapshot());
                });
            });
        }
        update(view);
    }));
}

fn artwork(jpeg: &[u8]) -> Option<Retained<MPMediaItemArtwork>> {
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(jpeg))?;
    let size = image.size();
    let handler = RcBlock::new(move |_: CGSize| NonNull::from(&*image));
    // SAFETY: the handler returns the image it holds, which lives as long as the block.
    Some(unsafe { MPMediaItemArtwork::initWithBoundsSize_requestHandler(MPMediaItemArtwork::alloc(), size, &handler) })
}

fn update(view: &drift_radio::Snapshot) {
    // SAFETY: the default center exists for the app's whole life; the keys are the framework's own.
    unsafe {
        let center = MPNowPlayingInfoCenter::defaultCenter();
        let track = &view.current;
        if track.id.is_empty() {
            center.setNowPlayingInfo(None);
            center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
            return;
        }
        let mut keys: Vec<&NSString> = vec![
            MPMediaItemPropertyTitle,
            MPMediaItemPropertyArtist,
            MPMediaItemPropertyPlaybackDuration,
            MPNowPlayingInfoPropertyElapsedPlaybackTime,
            MPNowPlayingInfoPropertyPlaybackRate,
        ];
        let mut values = vec![
            object(NSString::from_str(&track.title)),
            object(NSString::from_str(&track.artist)),
            object(NSNumber::new_f64(view.duration as f64)),
            object(NSNumber::new_f64(view.position as f64)),
            object(NSNumber::new_f64(if view.playing { 1.0 } else { 0.0 })),
        ];
        let artwork = ARTWORK.with_borrow(|a| a.artwork.clone().filter(|_| a.id == track.id));
        if let Some(artwork) = artwork {
            keys.push(MPMediaItemPropertyArtwork);
            values.push(object(artwork));
        }
        let info = NSDictionary::from_retained_objects(&keys, &values);
        center.setNowPlayingInfo(Some(&info));
        // macOS takes this, not the rate, as what the play/pause key should do.
        center.setPlaybackState(if view.playing {
            MPNowPlayingPlaybackState::Playing
        } else {
            MPNowPlayingPlaybackState::Paused
        });
    }
}
