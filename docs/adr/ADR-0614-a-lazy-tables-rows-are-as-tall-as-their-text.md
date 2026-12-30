# ADR-0614: A lazy data table's rows are as tall as their text

- **Status:** Proposed (2026-12-30)
- **Date:** 2026-12-30
- **Supersedes:** [ADR-0538](ADR-0538-a-tables-rows-are-lazy-children-of-its-page-and-its-columns-share-one-measured-content.md)
  §1 only, the clause that a `SliverDataTable` has rows 48 px high
- **Related:** [ADR-0417](ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md)
  (the shown row stays still when an estimate turns out wrong),
  [ADR-0560](ADR-0560-a-two-axis-view-is-a-sliver-of-cells-scrolled-across-by-a-second-position.md)
  (how a sliver is scrolled sideways, which this record leaves to it)
- **Sources:** `flutter/flutter` 3.50.4, `packages/flutter/lib/src/material/data_table.dart`
  (`dataRowMinHeight` and `dataRowMaxHeight` are both 48 by default)

## Context and problem statement

A row of a `SliverDataTable` is 48 px high, and a text that does not fit its column ends in an
ellipsis. A row of a `DataTable` grows with its text. At twice the text on a phone the lazy table
therefore hides what the other shows, and a reader who enlarges the text loses part of it, which WCAG
2.2 (1.4.4) does not allow. `SliverTable` can already lay out rows of their content's height
(`RowExtent::content`, ADR-0538 §4). The price is that the place of a row nobody has seen is an
estimate.

Measured in the headless tester over 3 000 rows in a window of 800 by 800, three columns of 200 px,
counts of ten ticks of a wheel of 250 px each:

| Rows | Allocations | Nodes laid out | Extent of the page | A reveal of row 1 500, then of row 2 900 |
| --- | --- | --- | --- | --- |
| fixed at 48, one line each | 7 533 | 680 | exact | in place after 1 frame |
| by content, one line each | 7 585 | 680 | exact | in place after 1 frame |
| by content, every third of three lines, 60 px | 7 072 | 630 | within 12 px of 155 316 | in place after 1 frame |
| by content, one line in the first half and three in the second | 7 585 | 680 | 143 256 at the top, 178 471 after both reveals, 161 346 in truth | in place after 2 frames |

The least favourable case is the last: after a jump over rows of another height the page's extent is
11% too long or too short, so the scrollbar's thumb is that far off until the rows between are seen.
A row revealed by its index is in its place all the same.

Should a lazy table's row grow with its text by default?

## Decision drivers

- Enlarged text stays readable without a setting of the application.
- A table of many rows costs a frame what its window shows.
- The two data tables read the same height options the same way.
- An application that needs exact places can have them.

## Considered options

1. Rows as tall as their content, 48 px at the least
2. Rows of one height that follows the text scale, with an ellipsis
3. Rows of 48 px, and an option for the rest (as now)

## Decision

Chosen option: 1, because it is the only one that shows the whole text, and the measured cost is the
place of rows nobody has seen, not the work of a frame.

A `SliverDataTable` without a `data_row_max_height` lays its rows out by
`RowExtent::content(least)`, where `least` is `data_row_min_height` or 48 px. Its heading, without a
`heading_row_height`, is as tall as its tallest label and at the least 56 px. An application that
gives an equal least and most height gets `RowExtent::fixed`: exact places, one line and an
ellipsis. Column widths keep the rules of ADR-0538 §2.

### Consequences

- Good, because a cell's text is never cut by the height of its row, at any text scale.
- Good, because `DataTable` and `SliverDataTable` have one rule for heights nobody gave.
- Bad, because the scrollbar of a table whose rows differ in height by region is inexact until they
  are seen.
- Bad, because an application that relied on one line per row has to say so.
- Neutral, because a word wider than its column still ends in an ellipsis until the table can be
  scrolled sideways (ADR-0560).

### Confirmation

- `flui-material`: a test that a row of a `SliverDataTable` without heights holds its wrapped text,
  and that equal heights keep one line with an ellipsis
  (`a_cell_wider_than_its_column_ends_in_an_ellipsis`, given its heights).
- `perf_scaling_a_scroll_of_a_lazy_table_costs_the_same_over_any_table` over the new default.
- The gallery's `no_page_breaks_a_layout_rule_at_twice_the_text`.

## Pros and cons of the options

### 1. Rows as tall as their content

- Good, because nothing is hidden, and the mechanism exists and is tested.
- Bad, because places far away are estimates.

### 2. One height that follows the text scale

- Good, because every place stays exact, and a line of enlarged text fits its row.
- Bad, because enlarged text fits fewer words in a column, so more of it is behind the ellipsis.
- Bad, because the rows of the two tables differ still.

### 3. 48 px and an option

- Good, because nothing changes, and it is what Flutter does.
- Bad, because the application has to know of a reader who enlarges text, and most do not.
