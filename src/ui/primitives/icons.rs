//! Windows 11 controls use system font glyphs. Explorer commands use the
//! current Windows theme's image files. Not every version of Windows has all of those, so each
//! has a stand-in from Microsoft's Fluent UI System Icons, in `assets/icons`.
use std::sync::Arc;

use crate::{
    fluent::Theme,
    shell::artwork::{Palette, Tint},
};
use gpui::{
    AnyElement, App, Asset, DevicePixels, IntoElement, ParentElement, RenderImage, RenderOnce,
    Rgba, Styled, SvgRenderer, SvgSize, Window, div, img, px, rgb, size,
};

enum Source {
    Symbol(&'static str),
    Image(Artwork),
}

struct Artwork {
    file: &'static str,
    stand_in: &'static str,
    tint: Tint,
}

macro_rules! windows_icons {
    (symbols { $($symbol:ident => $code:literal,)* }
     images  { $($image:ident => $file:literal, $stand_in:literal, $tint:ident;)* }) => {
        #[derive(Clone, Copy, Debug, Hash)]
        pub(crate) enum Icon {
            $($symbol,)*
            $($image,)*
        }

        impl Icon {
            fn source(self) -> Source {
                match self {
                    $(Self::$symbol => Source::Symbol($code),)*
                    $(Self::$image => Source::Image(Artwork {
                        file: $file,
                        stand_in: include_str!(concat!("../../../assets/icons/", $stand_in, ".svg")),
                        tint: Tint::$tint,
                    }),)*
                }
            }

        }
    };
}

windows_icons! {
    symbols {
        Add => "\u{E710}",
        Info => "\u{F167}",
        TabDismiss => "\u{E8BB}",
        Minimize => "\u{E921}",
        Maximize => "\u{E922}",
        WindowRestore => "\u{E923}",
        Back => "\u{E72B}",
        Forward => "\u{E72A}",
        Up => "\u{E74A}",
        SectionOpen => "\u{E70D}",
        SectionUp => "\u{E70E}",
        SectionClosed => "\u{E76C}",
        ChevronDownMedium => "\u{E972}",
        ChevronRightMedium => "\u{E974}",
        MenuBullet => "\u{E915}",
        PinOutline => "\u{E718}",
        AddressMore => "\u{E712}",
        Refresh => "\u{E72C}",
        Globe => "\u{E774}",
        SearchClear => "\u{E711}",
        SearchSubmit => "\u{E721}",
        ExternalLink => "\u{E8A7}",
        Settings => "\u{E713}",
        Check => "\u{E73E}",
        DuplicateTab => "\u{F5ED}",
        Document => "\u{E8A5}",
        FileExplorer => "\u{EC50}",
        Sliders => "\u{E9E9}",
        PinFilled => "\u{E841}",
    }
    images {
        Cut => "windows.cut.svg", "cut_16_regular", Ink;
        Copy => "windows.copy.svg", "copy_16_regular", Ink;
        Paste => "windows.paste.svg", "clipboard_paste_16_regular", Ink;
        Rename => "windows.rename.svg", "rename_16_regular", Ink;
        Share => "Windows.ModernShare.svg", "share_16_regular", Ink;
        Delete => "windows.ribbondelete.svg", "delete_16_regular", Ink;
        Sort => "windows.sortbycolumn.svg", "arrow_sort_16_regular", Ink;
        ViewGrid => "windows.iconsize.tile.svg", "apps_list_detail_20_regular", Ink;
        ViewExtraLarge => "windows.iconsize.extralarge.svg", "square_16_regular", Ink;
        ViewLarge => "windows.iconsize.large.svg", "maximize_16_regular", Ink;
        ViewMedium => "windows.iconsize.medium.svg", "square_small_16_regular", Ink;
        ViewSmall => "windows.iconsize.smallicon.svg", "grid_16_regular", Ink;
        ViewList => "windows.iconsize.list.svg", "text_column_two_20_regular", Ink;
        ViewDetails => "windows.iconsize.details.svg", "text_align_justify_20_regular", Ink;
        ViewContent => "windows.iconsize.content.svg", "apps_list_20_regular", Ink;
        MenuDetailsPane => "windows.previewpane.svg", "panel_right_16_regular", Ink;
        MenuPreviewPane => "windows.readingpane.svg", "panel_right_contract_16_regular", Ink;
        MenuPin => "windows.pintohome.svg", "pin_16_regular", Blue;
        SetWallpaper => "windows.setdesktopwallpaper.svg", "wallpaper_20_regular", Ink;
        RotateLeft => "windows.rotate270.svg", "arrow_rotate_counterclockwise_16_regular", Ink;
        RotateRight => "windows.rotate90.svg", "arrow_rotate_clockwise_16_regular", Ink;
        Favorite => "windows.quickaccess.svg", "star_16_regular", Blue;
        SendToPhone => "windows.sendtomyphone.svg", "phone_16_regular", Ink;
        Undo => "windows.undo.svg", "arrow_undo_16_regular", Blue;
        Redo => "windows.redo.svg", "arrow_redo_16_regular", Blue;
        Extract => "windows.compressedfile.extract.svg", "folder_arrow_up_16_regular", Ink;
        AiActions => "windows.aiactions.svg", "sparkle_16_regular", Blue;
        RunAsAdministrator => "RunAsAdmin.svg", "shield_16_regular", Ink;
        RunWithPowerShell => "windows.powershell.run.svg", "window_console_20_regular", Ink;
        Install => "windows.install.svg", "arrow_download_16_regular", Blue;
        Eject => "windows.eject.svg", "arrow_eject_20_regular", Blue;
        PasteShortcut => "windows.pasteshortcut.svg", "clipboard_link_16_regular", Ink;
        MenuUnpin => "windows.unpinfromstartscreen.svg", "pin_off_16_regular", Ink;
        MenuRemove => "windows.close.svg", "dismiss_16_regular", Blue;
        MenuSelectAll => "windows.selectall.svg", "select_all_on_16_regular", Ink;
        MenuSelectNone => "windows.selectnone.svg", "grid_16_regular", Ink;
        MenuInvert => "windows.invertselection.svg", "checkbox_indeterminate_16_regular", Ink;
        MenuProperties => "windows.properties.svg", "wrench_16_regular", Ink;
        MenuOptions => "windows.folderoptions.svg", "settings_16_regular", Ink;
        MenuExtensions => "windows.showfileextensions.svg", "document_16_regular", Ink;
        MenuHidden => "windows.showhiddenfiles.svg", "eye_16_regular", Ink;
        MenuOpenFolder => "windows.openfolder.svg", "folder_open_16_regular", Ink;
        KeepOffline => "MakeAvailableOffline.svg", "cloud_arrow_down_16_regular", Ink;
        FreeSpace => "MakeAvailableOnline.svg", "cloud_16_regular", Ink;
        MenuOpenTab => "windows.opennewtab.svg", "tab_add_20_regular", Ink;
        WindowNew => "windows.opennewwindow.svg", "open_16_regular", Ink;
        MenuOpenWith => "windows.openwith.svg", "apps_list_20_regular", Ink;
        MenuCopyPath => "windows.copyaspath.svg", "copy_arrow_right_16_regular", Ink;
        MenuGroupBy => "windows.groupbycolumn.svg", "group_list_20_regular", Ink;
        MenuNew => "windows.newitem.svg", "add_circle_16_regular", Ink;
        MenuMore => "expandtoclassic.svg", "arrow_expand_16_regular", Ink;
        MenuExpand => "windows.expand.svg", "add_square_16_regular", Ink;
        MenuCollapse => "windows.collapse.svg", "subtract_square_16_regular", Ink;
        MenuNetworkLocation => "windows.addnetworklocation.svg", "globe_add_20_regular", Ink;
        MenuMapDrive => "windows.mapnetworkdrive.svg", "plug_connected_16_regular", Ink;
        MenuDisconnectDrive => "windows.disconnectnetworkdrive.svg", "plug_disconnected_16_regular", Ink;
        MenuFormat => "windows.diskformat.svg", "hard_drive_16_regular", Ink;
        MenuCleanUp => "windows.cleanup.svg", "broom_16_regular", Ink;
        MenuOptimize => "windows.defragment.svg", "arrow_sync_16_regular", Ink;
        MenuMediaServer => "windows.addmediaserver.svg", "server_16_regular", Ink;
        MenuCompress => "Windows.Zip.Action.svg", "folder_zip_16_regular", Ink;
        MenuPinStart => "PinToStartScreen.svg", "pin_16_regular", Blue;
        HomeFilter => "windows.ribbonfiltercommand.svg", "filter_16_regular", Ink;
        PlaceNetwork => "addressbar.network.svg", "globe_16_regular", Ink;
        PlaceHome => "addressbar.home.svg", "home_16_regular", Ink;
        PlaceGallery => "addressbar.gallery.svg", "image_multiple_16_regular", Ink;
        PlaceDesktop => "addressbar.desktop.svg", "desktop_16_regular", Ink;
        NavigationPane => "windows.navpane.svg", "panel_left_16_regular", Ink;
        Compact => "windows.compactmode.svg", "arrow_minimize_vertical_20_regular", Ink;
        Checkboxes => "windows.selectioncheckboxes.svg", "checkbox_checked_16_regular", Ink;
        SearchDate => "windows.searchfilterdate.svg", "calendar_edit_16_regular", Ink;
        SearchKind => "windows.searchfilterkind.svg", "document_multiple_16_regular", Ink;
        SearchSize => "windows.searchfiltersize.svg", "ruler_16_regular", Ink;
        SearchCurrent => "windows.searchoptionshallow.svg", "folder_16_regular", Ink;
        SearchSubfolders => "windows.searchoptiondeep.svg", "organization_16_regular", Ink;
        SearchContents => "windows.searchoptioncontents.svg", "document_search_16_regular", Ink;
        SearchSystem => "windows.searchoptionsystem.svg", "settings_16_regular", Ink;
        SearchArchives => "windows.searchoptioncompressed.svg", "folder_zip_16_regular", Ink;
        SearchIndexed => "windows.changeindexedlocations.svg", "search_settings_20_regular", Ink;
        SearchOptions => "SearchAdvancedOptions.svg", "options_16_regular", Ink;
        CloseSearch => "windows.searchclosetab.svg", "dismiss_16_regular", Blue;
        GalleryFilter => "windows.galleryfiltercommand.svg", "filter_16_regular", Ink;
        GalleryManage => "windows.gallerymanagelocationscommand.svg", "folder_list_16_regular", Ink;
        AddPhone => "windows.addphone.svg", "phone_add_20_regular", Ink;
        NoRecent => "Home.EmptyStateNoRecent.svg", "clock_48_regular", Ink;
        NoFavorites => "Home.EmptyStateNoFavorites.svg", "star_48_regular", Ink;
        NoShared => "Home.EmptyStateNoShared.svg", "people_48_regular", Ink;
        ActiveFilter => "windows.ribbonselectedfiltercommand.svg", "filter_16_filled", Blue;
        RecycleBin => "windows.recyclebin.empty.svg", "delete_16_regular", Ink;
        RestoreSelected => "windows.recyclebin.restoreitems.svg", "arrow_hook_up_left_16_regular", Blue;
        RestoreAll => "windows.recyclebin.restoreall.svg", "arrow_reset_20_regular", Blue;
    }
}

pub(crate) fn command_icon(symbol: Icon, size: f32, enabled: bool, theme: Theme) -> AnyElement {
    let ink = if enabled {
        theme.text
    } else {
        theme.command_off
    };
    let element = icon(symbol, size, rgb(ink));
    if !enabled && matches!(symbol.source(), Source::Image(_)) {
        div()
            .flex_none()
            .size(px(size))
            .opacity(theme.command_opacity())
            .child(element)
            .into_any_element()
    } else {
        element
    }
}

pub(crate) fn icon(symbol: Icon, size: f32, color: Rgba) -> AnyElement {
    match symbol.source() {
        Source::Symbol(code) => div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(size))
            .font_family(crate::shell::artwork::symbol_font())
            .text_size(px(size))
            .line_height(px(size))
            .text_color(color)
            .child(code)
            .into_any_element(),
        Source::Image(_) => ExplorerGlyph { symbol, size }.into_any_element(),
    }
}

