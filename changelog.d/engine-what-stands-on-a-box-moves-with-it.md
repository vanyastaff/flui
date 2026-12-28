### Fixed

- `flui-engine`: at a fractional device position a paragraph starts on the pixel row the box under it starts on. Its top was rounded down where a box's edge goes to the nearest row, so a label could stand a pixel above its place, at a ratio of 1.25 or 1.5 most of all.
- `flui-engine`: an inset shadow is cut where the fill of its box ends, a layer with bounds is cut on the grid its content is drawn on, and a dashed or bevelled stroke of a rectangle has sharp sides where its width comes to whole device pixels.
