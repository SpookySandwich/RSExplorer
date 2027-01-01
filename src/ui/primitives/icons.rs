//! Windows 11 controls use system font glyphs. Explorer commands use the
//! current Windows theme's image files. Each icon has a single source.
use std::sync::Arc;

use crate::{fluent::Theme, shell::artwork::Palette};
use gpui::{
    AnyElement, App, Asset, DevicePixels, IntoElement, ParentElement, RenderImage, RenderOnce,
    Rgba, Styled, SvgRenderer, SvgSize, Window, div, img, px, rgb, size,
};

enum Source {
    Symbol(&'static str),
    Image(&'static str),
}

macro_rules! windows_icons {
    (symbols { $($symbol:ident => $code:literal,)* }
     images  { $($image:ident => $file:literal,)* }) => {
        #[derive(Clone, Copy, Debug)]
        pub(crate) enum Icon {
            $($symbol,)*
            $($image,)*
        }

        impl Icon {
            fn source(self) -> Source {
                match self {
                    $(Self::$symbol => Source::Symbol($code),)*
                    $(Self::$image => Source::Image($file),)*
                }
            }

            #[cfg(test)]
            const FILES: &'static [&'static str] = &[$($file,)*];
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
        Cut => "windows.cut.svg",
        Copy => "windows.copy.svg",
        Paste => "windows.paste.svg",
        Rename => "windows.rename.svg",
        Share => "Windows.ModernShare.svg",
        Delete => "windows.ribbondelete.svg",
        Sort => "windows.sortbycolumn.svg",
        ViewGrid => "windows.iconsize.tile.svg",
        ViewExtraLarge => "windows.iconsize.extralarge.svg",
        ViewLarge => "windows.iconsize.large.svg",
        ViewMedium => "windows.iconsize.medium.svg",
        ViewSmall => "windows.iconsize.smallicon.svg",
        ViewList => "windows.iconsize.list.svg",
        ViewDetails => "windows.iconsize.details.svg",
        ViewContent => "windows.iconsize.content.svg",
        MenuDetailsPane => "windows.previewpane.svg",
        MenuPreviewPane => "windows.readingpane.svg",
        MenuPin => "windows.pintohome.svg",
        SetWallpaper => "windows.setdesktopwallpaper.svg",
        RotateLeft => "windows.rotate270.svg",
        RotateRight => "windows.rotate90.svg",
        Favorite => "windows.pintohomefile.svg",
        SendToPhone => "windows.sendtomyphone.svg",
        Undo => "windows.undo.svg",
        Redo => "windows.redo.svg",
        Extract => "windows.compressedfile.extract.svg",
        AiActions => "windows.aiactions.svg",
        RunAsAdministrator => "RunAsAdmin.svg",
        RunWithPowerShell => "windows.powershell.run.svg",
        Install => "windows.install.svg",
        Eject => "windows.eject.svg",
        PasteShortcut => "windows.pasteshortcut.svg",
        MenuUnpin => "windows.unpinfromstartscreen.svg",
        MenuRemove => "windows.close.svg",
        MenuSelectAll => "windows.selectall.svg",
        MenuSelectNone => "windows.selectnone.svg",
        MenuInvert => "windows.invertselection.svg",
        MenuProperties => "windows.properties.svg",
        MenuOptions => "windows.folderoptions.svg",
        MenuExtensions => "windows.showfileextensions.svg",
        MenuHidden => "windows.showhiddenfiles.svg",
        MenuOpenFolder => "windows.openfolder.svg",
        KeepOffline => "MakeAvailableOffline.svg",
        FreeSpace => "MakeAvailableOnline.svg",
        MenuOpenTab => "windows.opennewtab.svg",
        WindowNew => "windows.opennewwindow.svg",
        MenuOpenWith => "windows.openwith.svg",
        MenuCopyPath => "windows.copyaspath.svg",
        MenuGroupBy => "windows.groupbycolumn.svg",
        MenuNew => "windows.newitem.svg",
        MenuMore => "expandtoclassic.svg",
        MenuExpand => "windows.expand.svg",
        MenuCollapse => "windows.collapse.svg",
        MenuNetworkLocation => "windows.addnetworklocation.svg",
        MenuMapDrive => "windows.mapnetworkdrive.svg",
        MenuDisconnectDrive => "windows.disconnectnetworkdrive.svg",
        MenuFormat => "windows.diskformat.svg",
        MenuCleanUp => "windows.cleanup.svg",
        MenuOptimize => "windows.defragment.svg",
        MenuMediaServer => "windows.addmediaserver.svg",
        MenuCompress => "Windows.Zip.Action.svg",
        MenuPinStart => "PinToStartScreen.svg",
        HomeFilter => "windows.ribbonfiltercommand.svg",
        PlaceNetwork => "addressbar.network.svg",
        PlaceHome => "addressbar.home.svg",
        PlaceGallery => "addressbar.gallery.svg",
        PlaceDesktop => "addressbar.desktop.svg",
        NavigationPane => "windows.navpane.svg",
        Compact => "windows.compactmode.svg",
        Checkboxes => "windows.selectioncheckboxes.svg",
        SearchDate => "windows.searchfilterdate.svg",
        SearchKind => "windows.searchfilterkind.svg",
        SearchSize => "windows.searchfiltersize.svg",
        SearchCurrent => "windows.searchoptionshallow.svg",
        SearchSubfolders => "windows.searchoptiondeep.svg",
        SearchContents => "windows.searchoptioncontents.svg",
        SearchSystem => "windows.searchoptionsystem.svg",
        SearchArchives => "windows.searchoptioncompressed.svg",
        SearchIndexed => "windows.changeindexedlocations.svg",
        SearchOptions => "SearchAdvancedOptions.svg",
        CloseSearch => "windows.searchclosetab.svg",
        GalleryFilter => "windows.galleryfiltercommand.svg",
        GalleryManage => "windows.gallerymanagelocationscommand.svg",
        AddPhone => "windows.addphone.svg",
        NoRecent => "Home.EmptyStateNoRecent.svg",
        NoFavorites => "Home.EmptyStateNoFavorites.svg",
        NoShared => "Home.EmptyStateNoShared.svg",
        ActiveFilter => "windows.ribbonselectedfiltercommand.svg",
        RecycleBin => "windows.recyclebin.empty.svg",
        RestoreSelected => "windows.recyclebin.restoreitems.svg",
        RestoreAll => "windows.recyclebin.restoreall.svg",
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
            .font_family("Segoe Fluent Icons")
            .text_size(px(size))
            .line_height(px(size))
            .text_color(color)
            .child(code)
            .into_any_element(),
        Source::Image(file) => ExplorerGlyph { file, size }.into_any_element(),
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
    file: &'static str,
    palette: Palette,
    pixels: i32,
}

impl ExplorerAsset {
    fn new(file: &'static str, points: f32, window: &Window) -> Self {
        let theme = Theme::for_window(window);
        Self {
            file,
            palette: Palette::for_display(theme.dark(), theme.contrast()),
            pixels: (points * window.scale_factor()).round().max(1.) as i32,
        }
    }

    fn rasterize(&self, renderer: &SvgRenderer) -> std::io::Result<Arc<RenderImage>> {
        let data = squared(self.palette.read(self.file)?);
        let svg = renderer.parse_svg(&data).map_err(std::io::Error::other)?;
        let side = DevicePixels(self.pixels);
        renderer
            .render_parsed(&svg, SvgSize::Size(size(side, side)))
            .map_err(std::io::Error::other)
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
        if let Source::Image(file) = symbol.source() {
            let _ = cx.fetch_asset::<ExplorerAsset>(&ExplorerAsset::new(file, 16., window));
        }
    }
}

impl Asset for ExplorerAsset {
    type Source = Self;
    type Output = Result<Arc<RenderImage>, Arc<str>>;

    fn load(source: Self, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            source
                .rasterize(&renderer)
                .map_err(|error| Arc::from(format!("{}: {error}", source.file)))
        }
    }
}

#[derive(IntoElement)]
struct ExplorerGlyph {
    file: &'static str,
    size: f32,
}

impl RenderOnce for ExplorerGlyph {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let source = ExplorerAsset::new(self.file, self.size, window);
        match window.use_asset::<ExplorerAsset>(&source, cx) {
            Some(Ok(image)) => {
                return img(image)
                    .aspect_ratio(1.)
                    .size(px(self.size))
                    .flex_none()
                    .into_any_element();
            }
            Some(Err(error)) => crate::windows_ui::resource_error(window, cx, &error),
            None => {}
        }
        // Reserve the final bounds while the asynchronous request completes.
        div().size(px(self.size)).flex_none().into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_taller_than_wide_keeps_its_shape() {
        let squared = |svg: &str| String::from_utf8(squared(svg.as_bytes().to_vec())).unwrap();
        assert_eq!(
            squared(r#"<svg viewBox="0 0 12 13" fill="none"><path/></svg>"#),
            r#"<svg viewBox="-0.5 0 13 13" fill="none"><path/></svg>"#
        );
        for same in [
            r#"<svg viewBox="0 0 16 16"/>"#,
            "<svg/>",
            r#"<svg viewBox="0 0"/>"#,
        ] {
            assert_eq!(squared(same), same);
        }
    }

    #[test]
    #[ignore = "checks all four variants in the installed Windows 11 File Explorer package"]
    fn installed_command_images_cover_every_palette() {
        let renderer = SvgRenderer::new(Arc::new(()));
        for dark in [true, false] {
            for contrast in [true, false] {
                let palette = Palette::for_display(dark, contrast);
                for &file in Icon::FILES {
                    let source = ExplorerAsset {
                        file,
                        palette,
                        pixels: 24,
                    };
                    let image = source
                        .rasterize(&renderer)
                        .unwrap_or_else(|e| panic!("{palette:?}/{file}: {e}"));
                    let (pixels, rest) = image.as_bytes(0).unwrap().as_chunks::<4>();
                    assert!(rest.is_empty());
                    assert!(
                        pixels.iter().any(|pixel| pixel[3] != 0),
                        "{palette:?}/{file} rendered an empty image"
                    );
                }
            }
        }
    }
}
