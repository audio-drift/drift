//! Windows: the System Media Transport Controls, global hotkeys, the
//! installer's mutex and the `drift://` scheme, as `smtc.cpp` and `main.cpp`
//! do them for the C++ app.
//!
//! The controls come from a `MediaPlayer` with its own playback switched
//! off, the way a desktop app gets them without a window handle; mpv does
//! the playing. The hotkeys are the media keys, since SMTC alone doesn't get
//! them to Drift on every machine, and Alt combos by WASD for keyboards
//! without them (CS2 leaves Alt unbound; Alt+Z is NVIDIA's overlay). A key
//! another app already holds is left to it.

use std::sync::Arc;
use std::sync::mpsc;

use drift_radio::engine::changed;
use drift_radio::{Command, CommandSender, Snapshot};
use windows::Foundation::{TypedEventHandler, Uri};
use windows::Media::Playback::MediaPlayer;
use windows::Media::{
    AutoRepeatModeChangeRequestedEventArgs, MediaPlaybackAutoRepeatMode, MediaPlaybackStatus, MediaPlaybackType,
    SystemMediaTransportControls, SystemMediaTransportControlsButton,
    SystemMediaTransportControlsButtonPressedEventArgs,
};
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::core::HSTRING;

use crate::app::Others;

/// drift.iss's SetupMutex: the installer is replacing Drift's files right now.
pub fn setup_running() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
    use windows_sys::Win32::System::Threading::OpenMutexW;
    let name: Vec<u16> = "DriftSetup\0".encode_utf16().collect();
    #[allow(unsafe_code)]
    // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call, and a handle it
    // returns is closed once, here.
    unsafe {
        let setup = OpenMutexW(SYNCHRONIZE, 0, name.as_ptr());
        if setup.is_null() {
            return false;
        }
        CloseHandle(setup);
    }
    true
}

/// drift.iss registers `drift://` links; the portable zip has only this, and may have been moved.
pub fn register_scheme() {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let Ok(exe) = std::env::current_exe() else { return };
    let Ok((scheme, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(r"Software\Classes\drift") else { return };
    let command: String =
        scheme.open_subkey(r"shell\open\command").and_then(|key| key.get_value("")).unwrap_or_default();
    let registered = command.split('"').nth(1).is_some_and(|path| std::path::Path::new(path).is_file());
    if registered {
        return;
    }
    let _ = scheme.set_value("", &"URL:Drift");
    let _ = scheme.set_value("URL Protocol", &"");
    if let Ok((open, _)) = scheme.create_subkey(r"shell\open\command") {
        let _ = open.set_value("", &format!("\"{}\" \"%1\"", exe.display()));
    }
}

/// The controls and the hotkeys; they go when it is dropped.
pub struct Media {
    _hotkeys: Option<std::thread::JoinHandle<()>>,
}

/// Starts the controls on a thread of their own, which hears each snapshot, and the hotkeys on another.
pub fn start(engine: CommandSender, others: &Others) -> Media {
    let (send, receive) = mpsc::channel::<Arc<Snapshot>>();
    let buttons = engine.clone();
    let _ = std::thread::Builder::new().name("smtc".into()).spawn(move || {
        let controls = match controls(buttons) {
            Ok(controls) => controls,
            Err(e) => {
                eprintln!("drift: no Windows media controls: {e}");
                drift_radio::log::note("smtc", &format!("no Windows media controls: {e}"));
                return;
            }
        };
        // What the controls were told last, so the first snapshot of any kind tells them.
        let mut repeat = None;
        for view in receive {
            if view.changed(changed::CURRENT | changed::PLAYING) {
                // The flyout just shows stale details if this fails; playback is unaffected.
                let _ = update(&controls.1, &view);
            }
            if repeat != Some(view.repeat) {
                repeat = Some(view.repeat);
                let mode =
                    if view.repeat { MediaPlaybackAutoRepeatMode::Track } else { MediaPlaybackAutoRepeatMode::None };
                let _ = controls.1.SetAutoRepeatMode(mode);
            }
        }
        drop(controls);
    });
    others.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(Arc::new(move |view: &Arc<Snapshot>| {
        let _ = send.send(Arc::clone(view));
    }));
    Media { _hotkeys: hotkeys(engine) }
}

fn controls(engine: CommandSender) -> windows::core::Result<(MediaPlayer, SystemMediaTransportControls)> {
    let player = MediaPlayer::new()?;
    player.CommandManager()?.SetIsEnabled(false)?;
    let controls = player.SystemMediaTransportControls()?;
    controls.SetIsEnabled(true)?;
    controls.SetIsPlayEnabled(true)?;
    controls.SetIsPauseEnabled(true)?;
    controls.SetIsNextEnabled(true)?;
    controls.SetIsPreviousEnabled(true)?;
    // Repeating the track is "Track"; the radio never ends, so "List" is taken as off.
    let repeat = engine.clone();
    controls.AutoRepeatModeChangeRequested(&TypedEventHandler::<
        SystemMediaTransportControls,
        AutoRepeatModeChangeRequestedEventArgs,
    >::new(move |_, args| {
        if let Some(args) = args.as_ref() {
            repeat.send(Command::SetRepeat(args.RequestedAutoRepeatMode()? == MediaPlaybackAutoRepeatMode::Track));
        }
        Ok(())
    }))?;
    // Windows calls this on a thread of its own; the engine takes commands from any.
    controls.ButtonPressed(&TypedEventHandler::<
        SystemMediaTransportControls,
        SystemMediaTransportControlsButtonPressedEventArgs,
    >::new(move |_, args| {
        if let Some(args) = args.as_ref() {
            let button = args.Button()?;
            let command = match button {
                SystemMediaTransportControlsButton::Next => Some(Command::Next),
                SystemMediaTransportControlsButton::Previous => Some(Command::Previous),
                SystemMediaTransportControlsButton::Play => Some(Command::Play),
                SystemMediaTransportControlsButton::Pause => Some(Command::Pause),
                _ => None,
            };
            if let Some(command) = command {
                engine.send(command);
            }
        }
        Ok(())
    }))?;
    Ok((player, controls))
}

fn update(controls: &SystemMediaTransportControls, view: &Snapshot) -> windows::core::Result<()> {
    let track = &view.current;
    controls.SetPlaybackStatus(if track.id.is_empty() {
        MediaPlaybackStatus::Stopped
    } else if view.playing {
        MediaPlaybackStatus::Playing
    } else {
        MediaPlaybackStatus::Paused
    })?;
    let display = controls.DisplayUpdater()?;
    display.ClearAll()?;
    if !track.id.is_empty() {
        display.SetType(MediaPlaybackType::Music)?;
        let music = display.MusicProperties()?;
        music.SetTitle(&HSTRING::from(track.title.as_str()))?;
        music.SetArtist(&HSTRING::from(track.artist.as_str()))?;
        let cover = Uri::CreateUri(&HSTRING::from(format!("https://i.ytimg.com/vi/{}/mqdefault.jpg", track.id)))?;
        display.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&cover)?)?;
    }
    display.Update()
}

