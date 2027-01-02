//! Settings and initial setup share the same actions and preference state.
use crate::locale::{Text, tr, trf};
use crate::{
    app::{RSExplorer, work::on_worker},
    icons::Icon,
    native_actions::{self, Request},
    prefs,
    scroll_focus::ScrollFocus,
    settings::{Card, Expansion, Page, group},
    tabs::Workspace,
    update::{self, Updates},
};
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, Global, InteractiveElement, ParentElement,
    Render, Role, SharedString, Stateful, Styled, Window, div,
};

pub(crate) const LOCATION: &str = "::rsexplorer-settings";

/// A page of RSExplorer's repository.
macro_rules! repository {
    ($page:literal) => {
        concat!("https://github.com/SpookySandwich/RSExplorer", $page)
    };
}

struct State {
    navigation: ScrollFocus,
    about: Expansion,
    setup: Entity<Setup>,
}

impl State {
    fn mount<E: 'static>(window: &mut Window, cx: &mut Context<E>) -> Entity<Self> {
        window.use_keyed_state(("settings", cx.entity_id()), cx, |window, cx| {
            let setup = Setup::shared(cx);
            // Windows' own settings may have changed it meanwhile.
            cx.observe_window_activation(window, |_, _, cx| cx.notify())
                .detach();
            cx.observe(&setup, |_, _, cx| cx.notify()).detach();
            State {
                navigation: ScrollFocus::default(),
                about: Expansion::new(true),
                setup,
            }
        })
    }
}

// All open settings pages share the native prompt.
struct Shared(Entity<Setup>);
impl Global for Shared {}

/// What stands at the end of a setup card.
#[derive(Clone, Copy)]
enum Offer {
    Switch(bool),
    /// A button in place of the switch, until Windows has let the service in.
    Approve,
}

struct Pending {
    id: &'static str,
    shown: Offer,
    /// It waits for an answer of the user's.
    asks: bool,
}

#[derive(Default)]
struct Setup {
    pending: Option<Pending>,
    error: Option<(&'static str, String)>,
}

impl Setup {
    fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(Shared(setup)) = cx.try_global::<Shared>() {
            return setup.clone();
        }
        let setup = cx.new(|_| Self::default());
        crate::window_cache::set(cx, Shared(setup.clone()));
        setup
    }

    fn run(
        &mut self,
        id: &'static str,
        offer: Offer,
        request: Request,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        let asks = request.asks();
        let shown = match offer {
            Offer::Switch(on) if !asks => Offer::Switch(!on),
            offer => offer,
        };
        self.pending = Some(Pending { id, shown, asks });
        self.error = None;
        cx.notify();
        let hwnd = crate::owner_hwnd(window);
        cx.spawn(async move |this, cx| {
            let result = on_worker("rsexplorer-settings", move || {
                native_actions::execute(request, hwnd)
            })
            .await
            .map_err(|error| error.to_string())
            .and_then(|r| r);
            let _ = this.update(cx, |state, cx| {
                state.pending = None;
                state.error = result
                    .err()
                    .filter(|text| !text.is_empty())
                    .map(|text| (id, text));
                cx.refresh_windows();
            });
        })
        .detach();
    }

    fn error(&self, id: &'static str) -> Option<String> {
        let (action, message) = self.error.as_ref()?;
        (*action == id).then(|| message.clone())
    }
}

fn default_manager() -> std::io::Result<Offer> {
    crate::default_manager::registered().map(Offer::Switch)
}

fn fast_search() -> std::io::Result<Offer> {
    crate::shell::search_service::state().map(|on| on.map_or(Offer::Approve, Offer::Switch))
}

