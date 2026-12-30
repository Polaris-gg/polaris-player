//! Shared application core handed to every GPUI entity.
//!
//! The backend services (network, audio, downloads, lyrics, local library,
//! scrobbling, Discord, MPRIS) live here behind `Rc`/`Arc`. The player stays a
//! plain `Rc<Player>`; [`PlayerHub`] is the GPUI entity that turns its
//! [`PlayerEvent`] channel into GPUI notifications for the UI.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{AppContext, Context, Entity, EventEmitter, Subscription};

use crate::downloads::Downloads;
use crate::local_library::LocalLibrary;
use crate::lyrics::Lyrics;
use crate::net::online::Online;
use crate::net::NetHandle;
use crate::paths::Paths;
use crate::player::Player;
use crate::scrobbler::Scrobbler;
use crate::state::PlayerEvent;
use crate::ui::cover::CoverCache;

/// Bridges the player's event channel into GPUI. UI views subscribe to this
/// entity (`cx.subscribe(&hub, |this, _hub, event: &PlayerEvent, cx| ...)`)
/// and read the live player through `hub.read(cx).player`.
pub struct PlayerHub {
    pub player: Rc<Player>,
}

impl EventEmitter<PlayerEvent> for PlayerHub {}

impl PlayerHub {
    pub fn new(player: Rc<Player>, cx: &mut Context<Self>) -> Self {
        let events = player.state().subscribe();
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let delivered = this.update(cx, |_hub, cx| cx.emit(event));
                if delivered.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { player }
    }
}

/// Services shared by every view. Always used through `Rc<Core>`.
pub struct Core {
    pub player: Rc<Player>,
    pub hub: Entity<PlayerHub>,
    pub net: NetHandle,
    pub paths: Paths,
    pub online: Rc<Online>,
    pub downloads: Arc<Downloads>,
    pub lyrics: Lyrics,
    pub local: Arc<LocalLibrary>,
    pub scrobbler: Arc<Scrobbler>,
    pub discord: Arc<crate::discord::Discord>,
    pub cover: CoverCache,
    pub download_events: RefCell<Option<async_channel::Receiver<crate::downloads::Event>>>,
    pub demo: Option<crate::demo::Demo>,
}

/// What a view needs to keep a subscription alive without storing it.
pub type Subs = Vec<Subscription>;

impl Core {
    /// The player state store, for views that only need to read it.
    pub fn state(&self) -> &crate::state::PlayerState {
        self.player.state()
    }
}

/// Convenience alias used throughout the UI.
pub type CoreRef = Rc<Core>;
