### Fixed

- **`PageView`**: a pager without padding at its ends, resting at its end or on its way there, comes to rest on a page
  when pages are added after its last. It stopped between two.
- **`PageView`**: a pager squeezed to nothing goes no further than its last page with `next_page` and `jump_to_page`, and
  opens within its pages. It named pages it did not have, and could open on an empty view.
- **`PageView`**: assistive technology and the menu are offered the turns the pager can make once its pages change in
  number, and none where all of its pages are in sight.
- **`GestureAlternatives`**: the button that opens a menu while the keyboard is used is as tall as its target. It took the
  whole trailing side of a tall child, a pager among them, where a finger then could not start its gesture.
- **`Semantics`**: a node that has a context menu and neither a role nor a label is a group, which readers and agents meet.
  It was looked through, and the menu with it.
- **`Scrollable`**: a scroll view with a snap policy that rested on a target rests on one after its content changes length,
  and one that never moved is known to be at rest.
