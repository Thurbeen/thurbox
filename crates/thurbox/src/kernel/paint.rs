use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::{Alignment, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Borders as RatBorders, Clear, Paragraph, Wrap};
use ratatui::Frame;

use super::node::{
    divide, to_line, Align, Axis, BorderKind, Borders, Frame as NodeFrame, Identity, Node, Overlay,
    Run, SurfaceSource,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub rect: Rect,
    pub identity: Identity,
}

pub trait SurfaceProvider {
    fn render_session(&self, frame: &mut Frame, area: Rect, session: &str, scroll: u16) -> bool;

    fn render_program(&self, frame: &mut Frame, area: Rect, surface: &str) -> ProgramPaint;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgramPaint {
    Painted,
    NotStarted,
    Exited(String),
}

pub struct PlaceholderSurfaces;

impl SurfaceProvider for PlaceholderSurfaces {
    fn render_session(
        &self,
        _frame: &mut Frame,
        _area: Rect,
        _session: &str,
        _scroll: u16,
    ) -> bool {
        false
    }

    fn render_program(&self, _frame: &mut Frame, _area: Rect, _surface: &str) -> ProgramPaint {
        ProgramPaint::NotStarted
    }
}

fn render_notice(frame: &mut Frame, area: Rect, title: &str, detail: &str) {
    frame.render_widget(Clear, area);
    let mut lines = Vec::new();
    let blank = usize::from(area.height).saturating_sub(2) / 2;
    for _ in 0..blank {
        lines.push(Line::default());
    }
    lines.push(
        Line::from(title.to_string())
            .style(Style::default().add_modifier(Modifier::BOLD))
            .centered(),
    );
    lines.push(
        Line::from(detail.to_string())
            .style(Style::default().add_modifier(Modifier::DIM))
            .centered(),
    );
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_detached(frame: &mut Frame, area: Rect, session: &str) {
    frame.render_widget(Clear, area);
    let mut lines = Vec::new();
    let blank = usize::from(area.height).saturating_sub(3) / 2;
    for _ in 0..blank {
        lines.push(Line::default());
    }
    lines.push(
        Line::from("terminal surface")
            .style(Style::default().add_modifier(Modifier::BOLD))
            .centered(),
    );
    lines.push(
        Line::from(short_id(session))
            .style(Style::default().add_modifier(Modifier::DIM))
            .centered(),
    );
    lines.push(
        Line::from("not attached")
            .style(Style::default().add_modifier(Modifier::DIM))
            .centered(),
    );
    frame.render_widget(Paragraph::new(lines), area);
}

fn short_id(id: &str) -> String {
    id.split('-').next().unwrap_or(id).to_string()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Backdrop {
    pub dim: Option<Color>,
    pub shadow: bool,
}

const SHADOW_SHARE_KEPT: u16 = 55;

pub fn darker(colour: Color) -> Color {
    let scale = |channel: u8| (u16::from(channel) * SHADOW_SHARE_KEPT / 100) as u8;
    match colour {
        Color::Rgb(r, g, b) => Color::Rgb(scale(r), scale(g), scale(b)),
        _ => Color::Black,
    }
}

pub fn backdrop(buffer: &mut Buffer, float: Rect, wanted: Backdrop) {
    let Some(dim) = wanted.dim.filter(|colour| *colour != Color::Reset) else {
        return;
    };
    let area = buffer.area;
    buffer.set_style(area, Style::default().bg(dim));
    if !wanted.shadow {
        return;
    }
    let shade = Style::default().bg(darker(dim));
    let right =
        Rect::new(float.right(), float.y.saturating_add(1), 1, float.height).intersection(area);
    let below =
        Rect::new(float.x.saturating_add(1), float.bottom(), float.width, 1).intersection(area);
    buffer.set_style(right, shade);
    buffer.set_style(below, shade);
}

pub fn render(frame: &mut Frame, area: Rect, node: &Node, surfaces: &dyn SurfaceProvider) {
    render_recording(frame, area, node, surfaces, &mut Vec::new());
}

pub fn render_recording(
    frame: &mut Frame,
    area: Rect,
    node: &Node,
    surfaces: &dyn SurfaceProvider,
    hits: &mut Vec<Hit>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if !node.identity().is_empty() {
        hits.push(Hit {
            rect: area,
            identity: node.identity().clone(),
        });
    }
    let inner = match node.frame() {
        Some(spec) => paint_frame(frame, area, spec, hits),
        None => area,
    };
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    match node {
        Node::Text {
            lines,
            align,
            wrap,
            scroll,
            style,
            ..
        } => {
            let text: Vec<Line> = lines
                .iter()
                .map(|runs| terminal_foreground_takes_the_node_colour(to_line(runs), style))
                .collect();
            // ratatui fills the rect with the paragraph style and each run patches over it.
            let paragraph = Paragraph::new(text).style(*style).scroll((*scroll, 0));
            let paragraph = match align {
                Align::Left => paragraph.left_aligned(),
                Align::Center => paragraph.centered(),
                Align::Right => paragraph.right_aligned(),
            };
            if *wrap {
                frame.render_widget(paragraph.wrap(Wrap { trim: false }), inner);
            } else {
                frame.render_widget(paragraph, inner);
                record_run_hits(lines, inner, *align, *scroll, hits);
            }
        }
        Node::Box {
            axis,
            gap,
            children,
            ..
        } => paint_children(frame, inner, *axis, *gap, children, surfaces, hits),
        Node::Input {
            value,
            cursor,
            placeholder,
            focused,
            style,
            ..
        } => paint_input(frame, inner, value, placeholder, *cursor, *focused, *style),
        Node::Surface {
            source,
            scroll,
            mark,
            ..
        } => {
            paint_surface(frame, inner, source, *scroll, surfaces);
            if let Some(row) = mark.filter(|row| *row < inner.height) {
                let line = Rect {
                    y: inner.y + row,
                    height: 1,
                    ..inner
                };
                frame
                    .buffer_mut()
                    .set_style(line, Style::default().add_modifier(Modifier::REVERSED));
            }
        }
    }
}

fn paint_frame(frame: &mut Frame, area: Rect, spec: &NodeFrame, hits: &mut Vec<Hit>) -> Rect {
    let block = build_block(spec);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if let (Some(overlay), Borders::All) = (spec.overlay.as_deref(), spec.borders) {
        paint_overlay(frame.buffer_mut(), area, overlay, hits);
    }
    pad(inner, spec.padding)
}

fn paint_children(
    frame: &mut Frame,
    inner: Rect,
    axis: Axis,
    gap: u16,
    children: &[Node],
    surfaces: &dyn SurfaceProvider,
    hits: &mut Vec<Hit>,
) {
    if children.is_empty() {
        return;
    }
    let sizes: Vec<_> = children.iter().map(Node::size).collect();
    let (mut cursor, total) = match axis {
        Axis::Vertical => (inner.y, inner.height),
        Axis::Horizontal => (inner.x, inner.width),
    };
    let lengths = divide(total, &sizes, gap);
    for (child, length) in children.iter().zip(lengths) {
        let rect = child_rect(inner, axis, cursor, length);
        render_recording(frame, rect, child, surfaces, hits);
        cursor = cursor.saturating_add(length).saturating_add(gap);
    }
}

fn child_rect(inner: Rect, axis: Axis, cursor: u16, length: u16) -> Rect {
    match axis {
        Axis::Vertical => Rect {
            x: inner.x,
            y: cursor,
            width: inner.width,
            height: length,
        },
        Axis::Horizontal => Rect {
            x: cursor,
            y: inner.y,
            width: length,
            height: inner.height,
        },
    }
}

fn paint_input(
    frame: &mut Frame,
    inner: Rect,
    value: &str,
    placeholder: &str,
    cursor: usize,
    focused: bool,
    style: Style,
) {
    let (text, line_style) = if value.is_empty() {
        (placeholder, style.add_modifier(Modifier::DIM))
    } else {
        (value, style)
    };
    frame.render_widget(
        Paragraph::new(Line::from(text.to_string()).style(line_style)),
        inner,
    );
    if !focused {
        return;
    }
    let offset = cursor.min(value.chars().count());
    let column = inner
        .x
        .saturating_add(offset.min(usize::from(inner.width)) as u16);
    if column < inner.x.saturating_add(inner.width) {
        frame.set_cursor_position((column, inner.y));
    }
}

fn paint_surface(
    frame: &mut Frame,
    inner: Rect,
    source: &SurfaceSource,
    scroll: u16,
    surfaces: &dyn SurfaceProvider,
) {
    // ratatui's `swap_buffers` resets the buffer before every draw, so no blanket `Clear` is needed.
    match source {
        SurfaceSource::Cells(cells) => {
            frame.render_widget(Clear, inner);
            let lines: Vec<Line> = cells.iter().map(|runs| to_line(runs)).collect();
            frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);
        }
        SurfaceSource::Session(id) => {
            if !surfaces.render_session(frame, inner, id, scroll) {
                render_detached(frame, inner, id);
            }
        }
        SurfaceSource::Program(id) => match surfaces.render_program(frame, inner, id) {
            ProgramPaint::Painted => {}
            ProgramPaint::NotStarted => {
                render_notice(frame, inner, "program surface", "nothing started here yet")
            }
            ProgramPaint::Exited(program) => render_notice(frame, inner, &program, "exited"),
        },
    }
}

pub fn render_error(frame: &mut Frame, area: Rect, title: &str, message: &str) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let block = Block::default()
        .borders(RatBorders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(ratatui::style::Color::Red))
        .title(format!(" {title} "));
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    frame.render_widget(
        Paragraph::new(message.trim().to_string())
            .style(Style::default().fg(ratatui::style::Color::Red))
            .wrap(Wrap { trim: false }),
        inner,
    );
}

const VARIATION_SELECTOR_16: char = '\u{FE0F}';

const VARIATION_SELECTOR_16_LEN: usize = VARIATION_SELECTOR_16.len_utf8();

// Terminals disagree with `unicode-width` on U+FE0F sequences: Windows Terminal and Ghostty draw many in one column.
pub fn normalize_ambiguous_width(buf: &mut Buffer) {
    // ratatui's buffer storage is its area exactly, row-major.
    for cell in buf.content.iter_mut() {
        let symbol = cell.symbol();
        if symbol.len() < VARIATION_SELECTOR_16_LEN || !symbol.contains(VARIATION_SELECTOR_16) {
            continue;
        }
        let stripped: String = cell
            .symbol()
            .chars()
            .filter(|c| *c != VARIATION_SELECTOR_16)
            .collect();
        cell.set_symbol(if stripped.is_empty() { " " } else { &stripped });
    }
}

pub fn force_full_repaint(buf: &mut Buffer) {
    let area = buf.area;
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            if let Some(cell) = buf.cell_mut(Position::new(x, y)) {
                cell.set_diff_option(CellDiffOption::AlwaysUpdate);
            }
        }
    }
}

