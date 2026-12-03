//! The tracking camera through AVFoundation.

use crate::{Error, Frame, HEIGHT, Result, WIDTH};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput,
    AVCaptureOutput, AVCaptureSession, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeVideo,
};
use objc2_core_media::{CMClock, CMSampleBuffer, CMVideoFormatDescriptionGetDimensions};
use objc2_core_video::{
    CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferGetWidthOfPlane, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, channel, sync_channel};
use std::time::{Duration, SystemTime};

/// Chosen by USB id (04f2, b7f4), which AVFoundation shows in the model name.
const MODEL: &str = "VendorID_1266 ProductID_47092";

struct Sink {
    frames: SyncSender<Frame>,
    stopped: SyncSender<()>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and there is no Drop.
    #[unsafe(super(NSObject))]
    #[ivars = Sink]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Delegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn output(&self, _: &AVCaptureOutput, buffer: &CMSampleBuffer, _: &AVCaptureConnection) {
            let Some(frame) = copy(buffer) else { return };
            if let Err(TrySendError::Disconnected(_)) = self.ivars().frames.try_send(frame) {
                let _ = self.ivars().stopped.try_send(());
            }
        }
    }
);

impl Delegate {
    fn new(sink: Sink) -> Retained<Self> {
        let this = Self::alloc().set_ivars(sink);
        unsafe { msg_send![super(this), init] }
    }
}

/// Brightness plane and capture time.
fn copy(buffer: &CMSampleBuffer) -> Option<Frame> {
    let age = unsafe {
        CMClock::host_time_clock().time().seconds() - buffer.presentation_time_stamp().seconds()
    };
    let captured = SystemTime::now() - Duration::try_from_secs_f64(age).ok()?;
    let image = unsafe { buffer.image_buffer() }?;
    let flags = CVPixelBufferLockFlags::ReadOnly;
    if unsafe { CVPixelBufferLockBaseAddress(&image, flags) } != 0 {
        return None;
    }
    let size = (
        CVPixelBufferGetWidthOfPlane(&image, 0),
        CVPixelBufferGetHeightOfPlane(&image, 0),
    );
    let stride = CVPixelBufferGetBytesPerRowOfPlane(&image, 0);
    let base = CVPixelBufferGetBaseAddressOfPlane(&image, 0).cast::<u8>();
    let mut luma = None;
    if size == (2 * WIDTH, HEIGHT) && stride >= 2 * WIDTH && !base.is_null() {
        let mut out = Vec::with_capacity(2 * WIDTH * HEIGHT);
        for y in 0..HEIGHT {
            // SAFETY: the buffer is locked and holds HEIGHT rows of `stride` bytes.
            out.extend_from_slice(unsafe {
                std::slice::from_raw_parts(base.add(y * stride), 2 * WIDTH)
            });
        }
        luma = Some(out);
    }
    unsafe { CVPixelBufferUnlockBaseAddress(&image, flags) };
    Some(Frame {
        captured,
        luma: luma?,
    })
}

pub(crate) fn open() -> Result<Receiver<Frame>> {
    let (send, receive) = sync_channel(1);
    let (ready, started) = channel();
    // AVFoundation objects stay on the thread that made them.
    std::thread::spawn(move || {
        let (stopped, stop) = sync_channel(1);
        match start(Sink {
            frames: send,
            stopped,
        }) {
            Ok((session, _delegate)) => {
                let _ = ready.send(Ok(()));
                let _ = stop.recv();
                unsafe { session.stopRunning() };
            }
            Err(e) => {
                let _ = ready.send(Err(e));
            }
        }
    });
    started
        .recv()
        .map_err(|_| Error::Camera("the camera thread ended".into()))??;
    Ok(receive)
}

fn start(sink: Sink) -> Result<(Retained<AVCaptureSession>, Retained<Delegate>)> {
    let video = unsafe { AVMediaTypeVideo }.ok_or(Error::NoCamera)?;
    if !allowed(video) {
        return Err(Error::Denied);
    }
    #[allow(deprecated)] // Simplest way to list everything, built-in or not.
    let devices = unsafe { AVCaptureDevice::devicesWithMediaType(video) };
    let camera = devices
        .iter()
        .find(|d| unsafe { d.modelID() }.to_string().contains(MODEL))
        .ok_or(Error::NoCamera)?;
    let format = unsafe { camera.formats() }
        .iter()
        .find(|f| {
            let size = unsafe { CMVideoFormatDescriptionGetDimensions(&f.formatDescription()) };
            let fast = unsafe { f.videoSupportedFrameRateRanges() }
                .iter()
                .any(|r| unsafe { r.maxFrameRate() } > 59.0);
            (size.width, size.height) == (2 * WIDTH as i32, HEIGHT as i32) && fast
        })
        .ok_or(Error::NoFormat)?;

    let camera_error = |e: Retained<objc2_foundation::NSError>| {
        Error::Camera(e.localizedDescription().to_string())
    };
    let session = unsafe { AVCaptureSession::new() };
    let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&camera) }
        .map_err(camera_error)?;
    let output = unsafe { AVCaptureVideoDataOutput::new() };
    let delegate = Delegate::new(sink);
    let queue = DispatchQueue::new("slens.camera", DispatchQueueAttr::SERIAL);
    let number = |n: u32| -> Retained<AnyObject> { NSNumber::new_u32(n).into() };
    let keys: [&NSString; 3] = unsafe {
        [
            kCVPixelBufferPixelFormatTypeKey.as_ref(),
            kCVPixelBufferWidthKey.as_ref(),
            kCVPixelBufferHeightKey.as_ref(),
        ]
    };
    let settings = NSDictionary::from_retained_objects(
        &keys,
        &[
            number(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange),
            number(2 * WIDTH as u32),
            number(HEIGHT as u32),
        ],
    );
    unsafe {
        output.setVideoSettings(Some(&settings));
        output.setAlwaysDiscardsLateVideoFrames(true);
        output.setSampleBufferDelegate_queue(
            Some(ProtocolObject::from_ref(&*delegate)),
            Some(&queue),
        );
        session.beginConfiguration();
        if !session.canAddInput(&input) || !session.canAddOutput(&output) {
            return Err(Error::Camera("the camera is not usable right now".into()));
        }
        session.addInput(&input);
        session.addOutput(&output);
        camera.lockForConfiguration().map_err(camera_error)?;
        camera.setActiveFormat(&format);
        session.commitConfiguration();
        // Starting before unlocking keeps the session from choosing its own format.
        session.startRunning();
        camera.unlockForConfiguration();
    }
    Ok((session, delegate))
}

fn allowed(video: &NSString) -> bool {
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(video) };
    if status != AVAuthorizationStatus::NotDetermined {
        return status == AVAuthorizationStatus::Authorized;
    }
    let (send, receive) = channel();
    let answer = RcBlock::new(move |ok: Bool| {
        let _ = send.send(ok.as_bool());
    });
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &answer) };
    receive.recv().unwrap_or(false)
}
