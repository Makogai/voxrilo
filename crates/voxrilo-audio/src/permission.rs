//! macOS plays silence to apps without the microphone permission, so it has to
//! be asked for and checked before listening.

use crate::AudioError;
use block2::RcBlock;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use std::{sync::mpsc::channel, time::Duration};

/// How long the question may stay open.
const ANSWER_TIME: Duration = Duration::from_secs(60);

/// Asks the user once; later calls return their answer at once.
pub fn ask() -> Result<(), AudioError> {
    // SAFETY: a constant of the framework, and calls that any thread may make.
    let allowed = unsafe {
        let Some(audio) = AVMediaTypeAudio else {
            return Ok(());
        };
        match AVCaptureDevice::authorizationStatusForMediaType(audio) {
            AVAuthorizationStatus::Authorized => true,
            AVAuthorizationStatus::NotDetermined => {
                let (answer, answered) = channel();
                let done = RcBlock::new(move |allowed: objc2::runtime::Bool| {
                    // Fails only if nobody waits any more.
                    let _ = answer.send(allowed.as_bool());
                });
                AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &done);
                answered.recv_timeout(ANSWER_TIME).unwrap_or(false)
            }
            _ => false,
        }
    };
    if allowed {
        Ok(())
    } else {
        Err(AudioError::PermissionDenied)
    }
}