fn build_block(spec: &NodeFrame) -> Block<'_> {
    let mut block = Block::default().style(spec.style);
    block = match spec.borders {
        Borders::All => block
            .borders(RatBorders::ALL)
            .border_type(match spec.border_type {
                BorderKind::Rounded => BorderType::Rounded,
                BorderKind::Square => BorderType::Plain,
                BorderKind::Thick => BorderType::Thick,
            })
            .border_style(spec.border_style),
        Borders::None => block.borders(RatBorders::NONE),
    };
    if let Some(title) = &spec.title {
        let spans: Vec<_> = title
            .iter()
            .map(|run| {
                let style = if run.style.fg.is_some() {
                    run.style
                } else {
                    spec.border_style.patch(run.style)
                };
                ratatui::text::Span::styled(run.text.as_str(), style)
            })
            .collect();
        block = block
            .title(Line::from(spans))
            .title_alignment(match spec.title_align {
                Align::Left => Alignment::Left,
                Align::Center => Alignment::Center,
                Align::Right => Alignment::Right,
            });
    }
    block
}

fn paint_overlay(buf: &mut Buffer, area: Rect, overlay: &Overlay, hits: &mut Vec<Hit>) {
    if area.width < 2 || area.height < 1 {
        return;
    }
    let left = i32::from(area.x) + 1;
    let right = i32::from(area.right()) - 1;
    let top = area.y;
    paint_row(buf, top, left, right, &overlay.top_left, Align::Left, hits);
    paint_row(
        buf,
        top,
        left,
        right,
        &overlay.top_right,
        Align::Right,
        hits,
    );
    let bottom = area.bottom() - 1;
    if bottom > top {
        let slots = [
            (&overlay.bottom_left, Align::Left),
            (&overlay.bottom_right, Align::Right),
        ];
        for (runs, align) in slots {
            paint_row(buf, bottom, left, right, runs, align, hits);
        }
    }
    if area.height > 2 {
        paint_column(
            buf,
            area.right() - 1,
            area.y + 1,
            bottom,
            &overlay.right_column,
            hits,
        );
    }
}

