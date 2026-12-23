#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod auth;
mod pixiv;
mod sync;
mod ui;

use pixiview::db;

use std::sync::Arc;

use gpui_kit::{
    AppContext, AssetSource, Bounds, Result, SharedString, TitlebarOptions, WindowBounds,
    WindowDecorations, WindowOptions, point, px, rgb, size,
};

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        ArrowUpDown,
        Bookmark,
        ChevronLeft,
        ChevronRight,
        Compass,
        Download,
        ExternalLink,
        Eye,
        Globe,
        Heart,
        Image,
        Layers,
        Lock,
        LockOpen,
        LogOut,
        MessageSquare,
        Pencil,
        Rss,
        Search,
        Tag,
        ThumbsUp,
        Trophy,
        UserCheck,
        UserPlus,
        UserRound
    ]
);

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

fn main() {
    #[cfg(target_os = "windows")]
    // SAFETY:
    // Called at the very start of `main` before any other threads exist,
    // as required by `gpui-webview` so the WebView2 child view renders on Windows.
    unsafe {
        std::env::set_var("GPUI_DISABLE_DIRECT_COMPOSITION", "true");
    }

    #[cfg(target_os = "linux")]
    let app = gpui_kit::platform::linux(gpui_kit::WindowingModes::X11);
    #[cfg(not(target_os = "linux"))]
    let app = gpui_kit::application();

    let http_client = match pixiv::PixivHttpClient::new() {
        Ok(client) => Arc::new(client),
        Err(error) => {
            eprintln!("Could not initialize Pixiview HTTP client: {error}");
            return;
        }
    };

    app.with_assets(AppAssets)
        .with_http_client(http_client)
        .run(|cx| {
            gpui_kit::init(cx);
            ui::init_shortcuts(cx);
            gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, cx);
            // Pixiv Blue (#0096FA) is the product accent; the rest uses semantic dark theme roles.
            gpui_kit::component::Theme::update(cx, |theme| {
                theme.primary = rgb(0x0000_96FA).into();
                theme.primary_hover = rgb(0x0000_86E0).into();
                theme.primary_active = rgb(0x0000_76C7).into();
                theme.button_primary = theme.primary;
                theme.button_primary_hover = theme.primary_hover;
                theme.button_primary_active = theme.primary_active;
                theme.ring = theme.primary;
            });

            let options = WindowOptions {
                #[cfg(target_os = "linux")]
                app_id: Some("pixiview".into()),
                window_bounds: Some(WindowBounds::Maximized(Bounds::centered(
                    None,
                    size(px(1440.), px(900.)),
                    cx,
                ))),
                window_min_size: Some(size(px(960.), px(640.))),
                window_decorations: Some(WindowDecorations::Client),
                titlebar: Some(TitlebarOptions {
                    traffic_light_position: Some(point(px(9.), px(17.))),
                    ..gpui_kit::component::TitleBar::title_bar_options()
                }),
                ..gpui_kit::component::TitleBar::window_options()
            };

            let client = match pixiv::PixivClient::new() {
                Ok(client) => client,
                Err(error) => {
                    eprintln!("Could not initialize Pixiview API client: {error}");
                    return;
                }
            };

            let store = match pixiv::run_blocking_init(db::BookmarkStore::open_default()) {
                Ok(store) => store,
                Err(error) => {
                    eprintln!("Could not initialize Pixiview bookmark database: {error}");
                    return;
                }
            };

            let open = gpui_kit::open_window(options, cx, |window, cx| {
                window.set_window_title("Pixiview");
                let view = cx.new(|cx| ui::WorkspaceView::new(client, store, window, cx));
                view.update(cx, |view, cx| {
                    view.focus_keyboard(window, cx);
                    if !view.restore_saved_session(window, cx) {
                        view.start_login(window, cx);
                    }
                });
                view
            });

            cx.spawn(async move |cx| {
                if let Err(error) = open.await {
                    eprintln!("Could not open Pixiview: {error}");
                    return;
                }
                cx.update(|cx| cx.activate(true));
            })
            .detach();
        });
}
