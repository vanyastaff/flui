### Added

- **`flui inspect`**: under the time line, tables of the frames on the chart: the heaviest widgets and render
  objects, the tree of what held what, and every piece of work. A row leads to the longest piece of work it
  stands for.
- **`flui-driver`**: `time_line::Breakdown::of` and `time_line::CallTree::of` add up several segments,
  `Longest` names the bar that took the longest of a share or a node, and `Segment::in_order` lists the bars
  of a segment in the order they began, each with the time it took without the ones it held.