fn paint_row(
    buf: &mut Buffer,
    y: u16,
    left: i32,
    right: i32,
    runs: &[Run],
    align: Align,
    hits: &mut Vec<Hit>,
) {
    if runs.is_empty() || left >= right {
        return;
    }
    let total: i32 = runs.iter().map(|run| i32::from(run.width())).sum();
    let mut cursor = match align {
        Align::Right => right - total,
        _ => left,
    };
    let mut group: Option<(&Identity, i32, i32)> = None;
    for run in runs {
        let start = cursor;
        cursor += i32::from(run.width());
        let from = start.max(left);
        let to = cursor.min(right);
        if from < to {
            let text = clip_left(&run.text, (from - start) as u16);
            buf.set_stringn(from as u16, y, text, (to - from) as usize, run.style);
        }
        group = extend(group, run, start, cursor, |identity, from, to| {
            push_hit(hits, identity, from.max(left), to.min(right), y, 1);
        });
    }
    if let Some((identity, from, to)) = group {
        push_hit(hits, identity, from.max(left), to.min(right), y, 1);
    }
}

fn paint_column(
    buf: &mut Buffer,
    x: u16,
    top: u16,
    bottom: u16,
    runs: &[Run],
    hits: &mut Vec<Hit>,
) {
    let mut group: Option<(&Identity, i32, i32)> = None;
    for (index, run) in runs.iter().enumerate() {
        let Ok(offset) = u16::try_from(index) else {
            break;
        };
        let y = top.saturating_add(offset);
        if y >= bottom {
            break;
        }
        buf.set_stringn(x, y, &run.text, 1, run.style);
        group = extend(
            group,
            run,
            i32::from(y),
            i32::from(y) + 1,
            |identity, from, to| {
                push_hit(
                    hits,
                    identity,
                    i32::from(x),
                    i32::from(x) + 1,
                    from as u16,
                    (to - from) as u16,
                );
            },
        );
    }
    if let Some((identity, from, to)) = group {
        push_hit(
            hits,
            identity,
            i32::from(x),
            i32::from(x) + 1,
            from as u16,
            (to - from) as u16,
        );
    }
}

