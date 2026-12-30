### Fixed

- **`PageView`**: a pager without padding at its ends, resting at its end or on its way there, comes to rest on a page
  when pages are added after its last. It stopped between two.
- **`PageView`**: a pager squeezed to nothing goes no further than its last page with `next_page` and `jump_to_page`, and
  opens within its pages. It named pages it did not have, and could open on an empty view.
- **`PageView`**: assistive technology and the menu are offered the turns the pager can make once its pages change in
  number.
- **`PageView`**: a pager squeezed to nothing as it turns tells `on_page_changed` and the page label the page it turns to,
  and offers the turns of a page it is given meanwhile. It told the page it was over. Pages that leave meanwhile are told
  too, and two such pagers that follow each other settle.
- **`GestureAlternatives`**: the button that opens a menu while the keyboard is used is as tall as its target. It took the
  whole trailing side of a tall child, a pager among them, where a finger then could not start its gesture.
- **`Scrollable`**: a scroll view with a snap policy that rested on a target rests on one after its content changes length,
  and one that never moved is known to be at rest.
