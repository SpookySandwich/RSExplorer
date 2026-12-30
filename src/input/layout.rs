//! Layout for both one-line fields and soft-wrapped name edits. Every hit
//! test, selection, caret and platform text range uses these same rows.
//! Offsets are bytes in the original UTF-8 value, never in a joined copy.
use super::*;
use crate::list_text;

struct Line {
    start: usize,
    ink: ShapedLine,
    edit: Option<list_text::EditLine>,
    bounds: Bounds<Pixels>,
    scroll: Pixels,
}

impl Line {
    fn advance(&self, index: usize) -> Pixels {
        match &self.edit {
            Some(line) => line.x_for_index(index),
            None => self.ink.x_for_index(index),
        }
    }

    fn end(&self) -> usize {
        self.start + self.ink.text.len()
    }

    fn visible_x(&self, index: usize) -> Pixels {
        let local = index.clamp(self.start, self.end()) - self.start;
        let last = (self.bounds.size.width - px(1.)).max(px(0.));
        self.bounds.left() + (self.advance(local) - self.scroll).clamp(px(0.), last)
    }

    fn slice(&self, range: &Range<usize>) -> Bounds<Pixels> {
        let a = self.visible_x(range.start);
        let b = self.visible_x(range.end);
        Bounds::from_corners(
            point(a.min(b), self.bounds.top()),
            point(a.max(b), self.bounds.bottom()),
        )
    }

    fn index_at(&self, x: Pixels) -> usize {
        let position = x - self.bounds.left() + self.scroll;
        self.start
            + match &self.edit {
                Some(line) => line.closest_index_for_x(position),
                None => self.ink.closest_index_for_x(position),
            }
    }
}

pub(super) struct TextLayout {
    pub text: SharedString,
    pub bounds: Bounds<Pixels>,
    pub caret: usize,
    inline: bool,
    first: usize,
    lines: Vec<Line>,
}

impl TextLayout {
    fn row(&self, caret: usize) -> usize {
        self.lines
            .partition_point(|line| line.start <= caret)
            .saturating_sub(1)
    }

    fn pointer_row(&self, y: Pixels) -> &Line {
        let index = self.lines.partition_point(|line| line.bounds.bottom() <= y);
        &self.lines[index.min(self.lines.len() - 1)]
    }

    pub fn caret_bounds(&self) -> Bounds<Pixels> {
        let line = &self.lines[self.row(self.caret)];
        let inset = if self.inline { px(0.) } else { px(0.5) };
        Bounds::new(
            point(line.visible_x(self.caret), line.bounds.top() + inset),
            size(px(1.), line.bounds.size.height - 2. * inset),
        )
    }

    pub fn ranges(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
        if range.is_empty() {
            return vec![self.lines[self.row(range.start)].slice(&range)];
        }
        self.lines
            .iter()
            .filter(|line| line.start < range.end && line.end() > range.start)
            .map(|line| line.slice(&range))
            .collect()
    }

    pub fn index_at(&self, point: Point<Pixels>) -> usize {
        self.pointer_row(point.y).index_at(point.x)
    }

    pub fn word_at(&self, point: Point<Pixels>) -> Option<usize> {
        let line = self.pointer_row(point.y);
        let x = point.x - line.bounds.left() + line.scroll;
        line.ink.index_for_x(x).map(|i| line.start + i)
    }

    pub fn edge(&self, caret: usize, end: bool) -> usize {
        let line = &self.lines[self.row(caret)];
        if end { line.end() } else { line.start }
    }

    pub fn vertical(&self, caret: usize, up: bool) -> usize {
        let row = self.row(caret);
        let line = &self.lines[row];
        let other = if up {
            row.checked_sub(1)
        } else {
            Some(row + 1)
        };
        other
            .and_then(|i| self.lines.get(i))
            .map_or(caret, |next| next.index_at(line.visible_x(caret)))
    }

