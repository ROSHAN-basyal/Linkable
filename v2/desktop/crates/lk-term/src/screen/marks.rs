//! Notes inside the grid about what the PC terminal already has. They are kept in cells because those
//! move along when lines scroll or are wrapped again for another width.

use super::HISTORY_LINES;
use super::model::tidy;
use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};

/// A flag that Alacritty does not use.
const SEEN: Flags = Flags::from_bits_retain(1 << 15);

/// Stands in the first cell of a line that belongs to whatever ran before in this window. A program
/// cannot print this character.
const OLDER: char = '\0';

pub(super) fn mark_seen(grid: &mut Grid<Cell>) {
    for line in 0..grid.screen_lines() as i32 {
        grid[Line(line)][..].iter_mut().for_each(|cell| cell.flags.remove(SEEN));
    }
    if grid.history_size() == 0 {
        return;
    }
    // Only the newest line counts. All of it is marked because it may be split in two later.
    let row = &mut grid[Line(-1)];
    let end = (0..row.len()).rposition(|column| row[Column(column)].c != ' ').unwrap_or(0);
    for column in 0..=end {
        row[Column(column)].flags.insert(SEEN);
    }
}

/// The first line that came after `mark_seen`.
pub(super) fn first_unseen(grid: &Grid<Cell>) -> Line {
    let mut line = grid.bottommost_line();
    while line >= grid.topmost_line() {
        if (0..grid.columns()).any(|column| grid[line][Column(column)].flags.contains(SEEN)) {
            return line + 1i32;
        }
        line -= 1i32;
    }
    grid.topmost_line()
}

/// Where a snapshot begins that has everything from `line` on.
///
/// Never in the middle of a wrapped line: its rows are joined and split when the window changes, and a
/// viewer that only has the end of it would count other rows than its terminal.
pub(super) fn begin_with(grid: &Grid<Cell>, line: Line) -> Line {
    let own = first_own(grid);
    let mut start = line.min(Line(0)).max(own);
    while start > own && grid[start - 1i32][grid.last_column()].flags.contains(Flags::WRAPLINE) {
        start -= 1i32;
    }
    start
}

pub(super) fn begin_below(grid: &mut Grid<Cell>, rows: usize) {
    mark_older(grid, rows);
    grid.cursor.point.line = Line(rows.min(grid.screen_lines() - 1) as i32);
}

fn count_older(grid: &Grid<Cell>, from: Line) -> usize {
    (from.0..grid.screen_lines() as i32).take_while(|&line| grid[Line(line)][Column(0)].c == OLDER).count()
}

/// The first line that does not belong to what ran before, if that one is above the screen.
pub(super) fn first_own(grid: &Grid<Cell>) -> Line {
    (grid.topmost_line() + count_older(grid, grid.topmost_line())).min(Line(0))
}

pub(super) fn older_rows(grid: &Grid<Cell>) -> usize {
    count_older(grid, Line(0)).min(cursor_line(grid))
}

/// How many lines there are from the first unseen one to the cursor, both included.
pub(super) fn unseen_to_cursor(grid: &Grid<Cell>) -> usize {
    let first = first_unseen(grid);
    let all = cursor_line(grid) as i32 - first.0 + 1;
    (all.max(1) as usize).saturating_sub(count_older(grid, first)).max(1)
}

fn cursor_line(grid: &Grid<Cell>) -> usize {
    grid.cursor.point.line.0.max(0) as usize
}

fn move_cursors(grid: &mut Grid<Cell>, lines: i32) {
    let last = grid.screen_lines() as i32 - 1;
    for cursor in [&mut grid.cursor, &mut grid.saved_cursor] {
        cursor.point.line = Line((cursor.point.line.0 + lines).clamp(0, last));
    }
}

/// Runs `scroll` so that new lines are empty instead of coloured like the next character.
fn uncoloured(grid: &mut Grid<Cell>, scroll: impl FnOnce(&mut Grid<Cell>)) {
    let template = std::mem::take(&mut grid.cursor.template);
    scroll(grid);
    grid.cursor.template = template;
}

fn push_into_history(grid: &mut Grid<Cell>, lines: usize) {
    let screen = Line(0)..Line(grid.screen_lines() as i32);
    uncoloured(grid, |grid| grid.scroll_up(&screen, lines));
    move_cursors(grid, -(lines as i32));
}

pub(super) fn drop_older(grid: &mut Grid<Cell>) {
    let on_screen = older_rows(grid);
    if on_screen > 0 {
        push_into_history(grid, on_screen);
    }
    let above = grid.history_size();
    let older = count_older(grid, grid.topmost_line()).min(above);
    if older > 0 {
        grid.update_history(above - older);
        grid.update_history(HISTORY_LINES);
    }
}

/// Moves the text up or down until the cursor is in this line, as the PC terminal did when its window
/// got another size. Terminals have different ideas about that.
pub(super) fn align(grid: &mut Grid<Cell>, line: usize) {
    let (lines, columns) = (grid.screen_lines(), grid.columns());
    let (now, wanted) = (cursor_line(grid), line.min(lines - 1));
    if now > wanted {
        push_into_history(grid, now - wanted);
        return;
    }
    let pulled = (wanted - now).min(grid.history_size());
    if pulled > 0 {
        // Only a higher screen gets lines back from the history. Then it is cut off at the bottom.
        grid.resize(false, lines + pulled, columns);
        grid.resize(false, lines, columns);
        tidy(grid);
    }
    // What the terminal took from its scrollback beyond that is from before our time.
    let older = wanted - now - pulled;
    if older > 0 {
        uncoloured(grid, |grid| grid.scroll_down(&(Line(0)..Line(lines as i32)), older));
        move_cursors(grid, older as i32);
        mark_older(grid, older);
        tidy(grid);
    }
}

pub(super) fn mark_older(grid: &mut Grid<Cell>, rows: usize) {
    for line in 0..rows.min(grid.screen_lines() - 1) {
        grid[Line(line as i32)][Column(0)].c = OLDER;
    }
}
