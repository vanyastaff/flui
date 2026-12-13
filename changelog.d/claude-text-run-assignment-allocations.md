### Changed

- **`flui-rendering`**: giving text runs their identities walks the semantics plan with a stack
  in the pass's frame arena, and records which fields it rebuilt only while earlier runs are
  kept, in a set kept between passes. A steady label change takes 9 allocations a frame where it
  took 11 (`semantics_change_small`), and a whole reassembly 700 where it took 707.