/// Welcome and Settings have the same two cards. Keep what a card shows while a prompt is open, then
/// read the actual Windows registrations again, including after a cancellation.
fn setup_cards<E: Render + 'static>(
    state: &Entity<State>,
    page: &Page<E>,
    cx: &App,
) -> Vec<AnyElement> {
    let owner = &state.read(cx).setup;
    let current = owner.read(cx);
    let pending = current.pending.as_ref();
    let enabled = !pending.is_some_and(|pending| pending.asks);
    let mut cards = Vec::with_capacity(2);
    let mut add = |id: &'static str,
                   title: &'static str,
                   card: Card,
                   read: fn() -> std::io::Result<Offer>,
                   detail: Text,
                   unknown: Text,
                   request: fn(Offer) -> Request| {
        let own = pending.filter(|pending| pending.id == id);
        let card = card.enabled(enabled);
        let card = match own.map_or_else(read, |own| Ok(own.shown)) {
            Ok(offer) => {
                let setup = owner.clone();
                let run = move |window: &mut Window, cx: &mut App| {
                    setup.update(cx, |setup, cx| {
                        setup.run(id, offer, request(offer), window, cx);
                    });
                };
                let waits = own.is_some_and(|own| own.asks);
                card.detail(tr(if waits {
                    Text::WaitingForConfirmation
                } else {
                    detail
                }))
                .control(match offer {
                    Offer::Switch(on) => page.switch(id, title, on, enabled, run),
                    Offer::Approve => page.button(id, tr(Text::TurnOnService), enabled, run),
                })
            }
            Err(_) => card.detail(tr(unknown)),
        };
        cards.push(page.card(card));
        if let Some(error) = current.error(id) {
            cards.push(page.problem(error));
        }
    };
    let title = tr(Text::DefaultManager);
    add(
        "default-file-manager",
        title,
        Card::new("default-file-manager-card", title).glyph(Icon::FileExplorer),
        default_manager,
        Text::DefaultManagerText,
        Text::DefaultManagerUnknown,
        |_| Request::DefaultManager,
    );
    if crate::shell::search_service::available() {
        let title = tr(Text::FastSearch);
        add(
            "fast-search",
            title,
            Card::new("fast-search-card", title).glyph(Icon::SearchSubmit),
            fast_search,
            Text::FastSearchText,
            Text::FastSearchUnknown,
            |offer| match offer {
                Offer::Switch(on) => Request::FastSearch(!on),
                Offer::Approve => Request::ApproveSearch,
            },
        );
    }
    cards
}

fn folder_sizes<E: Render + 'static>(page: &Page<E>, cx: &App) -> AnyElement {
    let on = cx.global::<prefs::FolderSizes>().0;
    let title = tr(Text::FolderSizes);
    let switch = page.switch("folder-sizes", title, on, true, move |_, cx| {
        prefs::set_folder_sizes(!on, cx);
    });
    page.card(
        Card::new("folder-sizes-card", title)
            .glyph(Icon::SearchSize)
            .detail(tr(Text::FolderSizesText))
            .control(switch),
    )
}

/// Only a copy that the setup installed updates itself.
fn automatic_updates<E: Render + 'static>(page: &Page<E>, cx: &App) -> Option<AnyElement> {
    let updates = update::shared(cx)?;
    let on = updates.read(cx).automatic();
    let title = tr(Text::AutomaticUpdates);
    let switch = page.switch("automatic-updates", title, on, true, move |_, cx| {
        updates.update(cx, |updates, cx| updates.set_automatic(!on, cx));
    });
    Some(
        page.card(
            Card::new("automatic-updates-card", title)
                .glyph(Icon::Refresh)
                .detail(tr(Text::AutomaticUpdatesText))
                .control(switch),
        ),
    )
}

/// For people who can't reach GitHub.
fn update_proxy<E: Render + 'static>(page: &Page<E>, cx: &App) -> Option<AnyElement> {
    let updates = update::shared(cx)?;
    let on = updates.read(cx).proxy();
    let title = tr(Text::GitHubProxy);
    let switch = page.switch("update-proxy", title, on, true, move |_, cx| {
        updates.update(cx, |updates, cx| updates.set_proxy(!on, cx));
    });
    Some(
        page.card(
            Card::new("update-proxy-card", title)
                .glyph(Icon::Globe)
                .detail(tr(Text::GitHubProxyText))
                .control(switch),
        ),
    )
}

/// The row under the version: what is known of a newer one, and what can be done about it.
fn updates_row<E: Render + 'static>(page: &Page<E>, cx: &App) -> Option<Card> {
    use update::State;
    let updates = update::shared(cx)?;
    let state = updates.read(cx).state();
    let detail = match state {
        State::Idle => None,
        State::Current => Some(tr(Text::UpToDate).into()),
        State::Checking => Some(tr(Text::CheckingForUpdates).into()),
        State::Downloading => Some(tr(Text::DownloadingUpdate).into()),
        State::Ready(_) if updates.read(cx).installs_itself() => Some(tr(Text::UpdateReady).into()),
        State::Ready(_) => Some(tr(Text::UpdateOnRestart).into()),
        State::Failed(error) => Some(SharedString::from(error)),
    };
    let busy = matches!(state, State::Checking | State::Downloading);
    let (label, enabled, run): (_, _, fn(&mut Updates, &mut Context<Updates>)) = match state {
        State::Ready(_) => (
            Text::RestartToUpdate,
            Updates::can_restart(cx),
            Updates::restart,
        ),
        _ => (Text::CheckForUpdates, !busy, Updates::check),
    };
    let button = page.button("update", tr(label), enabled, {
        let updates = updates.clone();
        move |_, cx| updates.update(cx, run)
    });
    let card = Card::new("updates", tr(Text::Updates)).control(button);
    Some(match detail {
        Some(detail) => card.detail(detail),
        None => card,
    })
}

