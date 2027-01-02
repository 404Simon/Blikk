use std::ops::Range;

use jiff::civil::Date;

use crate::cards::Cards;
use crate::days::day_of;
use crate::grid::Tiled;
use crate::numbers::float;

pub(crate) const GAP: f32 = 3.0;
pub(crate) const HEADER: f32 = 38.0;
const DAY_GAP: f32 = 16.0;
const MIN_DAY: f32 = 124.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tile {
    pub(crate) left: f32,
    pub(crate) width: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Day {
    pub(crate) date: Date,
    pub(crate) items: Range<usize>,
    pub(crate) left: f32,
    pub(crate) width: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Content {
    Folders(Range<usize>),
    Days(Range<usize>),
    Tiles(Range<usize>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub(crate) top: f64,
    pub(crate) height: f32,
    pub(crate) content: Content,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Month {
    pub(crate) first_day: Date,
    pub(crate) top: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Layout {
    pub(crate) folders: Vec<Tile>,
    pub(crate) tiles: Vec<Tile>,
    pub(crate) days: Vec<Day>,
    pub(crate) rows: Vec<Row>,
    pub(crate) months: Vec<Month>,
    pub(crate) height: f64,
}

impl Layout {
    pub(crate) fn new(items: &[impl Tiled], width: f32, row_height: f32) -> Self {
        Self::with_folders(0, items, width, row_height)
    }

    pub(crate) fn with_folders(
        folders: usize,
        items: &[impl Tiled],
        width: f32,
        row_height: f32,
    ) -> Self {
        let mut builder = Builder {
            width,
            row_height,
            layout: Self::default(),
            shared: None,
        };
        let cards = Cards::within(width);
        builder.layout.folders = (0..folders).map(|folder| cards.tile(folder)).collect();
        for first in (0..folders).step_by(cards.columns) {
            let row = first..folders.min(first + cards.columns);
            let content = Content::Folders(row);
            builder.layout.add_row(cards.row_height(), content);
        }
        let mut start = 0;
        for day in items.chunk_by(|one, other| day_of(one.taken()) == day_of(other.taken())) {
            if let Some(first) = day.first() {
                let aspects: Vec<_> = day.iter().map(Tiled::aspect).collect();
                builder.add_day(day_of(first.taken()), start, &aspects);
            }
            start += day.len();
        }
        builder.close_shared();
        builder.layout.index_months();
        builder.layout
    }

    fn add_row(&mut self, height: f32, content: Content) {
        self.rows.push(Row {
            top: self.height,
            height,
            content,
        });
        self.height += f64::from(height);
    }

    fn index_months(&mut self) {
        let mut months: Vec<Month> = Vec::new();
        for row in &self.rows {
            let Content::Days(days) = &row.content else {
                continue;
            };
            for day in self.days.get(days.clone()).unwrap_or_default() {
                let first_day = day.date.first_of_month();
                if months.last().is_none_or(|last| last.first_day != first_day) {
                    months.push(Month {
                        first_day,
                        top: row.top,
                    });
                }
            }
        }
        self.months = months;
    }

    pub(crate) fn row_of(&self, item: usize) -> Option<usize> {
        let after = self.rows.partition_point(|row| match &row.content {
            Content::Folders(_) => true,
            Content::Days(days) => self
                .days
                .get(days.start)
                .is_some_and(|day| day.items.start <= item),
            Content::Tiles(tiles) => tiles.start <= item,
        });
        (0..after)
            .rev()
            .find(|index| matches!(self.rows.get(*index), Some(Row { content: Content::Tiles(tiles), .. }) if tiles.contains(&item)))
    }

    pub(crate) fn first_item_at(&self, top: f64) -> Option<usize> {
        match self.first_spot_at(top)? {
            Spot::Folder(_) => None,
            Spot::Item(item) => Some(item),
        }
    }

    pub(crate) fn first_spot_at(&self, top: f64) -> Option<Spot> {
        let row = self
            .rows
            .partition_point(|row| row.top + f64::from(row.height) <= top);
        match &self.rows.get(row)?.content {
            Content::Folders(folders) => Some(Spot::Folder(folders.start)),
            Content::Days(days) => {
                let day = self.days.get(days.start)?;
                Some(Spot::Item(day.items.start))
            }
            Content::Tiles(tiles) => Some(Spot::Item(tiles.start)),
        }
    }

    pub(crate) fn month_at(&self, top: f64) -> Option<&Month> {
        let after = self.months.partition_point(|month| month.top <= top);
        self.months.get(after.saturating_sub(1))
    }

    pub(crate) fn row_with(&self, spot: Spot) -> Option<usize> {
        match spot {
            Spot::Folder(folder) => self.rows.iter().position(
                |row| matches!(&row.content, Content::Folders(folders) if folders.contains(&folder)),
            ),
            Spot::Item(item) => self.row_of(item),
        }
    }

    fn tile(&self, spot: Spot) -> Option<&Tile> {
        match spot {
            Spot::Folder(folder) => self.folders.get(folder),
            Spot::Item(item) => self.tiles.get(item),
        }
    }

    pub(crate) fn beside(&self, spot: Spot, step: Step) -> Option<Spot> {
        match step {
            Step::Left => match spot {
                Spot::Folder(folder) => folder.checked_sub(1).map(Spot::Folder),
                Spot::Item(0) => self.folders.len().checked_sub(1).map(Spot::Folder),
                Spot::Item(item) => Some(Spot::Item(item - 1)),
            },
            Step::Right => match spot {
                Spot::Folder(folder) if folder + 1 < self.folders.len() => {
                    Some(Spot::Folder(folder + 1))
                }
                Spot::Folder(_) => Some(Spot::Item(0)),
                Spot::Item(item) => Some(Spot::Item(item + 1)),
            },
            Step::Up => self.nearest(spot, (0..self.row_with(spot)?).rev()),
            Step::Down => self.nearest(spot, self.row_with(spot)? + 1..self.rows.len()),
        }
    }

    fn nearest(&self, spot: Spot, mut rows: impl Iterator<Item = usize>) -> Option<Spot> {
        let tile = self.tile(spot)?;
        let middle = tile.left + tile.width / 2.0;
        let closest = |spots: Range<usize>, spot: fn(usize) -> Spot| {
            spots.map(spot).min_by(|one, other| {
                self.distance(*one, middle)
                    .total_cmp(&self.distance(*other, middle))
            })
        };
        rows.find_map(|row| match &self.rows.get(row)?.content {
            Content::Folders(folders) => closest(folders.clone(), Spot::Folder),
            Content::Days(_) => None,
            Content::Tiles(tiles) => closest(tiles.clone(), Spot::Item),
        })
    }

    fn distance(&self, spot: Spot, x: f32) -> f32 {
        self.tile(spot).map_or(f32::INFINITY, |tile| {
            (tile.left - x).max(x - tile.left - tile.width).max(0.0)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    Folder(usize),
    Item(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Left,
    Right,
    Up,
    Down,
}

struct Shared {
    days: usize,
    items: usize,
    right: f32,
}

struct Fitted {
    count: usize,
    height: f32,
    is_full: bool,
}

struct Builder {
    width: f32,
    row_height: f32,
    layout: Layout,
    shared: Option<Shared>,
}

impl Builder {
    fn add_day(&mut self, date: Date, start: usize, aspects: &[f32]) {
        let natural = aspects.iter().sum::<f32>() * self.row_height
            + GAP * float(aspects.len().saturating_sub(1));
        let items = start..start + aspects.len();
        if natural <= self.width {
            self.add_short_day(date, items, aspects, natural.max(MIN_DAY));
        } else {
            self.close_shared();
            self.add_long_day(date, items, aspects);
        }
    }

    fn add_short_day(&mut self, date: Date, items: Range<usize>, aspects: &[f32], width: f32) {
        let left = match &self.shared {
            Some(shared) if shared.right + DAY_GAP + width <= self.width => shared.right + DAY_GAP,
            _ => {
                self.close_shared();
                0.0
            }
        };
        let shared = self.shared.get_or_insert(Shared {
            days: self.layout.days.len(),
            items: items.start,
            right: 0.0,
        });
        shared.right = left + width;
        self.place(left, self.row_height, aspects);
        self.layout.days.push(Day {
            date,
            items,
            left,
            width: width.min(self.width),
        });
    }

    fn close_shared(&mut self) {
        let Some(shared) = self.shared.take() else {
            return;
        };
        let days = shared.days..self.layout.days.len();
        let tiles = shared.items..self.layout.tiles.len();
        self.layout.add_row(HEADER, Content::Days(days));
        self.layout
            .add_row(self.row_height + GAP, Content::Tiles(tiles));
    }

    fn add_long_day(&mut self, date: Date, items: Range<usize>, aspects: &[f32]) {
        let day = self.layout.days.len();
        let mut start = items.start;
        self.layout.days.push(Day {
            date,
            items,
            left: 0.0,
            width: self.width,
        });
        self.layout.add_row(HEADER, Content::Days(day..day + 1));
        let mut rest = aspects;
        while !rest.is_empty() {
            let Fitted {
                count,
                height,
                is_full,
            } = self.fit_row(rest);
            let (taken, left) = rest.split_at(count);
            self.place(0.0, height, taken);
            if is_full {
                self.stretch_last_tile();
            }
            self.layout
                .add_row(height + GAP, Content::Tiles(start..start + count));
            start += count;
            rest = left;
        }
    }

    fn fit_row(&self, aspects: &[f32]) -> Fitted {
        let mut sum = 0.0;
        let mut previous: Option<f32> = None;
        for (index, aspect) in aspects.iter().enumerate() {
            sum += aspect;
            let height = ((self.width - GAP * float(index)) / sum).max(1.0);
            if height <= self.row_height {
                let (count, height) = match previous {
                    Some(taller) if taller / self.row_height < self.row_height / height => {
                        (index, taller)
                    }
                    _ => (index + 1, height),
                };
                return Fitted {
                    count,
                    height: height.round(),
                    is_full: true,
                };
            }
            previous = Some(height);
        }
        Fitted {
            count: aspects.len(),
            height: self.row_height,
            is_full: false,
        }
    }

    fn place(&mut self, left: f32, height: f32, aspects: &[f32]) {
        let mut exact = left;
        for aspect in aspects {
            let from = exact.round();
            exact += aspect * height;
            self.layout.tiles.push(Tile {
                left: from,
                width: (exact.round() - from).max(1.0),
            });
            exact += GAP;
        }
    }

    fn stretch_last_tile(&mut self) {
        if let Some(tile) = self.layout.tiles.last_mut() {
            tile.width = (self.width - tile.left).max(1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use blikk_core::item::{Item, ItemId, Kind, LibraryId, LocalTime, Size, Thumbnail};
    use jiff::civil::date;
    use proptest::prelude::*;

    use super::*;

    const WIDTH: f32 = 1000.0;
    const ROW: f32 = 200.0;

    fn item(taken: i64, width: u32, height: u32) -> Item {
        Item {
            id: ItemId(taken),
            library: LibraryId(1),
            taken: LocalTime(taken),
            size: Some(Size { width, height }),
            kind: Kind::Photo,
            thumbnail: Thumbnail::Pending,
        }
    }

    fn on_days(counts: &[i64]) -> Vec<Item> {
        counts
            .iter()
            .zip((0..40).rev())
            .flat_map(|(count, day)| {
                (0..*count).map(move |index| item(day * 86_400 + index, 1500, 1000))
            })
            .collect()
    }

    #[test]
    fn short_days_share_a_row_and_long_ones_do_not() {
        let layout = Layout::new(&on_days(&[1, 1, 9, 1]), WIDTH, ROW);

        let shown: Vec<_> = layout.rows.iter().map(|row| row.content.clone()).collect();
        assert_eq!(
            shown,
            [
                Content::Days(0..2),
                Content::Tiles(0..2),
                Content::Days(2..3),
                Content::Tiles(2..5),
                Content::Tiles(5..8),
                Content::Tiles(8..11),
                Content::Days(3..4),
                Content::Tiles(11..12),
            ]
        );
    }

    #[test]
    fn folders_come_first_and_are_walked_through_like_photos() {
        let items = on_days(&[9]);
        let layout = Layout::with_folders(7, &items, WIDTH, ROW);
        let Cards { columns, size } = Cards::within(WIDTH);
        assert_eq!((columns, layout.folders.len()), (5, 7));
        assert!((layout.folders[4].left + size - WIDTH).abs() < 0.1);
        assert_eq!(layout.rows[0].content, Content::Folders(0..5));
        assert_eq!(layout.rows[1].content, Content::Folders(5..7));
        assert_eq!(layout.rows[2].content, Content::Days(0..1));

        for (from, step, to) in [
            (Spot::Folder(0), Step::Left, None),
            (Spot::Folder(0), Step::Up, None),
            (Spot::Folder(0), Step::Down, Some(Spot::Folder(5))),
            (Spot::Folder(4), Step::Down, Some(Spot::Folder(6))),
            (Spot::Folder(4), Step::Right, Some(Spot::Folder(5))),
            (Spot::Folder(5), Step::Down, Some(Spot::Item(0))),
            (Spot::Folder(6), Step::Right, Some(Spot::Item(0))),
            (Spot::Item(0), Step::Left, Some(Spot::Folder(6))),
            (Spot::Item(0), Step::Up, Some(Spot::Folder(5))),
            (Spot::Item(4), Step::Up, Some(Spot::Item(1))),
        ] {
            assert_eq!(layout.beside(from, step), to, "{from:?} {step:?}");
        }
        assert_eq!(layout.first_spot_at(0.0), Some(Spot::Folder(0)));
        assert_eq!(layout.first_item_at(0.0), None);
        let first_photos = layout.rows[3].top;
        assert_eq!(layout.first_item_at(first_photos), Some(0));
    }

    #[test]
    fn months_start_where_their_first_day_is() {
        let items = [
            item(40 * 86_400, 100, 100),
            item(39 * 86_400, 100, 100),
            item(3 * 86_400, 100, 100),
        ];
        let layout = Layout::new(&items, 300.0, ROW);

        let months: Vec<_> = layout.months.iter().map(|month| month.first_day).collect();
        assert_eq!(months, [date(1970, 2, 1), date(1970, 1, 1)]);
        assert_eq!(
            layout.month_at(0.0).map(|month| month.first_day),
            Some(date(1970, 2, 1))
        );
        assert_eq!(
            layout.month_at(layout.height).map(|month| month.first_day),
            Some(date(1970, 1, 1))
        );
    }

    fn items() -> impl Strategy<Value = Vec<Item>> {
        prop::collection::vec((0_i64..400_000, 1_u32..9000, 1_u32..9000), 0..120).prop_map(
            |mut photos| {
                photos.sort_unstable_by_key(|photo| std::cmp::Reverse(photo.0));
                photos
                    .into_iter()
                    .map(|(taken, width, height)| item(taken, width, height))
                    .collect()
            },
        )
    }

    proptest! {
        #[test]
        fn every_item_has_its_own_place(
            items in items(),
            width in 300_u16..4000,
            row_height in 80_u16..500,
        ) {
            let width = f32::from(width);
            let layout = Layout::new(&items, width, f32::from(row_height));

            prop_assert_eq!(layout.tiles.len(), items.len());
            let mut next = 0;
            let mut top = 0.0;
            for (index, row) in layout.rows.iter().enumerate() {
                prop_assert!((row.top - top).abs() < 0.01);
                top += f64::from(row.height);
                let Content::Tiles(tiles) = &row.content else { continue };
                prop_assert_eq!(tiles.start, next);
                next = tiles.end;
                let mut right = -GAP;
                for tile in &layout.tiles[tiles.clone()] {
                    prop_assert!(tile.left >= right + GAP - 1.0, "tiles overlap");
                    right = tile.left + tile.width;
                    prop_assert!(tile.width >= 1.0);
                }
                prop_assert!(right <= width + 0.5, "{} is wider than {}", right, width);
                prop_assert_eq!(layout.row_of(tiles.start), Some(index));
                prop_assert_eq!(layout.row_of(tiles.end - 1), Some(index));
            }
            prop_assert_eq!(next, items.len());
            prop_assert!((layout.height - top).abs() < 0.01);
        }

        #[test]
        fn rows_stay_close_to_the_wanted_height(items in items(), width in 900_u16..4000) {
            let layout = Layout::new(&items, f32::from(width), ROW);

            for row in &layout.rows {
                if matches!(row.content, Content::Tiles(_)) {
                    prop_assert!(row.height <= ROW * 1.6 + GAP, "{} is too tall", row.height);
                    prop_assert!(row.height >= ROW * 0.5, "{} is too flat", row.height);
                }
            }
        }
    }
}
