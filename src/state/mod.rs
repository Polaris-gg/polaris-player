//! `PlayerState`: the single UI-facing store.
//!
//! A plain Rust struct with interior mutability instead of the GObject the
//! GTK port used. Every setter publishes a [`PlayerEvent`] on an unbounded
//! channel; the GPUI layer owns a `PlayerHub` entity whose pump forwards those
//! events to the UI as GPUI notifications. Nothing here knows about GPUI, so
//! the player core stays testable without a window.

use std::cell::{Cell, RefCell};

use async_channel::{Receiver, Sender};

use crate::model::{PlaybackStatus, RepeatMode};

/// Fine-grained change notifications published by [`PlayerState`].
#[derive(Clone, Debug, PartialEq)]
pub enum PlayerEvent {
    /// Playing, paused, stopped or loading.
    Status,
    /// Position or duration moved.
    Position,
    /// Title, artist, cover, video id or like status changed.
    Track,
    /// Volume or mute changed.
    Volume,
    /// Shuffle or repeat mode changed.
    Modes,
    /// Queue contents, current index or queue summary changed.
    Queue,
    /// Sign-in state or account profile changed.
    Auth,
    /// The listener started something: a new queue plays from here.
    QueueStarted,
    /// A short message for a toast.
    Notice(String),
    /// The position jumped somewhere clients cannot predict.
    Seeked(f64),
    /// A track failed to load or play.
    TrackError { video_id: String, title: String, message: String },
}

pub struct PlayerState {
    /// One sender per subscriber (the GPUI hub, MPRIS, presence, ...).
    events: RefCell<Vec<Sender<PlayerEvent>>>,
    status: Cell<PlaybackStatus>,
    position: Cell<f64>,
    duration: Cell<f64>,
    title: RefCell<String>,
    artist: RefCell<String>,
    thumbnail_url: RefCell<String>,
    video_id: RefCell<String>,
    /// The id the listener picked when the audio-version swap replaced it, else empty.
    source_video_id: RefCell<String>,
    like_status: RefCell<String>,
    /// The playing track is a live stream: no length, no seeking.
    live: Cell<bool>,
    volume: Cell<f64>,
    muted: Cell<bool>,
    shuffle: Cell<bool>,
    repeat: Cell<RepeatMode>,
    /// Index of the playing track in the queue, or -1.
    current_index: Cell<i32>,
    queue_length: Cell<u32>,
    /// Seconds of every queued track with a known length, summed.
    queue_duration: Cell<u32>,
    /// The playlist, album or radio the queue came from, else empty.
    queue_source_title: RefCell<String>,
    authenticated: Cell<bool>,
    account_name: RefCell<String>,
    account_handle: RefCell<String>,
    account_photo_url: RefCell<String>,
}

impl PlayerState {
    pub fn new() -> Self {
        Self {
            events: RefCell::new(Vec::new()),
            status: Cell::new(PlaybackStatus::Stopped),
            position: Cell::new(0.0),
            duration: Cell::new(0.0),
            title: RefCell::new(String::new()),
            artist: RefCell::new(String::new()),
            thumbnail_url: RefCell::new(String::new()),
            video_id: RefCell::new(String::new()),
            source_video_id: RefCell::new(String::new()),
            like_status: RefCell::new("INDIFFERENT".to_owned()),
            live: Cell::new(false),
            volume: Cell::new(1.0),
            muted: Cell::new(false),
            shuffle: Cell::new(false),
            repeat: Cell::new(RepeatMode::Off),
            current_index: Cell::new(-1),
            queue_length: Cell::new(0),
            queue_duration: Cell::new(0),
            queue_source_title: RefCell::new(String::new()),
            authenticated: Cell::new(false),
            account_name: RefCell::new(String::new()),
            account_handle: RefCell::new(String::new()),
            account_photo_url: RefCell::new(String::new()),
        }
    }

    /// Subscribe to state changes. Each subscriber gets every event from now on.
    pub fn subscribe(&self) -> Receiver<PlayerEvent> {
        let (tx, rx) = async_channel::unbounded();
        self.events.borrow_mut().push(tx);
        rx
    }

    fn emit(&self, event: PlayerEvent) {
        // Unbounded sends never block. Drop senders whose receiver went away.
        self.events.borrow_mut().retain(|tx| tx.try_send(event.clone()).is_ok());
    }

    // -- playback -----------------------------------------------------------