fn extend<'a>(
    group: Option<(&'a Identity, i32, i32)>,
    run: &'a Run,
    start: i32,
    end: i32,
    emit: impl FnOnce(&Identity, i32, i32),
) -> Option<(&'a Identity, i32, i32)> {
    let identity = run.identity.as_deref();
    match (group, identity) {
        (Some((open, from, to)), Some(next)) if open == next && to == start => {
            Some((open, from, end))
        }
        (open, next) => {
            if let Some((open, from, to)) = open {
                emit(open, from, to);
            }
            next.map(|next| (next, start, end))
        }
    }
}

fn push_hit(hits: &mut Vec<Hit>, identity: &Identity, from: i32, to: i32, y: u16, height: u16) {
    if from >= to || height == 0 {
        return;
    }
    hits.push(Hit {
        rect: Rect {
            x: from as u16,
            y,
            width: (to - from) as u16,
            height,
        },
        identity: identity.clone(),
    });
}

fn clip_left(text: &str, columns: u16) -> &str {
    if columns == 0 {
        return text;
    }
    use unicode_width::UnicodeWidthChar;
    let mut used = 0u16;
    for (index, ch) in text.char_indices() {
        if used >= columns {
            return &text[index..];
        }
        used = used.saturating_add(u16::try_from(ch.width().unwrap_or(0)).unwrap_or(0));
    }
    ""
}

fn record_run_hits(lines: &[Vec<Run>], area: Rect, align: Align, scroll: u16, hits: &mut Vec<Hit>) {
    let left = i32::from(area.x);
    let right = i32::from(area.right());
    for (index, runs) in lines.iter().enumerate().skip(usize::from(scroll)) {
        if runs.iter().all(|run| run.identity.is_none()) {
            continue;
        }
        let Ok(row) = u16::try_from(index - usize::from(scroll)) else {
            break;
        };
        if row >= area.height {
            break;
        }
        let y = area.y + row;
        let width: i32 = runs.iter().map(|run| i32::from(run.width())).sum();
        let mut cursor = left
            + match align {
                Align::Left => 0,
                Align::Center => (i32::from(area.width) / 2 - width / 2).max(0),
                Align::Right => (i32::from(area.width) - width).max(0),
            };
        let mut group: Option<(&Identity, i32, i32)> = None;
        for run in runs {
            let start = cursor;
            cursor += i32::from(run.width());
            group = extend(group, run, start, cursor, |identity, from, to| {
                push_hit(hits, identity, from.max(left), to.min(right), y, 1);
            });
        }
        if let Some((identity, from, to)) = group {
            push_hit(hits, identity, from.max(left), to.min(right), y, 1);
        }
    }
}

