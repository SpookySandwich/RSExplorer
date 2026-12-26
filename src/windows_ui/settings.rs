//! Windows can send a settings notification from any apartment. Coalesce
//! notifications and read the current values on the GPUI thread. No timer
//! and no per-row WinRT calls are needed.
use super::WindowChrome;
use crate::fluent::Theme;
use gpui::App;
use windows::{
    Foundation::TypedEventHandler,
    UI::ViewManagement::{AccessibilitySettings, UISettings},
};

#[derive(Default)]
pub(super) struct Settings {
    preferences: Option<UISettings>,
    access: Option<AccessibilitySettings>,
    listeners: Vec<Box<dyn FnOnce()>>,
}

impl Drop for Settings {
    fn drop(&mut self) {
        for unregister in self.listeners.drain(..) {
            unregister();
        }
    }
}

impl Settings {
    pub(super) fn listen(cx: &mut App) -> Self {
        let mut state = Self {
            preferences: UISettings::new().ok(),
            access: AccessibilitySettings::new().ok(),
            listeners: Vec::new(),
        };
        let (tx, rx) = async_channel::bounded(1);
        macro_rules! watch {
            ($source:ident,$subscribe:ident,$unsubscribe:ident) => {{
                let tx = tx.clone();
                let handler = TypedEventHandler::new(move |_, _| {
                    let _ = tx.try_send(());
                    Ok(())
                });
                if let Ok(token) = $source.$subscribe(&handler) {
                    let owner = $source.clone();
                    state.listeners.push(Box::new(move || {
                        let _ = owner.$unsubscribe(token);
                    }));
                }
            }};
        }
        if let Some(ui) = &state.preferences {
            watch!(ui, AnimationsEnabledChanged, RemoveAnimationsEnabledChanged);
            watch!(
                ui,
                AutoHideScrollBarsChanged,
                RemoveAutoHideScrollBarsChanged
            );
            watch!(
                ui,
                AdvancedEffectsEnabledChanged,
                RemoveAdvancedEffectsEnabledChanged
            );
            watch!(ui, ColorValuesChanged, RemoveColorValuesChanged);
        }
        if let Some(access) = &state.access {
            watch!(access, HighContrastChanged, RemoveHighContrastChanged);
        }
        cx.spawn(async move |cx| {
            while rx.recv().await.is_ok() {
                cx.update(|cx| {
                    Theme::refresh_accent();
                    refresh(cx);
                    cx.refresh_windows();
                });
            }
        })
        .detach();
        state
    }
}

pub(super) fn refresh(cx: &mut App) {
    let state = cx.global::<WindowChrome>();
    let ui = state.settings.preferences.as_ref();
    let contrast = state
        .settings
        .access
        .as_ref()
        .is_some_and(|access| access.HighContrast().unwrap_or(false));
    let changed = Theme::update_contrast(contrast);
    let mut animations = ui.and_then(|s| s.AnimationsEnabled().ok()).unwrap_or(true);
    let mut auto_hide = ui.and_then(|s| s.AutoHideScrollBars().ok()).unwrap_or(true);
    if Theme::test_palette().is_some() {
        if std::env::var_os("RSEXPLORER_TEST_REDUCE_MOTION").is_some() {
            animations = false;
        }
        auto_hide = std::env::var_os("RSEXPLORER_TEST_SCROLLBARS").is_none();
    }
    let effects = !contrast
        && !Theme::test_palette().is_some_and(Theme::contrast)
        && ui.is_some_and(|s| s.AdvancedEffectsEnabled().unwrap_or(false));
    if changed || effects != state.effects_enabled || auto_hide == state.show_scrollbars {
        let state = cx.global_mut::<WindowChrome>();
        state.effects_enabled = effects;
        state.show_scrollbars = !auto_hide;
        cx.refresh_windows();
    }
    cx.set_reduce_motion(!animations);
}
