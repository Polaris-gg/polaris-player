//! Main window shell: header, tabs, search, navigation stacks, queue sidebar,
//! player bar, now-playing view and overlays.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::model::MediaItem;
use crate::net::explore::Category;
use crate::net::links::{self, Link};
use crate::player::Player;
use crate::state::PlayerEvent;
use crate::ui::components::*;
use crate::ui::cover::cover_art;
use crate::ui::pages::all_moods::AllMoodsPage;
use crate::ui::pages::artist::ArtistPage;
use crate::ui::pages::category::CategoryPage;
use crate::ui::pages::discography::DiscographyPage;
use crate::ui::pages::explore::ExplorePage;
use crate::ui::pages::history::HistoryPage;
use crate::ui::pages::home::HomePage;
use crate::ui::pages::library::LibraryPage;
use crate::ui::pages::playlist::{PlaylistPage, VirtualSource};
use crate::ui::player_bar::PlayerBar;
use crate::ui::queue_panel::QueuePanel;
use crate::ui::theme::{self, AppTheme};

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(600);
const RECENT_SETTLE: Duration = Duration::from_secs(2);
const SEARCH_MIN_CHARS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Home,
    Library,
    Explore,
}

impl Tab {
    pub fn label(self) -> &'static str {
        match self {
            Tab::Home => tr!("Home"),
            Tab::Library => tr!("Library"),
            Tab::Explore => tr!("Explore"),
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Tab::Home => IconName::House,
            Tab::Library => IconName::Library,
            Tab::Explore => IconName::Compass,
        }
    }
}

#[derive(Clone, Debug)]
pub enum NavRequest {
    Playlist { id: String, title: String, thumb: Option<String> },
    Album { id: String, title: String, thumb: Option<String> },
    Artist { id: Option<String>, name: String },
    Category { title: String, params: String },
    AllMoods { title: String, items: Vec<Category> },
    Search { query: String },
    Discography { channel_id: String, title: String, browse_id: Option<String>, params: Option<String>, initial: Vec<MediaItem> },
}

enum PageView {
    Playlist(Entity<PlaylistPage>),
    Artist(Entity<ArtistPage>),
    Discography(Entity<DiscographyPage>),
    Category(Entity<CategoryPage>),
    AllMoods(Entity<AllMoodsPage>),
    History(Entity<HistoryPage>),
}

impl PageView {
    fn title(&self, cx: &App) -> String {
        match self {
            PageView::Playlist(page) => page.read(cx).title().to_owned(),
            PageView::Artist(_, name) => name.clone(),
            PageView::Discography(_, title) => title.clone(),
            PageView::Category(_, title) => title.clone(),
            PageView::AllMoods(_, title) => title.clone(),
            PageView::History(_) => tr!("Listening History"),
        }
    }

    fn is_filterable(&self) -> bool {
        matches!(self, PageView::Playlist(_) | PageView::Discography(_) | PageView::AllMoods(_) | PageView::History(_))
    }

    fn is_refreshable(&self) -> bool {
        matches!(self, PageView::Playlist(_) | PageView::History(_))
    }

    fn set_filter(&self, text: &str, cx: &mut App) {
        match self {
            PageView::Playlist(page) => page.update(cx, |page, cx| page.set_filter(text, cx)),
            PageView::Discography(page) => page.update(cx, |page, cx| page.set_filter(text, cx)),
            PageView::AllMoods(page) => page.update(cx, |page, cx| page.set_filter(text, cx)),
            PageView::History(page) => page.update(cx, |page, cx| page.set_filter(text, cx)),
            PageView::Artist(_, _) | PageView::Category(_, _) => {}
        }
    }

    fn refresh(&self, cx: &mut App) {
        match self {
            PageView::Playlist(page) => page.update(cx, |page, cx| page.refresh(cx)),
            PageView::Artist(page, _) => page.update(cx, |page, cx| page.refresh(cx)),
            PageView::Discography(page, _) => page.update(cx, |page, cx| page.refresh(cx)),
            PageView::Category(page, _) => page.update(cx, |page, cx| page.refresh(cx)),
            PageView::History(page) => page.update(cx, |page, cx| page.refresh(cx)),
            PageView::AllMoods(_, _) => {}
        }
    }

    fn entity(&self) -> AnyElement {
        match self {
            PageView::Playlist(page) => page.clone().into_any_element(),
            PageView::Artist(page, _) => page.clone().into_any_element(),
            PageView::Discography(page, _) => page.clone().into_any_element(),
            PageView::Category(page, _) => page.clone().into_any_element(),
            PageView::AllMoods(page, _) => page.clone().into_any_element(),
            PageView::History(page) => page.clone().into_any_element(),
        }
    }

    fn notify(&self, cx: &mut App) {
        match self {
            PageView::Playlist(page) => page.update(cx, |_, cx| cx.notify()),
            PageView::Artist(page, _) => page.update(cx, |_, cx| cx.notify()),
            PageView::Discography(page, _) => page.update(cx, |_, cx| cx.notify()),
            PageView::Category(page, _) => page.update(cx, |_, cx| cx.notify()),
            PageView::AllMoods(page, _) => page.update(cx, |_, cx| cx.notify()),
            PageView::History(page) => page.update(cx, |_, cx| cx.notify()),
        }
    }
}

struct Toast {
    id: u64,
    message: SharedString,
}

struct DownloadRow {
    video_id: String,
    title: String,
    status: String,
    percent: Option<f64>,
}

pub struct AppRoot {
    pub core: CoreRef,
    tab: Tab,
    home: Entity<HomePage>,
    explore: Entity<ExplorePage>,
    library: Entity<LibraryPage>,
    home_stack: Vec<PageView>,
    library_stack: Vec<PageView>,
    explore_stack: Vec<PageView>,
    player_bar: Entity<PlayerBar>,
    queue_panel: Entity<QueuePanel>,
    now_playing: Entity<crate::ui::now_playing::NowPlaying>,
    search_input: Entity<InputState>,
    search_focus: FocusHandle,
    search_open: bool,
    search_text: String,
    search_debounce: Option<Task<()>>,
    recent_task: Option<Task<()>>,
    recent_searches: Vec<String>,
    active_filter: String,
    pending_focus_search: bool,
    pending_clear_search: bool,
    pending_set_search: Option<String>,
    compact: bool,
    show_queue: bool,
    expanded: bool,
    sidebar_right: bool,
    toasts: Vec<Toast>,
    toast_seq: u64,
    theme: AppTheme,
    system_dark: bool,
    accent: Option<crate::ui::color_utils::Rgb>,
    accent_url: Option<String>,
    accent_loading: Option<String>,
    blur_path: Option<std::path::PathBuf>,
    blur_url: Option<String>,
    blur_loading: Option<String>,
    cover_url_seen: String,
    offline_forced: bool,
    download_rows: Vec<DownloadRow>,
    download_fraction: Option<f32>,
    download_label: String,
    upload_status: Option<String>,
    download_pump_started: bool,
    _subs: Vec<Subscription>,
}

