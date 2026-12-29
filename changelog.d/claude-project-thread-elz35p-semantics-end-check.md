### Changed

- The end of a test over a headless `Tester` holds what the window published for assistive
  technology to its render tree: a render object that changed its label, state or place and marked
  nothing, which no frame would have shown, fails the test with the node named.
