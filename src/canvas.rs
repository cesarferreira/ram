// The few drawing primitives the dashboard needs, over a ratatui buffer: text clipped to a rect,
// background fills, boxes and splits. Coordinates are signed so marks can start off screen.

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub columns: i32,
    pub rows: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, columns: i32, rows: i32) -> Self {
        Self {
            x,
            y,
            columns,
            rows,
        }
    }

    /// The rect inside this one, by `vertical` and `horizontal` cells on every side.
    pub fn inset(self, vertical: i32, horizontal: i32) -> Self {
        Self {
            x: self.x + horizontal,
            y: self.y + vertical,
            columns: (self.columns - horizontal * 2).max(0),
            rows: (self.rows - vertical * 2).max(0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Rows,
    Columns,
}

/// Splits a rect into rows or columns. A positive size is that many cells; a negative size is a
/// share of what's left. Gaps come out first, and the last share takes the rounding.
pub fn split(rect: Rect, direction: Direction, sizes: &[i32], gap: i32) -> Vec<Rect> {
    let total = if direction == Direction::Rows {
        rect.rows
    } else {
        rect.columns
    };
    let mut fixed = gap * (sizes.len() as i32 - 1).max(0);
    let mut shares = 0;
    for &size in sizes {
        if size >= 0 {
            fixed += size;
        } else {
            shares -= size;
        }
    }
    let left = (total - fixed).max(0);
    let mut out = Vec::with_capacity(sizes.len());
    let mut at = 0;
    let mut given = 0;
    for (index, &size) in sizes.iter().enumerate() {
        let mut length = if size >= 0 {
            size
        } else {
            (left * -size) / shares.max(1)
        };
        if size < 0 {
            given += length;
            if sizes[index + 1..].iter().all(|&later| later >= 0) {
                length += left - given;
            }
        }
        length = length.min(total - at).max(0);
        out.push(match direction {
            Direction::Rows => Rect::new(rect.x, rect.y + at, rect.columns, length),
            Direction::Columns => Rect::new(rect.x + at, rect.y, length, rect.rows),
        });
        at += length + gap;
    }
    out
}

pub fn width_of(text: &str) -> i32 {
    text.width() as i32
}

/// `text` cut to at most `columns`, ending in "…" when anything was cut.
pub fn truncate(text: &str, columns: i32) -> String {
    if width_of(text) <= columns {
        return text.to_string();
    }
    let room = columns - 1;
    if room < 0 {
        return String::new();
    }
    let mut used = 0;
    let mut out = String::new();
    for character in text.chars() {
        let width = character.width().unwrap_or(0) as i32;
        if used + width > room {
            break;
        }
        used += width;
        out.push(character);
    }
    out.push('…');
    out
}

#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
}

pub struct Canvas<'a> {
    pub buffer: &'a mut Buffer,
    pub rect: Rect,
}

impl<'a> Canvas<'a> {
    pub fn new(buffer: &'a mut Buffer) -> Self {
        let area = buffer.area;
        let rect = Rect::new(
            area.x as i32,
            area.y as i32,
            area.width as i32,
            area.height as i32,
        );
        Self { buffer, rect }
    }

    fn cell(&mut self, x: i32, y: i32) -> Option<&mut ratatui::buffer::Cell> {
        if x < 0 || y < 0 {
            return None;
        }
        self.buffer.cell_mut((x as u16, y as u16))
    }

    /// Writes `value` from `x`, cut at the clip rect's right edge, and returns the column after it.
    pub fn text(&mut self, x: i32, y: i32, value: &str, style: Style, clip: Option<Rect>) -> i32 {
        let clip = clip.unwrap_or(self.rect);
        if y < clip.y || y >= clip.y + clip.rows {
            return x;
        }
        let edge = (clip.x + clip.columns).min(self.rect.x + self.rect.columns);
        let mut column = x.max(clip.x);
        for character in value.chars() {
            if column >= edge {
                break;
            }
            let width = character.width().unwrap_or(0) as i32;
            if width == 0 {
                continue;
            }
            if column + width > edge {
                break;
            }
            let mut symbol = [0u8; 4];
            let symbol = character.encode_utf8(&mut symbol);
            self.set(column, y, symbol, style);
            for extra in 1..width {
                if let Some(cell) = self.cell(column + extra, y) {
                    cell.set_symbol("");
                }
            }
            column += width;
        }
        column
    }

    fn set(&mut self, x: i32, y: i32, symbol: &str, style: Style) {
        if let Some(cell) = self.cell(x, y) {
            cell.set_symbol(symbol);
            cell.fg = style.fg;
            cell.bg = style.bg;
            cell.modifier = if style.bold {
                Modifier::BOLD
            } else {
                Modifier::empty()
            };
        }
    }

    /// Fills `rect` with spaces on `bg`.
    pub fn paint(&mut self, rect: Rect, bg: Color) {
        let style = Style {
            fg: Color::Reset,
            bg,
            bold: false,
        };
        for y in rect.y..rect.y + rect.rows {
            for x in rect.x..rect.x + rect.columns {
                self.set(x, y, " ", style);
            }
        }
    }

    /// Draws a single-line border around `rect` with a title in its top edge, and returns the rect
    /// inside it.
    pub fn boxed(&mut self, rect: Rect, border: Style, title: &str, title_style: Style) -> Rect {
        if rect.columns < 2 || rect.rows < 2 {
            return Rect::new(rect.x, rect.y, 0, 0);
        }
        let right = rect.x + rect.columns;
        let bottom = rect.y + rect.rows - 1;
        let clip = Rect::new(rect.x, rect.y, rect.columns, rect.rows);
        let line = "─".repeat((rect.columns - 2) as usize);
        self.text(rect.x, rect.y, &format!("┌{line}┐"), border, Some(clip));
        self.text(rect.x, bottom, &format!("└{line}┘"), border, Some(clip));
        for row in rect.y + 1..bottom {
            self.text(rect.x, row, "│", border, Some(clip));
            self.text(right - 1, row, "│", border, Some(clip));
        }
        if rect.columns > 4 {
            let title = format!(" {} ", truncate(title, rect.columns - 4));
            let clip = Rect::new(rect.x, rect.y, rect.columns - 1, 1);
            self.text(rect.x + 1, rect.y, &title, title_style, Some(clip));
        }
        Rect::new(rect.x + 1, rect.y + 1, rect.columns - 2, rect.rows - 2)
    }
}

/// The screen as text, one line per row: what the tests match against.
#[cfg(test)]
pub fn screen(buffer: &Buffer) -> String {
    let area = buffer.area;
    let mut lines = Vec::with_capacity(area.height as usize);
    for y in area.y..area.y + area.height {
        let mut line = String::new();
        for x in area.x..area.x + area.width {
            line.push_str(buffer[(x, y)].symbol());
        }
        lines.push(line);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_share_takes_the_rounding() {
        let parts = split(Rect::new(0, 0, 10, 1), Direction::Columns, &[-1, -1, -1], 0);
        let widths: Vec<i32> = parts.iter().map(|part| part.columns).collect();
        assert_eq!(widths, [3, 3, 4]);
        let parts = split(Rect::new(0, 0, 1, 20), Direction::Rows, &[1, -1, 2], 1);
        assert_eq!(parts[1], Rect::new(0, 2, 1, 15));
        assert_eq!(parts[2], Rect::new(0, 18, 1, 2));
    }

    #[test]
    fn truncate_ends_in_an_ellipsis() {
        assert_eq!(truncate("com.apple.WebKit", 8), "com.app…");
        assert_eq!(truncate("short", 8), "short");
    }
}