impl AppRoot {
    pub fn new(core: CoreRef, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let root = cx.entity();
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("Search...")));
        let search_focus = search_input.read(cx).focus_handle().clone();

        let home = cx.new(|cx| HomePage::new(core.clone(), root.clone(), cx));
        let explore = cx.new(|cx| ExplorePage::new(core.clone(), root.clone(), cx));
        let library = cx.new(|cx| LibraryPage::new(core.clone(), root.clone(), cx));
        let player_bar = cx.new(|cx| PlayerBar::new(core.clone(), root.clone(), window, cx));
        let queue_panel = cx.new(|cx| QueuePanel::new(core.clone(), root.clone(), cx));
        let now_playing = cx.new(|cx| crate::ui::now_playing::NowPlaying::new(core.clone(), root.clone(), window, cx));

        let prefs = core.paths.read_prefs();
        let recent_searches: Vec<String> = prefs
            .get("recent_searches")
            .and_then(|v| v.as_array())
            .map(|items| items.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        let sidebar_right = prefs.get("sidebar_position").and_then(|v| v.as_str()) == Some("right");
        let offline_forced = prefs.get("force_offline").and_then(|v| v.as_bool()).unwrap_or(false);
        let system_dark = matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
        let color_scheme = prefs.get("color_scheme").and_then(|v| v.as_str()).unwrap_or("default");
        let dark = match color_scheme {
            "dark" => true,
            "light" => false,
            _ => system_dark,
        };

        let subscriptions = vec![
            cx.subscribe_in(&search_input, window, |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let text = input.read(cx).value().to_string();
                    this.search_changed(text, window, cx);
                }
                InputEvent::PressEnter { .. } => {
                    let text = input.read(cx).value().to_string();
                    this.search_submitted(text, window, cx);
                }
                _ => {}
            }),
            cx.subscribe_in(&core.hub, window, |this, _hub, event: &PlayerEvent, window, cx| {
                this.on_player_event(event, window, cx);
            }),
        ];

        // Connectivity transitions arrive on the UI thread from the probe task.
        {
            let async_cx = cx.to_async();
            let weak_root = cx.weak_entity();
            core.online.add_listener(move |online| {
                let async_cx = async_cx.clone();
                let weak_root = weak_root.clone();
                // `add_listener` fires inside the foreground task that owns the
                // probe; defer the entity update to the next turn in case the
                // app is currently mid-update.
                async_cx
                    .spawn(async move |cx| {
                        cx.background_executor().timer(Duration::from_millis(0)).await;
                        let _ = cx.update(|cx| {
                            let _ = weak_root.update(cx, |root, cx| root.on_online_changed(online, cx));
                        });
                    })
                    .detach();
            });
        }

        let mut this = Self {
            core,
            tab: Tab::Home,
            home,
            explore,
            library,
            home_stack: Vec::new(),
            library_stack: Vec::new(),
            explore_stack: Vec::new(),
            player_bar,
            queue_panel,
            now_playing,
            search_input,
            search_focus,
            search_open: false,
            search_text: String::new(),
            search_debounce: None,
            recent_task: None,
            recent_searches,
            active_filter: String::new(),
            pending_focus_search: false,
            pending_clear_search: false,
            pending_set_search: None,
            compact: false,
            show_queue: false,
            expanded: false,
            sidebar_right,
            toasts: Vec::new(),
            toast_seq: 0,
            theme: AppTheme::build(dark, None, None, false, false),
            system_dark,
            accent: None,
            accent_url: None,
            accent_loading: None,
            blur_path: None,
            blur_url: None,
            blur_loading: None,
            cover_url_seen: String::new(),
            offline_forced,
            download_rows: Vec::new(),
            download_fraction: None,
            download_label: String::new(),
            upload_status: None,
            download_pump_started: false,
            _subs: subscriptions,
        };
        this.rebuild_theme(cx);
        this.start_download_pump(cx);

        // Welcome / release notes / sign-in prompt, once the window is up.
        let weak = cx.weak_entity();
        cx.spawn(async move |_this, cx| {
            cx.background_executor().timer(Duration::from_millis(750)).await;
            let _ = weak.update_in(cx, |root, window, cx| root.startup(window, cx));
        })
        .detach();

        this
    }

    // -- navigation helpers -------------------------------------------------

    fn stack(&self) -> &Vec<PageView> {
        match self.tab {
            Tab::Home => &self.home_stack,
            Tab::Library => &self.library_stack,
            Tab::Explore => &self.explore_stack,
        }
    }

    fn stack_mut(&mut self) -> &mut Vec<PageView> {
        match self.tab {
            Tab::Home => &mut self.home_stack,
            Tab::Library => &mut self.library_stack,
            Tab::Explore => &mut self.explore_stack,
        }
    }

    pub fn active_title(&self, cx: &App) -> String {
        match self.stack().last() {
            Some(page) => page.title(cx),
            None => match self.tab {
                Tab::Home => Tab::Home.label().to_owned(),
                Tab::Library => Tab::Library.label().to_owned(),
                Tab::Explore => Tab::Explore.label().to_owned(),
            },
        }
    }

    pub fn can_go_back(&self) -> bool {
        self.expanded || !self.stack().is_empty()
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub fn is_queue_open(&self) -> bool {
        self.show_queue
    }

    pub fn queue_panel_entity(&self) -> Entity<QueuePanel> {
        self.queue_panel.clone()
    }

    pub fn active_tab(&self) -> Tab {
        self.tab
    }

    fn push_page(&mut self, page: PageView, cx: &mut Context<Self>) {
        self.expanded = false;
        self.search_open = false;
        self.pending_clear_search = true;
        self.stack_mut().push(page);
        cx.notify();
    }

    pub fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            // Clicking the active tab returns to its root page.
            if !self.stack_mut().is_empty() {
                self.stack_mut().clear();
                self.expanded = false;
                cx.notify();
            }
            return;
        }
        self.tab = tab;
        self.expanded = false;
        self.search_open = false;
        self.pending_clear_search = true;
        self.clear_filters(cx);
        cx.notify();
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.expanded {
            self.expanded = false;
            cx.notify();
            return;
        }
        if self.stack_mut().pop().is_some() {
            cx.notify();
        }
    }

    pub fn navigate(&mut self, req: NavRequest, cx: &mut Context<Self>) {
        match req {
            NavRequest::Playlist { id, title, thumb } => self.open_playlist(id, title, thumb, false, cx),
            NavRequest::Album { id, title, thumb } => self.open_playlist(id, title, thumb, true, cx),
            NavRequest::Artist { id, name } => self.open_artist(id, name, cx),
            NavRequest::Category { title, params } => self.open_category(title, params, cx),
            NavRequest::AllMoods { title, items } => self.open_all_moods(title, items, cx),
            NavRequest::Search { query } => self.open_search_query(&query, cx),
            NavRequest::Discography { channel_id, title, browse_id, params, initial } => {
                self.open_discography(channel_id, title, browse_id, params, initial, cx)
            }
        }
    }

    pub fn open_playlist(&mut self, id: String, title: String, thumb: Option<String>, album: bool, cx: &mut Context<Self>) {
        if id == "DOWNLOADS" || id == "DL" {
            self.open_downloads(cx);
            return;
        }
        if id == "UPLOADS" {
            self.open_uploads(cx);
            return;
        }
        let root = cx.entity();
        let core = self.core.clone();
        let page = cx.new(|cx| PlaylistPage::new_playlist(core, root, id, title, thumb, album, cx));
        self.push_page(PageView::Playlist(page), cx);
    }

    pub fn open_artist(&mut self, id: Option<String>, name: String, cx: &mut Context<Self>) {
        let Some(id) = id else {
            // Resolve the playing track's channel, then open it.
            let Some(track) = self.core.player.current_track() else {
                self.toast(tr!("Nothing is playing"), cx);
                return;
            };
            let core = self.core.clone();
            let api = core.net.client().api();
            let video_id = track.video_id.0.clone();
            let handle = core.net.spawn(async move { crate::net::playlists::get_watch_playlist(&*api, Some(&video_id), None, 1, false).await });
            let weak = cx.weak_entity();
            cx.spawn(async move |_this, cx| {
                let result = handle.await;
                let _ = weak.update(cx, |root, cx| match result {
                    Ok(Ok(watch)) => {
                        let channel = watch
                            .tracks
                            .iter()
                            .find_map(|w| w.track.artists.iter().find(|a| a.id.as_deref().is_some_and(|id| !id.is_empty())).map(|a| (a.id.clone().unwrap_or_default(), a.name.clone())))
                            .or_else(|| watch.tracks.iter().find_map(|w| w.track.artists.first().map(|a| (String::new(), a.name.clone()))));
                        match channel {
                            Some((id, name)) if !id.is_empty() => root.open_artist(Some(id), name, cx),
                            _ => root.toast(tr!("Couldn't find the artist"), cx),
                        }
                    }
                    _ => root.toast(tr!("Couldn't find the artist"), cx),
                });
            })
            .detach();
            return;
        };
        if id.starts_with("FEmusic_library_privately_owned") {
            self.toast(tr!("Uploaded artists are not available yet"), cx);
            return;
        }
        let root = cx.entity();
        let core = self.core.clone();
        let page = cx.new(|cx| ArtistPage::new(core, root, Some(id), Some(name.clone()), cx));
        self.push_page(PageView::Artist(page, name), cx);
    }

    pub fn open_history(&mut self, cx: &mut Context<Self>) {
        if self.core.player.state().authenticated() && !self.core.online.is_online() {
            self.toast(tr!("History requires an internet connection"), cx);
            return;
        }
        let root = cx.entity();
        let core = self.core.clone();
        let page = cx.new(|cx| HistoryPage::new(core, root, cx));
        self.push_page(PageView::History(page), cx);
    }

    pub fn open_downloads(&mut self, cx: &mut Context<Self>) {
        let root = cx.entity();
        let core = self.core.clone();
        let page = cx.new(|cx| PlaylistPage::new_virtual(core, root, VirtualSource::Downloads, cx));
        self.push_page(PageView::Playlist(page), cx);
    }

    pub fn open_uploads(&mut self, cx: &mut Context<Self>) {
        let root = cx.entity();
        let core = self.core.clone();
        let page = cx.new(|cx| PlaylistPage::new_virtual(core, root, VirtualSource::Uploads, cx));
        self.push_page(PageView::Playlist(page), cx);
    }

    pub fn open_upload_artist(&mut self, browse_id: String, name: String, cx: &mut Context<Self>) {
        let root = cx.entity();
        let core = self.core.clone();
        let page = cx.new(|cx| PlaylistPage::new_virtual(core, root, VirtualSource::UploadArtist { browse_id, name }, cx));
        self.push_page(PageView::Playlist(page), cx);
    }

    pub fn open_discography(&mut self, channel_id: String, title: String, browse_id: Option<String>, params: Option<String>, initial: Vec<MediaItem>, cx: &mut Context<Self>) {
        let root = cx.entity();
        let core = self.core.clone();
        let page = cx.new(|cx| DiscographyPage::new(core, root, channel_id, title.clone(), browse_id, params, initial, cx));
        self.push_page(PageView::Discography(page, title), cx);
    }

    pub fn open_category(&mut self, title: String, params: String, cx: &mut Context<Self>) {
        let root = cx.entity();
        let core = self.core.clone();
        let page = cx.new(|cx| CategoryPage::new(core, root, title.clone(), params, cx));
        self.push_page(PageView::Category(page, title), cx);
    }

    pub fn open_all_moods(&mut self, title: String, items: Vec<Category>, cx: &mut Context<Self>) {
        let root = cx.entity();
        let core = self.core.clone();
        let page = cx.new(|cx| AllMoodsPage::new(core, root, title.clone(), items, cx));
        self.push_page(PageView::AllMoods(page, title), cx);
    }

    pub fn open_link(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.trim().to_owned();
        if !links::is_youtube_url(&text) {
            self.toast(tr!("Mixtapes cannot open this link"), cx);
            return;
        }
        if let Some(link) = links::parse(&text) {
            self.open_resolved_link(link, cx);
            return;
        }
        let core = self.core.clone();
        let api = core.net.client().api();
        let handle = core.net.spawn(async move { links::resolve(&*api, &text).await });
        let weak = cx.weak_entity();
        cx.spawn(async move |_this, cx| {
            let result = handle.await;
            let _ = weak.update(cx, |root, cx| match result {
                Ok(Ok(Some(link))) => root.open_resolved_link(link, cx),
                Ok(Ok(None)) => root.toast(tr!("Mixtapes cannot open this link"), cx),
                _ => root.toast(tr!("Could not open the link"), cx),
            });
        })
        .detach();
    }

    fn open_resolved_link(&mut self, link: Link, cx: &mut Context<Self>) {
        match link {
            Link::Song { video_id, playlist_id } => self.core.player.clone().play_link(video_id, playlist_id),
            Link::Playlist(id) => self.navigate(NavRequest::Playlist { id, title: String::new(), thumb: None }, cx),
            Link::Album(id) => self.navigate(NavRequest::Album { id, title: String::new(), thumb: None }, cx),
            Link::Artist(id) => self.open_artist(Some(id), String::new(), cx),
        }
    }

    pub fn toast(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message: SharedString = message.into().into();
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let id = self.toast_seq;
        self.toasts.push(Toast { id, message });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        let weak = cx.weak_entity();
        cx.spawn(async move |_this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = weak.update(cx, |root, cx| {
                let before = root.toasts.len();
                root.toasts.retain(|t| t.id != id);
                if root.toasts.len() != before {
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn show_queue(&mut self, show: bool, cx: &mut Context<Self>) {
        if show && self.core.player.state().queue_length() == 0 {
            return;
        }
        if self.show_queue != show {
            self.show_queue = show;
            cx.notify();
        }
    }

    pub fn set_expanded(&mut self, expanded: bool, cx: &mut Context<Self>) {
        if expanded && self.core.player.state().queue_length() == 0 {
            return;
        }
        if self.expanded != expanded {
            self.expanded = expanded;
            if expanded {
                self.search_open = false;
            }
            cx.notify();
        }
    }

    pub fn refresh_library(&mut self, cx: &mut Context<Self>) {
        self.library.update(cx, |library, cx| library.refresh(cx));
        if let Some(PageView::Playlist(page)) = self.stack().last() {
            page.update(cx, |page, cx| page.refresh(cx));
        }
        cx.notify();
    }

    pub fn refresh_library_card(&mut self, playlist_id: &str, cx: &mut Context<Self>) {
        self.library.update(cx, |library, cx| library.invalidate_card(playlist_id, cx));
    }

    pub fn on_signed_in(&mut self, cx: &mut Context<Self>) {
        self.toast(tr!("Signed in"), cx);
        self.library.update(cx, |library, cx| library.refresh(cx));
        self.explore.update(cx, |explore, cx| explore.refresh(cx));
        self.home.update(cx, |home, cx| home.refresh(cx));
        cx.notify();
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        let client = self.core.net.client().clone();
        self.core.net.spawn(async move { client.logout().await });
        self.core.net.caches().clear_library_ids();
        self.toast(tr!("Signed out"), cx);
        self.library.update(cx, |library, cx| library.refresh(cx));
        cx.notify();
    }

    pub fn debug_search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.search_open = true;
        self.search_text = query.to_owned();
        self.pending_set_search = Some(query.to_owned());
        self.tab = Tab::Explore;
        self.explore_stack.clear();
        self.explore.update(cx, |explore, cx| explore.show_results(query, cx));
        cx.notify();
    }

    pub fn open_login_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_login(window, cx);
    }

    pub fn open_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::ui::preferences::open_preferences(self.core.clone(), cx.entity(), window, cx);
    }

    pub fn open_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::ui::account_dialogs::open_login(self.core.clone(), cx.entity(), window, cx);
    }

    pub fn pick_uploads(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.core.net.client().is_authenticated() {
            self.toast(tr!("Sign in to upload songs"), cx);
            return;
        }
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr!("Upload Songs").into()),
        };
        let rx = cx.prompt_for_paths(options);
        let core = self.core.clone();
        let weak = cx.weak_entity();
        cx.spawn(async move |_this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let paths: Vec<_> = paths
                .into_iter()
                .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|ext| crate::net::uploads::SUPPORTED.contains(&ext.to_ascii_lowercase().as_str())))
                .collect();
            if paths.is_empty() {
                let _ = weak.update(cx, |root, cx| {
                    root.toast(tr!("No supported audio files selected"), cx);
                });
                return;
            }
            let count = paths.len();
            let _ = weak.update(cx, |root, cx| {
                root.upload_status = Some(tr!("Uploading {n} file(s)...", n = count));
                cx.notify();
            });
            let client = core.net.client().clone();
            let Some(headers) = client.browser_headers() else {
                let _ = weak.update(cx, |root, cx| {
                    root.upload_status = None;
                    root.toast(tr!("Sign in to upload songs"), cx);
                });
                return;
            };
            let http = client.http().clone();
            let handle = core.net.spawn(async move {
                let mut ok = 0usize;
                let mut errors = Vec::new();
                for path in paths {
                    match crate::net::uploads::upload_song(&http, &headers, &path).await {
                        Ok(()) => ok += 1,
                        Err(err) => errors.push(err.to_string()),
                    }
                }
                (ok, errors)
            });
            let result = handle.await;
            let _ = weak.update(cx, |root, cx| {
                root.upload_status = None;
                match result {
                    Ok((ok, errors)) if errors.is_empty() => root.toast(tr!("Uploads complete"), cx),
                    Ok((ok, errors)) => root.toast(tr!("Uploaded {n} file(s); {failed} failed", n = ok, failed = errors.len()), cx),
                    Err(_) => root.toast(tr!("Upload failed"), cx),
                }
                root.library.update(cx, |library, cx| library.refresh(cx));
                cx.notify();
            });
        })
        .detach();
    }

    // -- search -------------------------------------------------------------

    fn filterable_active(&self) -> bool {
        if self.expanded || self.tab != Tab::Library && !self.stack().is_empty() {
            return false;
        }
        if self.tab == Tab::Library && self.stack().is_empty() {
            return true;
        }
        self.stack().last().is_some_and(PageView::is_filterable)
    }

    fn apply_filter(&mut self, text: &str, cx: &mut Context<Self>) {
        self.active_filter = text.to_owned();
        if self.tab == Tab::Library && self.stack().is_empty() {
            self.library.update(cx, |library, cx| library.set_filter(text, cx));
        } else if let Some(page) = self.stack().last() {
            page.set_filter(text, cx);
        }
    }

    fn clear_filters(&mut self, cx: &mut Context<Self>) {
        if !self.active_filter.is_empty() {
            self.active_filter.clear();
            self.library.update(cx, |library, cx| library.set_filter("", cx));
            for page in self.home_stack.iter().chain(self.library_stack.iter()).chain(self.explore_stack.iter()) {
                if page.is_filterable() {
                    page.set_filter("", cx);
                }
            }
        }
    }

    fn open_search(&mut self, cx: &mut Context<Self>) {
        self.search_open = true;
        self.pending_focus_search = true;
        cx.notify();
    }

    fn open_search_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.search_open = true;
        self.search_text = query.to_owned();
        self.pending_focus_search = true;
        // Setting the InputState value needs a window; queue it for render.
        self.pending_set_search = Some(query.to_owned());
        self.tab = Tab::Explore;
        self.expanded = false;
        self.explore_stack.clear();
        self.explore.update(cx, |explore, cx| explore.show_results(query, cx));
        cx.notify();
    }

    fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search_open = false;
        self.search_text.clear();
        self.search_debounce = None;
        self.recent_task = None;
        self.pending_clear_search = true;
        self.clear_filters(cx);
        self.explore.update(cx, |explore, cx| explore.show_explore(cx));
        cx.notify();
    }

    fn search_changed(&mut self, text: String, _window: &mut Window, cx: &mut Context<Self>) {
        self.search_text = text.clone();
        self.search_debounce = None;
        self.recent_task = None;

        if links::is_youtube_url(text.trim()) {
            self.open_link(text.trim(), cx);
            self.search_open = false;
            self.pending_clear_search = true;
            cx.notify();
            return;
        }

        if self.filterable_active() {
            self.apply_filter(&text, cx);
        } else {
            let trimmed = text.trim().to_owned();
            if trimmed.is_empty() {
                self.explore.update(cx, |explore, cx| explore.show_explore(cx));
            } else if trimmed.chars().count() >= SEARCH_MIN_CHARS {
                let weak = cx.weak_entity();
                self.search_debounce = Some(cx.spawn(async move |_this, cx| {
                    cx.background_executor().timer(SEARCH_DEBOUNCE).await;
                    let _ = weak.update(cx, |root, cx| root.run_search(cx));
                }));
            }
        }

        let trimmed = text.trim();
        let library_root = self.tab == Tab::Library && self.stack().is_empty();
        if trimmed.chars().count() >= SEARCH_MIN_CHARS && (!self.filterable_active() || library_root) {
            let weak = cx.weak_entity();
            let query = trimmed.to_owned();
            self.recent_task = Some(cx.spawn(async move |_this, cx| {
                cx.background_executor().timer(RECENT_SETTLE).await;
                let _ = weak.update(cx, |root, cx| {
                    root.remember_search(&query);
                });
            }));
        }
        cx.notify();
    }

    fn search_submitted(&mut self, text: String, _window: &mut Window, cx: &mut Context<Self>) {
        let trimmed = text.trim().to_owned();
        if !trimmed.is_empty() && links::is_youtube_url(&trimmed) {
            self.open_link(&trimmed, cx);
            return;
        }
        if self.filterable_active() {
            return;
        }
        if trimmed.chars().count() >= SEARCH_MIN_CHARS {
            self.remember_search(&trimmed);
            self.run_search(cx);
        }
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        let text = self.search_text.trim().to_owned();
        if text.is_empty() {
            self.explore.update(cx, |explore, cx| explore.show_explore(cx));
            return;
        }
        if text.chars().count() < SEARCH_MIN_CHARS {
            return;
        }
        if self.tab != Tab::Explore || !self.explore_stack.is_empty() || self.expanded {
            self.tab = Tab::Explore;
            self.expanded = false;
            self.explore_stack.clear();
        }
        self.explore.update(cx, |explore, cx| explore.show_results(&text, cx));
        cx.notify();
    }

    fn remember_search(&mut self, query: &str) {
        let query = query.trim();
        if query.chars().count() < SEARCH_MIN_CHARS {
            return;
        }
        let mut list = std::mem::take(&mut self.recent_searches);
        // Typing a longer phrase that extends an older query replaces the older one.
        list.retain(|old| !(query.starts_with(old.as_str()) && query != old.as_str()) && old != query);
        list.insert(0, query.to_owned());
        list.truncate(7);
        self.recent_searches = list;
        let items: Vec<serde_json::Value> = self.recent_searches.iter().cloned().map(serde_json::Value::String).collect();
        self.core.paths.update_prefs(|prefs| {
            prefs.insert("recent_searches".into(), serde_json::Value::Array(items));
        });
    }

    fn clear_recent_searches(&mut self, cx: &mut Context<Self>) {
        self.recent_searches.clear();
        self.core.paths.update_prefs(|prefs| {
            prefs.insert("recent_searches".into(), serde_json::Value::Array(Vec::new()));
        });
        cx.notify();
    }

    fn refresh_current(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.stack().last() {
            if page.is_refreshable() {
                page.refresh(cx);
            }
            return;
        }
        match self.tab {
            Tab::Home => self.home.update(cx, |home, cx| home.refresh(cx)),
            Tab::Library => self.library.update(cx, |library, cx| library.refresh(cx)),
            Tab::Explore => self.explore.update(cx, |explore, cx| explore.refresh(cx)),
        }
    }

    // -- theme, connectivity and events -------------------------------------

    fn current_cover_url(&self) -> String {
        let state = self.core.player.state();
        let thumb = state.thumbnail_url();
        if !thumb.is_empty() {
            return thumb;
        }
        self.core.player.current_track().and_then(|t| t.thumb).unwrap_or_default()
    }

    fn rebuild_theme(&mut self, cx: &mut Context<Self>) {
        let prefs = self.core.paths.read_prefs();
        let color_scheme = prefs.get("color_scheme").and_then(|v| v.as_str()).unwrap_or("default");
        let dark = match color_scheme {
            "dark" => true,
            "light" => false,
            _ => self.system_dark,
        };
        let dynamic_accent = prefs.get("dynamic_accent").and_then(|v| v.as_bool()).unwrap_or(false);
        let blurred_background = prefs.get("blurred_background").and_then(|v| v.as_bool()).unwrap_or(false);
        let tinted = prefs.get("tinted_background").and_then(|v| v.as_bool()).unwrap_or(false);
        let url = self.current_cover_url();

        // Blur depends on the colour scheme; drop the cached file when it flips.
        if self.blur_url.as_deref().is_some_and(|u| u != url) {
            self.blur_path = None;
            self.blur_url = None;
        }

        if !url.is_empty() {
            if dynamic_accent && self.accent_url.as_deref() != Some(url.as_str()) && self.accent_loading.as_deref() != Some(url.as_str()) {
                self.accent_loading = Some(url.clone());
                let http = self.core.net.client().http().clone();
                let cache_dir = self.core.paths.cache_dir.clone();
                let url_for_load = url.clone();
                let handle = self.core.net.spawn(async move { crate::ui::cover_effects::get_dominant_color(http, cache_dir, url_for_load).await });
                let weak = cx.weak_entity();
                cx.spawn(async move |_this, cx| {
                    let accent = handle.await.ok().flatten();
                    let _ = weak.update(cx, |root, cx| {
                        root.accent_loading = None;
                        root.accent = accent;
                        root.accent_url = Some(url);
                        root.rebuild_theme(cx);
                    });
                })
                .detach();
            }
            if blurred_background && self.blur_url.as_deref() != Some(url.as_str()) && self.blur_loading.as_deref() != Some(url.as_str()) {
                self.blur_loading = Some(url.clone());
                let http = self.core.net.client().http().clone();
                let cache_dir = self.core.paths.cache_dir.clone();
                let url_for_blur = url.clone();
                let handle = self.core.net.spawn(async move { crate::ui::cover_effects::get_blurred_cover(http, cache_dir, url_for_blur, dark).await });
                let weak = cx.weak_entity();
                cx.spawn(async move |_this, cx| {
                    let path = handle.await.ok().flatten().map(|cover| cover.path);
                    let _ = weak.update(cx, |root, cx| {
                        root.blur_loading = None;
                        root.blur_path = path;
                        root.blur_url = Some(url);
                        root.rebuild_theme(cx);
                    });
                })
                .detach();
            }
        }

        let accent = if dynamic_accent { self.accent } else { None };
        let blurred = if blurred_background { self.blur_path.clone() } else { None };
        let blur_active = blurred_background && blurred.is_some();
        let new_theme = AppTheme::build(dark, accent, blurred, blur_active, tinted && dynamic_accent);
        self.theme = new_theme.clone();
        new_theme.install(cx);
        cx.notify();
    }

    pub fn on_prefs_changed(&mut self, cx: &mut Context<Self>) {
        let prefs = self.core.paths.read_prefs();
        let offline = prefs.get("force_offline").and_then(|v| v.as_bool()).unwrap_or(false);
        let offline_changed = offline != self.offline_forced;
        self.offline_forced = offline;
        self.sidebar_right = prefs.get("sidebar_position").and_then(|v| v.as_str()) == Some("right");
        self.core.player.set_normalize_volume(prefs.get("normalize_volume").and_then(|v| v.as_bool()).unwrap_or(true));
        self.core.player.set_history_mode(prefs.get("history_mode").and_then(|v| v.as_str()).unwrap_or("immediate"));
        self.core.player.set_keep_session(prefs.get("restore_queue").and_then(|v| v.as_bool()).unwrap_or(true));
        self.core.player.set_download_liked(prefs.get("download_liked").and_then(|v| v.as_bool()).unwrap_or(false));
        crate::net::twins::set_enabled(prefs.get("prefer_song_versions").and_then(|v| v.as_bool()).unwrap_or(true));
        self.core.discord.set_enabled(crate::discord::enabled_pref(&prefs));
        self.core.scrobbler.set_enabled(prefs.get("scrobble_enabled").and_then(|v| v.as_bool()).unwrap_or(true));
        if offline_changed {
            crate::net::offline::set_sealed(offline);
            self.core.online.invalidate();
            self.core.player.offline_changed();
            self.library.update(cx, |library, cx| library.apply_offline_state(cx));
            self.explore.update(cx, |explore, cx| explore.refresh(cx));
            self.home.update(cx, |home, cx| home.refresh(cx));
        }
        // Color-scheme flips invalidate the blurred backdrop.
        self.rebuild_theme(cx);
        self.notify_pages(cx);
        cx.notify();
    }

    fn notify_pages(&mut self, cx: &mut Context<Self>) {
        self.home.update(cx, |_, cx| cx.notify());
        self.explore.update(cx, |_, cx| cx.notify());
        self.library.update(cx, |_, cx| cx.notify());
        self.player_bar.update(cx, |_, cx| cx.notify());
        self.now_playing.update(cx, |_, cx| cx.notify());
        for page in self.home_stack.iter().chain(self.library_stack.iter()).chain(self.explore_stack.iter()) {
            page.notify(cx);
        }
    }

    fn on_online_changed(&mut self, online: bool, cx: &mut Context<Self>) {
        if online {
            self.toast(tr!("Back online"), cx);
            self.core.cover.retry_failed();
            self.library.update(cx, |library, cx| {
                library.apply_offline_state(cx);
                library.refresh(cx);
            });
            self.explore.update(cx, |explore, cx| explore.refresh(cx));
            self.home.update(cx, |home, cx| home.refresh(cx));
            if !self.core.net.client().is_authenticated() {
                let client = self.core.net.client().clone();
                self.core.net.spawn(async move {
                    let _ = client.validate().await;
                });
            }
        } else {
            self.toast(tr!("Offline - downloaded songs still available"), cx);
            self.library.update(cx, |library, cx| library.apply_offline_state(cx));
            self.explore.update(cx, |explore, cx| explore.refresh(cx));
            self.home.update(cx, |home, cx| home.refresh(cx));
        }
        cx.notify();
    }

    fn on_player_event(&mut self, event: &PlayerEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            PlayerEvent::TrackError { title, message, .. } => {
                let text = if title.is_empty() {
                    tr!("Couldn't play track: {reason}", reason = message.as_str())
                } else {
                    tr!("Couldn't play '{title}': {reason}", title = title.as_str(), reason = message.as_str())
                };
                self.toast(text, cx);
            }
            PlayerEvent::Notice(message) => self.toast(message.clone(), cx),
            PlayerEvent::QueueStarted => {
                let auto_open = self.core.paths.read_prefs().get("auto_open_queue").and_then(|v| v.as_bool()).unwrap_or(false);
                if auto_open && !self.compact && self.core.player.state().queue_length() > 0 {
                    self.show_queue = true;
                    cx.notify();
                }
            }
            PlayerEvent::Queue => {
                if self.core.player.state().queue_length() == 0 {
                    if self.show_queue || self.expanded {
                        self.show_queue = false;
                        self.expanded = false;
                        cx.notify();
                    }
                } else if self.stack().last().is_some_and(|p| matches!(p, PageView::Playlist(page) if page.read(cx).title() == tr!("Downloaded Songs"))) {
                    // keep the downloads page fresh when the queue changes
                }
            }
            PlayerEvent::Track => {
                let url = self.current_cover_url();
                if url != self.cover_url_seen {
                    self.cover_url_seen = url;
                    // A new track's cover decides the dynamic accent and blur.
                    self.accent_url = None;
                    self.accent_loading = None;
                    self.blur_url = None;
                    self.blur_loading = None;
                    self.blur_path = None;
                    self.rebuild_theme(cx);
                }
                cx.notify();
            }
            PlayerEvent::Auth => {
                let _ = window;
                self.library.update(cx, |library, cx| library.refresh(cx));
                cx.notify();
            }
            _ => {}
        }
    }

    fn startup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.core.demo.is_some() {
            return;
        }
        if crate::ui::account_dialogs::onboarding_pending(&self.core) {
            crate::ui::account_dialogs::open_onboarding(self.core.clone(), cx.entity(), window, cx);
            return;
        }
        if crate::ui::account_dialogs::release_notes_due(&self.core) {
            crate::ui::account_dialogs::open_release_notes(self.core.clone(), window, cx);
        }
        // Sign-in prompt when there is no saved session and the listener has not skipped it.
        let prefs = self.core.paths.read_prefs();
        let skipped = prefs.get("login_skipped").and_then(|v| v.as_bool()).unwrap_or(false);
        let auth = self.core.net.client().auth_state();
        let needs_login = matches!(auth, crate::net::ytmusic::AuthState::Anonymous | crate::net::ytmusic::AuthState::Invalid(_));
        if needs_login && !skipped {
            if self.core.online.is_online() {
                crate::ui::account_dialogs::open_login(self.core.clone(), cx.entity(), window, cx);
            } else {
                self.toast(tr!("No internet - running in offline mode"), cx);
            }
        }
        if self.core.paths.read_prefs().get("auto_open_queue").and_then(|v| v.as_bool()).unwrap_or(false)
            && self.core.player.state().queue_length() > 0
            && !self.compact
        {
            self.show_queue = true;
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let primary = modifiers.control || modifiers.platform;
        let has_input = window.has_focused_input(cx);

        if primary && key == "f" {
            self.open_search(cx);
            cx.stop_propagation();
            return;
        }
        if primary && key == "," {
            self.open_preferences(window, cx);
            cx.stop_propagation();
            return;
        }
        if primary && key == "e" {
            let expanded = !self.expanded;
            self.set_expanded(expanded, cx);
            cx.stop_propagation();
            return;
        }
        if (primary && key == "r") || key == "f5" {
            self.refresh_current(cx);
            cx.stop_propagation();
            return;
        }
        if primary && key == "q" {
            self.core.player.stop();
            cx.quit();
            return;
        }
        if (primary && key == "/") || key == "?" {
            crate::ui::account_dialogs::open_shortcuts(window, cx);
            cx.stop_propagation();
            return;
        }
        if key == "escape" {
            if self.search_open && !has_input {
                self.close_search(cx);
                cx.stop_propagation();
            } else if self.search_open && self.search_focus.is_focused(window) {
                self.close_search(cx);
                cx.stop_propagation();
            } else if !has_input && self.can_go_back() {
                self.go_back(cx);
                cx.stop_propagation();
            }
            return;
        }
        if has_input || primary || modifiers.alt {
            return;
        }
        if key == "space" {
            self.core.player.toggle_play();
            cx.stop_propagation();
        }
    }

    // -- downloads / uploads ------------------------------------------------

    fn start_download_pump(&mut self, cx: &mut Context<Self>) {
        if self.download_pump_started {
            return;
        }
        let Some(rx) = self.core.download_events.borrow_mut().take() else { return };
        self.download_pump_started = true;
        let weak = cx.weak_entity();
        cx.spawn(async move |_this, cx| {
            while let Ok(event) = rx.recv().await {
                let delivered = weak.update(cx, |root, cx| root.on_download_event(event, cx));
                if delivered.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_download_event(&mut self, event: crate::downloads::Event, cx: &mut Context<Self>) {
        use crate::downloads::Event as E;
        match event {
            E::Queued { video_id, title } => {
                self.download_rows.push(DownloadRow { video_id, title, status: tr!("Queued"), percent: None });
            }
            E::Named { video_id, title } => {
                if let Some(row) = self.download_rows.iter_mut().find(|r| r.video_id == video_id) {
                    row.title = title;
                }
            }
            E::Progress { video_id, fraction } => {
                if let Some(row) = self.download_rows.iter_mut().find(|r| r.video_id == video_id) {
                    row.percent = Some(fraction);
                    row.status = format!("{}%", (fraction.clamp(0.0, 1.0) * 100.0).round() as i32);
                }
            }
            E::Item { video_id, ok, message } => {
                if let Some(row) = self.download_rows.iter_mut().find(|r| r.video_id == video_id) {
                    row.status = if ok { tr!("Done") } else if message.is_empty() { tr!("Failed") } else { message };
                    if ok {
                        row.percent = Some(1.0);
                    }
                }
            }
            E::Advanced { done, total, title } => {
                self.download_label = title;
                self.download_fraction = (total > 0).then(|| done as f32 / total as f32);
            }
            E::Removed { video_id } => {
                self.download_rows.retain(|r| r.video_id != video_id);
                self.library.update(cx, |library, cx| library.refresh(cx));
            }
            E::Idle { downloaded } => {
                self.download_fraction = None;
                if downloaded > 0 {
                    self.toast(tr!("Downloads complete"), cx);
                    self.library.update(cx, |library, cx| library.refresh(cx));
                    for page in self.library_stack.iter().chain(self.explore_stack.iter()).chain(self.home_stack.iter()) {
                        if let PageView::Playlist(page) = page {
                            page.update(cx, |page, cx| page.reload_downloads(cx));
                        }
                    }
                }
                let weak = cx.weak_entity();
                cx.spawn(async move |_this, cx| {
                    cx.background_executor().timer(Duration::from_secs(5)).await;
                    let _ = weak.update(cx, |root, cx| {
                        if root.download_fraction.is_none() {
                            root.download_rows.clear();
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    // -- rendering ----------------------------------------------------------

    fn render_header(&self, compact: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let can_back = self.can_go_back();
        let title = self.active_title(cx);
        let has_queue = self.core.player.state().queue_length() > 0;
        let authenticated = self.core.player.state().authenticated();
        let account_name = self.core.player.state().account_name();
        let account_handle = self.core.player.state().account_handle();
        let account_photo = self.core.player.state().account_photo_url();
        let cover = self.core.cover.clone();
        let player = self.core.player.clone();
        let downloads_active = self.download_fraction.is_some() || !self.download_rows.is_empty() || self.upload_status.is_some();

        let mut left = div().flex().items_center().gap_1();
        if can_back {
            left = left.child(icon_button(
                "header-back",
                IconName::ArrowLeft,
                18.0,
                theme.fg,
                Some(tr!("Go Back")),
                cx.listener(|this, _, _window, cx| this.go_back(cx)),
            ));
        }
        left = left.child(icon_button(
            "header-search",
            IconName::Search,
            17.0,
            theme.fg,
            Some(tr!("Search")),
            cx.listener(|this, _, _window, cx| {
                if this.search_open {
                    this.close_search(cx);
                } else {
                    this.open_search(cx);
                }
            }),
        ));

        let mut center = div().flex().items_center().justify_center();
        if compact {
            center = center.child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg)
                    .truncate()
                    .child(if self.expanded { tr!("Now Playing").to_string() } else { title.clone() }),
            );
        } else {
            let mut tabs = div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .p(px(3.0))
                .rounded_full()
                .bg(theme.card_bg.opacity(0.55));
            for tab in [Tab::Home, Tab::Library, Tab::Explore] {
                let active = self.tab == tab && !self.expanded;
                let hover_bg = theme.hover;
                let selected_bg = theme.selected;
                let fg = if active { theme.fg } else { theme.dim_fg };
                tabs = tabs.child(
                    div()
                        .id(ElementId::Name(format!("tab-{}", tab.label()).into()))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(14.0))
                        .py(px(6.0))
                        .rounded_full()
                        .cursor_pointer()
                        .when(active, move |style| style.bg(selected_bg))
                        .when(!active, move |style| style.hover(move |h| h.bg(hover_bg)))
                        .child(icon(tab.icon(), 16.0, fg))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                .text_color(fg)
                                .child(tab.label()),
                        )
                        .on_click(cx.listener(move |this, _, _window, cx| this.select_tab(tab, cx))),
                );
            }
            center = center.child(tabs);
        }

        let mut right = div().flex().items_center().gap_1();
        // Refresh
        if self.expanded || self.stack().last().is_none_or(PageView::is_refreshable) {
            right = right.child(icon_button(
                "header-refresh",
                IconName::RefreshCw,
                16.0,
                theme.fg,
                Some(tr!("Refresh")),
                cx.listener(|this, _, _window, cx| this.refresh_current(cx)),
            ));
        }
        // Downloads / uploads indicator
        if downloads_active {
            let theme_for_pop = theme.clone();
            let rows = self
                .download_rows
                .iter()
                .map(|row| (row.title.clone(), row.status.clone(), row.percent, row.video_id.clone()))
                .collect::<Vec<_>>();
            let upload_status = self.upload_status.clone();
            let player_for_pop = player.clone();
            let root_for_pop = cx.entity();
            let downloads = self.core.downloads.clone();
            let fraction = self.download_fraction.unwrap_or(0.6);
            let icon_name = if self.upload_status.is_some() { IconName::Upload } else { IconName::Download };
            let popover = Popover::new("transfer-popover")
                .trigger(
                    Button::new("transfer-btn")
                        .ghost()
                        .icon(icon(icon_name, 17.0, theme.fg))
                        .tooltip(if upload_status.is_some() { tr!("Uploads") } else { tr!("Downloads") }),
                )
                .content(move |_state, _window, _cx| {
                    let mut list = div().v_flex().gap_2().min_w(px(260.0)).max_w(px(360.0));
                    if let Some(status) = &upload_status {
                        list = list.child(div().text_size(px(13.0)).text_color(theme_for_pop.fg).child(status.clone()));
                    }
                    if rows.is_empty() && upload_status.is_none() {
                        list = list.child(div().text_size(px(13.0)).text_color(theme_for_pop.dim_fg).child(tr!("No active downloads")));
                    }
                    for (title, status, percent, video_id) in rows {
                        let theme_row = theme_for_pop.clone();
                        let downloads_row = downloads.clone();
                        let root_row = root_for_pop.clone();
                        let player_row = player_for_pop.clone();
                        let _ = &player_row;
                        let mut row = div()
                            .v_flex()
                            .gap_1()
                            .p(px(6.0))
                            .rounded(px(8.0))
                            .bg(theme_row.card_bg)
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme_row.fg)
                                    .truncate()
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(div().text_size(px(12.0)).text_color(theme_row.dim_fg).child(status))
                                    .when(percent.is_none(), |el| {
                                        let downloads = downloads_row.clone();
                                        let root_row = root_row.clone();
                                        let id = video_id.clone();
                                        el.child(
                                            Button::new(ElementId::Name(format!("cancel-dl-{}", video_id).into()))
                                                .ghost()
                                                .small()
                                                .icon(icon(IconName::X, 12.0, theme_row.dim_fg))
                                                .on_click(move |_, _window, cx| {
                                                    downloads.cancel(&id);
                                                    root_row.update(cx, |root, cx| {
                                                        root.download_rows.retain(|r| r.video_id != id);
                                                        cx.notify();
                                                    });
                                                }),
                                        )
                                    }),
                            );
                        if let Some(p) = percent {
                            row = row.child(
                                div()
                                    .w_full()
                                    .h(px(4.0))
                                    .rounded_full()
                                    .bg(theme_row.border)
                                    .child(div().h_full().w(relative(p.clamp(0.0, 1.0) as f32)).rounded_full().bg(theme_row.accent)),
                            );
                        }
                        list = list.child(row);
                    }
                    div().p(px(8.0)).child(list)
                });
            right = right.child(popover);
        }
        // Avatar / sign in
        if authenticated {
            let theme_for_pop = theme.clone();
            let root_pop = cx.entity();
            let name = account_name.clone();
            let handle = account_handle.clone();
            let photo = account_photo.clone();
            let cover_for_avatar = cover.clone();
            let avatar = if photo.is_empty() {
                div()
                    .size(px(26.0))
                    .rounded_full()
                    .bg(theme.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.accent_fg)
                    .child(name.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_else(|| "M".to_owned()))
                    .into_any_element()
            } else {
                cover_art(&cover_for_avatar, &photo, "", 26.0, 13.0, theme.card_bg, theme.dim_fg)
            };
            let popover = Popover::new("account-popover")
                .trigger(
                    div()
                        .id("account-btn")
                        .cursor_pointer()
                        .rounded_full()
                        .p(px(2.0))
                        .hover({
                            let hover = theme.hover;
                            move |style| style.bg(hover)
                        })
                        .child(avatar),
                )
                .content(move |_state, _window, _cx| {
                    let theme = theme_for_pop.clone();
                    let root = root_pop.clone();
                    let mut pop = div().v_flex().gap_1().min_w(px(240.0)).p(px(6.0));
                    pop = pop
                        .child(
                            div()
                                .v_flex()
                                .gap_0p5()
                                .px(px(8.0))
                                .py(px(6.0))
                                .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(theme.fg).child(if name.is_empty() { tr!("Signed in").to_string() } else { name.clone() }))
                                .when(!handle.is_empty(), |el| el.child(div().text_size(px(12.0)).text_color(theme.dim_fg).child(handle.clone()))),
                        )
                        .child(hairline(&theme));
                    let items: Vec<(String, IconName, Box<dyn Fn(&mut App)>)> = vec![
                        (tr!("Listening History"), IconName::Clock, Box::new({ let root = root.clone(); move |cx| { let _ = root.update(cx, |root, cx| root.open_history(cx)); } })),
                        (tr!("Open Your Channel"), IconName::CircleUser, Box::new({ let root = root.clone(); move |cx| { let _ = root.update(cx, |root, cx| root.open_artist(None, String::new(), cx)); } })),
                        (tr!("Sign Out"), IconName::LogOut, Box::new({ let root = root.clone(); move |cx| { let _ = root.update(cx, |root, cx| root.sign_out(cx)); } })),
                    ];
                    for (label, icon_name, action) in items {
                        let theme_item = theme.clone();
                        pop = pop.child(
                            div()
                                .id(label)
                                .flex()
                                .items_center()
                                .gap_2()
                                .px(px(8.0))
                                .py(px(7.0))
                                .rounded(px(8.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(theme_item.hover))
                                .child(icon(icon_name, 16.0, theme_item.fg))
                                .child(div().text_size(px(13.0)).text_color(theme_item.fg).child(label))
                                .on_click(move |_, _window, cx| action(cx)),
                        );
                    }
                    pop
                });
            right = right.child(popover);
        } else {
            let theme_btn = theme.clone();
            right = right.child(
                Button::new("sign-in-btn")
                    .primary()
                    .rounded_full()
                    .label(tr!("Sign In"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_login(window, cx))),
            );
            if !compact {
                let _ = theme_btn;
            }
        }
        // Primary menu
        {
            let theme_menu = theme.clone();
            let root_menu = cx.entity();
            let core = self.core.clone();
            let player_menu = self.core.player.clone();
            right = right.child(
                Button::new("main-menu-btn")
                    .ghost()
                    .icon(icon(IconName::EllipsisVertical, 18.0, theme.fg))
                    .tooltip(tr!("Main Menu"))
                    .dropdown_menu(move |menu, _window, _cx| {
                        let color_scheme = core.paths.read_prefs().get("color_scheme").and_then(|v| v.as_str()).unwrap_or("default").to_owned();
                        let root_a = root_menu.clone();
                        let root_b = root_menu.clone();
                        let root_c = root_menu.clone();
                        let root_d = root_menu.clone();
                        let root_e = root_menu.clone();
                        let root_f = root_menu.clone();
                        let menu = menu
                            .label(tr!("Appearance"))
                            .item(PopupMenuItem::new(tr!("Follow System")).icon(icon(IconName::Monitor, 16.0, theme_menu.fg)).checked(color_scheme == "default").on_click(move |_, _window, cx| {
                                let root = root_a.clone();
                                root.update(cx, |root, cx| root.set_color_scheme("default", cx));
                            }))
                            .item(PopupMenuItem::new(tr!("Light")).icon(icon(IconName::Sun, 16.0, theme_menu.fg)).checked(color_scheme == "light").on_click(move |_, _window, cx| {
                                let root = root_b.clone();
                                root.update(cx, |root, cx| root.set_color_scheme("light", cx));
                            }))
                            .item(PopupMenuItem::new(tr!("Dark")).icon(icon(IconName::Moon, 16.0, theme_menu.fg)).checked(color_scheme == "dark").on_click(move |_, _window, cx| {
                                let root = root_c.clone();
                                root.update(cx, |root, cx| root.set_color_scheme("dark", cx));
                            }))
                            .separator()
                            .item(PopupMenuItem::new(tr!("Downloaded Songs")).icon(icon(IconName::Download, 16.0, theme_menu.fg)).on_click(move |_, _window, cx| {
                                let root = root_d.clone();
                                root.update(cx, |root, cx| root.open_downloads(cx));
                            }))
                            .item(PopupMenuItem::new(tr!("Uploaded Songs")).icon(icon(IconName::Upload, 16.0, theme_menu.fg)).on_click(move |_, _window, cx| {
                                let root = root_e.clone();
                                root.update(cx, |root, cx| root.open_uploads(cx));
                            }))
                            .item(PopupMenuItem::new(tr!("Keyboard Shortcuts")).icon(icon(IconName::Keyboard, 16.0, theme_menu.fg)).on_click(move |_, window, cx| {
                                crate::ui::account_dialogs::open_shortcuts(window, cx);
                            }))
                            .separator()
                            .item(PopupMenuItem::new(tr!("Preferences")).icon(icon(IconName::Settings, 16.0, theme_menu.fg)).on_click(move |_, window, cx| {
                                let root = root_f.clone();
                                root.update(cx, |root, cx| root.open_preferences(window, cx));
                            }))
                            .item(PopupMenuItem::new(tr!("What's New")).icon(icon(IconName::Sparkles, 16.0, theme_menu.fg)).on_click({
                                let core_whats_new = core.clone();
                                move |_, window, cx| {
                                    crate::ui::account_dialogs::open_release_notes(core_whats_new.clone(), window, cx);
                                }
                            }))
                            .item(PopupMenuItem::new(tr!("About Mixtapes")).icon(icon(IconName::Info, 16.0, theme_menu.fg)).on_click({
                                let core_about = core.clone();
                                move |_, window, cx| {
                                    crate::ui::account_dialogs::open_about(&core_about, window, cx);
                                }
                            }))
                            .separator()
                            .item(PopupMenuItem::new(tr!("Quit")).icon(icon(IconName::LogOut, 16.0, theme_menu.fg)).on_click(move |_, _window, cx| {
                                player_menu.stop();
                                cx.quit();
                            }));
                        menu
                    }),
            );
        }
        let _ = window;
        div()
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .w_full()
            .px(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .when(!theme.blur_active, |el| el.bg(theme.header_bg))
            .child(left)
            .child(center)
            .child(right)
    }

    pub fn set_color_scheme(&mut self, value: &str, cx: &mut Context<Self>) {
        let value = value.to_owned();
        self.core.paths.update_prefs(|prefs| {
            prefs.insert("color_scheme".into(), serde_json::Value::String(value));
        });
        self.accent_url = None;
        self.accent_loading = None;
        self.blur_url = None;
        self.blur_loading = None;
        self.blur_path = None;
        self.core.cover.retry_failed();
        self.on_prefs_changed(cx);
    }

    fn render_search_bar(&self, theme: &AppTheme, cx: &mut Context<Self>) -> Div {
        let mut bar = div().w_full().flex().flex_col().items_center().gap_2().px(px(16.0)).pb(px(10.0));
        bar = bar.child(
            div().w_full().max_w(px(640.0)).child(
                Input::new(&self.search_input)
                    .id("search-input")
                    .w_full()
                    .cleanable(true)
                    .prefix(icon(IconName::Search, 16.0, theme.dim_fg)),
            ),
        );
        if self.search_text.trim().is_empty() && !self.recent_searches.is_empty() && self.filterable_active_or_library() {
            let mut recents = div().w_full().max_w(px(640.0)).v_flex().gap_1();
            recents = recents.child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(theme.dim_fg).px(px(4.0)).child(tr!("Recent searches")));
            for query in self.recent_searches.clone() {
                let t = theme.clone();
                let q = query.clone();
                recents = recents.child(
                    div()
                        .id(ElementId::Name(format!("recent-{}", query).into()))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.hover))
                        .child(icon(IconName::Search, 14.0, t.dim_fg))
                        .child(div().text_size(px(13.0)).text_color(t.fg).child(query))
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.search_text = q.clone();
                            this.pending_set_search = Some(q.clone());
                            this.apply_filter(&q, cx);
                            this.run_search(cx);
                            cx.notify();
                        })),
                );
            }
            let t = theme.clone();
            recents = recents.child(
                div()
                    .id("clear-recent-searches")
                    .cursor_pointer()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(8.0))
                    .hover(move |s| s.bg(t.hover))
                    .text_size(px(12.0))
                    .text_color(theme.accent_text)
                    .child(tr!("Clear Recent Searches"))
                    .on_click(cx.listener(|this, _, _window, cx| this.clear_recent_searches(cx))),
            );
            bar = bar.child(recents);
        }
        bar
    }

    fn filterable_active_or_library(&self) -> bool {
        self.tab == Tab::Library && self.stack().is_empty()
    }

    fn render_compact_tabs(&self, theme: &AppTheme, cx: &mut Context<Self>) -> Div {
        let mut row = div()
            .h(px(54.0))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_around()
            .border_t_1()
            .border_color(theme.border)
            .when(!theme.blur_active, |el| el.bg(theme.header_bg));
        for tab in [Tab::Home, Tab::Library, Tab::Explore] {
            let active = self.tab == tab && !self.expanded;
            let hover_bg = theme.hover;
            let selected_bg = theme.selected;
            let fg = if active { theme.fg } else { theme.dim_fg };
            row = row.child(
                div()
                    .id(ElementId::Name(format!("compact-tab-{}", tab.label()).into()))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_0p5()
                    .flex_1()
                    .h_full()
                    .cursor_pointer()
                    .rounded(px(10.0))
                    .when(active, move |s| s.bg(selected_bg))
                    .hover(move |s| s.bg(hover_bg))
                    .child(icon(tab.icon(), 19.0, fg))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .text_color(fg)
                            .child(tab.label()),
                    )
                    .on_click(cx.listener(move |this, _, _window, cx| this.select_tab(tab, cx))),
            );
        }
        row
    }
}

