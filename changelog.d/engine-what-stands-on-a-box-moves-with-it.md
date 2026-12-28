### Fixed

- `flui-engine`: at a fractional device position a paragraph starts on the pixel row the box under it starts on. Its top was rounded down where a box's edge goes to the nearest row, so a label could stand a pixel above its place, at a ratio of 1.25 or 1.5 most of all.
- `flui-engine`: an inset shadow is cut where the fill of its box or circle ends, and a layer with bounds is cut on the grid its content is drawn on. A dashed or bevelled stroke of a rectangle is drawn in whole device pixels, one at least, as a solid one is: 1.5 pixels come out as 1 or 2, and 0.4 as a full line, where its four sides fit alike.
