//! macOS: `drift://play/<id>` links, which macOS hands a running app (or one
//! it launches for the link) as a `GURL` Apple event rather than an argument,
//! as `main.cpp` takes them through `QFileOpenEvent`. winit doesn't pass the
//! event on, so Drift answers it itself, as Info.plist's `CFBundleURLTypes`
//! promises.
//!
//! AppKit installs its own handlers while the app finishes launching, after
//! which the one for the link that launched Drift is sent, so the handler is
//! put in place again on `NSApplicationWillFinishLaunchingNotification`.
// Objective-C messaging is unsafe throughout.
#![allow(unsafe_code)]

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{AnyThread, define_class, msg_send, sel};
use objc2_app_kit::NSApplicationWillFinishLaunchingNotification;
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter};

use crate::app::post;

/// `kInternetEventClass` and `kAEGetURL`, both 'GURL'.
const GET_URL: u32 = u32::from_be_bytes(*b"GURL");
/// `keyDirectObject`, '----': the link itself.
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "DriftLinkHandler"]
    struct Handler;

    impl Handler {
        #[unsafe(method(handleGetURL:withReplyEvent:))]
        fn handle(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            // SAFETY: paramDescriptorForKeyword: takes an AEKeyword, a FourCharCode (UInt32).
            let link: Option<Retained<NSAppleEventDescriptor>> =
                unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT] };
            if let Some(link) = link.and_then(|link| link.stringValue()) {
                let link = link.to_string();
                post(move |app| app.launched(&link));
            }
        }
    }
);

fn install(handler: &Handler) {
    let manager = NSAppleEventManager::sharedAppleEventManager();
    // SAFETY: the handler answers the selector with the signature Apple events are sent with, and
    // lives for the rest of the process (it is never released); class and id are FourCharCodes.
    unsafe {
        let _: () = msg_send![
            &*manager,
            setEventHandler: handler,
            andSelector: sel!(handleGetURL:withReplyEvent:),
            forEventClass: GET_URL,
            andEventID: GET_URL
        ];
    }
}

/// Takes `drift://` links from now on, and the one Drift was launched for.
pub fn start() {
    // SAFETY: a plain NSObject subclass with no instance variables.
    let handler: Retained<Handler> = unsafe { msg_send![Handler::alloc(), init] };
    install(&handler);
    let again = handler.clone();
    let block = RcBlock::new(move |_: NonNull<NSNotification>| install(&again));
    // SAFETY: the name is AppKit's constant; with no queue the block runs on the posting thread,
    // the main one, as AppKit posts it while launching.
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationWillFinishLaunchingNotification),
            None,
            None,
            &block,
        )
    };
    // Both stay for as long as Drift runs.
    std::mem::forget(observer);
    std::mem::forget(handler);
}