/// Paired filled and outline glyphs make the small two-tone pin on a card.
pub(crate) fn pin_badge(theme: Theme, selected: bool) -> impl IntoElement {
    let (body, edge) = theme.pin_colors(selected);
    let size = 10.;
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(icon(Icon::PinFilled, size, rgb(body)))
        .child(
            div()
                .absolute()
                .inset_0()
                .child(icon(Icon::PinOutline, size, rgb(edge))),
        )
}

#[derive(Clone, Hash)]
struct ExplorerAsset {
    symbol: Icon,
    palette: Palette,
    pixels: i32,
}

impl ExplorerAsset {
    fn new(symbol: Icon, points: f32, window: &Window) -> Self {
        let theme = Theme::for_window(window);
        Self {
            symbol,
            palette: Palette::for_display(theme.dark(), theme.contrast()),
            pixels: (points * window.scale_factor()).round().max(1.) as i32,
        }
    }

    fn rasterize(&self, renderer: &SvgRenderer) -> Option<Arc<RenderImage>> {
        let Source::Image(art) = self.symbol.source() else {
            return None;
        };
        let side = DevicePixels(self.pixels);
        let draw = |svg: Vec<u8>| {
            let svg = renderer.parse_svg(&svg).map_err(std::io::Error::other)?;
            renderer
                .render_parsed(&svg, SvgSize::Size(size(side, side)))
                .map_err(std::io::Error::other)
        };
        let windows = self.palette.read(art.file).map(squared).and_then(draw);
        windows
            .or_else(|error| {
                crate::log::line(format_args!("no {} from Windows: {error}", art.file));
                draw(self.palette.paint(art.stand_in, art.tint).into_bytes())
            })
            .ok()
    }
}

