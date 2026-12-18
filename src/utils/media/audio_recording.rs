//! Recording of audio clips.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use futures_channel::oneshot;
use futures_util::future::{self, Either};
use gst::prelude::*;
use gtk::glib;
use tempfile::NamedTempFile;
use tracing::warn;

use crate::utils::{File, create_tmp_file_with_suffix};

/// The duration of a single level sample.
const LEVEL_INTERVAL: Duration = Duration::from_millis(100);
/// The timeout when waiting for the recording to finish.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// An event emitted while recording audio.
#[derive(Debug, Clone)]
pub(crate) enum RecorderEvent {
    /// The current input level, between 0 and 1.
    Level(f32),
    /// An error occurred while recording.
    Error(String),
}

/// An error that occurred while recording audio.
#[derive(Debug, thiserror::Error)]
pub(crate) enum AudioRecorderError {
    /// The temporary recording file could not be created.
    #[error("Could not create temporary recording file: {0}")]
    TempFile(String),
    /// The recording pipeline could not be initialized.
    #[error("Could not initialize audio recording: {0}")]
    Init(String),
    /// The recording could not be finished.
    #[error("Could not finish recording: {0}")]
    Stop(String),
}

/// A recording session that writes an Ogg/Opus file.
pub(crate) struct AudioRecorder {
    pipeline: gst::Pipeline,
    _bus_guard: gst::bus::BusWatchGuard,
    file: Arc<NamedTempFile>,
    stopping: Rc<Cell<bool>>,
    stop_tx: Rc<RefCell<Option<oneshot::Sender<Result<(), String>>>>>,
}

impl std::fmt::Debug for AudioRecorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioRecorder")
            .field("file", &self.file.path())
            .finish_non_exhaustive()
    }
}