fn pad(area: Rect, padding: u16) -> Rect {
    if padding == 0 {
        return area;
    }
    let horizontal = padding.saturating_mul(2);
    Rect {
        x: area.x.saturating_add(padding),
        y: area.y.saturating_add(padding),
        width: area.width.saturating_sub(horizontal),
        height: area.height.saturating_sub(horizontal),
    }
}

fn terminal_foreground_takes_the_node_colour<'a>(mut line: Line<'a>, node: &Style) -> Line<'a> {
    let Some(colour) = node.fg else {
        return line;
    };
    for span in &mut line.spans {
        if span.style.fg == Some(Color::Reset) {
            span.style.fg = Some(colour);
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    use crate::kernel::convert::to_node;
    use mlua::{Lua, Value};

    fn screen_of(text: &str) -> Buffer {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 8, 4));
        for y in 0..4 {
            buffer.set_string(0, y, text, Style::default().bg(Color::Rgb(40, 40, 40)));
        }
        buffer
    }

    #[test]
    fn a_dim_backdrop_keeps_the_glyphs_beneath_and_tints_their_background() {
        let mut buffer = screen_of("abcdefgh");
        let float = Rect::new(2, 1, 3, 2);
        let dim = Color::Rgb(20, 20, 30);

        backdrop(
            &mut buffer,
            float,
            Backdrop {
                dim: Some(dim),
                shadow: false,
            },
        );

        assert_eq!(buffer[(0, 0)].symbol(), "a");
        assert_eq!(buffer[(0, 0)].bg, dim);
        assert_eq!(buffer[(7, 3)].bg, dim);
    }

    #[test]
    fn a_shadow_darkens_one_column_right_and_one_row_below_the_float() {
        let mut buffer = screen_of("abcdefgh");
        let float = Rect::new(2, 0, 3, 2);
        let dim = Color::Rgb(20, 20, 30);

        backdrop(
            &mut buffer,
            float,
            Backdrop {
                dim: Some(dim),
                shadow: true,
            },
        );

        let shade = darker(dim);
        assert_ne!(shade, dim);
        assert_eq!(
            buffer[(5, 1)].bg,
            shade,
            "right of the float, below its top row"
        );
        assert_eq!(
            buffer[(3, 2)].bg,
            shade,
            "below the float, past its left column"
        );
        assert_eq!(buffer[(5, 0)].bg, dim, "the top row casts no shadow");
        assert_eq!(buffer[(2, 2)].bg, dim, "the left column casts no shadow");
        assert_eq!(
            buffer[(5, 1)].symbol(),
            "f",
            "a shadow keeps the glyph beneath"
        );
    }

    #[test]
    fn a_palette_without_a_dim_colour_leaves_the_screen_alone() {
        let mut buffer = screen_of("abcdefgh");
        let before = buffer.clone();

        backdrop(
            &mut buffer,
            Rect::new(2, 1, 3, 2),
            Backdrop {
                dim: None,
                shadow: true,
            },
        );

        assert_eq!(buffer, before);
    }

    #[test]
    fn variation_selector_is_stripped_from_painted_cells() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 6, 1));
        buffer.set_string(0, 0, "⚠️a", ratatui::style::Style::default());
        assert!(buffer[(0, 0)].symbol().contains('\u{FE0F}'));

        normalize_ambiguous_width(&mut buffer);

        assert_eq!(buffer[(0, 0)].symbol(), "⚠");
        // ratatui reserves a blank beside a wide glyph; it stays, so nothing after the glyph moves.
        assert_eq!(buffer[(1, 0)].symbol(), " ");
        assert_eq!(buffer[(2, 0)].symbol(), "a");
    }

    #[test]
    fn multi_byte_glyphs_without_the_selector_are_left_alone() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 8, 1));
        buffer[(0, 0)].set_symbol("é");
        buffer[(1, 0)].set_symbol("中");
        buffer[(2, 0)].set_symbol("𝄞");

        normalize_ambiguous_width(&mut buffer);

        assert_eq!(buffer[(0, 0)].symbol(), "é");
        assert_eq!(buffer[(1, 0)].symbol(), "中");
        assert_eq!(buffer[(2, 0)].symbol(), "𝄞");
    }

    #[test]
    fn the_length_threshold_is_the_selectors_own_width() {
        assert_eq!(VARIATION_SELECTOR_16_LEN, VARIATION_SELECTOR_16.len_utf8());
        assert_eq!(VARIATION_SELECTOR_16_LEN, 3);
        assert!("a".len() < VARIATION_SELECTOR_16_LEN);
    }

    #[test]
    fn lone_variation_selector_becomes_a_blank() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 2, 1));
        buffer[(0, 0)].set_symbol("\u{FE0F}");

        normalize_ambiguous_width(&mut buffer);

        assert_eq!(buffer[(0, 0)].symbol(), " ");
    }

    #[test]
    fn a_forced_repaint_prints_every_cell_of_an_unchanged_frame() {
        let area = Rect::new(0, 0, 4, 2);
        let mut previous = Buffer::empty(area);
        previous.set_string(0, 0, "abcd", Style::default());
        let mut next = previous.clone();
        assert_eq!(previous.diff_iter(&next).count(), 0);

        force_full_repaint(&mut next);

        assert_eq!(
            previous.diff_iter(&next).count(),
            usize::from(area.width) * usize::from(area.height)
        );
    }

    fn screen(source: &str, width: u16, height: u16) -> Vec<String> {
        let lua = Lua::new();
        let value: Value = lua
            .load(format!("return {source}"))
            .eval()
            .expect("source evaluates");
        let node = to_node(&value, "mods/90_test.lua").expect("tree converts");

        let mut terminal =
            Terminal::new(TestBackend::new(width, height)).expect("test terminal builds");
        terminal
            .draw(|frame| render(frame, frame.area(), &node, &PlaceholderSurfaces))
            .expect("draw succeeds");

        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn text_paints_its_content() {
        let lines = screen("{ text = \"hello\" }", 10, 1);
        assert_eq!(lines[0], "hello");
    }

    #[test]
    fn a_vertical_box_stacks_children_in_order() {
        let lines = screen("{ children = { \"top\", \"bottom\" } }", 10, 2);
        assert_eq!(lines, vec!["top", "bottom"]);
    }

    #[test]
    fn a_horizontal_box_places_children_side_by_side() {
        let lines = screen(
            "{ axis = \"horizontal\", children = { { text = \"L\", len = 5 }, { text = \"R\" } } }",
            10,
            1,
        );
        assert_eq!(lines[0], "L    R");
    }

    #[test]
    fn a_frame_draws_a_border_and_insets_its_child() {
        let lines = screen("{ text = \"x\", frame = \"T\" }", 6, 3);
        assert!(lines[0].contains('T'), "title should be in the top border");
        assert!(lines[1].contains('x'), "content sits inside the border");
        assert!(
            lines[1].starts_with('│'),
            "left border present: {:?}",
            lines[1]
        );
    }

    #[test]
    fn alignment_moves_text_within_its_rect() {
        let lines = screen("{ text = \"ab\", align = \"right\" }", 6, 1);
        assert_eq!(lines[0], "    ab");
    }

    #[test]
    fn a_surface_paints_its_own_cells() {
        let lines = screen(
            "{ type = \"surface\", cells = { \"line one\", \"line two\" } }",
            12,
            2,
        );
        assert_eq!(lines, vec!["line one", "line two"]);
    }

    #[test]
    fn a_session_surface_uses_the_provider() {
        let lines = screen("{ type = \"surface\", session = \"abcdef12-0000\" }", 30, 5);
        let joined = lines.join("\n");
        assert!(joined.contains("terminal surface"), "{joined}");
        assert!(joined.contains("abcdef12"), "{joined}");
    }

    #[test]
    fn a_zero_height_rect_paints_nothing_rather_than_panicking() {
        let lines = screen("{ text = \"x\" }", 10, 0);
        assert!(lines.is_empty());
    }

    #[test]
    fn a_child_squeezed_to_nothing_does_not_panic() {
        let lines = screen(
            "{ axis = \"horizontal\", children = { { text = \"aaa\", len = 20 }, { text = \"b\", len = 20 } } }",
            8,
            1,
        );
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn an_error_panel_shows_the_message() {
        let mut terminal = Terminal::new(TestBackend::new(40, 5)).expect("terminal");
        terminal
            .draw(|frame| render_error(frame, frame.area(), "session_list", "boom"))
            .expect("draw");
        let buffer = terminal.backend().buffer().clone();
        let text: String = (0..5)
            .map(|y| {
                (0..40)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect();
        assert!(text.contains("session_list"), "{text}");
        assert!(text.contains("boom"), "{text}");
    }

    #[test]
    fn padding_never_underflows_a_small_rect() {
        assert_eq!(pad(Rect::new(0, 0, 1, 1), 4).width, 0);
    }

    struct Programs;

    impl SurfaceProvider for Programs {
        fn render_session(&self, _: &mut Frame, _: Rect, _: &str, _: u16) -> bool {
            false
        }

        fn render_program(&self, _: &mut Frame, _: Rect, surface: &str) -> ProgramPaint {
            match surface {
                "started" => ProgramPaint::Painted,
                "ended" => ProgramPaint::Exited("watch".into()),
                _ => ProgramPaint::NotStarted,
            }
        }
    }

    fn paint_recorded(
        node: &crate::kernel::node::Node,
        width: u16,
        height: u16,
    ) -> (String, Vec<Hit>) {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        let mut hits = Vec::new();
        terminal
            .draw(|frame| render_recording(frame, frame.area(), node, &Programs, &mut hits))
            .expect("draw");
        let buffer = terminal.backend().buffer().clone();
        let text = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        (text, hits)
    }

    #[test]
    fn a_program_surface_says_whether_it_never_started_or_has_ended() {
        use crate::kernel::node::{Identity, Node, Size, SurfaceSource};
        let program = |id: &str| Node::Surface {
            source: SurfaceSource::Program(id.into()),
            scroll: 0,
            mark: None,
            focused: false,
            frame: None,
            size: Size::default(),
            identity: Identity::default(),
        };
        let (idle, _) = paint_recorded(&program("unknown"), 40, 6);
        assert!(idle.contains("program surface"), "{idle}");
        assert!(idle.contains("nothing started here yet"), "{idle}");
        let (ended, _) = paint_recorded(&program("ended"), 40, 6);
        assert!(ended.contains("watch"), "{ended}");
        assert!(ended.contains("exited"), "{ended}");
        let (painted, _) = paint_recorded(&program("started"), 40, 6);
        assert!(painted.trim().is_empty(), "{painted:?}");
    }

    #[test]
    fn hits_run_parent_then_border_then_children_and_skip_wrapped_runs() {
        use crate::kernel::node::{
            Align, Axis, BorderKind, Borders, Frame as Spec, Identity, Node, Overlay, Run, Size,
        };
        let identity = |id: &str| Identity {
            id: Some(id.into()),
            ..Identity::default()
        };
        let run = |id: &str| Run {
            text: "go".into(),
            style: Style::default(),
            identity: Some(Box::new(identity(id))),
        };
        let text = |id: &str, wrap: bool| Node::Text {
            lines: vec![vec![run(id)]],
            align: Align::Left,
            wrap,
            scroll: 0,
            style: Style::default(),
            frame: None,
            size: Size {
                len: Some(1),
                ..Size::default()
            },
            identity: Identity::default(),
        };
        let node = Node::Box {
            axis: Axis::Vertical,
            gap: 0,
            children: vec![text("unwrapped", false), text("wrapped", true)],
            frame: Some(Spec {
                title: None,
                title_align: Align::Left,
                borders: Borders::All,
                border_type: BorderKind::Rounded,
                border_style: Style::default(),
                style: Style::default(),
                padding: 0,
                overlay: Some(Box::new(Overlay {
                    top_left: vec![run("chip")],
                    top_right: Vec::new(),
                    bottom_left: Vec::new(),
                    bottom_right: Vec::new(),
                    right_column: Vec::new(),
                })),
            }),
            size: Size::default(),
            identity: identity("root"),
        };
        let (_, hits) = paint_recorded(&node, 10, 4);
        let ids: Vec<&str> = hits
            .iter()
            .map(|hit| hit.identity.id.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(ids, ["root", "chip", "unwrapped"]);
        assert_eq!(hits[0].rect, Rect::new(0, 0, 10, 4));
        assert_eq!(hits[2].rect, Rect::new(1, 1, 2, 1));
    }
}