/// Explorer draws a picture as large as fits a square without bending it. A picture that is not
/// square itself gets the difference as empty room on both sides of its shorter axis.
fn squared(svg: Vec<u8>) -> Vec<u8> {
    const NAME: &str = "viewBox=\"";
    let Ok(text) = std::str::from_utf8(&svg) else {
        return svg;
    };
    let Some(from) = text.find(NAME).map(|at| at + NAME.len()) else {
        return svg;
    };
    let Some(length) = text[from..].find('"') else {
        return svg;
    };
    let sides: Vec<f32> = text[from..from + length]
        .split([' ', ','])
        .filter_map(|side| side.parse().ok())
        .collect();
    let &[x, y, width, height] = sides.as_slice() else {
        return svg;
    };
    if width == height {
        return svg;
    }
    let side = width.max(height);
    let (x, y) = (x - (side - width) / 2., y - (side - height) / 2.);
    format!(
        "{}{x} {y} {side} {side}{}",
        &text[..from],
        &text[from + length..]
    )
    .into_bytes()
}

/// Start common commands in parallel with the first folder read. Menus
/// share this cache and request their remaining images on demand.
pub(crate) fn prepare_toolbar(window: &Window, cx: &mut App) {
    for symbol in [
        Icon::Cut,
        Icon::Copy,
        Icon::Paste,
        Icon::Rename,
        Icon::Share,
        Icon::Delete,
        Icon::Sort,
        Icon::ViewDetails,
    ] {
        let _ = cx.fetch_asset::<ExplorerAsset>(&ExplorerAsset::new(symbol, 16., window));
    }
}

impl Asset for ExplorerAsset {
    type Source = Self;
    type Output = Option<Arc<RenderImage>>;

    fn load(source: Self, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move { source.rasterize(&renderer) }
    }
}

#[derive(IntoElement)]
struct ExplorerGlyph {
    symbol: Icon,
    size: f32,
}

impl RenderOnce for ExplorerGlyph {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let source = ExplorerAsset::new(self.symbol, self.size, window);
        if let Some(Some(image)) = window.use_asset::<ExplorerAsset>(&source, cx) {
            return img(image)
                .aspect_ratio(1.)
                .size(px(self.size))
                .flex_none()
                .into_any_element();
        }
        // Reserve the final bounds while the asynchronous request completes.
        div().size(px(self.size)).flex_none().into_any_element()
    }
}