impl Render for AppRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = window.viewport_size().width;
        let compact = width < px(500.0);
        self.compact = compact;

        if self.pending_clear_search {
            self.pending_clear_search = false;
            let input = self.search_input.clone();
            cx.defer_in(window, move |_root, window, cx| {
                input.update(cx, |state, cx| state.set_value("", window, cx));
            });
        }
        if let Some(text) = self.pending_set_search.take() {
            let input = self.search_input.clone();
            cx.defer_in(window, move |_root, window, cx| {
                input.update(cx, |state, cx| {
                    state.set_value(text, window, cx);
                    state.focus(window, cx);
                });
            });
        }
        if self.pending_focus_search {
            self.pending_focus_search = false;
            let handle = self.search_focus.clone();
            cx.defer_in(window, move |_root, window, cx| {
                window.focus(&handle, cx);
            });
        }

        let theme = self.theme.clone();
        let has_queue = self.core.player.state().queue_length() > 0;

        let mut root = div()
            .id("app-root")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.window_bg)
            .text_color(theme.fg)
            .font_family("Adwaita Sans")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.on_key_down(event, window, cx)));

        if theme.blur_active {
            if let Some(path) = theme.blurred.clone() {
                root = root
                    .child(div().absolute().inset_0().child(img(path).size_full().object_fit(ObjectFit::Cover)))
                    .child(div().absolute().inset_0().bg(theme.window_bg.opacity(if theme.dark { 0.50 } else { 0.35 })));
            }
        }

        // Header and search row.
        let mut column = div().relative().flex().flex_col().flex_1().min_h_0().w_full();
        column = column.child(self.render_header(compact, window, cx));
        if self.search_open {
            column = column.child(self.render_search_bar(&theme, cx));
        }

        // Main content.
        let content: AnyElement = if self.expanded {
            self.now_playing.clone().into_any_element()
        } else if compact && self.show_queue {
            self.queue_panel.clone().into_any_element()
        } else if let Some(page) = self.stack().last() {
            page.entity()
        } else {
            match self.tab {
                Tab::Home => self.home.clone().into_any_element(),
                Tab::Library => self.library.clone().into_any_element(),
                Tab::Explore => self.explore.clone().into_any_element(),
            }
        };

        let mut body = div().flex().flex_row().flex_1().min_h_0().min_w_0().w_full();
        let show_sidebar = self.show_queue && !compact && !self.expanded;
        if show_sidebar && !self.sidebar_right {
            body = body.child(
                div()
                    .w(px(320.0))
                    .h_full()
                    .flex_none()
                    .border_r_1()
                    .border_color(theme.border)
                    .when(theme.blur_active, |el| el.bg(theme.sidebar_bg.opacity(0.55)))
                    .when(!theme.blur_active, |el| el.bg(theme.sidebar_bg))
                    .child(self.queue_panel.clone()),
            );
        }
        body = body.child(div().flex_1().min_w_0().min_h_0().h_full().child(content));
        if show_sidebar && self.sidebar_right {
            body = body.child(
                div()
                    .w(px(320.0))
                    .h_full()
                    .flex_none()
                    .border_l_1()
                    .border_color(theme.border)
                    .when(theme.blur_active, |el| el.bg(theme.sidebar_bg.opacity(0.55)))
                    .when(!theme.blur_active, |el| el.bg(theme.sidebar_bg))
                    .child(self.queue_panel.clone()),
            );
        }
        column = column.child(body);

        // Player bar and bottom tabs.
        if has_queue && (!self.expanded || compact) {
            column = column.child(self.player_bar.clone());
        }
        if compact && !self.expanded {
            column = column.child(self.render_compact_tabs(&theme, cx));
        }
        root = root.child(column);

        // Toasts overlay.
        if !self.toasts.is_empty() {
            let mut overlay = div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(if has_queue { 128.0 } else { 76.0 }))
                .flex()
                .flex_col()
                .items_center()
                .gap_2();
            for toast in &self.toasts {
                overlay = overlay.child(
                    div()
                        .px(px(16.0))
                        .py(px(10.0))
                        .rounded(px(12.0))
                        .bg(theme.popover_bg)
                        .border_1()
                        .border_color(theme.border)
                        .shadow_lg()
                        .text_size(px(13.0))
                        .text_color(theme.fg)
                        .child(toast.message.clone()),
                );
            }
            root = root.child(overlay);
        }
        root
    }
}
