### Fixed

- The corner of a box drawn under a skew or an uneven scale has the coverage both its sides leave
  it. A filled box, a rounded one, a superellipse, a ring and a stroke took the coverage of one
  side, picked by rounding, so a corner pixel could be drawn whole where 0.81 of it is covered
  (#4887).
