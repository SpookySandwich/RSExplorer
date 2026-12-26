//! Settings and initial setup share the same actions and preference state.
use crate::locale::{Text, tr, trf};
use crate::{
    app::{RSExplorer, work::on_worker},
    icons::Icon,
    native_actions::{self, Request},
    scroll_focus::ScrollFocus,
    settings::{Card, Expansion, Page, group},
    tabs::Workspace,
};
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, Global, InteractiveElement, ParentElement,
    Render, Role, Stateful, Styled, Window, div,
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

#[derive(Default)]
struct Setup {
    pending: Option<&'static str>,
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

    fn run(&mut self, id: &'static str, request: Request, window: &Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.pending = Some(id);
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

const DEFAULT: &str = "default-file-manager";

/// The card that makes RSExplorer the default file manager, and what kept it from that.
fn default_manager<E: Render + 'static>(
    state: &Entity<State>,
    page: &Page<E>,
    cx: &App,
) -> Vec<AnyElement> {
    let owner = &state.read(cx).setup;
    let current = owner.read(cx);
    let registration = crate::default_manager::registered();
    let pending = current.pending == Some(DEFAULT);
    let title = tr(Text::DefaultManager);
    let card = Card::new("default-file-manager-card", title)
        .glyph(Icon::FileExplorer)
        .enabled(!pending)
        .detail(match &registration {
            Ok(_) if pending => tr(Text::WaitingForConfirmation),
            Ok(_) => tr(Text::DefaultManagerText),
            Err(_) => tr(Text::DefaultManagerUnknown),
        });
    let card = match registration {
        Ok(on) => {
            let setup = owner.clone();
            card.control(
                page.switch(DEFAULT, title, on, !pending, move |window, cx| {
                    setup.update(cx, |setup, cx| {
                        setup.run(DEFAULT, Request::DefaultManager, window, cx)
                    });
                }),
            )
        }
        Err(_) => card,
    };
    let problem = current.error(DEFAULT).map(|error| page.problem(error));
    [page.card(card)].into_iter().chain(problem).collect()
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
        default_manager(&state, &page, cx),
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
        .children(default_manager(&state, &page, cx))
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
            [
                link("source-code", tr(Text::SourceCode), repository!("")),
                link(
                    "report-problem",
                    tr(Text::ReportProblem),
                    repository!("/issues/new/choose"),
                ),
                link("whats-new", tr(Text::WhatsNew), repository!("/releases")),
                Card::new("credits", tr(Text::Credits)).links(credits),
            ],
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
