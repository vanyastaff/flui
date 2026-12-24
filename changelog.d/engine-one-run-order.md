### Changed

- **`flui-engine`**: a list or a grid in a viewport draws in as many calls as one without a clip.
  Forty rows of a card, a circle and a title take 4 draws in place of 121, twenty-four cards with a
  shadow 4 in place of 73, and their frame takes 14 to 19% fewer CPU instructions. Runs of draws of
  one kind join whatever rectangle or single rounded clip cuts each of them, in one order that every
  pass draws in, and an opaque rectangle in a viewport hides what lies under it
  ([ADR-0510](/docs/adr/ADR-0510-the-runs-of-a-segment-have-one-order-and-every-pass-draws-in-it.md)).