impl AudioRecorder {
    /// Start recording audio from the default input device.
    pub(crate) fn start(
        on_event: impl Fn(RecorderEvent) + 'static,
    ) -> Result<Self, AudioRecorderError> {
        let file = create_tmp_file_with_suffix(".ogg")
            .map_err(|error| AudioRecorderError::TempFile(error.to_string()))?;
        let path = file.path().to_path_buf();

        let pipeline = gst::Pipeline::new();
        let source = gst::ElementFactory::make("autoaudiosrc")
            .build()
            .map_err(|error| AudioRecorderError::Init(error.to_string()))?;
        let convert = gst::ElementFactory::make("audioconvert")
            .build()
            .map_err(|error| AudioRecorderError::Init(error.to_string()))?;
        let resample = gst::ElementFactory::make("audioresample")
            .build()
            .map_err(|error| AudioRecorderError::Init(error.to_string()))?;
        let caps = gst::Caps::builder("audio/x-raw")
            .field("format", "S16LE")
            .field("rate", 48_000i32)
            .field("channels", 1i32)
            .build();
        let capsfilter = gst::ElementFactory::make("capsfilter")
            .property("caps", &caps)
            .build()
            .map_err(|error| AudioRecorderError::Init(error.to_string()))?;
        let level = gst::ElementFactory::make("level")
            .name("level")
            .property("interval", LEVEL_INTERVAL.as_nanos() as u64)
            .build()
            .map_err(|error| AudioRecorderError::Init(error.to_string()))?;
        let encoder = gst::ElementFactory::make("opusenc")
            .property("bitrate", 24_000i32)
            .build()
            .map_err(|error| AudioRecorderError::Init(error.to_string()))?;
        let muxer = gst::ElementFactory::make("oggmux")
            .build()
            .map_err(|error| AudioRecorderError::Init(error.to_string()))?;
        let sink = gst::ElementFactory::make("filesink")
            .property("location", path)
            .build()
            .map_err(|error| AudioRecorderError::Init(error.to_string()))?;

        pipeline
            .add_many([
                &source,
                &convert,
                &resample,
                &capsfilter,
                &level,
                &encoder,
                &muxer,
                &sink,
            ])
            .map_err(|error| AudioRecorderError::Init(error.to_string()))?;
        gst::Element::link_many([
            &source,
            &convert,
            &resample,
            &capsfilter,
            &level,
            &encoder,
            &muxer,
            &sink,
        ])
        .map_err(|error| AudioRecorderError::Init(error.to_string()))?;

        let bus = pipeline
            .bus()
            .ok_or_else(|| AudioRecorderError::Init("Pipeline has no bus".to_owned()))?;

        let stopping = Rc::new(Cell::new(false));
        let stop_tx = Rc::new(RefCell::new(None::<oneshot::Sender<Result<(), String>>>));

        let bus_guard = {
            let stopping = stopping.clone();
            let stop_tx = stop_tx.clone();
            bus.add_watch_local(move |_, message| match message.view() {
                gst::MessageView::Eos(_) => {
                    if let Some(sender) = stop_tx.borrow_mut().take() {
                        let _ = sender.send(Ok(()));
                    } else if !stopping.get() {
                        on_event(RecorderEvent::Error(
                            "Recording ended unexpectedly".to_owned(),
                        ));
                    }
                    glib::ControlFlow::Break
                }
                gst::MessageView::Error(error) => {
                    let message = error.to_string();
                    warn!("Voice recording error: {message}");

                    if let Some(sender) = stop_tx.borrow_mut().take() {
                        let _ = sender.send(Err(message.clone()));
                    }
                    if !stopping.get() {
                        on_event(RecorderEvent::Error(message));
                    }
                    glib::ControlFlow::Break
                }
                gst::MessageView::Element(element) => {
                    if let Some(structure) = element.structure()
                        && structure.has_name("level")
                        && let Ok(rms_array) = structure.get::<&glib::ValueArray>("rms")
                        && let Ok(rms) = rms_array[0].get::<f64>()
                    {
                        let db = if rms.is_nan() { -60.0 } else { rms };
                        let level = ((db + 60.0) / 60.0).clamp(0.0, 1.0) as f32;
                        on_event(RecorderEvent::Level(level));
                    }
                    glib::ControlFlow::Continue
                }
                _ => glib::ControlFlow::Continue,
            })
        }
        .map_err(|error| AudioRecorderError::Init(error.to_string()))?;

        pipeline
            .set_state(gst::State::Playing)
            .map_err(|error| AudioRecorderError::Init(error.to_string()))?;

        Ok(Self {
            pipeline,
            _bus_guard: bus_guard,
            file: Arc::new(file),
            stopping,
            stop_tx,
        })
    }

    /// Finish the recording and return the recorded file.
    pub(crate) async fn stop(self) -> Result<File, AudioRecorderError> {
        self.stopping.set(true);

        let (sender, receiver) = oneshot::channel();
        self.stop_tx.replace(Some(sender));

        if !self.pipeline.send_event(gst::event::Eos::new()) {
            let _ = self.pipeline.set_state(gst::State::Null);
            return Err(AudioRecorderError::Stop(
                "Could not send end-of-stream event".to_owned(),
            ));
        }

        let result = match future::select(receiver, glib::timeout_future(STOP_TIMEOUT)).await {
            Either::Left((Ok(Ok(())), _)) => Ok(()),
            Either::Left((Ok(Err(error)), _)) => Err(AudioRecorderError::Stop(error)),
            Either::Left((Err(_), _)) => Err(AudioRecorderError::Stop(
                "Recording task was canceled".to_owned(),
            )),
            Either::Right(_) => Err(AudioRecorderError::Stop(
                "Timed out while finishing recording".to_owned(),
            )),
        };

        let _ = self.pipeline.set_state(gst::State::Null);

        result.map(|()| File::Temp(self.file.clone()))
    }

    /// Stop recording and discard the recorded file.
    pub(crate) fn cancel(self) {
        self.stopping.set(true);
        let _ = self.pipeline.set_state(gst::State::Null);
        if let Some(bus) = self.pipeline.bus() {
            bus.set_flushing(true);
        }
    }
}