    pub fn paint(&self, selection: Option<Range<usize>>, window: &mut Window, cx: &mut App) {
        for line in &self.lines {
            if !line.bounds.intersects(&self.bounds) {
                continue;
            }
            // Above 96 DPI Windows puts the words of a text box half a point higher.
            let lift = if self.inline || window.scale_factor() <= 1. {
                px(0.)
            } else {
                px(0.5)
            };
            let origin = point(line.bounds.left() - line.scroll, line.bounds.top() - lift);
            if let Some(edit) = &line.edit {
                let selected = selection
                    .as_ref()
                    .filter(|r| r.start < line.end() && line.start < r.end)
                    .map(|r| line.slice(r));
                if edit.paint(origin, line.bounds, selected, window, cx) {
                    continue;
                }
            }
            let _ = line.ink.paint(
                origin,
                line.bounds.size.height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
}

impl TextInput {
    fn shape_range(&self, range: Range<usize>, window: &Window) -> ShapedLine {
        let theme = Theme::for_window(window);
        let len = range.len();
        let run = TextRun {
            len,
            font: if self.inline.is_some() {
                gpui::font("Segoe UI")
            } else {
                crate::text_mode::editor_font()
            },
            color: rgb(theme.text).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut marked = run.clone();
        let span = if let Some(composition) = &self.composition {
            marked.underline = Some(UnderlineStyle {
                color: Some(rgb(theme.accent).into()),
                thickness: px(1.),
                wavy: false,
            });
            composition.range.clone()
        } else if self.focus.is_focused(window)
            && window.is_window_active()
            && !self.selection().is_empty()
        {
            marked.color = rgb(self.selection_colors(theme).1).into();
            self.selection()
        } else {
            0..0
        };
        let start = span.start.max(range.start);
        let end = span.end.min(range.end);
        let value = if len == self.text.content.len() {
            self.text.content.clone()
        } else {
            SharedString::from(&self.text.content[range.clone()])
        };
        let size = px(if self.inline.is_some() {
            inline_editor::FONT
        } else {
            14.
        });
        if start >= end {
            return window.text_system().shape_line(value, size, &[run], None);
        }
        marked.len = end - start;
        let runs = [
            TextRun {
                len: start - range.start,
                ..run.clone()
            },
            marked,
            TextRun {
                len: range.end - end,
                ..run
            },
        ];
        let runs = &runs[usize::from(start == range.start)..3 - usize::from(end == range.end)];
        window.text_system().shape_line(value, size, runs, None)
    }

    pub(super) fn layout(&self, bounds: Bounds<Pixels>, window: &Window) -> TextLayout {
        let text = &self.text.content;
        let scale = window.scale_factor();
        let wraps = self.inline.is_some_and(|style| style.wraps(text));
        let ranges = if wraps {
            inline_editor::wrapped_lines(text, f32::from(bounds.size.width), scale)
        } else {
            inline_editor::one_line(text)
        };
        let line_height = px(if self.inline.is_some() {
            list_text::line_height(scale)
        } else {
            20.
        });
        let caret = self.text.selection.caret;
        let previous = self.last_layout.as_ref();
        let active = ranges
            .partition_point(|r| r.start <= caret)
            .saturating_sub(1);
        let visible = ((bounds.size.height / line_height).floor() as usize)
            .max(1)
            .min(ranges.len());
        let first = previous
            .map_or(0, |p| p.first)
            .clamp((active + 1).saturating_sub(visible), active)
            .min(ranges.len() - visible);
        // The fields of the address bar set their text half a point above the middle.
        let lift = px(if self.inline.is_some() { 0. } else { 0.5 });
        let top = bounds.top() + (bounds.size.height - line_height * visible as f32) / 2.
            - line_height * first as f32
            - lift;
        let width = (bounds.size.width - px(1.)).max(px(0.));
        let mut lines = Vec::with_capacity(ranges.len());
        for (row, range) in ranges.into_iter().enumerate() {
            let start = range.start;
            let ink = self.shape_range(range, window);
            let edit = if self.inline.is_some() && self.composition.is_none() {
                list_text::EditLine::new(&ink.text, scale)
            } else {
                None
            };
            let origin = point(bounds.left(), top + line_height * row as f32);
            let mut line = Line {
                start,
                ink,
                edit,
                scroll: px(0.),
                bounds: Bounds::new(origin, size(bounds.size.width, line_height)),
            };
            let advance = line.advance(line.ink.text.trim_end_matches(' ').len());
            if wraps && advance < width {
                // Center in the text rectangle before reserving a caret
                // position. The edit control leaves a leading side bearing.
                line.scroll = (advance - bounds.size.width) / 2. - px(1.);
            } else if row == active && self.focus.is_focused(window) {
                let full_width = line.advance(line.ink.text.len());
                // On opening a short selection inside an overflowing field,
                // keep its extension visible beyond the caret whenever it fits.
                let x = if self.inline.is_some()
                    && !wraps
                    && previous.is_none()
                    && self.selection().start == 0
                    && caret > 0
                {
                    full_width.min(line.advance(caret - start) + width / 3.)
                } else {
                    line.advance(caret - start)
                };
                let old = previous
                    .and_then(|layout| layout.lines.get(row))
                    .map_or(px(0.), |line| line.scroll);
                line.scroll = old
                    .clamp((x - width).max(px(0.)), x.max(px(0.)))
                    .min((full_width - width).max(px(0.)));
            }
            lines.push(line);
        }
        TextLayout {
            text: text.clone(),
            bounds,
            caret,
            inline: self.inline.is_some(),
            first,
            lines,
        }
    }

    pub(super) fn platform_ranges(
        &self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &Window,
    ) -> Vec<Bounds<Pixels>> {
        let range = range_from_utf16(&self.text.content, range);
        if let Some(layout) = self.current_layout()
            && layout.caret == self.text.selection.caret
        {
            layout.ranges(range)
        } else {
            self.layout(bounds, window).ranges(range)
        }
    }

    pub(super) fn current_layout(&self) -> Option<&TextLayout> {
        self.last_layout
            .as_ref()
            .filter(|layout| layout.text == self.text.content)
    }
}
