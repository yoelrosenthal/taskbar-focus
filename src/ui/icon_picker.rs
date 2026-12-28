//! What a searchable grid of daily lock icons shows: the icons found, the one
//! Enter takes and how far the grid is scrolled. The lock panel and the daily
//! lock editor in Settings each draw it in their own colours.

use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_LEFT, VK_RIGHT, VK_UP};

use crate::icons::{self, Icon};

pub struct Picker {
    /// The icons the search finds.
    pub found: Vec<&'static Icon>,
    /// The one among them that Enter takes.
    pub at: usize,
    /// The first row of the grid in view.
    pub top_row: usize,
    columns: usize,
    /// How many rows are in view at once.
    rows_in_view: usize,
}

impl Picker {
    /// The icons `typed` finds, at the one called `current` when it is there,
    /// in a grid `columns` wide that shows `rows_in_view` rows.
    pub fn new(typed: &str, current: &str, columns: usize, rows_in_view: usize) -> Self {
        let found = icons::search(typed);
        let at = found.iter().position(|i| i.name == current).unwrap_or(0);
        let mut picker = Picker {
            found,
            at,
            top_row: 0,
            columns,
            rows_in_view,
        };
        picker.reveal();
        picker
    }

    pub fn rows(&self) -> usize {
        self.found.len().div_ceil(self.columns)
    }

    /// Move with an arrow key, staying put rather than leaving the grid.
    /// Returns whether `key` was one.
    pub fn arrow(&mut self, key: VIRTUAL_KEY) -> bool {
        let by = match key {
            VK_LEFT => -1,
            VK_RIGHT => 1,
            VK_UP => -(self.columns as isize),
            VK_DOWN => self.columns as isize,
            _ => return false,
        };
        let to = self.at as isize + by;
        if (0..self.found.len() as isize).contains(&to) {
            self.at = to as usize;
            self.reveal();
        }
        true
    }

    /// Scroll by `rows`, as far as the grid goes.
    pub fn scroll(&mut self, rows: isize) {
        let last = self.rows().saturating_sub(self.rows_in_view);
        self.top_row = self.top_row.saturating_add_signed(rows).min(last);
    }

    /// Scroll until the icon at `at` is in view.
    fn reveal(&mut self) {
        let row = self.at / self.columns;
        self.top_row = self
            .top_row
            .clamp((row + 1).saturating_sub(self.rows_in_view), row);
    }

    /// The icons in view, each with its place among those found and its place
    /// in the part of the grid in view.
    pub fn in_view(&self) -> impl Iterator<Item = (usize, &'static Icon, usize)> + '_ {
        let first = self.top_row * self.columns;
        self.found
            .iter()
            .enumerate()
            .skip(first)
            .take(self.columns * self.rows_in_view)
            .map(move |(i, icon)| (i, *icon, i - first))
    }
}
