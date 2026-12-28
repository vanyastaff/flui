### Changed

- The stroke of a rounded rectangle with circular corners and square ones (the outline of a tab, a
  sheet or a message bubble) draws as one instance under the default miter join, where the square
  corner sent it to a tessellated path. Upright, its edges now land on whole pixels as the stroke of a
  box with four rounded corners does.