    pub fn status(&self) -> PlaybackStatus {
        self.status.get()
    }

    pub fn set_status(&self, value: PlaybackStatus) {
        if self.status.get() != value {
            self.status.set(value);
            self.emit(PlayerEvent::Status);
        }
    }

    pub fn position(&self) -> f64 {
        self.position.get()
    }

    pub fn set_position(&self, value: f64) {
        if self.position.get() != value {
            self.position.set(value);
            self.emit(PlayerEvent::Position);
        }
    }

    pub fn duration(&self) -> f64 {
        self.duration.get()
    }

    pub fn set_duration(&self, value: f64) {
        if self.duration.get() != value {
            self.duration.set(value);
            self.emit(PlayerEvent::Position);
        }
    }

    // -- current track ------------------------------------------------------

    pub fn title(&self) -> String {
        self.title.borrow().clone()
    }

    pub fn set_title(&self, value: String) {
        let mut slot = self.title.borrow_mut();
        if *slot != value {
            *slot = value;
            drop(slot);
            self.emit(PlayerEvent::Track);
        }
    }

    pub fn artist(&self) -> String {
        self.artist.borrow().clone()
    }

    pub fn set_artist(&self, value: String) {
        let mut slot = self.artist.borrow_mut();
        if *slot != value {
            *slot = value;
            drop(slot);
            self.emit(PlayerEvent::Track);
        }
    }

    pub fn thumbnail_url(&self) -> String {
        self.thumbnail_url.borrow().clone()
    }

    pub fn set_thumbnail_url(&self, value: String) {
        let mut slot = self.thumbnail_url.borrow_mut();
        if *slot != value {
            *slot = value;
            drop(slot);
            self.emit(PlayerEvent::Track);
        }
    }

    pub fn video_id(&self) -> String {
        self.video_id.borrow().clone()
    }

    pub fn set_video_id(&self, value: String) {
        let mut slot = self.video_id.borrow_mut();
        if *slot != value {
            *slot = value;
            drop(slot);
            self.emit(PlayerEvent::Track);
        }
    }

    pub fn source_video_id(&self) -> String {
        self.source_video_id.borrow().clone()
    }

    pub fn set_source_video_id(&self, value: String) {
        let mut slot = self.source_video_id.borrow_mut();
        if *slot != value {
            *slot = value;
            drop(slot);
            self.emit(PlayerEvent::Track);
        }
    }

    pub fn like_status(&self) -> String {
        self.like_status.borrow().clone()
    }

    pub fn set_like_status(&self, value: String) {
        let mut slot = self.like_status.borrow_mut();
        if *slot != value {
            *slot = value;
            drop(slot);
            self.emit(PlayerEvent::Track);
        }
    }

    pub fn live(&self) -> bool {
        self.live.get()
    }

    pub fn set_live(&self, value: bool) {
        if self.live.get() != value {
            self.live.set(value);
            self.emit(PlayerEvent::Track);
        }
    }

    // -- transport ----------------------------------------------------------

    pub fn volume(&self) -> f64 {
        self.volume.get()
    }

    pub fn set_volume(&self, value: f64) {
        let value = value.clamp(0.0, 1.0);
        if (self.volume.get() - value).abs() > f64::EPSILON {
            self.volume.set(value);
            self.emit(PlayerEvent::Volume);
        }
    }

    pub fn muted(&self) -> bool {
        self.muted.get()
    }

    pub fn set_muted(&self, value: bool) {
        if self.muted.get() != value {
            self.muted.set(value);
            self.emit(PlayerEvent::Volume);
        }
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle.get()
    }

    pub fn set_shuffle(&self, value: bool) {
        if self.shuffle.get() != value {
            self.shuffle.set(value);
            self.emit(PlayerEvent::Modes);
        }
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat.get()
    }

    pub fn set_repeat(&self, value: RepeatMode) {
        if self.repeat.get() != value {
            self.repeat.set(value);
            self.emit(PlayerEvent::Modes);
        }
    }

    // -- queue summary ------------------------------------------------------

    pub fn current_index(&self) -> i32 {
        self.current_index.get()
    }

    pub fn set_current_index(&self, value: i32) {
        if self.current_index.get() != value {
            self.current_index.set(value);
            self.emit(PlayerEvent::Queue);
        }
    }

    pub fn queue_length(&self) -> u32 {
        self.queue_length.get()
    }