/// RegisterHotKey without a window posts WM_HOTKEY to the registering thread's queue, so the
/// keys get a thread with a message loop of their own.
fn hotkeys(engine: CommandSender) -> Option<std::thread::JoinHandle<()>> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_NOREPEAT, RegisterHotKey, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

    let keys: [(u32, u32, Command); 7] = [
        (MOD_NOREPEAT, u32::from(VK_MEDIA_PLAY_PAUSE), Command::TogglePause),
        (MOD_NOREPEAT, u32::from(VK_MEDIA_NEXT_TRACK), Command::Next),
        (MOD_NOREPEAT, u32::from(VK_MEDIA_PREV_TRACK), Command::Previous),
        (MOD_ALT | MOD_NOREPEAT, u32::from(b'X'), Command::TogglePause),
        (MOD_ALT | MOD_NOREPEAT, u32::from(b'C'), Command::Next),
        // Volume repeats while held. The keyboard's own volume keys stay with Windows.
        (MOD_ALT, u32::from(b'V'), Command::ChangeVolume(-5)),
        (MOD_ALT, u32::from(b'B'), Command::ChangeVolume(5)),
    ];
    std::thread::Builder::new()
        .name("hotkeys".into())
        .spawn(move || {
            #[allow(unsafe_code)]
            // SAFETY: plain Win32 calls with no pointers but `message`, a MSG owned by this frame
            // that GetMessageW fills; the hotkeys belong to this thread, which never ends before Drift.
            unsafe {
                for (id, (modifiers, code, _)) in keys.iter().enumerate() {
                    if RegisterHotKey(std::ptr::null_mut(), id as i32, *modifiers, *code) == 0 {
                        eprintln!("drift: couldn't take hotkey {modifiers:#x}+{code:#x}, another app holds it");
                        drift_radio::log::note(
                            "smtc",
                            &format!("couldn't take hotkey {modifiers:#x}+{code:#x}, another app holds it"),
                        );
                    }
                }
                let mut message: MSG = std::mem::zeroed();
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                    if message.message == WM_HOTKEY
                        && let Some((_, _, command)) = keys.get(message.wParam)
                    {
                        engine.send(command.clone());
                    }
                }
            }
        })
        .ok()
}