/// This screen is outside the tab model. It cannot become a path, affect
/// history, or steal a folder or file-selection request from another process.
pub(crate) fn welcome(window: &mut Window, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let state = State::mount(window, cx);
    let owner = cx.weak_entity();
    let page = Page::for_welcome(&state.read(cx).navigation, window, cx);
    page.welcome(
        |side| crate::app_icon::artwork(side, window.scale_factor()),
        tr(Text::WelcomeTitle),
        setup_cards(&state, &page, cx)
            .into_iter()
            .chain(automatic_updates(&page, cx)),
        tr(Text::WelcomeText),
        (
            tr(Text::StartBrowsing),
            move |window: &mut Window, cx: &mut App| {
                let _ = owner.update(cx, |workspace, cx| workspace.start_browsing(window, cx));
            },
        ),
    )
}

pub(crate) fn render(
    app: &mut RSExplorer,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Stateful<Div> {
    if let Some(error) = app.error.take() {
        // Folder Options is all that can be asked of the Shell here.
        crate::windows_ui::report_error(window, tr(Text::FolderOptions).into(), error, cx);
    }
    let state = State::mount(window, cx);
    let page = Page::new(&state.read(cx).navigation, window, cx);
    let options = cx.weak_entity();
    let integration = group(tr(Text::WindowsIntegration))
        .children(setup_cards(&state, &page, cx))
        .child(folder_sizes(&page, cx))
        .children(automatic_updates(&page, cx))
        .children(update_proxy(&page, cx))
        .child(
            page.card(
                Card::new("folder-options", tr(Text::FolderOptions))
                    .glyph(Icon::Sliders)
                    .detail(tr(Text::OptionsTip))
                    .opens(Role::Button, move |window, cx| {
                        let _ = options.update(cx, |app, cx| {
                            app.run_native(Request::FolderOptions, window, cx)
                        });
                    }),
            ),
        );
    let open =
        |url: &'static str| move |_: &mut Window, cx: &mut App| native_actions::open_link(url, cx);
    let link = |id, title, url| Card::new(id, title).opens(Role::Link, open(url));
    let credits = [
        page.link(
            "gpui-fast",
            "GPUI Fast",
            open("https://github.com/longbridge/gpui-fast"),
        ),
        page.link(
            "glint",
            tr(Text::GlintCredit),
            open("https://github.com/shadijhade/glint"),
        ),
        page.link(
            "license",
            tr(Text::License),
            open(repository!("/blob/main/LICENSE")),
        ),
    ];
    let disclosure = state.clone();
    let about = group(tr(Text::About)).child(
        page.expander(
            Card::new("about", "RSExplorer")
                .picture(crate::app_icon::artwork(
                    Card::PICTURE,
                    window.scale_factor(),
                ))
                .detail(tr(Text::Copyright))
                .note(trf(Text::Version, &[&env!("CARGO_PKG_VERSION")])),
            &state.read(cx).about,
            std::iter::once(updates_row(&page, cx).unwrap_or_else(|| {
                link(
                    "updates",
                    tr(Text::CheckForUpdates),
                    repository!("/releases/latest"),
                )
            }))
            .chain([
                link("source-code", tr(Text::SourceCode), repository!("")),
                link(
                    "report-problem",
                    tr(Text::ReportProblem),
                    repository!("/issues/new/choose"),
                ),
                link("whats-new", tr(Text::WhatsNew), repository!("/releases")),
                Card::new("credits", tr(Text::Credits)).links(credits),
            ]),
            move |_, cx| {
                disclosure.update(cx, |settings, cx| {
                    settings.about.toggle();
                    cx.notify();
                });
            },
        ),
    );
    page.render(
        tr(Text::RSExplorerSettings),
        div().flex().flex_col().child(integration).child(about),
    )
    // The page has the keyboard when it opens, and shows no ring. Tab goes from one control to
    // the next without a stop at it.
    .track_focus(&app.focus_handle(cx).tab_stop(false))
}