    pub fn set_queue_length(&self, value: u32) {
        if self.queue_length.get() != value {
            self.queue_length.set(value);
            self.emit(PlayerEvent::Queue);
        }
    }

    pub fn queue_duration(&self) -> u32 {
        self.queue_duration.get()
    }

    pub fn set_queue_duration(&self, value: u32) {
        if self.queue_duration.get() != value {
            self.queue_duration.set(value);
            self.emit(PlayerEvent::Queue);
        }
    }

    pub fn queue_source_title(&self) -> String {
        self.queue_source_title.borrow().clone()
    }

    pub fn set_queue_source_title(&self, value: String) {
        let mut slot = self.queue_source_title.borrow_mut();
        if *slot != value {
            *slot = value;
            drop(slot);
            self.emit(PlayerEvent::Queue);
        }
    }

    // -- account ------------------------------------------------------------

    pub fn authenticated(&self) -> bool {
        self.authenticated.get()
    }

    pub fn set_authenticated(&self, value: bool) {
        if self.authenticated.get() != value {
            self.authenticated.set(value);
            self.emit(PlayerEvent::Auth);
        }
    }

    pub fn account_name(&self) -> String {
        self.account_name.borrow().clone()
    }

    pub fn set_account_name(&self, value: String) {
        let mut slot = self.account_name.borrow_mut();
        if *slot != value {
            *slot = value;
            drop(slot);
            self.emit(PlayerEvent::Auth);
        }
    }

    pub fn account_handle(&self) -> String {
        self.account_handle.borrow().clone()
    }

    pub fn set_account_handle(&self, value: String) {
        let mut slot = self.account_handle.borrow_mut();
        if *slot != value {
            *slot = value;
            drop(slot);
            self.emit(PlayerEvent::Auth);
        }
    }

    pub fn account_photo_url(&self) -> String {
        self.account_photo_url.borrow().clone()
    }

    pub fn set_account_photo_url(&self, value: String) {
        let mut slot = self.account_photo_url.borrow_mut();
        if *slot != value {
            *slot = value;
            drop(slot);
            self.emit(PlayerEvent::Auth);
        }
    }

    // -- explicit events ----------------------------------------------------

    /// Whether `video_id` is what plays now. A row that holds a music video's
    /// id still counts after the swap to its audio version.
    pub fn is_playing_id(&self, video_id: &str) -> bool {
        !video_id.is_empty() && (self.video_id() == video_id || self.source_video_id() == video_id)
    }

    pub fn emit_track_error(&self, video_id: &str, title: &str, message: &str) {
        self.emit(PlayerEvent::TrackError {
            video_id: video_id.to_owned(),
            title: title.to_owned(),
            message: message.to_owned(),
        });
    }

    pub fn emit_queue_changed(&self) {
        self.emit(PlayerEvent::Queue);
    }

    pub fn emit_queue_started(&self) {
        self.emit(PlayerEvent::QueueStarted);
    }

    pub fn emit_notice(&self, message: &str) {
        self.emit(PlayerEvent::Notice(message.to_owned()));
    }

    pub fn emit_seeked(&self, position: f64) {
        self.emit(PlayerEvent::Seeked(position));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> (PlayerState, async_channel::Receiver<PlayerEvent>) {
        let state = PlayerState::new();
        let rx = state.subscribe();
        (state, rx)
    }

    #[test]
    fn setters_publish_only_on_change() {
        let (state, rx) = state();
        state.set_title("A".into());
        state.set_title("A".into());
        assert_eq!(rx.try_recv().ok(), Some(PlayerEvent::Track));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn audio_twin_counts_as_playing() {
        let (state, _rx) = state();
        state.set_video_id("twin".into());
        state.set_source_video_id("source".into());
        assert!(state.is_playing_id("twin"));
        assert!(state.is_playing_id("source"));
        assert!(!state.is_playing_id("other"));
        assert!(!state.is_playing_id(""));
    }

    #[test]
    fn explicit_events_carry_their_payload() {
        let (state, rx) = state();
        state.emit_track_error("id", "Title", "boom");
        assert_eq!(rx.try_recv().ok(), Some(PlayerEvent::TrackError { video_id: "id".into(), title: "Title".into(), message: "boom".into() }));
        state.emit_seeked(12.5);
        assert_eq!(rx.try_recv().ok(), Some(PlayerEvent::Seeked(12.5)));
    }
}
