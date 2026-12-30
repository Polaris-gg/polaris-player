//! Wires the player to the services that publish what is playing: the
//! scrobbler and Discord Rich Presence. Both follow the player state events on
//! the UI thread and do their network work elsewhere.

use crate::core::CoreRef;
use crate::discord::{self, Options, Snapshot};
use crate::model::{LikeStatus, PlaybackStatus};
use crate::player::PlayEvent;
use crate::state::PlayerEvent;

pub fn wire(core: &CoreRef) {
    wire_scrobbler(core);
    wire_discord(core);
}

fn wire_scrobbler(core: &CoreRef) {
    {
        let scrobbler = core.scrobbler.clone();
        core.player.on_play(move |event| match event {
            PlayEvent::Started(t) => {
                let album = t.album.as_ref().map(|a| a.name.as_str()).unwrap_or_default();
                let duration = t.duration_seconds.map(f64::from).unwrap_or(0.0);
                scrobbler.on_track_started(&t.video_id.0, &t.title, &t.artist, album, duration);
            }
            PlayEvent::Rated(t, status) => {
                let score = match status {
                    LikeStatus::Like => 1,
                    LikeStatus::Dislike => -1,
                    LikeStatus::Indifferent => 0,
                };
                scrobbler.send_feedback(t.artists.first().map_or(t.artist.as_str(), |a| a.name.as_str()), &t.title, score);
            }
            PlayEvent::Refined(t) => scrobbler.refine_current_track(&t.video_id.0, &t.title, &t.artist, t.album.as_ref().map(|a| a.name.as_str()).unwrap_or_default()),
        });
    }
    let events = core.player.state().subscribe();
    let scrobbler = core.scrobbler.clone();
    let player = core.player.clone();
    crate::tasks::spawn(async move {
        while let Ok(event) = events.recv().await {
            match event {
                PlayerEvent::Status => {
                    let state = player.state();
                    scrobbler.on_state_changed(state.status() == PlaybackStatus::Playing);
                }
                PlayerEvent::Position => {
                    let state = player.state();
                    scrobbler.on_progress(state.duration(), state.status() == PlaybackStatus::Playing);
                }
                _ => {}
            }
        }
    });
}

/// Build the activity from the player as it stands and hand it to the worker.
pub fn update_discord(core: &CoreRef) {
    if !core.discord.is_enabled() {
        return;
    }
    let state = core.player.state();
    let track = core.player.current_track();
    let snapshot = Snapshot {
        status: state.status(),
        has_track: track.is_some(),
        title: state.title(),
        artist: state.artist(),
        album: track.as_ref().and_then(|t| t.album.as_ref()).map(|a| a.name.clone()).unwrap_or_default(),
        thumb: track.as_ref().and_then(|t| t.thumb.clone()).unwrap_or_else(|| state.thumbnail_url()),
        position: state.position(),
        duration: state.duration(),
    };
    let options = Options::read(&core.paths.read_prefs());
    core.discord.update(discord::build_activity(&snapshot, &options, discord::now_ms()));
}

fn wire_discord(core: &CoreRef) {
    let events = core.player.state().subscribe();
    let core = core.clone();
    crate::tasks::spawn(async move {
        while let Ok(event) = events.recv().await {
            if matches!(
                event,
                PlayerEvent::Status | PlayerEvent::Track | PlayerEvent::Queue | PlayerEvent::Seeked(_) | PlayerEvent::QueueStarted | PlayerEvent::Auth | PlayerEvent::Volume | PlayerEvent::Modes
            ) {
                update_discord(&core);
            }
        }
    });
}
